// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! One tab's view of another computer's camera.
//!
//! [`CameraSession`] connects and asks to be let in to the computer's Camera service
//! ([`crate::connection`]), lists the cameras it shares and opens one: its stream, and a
//! [`CameraViewer`] that decodes it into pictures for the tab to take. The tab can switch
//! cameras on the same connection, save the picture it shows, and record the camera while
//! the other computer allows it. Pictures and recordings go to the recordings folder, and a
//! notice says where for a few seconds.
//!
//! Like the other tabs, nothing redials once the connection is gone: the tab says why and
//! offers to try again. Closing the tab stops a recording, and closes the camera in the background.

mod picture;
mod viewer;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui_kit::{App, AppContext, Context, SharedString, Subscription, Task, WeakEntity};
use vnilink_app::{
    CameraService, FfiCameraConfig, FfiCameraDevice, FfiCameraEnd, FfiError, FfiRecordingLimits,
    FfiRecordingPhase, FfiRecordingRetention, FfiServiceInfo, FfiServiceKind, FfiSessionPhase,
    RecordingHandle, VnilinkCore,
};

pub use viewer::CameraViewer;

use crate::{
    computers::Device,
    connection::{self, Admitted, Ending, Refused, Step},
    desktop::Frame,
    engine::Engine,
    settings::{Settings, model::Recording},
};

/// How often the connection, the stream and a recording are looked at.
const LIVE_CHECK: Duration = Duration::from_millis(300);
/// How long a notice stays.
const NOTICE_TIME: Duration = Duration::from_secs(5);
/// How long a stopped recording is given to finish its file.
const FINISH_TIME: Duration = Duration::from_secs(10);
/// How long a switch to another camera waits for the last one to be let go.
const SWITCH_TIME: Duration = Duration::from_secs(3);
const SWITCH_RETRY: Duration = Duration::from_millis(100);
/// What is asked of a camera; it answers with the nearest it has.
const ASKED: (u16, u16, u16) = (1280, 720, 30);

/// Where the camera is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Reaching the computer, or opening a camera on it.
    Connecting,
    /// Someone at the other computer has to accept this one.
    Waiting,
    Live,
    /// The connection dropped and the engine is bringing it back.
    Reconnecting,
    /// The computer shares Camera, but no camera of its.
    NoCamera,
    /// The camera there stopped sending pictures.
    Stopped,
    Ended(Ending),
}

/// What a notice says became of a picture or a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    PictureSaved,
    PictureNotSaved,
    RecordingSaved,
    RecordingPartial,
    RecordingNotSaved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub said: Said,
    /// The file it is about, for Show.
    pub path: Option<PathBuf>,
}

/// The open camera.
struct Open {
    core: Arc<VnilinkCore>,
    owner: FfiServiceInfo,
    closed: std::sync::Once,
    service: Arc<CameraService>,
    viewer: CameraViewer,
    camera: String,
}

// A successful background open may outlive the tab awaiting it. Normal
// closure already ran on the executor by the time the last reference drops.
impl Drop for Open {
    fn drop(&mut self) {
        self.close();
    }
}

impl Open {
    /// Attaches to the Camera service of a connection the other computer let this one in to,
    /// and opens `camera` on it. Blocks.
    fn attach(
        core: Arc<VnilinkCore>,
        admitted: Admitted,
        camera: String,
    ) -> Result<Self, FfiError> {
        let owner = core.attach_controller_service(
            admitted.connection,
            admitted.generation,
            FfiServiceKind::Camera,
        )?;
        let (width, height, fps) = ASKED;
        let config = FfiCameraConfig {
            device_id: camera.clone(),
            width,
            height,
            fps,
        };
        let opened = core
            .open_camera_service(owner.id, owner.generation, config)
            .and_then(|service| match CameraViewer::open(&core, service.clone()) {
                Ok(viewer) => Ok((service, viewer)),
                Err(error) => {
                    service.close();
                    Err(error)
                }
            });
        match opened {
            Ok((service, viewer)) => Ok(Self {
                core,
                owner,
                closed: std::sync::Once::new(),
                service,
                viewer,
                camera,
            }),
            Err(error) => {
                core.retire_controller_service(&owner);
                Err(error)
            }
        }
    }

    /// Stops decoding and closes the camera. Blocks on the decoder's thread.
    fn close(&self) {
        self.closed.call_once(|| {
            self.viewer.stop();
            self.service.close();
            self.core.retire_controller_service(&self.owner);
        });
    }
}

/// Why a camera did not open.
enum Closed {
    NoCamera,
    Ending(Ending),
}

/// A recording of the camera.
struct Recorder {
    /// `None` until the recording has started, and in a sample.
    handle: Option<Arc<RecordingHandle>>,
    path: PathBuf,
    /// How much has been recorded.
    recorded: Duration,
    _starting: Option<Task<()>>,
}

/// One tab's view of a computer's camera.
pub struct CameraSession {
    device: Device,
    phase: Phase,
    core: Option<Arc<VnilinkCore>>,
    connection: Option<u64>,
    admitted: Option<Admitted>,
    cameras: Vec<FfiCameraDevice>,
    /// The camera chosen last, opened again when the tab tries again.
    chosen: Option<String>,
    open: Option<Arc<Open>>,
    recorder: Option<Recorder>,
    /// Whether the other computer lets this one record its camera.
    recording_allowed: bool,
    notice: Option<Notice>,
    notice_shown: Option<Task<()>>,
    connecting: Option<Task<()>>,
    checking: Option<Task<()>>,
    _release: Option<Subscription>,
}

impl CameraSession {
    pub fn new(device: Device, cx: &mut Context<Self>) -> Self {
        let release = cx.on_release(|this: &mut Self, cx: &mut App| this.close(cx));
        let mut this = Self::empty(device, Phase::Connecting);
        this._release = Some(release);
        this.connect(cx);
        this
    }

    /// A session shown as `phase` with `cameras`, the first chosen, without connecting, for
    /// a sample. `recorded` is how long it has been recording, if it is.
    pub fn sample(
        device: Device,
        phase: Phase,
        cameras: &[&str],
        recorded: Option<Duration>,
        notice: Option<Notice>,
    ) -> Self {
        let mut this = Self::empty(device, phase);
        this.cameras = cameras
            .iter()
            .map(|name| FfiCameraDevice {
                id: name.to_string(),
                name: name.to_string(),
            })
            .collect();
        this.chosen = this.cameras.first().map(|camera| camera.id.clone());
        this.recording_allowed = true;
        this.recorder = recorded.map(|recorded| Recorder {
            handle: None,
            path: PathBuf::new(),
            recorded,
            _starting: None,
        });
        this.notice = notice;
        this
    }

    fn empty(device: Device, phase: Phase) -> Self {
        Self {
            device,
            phase,
            core: None,
            connection: None,
            admitted: None,
            cameras: Vec::new(),
            chosen: None,
            open: None,
            recorder: None,
            recording_allowed: false,
            notice: None,
            notice_shown: None,
            connecting: None,
            checking: None,
            _release: None,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The cameras the computer shares.
    pub fn cameras(&self) -> &[FfiCameraDevice] {
        &self.cameras
    }

    /// The camera shown, or being opened.
    pub fn chosen(&self) -> Option<&FfiCameraDevice> {
        let chosen = self.chosen.as_deref()?;
        self.cameras.iter().find(|camera| camera.id == chosen)
    }

    /// The newest picture, once, while the camera is live.
    pub fn poll(&self) -> Option<Frame> {
        self.open.as_ref()?.viewer.poll()
    }

    /// How long the recording has run, while there is one.
    pub fn recorded(&self) -> Option<Duration> {
        self.recorder.as_ref().map(|recorder| recorder.recorded)
    }

    pub fn recording_allowed(&self) -> bool {
        self.recording_allowed
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    /// Connects again after an ending.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.phase,
            Phase::Ended(_) | Phase::NoCamera | Phase::Stopped
        ) {
            self.close(cx);
            self.connect(cx);
        }
    }

    /// Shows the camera `id` instead, on the same connection.
    pub fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chosen.as_deref() == Some(id) && self.phase == Phase::Live {
            return;
        }
        self.chosen = Some(id.to_owned());
        let (Some(core), Some(admitted)) = (self.core.clone(), self.admitted) else {
            return;
        };
        self.finish_recording(cx);
        let old = self.open.take();
        self.checking = None;
        self.phase = Phase::Connecting;
        cx.notify();
        let camera = id.to_owned();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            if let Some(old) = old {
                cx.background_spawn(async move { old.close() }).await;
            }
            // The other computer lets go of the last camera a moment after it is closed, and
            // until then says it is busy.
            let mut waited = Duration::ZERO;
            let opened = loop {
                let (core, camera) = (core.clone(), camera.clone());
                match cx
                    .background_spawn(async move { Open::attach(core, admitted, camera) })
                    .await
                {
                    Err(FfiError::Busy) if waited < SWITCH_TIME => {
                        cx.background_executor().timer(SWITCH_RETRY).await;
                        waited += SWITCH_RETRY;
                    }
                    opened => break opened,
                }
            };
            this.update(cx, |this, cx| match opened {
                Ok(open) => this.go_live(open, cx),
                Err(error) => {
                    tracing::warn!(%error, "the chosen camera could not be opened");
                    this.end(Ending::from_error(&error), cx);
                }
            })
            .ok();
        }));
    }

    /// Saves `frame`, the picture the tab shows, to the recordings folder.
    pub fn save_picture(&mut self, frame: Frame, cx: &mut Context<Self>) {
        let Some(path) = self.new_file("png", cx) else {
            self.say(Said::PictureNotSaved, None, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn({
                    let path = path.clone();
                    async move { picture::save(&frame, &path) }
                })
                .await;
            this.update(cx, |this, cx| match saved {
                Ok(()) => this.say(Said::PictureSaved, Some(path), cx),
                Err(error) => {
                    tracing::warn!(%error, "a picture of the camera was not saved");
                    this.say(Said::PictureNotSaved, None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Starts recording the camera, or stops the recording.
    pub fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        if self.recorder.is_some() {
            self.finish_recording(cx);
            return;
        }
        let Some(open) = self.open.clone().filter(|_| self.recording_allowed) else {
            return;
        };
        let Some(path) = self.new_file("mkv", cx) else {
            self.say(Said::RecordingNotSaved, None, cx);
            return;
        };
        let settings = Settings::global(cx).read(cx).get().recording.clone();
        let starting = cx.spawn({
            let path = path.clone();
            async move |this, cx| {
                let started = cx
                    .background_spawn(async move { start_recording(&open, &path, &settings) })
                    .await;
                this.update(cx, |this, cx| match started {
                    Ok(handle) => {
                        if let Some(recorder) = this.recorder.as_mut() {
                            recorder.handle = Some(handle);
                            recorder._starting = None;
                        } else {
                            // Stopped before it started.
                            handle.stop();
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "the camera could not be recorded");
                        this.recorder = None;
                        this.say(Said::RecordingNotSaved, None, cx);
                    }
                })
                .ok();
            }
        });
        self.recorder = Some(Recorder {
            handle: None,
            path,
            recorded: Duration::ZERO,
            _starting: Some(starting),
        });
        cx.notify();
    }

    /// Stops the recording, if there is one, and says what became of it once its file is
    /// finished.
    fn finish_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        cx.notify();
        let Some(handle) = recorder.handle else {
            return;
        };
        handle.stop();
        let path = recorder.path;
        cx.spawn(async move |this, cx| {
            let mut waited = Duration::ZERO;
            let outcome = loop {
                let status = handle.status();
                if let Some(outcome) = Said::recording(status.phase, status.segments) {
                    break outcome;
                }
                if waited >= FINISH_TIME {
                    break Said::RecordingNotSaved;
                }
                cx.background_executor().timer(LIVE_CHECK).await;
                waited += LIVE_CHECK;
            };
            this.update(cx, |this, cx| {
                this.say(
                    outcome,
                    (outcome != Said::RecordingNotSaved).then_some(path),
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// A new file's path in the recordings folder, named for the computer and the time, or
    /// `None` when there is no folder.
    fn new_file(&self, extension: &str, cx: &App) -> Option<PathBuf> {
        let folder = Settings::global(cx)
            .read(cx)
            .get()
            .recording
            .destination()?;
        let name: String = self
            .device
            .name
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
                c => c,
            })
            .collect();
        let time = jiff::ZonedDateTime::now().strftime("%Y-%m-%d at %H.%M.%S");
        Some(folder.join(format!("{name} {time}.{extension}")))
    }

    fn say(&mut self, said: Said, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.notice = Some(Notice { said, path });
        self.notice_shown = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Connecting;
        self.admitted = None;
        cx.notify();
        let Some(core) = Engine::global(cx).read(cx).core() else {
            self.end(Ending::EngineClosed, cx);
            return;
        };
        self.core = Some(core.clone());
        let endpoint = self.device.id.to_string();
        let chosen = self.chosen.clone();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let opened = open(core, endpoint, chosen, this.clone(), cx).await;
            this.update(cx, |this, cx| match opened {
                Ok(open) => this.go_live(open, cx),
                Err(Closed::NoCamera) => {
                    this.phase = Phase::NoCamera;
                    this.connecting = None;
                    this.close(cx);
                    cx.notify();
                }
                Err(Closed::Ending(ending)) => this.end(ending, cx),
            })
            .ok();
        }));
    }

    fn go_live(&mut self, open: Open, cx: &mut Context<Self>) {
        self.chosen = Some(open.camera.clone());
        self.recording_allowed = open.service.recording_allowed();
        self.open = Some(Arc::new(open));
        self.phase = Phase::Live;
        self.connecting = None;
        self.checking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_CHECK).await;
                let Ok(Some((core, connection))) =
                    this.read_with(cx, |this, _| this.core.clone().zip(this.connection))
                else {
                    return;
                };
                let phase = cx
                    .background_spawn(async move { core.controller_session(connection) })
                    .await
                    .map(|info| info.phase);
                if !matches!(
                    this.update(cx, |this, cx| this.checked(phase, cx)),
                    Ok(true)
                ) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Takes in how the connection, the stream and the recording are; `false` once the
    /// camera has ended.
    fn checked(
        &mut self,
        phase: Result<FfiSessionPhase, FfiError>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.phase, Phase::Live | Phase::Reconnecting) {
            return false;
        }
        let Some(open) = self.open.clone() else {
            return false;
        };
        if let Some(end) = open.service.take_end() {
            match end {
                FfiCameraEnd::Stopped => {
                    self.finish_recording(cx);
                    self.phase = Phase::Stopped;
                    self.checking = None;
                    self.close(cx);
                    cx.notify();
                }
                FfiCameraEnd::Unavailable => self.end(Ending::Unavailable, cx),
                FfiCameraEnd::Withdrawn => self.end(Ending::Revoked, cx),
                FfiCameraEnd::Lost => self.end(Ending::Lost, cx),
            }
            return false;
        }
        if let Some(error) = open.viewer.error() {
            tracing::warn!(%error, "the camera's pictures could not be decoded");
            self.end(Ending::Failed, cx);
            return false;
        }
        let allowed = open.service.recording_allowed();
        if allowed != self.recording_allowed {
            self.recording_allowed = allowed;
            cx.notify();
        }
        self.check_recording(cx);
        match phase {
            Ok(FfiSessionPhase::Reconnecting) => {
                if self.phase != Phase::Reconnecting {
                    self.phase = Phase::Reconnecting;
                    cx.notify();
                }
                true
            }
            Ok(FfiSessionPhase::Failed { .. } | FfiSessionPhase::Closed) | Err(_) => {
                self.end(Ending::Lost, cx);
                false
            }
            Ok(_) => {
                if self.phase == Phase::Reconnecting {
                    self.phase = Phase::Live;
                    cx.notify();
                }
                true
            }
        }
    }

    /// Follows the recording: how long it has run, and whether it ended by itself, as when
    /// it reached its limits or the other computer stopped allowing it.
    fn check_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = &mut self.recorder else {
            return;
        };
        let Some(handle) = &recorder.handle else {
            return;
        };
        let status = handle.status();
        if let Some(outcome) = Said::recording(status.phase, status.segments) {
            if status.phase == FfiRecordingPhase::Failed {
                tracing::warn!(failure = ?status.failure, "the camera's recording failed");
            }
            let path = (outcome != Said::RecordingNotSaved).then(|| recorder.path.clone());
            self.recorder = None;
            self.say(outcome, path, cx);
            return;
        }
        let recorded = Duration::from_millis(status.duration_ms);
        if recorded.as_secs() != recorder.recorded.as_secs() {
            cx.notify();
        }
        recorder.recorded = recorded;
    }

    fn end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        if ending == Ending::Failed {
            tracing::warn!("the camera ended for an unexpected reason");
        }
        self.finish_recording(cx);
        self.phase = Phase::Ended(ending);
        self.connecting = None;
        self.checking = None;
        self.close(cx);
        cx.notify();
    }

    /// Stops a recording, closes the camera in the background.
    fn close(&mut self, cx: &mut App) {
        if let Some(handle) = self.recorder.take().and_then(|recorder| recorder.handle) {
            handle.stop();
        }
        self.connection = None;
        self.admitted = None;
        if let Some(open) = self.open.take() {
            cx.background_spawn(async move { open.close() }).detach();
        }
    }
}

/// Starts recording `open`'s camera into `path`, within the recording settings. Blocks.
fn start_recording(
    open: &Open,
    path: &Path,
    settings: &Recording,
) -> Result<Arc<RecordingHandle>, FfiError> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| FfiError::Unsupported {
            message: format!("the recordings folder could not be made: {error}"),
        })?;
    }
    let limits = FfiRecordingLimits {
        max_bytes: settings.file_size.bytes(),
        max_duration_ms: u64::from(settings.file_minutes.get()) * 60_000,
    };
    let retention = FfiRecordingRetention {
        max_segments: settings.files_per_recording.get(),
        max_total_bytes: settings.size_per_recording.bytes(),
    };
    open.core.start_camera_recording(
        &open.service,
        path.to_string_lossy().into_owned(),
        limits,
        Some(retention),
    )
}

/// Connects to `endpoint`, waits to be let in to its Camera service, and opens the camera
/// `chosen`, or its first.
async fn open(
    core: Arc<VnilinkCore>,
    endpoint: String,
    chosen: Option<String>,
    this: WeakEntity<CameraSession>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<Open, Closed> {
    let failed = |error: FfiError| {
        tracing::warn!(%error, "the camera could not be opened");
        Closed::Ending(Ending::from_error(&error))
    };
    let told = {
        let this = this.clone();
        move |step: Step, cx: &mut gpui_kit::AsyncApp| {
            this.update(cx, |this, cx| match step {
                Step::Begun(connection) => this.connection = Some(connection),
                Step::Waiting if this.phase == Phase::Connecting => {
                    this.phase = Phase::Waiting;
                    cx.notify();
                }
                Step::Answered if this.phase == Phase::Waiting => {
                    this.phase = Phase::Connecting;
                    cx.notify();
                }
                Step::Waiting | Step::Answered => {}
            })
            .is_ok()
        }
    };
    let admitted = connection::admit(core.clone(), endpoint, FfiServiceKind::Camera, cx, told)
        .await
        .map_err(|refused| match refused {
            Refused::Error(error) => failed(error),
            Refused::Unreachable | Refused::Gone => Closed::Ending(Ending::Lost),
        })?;
    let cameras = cx
        .background_spawn({
            let core = core.clone();
            async move { core.remote_camera_devices(admitted.connection, admitted.generation) }
        })
        .await
        .map_err(failed)?;
    let camera = chosen
        .filter(|chosen| cameras.iter().any(|camera| &camera.id == chosen))
        .or_else(|| cameras.first().map(|camera| camera.id.clone()))
        .ok_or(Closed::NoCamera)?;
    this.update(cx, |this, cx| {
        this.admitted = Some(admitted);
        this.cameras = cameras;
        this.chosen = Some(camera.clone());
        cx.notify();
    })
    .map_err(|_| Closed::Ending(Ending::Lost))?;
    cx.background_spawn(async move { Open::attach(core, admitted, camera) })
        .await
        .map_err(failed)
}

impl Said {
    fn recording(phase: FfiRecordingPhase, segments: u32) -> Option<Self> {
        match phase {
            FfiRecordingPhase::Starting | FfiRecordingPhase::Recording => None,
            FfiRecordingPhase::Finished => Some(Self::RecordingSaved),
            FfiRecordingPhase::Failed if segments > 0 => Some(Self::RecordingPartial),
            FfiRecordingPhase::Failed => Some(Self::RecordingNotSaved),
        }
    }

    /// Whether the picture or recording was saved in full.
    pub fn saved(self) -> bool {
        matches!(self, Self::PictureSaved | Self::RecordingSaved)
    }
}

/// A camera's name for people, where the computer gave none.
pub fn camera_name(camera: &FfiCameraDevice) -> SharedString {
    match camera.name.trim() {
        "" => camera.id.clone().into(),
        name => name.to_owned().into(),
    }
}

#[test]
fn an_interrupted_recording_reports_completed_segments_only() {
    assert_eq!(
        Said::recording(FfiRecordingPhase::Failed, 0),
        Some(Said::RecordingNotSaved)
    );
    assert_eq!(
        Said::recording(FfiRecordingPhase::Failed, 1),
        Some(Said::RecordingPartial)
    );
    assert!(!Said::RecordingPartial.saved());
    assert_eq!(Said::recording(FfiRecordingPhase::Starting, 1), None);
    assert_eq!(
        Said::recording(FfiRecordingPhase::Finished, 2),
        Some(Said::RecordingSaved)
    );
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };

    use gpui_kit::{Entity, TestAppContext};
    use vnilink_app::{BackendStartup, CameraProvider, CameraSource};

    use super::*;
    use crate::computers::{Presence, Screen as Display};

    /// Two cameras, noting each one asked for. The test sends them no pictures: the facade's
    /// own test proves a picture is decoded.
    #[derive(Clone, Default)]
    struct Cameras {
        asked: Arc<Mutex<Vec<String>>>,
        source: Arc<Mutex<Option<Arc<CameraSource>>>>,
        listing_error: Arc<Mutex<Option<FfiError>>>,
    }

    impl CameraProvider for Cameras {
        fn devices(&self) -> Result<Vec<FfiCameraDevice>, FfiError> {
            if let Some(error) = self.listing_error.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(["front", "desk"]
                .map(|id| FfiCameraDevice {
                    id: id.into(),
                    name: format!("{id} camera"),
                })
                .into())
        }

        fn start_capture(
            &self,
            requested: FfiCameraConfig,
            startup: Arc<BackendStartup>,
        ) -> Result<Arc<CameraSource>, FfiError> {
            startup.check()?;
            self.asked.lock().unwrap().push(requested.device_id.clone());
            let source = CameraSource::new(requested)?;
            *self.source.lock().unwrap() = Some(source.clone());
            Ok(source)
        }
    }

    /// Runs the app until `done` holds of the session, and panics naming `what` if that takes
    /// longer than eight seconds. The engine runs on real threads the test cannot step, so
    /// between runs it lets the clock and the threads move.
    fn wait(
        cx: &mut TestAppContext,
        session: &Entity<CameraSession>,
        what: &str,
        done: impl Fn(&CameraSession) -> bool,
    ) {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            if cx.read(|cx| done(session.read(cx))) {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "waited for {what}, which did not happen: the camera is {:?}",
                cx.read(|cx| session.read(cx).phase())
            );
            cx.executor().advance_clock(LIVE_CHECK);
            std::thread::park_timeout(Duration::from_millis(2));
        }
    }

    #[gpui::test]
    fn a_camera_opens_switches_and_ends_when_no_longer_shared(cx: &mut TestAppContext) {
        story(cx).expect("the loopback camera fixture completes");
    }

    fn story(cx: &mut TestAppContext) -> Result<(), FfiError> {
        cx.executor().allow_parking();
        let host = VnilinkCore::create_loopback_for_test()?;
        let controller = Arc::new(VnilinkCore::create_loopback_for_test()?);
        // The decoders the app prepares when it opens its installation.
        controller.prepare_native_video()?;
        let cameras = Cameras::default();
        host.install_camera_provider(Box::new(cameras.clone()))?;
        host.start_hosting()?;
        controller.accept_invitation(host.create_invitation(60)?)?;
        host.accept_invitation(controller.create_invitation(60)?)?;
        host.set_service_sharing(FfiServiceKind::Camera, true)?;
        let device = Device {
            id: host.endpoint_id().into(),
            name: "Test computer".into(),
            system: None,
            route: None,
            presence: Presence::Connected,
            screen: Display::None,
        };
        let session = cx.update(|cx| {
            let engine = cx.new(|_| Engine::loopback(controller.clone()));
            Engine::set_global(engine, cx);
            crate::settings::Settings::set_for_test(cx);
            cx.new(|cx| CameraSession::new(device, cx))
        });
        wait(cx, &session, "the first camera to open", |session| {
            session.phase() == Phase::Live
        });
        let chosen = |cx: &mut TestAppContext| {
            cx.read(|cx| session.read(cx).chosen().map(|camera| camera.id.clone()))
        };
        assert_eq!(
            cx.read(|cx| session.read(cx).cameras().len()),
            2,
            "both cameras are offered"
        );
        assert_eq!(chosen(cx).as_deref(), Some("front"));
        assert!(
            !cx.read(|cx| session.read(cx).recording_allowed()),
            "recording waits for the other computer to allow it"
        );

        session.update(cx, |session, cx| session.choose("desk", cx));
        wait(cx, &session, "the desk camera to open", |session| {
            session.phase() == Phase::Live
        });
        assert_eq!(chosen(cx).as_deref(), Some("desk"));
        assert_eq!(*cameras.asked.lock().unwrap(), ["front", "desk"]);
        assert_eq!(
            controller.controller_services()?.len(),
            1,
            "the front camera closed when the desk camera opened"
        );

        cameras.source.lock().unwrap().as_ref().unwrap().fail();
        wait(cx, &session, "a live capture failure", |session| {
            session.phase() == Phase::Ended(Ending::Unavailable)
        });
        *cameras.listing_error.lock().unwrap() = Some(FfiError::SystemRefused {
            message: "enumeration denied".into(),
        });
        session.update(cx, CameraSession::retry);
        wait(cx, &session, "the system permission refusal", |session| {
            session.phase() == Phase::Ended(Ending::SystemRefused)
        });
        *cameras.listing_error.lock().unwrap() = None;
        session.update(cx, CameraSession::retry);
        wait(cx, &session, "a successful retry", |session| {
            session.phase() == Phase::Live
        });
        host.set_service_sharing(FfiServiceKind::Camera, false)?;
        wait(cx, &session, "sharing to be revoked", |session| {
            session.phase() == Phase::Ended(Ending::Revoked)
        });
        host.set_service_sharing(FfiServiceKind::Camera, true)?;
        session.update(cx, CameraSession::retry);
        wait(cx, &session, "the owner to restore access", |session| {
            session.phase() == Phase::Live
        });
        host.disable_camera()?;
        wait(cx, &session, "the camera to end", |session| {
            session.phase() == Phase::Ended(Ending::Revoked)
        });
        cx.run_until_parked();
        assert!(
            controller.controller_services()?.is_empty(),
            "an ended camera is closed"
        );
        controller.shutdown();
        host.shutdown();
        Ok(())
    }
}
