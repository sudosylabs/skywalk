// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A tab showing another computer's camera.
//!
//! The picture fills the stage, whole by default; the toolbar along the bottom can crop it
//! to fill the tab instead. The toolbar also chooses the camera when the computer shares
//! more than one, takes a picture of what is shown, records while the other computer allows
//! it, and puts the window in full screen. What became of a picture or a recording shows at
//! the top for a few seconds, with Show to find the file. Until the camera is live, and
//! once it has ended, a card in the middle says why.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window,
    accesskit::{Role, Toggled},
    actions,
    base::{Button, Toolbar},
    canvas, div, point,
    prelude::FluentBuilder as _,
    px, size,
};

use super::texture::Texture;
use crate::{
    camera::{self, CameraSession, Notice, Phase, Said},
    computers::Device,
    connection::{Ending, Service},
    desktop::Frame,
    icons::Icon,
    language::messages,
    theme::{Theme, size as sizes, space, text},
    ui::{
        ButtonKind, IconButton, Menu, MenuEntry, MenuItem, StatusCard, TextButton, Tone, Trigger,
    },
    workbench::{
        CloseTab,
        tabs::{Surface, TabItem, TabService},
    },
};

actions!(
    camera,
    [
        /// Saves the picture shown to the recordings folder.
        TakePicture,
        /// Starts or stops recording the camera.
        ToggleRecording,
        /// Shows the whole picture, or crops it to fill the tab.
        ToggleWholePicture,
    ]
);

/// How often a new picture is looked for.
const FRAME_CHECK: Duration = Duration::from_millis(8);

/// Opens `device`'s camera in a tab, or selects the tab that shows it.
pub fn show(tabs: &Entity<TabService>, device: Device, window: &mut Window, cx: &mut App) {
    let existing = tabs
        .read(cx)
        .tabs()
        .iter()
        .find(|tab| {
            tab.view()
                .downcast::<CameraTab>()
                .is_ok_and(|camera| camera.read(cx).device.id == device.id)
        })
        .map(|tab| tab.id());
    match existing {
        Some(id) => tabs.update(cx, |tabs, cx| tabs.select(id, window, cx)),
        None => {
            crate::workbench::tabs::open_new(tabs, window, cx, |window, cx| {
                CameraTab::new(device, window, cx)
            });
        }
    }
}

/// A `--camera` sample: the tab in one state, without connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    /// A room, from the first of two cameras.
    Live,
    /// Recording for 42 seconds.
    Recording,
    /// Just after a picture was saved.
    Saved,
    /// The connection is coming back.
    Reconnecting,
    NoCamera,
    Stopped,
    /// No camera, for this reason.
    Ended(Ending),
}

impl Sample {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "live" => Self::Live,
            "recording" => Self::Recording,
            "saved" => Self::Saved,
            "reconnecting" => Self::Reconnecting,
            "no-camera" => Self::NoCamera,
            "stopped" => Self::Stopped,
            other => Self::Ended(Ending::sample(other)?),
        })
    }
}

pub struct CameraTab {
    device: Device,
    session: Entity<CameraSession>,
    focus: FocusHandle,
    picture: Option<Texture>,
    presentation: super::texture::Presentation<Frame>,
    /// The size of the picture shown, which places it whether or not the GPU holds it.
    picture_size: Option<gpui_kit::Size<u32>>,
    /// The picture shown, for Take Picture.
    shown: Option<Frame>,
    /// Whether the whole picture shows, rather than as much of it as fills the tab.
    whole: bool,
    frames: Option<Task<()>>,
    camera_menu: Entity<Menu>,
    /// Where the picture was drawn last, for tests.
    drawn: Rc<Cell<Option<Bounds<Pixels>>>>,
    sample: bool,
    _subscriptions: Vec<Subscription>,
}

impl CameraTab {
    pub fn new(device: Device, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| CameraSession::new(device.clone(), cx));
        Self::with_session(device, session, false, window, cx)
    }

    /// The tab in a [`Sample`] state, without connecting.
    pub fn sample(
        device: Device,
        sample: Sample,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let phase = match sample {
            Sample::Live | Sample::Recording | Sample::Saved => Phase::Live,
            Sample::Reconnecting => Phase::Reconnecting,
            Sample::NoCamera => Phase::NoCamera,
            Sample::Stopped => Phase::Stopped,
            Sample::Ended(ending) => Phase::Ended(ending),
        };
        let recorded = (sample == Sample::Recording).then(|| Duration::from_secs(42));
        // Show finds the folder when the picture itself isn't there.
        let notice = (sample == Sample::Saved).then(|| Notice {
            said: Said::PictureSaved,
            path: Some(std::env::temp_dir().join("Studio Mac 2026-12-12 at 09.41.07.png")),
        });
        let session = cx.new(|_| {
            CameraSession::sample(
                device.clone(),
                phase,
                &["Logitech BRIO", "FaceTime HD Camera"],
                recorded,
                notice,
            )
        });
        let mut this = Self::with_session(device, session, true, window, cx);
        if matches!(phase, Phase::Live | Phase::Reconnecting) {
            let picture = size(1280, 720);
            this.picture = Texture::new(picture, &sample_picture(picture), 1280 * 4, window);
            this.picture_size = Some(picture);
        }
        this
    }

    fn with_session(
        device: Device,
        session: Entity<CameraSession>,
        sample: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tab = cx.weak_entity();
        let camera_label = {
            let tab = tab.clone();
            Rc::new(move |cx: &App| -> SharedString {
                tab.upgrade()
                    .and_then(|tab| {
                        tab.read(cx)
                            .session
                            .read(cx)
                            .chosen()
                            .map(camera::camera_name)
                    })
                    .unwrap_or_default()
            })
        };
        let camera_menu = cx.new(|cx| {
            Menu::new(
                "camera-choose",
                messages(cx).camera_choose(),
                Trigger::Text(camera_label),
                move |cx| camera_entries(&tab, cx),
                cx,
            )
        });
        let subscriptions = vec![
            cx.observe_in(&session, window, |this, _, window, cx| {
                this.session_changed(window, cx)
            }),
            cx.observe(&camera_menu, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            device,
            session,
            focus: cx.focus_handle(),
            picture: None,
            presentation: Default::default(),
            picture_size: None,
            shown: None,
            whole: true,
            frames: None,
            camera_menu,
            drawn: Rc::new(Cell::new(None)),
            sample,
            _subscriptions: subscriptions,
        };
        this.session_changed(window, cx);
        this
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Follows pictures while the camera is live, and lets them go once it isn't.
    fn session_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sample {
            cx.notify();
            return;
        }
        let live = matches!(
            self.session.read(cx).phase(),
            Phase::Live | Phase::Reconnecting
        );
        match (live, self.frames.is_some()) {
            (true, false) => {
                self.frames = Some(cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(FRAME_CHECK).await;
                        let pulled = this.update_in(cx, |this, window, cx| this.pull(window, cx));
                        if !matches!(pulled, Ok(true)) {
                            return;
                        }
                    }
                }));
            }
            (false, true) => {
                self.frames = None;
                self.picture = None;
                self.picture_size = None;
                self.shown = None;
                self.presentation = Default::default();
            }
            _ => {}
        }
        cx.notify();
    }

    /// Takes the newest picture; `false` once the camera isn't live.
    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let session = self.session.read(cx);
        if !matches!(session.phase(), Phase::Live | Phase::Reconnecting) {
            return false;
        }
        use super::texture::Upload;
        use std::time::Instant;
        let first = self.shown.is_none();
        if !self.presentation.poll(Instant::now(), |frame, at| {
            frame.record_submission(at);
            self.shown = Some(frame);
        }) {
            return true;
        }
        let next = self
            .presentation
            .pending
            .next(Instant::now(), || session.poll());
        if first && self.shown.is_some() {
            cx.notify();
        }
        if let Some(frame) = next {
            let size = frame.size();
            match Texture::show(
                &mut self.picture,
                size,
                frame.pixels(),
                frame.stride() as u32,
                window,
            ) {
                Upload::Failed => {
                    self.presentation.pending.retry(frame, Instant::now());
                    return true;
                }
                Upload::Updated => {}
                Upload::Replaced => cx.notify(),
            }
            self.picture_size = Some(size);
            frame.record_upload();
            self.presentation.prepare(frame);
            window.refresh();
        }
        true
    }

    fn take_picture(&mut self, _: &TakePicture, _: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self
            .presentation
            .accepted()
            .or(self.shown.as_ref())
            .cloned()
        else {
            return;
        };
        self.session
            .update(cx, |session, cx| session.save_picture(frame, cx));
    }

    fn toggle_recording(&mut self, _: &ToggleRecording, _: &mut Window, cx: &mut Context<Self>) {
        if self.sample {
            return;
        }
        self.session
            .update(cx, |session, cx| session.toggle_recording(cx));
    }

    fn toggle_whole_picture(
        &mut self,
        _: &ToggleWholePicture,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.whole = !self.whole;
        cx.notify();
    }

    fn picture(&self) -> AnyElement {
        let texture = self.picture.as_ref().map(|picture| picture.texture);
        let picture_size = self.picture_size;
        let whole = self.whole;
        let drawn = self.drawn.clone();
        let receipt = self.presentation.receipt.clone();
        canvas(
            move |area, _, _| {
                let at = picture_size.map(|size| placement(size, area, whole));
                drawn.set(at);
                at
            },
            move |area, at, window, _| {
                let (Some(texture), Some(at)) = (texture, at) else {
                    receipt.finish(false);
                    return;
                };
                window.with_content_mask(Some(gpui_kit::ContentMask { bounds: area }), |window| {
                    if let Err(error) = window.paint_dynamic_texture(at, texture) {
                        receipt.finish(false);
                        tracing::debug!(%error, "the camera's picture was not painted");
                    } else {
                        receipt.finish(true);
                    }
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    fn toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = messages(cx);
        let session = self.session.read(cx);
        let name = self.device.name.as_ref();
        let several = session.cameras().len() > 1;
        let recorded = session.recorded();
        let allowed = session.recording_allowed();
        let can_take = self.shown.is_some() || self.sample;
        let full_screen = window.is_fullscreen();
        let focused = theme.focus_ring(colors.overlay);
        let shutter = Button::new("camera-take-picture")
            .accessibility_label(words.camera_take_picture())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(44.))
            .mx(space::S1)
            .rounded_full()
            .bg(gpui_kit::white())
            // Over a light toolbar the white needs an edge.
            .border_1()
            .border_color(colors.line)
            .focus_visible(|style| style.shadow(focused.clone()))
            .when(!can_take, |button| button.opacity(0.4))
            .child(
                div()
                    .size(px(34.))
                    .rounded_full()
                    .border_2()
                    .border_color(gpui_kit::rgb(0x18181b)),
            )
            .when(can_take, |button| {
                button.on_click(
                    cx.listener(|this, _, window, cx| this.take_picture(&TakePicture, window, cx)),
                )
            });
        let record_label = match (recorded.is_some(), allowed) {
            (true, _) => words.camera_stop_recording(),
            (false, true) => words.camera_record(),
            (false, false) => words.camera_recording_not_allowed(name),
        };
        let recording_color = colors.danger;
        let record = Button::new("camera-record")
            .accessibility_label(record_label)
            .aria_toggled(match recorded.is_some() {
                true => Toggled::True,
                false => Toggled::False,
            })
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(space::S2)
            .h(sizes::CONTROL)
            .min_w(sizes::CONTROL)
            .px(space::S2)
            .rounded(theme.radius.md)
            .focus_visible(|style| style.shadow(focused))
            .when(allowed || recorded.is_some(), |button| {
                button
                    .hover(|style| style.bg(colors.hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_recording(&ToggleRecording, window, cx)
                    }))
            })
            .map(|button| match recorded {
                Some(recorded) => button
                    .child(div().size(px(12.)).rounded(px(3.)).bg(recording_color))
                    .child(
                        div()
                            .text_size(text::CONTROL)
                            .text_color(colors.text)
                            .child(words.camera_recorded(clock(recorded))),
                    ),
                None => button.child(
                    div()
                        .size(px(14.))
                        .rounded_full()
                        .bg(recording_color)
                        .when(!allowed, |dot| dot.opacity(0.35)),
                ),
            });
        Toolbar::new("camera-toolbar")
            .aria_label(SharedString::from(words.camera_controls()))
            .occlude()
            .flex()
            .items_center()
            .gap(space::S1)
            .p(space::S1)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::CONTROL)
            .text_color(colors.text)
            .when(several, |bar| {
                bar.child(self.camera_menu.clone()).child(separator(cx))
            })
            .child(shutter)
            .child(record)
            .child(separator(cx))
            .child(
                toggle(
                    "camera-whole-picture",
                    Icon::WholePicture,
                    words.camera_whole_picture(),
                    self.whole,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_whole_picture(&ToggleWholePicture, window, cx)
                })),
            )
            .child(
                IconButton::new(
                    "camera-full-screen",
                    if full_screen {
                        Icon::ExitFullScreen
                    } else {
                        Icon::FullScreen
                    },
                    if full_screen {
                        words.remote_exit_fullscreen()
                    } else {
                        words.remote_fullscreen()
                    },
                )
                .on_click(|_, window, _| window.toggle_fullscreen()),
            )
            .into_any_element()
    }

    /// What became of a picture or a recording, or that the connection is coming back.
    fn notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.session.read(cx);
        let words = messages(cx);
        let (said, path) = match (session.phase(), session.notice()) {
            (Phase::Reconnecting, _) => {
                (words.camera_reconnecting(self.device.name.as_ref()), None)
            }
            (_, Some(notice)) => (
                match notice.said {
                    Said::PictureSaved => words.camera_picture_saved(),
                    Said::PictureNotSaved => words.camera_picture_not_saved(),
                    Said::RecordingSaved => words.camera_recording_saved(),
                    Said::RecordingPartial => words.camera_recording_partial(),
                    Said::RecordingNotSaved => words.camera_recording_not_saved(),
                },
                notice.path.clone(),
            ),
            _ => return None,
        };
        let icon = match session.phase() {
            Phase::Reconnecting => Icon::Warning,
            _ => match session.notice().map(|notice| notice.said.saved()) {
                Some(true) => Icon::Check,
                _ => Icon::Warning,
            },
        };
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let show = path.map(|path| {
            TextButton::new("camera-show", words.camera_show(), ButtonKind::Ghost).on_click(
                move |_, _, cx| {
                    if path.exists() {
                        cx.reveal_path(&path)
                    } else if let Some(folder) = path.parent() {
                        cx.open_with_system(folder)
                    }
                },
            )
        });
        Some(
            div()
                .id("camera-notice")
                .role(Role::Status)
                .occlude()
                .flex()
                .items_center()
                .gap(space::S2)
                .max_w(px(520.))
                .min_h(sizes::CONTROL)
                .pl(space::S3)
                .pr(space::S1)
                .rounded(theme.radius.lg)
                .bg(colors.overlay)
                .shadow(theme.float())
                .text_size(text::BODY)
                .text_color(colors.text)
                .child(icon.render(sizes::ICON_TAB, colors.text_secondary))
                .child(div().py(space::S2).pr(space::S2).child(said))
                .children(show)
                .into_any_element(),
        )
    }

    /// Why there is no picture, and what can be done.
    fn ending(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let words = messages(cx);
        let name = self.device.name.as_ref();
        let (title, body, retry) = match self.session.read(cx).phase() {
            Phase::Connecting => (words.camera_connecting(name), String::new(), false),
            Phase::Waiting => (
                words.desktop_waiting(name),
                words.desktop_waiting_help(name),
                false,
            ),
            Phase::NoCamera => (
                words.camera_no_camera_title(name),
                words.camera_no_camera_help(name),
                true,
            ),
            Phase::Stopped => (
                words.camera_stopped_title(name),
                words.camera_stopped_help(),
                true,
            ),
            Phase::Ended(ending) => {
                let wording = ending.wording(Service::Camera, name, words);
                (wording.title, wording.body, wording.retry)
            }
            Phase::Live | Phase::Reconnecting => return None,
        };
        let ended = !matches!(
            self.session.read(cx).phase(),
            Phase::Connecting | Phase::Waiting
        );
        let mut card = StatusCard::new("camera-ending", Icon::Camera, title).body(body);
        if ended {
            card = card.button(
                TextButton::new(
                    "camera-close",
                    words.camera_close_tab(),
                    ButtonKind::Secondary,
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx)),
            );
        }
        if retry {
            card = card.button(
                TextButton::new(
                    "camera-retry",
                    words.camera_try_again(),
                    ButtonKind::Primary,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session.update(cx, |session, cx| session.retry(cx))
                })),
            );
        }
        Some(div().absolute().inset_0().child(card).into_any_element())
    }
}

fn camera_entries(tab: &gpui_kit::WeakEntity<CameraTab>, cx: &App) -> Vec<MenuEntry> {
    let Some(session) = tab.upgrade().map(|tab| tab.read(cx).session.clone()) else {
        return Vec::new();
    };
    let session = session.read(cx);
    let chosen = session.chosen().map(|camera| camera.id.clone());
    session
        .cameras()
        .iter()
        .map(|camera| {
            let id = camera.id.clone();
            let tab = tab.clone();
            MenuItem::new(camera::camera_name(camera), move |_, cx| {
                tab.update(cx, |tab, cx| {
                    if !tab.sample {
                        tab.session
                            .update(cx, |session, cx| session.choose(&id, cx));
                    }
                })
                .ok();
            })
            .checked(chosen.as_deref() == Some(camera.id.as_str()))
            .into_entry()
        })
        .collect()
}

/// Where a picture `picture` pixels big is drawn in `area`: centred, whole or cropped to
/// fill it.
pub fn placement(
    picture: gpui_kit::Size<u32>,
    area: Bounds<Pixels>,
    whole: bool,
) -> Bounds<Pixels> {
    if picture.width == 0 || picture.height == 0 {
        return Bounds::new(area.center(), gpui_kit::Size::default());
    }
    let across = f32::from(area.size.width) / picture.width as f32;
    let down = f32::from(area.size.height) / picture.height as f32;
    let scale = match whole {
        true => across.min(down),
        false => across.max(down),
    };
    let shown = size(
        px(picture.width as f32 * scale),
        px(picture.height as f32 * scale),
    );
    let origin = point(
        area.origin.x + (area.size.width - shown.width) / 2.,
        area.origin.y + (area.size.height - shown.height) / 2.,
    );
    Bounds::new(origin, shown)
}

/// How long a recording has run, as a clock reads: 0:42, or 1:02:03 past the hour.
fn clock(recorded: Duration) -> String {
    let seconds = recorded.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        hours => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

fn separator(cx: &App) -> impl IntoElement {
    div()
        .mx(space::S1)
        .w(px(1.))
        .h(px(20.))
        .bg(Theme::get(cx).colors.line)
}

/// An icon button that is on or off, drawn filled while it is on.
fn toggle(id: impl Into<ElementId>, icon: Icon, label: String, on: bool, cx: &App) -> Button {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let focused = theme.focus_ring(colors.overlay);
    let (background, foreground) = match on {
        true => (colors.selected, colors.text),
        false => (gpui_kit::transparent_black(), colors.text_muted),
    };
    Button::new(id)
        .accessibility_label(label)
        .aria_toggled(match on {
            true => Toggled::True,
            false => Toggled::False,
        })
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(sizes::CONTROL)
        .rounded(theme.radius.md)
        .bg(background)
        .hover(|style| style.bg(colors.hover))
        .focus_visible(|style| style.shadow(focused))
        .child(icon.render(sizes::ICON_TAB, foreground))
}

/// A room, for the samples: a wall, a floor, a window and a lamp's glow.
fn sample_picture(picture: gpui_kit::Size<u32>) -> Vec<u8> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let mut pixels = vec![0; width * height * 4];
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (index % width, index / width);
        let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
        let window = (0.09..0.34).contains(&fx) && (0.16..0.6).contains(&fy);
        let frame = (0.08..0.35).contains(&fx) && (0.15..0.61).contains(&fy);
        let glow = ((fx - 0.5).powi(2) * 3. + (fy - 0.3).powi(2) * 5.).sqrt();
        let (r, g, b) = if window {
            (116., 140., 156.)
        } else if frame {
            (45., 41., 37.)
        } else if fy > 0.65 {
            (74., 66., 58.)
        } else {
            let light = (1. - glow).max(0.) * 40.;
            (59. + light, 53. + light * 0.9, 48. + light * 0.6)
        };
        pixel.copy_from_slice(&[b as u8, g as u8, r as u8, 255]);
    }
    pixels
}

impl Focusable for CameraTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabItem for CameraTab {
    fn label(&self, _: &App) -> SharedString {
        self.device.name.clone()
    }

    fn icon(&self, _: &App) -> Icon {
        Icon::Camera
    }

    fn presence(&self, cx: &App) -> Option<Tone> {
        Some(match self.session.read(cx).phase() {
            Phase::Live => Tone::Ok,
            Phase::Connecting | Phase::Waiting | Phase::Reconnecting => Tone::Waiting,
            Phase::NoCamera | Phase::Stopped | Phase::Ended(_) => Tone::Idle,
        })
    }

    fn surface(&self) -> Surface {
        Surface::Stage
    }
}

impl Render for CameraTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phase = self.session.read(cx).phase();
        let live = matches!(phase, Phase::Live | Phase::Reconnecting);
        let picture = self.picture();
        let toolbar = live.then(|| self.toolbar(window, cx));
        let notice = self.notice(cx);
        let ending = self.ending(cx);
        let words = messages(cx);
        let region = SharedString::from(words.camera_region(self.device.name.as_ref()));
        let picture_label = self.session.read(cx).chosen().map(|camera| {
            SharedString::from(words.camera_picture(camera::camera_name(camera).as_ref()))
        });
        let colors = &Theme::get(cx).colors;
        div()
            .id("camera")
            .key_context("Camera")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::take_picture))
            .on_action(cx.listener(Self::toggle_recording))
            .on_action(cx.listener(Self::toggle_whole_picture))
            .role(Role::Region)
            .aria_label(region)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(colors.stage)
            .text_color(colors.text)
            .child(
                div()
                    .id("camera-picture")
                    .role(Role::Image)
                    .when_some(picture_label, |div, label| div.aria_label(label))
                    .absolute()
                    .inset_0()
                    .child(picture),
            )
            .when_some(notice, |root, notice| {
                root.child(
                    div()
                        .absolute()
                        .top(space::S3)
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(notice),
                )
            })
            .when_some(toolbar, |root, toolbar| {
                root.child(
                    div()
                        .absolute()
                        .bottom(space::S4)
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(toolbar),
                )
            })
            .children(ending)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext, bounds, size};

    use super::*;
    use crate::{computers::Sample as Devices, engine::Engine, platform::Platform, theme::Scheme};

    /// The Camera tab in `sample`'s state, on the canvas's first computer.
    fn tab(sample: Sample, cx: &mut TestAppContext) -> (Entity<CameraTab>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            let engine = cx.new(|_| Engine::sample(Devices::List));
            Engine::set_global(engine, cx);
        });
        let device = match Devices::List.devices() {
            crate::computers::Devices::Ready(list) => list[0].clone(),
            _ => unreachable!("the list sample has computers"),
        };
        let (tab, cx) =
            cx.add_window_view(|window, cx| CameraTab::sample(device, sample, window, cx));
        cx.update(|window, cx| {
            let focus = tab.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        (tab, cx)
    }

    #[gpui_kit::test]
    fn the_whole_picture_shows_until_it_is_cropped_to_fill(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Live, cx);
        // A square tab, so the wide picture is cropped at its sides to fill it.
        cx.simulate_resize(size(px(800.), px(800.)));
        cx.run_until_parked();
        let drawn = |cx: &mut VisualTestContext| tab.read_with(cx, |tab, _| tab.drawn.get());
        let whole = drawn(cx).expect("the sample's picture is drawn");
        cx.dispatch_action(ToggleWholePicture);
        cx.run_until_parked();
        let filled = drawn(cx).expect("the picture is drawn cropped");
        assert!(
            filled.size.width > whole.size.width || filled.size.height > whole.size.height,
            "cropped, the picture grows to fill the tab: {whole:?} became {filled:?}"
        );
        cx.dispatch_action(ToggleWholePicture);
        cx.run_until_parked();
        assert_eq!(drawn(cx), Some(whole));
    }

    #[gpui_kit::test]
    fn an_ending_shows_no_toolbar_and_lets_go_of_the_picture(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Ended(Ending::NotShared), cx);
        assert!(tab.read_with(cx, |tab, _| tab.picture.is_none()));
        assert_eq!(tab.read_with(cx, |tab, _| tab.drawn.get()), None);
    }

    #[test]
    fn a_picture_is_centred_whole_or_cropped_to_fill() {
        let area = bounds(point(px(0.), px(0.)), size(px(1000.), px(1000.)));
        let picture = size(1600, 900);
        assert_eq!(
            placement(picture, area, true),
            bounds(point(px(0.), px(218.75)), size(px(1000.), px(562.5)))
        );
        // Cropped, the picture is as tall as the area and overhangs both sides alike.
        let filled = placement(picture, area, false);
        assert!((f32::from(filled.size.height) - 1000.).abs() < 0.01);
        assert!((f32::from(filled.origin.x) + 388.889).abs() < 0.01);
    }

    #[test]
    fn a_recording_reads_as_a_clock() {
        assert_eq!(clock(Duration::from_secs(42)), "0:42");
        assert_eq!(clock(Duration::from_secs(605)), "10:05");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
    }
}
