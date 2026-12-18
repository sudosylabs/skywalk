// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! This Mac as a host: the displays it captures and their cursor, and the VideoToolbox
//! codecs it offers. Showing another computer's pictures is [`crate::viewer`]'s.
// trace: records every ignored failure
use crate::viewer::{CursorImage, CursorUpdate};
use crate::{FfiError, SkywalkCore};
use skywalk::Core;
#[cfg(test)]
use skywalk::EncodedFrame;
#[cfg(test)]
use skywalk_media::{EncodeParams, RawFrame, VideoEncoder};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

fn probe_caps() -> Result<skywalk::VideoCodecCaps, FfiError> {
    skywalk_macos::probe_h264().map_err(|_| FfiError::Unsupported {
        message: "VideoToolbox H.264 is unavailable on this Mac".into(),
    })
}

/// Refresh all installed backends together. Starting capture must preserve the
/// software capabilities that service admission negotiated at engine startup.
pub(crate) fn probe_all_codecs() -> Result<skywalk::VideoCodecCaps, FfiError> {
    combine_codecs(
        probe_caps().unwrap_or_default(),
        skywalk_media::probe_software_codecs(),
        skywalk_macos::probe_hevc(),
    )
}

fn combine_codecs(
    mut caps: skywalk::VideoCodecCaps,
    software: Vec<skywalk::CodecSupport>,
    native: skywalk::CodecSupport,
) -> Result<skywalk::VideoCodecCaps, FfiError> {
    caps.additional = software;
    if native.encode && native.decode {
        if let Some(hevc) = caps
            .additional
            .iter_mut()
            .find(|c| c.codec == skywalk::VideoCodec::H265)
        {
            *hevc = native;
        }
    }
    if caps.can_encode() && (caps.max_width == 0 || caps.max_height == 0) {
        caps.max_width = 4096;
        caps.max_height = 4096;
    }
    if caps.can_encode() || caps.can_decode() {
        Ok(caps)
    } else {
        Err(FfiError::Unsupported {
            message: "No video backend is available".into(),
        })
    }
}

/// Start both H.264 profiles alongside opening the encrypted store. The
/// installation thread checks the other codecs before joining that worker.
/// The scope also joins it when opening fails before registration.
pub(super) fn startup_adapters<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
) -> impl FnMut(&SkywalkCore, crate::native::Adapter) -> Result<(), FfiError> + 'scope {
    let mut probe = std::thread::Builder::new()
        .name("video-codecs".into())
        .spawn_scoped(scope, probe_caps)
        .ok();
    move |core, adapter| {
        if matches!(adapter, crate::native::Adapter::Video) {
            if let Some(worker) = probe.take() {
                core.prepare_window_decoders()?;
                let software = skywalk_media::probe_software_codecs();
                let overlap = !worker.is_finished();
                let mut hevc = skywalk_macos::probe_hevc();
                let mut h264 = worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    .unwrap_or_default();
                // Limited hardware sessions can make one concurrent probe
                // decline or fall back to software. Retry it once alone.
                if overlap && !h264.hardware {
                    h264 = probe_caps().unwrap_or(h264);
                }
                if overlap && !hevc.hardware {
                    let retry = skywalk_macos::probe_hevc();
                    if retry.encode && retry.decode {
                        hevc = retry;
                    }
                }
                let caps = combine_codecs(h264, software, hevc)?;
                return core
                    .inner
                    .set_video_codecs(caps)
                    .map_err(crate::error::map_error);
            }
        }
        // Thread creation can fail. The usual synchronous installation
        // does the same checks before publishing the offer.
        core.install_adapter(adapter)
    }
}

/// Display hosts share the engine's codec offer. Retry partial probes so
/// a temporary encoder failure at launch does not persist for the session.
fn ensure_display_codecs(
    core: &Core,
    probe: impl FnOnce() -> Result<skywalk::VideoCodecCaps, FfiError>,
) -> Result<(), FfiError> {
    let caps = core.video_codecs().map_err(crate::error::map_error)?;
    if caps.device == "videotoolbox"
        && caps.hardware
        && caps
            .additional
            .iter()
            .any(|c| c.codec == skywalk::VideoCodec::H265 && c.hardware)
        && caps.encode_baseline
        && caps.decode_baseline
        && caps.encode_high
        && caps.decode_high
        && skywalk::VideoCodec::ALL
            .iter()
            .all(|&codec| caps.supports_encode(codec) && caps.supports_decode(codec))
    {
        return Ok(());
    }
    core.set_video_codecs(probe()?)
        .map_err(crate::error::map_error)
}

impl SkywalkCore {
    pub fn prepare_mac_video(&self) -> Result<(), FfiError> {
        let caps = probe_all_codecs()?;
        self.inner
            .set_cursor_receiver(true)
            .map_err(crate::error::map_error)?;
        self.inner
            .set_video_codecs(caps)
            .map_err(crate::error::map_error)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn installation_registers_the_completed_video_probe() {
        let core = super::SkywalkCore::create_loopback_for_test().unwrap();
        std::thread::scope(|scope| {
            let mut install = super::startup_adapters(scope);
            install(&core, crate::native::Adapter::Video).unwrap();
            let caps = core.inner.video_codecs().unwrap();
            assert!(caps.encode_high && caps.decode_high);
            assert!(caps
                .additional
                .iter()
                .any(|entry| entry.codec == skywalk::VideoCodec::Av1));
        });
    }

    #[test]
    fn display_start_reuses_a_complete_offer_but_retries_partial_probes() {
        let core = super::SkywalkCore::create_loopback_for_test().unwrap();
        let mut complete = skywalk::VideoCodecCaps::h264_full(4096, 4096, "videotoolbox");
        complete.hardware = true;
        complete.additional = skywalk::VideoCodec::ALL
            .into_iter()
            .filter(|&codec| codec != skywalk::VideoCodec::H264)
            .map(|codec| skywalk::CodecSupport {
                codec,
                encode: true,
                decode: true,
                hardware: codec == skywalk::VideoCodec::H265,
            })
            .collect();
        let mut partial = complete.clone();
        partial.decode_high = false;
        core.inner.set_video_codecs(partial).unwrap();
        super::ensure_display_codecs(&core.inner, || Ok(complete.clone())).unwrap();
        assert_eq!(core.inner.video_codecs().unwrap(), complete);
        super::ensure_display_codecs(&core.inner, || panic!("duplicate probe")).unwrap();
        let mut partial = complete.clone();
        partial.additional[0].encode = false;
        core.inner.set_video_codecs(partial).unwrap();
        super::ensure_display_codecs(&core.inner, || Ok(complete.clone())).unwrap();
        assert_eq!(core.inner.video_codecs().unwrap(), complete);
    }

    #[test]
    fn mac_video_probe_uses_synthetic_pixels() {
        let caps = super::probe_caps().unwrap();
        assert!(caps.can_encode() && caps.can_decode());
        assert!(caps.encode_high);
        assert_eq!(caps.device, "videotoolbox");
    }
}

/// Sharing configuration with a capture resource opened for each Desktop instance.
/// Dropping it retires capture; peer and service teardown is owned by the caller.
pub struct MacHost {
    started: Arc<AtomicBool>,
    core: Arc<Core>,
    display_id: u64,
    capture_size: (u16, u16),
    logical_size: (u16, u16),
    stop: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    cursor: Mutex<HostCursorState>,
}

#[derive(Default)]
struct HostCursorState {
    state: Option<skywalk::CursorState>,
}

#[cfg(test)]
struct HostTarget {
    id: u64,
    generation: u64,
}
#[cfg(test)]
impl HostTarget {
    fn stamp(&self) -> (u64, u64) {
        (self.id, self.generation)
    }
    fn close(&self, core: &Core) {
        skywalk::ignored!(
            skywalk::trace::HOSTING,
            "a hosted service already gone needs no close",
            core.close_hosted_service(self.id, self.generation)
        );
    }
}
#[cfg(test)]
fn host_target(core: &Core) -> Option<HostTarget> {
    let info = core
        .hosted_services()
        .ok()?
        .into_iter()
        .filter(|s| s.kind == skywalk::ServiceKind::Desktop)
        .find_map(|s| core.hosted_desktop_info(s.id, s.generation).ok())?;
    Some(HostTarget {
        id: info.service.id,
        generation: info.service.generation,
    })
}

struct MacCaptureDescriptor {
    width: u16,
    height: u16,
    cursor: bool,
}
impl skywalk::HostCapture for MacCaptureDescriptor {
    fn monitor(&self) -> (u16, u16) {
        (self.width, self.height)
    }
    fn separate_cursor(&self) -> bool {
        self.cursor
    }
    /// The shared capture makes them ([`skywalk_media::StillEncoder`]).
    fn stills(&self) -> bool {
        true
    }
}

impl MacHost {
    pub fn is_started(&self) -> bool {
        self.started.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire)
    }
    /// Cursor updates never inject input. Retain a shape across position-only
    /// samples and resend it when a new hosted generation negotiates metadata.
    pub fn update_cursor(&self, update: CursorUpdate) -> Result<(), FfiError> {
        if self.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        publish_host_cursor(
            &self.core,
            self.display_id,
            self.capture_size,
            self.logical_size,
            &self.cursor,
            update,
        )
    }
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(worker) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if worker.join().is_err() {
                tracing::warn!(target: skywalk::trace::CAPTURE, "a capture worker panicked");
            }
        }
    }
}
impl Drop for MacHost {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Advertise {
    HostedDisplay,
    SharedTopology,
}

impl Advertise {
    fn displays(self, id: u64, mut list: Vec<skywalk::DisplayInfo>) -> Vec<skywalk::DisplayInfo> {
        if self == Self::HostedDisplay {
            list.retain(|display| display.id == id);
        }
        list
    }
}

impl SkywalkCore {
    /// Call only after the user enables sharing and grants Screen Recording.
    /// Input coordinates use main-display logical points. Capture dimensions
    /// use backing pixels so Retina detail is preserved before encoding.
    /// Each call opens one display; concurrent hosts share the session and
    /// topology; retirement stops capture without disconnecting service peers.
    pub fn mac_host(
        &self,
        display_id: u32,
        width: u16,
        height: u16,
        pixel_width: u16,
        pixel_height: u16,
        cursor_supported: bool,
    ) -> Result<MacHost, FfiError> {
        self.open_display_host(
            MainDisplay {
                id: display_id,
                width,
                height,
                pixel_width,
                pixel_height,
            },
            cursor_supported,
            Advertise::SharedTopology,
        )
    }

    fn open_display_host(
        &self,
        display: MainDisplay,
        cursor_supported: bool,
        advertise: Advertise,
    ) -> Result<MacHost, FfiError> {
        let MainDisplay {
            id: display_id,
            width,
            height,
            pixel_width,
            pixel_height,
        } = display;
        if display_id == 0 {
            return Err(FfiError::InvalidSetting {
                message: "a display id is invalid".into(),
            });
        }
        if width < 2 || height < 2 || pixel_width < 2 || pixel_height < 2 {
            return Err(FfiError::InvalidSetting {
                message: "No main display is available".into(),
            });
        }
        // Viewers draw the pointer only while macOS still names its shape;
        // otherwise it stays in the picture.
        let cursor_supported = cursor_supported && skywalk_macos::system_pointer().image.is_some();
        let core = Arc::clone(&self.inner);
        let stop = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let worker_started = started.clone();
        let error = Arc::new(Mutex::new(None));
        let worker_core = Arc::clone(&core);
        let worker_stop = Arc::clone(&stop);
        let worker_error = Arc::clone(&error);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let run = move || {
            let opened = (|| {
                let plan = mac_capture_plan(display_id, pixel_width, pixel_height)?;
                let plan = skywalk_macos::ScreenPlan::from_capture(&plan).map_err(|_| {
                    FfiError::Unsupported {
                        message: "This display cannot be captured".into(),
                    }
                })?;
                ensure_display_codecs(&worker_core, probe_all_codecs)?;
                publish_mac_topology(&worker_core, display, advertise)?;
                if worker_stop.load(Ordering::Acquire) {
                    return Err(FfiError::Unsupported {
                        message: "Screen sharing did not start in time".into(),
                    });
                }
                let registration = worker_core
                    .register_capture(
                        Box::new(MacCaptureDescriptor {
                            width,
                            height,
                            cursor: cursor_supported,
                        }),
                        skywalk::CaptureSharing::Displays,
                    )
                    .map_err(crate::error::map_error)?;
                Ok::<_, FfiError>((plan, registration))
            })();
            let (plan, _registration) = match opened {
                Ok(plan) => {
                    if ready_tx.send(Ok(())).is_err() {
                        return;
                    }
                    plan
                }
                Err(error) => {
                    skywalk::ignored!(
                        skywalk::trace::CAPTURE,
                        "the opener stopped waiting for the capture",
                        ready_tx.send(Err(error))
                    );
                    return;
                }
            };
            // Restarts in a row whose capture never started.
            let mut failed_starts = 0;
            let mut backoff = crate::backoff::Backoff::default();
            while !worker_stop.load(Ordering::Acquire) {
                let pending = worker_core.video_targets().unwrap_or_default();
                if pending.is_empty() {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                *worker_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Err(error) = publish_mac_topology(&worker_core, display, advertise) {
                    *worker_error.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(error.to_string());
                    backoff.wait(&worker_stop);
                    continue;
                }
                // One OS stream for the requested display. A viewer who selected
                // another id gets no frames from this stream. A second display
                // is another owner and is not opened by this thread.
                let startup = match worker_core.desktop_capture_startup(
                    u64::from(display_id),
                    worker_stop.clone(),
                    Duration::from_secs(15),
                ) {
                    Ok(startup) => startup,
                    Err(skywalk::Error::NoSession) => continue,
                    Err(error) => {
                        *worker_error.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(error.to_string());
                        break;
                    }
                };
                let result = (|| -> Result<(), skywalk_media::PublishError> {
                    let capture = skywalk_macos::ScreenCapture::start_display(
                        &plan,
                        Some(display_id),
                        &startup,
                    )?;
                    worker_started.store(true, Ordering::Release);
                    let served = AtomicBool::new(false);
                    std::thread::scope(|scope| {
                        if cursor_supported {
                            scope.spawn(|| {
                                follow_pointer(
                                    &worker_core,
                                    u64::from(display_id),
                                    (pixel_width, pixel_height),
                                    (width, height),
                                    &served,
                                );
                            });
                        }
                        let result = skywalk_macos::serve_shared(
                            &capture,
                            &worker_core,
                            &worker_stop,
                            true,
                            u64::from(display_id),
                        );
                        served.store(true, Ordering::Release);
                        result
                    })
                })();
                let capture_started = worker_started.swap(false, Ordering::AcqRel);
                if result.is_err()
                    && !worker_stop.load(Ordering::Acquire)
                    && !startup.is_cancelled()
                {
                    failed_starts = if capture_started {
                        0
                    } else {
                        failed_starts + 1
                    };
                    let loss = capture_loss(skywalk_macos::screen_capture_allowed(), failed_starts);
                    let message = match loss {
                        CaptureLoss::Restart => "Screen sharing stopped unexpectedly and is restarting.",
                        CaptureLoss::Permission => "Screen Recording is off for VniLink. Turn it on in System Settings, then connect again.",
                        CaptureLoss::Failed => "Screen sharing could not restart. Try connecting again.",
                    };
                    *worker_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message.into());
                    match loss {
                        CaptureLoss::Restart => {}
                        CaptureLoss::Permission => {
                            skywalk::ignored!(
                                skywalk::trace::CAPTURE,
                                "a permission report to a shut-down engine is moot",
                                worker_core.report_os_permission(
                                    skywalk::availability::Capability::DesktopView,
                                    true,
                                )
                            );
                            fail_display_viewers(
                                &worker_core,
                                u64::from(display_id),
                                skywalk::StreamFailure::Permission,
                            );
                        }
                        CaptureLoss::Failed => {
                            failed_starts = 0;
                            fail_display_viewers(
                                &worker_core,
                                u64::from(display_id),
                                skywalk::StreamFailure::Capture,
                            );
                        }
                    }
                    // A capture that started and then ended is a first failure;
                    // one that never started lengthens the wait.
                    if capture_started {
                        backoff.reset();
                    }
                    backoff.wait(&worker_stop);
                } else {
                    failed_starts = 0;
                    backoff.reset();
                }
            }
        };
        let worker = std::thread::Builder::new()
            .name("skywalk-macos-host".into())
            .spawn(run)
            .map_err(|_| FfiError::Unsupported {
                message: "The screen capture worker could not start".into(),
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(())) => Ok(MacHost {
                started,
                core,
                display_id: u64::from(display_id),
                capture_size: (pixel_width, pixel_height),
                logical_size: (width, height),
                stop,
                error,
                worker: Mutex::new(Some(worker)),
                cursor: Mutex::new(HostCursorState::default()),
            }),
            result => {
                stop.store(true, Ordering::Release);
                // If the OS is still opening, let that worker release its stream
                // when ready_tx observes that the receiver is gone.
                Err(match result {
                    Ok(Err(error)) => error,
                    _ => FfiError::Unsupported {
                        message: "Screen sharing did not start in time".into(),
                    },
                })
            }
        }
    }
    /// Close every hosted Desktop owner without disconnecting its parent or
    /// touching sibling Files/Terminal owners. Capture stop is separate.
    pub fn stop_mac_desktop_sharing(&self) -> Result<(), FfiError> {
        for service in self
            .inner
            .hosted_services()
            .map_err(crate::error::map_error)?
        {
            if service.kind == skywalk::ServiceKind::Desktop {
                match self
                    .inner
                    .close_hosted_service(service.id, service.generation)
                {
                    Ok(()) | Err(skywalk::Error::NoSession | skywalk::Error::StaleSession) => {}
                    Err(error) => return Err(crate::error::map_error(error)),
                }
            }
        }
        Ok(())
    }
    /// Source-scoped capture failure. Keeps healthy Desktop owners and every
    /// neutral parent/Files owner alive; the failure includes its display id.
    pub fn fail_mac_display(&self, display_id: u32, message: String) -> Result<(), FfiError> {
        self.inner
            .fail_desktop_source(u64::from(display_id), &message)
            .map_err(crate::error::map_error)
    }
    /// Explicit user action; Accessibility is preflighted by the Swift UI.
    pub fn enable_mac_input(&self) -> Result<(), FfiError> {
        self.inner
            .enable_os_input()
            .map_err(crate::error::map_error)
    }
}

pub use skywalk_macos::{main_display, MainDisplay};

impl SkywalkCore {
    /// Hosts `display` for paired computers, with the pointer sent apart so viewers draw it
    /// themselves; see [`SkywalkCore::mac_host`]. Call only once Screen Recording is allowed.
    pub fn host_display(&self, display: MainDisplay) -> Result<MacHost, FfiError> {
        self.open_display_host(display, true, Advertise::HostedDisplay)
    }
}

#[cfg(test)]
mod viewer_tests {
    use super::*;
    use skywalk::SessionPhase;
    struct Desktop;
    impl skywalk::HostDesktop for Desktop {
        fn apply(&mut self, _: skywalk::InputEvent) -> Result<(), skywalk::Error> {
            Ok(())
        }
        fn monitor(&self) -> (u16, u16) {
            (64, 64)
        }
    }
    fn core() -> SkywalkCore {
        let core = SkywalkCore {
            inner: Arc::new(
                Core::start(skywalk::CoreConfig {
                    listen: skywalk::Listen::Loopback,
                    relay: skywalk::RelaySettings::custom(vec![skywalk::CustomRelay::new(
                        "http://127.0.0.1:9",
                    )
                    .unwrap()])
                    .unwrap(),
                    ..skywalk::CoreConfig::default()
                })
                .unwrap(),
            ),
            previews: Mutex::new(std::collections::HashMap::new()),
            next_preview: std::sync::atomic::AtomicU64::new(1),
            audio_coordinator: std::sync::Arc::new(crate::audio_native::AudioCoordinator::default()),
        };
        crate::unattended(&core);
        core
    }
    #[test]
    fn last_capture_retirement_preserves_files_parent() {
        let host = core();
        let controller = core();
        host.start_hosting().unwrap();
        controller
            .accept_invitation(host.create_invitation(60).unwrap())
            .unwrap();
        host.accept_invitation(controller.create_invitation(60).unwrap())
            .unwrap();
        host.set_desktop_sharing(true, false, false, true).unwrap();
        let parent = controller
            .begin_connect_services(host.endpoint_id())
            .unwrap();
        crate::wait::session_active(&controller, parent.id);
        let parent = controller.controller_session(parent.id).unwrap();
        let files = controller
            .attach_controller_service(parent.id, parent.generation, crate::FfiServiceKind::Files)
            .unwrap();
        let kept = controller
            .service_lease(files.id, files.generation)
            .unwrap();
        let incoming = host
            .inner
            .hosted_sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.phase == SessionPhase::Active)
            .unwrap();
        let replacement = || {
            host.inner
                .register_capture(
                    Box::new(MacCaptureDescriptor {
                        width: 1920,
                        height: 1080,
                        cursor: false,
                    }),
                    skywalk::CaptureSharing::Displays,
                )
                .unwrap()
        };
        let capture = replacement();
        let other_display = replacement();
        assert!(Arc::ptr_eq(&capture, &other_display));
        drop(capture);
        assert!(host.inner.capabilities().desktop_capture);
        drop(other_display);
        assert!(!host.inner.capabilities().desktop_capture);
        let phase = host
            .inner
            .hosted_sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == incoming.id)
            .map(|s| s.phase);
        assert_eq!(
            phase,
            Some(SessionPhase::Active),
            "capture replacement must preserve the neutral Files parent; files_cancelled={}",
            kept.is_cancelled()
        );
        let reopened = replacement();
        assert_eq!(
            host.inner
                .hosted_sessions()
                .unwrap()
                .into_iter()
                .find(|s| s.id == incoming.id)
                .unwrap()
                .phase,
            SessionPhase::Active
        );
        assert!(!kept.is_cancelled());
        drop(reopened);
        host.stop_hosted_session().unwrap();
        // Stopping is brief: the session may already be gone.
        let phase = host
            .inner
            .hosted_sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == incoming.id)
            .map(|s| s.phase);
        assert!(
            matches!(phase, None | Some(SessionPhase::Stopping)),
            "a stopped session is stopping or gone, not {phase:?}"
        );
    }
    #[test]
    fn sharing_disable_preserves_each_files_parent() {
        let host = core();
        let first = core();
        let second = core();
        host.prepare_mac_video().unwrap();
        host.inner.set_desktop(Box::new(Desktop)).unwrap();
        host.inner
            .set_capture(Box::new(skywalk_media::MonitorSize::new(64, 64)))
            .unwrap();
        let mut desktops = Vec::new();
        let mut files = Vec::new();
        host.start_hosting().unwrap();
        for viewer in [&first, &second] {
            viewer
                .accept_invitation(host.create_invitation(60).unwrap())
                .unwrap();
            host.accept_invitation(viewer.create_invitation(60).unwrap())
                .unwrap();
            host.set_desktop_sharing(true, true, false, true).unwrap();
            let parent = viewer.begin_connect_services(host.endpoint_id()).unwrap();
            crate::wait::session_active(viewer, parent.id);
            let parent = viewer.controller_session(parent.id).unwrap();
            let owner = viewer
                .attach_controller_service(
                    parent.id,
                    parent.generation,
                    crate::FfiServiceKind::Files,
                )
                .unwrap();
            files.push(viewer.service_lease(owner.id, owner.generation).unwrap());
            viewer.prepare_mac_video().unwrap();
            let owner = viewer
                .attach_controller_service(
                    parent.id,
                    parent.generation,
                    crate::FfiServiceKind::Desktop,
                )
                .unwrap();
            desktops.push(
                viewer
                    .open_desktop_service(owner.id, owner.generation)
                    .unwrap(),
            );
        }
        assert_eq!(host.inner.hosted_sessions().unwrap().len(), 2);
        // AppModel's sharing-disable path after source stopAll().
        host.stop_mac_desktop_sharing().unwrap();
        assert_eq!(
            host.inner
                .hosted_services()
                .unwrap()
                .iter()
                .filter(|s| s.kind == skywalk::ServiceKind::Desktop
                    && s.phase == skywalk::ServicePhase::Active)
                .count(),
            0
        );
        assert!(files.iter().all(|lease| !lease.is_cancelled()));
        let phases: Vec<_> = host
            .inner
            .hosted_sessions()
            .unwrap()
            .into_iter()
            .map(|s| s.phase)
            .collect();
        assert!(
            phases.iter().all(|p| *p == SessionPhase::Active),
            "Desktop sharing toggle must preserve all neutral Files parents: {phases:?}"
        );
    }
    #[test]
    fn source_failure_preserves_healthy_desktop_and_files_parents() {
        let host = core();
        let first = core();
        let second = core();
        host.prepare_mac_video().unwrap();
        host.inner.set_desktop(Box::new(Desktop)).unwrap();
        host.inner
            .set_capture(Box::new(skywalk_media::MonitorSize::new(64, 64)))
            .unwrap();
        host.inner
            .set_topology(
                1,
                &[
                    skywalk::DisplayInfo {
                        id: 1,
                        origin_x: 0,
                        origin_y: 0,
                        width: 64,
                        height: 64,
                        rotation_deg: 0,
                        scale_percent: 100,
                        revision: 1,
                    },
                    skywalk::DisplayInfo {
                        id: 2,
                        origin_x: 64,
                        origin_y: 0,
                        width: 64,
                        height: 64,
                        rotation_deg: 0,
                        scale_percent: 100,
                        revision: 1,
                    },
                ],
            )
            .unwrap();
        let root_path = std::env::temp_dir().join(format!(
            "skywalk-v9-source-isolation-{}",
            host.endpoint_id()
        ));
        std::fs::create_dir(&root_path).unwrap();
        host.inner.enable_filesystem_access().unwrap();
        let shared =
            crate::tests::filesystem_location::FilesystemLocation::on(&host.inner, &root_path);
        let root_id = shared.root;
        let mut pipes = Vec::new();
        let mut desktops = Vec::new();
        let mut files = Vec::new();
        host.start_hosting().unwrap();
        for (display_id, viewer) in [(1, &first), (2, &second)] {
            viewer
                .accept_invitation(host.create_invitation(60).unwrap())
                .unwrap();
            host.accept_invitation(viewer.create_invitation(60).unwrap())
                .unwrap();
            host.set_desktop_sharing(true, true, false, true).unwrap();
            let parent = viewer.begin_connect_services(host.endpoint_id()).unwrap();
            crate::wait::session_active(viewer, parent.id);
            let parent = viewer.controller_session(parent.id).unwrap();
            let owner = viewer
                .attach_controller_service(
                    parent.id,
                    parent.generation,
                    crate::FfiServiceKind::Files,
                )
                .unwrap();
            files.push(viewer.service_lease(owner.id, owner.generation).unwrap());
            let pipe = viewer
                .open_files_service(owner.id, owner.generation)
                .unwrap();
            pipe.mkdir(root_id, shared.path(""), format!("before-{display_id}"))
                .unwrap();
            pipes.push((display_id, pipe));
            viewer.prepare_mac_video().unwrap();
            let owner = viewer
                .attach_controller_service(
                    parent.id,
                    parent.generation,
                    crate::FfiServiceKind::Desktop,
                )
                .unwrap();
            let desktop = viewer
                .open_desktop_service(owner.id, owner.generation)
                .unwrap();
            desktop.select_displays(vec![display_id]).unwrap();
            desktops.push(desktop);
        }
        assert_eq!(host.inner.hosted_sessions().unwrap().len(), 2);
        crate::wait::wait_until("the host to hold 2 display source(s)", || {
            host.inner
                .video_targets()
                .unwrap()
                .iter()
                .filter(|target| target.display_id != 0)
                .count()
                == 2
        });
        let failures = host.inner.subscribe().unwrap();
        let failed = host
            .inner
            .video_targets()
            .unwrap()
            .into_iter()
            .find(|t| t.display_id == 2)
            .unwrap();
        // The production supervisor's sourceFailed consumer uses this FFI
        // operation for open and runtime failures, never global sharing stop.
        host.fail_mac_display(2, "Display 2: secondary source failed".into())
            .unwrap();
        let services = host.inner.hosted_services().unwrap();
        let targets = host.inner.video_targets().unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].display_id, 1);
        assert_eq!(
            services
                .iter()
                .filter(|service| service.kind == skywalk::ServiceKind::Desktop
                    && service.phase == skywalk::ServicePhase::Active)
                .count(),
            1
        );
        crate::wait::event(&failures, "the terminal source-failure event", |event| {
            matches!(
                event,
                skywalk::CoreEvent::HostedServiceChanged { service }
                    if service.id == failed.id
                        && service.generation == failed.generation
                        && service.phase
                            == skywalk::ServicePhase::Failed(
                                "Display 2: secondary source failed".into(),
                            )
            )
            .then_some(())
        });
        assert!(files.iter().all(|lease| !lease.is_cancelled()));
        assert_eq!(
            services
                .iter()
                .filter(|service| service.kind == skywalk::ServiceKind::Files
                    && service.phase == skywalk::ServicePhase::Active)
                .count(),
            2
        );
        for (display_id, pipe) in &pipes {
            assert!(!pipe.is_cancelled());
            let page = pipe.list(root_id, shared.path(""), 0, 20).unwrap();
            assert_eq!(page.entries.len(), if *display_id == 1 { 2 } else { 3 });
            pipe.mkdir(root_id, shared.path(""), format!("after-{display_id}"))
                .unwrap();
        }
        assert_eq!(
            pipes[0]
                .1
                .list(root_id, shared.path(""), 0, 20)
                .unwrap()
                .entries
                .len(),
            4
        );
        let phases: Vec<_> = host
            .inner
            .hosted_sessions()
            .unwrap()
            .into_iter()
            .map(|s| s.phase)
            .collect();
        assert!(
            phases.iter().all(|p| *p == SessionPhase::Active),
            "Source failure must preserve all neutral Files parents: {phases:?}"
        );
        drop(pipes);
        host.shutdown();
        first.shutdown();
        second.shutdown();
        std::fs::remove_dir_all(root_path).unwrap();
    }
    #[test]
    fn unselected_source_failure_matches_actual_routing() {
        let host = core();
        let first = core();
        let second = core();
        host.prepare_mac_video().unwrap();
        host.inner.set_desktop(Box::new(Desktop)).unwrap();
        host.inner
            .set_capture(Box::new(skywalk_media::MonitorSize::new(64, 64)))
            .unwrap();
        host.inner
            .set_topology(
                1,
                &[
                    skywalk::DisplayInfo {
                        id: 1,
                        origin_x: 0,
                        origin_y: 0,
                        width: 64,
                        height: 64,
                        rotation_deg: 0,
                        scale_percent: 100,
                        revision: 1,
                    },
                    skywalk::DisplayInfo {
                        id: 2,
                        origin_x: 64,
                        origin_y: 0,
                        width: 64,
                        height: 64,
                        rotation_deg: 0,
                        scale_percent: 100,
                        revision: 1,
                    },
                ],
            )
            .unwrap();
        let root_path = std::env::temp_dir().join(format!(
            "skywalk-v9-source-isolation-{}",
            host.endpoint_id()
        ));
        std::fs::create_dir(&root_path).unwrap();
        host.inner.enable_filesystem_access().unwrap();
        let shared =
            crate::tests::filesystem_location::FilesystemLocation::on(&host.inner, &root_path);
        let root_id = shared.root;
        let mut pipes = Vec::new();
        let mut desktops = Vec::new();
        let mut files = Vec::new();
        host.start_hosting().unwrap();
        for (display_id, viewer) in [(1, &first), (2, &second)] {
            viewer
                .accept_invitation(host.create_invitation(60).unwrap())
                .unwrap();
            host.accept_invitation(viewer.create_invitation(60).unwrap())
                .unwrap();
            host.set_desktop_sharing(true, true, false, true).unwrap();
            let parent = viewer.begin_connect_services(host.endpoint_id()).unwrap();
            crate::wait::session_active(viewer, parent.id);
            let parent = viewer.controller_session(parent.id).unwrap();
            let owner = viewer
                .attach_controller_service(
                    parent.id,
                    parent.generation,
                    crate::FfiServiceKind::Files,
                )
                .unwrap();
            files.push(viewer.service_lease(owner.id, owner.generation).unwrap());
            let pipe = viewer
                .open_files_service(owner.id, owner.generation)
                .unwrap();
            pipe.mkdir(root_id, shared.path(""), format!("before-{display_id}"))
                .unwrap();
            pipes.push((display_id, pipe));
            viewer.prepare_mac_video().unwrap();
            let owner = viewer
                .attach_controller_service(
                    parent.id,
                    parent.generation,
                    crate::FfiServiceKind::Desktop,
                )
                .unwrap();
            let desktop = viewer
                .open_desktop_service(owner.id, owner.generation)
                .unwrap();
            if display_id == 2 {
                desktop.select_displays(vec![display_id]).unwrap();
            }
            desktops.push(desktop);
        }
        assert_eq!(host.inner.hosted_sessions().unwrap().len(), 2);
        crate::wait::wait_until("the host to hold 1 display source(s)", || {
            host.inner
                .video_targets()
                .unwrap()
                .iter()
                .filter(|target| target.display_id != 0)
                .count()
                == 1
        });
        let targets = host.inner.video_targets().unwrap();
        let unselected = targets
            .iter()
            .find(|target| target.display_id == 0)
            .unwrap();
        let routing = host.inner.video_routing().unwrap();
        let routed_default = routing.default_source;
        assert_eq!(routed_default, Some(2));
        assert!(super::cursor_serves_source(unselected, 2, routed_default));
        assert!(!super::cursor_serves_source(unselected, 1, routed_default));
        host.fail_mac_display(
            1,
            "Display 1 failed, unrelated to current source2 routing".into(),
        )
        .unwrap();
        let surviving = host.inner.video_targets().unwrap();
        assert_eq!(
            surviving.len(),
            2,
            "source1 failure must not cancel the unselected owner actually routed to source2"
        );
        assert!(routing
            .targets
            .iter()
            .all(|t| t.serves_source(2, routing.default_source)));
        host.fail_mac_display(2, "source2 unavailable".into())
            .unwrap();
        assert!(host.inner.video_targets().unwrap().is_empty());
        assert_eq!(host.inner.hosted_sessions().unwrap().len(), 2);
        assert!(files.iter().all(|lease| !lease.is_cancelled()));
        for (display_id, pipe) in &pipes {
            assert!(!pipe.is_cancelled());
            pipe.mkdir(root_id, shared.path(""), format!("after-{display_id}"))
                .unwrap();
            assert_eq!(
                pipe.list(root_id, shared.path(""), 0, 20)
                    .unwrap()
                    .entries
                    .len(),
                if *display_id == 1 { 3 } else { 4 }
            );
        }
        host.shutdown();
        first.shutdown();
        second.shutdown();
        let _ = std::fs::remove_dir_all(root_path);
    }

    #[test]
    fn service_viewer_decodes_and_host_cleanup_preserves_neutral_parent() {
        let host = core();
        let controller = core();
        let unrelated = core();
        host.prepare_mac_video().unwrap();
        controller.prepare_mac_video().unwrap();
        host.inner.set_desktop(Box::new(Desktop)).unwrap();
        host.inner
            .set_capture(Box::new(skywalk_media::MonitorSize::new(64, 64)))
            .unwrap();
        host.start_hosting().unwrap();
        controller
            .accept_invitation(host.create_invitation(60).unwrap())
            .unwrap();
        host.accept_invitation(controller.create_invitation(60).unwrap())
            .unwrap();
        host.set_desktop_sharing(true, true, false, false).unwrap();
        let parent = controller
            .begin_connect_services(host.endpoint_id())
            .unwrap();
        crate::wait::session_active(&controller, parent.id);
        assert!(
            host_target(&host.inner).is_none(),
            "idle neutral parent must not start capture"
        );
        let parent = controller.controller_session(parent.id).unwrap();
        let owner = controller
            .attach_controller_service(parent.id, parent.generation, crate::FfiServiceKind::Desktop)
            .unwrap();
        let handle = controller
            .open_desktop_service(owner.id, owner.generation)
            .unwrap();
        assert!(unrelated.desktop_viewer(handle.clone()).is_err());
        let target = host_target(&host.inner).unwrap();
        let viewer = controller.desktop_viewer(handle.clone()).unwrap();
        assert!(controller.desktop_viewer(handle.clone()).is_err());
        let mut encoder = skywalk_macos::MacVideoEncoder::open(
            64,
            64,
            30,
            500_000,
            host.inner
                .hosted_desktop_info(target.id, target.generation)
                .unwrap()
                .codec,
            skywalk::YuvMatrix::Bt709,
        )
        .unwrap();
        let raw = RawFrame::bgra(64, 64, 0, vec![255; 64 * 64 * 4]).unwrap();
        let sample = encoder
            .encode(
                &raw,
                &EncodeParams {
                    force_keyframe: true,
                    recovery: false,
                    bitrate_bps: 500_000,
                    frame_rate: 30,
                },
            )
            .unwrap();
        host.publish_desktop_frame(
            target.id,
            target.generation,
            EncodedFrame::new(
                sample.codec(),
                sample.keyframe(),
                0,
                sample.bytes().to_vec(),
            )
            .unwrap()
            .into(),
        )
        .unwrap();
        let frame = crate::wait::wait_for("the viewer to decode a frame", || viewer.poll());
        assert_eq!(frame.size(), (64, 64));
        viewer.stop();
        assert!(
            !handle.is_cancelled(),
            "stopping a decoder is not a disconnect"
        );
        let next_viewer = controller.desktop_viewer(handle.clone()).unwrap();
        target.close(&host.inner); // capture/encode failure cleanup uses this path
        crate::wait::wait_until("the handle to be cancelled", || handle.is_cancelled());
        assert!(next_viewer.poll().is_none());
        next_viewer.stop();
        assert!(host_target(&host.inner).is_none());
        assert_eq!(
            controller.controller_session(parent.id).unwrap().phase,
            crate::FfiSessionPhase::Active
        );
        let owner = controller
            .attach_controller_service(parent.id, parent.generation, crate::FfiServiceKind::Desktop)
            .unwrap();
        let fresh = controller
            .open_desktop_service(owner.id, owner.generation)
            .unwrap();
        let replacement = host_target(&host.inner).unwrap();
        assert_ne!(replacement.stamp(), target.stamp());
        target.close(&host.inner);
        assert!(!fresh.is_cancelled());
        controller.desktop_viewer(fresh).unwrap().stop();
    }
    #[test]
    fn loopback_viewer_decodes_pixels_and_releases_its_subscription() {
        let host = core();
        let controller = core();
        host.prepare_mac_video().unwrap();
        controller.prepare_mac_video().unwrap();
        host.inner.set_desktop(Box::new(Desktop)).unwrap();
        host.inner
            .set_capture(Box::new(skywalk_media::MonitorSize::new(64, 64)))
            .unwrap();
        host.start_hosting().unwrap();
        controller
            .accept_invitation(host.create_invitation(60).unwrap())
            .unwrap();
        host.accept_invitation(controller.create_invitation(60).unwrap())
            .unwrap();
        host.set_desktop_sharing(true, true, false, false).unwrap();
        let pending = controller
            .begin_connect_services(host.endpoint_id())
            .unwrap();
        crate::wait::session_active(&controller, pending.id);
        let parent = controller.controller_session(pending.id).unwrap();
        let owner = controller
            .attach_controller_service(parent.id, parent.generation, crate::FfiServiceKind::Desktop)
            .unwrap();
        let handle = controller
            .open_desktop_service(owner.id, owner.generation)
            .unwrap();
        let viewer = controller.desktop_viewer(handle.clone()).unwrap();
        assert!(
            controller.desktop_viewer(handle.clone()).is_err(),
            "one viewer decodes a Desktop at a time"
        );
        let mut pixels = vec![0; 64 * 64 * 4];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[2] = 255;
            pixel[3] = 255;
        }
        let raw = RawFrame::bgra(64, 64, 0, pixels).unwrap();
        let target = host_target(&host.inner).unwrap();
        let codec = host
            .inner
            .hosted_desktop_info(target.id, target.generation)
            .unwrap()
            .codec;
        let mut encoder = skywalk_macos::MacVideoEncoder::open(
            64,
            64,
            30,
            500_000,
            codec,
            skywalk::YuvMatrix::Bt709,
        )
        .unwrap();
        let sample = encoder
            .encode(
                &raw,
                &EncodeParams {
                    force_keyframe: true,
                    recovery: false,
                    bitrate_bps: 500_000,
                    frame_rate: 30,
                },
            )
            .unwrap();
        host.publish_desktop_frame(
            target.id,
            target.generation,
            EncodedFrame::new(
                sample.codec(),
                sample.keyframe(),
                0,
                sample.bytes().to_vec(),
            )
            .unwrap()
            .into(),
        )
        .unwrap();
        let frame = crate::wait::wait_for("the viewer to decode a frame", || viewer.poll());
        assert_eq!(frame.size(), (64, 64));
        let pixel = &frame.pixels()[32 * frame.stride() + 32 * 4..][..4];
        assert!(pixel[2] > 128 && pixel[2] > pixel[0] && pixel[2] > pixel[1]);
        assert_eq!(pixel[3], 255);
        viewer.stop();
        assert!(viewer.poll().is_none());
        let replacement = controller.desktop_viewer(handle.clone()).unwrap();
        replacement.stop();
        controller.disconnect_session(parent.id).unwrap();
        crate::wait::wait_until("a Desktop on a closed connection to take no viewer", || {
            controller.desktop_viewer(handle.clone()).is_err()
        });
        controller.shutdown();
        host.shutdown();
    }
}

/// What a capture that stopped means for its viewers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureLoss {
    /// Start it again; the viewers wait through a short blackout.
    Restart,
    /// macOS no longer lets VniLink record the screen.
    Permission,
    /// It stopped starting at all.
    Failed,
}

/// Restarts in a row that fail to start before the viewers are told.
const FAILED_STARTS: u32 = 3;

/// Classifies a stopped capture from Screen Recording's actual state, read
/// after the failure, and how many restarts in a row did not start.
fn capture_loss(allowed: bool, failed_starts: u32) -> CaptureLoss {
    if !allowed {
        CaptureLoss::Permission
    } else if failed_starts >= FAILED_STARTS {
        CaptureLoss::Failed
    } else {
        CaptureLoss::Restart
    }
}

/// Ends the picture of each Desktop viewer this display serves, telling it
/// what failed. Viewers of other displays keep theirs.
fn fail_display_viewers(core: &skywalk::Core, display_id: u64, failure: skywalk::StreamFailure) {
    let Ok(routing) = core.video_routing() else {
        return;
    };
    for target in routing.targets {
        if target.serves_source(display_id, routing.default_source) {
            skywalk::ignored!(
                skywalk::trace::HOSTING,
                "a viewer already gone needs no failure",
                core.fail_hosted_service(target.id, target.generation, failure)
            );
        }
    }
}

#[cfg(test)]
mod capture_loss_tests {
    use super::{capture_loss, CaptureLoss, FAILED_STARTS};

    #[test]
    fn a_withdrawn_permission_ends_at_once_and_other_failures_restart_first() {
        assert_eq!(capture_loss(false, 0), CaptureLoss::Permission);
        assert_eq!(capture_loss(false, FAILED_STARTS), CaptureLoss::Permission);
        assert_eq!(capture_loss(true, 0), CaptureLoss::Restart);
        assert_eq!(capture_loss(true, FAILED_STARTS - 1), CaptureLoss::Restart);
        assert_eq!(capture_loss(true, FAILED_STARTS), CaptureLoss::Failed);
    }
}

// Capture supports the highest negotiated rate; the session encoder still
// applies its own quality limits. Starting at 30 here otherwise caps every
// later 60fps quality update at the source.
static TOPOLOGY_REVISION: AtomicU64 = AtomicU64::new(0);

fn publish_mac_topology(
    core: &skywalk::Core,
    display: MainDisplay,
    advertise: Advertise,
) -> Result<(), FfiError> {
    let MainDisplay {
        id: display_id,
        width,
        pixel_width,
        pixel_height,
        ..
    } = display;
    let revision = TOPOLOGY_REVISION.fetch_add(1, Ordering::Relaxed) + 1;
    let id = u64::from(display_id);
    match skywalk_macos::list_displays(revision) {
        Ok(list) => {
            let list = advertise.displays(id, list);
            let present = list.iter().any(|display| display.id == id);
            core.set_topology(revision, &list)
                .map_err(crate::error::map_error)?;
            if !present {
                return Err(FfiError::InvalidSetting {
                    message: "the display is not in the current topology".into(),
                });
            }
            Ok(())
        }
        Err(_) => {
            let current = core.topology().map_err(crate::error::map_error)?;
            if current.revision != 0 {
                if current.displays.iter().any(|display| display.id == id) {
                    if advertise == Advertise::HostedDisplay && current.displays.len() > 1 {
                        let hosted = advertise.displays(id, current.displays.to_vec());
                        return core
                            .set_topology(revision, &hosted)
                            .map_err(crate::error::map_error);
                    }
                    return Ok(());
                }
                return Err(FfiError::InvalidSetting {
                    message: "the display is not in the current topology".into(),
                });
            }
            let fallback = skywalk::DisplayInfo {
                id,
                origin_x: 0,
                origin_y: 0,
                width: pixel_width,
                height: pixel_height,
                rotation_deg: 0,
                scale_percent: skywalk_macos::display_scale(
                    u32::from(pixel_width),
                    f64::from(width),
                ),
                revision,
            };
            core.set_topology(revision, &[fallback])
                .map_err(crate::error::map_error)
        }
    }
}

fn mac_capture_plan(
    display_id: u32,
    width: u16,
    height: u16,
) -> Result<skywalk_media::CapturePlan, FfiError> {
    let quality =
        skywalk::Quality::new(8_000, 60, width, height).map_err(crate::error::map_error)?;
    let plan = skywalk_media::CapturePlan::for_display(u64::from(display_id), quality)
        .map_err(|error| match error {
            skywalk_media::Error::InvalidSetting(message) => FfiError::InvalidSetting {
                message: message.to_string(),
            },
            skywalk_media::Error::Unsupported(message) => FfiError::Unsupported {
                message: message.to_string(),
            },
            other => FfiError::InvalidSetting {
                message: other.to_string(),
            },
        })?
        .with_cursor(skywalk_media::CursorPolicy::InFrame);
    Ok(plan)
}

#[cfg(test)]
mod capture_rate_tests {
    #[test]
    fn mac_capture_can_supply_the_highest_session_rate() {
        let plan = super::mac_capture_plan(1, 3840, 2160).unwrap();
        assert_eq!(plan.frame_rate(), 60);
        assert_eq!((plan.width(), plan.height()), (3840, 2160));
        assert_eq!(plan.cursor(), skywalk_media::CursorPolicy::InFrame);
    }
}

fn cursor_serves_source(target: &skywalk::VideoTarget, source: u64, default: Option<u64>) -> bool {
    target.serves_source(source, default)
}

/// CGEvent locations and display origins are logical desktop points; frame
/// and cursor coordinates at the receiver are pixels in the encoded source.
fn map_source_cursor(
    current: &skywalk::CursorState,
    display: &skywalk::DisplayInfo,
    capture_size: (u16, u16),
    _logical_size: (u16, u16),
    quality: skywalk::Quality,
) -> Result<skywalk::CursorState, FfiError> {
    let (width, height) = skywalk_media::encoded_size(
        capture_size.0,
        capture_size.1,
        quality.max_width,
        quality.max_height,
    )
    .map_err(|_| FfiError::Unsupported {
        message: "cursor source dimensions are invalid".into(),
    })?;
    let scale = f64::from(display.scale_percent.max(1)) / 100.0;
    let logical_size = (
        f64::from(display.width) / scale,
        f64::from(display.height) / scale,
    );
    let sx = f64::from(width) / logical_size.0;
    let sy = f64::from(height) / logical_size.1;
    let x = f64::from(current.position.0) - f64::from(display.origin_x);
    let y = f64::from(current.position.1) - f64::from(display.origin_y);
    let visible =
        current.visible && x >= 0.0 && y >= 0.0 && x < logical_size.0 && y < logical_size.1;
    let image = current
        .image
        .as_ref()
        .map(|image| {
            let w = (f64::from(image.width()) * sx).round().clamp(1.0, 512.0) as u16;
            let h = (f64::from(image.height()) * sy).round().clamp(1.0, 512.0) as u16;
            let mut bgra = vec![0; usize::from(w) * usize::from(h) * 4];
            for row in 0..usize::from(h) {
                for col in 0..usize::from(w) {
                    let src = ((row * usize::from(image.height()) / usize::from(h))
                        * usize::from(image.width())
                        + col * usize::from(image.width()) / usize::from(w))
                        * 4;
                    let dest = (row * usize::from(w) + col) * 4;
                    bgra[dest..dest + 4].copy_from_slice(&image.pixels()[src..src + 4]);
                }
            }
            skywalk::CursorImage::new(
                w,
                h,
                (
                    (f64::from(image.hotspot().0) * sx)
                        .round()
                        .clamp(0.0, f64::from(w - 1)) as u16,
                    (f64::from(image.hotspot().1) * sy)
                        .round()
                        .clamp(0.0, f64::from(h - 1)) as u16,
                ),
                bgra,
            )
            .map(Arc::new)
            .map_err(crate::error::map_error)
        })
        .transpose()?;
    Ok(skywalk::CursorState {
        position: ((x * sx).round() as i32, (y * sy).round() as i32),
        visible,
        image,
    })
}

/// Sends `update` to every viewer of `display_id` that draws the pointer
/// itself, in its own picture's pixels; `cache` keeps the last shape.
fn publish_host_cursor(
    core: &Core,
    display_id: u64,
    capture_size: (u16, u16),
    logical_size: (u16, u16),
    cache: &Mutex<HostCursorState>,
    update: CursorUpdate,
) -> Result<(), FfiError> {
    let routing = match core.video_routing() {
        Ok(targets) => targets,
        Err(skywalk::Error::ShutDown) => return Ok(()),
        Err(error) => return Err(crate::error::map_error(error)),
    };
    let topology = core.topology().map_err(crate::error::map_error)?;
    let Some(display) = topology.displays.iter().find(|d| d.id == display_id) else {
        return Ok(());
    };
    let default_id = routing.default_source;
    let targets = routing.targets;
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    let current = merge_host_cursor(cache.state.as_ref(), update)?;
    cache.state = Some(current.clone());
    drop(cache);
    // Every consumer uses the same source as its frame producer. A host
    // for another display must never overwrite this consumer's cursor.
    for target in targets.iter().filter(|target| {
        target.separate_cursor && cursor_serves_source(target, display_id, default_id)
    }) {
        let mapped = map_source_cursor(
            &current,
            display,
            capture_size,
            logical_size,
            target.quality,
        )?;
        match core.publish_desktop_cursor(target.id, target.generation, mapped) {
            Ok(()) | Err(skywalk::Error::NoSession | skywalk::Error::StaleSession) => {}
            Err(error) => return Err(crate::error::map_error(error)),
        }
    }
    Ok(())
}

/// Reads the system pointer for viewers that draw it, until `done`: on each
/// move or new shape, and twice a second regardless, so a viewer that just
/// joined receives it without waiting for the mouse to move.
fn follow_pointer(
    core: &Core,
    display_id: u64,
    capture_size: (u16, u16),
    logical_size: (u16, u16),
    done: &AtomicBool,
) {
    const EVERY: Duration = Duration::from_millis(8);
    const REFRESH: Duration = Duration::from_millis(500);
    let cache = Mutex::new(HostCursorState::default());
    let mut shape: Option<skywalk_macos::PointerImage> = None;
    let mut position = None;
    let mut sent = std::time::Instant::now() - REFRESH;
    while !done.load(Ordering::Acquire) {
        let pointer = skywalk_macos::system_pointer();
        let at = (pointer.x.round() as i32, pointer.y.round() as i32);
        let image = pointer.image.filter(|image| {
            shape.as_ref().is_none_or(|old| {
                (old.width, old.height, old.hotspot, &old.bgra)
                    != (image.width, image.height, image.hotspot, &image.bgra)
            })
        });
        if image.is_some() || position != Some(at) || sent.elapsed() >= REFRESH {
            let update = CursorUpdate {
                x: at.0,
                y: at.1,
                visible: true,
                image: image.as_ref().map(|image| CursorImage {
                    width: image.width,
                    height: image.height,
                    hotspot_x: image.hotspot.0,
                    hotspot_y: image.hotspot.1,
                    bgra: image.bgra.clone(),
                }),
            };
            skywalk::ignored!(
                skywalk::trace::INPUT,
                "a cursor shape the engine refuses is skipped; the next one may fit",
                publish_host_cursor(core, display_id, capture_size, logical_size, &cache, update)
            );
            position = Some(at);
            sent = std::time::Instant::now();
            if image.is_some() {
                shape = image;
            }
        }
        std::thread::sleep(EVERY);
    }
}

fn merge_host_cursor(
    previous: Option<&skywalk::CursorState>,
    update: CursorUpdate,
) -> Result<skywalk::CursorState, FfiError> {
    let image = match update.image {
        Some(image) => Some(Arc::new(
            skywalk::CursorImage::new(
                image.width,
                image.height,
                (image.hotspot_x, image.hotspot_y),
                image.bgra,
            )
            .map_err(crate::error::map_error)?,
        )),
        None => previous.and_then(|state| state.image.clone()),
    };
    Ok(skywalk::CursorState {
        position: (update.x, update.y),
        visible: update.visible,
        image,
    })
}

#[cfg(test)]
mod host_cursor_tests {
    use super::*;
    #[test]
    fn a_single_workbench_host_only_advertises_the_screen_it_captures() {
        let screen = |id| skywalk::DisplayInfo {
            id,
            origin_x: 0,
            origin_y: 0,
            width: 1280,
            height: 720,
            rotation_deg: 0,
            scale_percent: 100,
            revision: 3,
        };
        let list = || vec![screen(1), screen(2)];
        assert_eq!(
            Advertise::HostedDisplay.displays(2, list()),
            vec![screen(2)]
        );
        assert!(Advertise::HostedDisplay.displays(3, list()).is_empty());
        assert_eq!(Advertise::SharedTopology.displays(2, list()), list());
    }

    #[test]
    fn cursor_routes_selected_and_default_consumers_like_video() {
        let mut target = skywalk::VideoTarget {
            id: 1,
            generation: 1,
            quality: skywalk::Quality::new(4000, 30, 1920, 1080).unwrap(),
            separate_cursor: true,
            codec: skywalk::CODEC_H264,
            matrix: skywalk::YuvMatrix::Bt709,
            display_id: 2,
            revision: 1,
        };
        assert!(cursor_serves_source(&target, 2, Some(1)));
        assert!(!cursor_serves_source(&target, 1, Some(1)));
        target.display_id = 0;
        assert!(cursor_serves_source(&target, 1, Some(1)));
        assert!(!cursor_serves_source(&target, 2, Some(1)));
        assert!(cursor_serves_source(&target, 2, None));
    }
    #[test]
    fn cursor_is_source_local_scaled_and_hidden_outside_each_display() {
        let display = |id, origin_x, scale_percent, width| skywalk::DisplayInfo {
            id,
            origin_x,
            origin_y: 0,
            width,
            height: 1080,
            rotation_deg: 0,
            scale_percent,
            revision: 1,
        };
        let global = skywalk::CursorState {
            position: (1930, 10),
            visible: true,
            image: Some(Arc::new(
                skywalk::CursorImage::new(2, 2, (1, 1), vec![255; 16]).unwrap(),
            )),
        };
        let q = skywalk::Quality::new(4000, 30, 1920, 1080).unwrap();
        let primary = map_source_cursor(
            &global,
            &display(1, 0, 100, 1920),
            (1920, 1080),
            (1920, 1080),
            q,
        )
        .unwrap();
        assert!(!primary.visible);
        let secondary = display(2, 1920, 200, 3840);
        let control = map_source_cursor(
            &global,
            &secondary,
            (3840, 1080),
            (1920, 540),
            skywalk::Quality::new(4000, 30, 3840, 1080).unwrap(),
        )
        .unwrap();
        assert_eq!(
            (control.position.0, control.position.1, control.visible),
            (20, 20, true)
        );
        assert_eq!(control.image.as_ref().unwrap().width(), 4);
        let view = map_source_cursor(&global, &secondary, (3840, 1080), (1920, 540), q).unwrap();
        assert_eq!(
            (view.position.0, view.position.1, view.visible),
            (10, 10, true)
        );
        assert_eq!(view.image.as_ref().unwrap().width(), 2);
        assert_eq!(view.image.as_ref().unwrap().hotspot().0, 1);
    }
    #[test]
    fn host_cursor_retains_shape_for_motion_and_validates_replacements() {
        let first = merge_host_cursor(
            None,
            CursorUpdate {
                x: 10,
                y: 20,
                visible: true,
                image: Some(CursorImage {
                    width: 2,
                    height: 2,
                    hotspot_x: 1,
                    hotspot_y: 0,
                    bgra: vec![64; 16],
                }),
            },
        )
        .unwrap();
        let moved = merge_host_cursor(
            Some(&first),
            CursorUpdate {
                x: 30,
                y: 40,
                visible: true,
                image: None,
            },
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            first.image.as_ref().unwrap(),
            moved.image.as_ref().unwrap()
        ));
        assert_eq!(moved.position, (30, 40));
        let hidden = merge_host_cursor(
            Some(&moved),
            CursorUpdate {
                x: 30,
                y: 40,
                visible: false,
                image: None,
            },
        )
        .unwrap();
        assert!(!hidden.visible);
        assert!(merge_host_cursor(
            Some(&first),
            CursorUpdate {
                x: 0,
                y: 0,
                visible: true,
                image: Some(CursorImage {
                    width: 2,
                    height: 2,
                    hotspot_x: 2,
                    hotspot_y: 0,
                    bgra: vec![64; 16]
                })
            }
        )
        .is_err());
        assert_eq!(first.image.unwrap().pixels(), &[64; 16]);
    }
}

#[cfg(test)]
mod review_v8_cursor_mode_change {
    use super::*;
    #[test]
    fn cursor_uses_live_logical_extent_after_mode_change() {
        let live = skywalk::DisplayInfo {
            id: 1,
            origin_x: 0,
            origin_y: 0,
            width: 1280,
            height: 720,
            rotation_deg: 0,
            scale_percent: 100,
            revision: 2,
        };
        let current = skywalk::CursorState {
            position: (640, 360),
            visible: true,
            image: None,
        };
        let mapped = map_source_cursor(
            &current,
            &live,
            (1920, 1080),
            (1920, 1080),
            skywalk::Quality::new(8000, 60, 1920, 1080).unwrap(),
        )
        .unwrap();
        // Capture keeps its fixed 1920x1080 output while the full live
        // display is now 1280x720 logical points. Its center stays center.
        assert_eq!(
            mapped.position,
            (960, 540),
            "live-source center must match encoded-picture center"
        );
    }
}
