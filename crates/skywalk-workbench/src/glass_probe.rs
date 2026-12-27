// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Opt-in presentation measurement. Run with --local-display on a private
//! test desktop and run that platform's glass_latency reader while the two
//! strips advance. Only the ephemeral loopback peer sees the display.
//! The top strip is drawn directly and the lower one is the decoded copy.
//! The recording consists of timing data only.

#[cfg(any(windows, target_os = "macos"))]
fn main() {
    if std::env::args().skip(1).ne(["--local-display"]) {
        eprintln!("Use --local-display to measure this desktop with loopback capture.");
        std::process::exit(2);
    }
    skywalk_log::install();
    if !probe::run() {
        std::process::exit(1);
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {
    eprintln!("This probe requires macOS or Windows.");
    std::process::exit(2);
}

#[cfg(any(windows, target_os = "macos"))]
mod probe {
    use gpui_kit::{
        App, AppContext, Bounds, ContentMask, Context, IntoElement, Render, Styled, Window,
        WindowBounds, WindowOptions, canvas, fill, point, px, rgb, size,
    };
    use skywalk_app::{
        DesktopService, FfiCodecPreference, FfiServiceKind, FfiSessionPhase, SkywalkCore,
    };
    use skywalk_workbench::{
        desktop::Viewer,
        platform::{Image, Texture, Upload},
    };
    use std::{
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };

    struct Session {
        viewer: Viewer,
        service: Arc<DesktopService>,
        controller: SkywalkCore,
        #[cfg(windows)]
        capture: skywalk_app::WindowsHost,
        #[cfg(target_os = "macos")]
        capture: skywalk_app::MacHost,
        host: SkywalkCore,
    }

    impl Session {
        fn open() -> Result<Self, Box<dyn std::error::Error>> {
            let host = SkywalkCore::create_loopback_for_test()?;
            let controller = SkywalkCore::create_loopback_for_test()?;
            host.prepare_native_video()?;
            controller.prepare_native_video()?;
            controller.set_desktop_codec_default(FfiCodecPreference::H264)?;
            #[cfg(windows)]
            let capture = host.windows_host()?;
            #[cfg(target_os = "macos")]
            let capture =
                host.host_display(skywalk_app::main_display().ok_or("no main display")?)?;
            host.set_desktop_sharing(true, false, false, false)?;
            controller.accept_invitation(host.create_invitation(60)?)?;
            host.accept_invitation(controller.create_invitation(60)?)?;
            host.start_hosting()?;
            let pending = controller.begin_connect_services(host.endpoint_id())?;
            let deadline = Instant::now() + Duration::from_secs(12);
            let session = loop {
                let info = controller.controller_session(pending.id)?;
                if info.phase == FfiSessionPhase::Active {
                    break info;
                }
                if Instant::now() >= deadline {
                    return Err("loopback connection timed out".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let owner = controller.attach_controller_service(
                session.id,
                session.generation,
                FfiServiceKind::Desktop,
            )?;
            let service = controller.open_desktop_service(owner.id, owner.generation)?;
            let viewer = Viewer::open(&controller, service.clone())?;
            Ok(Self {
                viewer,
                service,
                controller,
                capture,
                host,
            })
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            self.viewer.stop();
            self.service.close();
            self.capture.stop();
            self.controller.shutdown();
            self.host.shutdown();
        }
    }

    struct Strips {
        started: Instant,
        opening: mpsc::Receiver<Result<Session, String>>,
        session: Option<Session>,
        _quit: gpui_kit::Subscription,
        submitted: std::rc::Rc<std::cell::Cell<bool>>,
        texture: Option<Texture>,
        accepted: std::rc::Rc<std::cell::Cell<Option<Instant>>>,
        pending: Option<skywalk_workbench::desktop::Frame>,
        last_paint: Option<Instant>,
        longest_gap: Duration,
        pictures: usize,
        native: usize,
    }

    impl Render for Strips {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            window.request_animation_frame();
            if let Ok(result) = self.opening.try_recv() {
                match result {
                    Ok(session) => self.session = Some(session),
                    Err(error) => {
                        eprintln!("capture failed: {error}");
                        cx.quit();
                    }
                }
            }
            if let Some(session) = self.session.as_ref() {
                if let Some(at) = self.accepted.take()
                    && let Some(frame) = self.pending.take()
                {
                    session.viewer.submitted(&frame, at);
                    if let Some(last) = self.last_paint.replace(at) {
                        self.longest_gap = self.longest_gap.max(at.duration_since(last));
                    }
                    self.pictures += 1;
                    if self.pictures == 1 {
                        self.submitted.set(true);
                        println!(
                            "first submission at {} ms",
                            self.started.elapsed().as_millis()
                        );
                    }
                }
                if let Some(frame) = session.viewer.poll() {
                    match Texture::show(&mut self.texture, &frame, window) {
                        Upload::Failed => {
                            eprintln!("upload failed");
                            cx.quit();
                        }
                        _ => {
                            if self
                                .texture
                                .as_ref()
                                .is_some_and(|t| !matches!(t.texture, Image::Uploaded(_)))
                            {
                                self.native += 1;
                            }
                            frame.record_upload();
                            self.pending = Some(frame);
                        }
                    }
                }
                if let Some(error) = session.viewer.error() {
                    eprintln!("decoder failed: {error}");
                    cx.quit();
                }
            }
            let texture = self.texture.as_ref().map(|t| t.texture.clone());
            let accepted = self.accepted.clone();
            let start = self.started;
            canvas(
                |_, _, _| (),
                move |area, _, window, _| {
                    let cells = skywalk_app::timecode_cells(start.elapsed().as_millis() as u32);
                    window.paint_quad(fill(area, rgb(0xffffff)));
                    let cell = area.size.width / 52.;
                    for (i, dark) in cells.into_iter().enumerate() {
                        if dark {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(
                                        area.left() + cell * (i + 3) as f32,
                                        area.top() + area.size.height * 0.15,
                                    ),
                                    size(cell, area.size.height * 0.12),
                                ),
                                rgb(0),
                            ));
                        }
                    }
                    if let Some(image) = texture {
                        let origin = point(area.left(), area.top() + area.size.height * 0.5);
                        let mask = ContentMask {
                            bounds: Bounds::new(
                                origin,
                                size(area.size.width, area.size.height * 0.48),
                            ),
                        };
                        window.with_content_mask(Some(mask), |window| {
                            if image.paint(Bounds::new(origin, area.size), window).is_ok() {
                                accepted.set(Some(Instant::now()));
                            }
                        });
                    }
                },
            )
            .size_full()
        }
    }

    impl Drop for Strips {
        fn drop(&mut self) {
            println!(
                "submitted={} native_prepared={} longest_paint_gap_ms={:.2}",
                self.pictures,
                self.native,
                self.longest_gap.as_secs_f64() * 1000.
            );
        }
    }

    pub(super) fn run() -> bool {
        #[cfg(windows)]
        skywalk_app::set_renderer_device(gpui_d3d11::fast::presentation_device);
        let submitted = std::rc::Rc::new(std::cell::Cell::new(false));
        let result = submitted.clone();
        gpui_kit::application().run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1100.), px(670.)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Fullscreen(bounds)),
                    ..Default::default()
                },
                move |window, cx| {
                    window.on_window_should_close(cx, |_, cx| {
                        cx.quit();
                        false
                    });
                    let (send, opening) = mpsc::sync_channel(1);
                    cx.background_spawn(async move {
                        let result = Session::open().map_err(|e| e.to_string());
                        if send.send(result).is_err() {
                            eprintln!("probe window closed");
                        }
                    })
                    .detach();
                    cx.new(|cx: &mut Context<Strips>| Strips {
                        _quit: cx.on_app_quit(|strips, cx| {
                            let session = strips.session.take();
                            cx.background_spawn(async move { drop(session) })
                        }),
                        submitted,
                        started: Instant::now(),
                        opening,
                        session: None,
                        texture: None,
                        accepted: Default::default(),
                        pending: None,
                        pictures: 0,
                        last_paint: None,
                        longest_gap: Duration::ZERO,
                        native: 0,
                    })
                },
            );
            cx.spawn(async move |cx| {
                if let Err(error) = opened.await {
                    eprintln!("window failed: {error}");
                } else {
                    cx.background_executor()
                        .timer(Duration::from_secs(28))
                        .await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
            cx.activate(true);
        });
        result.get()
    }
}
