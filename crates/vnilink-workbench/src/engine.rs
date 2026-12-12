// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The engine as the window sees it: this computer's installation, opened when the
//! application starts, and what the views show of it.
//!
//! [`Engine`] is one entity for the whole application ([`Engine::global`]). It opens the
//! installation on a background thread, then keeps its published state (the paired
//! computers, this computer's name, whether it accepts connections and who uses it) in step
//! with the engine's events. A thread of its own waits on the engine's event subscription
//! and hands each event to the foreground; every change reads a fresh snapshot there,
//! off the foreground, and the latest one wins.
//!
//! What paired computers may use here ([`Access`]: the sharing policy, and the remote actions
//! allowed and supported) and this computer's own name, power and terminal limits ([`Kept`])
//! are the engine's. Access changes are serialized and take effect on screen only once
//! the engine has read back its policy. Other preferences show the requested value while
//! the write finishes.
//!
//! Some of what the engine does follows settings the workbench saves: whether it accepts
//! connections, the video codec and stream limits of the sessions this computer starts, and
//! the shell paired computers get. The engine keeps them only while it runs, so [`Engine`]
//! asks for them when the installation opens and whenever they change.
//!
//! The host's requests, scheduled actions and active peers come from the engine snapshot.
//! A window can close and reopen without losing a pending decision.
//!
//! Pairing ([`crate::pairing`]) calls the engine itself, from [`Engine::core`], and follows
//! the steps the engine announces here: a computer asking to be approved, the digits this
//! computer shows while it asks another, and whether that computer let it in.
//!
//! [`Engine::sample`] stands in with the design canvas's computers and never opens an
//! installation, for reviewing the window.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures::{
    SinkExt as _, StreamExt as _,
    channel::{mpsc, oneshot},
};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use vnilink_app::domain::{
    CoreEvent, DevicePresence, Quality, SessionPhase, SessionRole, SharingPolicy,
    SharingPolicyUpdate, SystemPolicy, SystemSupport, VideoCodec, power::PowerPolicy,
    terminal::TerminalPolicy,
};
use vnilink_app::{
    ALL_CAMERAS, Channel, DEFAULT_MICROPHONE, DEFAULT_SYSTEM, FfiAudioKind, FfiError, VnilinkCore,
};

use crate::{
    computers::{Device, Devices, Presence, Sample, Screen, System, Unavailable},
    settings::{
        Settings, UserSettings,
        model::{AudioSource, Camera, Codec, Media},
    },
};

/// How long the event thread waits for an event before it checks whether the window still
/// listens. Only bounds how long the thread outlives the engine entity.
const EVENT_WAIT: Duration = Duration::from_millis(500);
const EVENT_CAPACITY: usize = 64;

type Delivery = (Option<CoreEvent>, bool);

fn event_queue() -> (mpsc::Sender<Delivery>, mpsc::Receiver<Delivery>) {
    // futures mpsc reserves one slot per sender. The reader thread owns
    // the only sender and never clones it.
    mpsc::channel(EVENT_CAPACITY - 1)
}

fn new_decision(old: &Activity, new: &Activity) -> bool {
    (new.control.is_some() && old.control != new.control)
        || new
            .requests
            .iter()
            .any(|request| !old.requests.iter().any(|r| r.id == request.id))
        || new.notices.iter().any(|notice| {
            !old.notices
                .iter()
                .any(|n| n.operation_id == notice.operation_id)
        })
}

/// What the window is told of beyond the published state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// The computer `endpoint`, which opened this computer's invitation, asks to be
    /// approved by the digits it shows.
    ControlRequested { endpoint: String },
    /// The request from `endpoint` was answered, timed out, or it stopped waiting.
    ControlRequestEnded { endpoint: String },
    /// This computer asks `endpoint` to approve it; its person types `check` there.
    ControlCheck {
        endpoint: String,
        check: SharedString,
    },
    /// The live connection no longer owns these digits. Its final disposition
    /// can arrive later when the admission reply has been processed.
    ControlCheckEnded { endpoint: String },
    /// This computer reached `endpoint`: it was let in.
    Reached { endpoint: String },
    /// This computer's connection to `endpoint` failed: it was turned away, or could not
    /// reach it.
    ConnectFailed { endpoint: String },
    /// A folder on this computer watched with `watch_folder` changed.
    FolderChanged { watch: u64 },
    /// A lagging subscription may have lost the last change for any local watch.
    ReconcileFolders,
}

pub use vnilink_app::workbench::{Access, Kept, Relay, RelayToken, Secret};
use vnilink_app::workbench::{Activity, Reading};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HostProblem {
    Unconfirmed,
    AlreadyStarted,
    AlreadyEnded,
}

impl HostProblem {
    fn cancellation(result: Result<vnilink_app::FfiOperationState, FfiError>) -> Option<Self> {
        use vnilink_app::FfiOperationState as State;
        match result {
            Ok(State::Cancelled) => None,
            Ok(State::Executed | State::Admitted) => Some(Self::AlreadyStarted),
            Ok(State::Failed | State::Refused) => Some(Self::AlreadyEnded),
            Ok(State::Scheduled) | Err(_) => Some(Self::Unconfirmed),
        }
    }
}

#[derive(Default)]
enum AccessWrite {
    #[default]
    Idle,
    Saving,
    Checking {
        requested: Access,
        failed: bool,
    },
    Rejected,
    CleanupFailed,
}

/// The design canvas's sharing: the screen, files and the terminal, asking each time.
fn sample_access() -> Access {
    Access {
        sharing: SharingPolicy {
            view: true,
            control: true,
            files: true,
            terminal: true,
            system_audio: true,
            system_actions: true,
            ..SharingPolicy::default()
        },
        remote_actions: SystemPolicy::default(),
        supported: SystemSupport {
            lock: true,
            restart: true,
            shutdown: true,
            privacy: true,
            input_block: false,
        },
    }
}

fn sample_settings(this_computer: &str) -> Kept {
    Kept {
        name: None,
        system_name: Some(this_computer.to_owned()),
        power: PowerPolicy {
            incoming_system: true,
            incoming_display: true,
            outgoing_system: true,
            ..PowerPolicy::default()
        },
        terminal: TerminalPolicy::default(),
        relays: vec![Relay {
            url: "https://relay.example.net".to_owned(),
            token: RelayToken::Kept,
        }],
        relays_wait_for_restart: false,
    }
}

/// A shell paired computers can get.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub id: String,
    pub label: SharedString,
}

/// The shells this computer can offer, and which of them Automatic is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shells {
    pub shells: Vec<Shell>,
    pub automatic: String,
}

impl Shells {
    fn sample() -> Self {
        Self {
            shells: [("zsh", "zsh"), ("bash", "bash"), ("fish", "fish")]
                .into_iter()
                .map(|(id, label)| Shell {
                    id: id.to_owned(),
                    label: label.into(),
                })
                .collect(),
            automatic: "zsh".to_owned(),
        }
    }

    /// Automatic's shell, as it is shown.
    pub fn automatic(&self) -> Option<&Shell> {
        self.shells.iter().find(|shell| shell.id == self.automatic)
    }
}

/// A camera or sound source this computer can share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaDevice {
    pub id: String,
    pub label: SharedString,
}

/// The cameras and sound sources this computer has now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaDevices {
    pub cameras: Vec<MediaDevice>,
    pub microphones: Vec<MediaDevice>,
    pub system_audio: Vec<MediaDevice>,
    /// System default among the microphones, naming the one it is now.
    pub default_microphone: Option<SharedString>,
    /// System default among the system sound sources, naming the one it is now.
    pub default_system_audio: Option<SharedString>,
}

impl MediaDevices {
    fn sample() -> Self {
        let devices = |names: &[&str]| {
            names
                .iter()
                .map(|name| MediaDevice {
                    id: name.to_lowercase(),
                    label: (*name).into(),
                })
                .collect()
        };
        Self {
            cameras: devices(&["FaceTime HD Camera", "Studio Display Camera"]),
            microphones: devices(&["MacBook Pro Microphone", "Studio Display Microphone"]),
            system_audio: devices(&["System sound (display 1)"]),
            default_microphone: Some("System default (MacBook Pro Microphone)".into()),
            default_system_audio: Some("System default (System sound (display 1))".into()),
        }
    }

    /// Lists what this computer has. Reads devices without asking the system for consent.
    /// Blocks: run it off the foreground.
    fn list(core: &VnilinkCore) -> Self {
        let mut media = Self::default();
        match core.native_camera_devices() {
            Ok(cameras) => {
                media.cameras = cameras
                    .into_iter()
                    .map(|camera| MediaDevice {
                        id: camera.id,
                        label: camera.name.into(),
                    })
                    .collect();
            }
            Err(error) => {
                tracing::warn!(target: "vnilink::workbench", %error, "the cameras could not be listed");
            }
        }
        match core.native_audio_devices() {
            Ok(sources) => {
                for source in sources {
                    let label = SharedString::from(source.name);
                    match (source.kind, source.id.as_str()) {
                        (FfiAudioKind::Microphone, DEFAULT_MICROPHONE) => {
                            media.default_microphone = Some(label);
                        }
                        (FfiAudioKind::System, DEFAULT_SYSTEM) => {
                            media.default_system_audio = Some(label);
                        }
                        (FfiAudioKind::Microphone, _) => media.microphones.push(MediaDevice {
                            id: source.id,
                            label,
                        }),
                        (FfiAudioKind::System, _) => media.system_audio.push(MediaDevice {
                            id: source.id,
                            label,
                        }),
                    }
                }
            }
            Err(error) => {
                tracing::warn!(target: "vnilink::workbench", %error, "the sound sources could not be listed");
            }
        }
        media
    }
}

/// Whether the installation is open.
enum Status {
    Opening,
    Open(Arc<VnilinkCore>),
    Failed,
    /// A sample: nothing is opened.
    Sample,
}

pub struct Engine {
    pub(crate) activity: Activity,
    pub(crate) host_problem: Option<HostProblem>,
    read_again: bool,

    status: Status,
    devices: Devices,
    this_computer: SharedString,
    /// Whether the engine accepts connections now, as it last said.
    hosting: bool,
    hosting_failed: bool,
    host_gate: Arc<HostGate>,
    failed_sources: FailedSources,
    in_use_by: Option<SharedString>,
    /// Read with the rest; `None` until the first reading.
    access: Option<Access>,
    access_write: AccessWrite,
    /// Read with the rest; `None` until the first reading.
    kept: Option<Kept>,
    /// Read once the installation opens; `None` until then, or when it can't list them.
    shells: Option<Shells>,
    /// Listed when the installation opens and again when asked; `None` until first listed.
    media: Option<MediaDevices>,
    listing_media: Option<Task<()>>,
    /// Where a Linux screen host keeps the portal's consent; known once the installation opens.
    screen_grant: Option<std::path::PathBuf>,
    /// What the engine was last asked to use from the settings, so a settings change that
    /// leaves it as it is asks for nothing.
    asked: Option<Asked>,
    applied: Option<Asked>,
    _open: Option<Task<()>>,
    events: Option<Task<()>>,
    _activity_timer: Option<Task<()>>,
    refresh: Option<Task<()>>,
    /// Whether the chosen shell waits for the terminals open here to close.
    shell_waits: bool,
    /// Writes the last settings change; a later one waits its turn behind it.
    settings_change: Option<Task<()>>,
    /// Writes the last change to what the engine keeps; a later one waits its turn behind it.
    write: Option<Task<()>>,
    /// Changes not yet written. A reading taken meanwhile does not show what the engine keeps,
    /// which would undo a change on screen until it is written.
    writes: usize,
    write_epoch: u64,
    _settings: Option<gpui_kit::Subscription>,
    _quit: Option<gpui_kit::Subscription>,
}

struct GlobalEngine(Entity<Engine>);

impl Global for GlobalEngine {}

impl EventEmitter<EngineEvent> for Engine {}

impl Engine {
    /// Opens this computer's installation in `channel` and follows it.
    pub fn open(channel: Channel, cx: &mut Context<Self>) -> Self {
        let open = cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { VnilinkCore::open_installation(channel, false) })
                .await;
            this.update(cx, |engine, cx| engine.opened(opened, cx)).ok();
        });
        let settings = cx.observe(&Settings::global(cx), |engine, _, cx| {
            engine.apply_settings(cx)
        });
        let quit = cx.on_app_quit(|engine, cx| {
            let status = std::mem::replace(&mut engine.status, Status::Failed);
            let shutdown = match status {
                Status::Open(core) => Some(cx.background_spawn(async move { core.shutdown() })),
                Status::Opening | Status::Failed | Status::Sample => None,
            };
            async move {
                if let Some(shutdown) = shutdown {
                    shutdown.await;
                }
            }
        });
        Self {
            status: Status::Opening,
            devices: Devices::Loading,
            this_computer: SharedString::default(),
            hosting: false,
            hosting_failed: false,
            host_gate: Arc::default(),
            failed_sources: FailedSources::default(),
            in_use_by: None,
            access: None,
            kept: None,
            shells: None,
            media: None,
            listing_media: None,
            access_write: AccessWrite::Idle,
            activity: Activity::default(),
            host_problem: None,
            read_again: false,
            asked: None,
            applied: None,
            screen_grant: None,
            shell_waits: false,
            _open: Some(open),
            events: None,
            _activity_timer: None,
            refresh: None,
            settings_change: None,
            write: None,
            writes: 0,
            write_epoch: 0,
            _settings: Some(settings),
            _quit: Some(quit),
        }
    }

    /// The design canvas's `sample`, with nothing opened.
    pub fn sample(sample: Sample) -> Self {
        Self {
            status: Status::Sample,
            devices: sample.devices(),
            this_computer: sample.this_computer(),
            hosting: true,
            hosting_failed: false,
            host_gate: Arc::default(),
            failed_sources: FailedSources::default(),
            in_use_by: sample.in_use_by(),
            access: Some(sample_access()),
            kept: Some(sample_settings(&sample.this_computer())),
            shells: Some(Shells::sample()),
            media: Some(MediaDevices::sample()),
            listing_media: None,
            access_write: AccessWrite::Idle,
            activity: Activity::default(),
            host_problem: None,
            read_again: false,
            asked: None,
            applied: None,
            screen_grant: None,
            shell_waits: false,
            _open: None,
            events: None,
            _activity_timer: None,
            refresh: None,
            settings_change: None,
            write: None,
            writes: 0,
            write_epoch: 0,
            _settings: None,
            _quit: None,
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn loopback(core: Arc<VnilinkCore>) -> Self {
        Self {
            status: Status::Open(core),
            ..Self::sample(Sample::List)
        }
    }

    pub fn set_global(engine: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalEngine(engine));
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalEngine>().0.clone()
    }

    pub fn devices(&self) -> &Devices {
        &self.devices
    }

    /// This computer's name, as the others see it; empty until the engine has said.
    pub fn this_computer(&self) -> &SharedString {
        &self.this_computer
    }

    /// Whether this computer accepts connections now. Before the installation is open, and
    /// when it could not be opened, it does not.
    pub fn hosting_failed(&self) -> bool {
        self.hosting_failed
    }

    pub fn is_hosting(&self) -> bool {
        self.hosting
    }

    /// Whether the installation is still opening.
    pub fn is_opening(&self) -> bool {
        matches!(self.status, Status::Opening)
    }

    /// Whether the installation could not be opened.
    pub fn has_failed(&self) -> bool {
        matches!(self.status, Status::Failed)
    }

    /// The computer using this one now, if any.
    pub fn in_use_by(&self) -> Option<&SharedString> {
        self.in_use_by.as_ref()
    }

    /// The open installation, for the parts of the window that call the engine themselves.
    /// `None` while it opens, when it could not be opened, and for a sample.
    /// Where a Linux screen host keeps the portal's consent, once the installation is open.
    pub fn screen_grant(&self) -> Option<std::path::PathBuf> {
        self.screen_grant.clone()
    }

    pub fn core(&self) -> Option<Arc<VnilinkCore>> {
        match &self.status {
            Status::Open(core) => Some(core.clone()),
            Status::Opening | Status::Failed | Status::Sample => None,
        }
    }

    /// What paired computers may use here; `None` until the engine has been read.
    pub fn access(&self) -> Option<&Access> {
        self.access.as_ref()
    }

    pub fn access_pending(&self) -> bool {
        matches!(
            self.access_write,
            AccessWrite::Saving | AccessWrite::Checking { .. }
        )
    }

    pub fn access_notice(&self, cx: &App) -> Option<String> {
        let words = crate::language::messages(cx);
        match self.access_write {
            AccessWrite::Idle if self.failed_sources.any() => Some(words.settings_sources_failed()),
            AccessWrite::Idle => None,
            AccessWrite::Saving | AccessWrite::Checking { .. } => {
                Some(words.settings_access_saving())
            }
            AccessWrite::Rejected => Some(words.settings_access_rejected()),
            AccessWrite::CleanupFailed => Some(words.settings_access_cleanup_failed()),
        }
    }

    pub fn change_sharing(&mut self, update: SharingPolicyUpdate, cx: &mut Context<Self>) {
        let Some(mut requested) = self.access else {
            return;
        };
        update.apply(&mut requested.sharing);
        self.save_access(requested, cx, move |core| core.change_access(update));
    }

    pub fn set_remote_action(
        &mut self,
        set: fn(&mut SystemPolicy, bool),
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut requested) = self.access else {
            return;
        };
        set(&mut requested.remote_actions, on);
        self.save_access(requested, cx, move |core| {
            core.change_remote_action(set, on)
        });
    }

    fn save_access(
        &mut self,
        requested: Access,
        cx: &mut Context<Self>,
        save: impl FnOnce(&VnilinkCore) -> Result<(), vnilink_app::domain::Error> + Send + 'static,
    ) {
        if self.access_pending() || self.access == Some(requested) {
            return;
        }
        if matches!(self.status, Status::Sample) {
            self.access = Some(requested);
            cx.notify();
            return;
        }
        self.access_write = AccessWrite::Saving;
        let written = self.write(cx, save);
        cx.spawn(async move |this, cx| {
            let failed = !matches!(written.await, Ok(Ok(())));
            this.update(cx, |engine, cx| {
                engine.access_write = AccessWrite::Checking { requested, failed };
                engine.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// What the engine keeps of this computer's own settings; `None` until it is read.
    pub fn kept(&self) -> Option<&Kept> {
        self.kept.as_ref()
    }

    /// The shells this computer can offer; `None` until they are listed.
    pub fn shells(&self) -> Option<&Shells> {
        self.shells.as_ref()
    }

    /// The cameras and sound sources this computer has; `None` until they are listed.
    pub fn media(&self) -> Option<&MediaDevices> {
        self.media.as_ref()
    }

    /// Lists the cameras and sound sources again, which come and go as they are plugged in.
    pub fn list_media(&mut self, cx: &mut Context<Self>) {
        let Status::Open(core) = &self.status else {
            return;
        };
        let core = core.clone();
        self.listing_media = Some(cx.spawn(async move |this, cx| {
            let media = cx
                .background_spawn(async move { MediaDevices::list(&core) })
                .await;
            this.update(cx, |engine, cx| {
                if engine.media.as_ref() != Some(&media) {
                    engine.media = Some(media);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Makes `change` to what the engine keeps, shows it at once and writes it. The task says
    /// whether the engine took it; the next reading shows what it kept either way.
    pub fn change_kept(
        &mut self,
        change: impl FnOnce(&mut Kept),
        cx: &mut Context<Self>,
    ) -> Task<Result<(), vnilink_app::domain::Error>> {
        let Some(kept) = &mut self.kept else {
            return Task::ready(Ok(()));
        };
        let before = kept.clone();
        change(kept);
        if *kept == before {
            return Task::ready(Ok(()));
        }
        let after = kept.clone();
        let written = self.write(cx, move |core| after.save_changes(core, &before));
        cx.background_spawn(async move { written.await.unwrap_or(Ok(())) })
    }

    /// Shows a change made to what the engine keeps, writes it with `write` after the writes
    /// before it, then reads what the engine kept. The receiver says whether it was written.
    fn write(
        &mut self,
        cx: &mut Context<Self>,
        write: impl FnOnce(&VnilinkCore) -> Result<(), vnilink_app::domain::Error> + Send + 'static,
    ) -> oneshot::Receiver<Result<(), vnilink_app::domain::Error>> {
        cx.notify();
        let (done, written) = oneshot::channel();
        let Status::Open(core) = &self.status else {
            return written;
        };
        let core = core.clone();
        self.writes += 1;
        let before = self.write.take();
        self.write = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let result = cx
                .background_spawn(async move { write(&core) })
                .await;
            if let Err(error) = &result {
                tracing::warn!(target: "vnilink::workbench", %error, "a setting the engine keeps could not be changed");
            }
            this.update(cx, |engine, cx| {
                engine.writes -= 1;
                engine.write_epoch = engine.write_epoch.wrapping_add(1);
                engine.refresh(cx);
            })
            .ok();
            done.send(result).ok();
        }));
        written
    }

    pub(crate) fn host_action(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&VnilinkCore) -> bool + Send + 'static,
    ) {
        self.host_result(cx, move |core| {
            (!action(core)).then_some(HostProblem::Unconfirmed)
        });
    }

    fn host_result(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(&VnilinkCore) -> Option<HostProblem> + Send + 'static,
    ) {
        let Some(core) = self.core() else {
            self.host_problem = Some(HostProblem::Unconfirmed);
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let problem = cx.background_spawn(async move { action(&core) }).await;
            this.update(cx, |engine, cx| {
                if problem.is_some() && engine.host_problem != Some(HostProblem::AlreadyStarted) {
                    engine.host_problem = problem;
                }
                engine.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn answer_admission(&mut self, id: u64, allow: bool, cx: &mut Context<Self>) {
        if self
            .activity
            .requests
            .first()
            .is_none_or(|request| request.id != id)
        {
            return;
        }
        self.host_action(cx, move |core| {
            core.answer_admission_request(id, allow).is_ok()
        });
    }

    pub fn show_notice(&self, id: u64, cx: &App) {
        if let Some(core) = self.core() {
            let painted_at = std::time::Instant::now();
            cx.background_spawn(async move {
                core.notice_presented(id, painted_at);
            })
            .detach();
        }
    }

    pub fn cancel_notice(&mut self, id: u64, cx: &mut Context<Self>) {
        self.host_result(cx, move |core| {
            HostProblem::cancellation(core.cancel_system_action(id).map(|op| op.state))
        });
    }

    fn opened(&mut self, opened: Result<vnilink_app::Opened, FfiError>, cx: &mut Context<Self>) {
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => {
                tracing::warn!(target: "vnilink::workbench", %error, "the installation could not be opened");
                self.status = Status::Failed;
                self.devices = Devices::Unavailable(match error {
                    FfiError::StoreLocked => Unavailable::Locked,
                    FfiError::CorruptRecord | FfiError::StoreRecoveryRequired => {
                        Unavailable::Unreadable
                    }
                    _ => Unavailable::Failed,
                });
                cx.notify();
                return;
            }
        };
        for backend in opened.backends.iter().filter(|backend| !backend.ready) {
            tracing::warn!(target: "vnilink::workbench", backend = %backend.name, "a native backend is unavailable");
        }
        self.screen_grant = Some(opened.screen_grant);
        let core = Arc::new(opened.core);
        match core.workbench_events() {
            Ok(subscription) => self.events = self.follow(subscription, cx),
            Err(error) => {
                tracing::warn!(target: "vnilink::workbench", %error, "the engine's events could not be followed");
            }
        }
        // Countdown paints cannot depend on an idle period on the event stream.
        // If a subscriber is unavailable, still recover outstanding decisions.
        self._activity_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVENT_WAIT).await;
                let active = this.update(cx, |engine, cx| {
                    if !matches!(engine.status, Status::Open(_)) {
                        return false;
                    }
                    if engine.events.is_none() || engine.activity.pending() {
                        engine.refresh(cx);
                    }
                    true
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        }));
        self.list_shells(&core, cx);
        self.status = Status::Open(core);
        self.list_media(cx);
        self.apply_settings(cx);
        self.refresh(cx);
    }

    /// Lists the shells this computer can offer. They are the system's, so they are listed
    /// once.
    fn list_shells(&self, core: &Arc<VnilinkCore>, cx: &mut Context<Self>) {
        let core = core.clone();
        cx.spawn(async move |this, cx| {
            let listed = cx
                .background_spawn(async move { core.terminal_shells() })
                .await;
            let shells = match listed {
                Ok(listed) => Shells {
                    shells: listed
                        .shells
                        .into_iter()
                        .map(|shell| Shell {
                            id: shell.id,
                            label: shell.label.into(),
                        })
                        .collect(),
                    automatic: listed.automatic,
                },
                Err(error) => {
                    tracing::warn!(target: "vnilink::workbench", %error, "the shells could not be listed");
                    return;
                }
            };
            this.update(cx, |engine, cx| {
                engine.shells = Some(shells);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Hands each of the engine's events to [`Engine::handle`] on the foreground, until the
    /// returned task is dropped.
    fn follow(
        &self,
        subscription: vnilink_app::domain::EventSubscription,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let (mut sender, receiver) = event_queue();
        let thread = std::thread::Builder::new()
            .name("vnilink-workbench-events".into())
            .spawn(move || {
                use std::sync::mpsc::RecvTimeoutError;
                while !sender.is_closed() {
                    let event = match subscription.wait_event(EVENT_WAIT) {
                        Ok(event) => Some(event),
                        Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => None,
                    };
                    let missed = subscription.take_lagged() > 0;
                    if event.is_none() && !missed {
                        continue;
                    }
                    if futures::executor::block_on(sender.send((event, missed))).is_err() {
                        break;
                    }
                }
            });
        if let Err(error) = thread {
            tracing::warn!(target: "vnilink::workbench", %error, "the engine's events could not be followed");
            return None;
        }
        Some(cx.spawn(async move |this, cx| {
            let mut batches = receiver.ready_chunks(EVENT_CAPACITY);
            while let Some(batch) = batches.next().await {
                if this
                    .update(cx, |engine, cx| engine.deliver(batch, cx))
                    .is_err()
                {
                    return;
                }
            }
            this.update(cx, |engine, cx| {
                engine.events = None;
                engine.refresh(cx);
            })
            .ok();
        }))
    }

    fn deliver(&mut self, batch: Vec<Delivery>, cx: &mut Context<Self>) {
        let missed = batch.iter().any(|(_, lost)| *lost);
        let mut watches = std::collections::BTreeSet::new();
        let mut refresh = missed;
        for (event, _) in batch {
            match event {
                Some(CoreEvent::FolderChanged { watch }) => {
                    watches.insert(watch);
                }
                Some(event) => refresh |= self.handle(event, cx),
                None => {}
            }
        }
        if missed {
            cx.emit(EngineEvent::ReconcileFolders);
        } else {
            for watch in watches {
                cx.emit(EngineEvent::FolderChanged { watch });
            }
        }
        if refresh {
            self.refresh(cx);
        }
    }

    /// Preserve ordered connection outcomes, coalesce reads of replaceable state.
    fn handle(&mut self, event: CoreEvent, cx: &mut Context<Self>) -> bool {
        match event {
            CoreEvent::AdmissionRequested { .. }
            | CoreEvent::AdmissionRequestEnded { .. }
            | CoreEvent::AdmissionWaiting { .. }
            | CoreEvent::ControlRequested { .. }
            | CoreEvent::ControlRequestEnded { .. }
            | CoreEvent::SystemActionScheduled { .. }
            | CoreEvent::SystemActionEnded { .. }
            | CoreEvent::ControlCheck { .. } => true,
            CoreEvent::SessionChanged {
                role: SessionRole::Controller,
                phase,
                peer_id,
                ..
            } => {
                match phase {
                    SessionPhase::Active => cx.emit(EngineEvent::Reached { endpoint: peer_id }),
                    SessionPhase::Failed(_) => {
                        cx.emit(EngineEvent::ConnectFailed { endpoint: peer_id })
                    }
                    _ => {}
                }
                true
            }
            CoreEvent::PresenceChanged {
                endpoint_id,
                presence,
            } => {
                if presence == DevicePresence::Connected {
                    cx.emit(EngineEvent::Reached {
                        endpoint: endpoint_id,
                    });
                }
                true
            }
            CoreEvent::HostingChanged { .. }
            | CoreEvent::DevicePaired { .. }
            | CoreEvent::DeviceAuthorized { .. }
            | CoreEvent::DeviceRevoked { .. }
            | CoreEvent::DeviceUnpaired { .. }
            | CoreEvent::PeerRenamed { .. }
            | CoreEvent::RouteChanged { .. }
            | CoreEvent::SessionChanged { .. }
            | CoreEvent::HostedServiceChanged { .. } => true,
            _ => false,
        }
    }

    /// The name a paired computer is shown by, from the last snapshot.
    pub fn name_of(&self, endpoint_id: &str, cx: &App) -> SharedString {
        match &self.devices {
            Devices::Ready(devices) => devices
                .iter()
                .find(|device| device.id.as_ref() == endpoint_id)
                .map(|device| device.name.clone())
                .unwrap_or_else(|| unnamed(endpoint_id, cx)),
            Devices::Loading | Devices::Unavailable(_) => unnamed(endpoint_id, cx),
        }
    }

    /// Coalesce bursts without discarding the result of a running read.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Status::Open(core) = &self.status else {
            return;
        };
        let core = core.clone();
        if self.refresh.is_some() {
            self.read_again = true;
            return;
        }
        let epoch = self.write_epoch;
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let reading = cx
                .background_spawn(async move { core.reading() })
                .await;
            this.update(cx, |engine, cx| {
                engine.refresh.take();
                // Do not publish a pre-write snapshot as a readback.
                let again = std::mem::take(&mut engine.read_again);
                match reading {
                Ok(reading) => engine.publish_at(reading, epoch, cx),
                Err(error) => {
                    tracing::warn!(target: "vnilink::workbench", %error, "the engine could not be read");
                    engine.activity = Activity::default();
                    engine.access = None;
                    engine.kept = None;
                    engine.access_write = AccessWrite::Rejected;
                    engine.devices = Devices::Unavailable(Unavailable::Failed);
                    if matches!(error, vnilink_app::domain::Error::ShutDown | vnilink_app::domain::Error::StoreRecoveryRequired) {
                        engine.status = Status::Failed;
                        engine.events = None;
                        engine._activity_timer = None;
                        engine.hosting = false;
                    }
                    cx.notify();
                }
                }
                if again {
                    engine.refresh(cx);
                }
            })
            .ok();
        }));
    }

    #[cfg(test)]
    fn publish(&mut self, reading: Reading, cx: &mut Context<Self>) {
        self.publish_at(reading, self.write_epoch, cx);
    }

    fn publish_at(&mut self, reading: Reading, epoch: u64, cx: &mut Context<Self>) {
        for (endpoint, _) in &self.activity.checks {
            if reading.activity.checks.iter().any(|(id, _)| id == endpoint) {
                continue;
            }
            cx.emit(EngineEvent::ControlCheckEnded {
                endpoint: endpoint.clone(),
            });
            let presence = reading
                .devices
                .iter()
                .find(|peer| peer.endpoint_id == *endpoint)
                .map(|peer| peer.presence);
            match presence {
                Some(DevicePresence::Connected) => cx.emit(EngineEvent::Reached {
                    endpoint: endpoint.clone(),
                }),
                Some(DevicePresence::NotAccepting | DevicePresence::Disconnected) => {
                    cx.emit(EngineEvent::ConnectFailed {
                        endpoint: endpoint.clone(),
                    })
                }
                _ => {}
            }
        }
        let devices: Vec<Device> = reading
            .devices
            .into_iter()
            .map(|device| {
                let awaiting = reading.activity.waiting.contains(&device.endpoint_id);
                Device {
                    name: device
                        .pet_name
                        .or(device.hostname)
                        .map(SharedString::from)
                        .unwrap_or_else(|| unnamed(&device.endpoint_id, cx)),
                    system: System::of(device.os),
                    route: device.route,
                    presence: Presence::of(device.presence, awaiting),
                    screen: Screen::None,
                    id: device.endpoint_id.into(),
                }
            })
            .collect();
        let newly_pending = new_decision(&self.activity, &reading.activity);
        for (endpoint, check) in &reading.activity.checks {
            if !self
                .activity
                .checks
                .iter()
                .any(|(id, digits)| id == endpoint && digits == check)
            {
                cx.emit(EngineEvent::ControlCheck {
                    endpoint: endpoint.clone(),
                    check: check.clone().into(),
                });
            }
        }
        if self.activity.control != reading.activity.control {
            if let Some(endpoint) = self.activity.control.take() {
                cx.emit(EngineEvent::ControlRequestEnded { endpoint });
            }
            if let Some(endpoint) = reading.activity.control.clone() {
                cx.emit(EngineEvent::ControlRequested { endpoint });
            }
        }
        self.activity = reading.activity;
        if newly_pending && matches!(self.status, Status::Open(_)) {
            cx.defer(crate::app::reopen);
        }
        self.in_use_by = self.activity.peers.first().map(|(_, peer)| {
            devices
                .iter()
                .find(|device| device.id.as_ref() == peer)
                .map(|device| device.name.clone())
                .unwrap_or_else(|| unnamed(peer, cx))
        });
        self.devices = Devices::Ready(devices);
        self.hosting = reading.hosting;
        if self.writes == 0 && epoch == self.write_epoch {
            if let AccessWrite::Checking { requested, failed } = self.access_write {
                self.access_write = if requested.sharing != reading.access.sharing
                    || requested.remote_actions != reading.access.remote_actions
                {
                    AccessWrite::Rejected
                } else if failed {
                    AccessWrite::CleanupFailed
                } else {
                    AccessWrite::Idle
                };
            }
            self.access = Some(reading.access);
            self.kept = Some(reading.kept);
        }
        self.this_computer = reading.this_computer.unwrap_or_default().into();
        if self.shell_waits && !reading.terminal_open {
            self.apply_settings(cx);
        }
        cx.notify();
    }

    /// Asks the engine for what the settings say: to host or not, and the defaults it keeps
    /// only while it runs.
    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let Status::Open(core) = &self.status else {
            return;
        };
        let settings = Settings::global(cx);
        let mut wanted = Asked::from(settings.read(cx).get());
        wanted.hosting = settings.read(cx).wants_hosting();
        let retry_shell = std::mem::take(&mut self.shell_waits);
        if self.asked.as_ref() == Some(&wanted) && !retry_shell {
            return;
        }
        let gate = self.host_gate.clone();
        // Queue the stop immediately, even while a previous settings write is
        // enumerating cameras. Every later enable still waits for this stop.
        let stop = if !wanted.hosting && self.asked.as_ref().is_none_or(|old| old.hosting) {
            gate.invalidate();
            let gate = gate.clone();
            let core = core.clone();
            Some(cx.background_spawn(async move { gate.serialized(|| core.stop_hosting()) }))
        } else {
            None
        };
        let ticket = gate.ticket();
        self.asked = Some(wanted.clone());
        let core = core.clone();
        let previous = self.settings_change.take();
        self.settings_change = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let mut stop_failed = false;
            if let Some(stop) = stop && let Err(error) = stop.await {
                tracing::warn!(target: "vnilink::workbench", %error, "hosting could not be stopped");
                stop_failed = true;
            }
            let Ok((before, failed)) = this.read_with(cx, |engine, _| (engine.applied.clone(), engine.failed_sources)) else {
                return;
            };
            let (wanted, applied) = cx
                .background_spawn(async move {
                    let mut result = wanted.apply(&core, before.as_ref(), retry_shell, failed);
                    result.hosting_failed = stop_failed;
                    if wanted.hosting && before.as_ref().is_none_or(|old| !old.hosting)
                        && let Some(Err(error)) = gate.enable(ticket, || core.start_hosting()) {
                        tracing::warn!(target: "vnilink::workbench", %error, "hosting could not be started");
                        result.hosting_failed = true;
                    }
                    (wanted, result)
                })
                .await;
            this.update(cx, |engine, cx| {
                engine.shell_waits |= applied.shell_waits;
                engine.failed_sources = applied.failed_sources;
                if applied.failed_sources.any() && engine.asked.as_ref() == Some(&wanted) {
                    engine.asked = None;
                }
                if applied.hosting_failed {
                    if engine.asked.as_ref() == Some(&wanted) {
                        engine.asked = None;
                    }
                    engine.applied = None;
                    engine.hosting_failed = true;
                } else {
                    engine.applied = Some(wanted);
                    engine.hosting_failed = false;
                }
                engine.refresh(cx);
                cx.notify();
            })
            .ok();
        }));
    }
}

/// What the engine is asked to use from the person's settings. The engine keeps all but
/// hosting only while it runs, so they are asked for each time the installation opens.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    hosting: bool,
    codec: Option<VideoCodec>,
    quality: Option<Quality>,
    shell: Option<String>,
    media: Media,
}

impl Asked {
    fn from(settings: &UserSettings) -> Self {
        let limits = settings.remote_desktop.limits;
        Self {
            hosting: settings.general.accept_connections,
            codec: match settings.remote_desktop.codec {
                Codec::Automatic => None,
                Codec::H264 => Some(VideoCodec::H264),
                Codec::H265 => Some(VideoCodec::H265),
                Codec::Vp8 => Some(VideoCodec::Vp8),
                Codec::Vp9 => Some(VideoCodec::Vp9),
                Codec::Av1 => Some(VideoCodec::Av1),
            },
            // The settings bound each limit as the engine does, so this only fails if the
            // two disagree; the engine then keeps its own defaults.
            quality: Quality::new(
                limits.bandwidth_kbps.get(),
                u8::try_from(limits.frame_rate.get()).unwrap_or(u8::MAX),
                u16::try_from(limits.width.get()).unwrap_or(u16::MAX),
                u16::try_from(limits.height.get()).unwrap_or(u16::MAX),
            )
            .ok(),
            shell: settings.terminal.shell.clone(),
            media: settings.media.clone(),
        }
    }

    /// Writes what differs from `before`, everything when nothing was asked before, and the
    /// shell again when `retry_shell`. Blocks: run it off the foreground.
    fn apply(
        &self,
        core: &VnilinkCore,
        before: Option<&Self>,
        retry_shell: bool,
        failed: FailedSources,
    ) -> Applied {
        let mut applied = Applied::default();
        let changed = |differs: &dyn Fn(&Self) -> bool| before.is_none_or(differs);
        if changed(&|before| before.codec != self.codec)
            && let Err(error) = core.prefer_codec(self.codec)
        {
            tracing::warn!(target: "vnilink::workbench", %error, "the video codec could not be set");
        }
        if let Some(quality) = self.quality
            && changed(&|before| before.quality != self.quality)
            && let Err(error) = core.prefer_quality(quality)
        {
            tracing::warn!(target: "vnilink::workbench", %error, "the stream limits could not be set");
        }
        if retry_shell || changed(&|before| before.shell != self.shell) {
            match core.set_terminal_shell(self.shell.clone()) {
                Ok(()) => {}
                // A shell is open here: the change waits until none is.
                Err(FfiError::Busy) => applied.shell_waits = true,
                Err(error) => {
                    tracing::warn!(target: "vnilink::workbench", %error, "the terminal shell could not be set");
                }
            }
        }
        if failed.camera || changed(&|before| before.media.camera != self.media.camera) {
            let offered = match &self.media.camera {
                Camera::Off => core.disable_camera(),
                Camera::All => core.enable_native_camera(vec![ALL_CAMERAS.to_owned()]),
                Camera::Only(id) => core.enable_native_camera(vec![id.clone()]),
            };
            if let Err(error) = offered {
                applied.failed_sources.camera = true;
                tracing::warn!(target: "vnilink::workbench", %error, "the cameras could not be offered");
            }
        }
        for (kind, source, default, previous, retry, failure) in [
            (
                FfiAudioKind::Microphone,
                &self.media.microphone,
                DEFAULT_MICROPHONE,
                before.map(|previous| &previous.media.microphone),
                failed.microphone,
                &mut applied.failed_sources.microphone,
            ),
            (
                FfiAudioKind::System,
                &self.media.system_audio,
                DEFAULT_SYSTEM,
                before.map(|previous| &previous.media.system_audio),
                failed.system_audio,
                &mut applied.failed_sources.system_audio,
            ),
        ] {
            if !retry && previous == Some(source) {
                continue;
            }
            let ids = match source {
                AudioSource::SystemDefault => vec![default.to_owned()],
                AudioSource::Off => Vec::new(),
                AudioSource::Device(id) => vec![id.clone()],
            };
            if let Err(error) = core.set_native_audio_source(kind, ids) {
                *failure = true;
                tracing::warn!(target: "vnilink::workbench", %error, ?kind, "the sound source could not be offered");
            }
        }
        applied
    }
}

/// Only native start and stop take this lock, always off the foreground.
/// A stop invalidates all older enables before it waits for an in-flight call.
#[derive(Default)]
struct HostGate {
    revision: AtomicU64,
    order: Mutex<()>,
}

impl HostGate {
    fn ticket(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn invalidate(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    fn serialized<T>(&self, action: impl FnOnce() -> T) -> T {
        let _guard = self.order.lock().unwrap_or_else(|error| error.into_inner());
        action()
    }

    fn enable<T>(&self, ticket: u64, start: impl FnOnce() -> T) -> Option<T> {
        self.serialized(|| (ticket == self.ticket()).then(start))
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FailedSources {
    camera: bool,
    microphone: bool,
    system_audio: bool,
}

impl FailedSources {
    fn any(self) -> bool {
        self.camera || self.microphone || self.system_audio
    }
}

/// What asking the engine left to do.
#[derive(Debug, Default)]
struct Applied {
    hosting_failed: bool,
    failed_sources: FailedSources,
    /// The shell was refused while a terminal is open, so it is asked for again later.
    shell_waits: bool,
}

/// The name of a computer that has not said its own: the start of its id.
fn unnamed(endpoint_id: &str, cx: &App) -> SharedString {
    let short: String = endpoint_id.chars().take(8).collect();
    crate::language::messages(cx).device_unnamed(short).into()
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use vnilink_app::domain::{DeviceInfo, DevicePresence, Grants, OperatingSystem};

    use super::*;

    #[test]
    fn a_late_cancel_never_reports_success_or_offers_another_cancel() {
        use vnilink_app::FfiOperationState as State;
        for state in [State::Executed, State::Admitted] {
            assert_eq!(
                HostProblem::cancellation(Ok(state)),
                Some(HostProblem::AlreadyStarted)
            );
        }
        for state in [State::Failed, State::Refused] {
            assert_eq!(
                HostProblem::cancellation(Ok(state)),
                Some(HostProblem::AlreadyEnded)
            );
        }
        assert_eq!(HostProblem::cancellation(Ok(State::Cancelled)), None);
        assert_eq!(
            HostProblem::cancellation(Err(FfiError::ShutDown)),
            Some(HostProblem::Unconfirmed)
        );
    }

    #[test]
    fn stop_fences_every_queued_enable_even_after_a_new_enable() {
        let gate = HostGate::default();
        let stale = gate.ticket();
        gate.invalidate();
        assert_eq!(gate.enable(stale, || panic!("obsolete start")), None::<()>);
        assert_eq!(gate.enable(gate.ticket(), || true), Some(true));
        assert_eq!(gate.enable(stale, || panic!("late start")), None::<()>);
    }

    #[test]
    fn a_stalled_foreground_has_a_fixed_event_budget_and_recovers() {
        let (mut sender, mut receiver) = event_queue();
        let event = || (Some(CoreEvent::FolderChanged { watch: 42 }), false);
        for _ in 0..EVENT_CAPACITY {
            sender.try_send(event()).unwrap();
        }
        for _ in 0..10_000 {
            assert!(sender.try_send(event()).unwrap_err().is_full());
        }
        assert_eq!(receiver.try_recv().unwrap(), event());
        sender.try_send((None, true)).unwrap();
        for _ in 1..EVENT_CAPACITY {
            assert_eq!(receiver.try_recv().unwrap(), event());
        }
        assert_eq!(receiver.try_recv().unwrap(), (None, true));
        drop(receiver);
        assert!(sender.try_send(event()).unwrap_err().is_disconnected());
    }

    #[gpui::test]
    fn folder_bursts_coalesce_and_overflow_reconciles_every_watch(cx: &mut TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        let engine = cx.new(|_| Engine::sample(Sample::Empty));
        let events = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&engine, move |_, event: &EngineEvent, _| {
                events.borrow_mut().push(event.clone());
            })
        });
        let changed = (Some(CoreEvent::FolderChanged { watch: 7 }), false);
        engine.update(cx, |engine, cx| {
            engine.deliver(vec![changed.clone(); EVENT_CAPACITY], cx)
        });
        engine.update(cx, |engine, cx| {
            engine.deliver(vec![changed, (None, true)], cx)
        });
        assert_eq!(
            *events.borrow(),
            vec![
                EngineEvent::FolderChanged { watch: 7 },
                EngineEvent::ReconcileFolders
            ]
        );
    }

    #[test]
    fn a_second_decision_reopens_the_window_even_if_the_first_is_pending() {
        use vnilink_app::domain::{ScheduledSystemAction, SystemAction};
        let activity = |operation_id, remaining_ms| Activity {
            control: Some("pairing".into()),
            notices: vec![ScheduledSystemAction {
                operation_id,
                action: SystemAction::Restart,
                endpoint_id: "peer".into(),
                remaining_ms,
            }],
            ..Activity::default()
        };
        let old = activity(1, 2000);
        assert!(!new_decision(&old, &activity(1, 1000)));
        assert!(new_decision(&old, &activity(2, 1000)));
        assert!(!new_decision(&old, &Activity::default()));
    }

    fn device(id: &str, hostname: Option<&str>, pet_name: Option<&str>) -> DeviceInfo {
        DeviceInfo {
            os: Some(OperatingSystem::Linux),
            presence: DevicePresence::Connected,
            route: None,
            endpoint_id: id.to_owned(),
            hostname: hostname.map(str::to_owned),
            pet_name: pet_name.map(str::to_owned),
            relays: Vec::new(),
            direct: Vec::new(),
            grants: Grants::default(),
        }
    }

    #[test]
    fn the_engine_is_asked_for_the_saved_codec_limits_and_shell() {
        let mut settings = UserSettings::default();
        let asked = Asked::from(&settings);
        assert_eq!(
            asked.codec, None,
            "Automatic leaves the choice to the engine"
        );
        assert_eq!(asked.quality, Quality::new(50000, 30, 1920, 1080).ok());
        assert_eq!(asked.shell, None);

        settings.remote_desktop.codec = Codec::Av1;
        settings.terminal.shell = Some("zsh".into());
        let asked = Asked::from(&settings);
        assert_eq!(asked.codec, Some(VideoCodec::Av1));
        assert_eq!(asked.shell.as_deref(), Some("zsh"));
    }

    /// The cards as a person reads them: name, system and status.
    fn cards(engine: &Engine, cx: &App) -> Vec<String> {
        let Devices::Ready(devices) = engine.devices() else {
            unreachable!("a reading publishes a list");
        };
        devices
            .iter()
            .map(|device| {
                format!(
                    "{} ({}): {}",
                    device.name,
                    device.system.map_or("", System::name),
                    device.presence.status(crate::language::messages(cx))
                )
            })
            .collect()
    }

    #[gpui::test]
    fn a_rejected_write_cannot_publish_the_requested_policy(cx: &mut TestAppContext) {
        let engine = cx.new(|_| Engine::sample(Sample::Empty));
        let reading = || Reading {
            devices: Vec::new(),
            hosting: true,
            this_computer: None,
            activity: Activity::default(),
            access: sample_access(),
            kept: sample_settings("Studio Mac"),
            terminal_open: false,
        };
        let files = |engine: &Entity<Engine>, cx: &mut TestAppContext| {
            engine.read_with(cx, |engine, _| engine.access().expect("read").sharing.files)
        };
        engine.update(cx, |engine, cx| {
            let mut requested = engine.access.unwrap();
            requested.sharing.files = false;
            engine.access_write = AccessWrite::Checking {
                requested,
                failed: true,
            };
            engine.writes = 1;
            engine.publish(reading(), cx);
            assert!(engine.access_pending());
        });
        assert!(
            files(&engine, cx),
            "the last effective policy remains visible"
        );
        engine.update(cx, |engine, cx| {
            engine.writes = 0;
            engine.write_epoch = 1;
            engine.publish_at(reading(), 0, cx);
            assert!(
                engine.access_pending(),
                "a pre-write read cannot settle the change"
            );
            engine.publish(reading(), cx);
            assert!(matches!(engine.access_write, AccessWrite::Rejected));
            engine.access_write = AccessWrite::Checking {
                requested: engine.access.unwrap(),
                failed: true,
            };
            engine.publish(reading(), cx);
            assert!(matches!(engine.access_write, AccessWrite::CleanupFailed));
        });
        assert!(files(&engine, cx));
    }

    #[gpui::test]
    fn a_reading_names_each_computer_as_its_person_does_and_says_who_uses_this_one(
        cx: &mut TestAppContext,
    ) {
        let engine = cx.new(|_| Engine::sample(Sample::Empty));
        cx.update(crate::language::english);
        engine.update(cx, |engine, cx| {
            engine.publish(
                Reading {
                    devices: vec![
                        device("b0b0b0b0b0", Some("build-box"), Some("Build box")),
                        device("c0ffee00aa", Some("studio"), None),
                        device("d00dd00d42", None, None),
                    ],
                    hosting: true,
                    this_computer: Some("Atelier".into()),
                    activity: Activity {
                        waiting: std::collections::HashSet::from(["c0ffee00aa".into()]),
                        peers: vec![(1, "d00dd00d42".into())],
                        ..Activity::default()
                    },
                    access: sample_access(),
                    kept: sample_settings("Studio Mac"),
                    terminal_open: false,
                },
                cx,
            );
        });
        let engine = engine.read_with(cx, |engine, cx| {
            (
                cards(engine, cx),
                engine.this_computer().clone(),
                engine.is_hosting(),
                engine.in_use_by().cloned(),
            )
        });
        assert_eq!(
            engine,
            (
                vec![
                    "Build box (Linux): Connected".to_owned(),
                    "studio (Linux): Waiting to be allowed".to_owned(),
                    "Computer \u{2068}d00dd00d\u{2069} (Linux): Connected".to_owned(),
                ],
                "Atelier".into(),
                true,
                Some("Computer \u{2068}d00dd00d\u{2069}".into()),
            ),
            "a chosen name wins over the hostname, a computer with neither is named by its id, \
             and the computer using this one is named as its card is"
        );
    }
}
