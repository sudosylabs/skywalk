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
//! are the engine's; [`Engine::change_sharing`], [`Engine::set_remote_actions`] and
//! [`Engine::change_kept`] show a change at once and write it off the foreground, one after
//! another, and the next reading shows what the engine kept.
//!
//! Some of what the engine does follows settings the workbench saves: whether it accepts
//! connections, the video codec and stream limits of the sessions this computer starts, and
//! the shell paired computers get. The engine keeps them only while it runs, so [`Engine`]
//! asks for them when the installation opens and whenever they change.
//!
//! A paired computer that asks to use what this one shares is announced as
//! [`EngineEvent::AdmissionRequested`]; the window puts the question to its person and
//! answers with [`Engine::answer_admission`]. An unanswered request is declined by the
//! engine at its deadline.
//!
//! Pairing ([`crate::pairing`]) calls the engine itself, from [`Engine::core`], and follows
//! the steps the engine announces here: a computer asking to be approved, the digits this
//! computer shows while it asks another, and whether that computer let it in.
//!
//! [`Engine::sample`] stands in with the design canvas's computers and never opens an
//! installation, for reviewing the window.

use std::{collections::HashSet, sync::Arc, time::Duration};

use futures::{
    StreamExt as _,
    channel::{mpsc, oneshot},
};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use vnilink::{
    CoreEvent, CustomRelay, DevicePresence, Quality, RelaySettings, ServicePhase, SessionPhase,
    SessionRole, SharingPolicy, SharingPolicyUpdate, SystemPolicy, SystemSupport, VideoCodec,
    power::PowerPolicy, terminal::TerminalPolicy,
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

/// What the window is told of beyond the published state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// `from` asks to start using what this computer shares; answer with
    /// [`Engine::answer_admission`] before the engine declines it at its deadline.
    AdmissionRequested { request: u64, from: SharedString },
    /// Request `request` was answered, timed out, or its computer stopped waiting.
    AdmissionEnded { request: u64 },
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
    /// This computer reached `endpoint`: it was let in.
    Reached { endpoint: String },
    /// This computer's connection to `endpoint` failed: it was turned away, or could not
    /// reach it.
    ConnectFailed { endpoint: String },
    /// A folder on this computer watched with `watch_folder` changed.
    FolderChanged { watch: u64 },
}

/// What paired computers may use here, as the engine keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub sharing: SharingPolicy,
    /// The remote actions this computer allows.
    pub remote_actions: SystemPolicy,
    /// The remote actions this computer can carry out.
    pub supported: SystemSupport,
}

impl Access {
    /// The design canvas's sharing: the screen, files and the terminal, asking each time.
    fn sample() -> Self {
        Self {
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
}

/// What the engine keeps of this computer's own settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The name chosen for this computer; `None` uses the system's.
    pub name: Option<String>,
    /// The system's name for this computer, which paired computers are told when none was
    /// chosen.
    pub system_name: Option<String>,
    pub power: PowerPolicy,
    pub terminal: TerminalPolicy,
    /// The relays saved for the next start; empty uses VniLink's public relays.
    pub relays: Vec<Relay>,
    /// Whether the relays in use differ from the saved ones until VniLink restarts.
    pub relays_wait_for_restart: bool,
}

/// A relay saved for this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relay {
    pub url: String,
    pub token: RelayToken,
}

/// The token a relay is reached with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayToken {
    None,
    /// The engine keeps one, and never shows it.
    Kept,
    /// Typed for a relay being added; given to the engine once, with it.
    New(Secret),
}

/// A secret typed into the window, never written to the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(…)")
    }
}

impl Kept {
    fn sample(this_computer: &str) -> Self {
        Self {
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

    /// Writes what differs from `before`. Blocks: run it off the foreground.
    fn write(&self, core: &vnilink::Core, before: &Self) -> Result<(), vnilink::Error> {
        if self.name != before.name {
            core.set_computer_name(self.name.as_deref())?;
        }
        if self.power != before.power {
            core.set_power_policy(self.power)?;
        }
        if self.terminal != before.terminal {
            core.set_terminal_policy(self.terminal)?;
        }
        if self.relays != before.relays {
            core.set_relay(self.relay_settings(core)?)?;
        }
        Ok(())
    }

    /// The relays to save: each saved one with the token the engine keeps, and each new one
    /// with the token typed for it, if any.
    fn relay_settings(&self, core: &vnilink::Core) -> Result<RelaySettings, vnilink::Error> {
        if self.relays.is_empty() {
            return Ok(RelaySettings::public_n0());
        }
        let saved = match core.relay_configuration()? {
            RelaySettings::Custom(saved) => saved,
            RelaySettings::Public => Vec::new(),
        };
        let relays = self
            .relays
            .iter()
            .map(|relay| {
                match (
                    &relay.token,
                    saved.iter().find(|saved| saved.url() == relay.url),
                ) {
                    (RelayToken::New(Secret(token)), _) => {
                        CustomRelay::new(relay.url.clone())?.with_auth_token(token.clone())
                    }
                    (_, Some(saved)) => Ok(saved.clone()),
                    (_, None) => CustomRelay::new(relay.url.clone()),
                }
            })
            .collect::<Result<_, _>>()?;
        RelaySettings::custom(relays)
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
    status: Status,
    devices: Devices,
    this_computer: SharedString,
    /// Whether the engine accepts connections now, as it last said.
    hosting: bool,
    in_use_by: Option<SharedString>,
    /// Read with the rest; `None` until the first reading.
    access: Option<Access>,
    /// Read with the rest; `None` until the first reading.
    kept: Option<Kept>,
    /// Read once the installation opens; `None` until then, or when it can't list them.
    shells: Option<Shells>,
    /// Listed when the installation opens and again when asked; `None` until first listed.
    media: Option<MediaDevices>,
    listing_media: Option<Task<()>>,
    /// Computers this one waits at to be allowed.
    awaiting_approval: HashSet<String>,
    /// Where a Linux screen host keeps the portal's consent; known once the installation opens.
    screen_grant: Option<std::path::PathBuf>,
    /// What the engine was last asked to use from the settings, so a settings change that
    /// leaves it as it is asks for nothing.
    asked: Option<Asked>,
    _open: Option<Task<()>>,
    _events: Option<Task<()>>,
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
    _settings: Option<gpui_kit::Subscription>,
    _quit: Option<gpui_kit::Subscription>,
}

struct GlobalEngine(Entity<Engine>);

impl Global for GlobalEngine {}

impl EventEmitter<EngineEvent> for Engine {}

/// What a refresh reads from the engine.
struct Reading {
    devices: Vec<vnilink::DeviceInfo>,
    hosting: bool,
    this_computer: Option<String>,
    /// The paired computers using a service here now.
    users: Vec<String>,
    access: Access,
    kept: Kept,
    /// Whether a terminal is open here, kept while its computer is away included.
    terminal_open: bool,
}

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
            in_use_by: None,
            access: None,
            kept: None,
            shells: None,
            media: None,
            listing_media: None,
            awaiting_approval: HashSet::new(),
            asked: None,
            screen_grant: None,
            shell_waits: false,
            _open: Some(open),
            _events: None,
            refresh: None,
            settings_change: None,
            write: None,
            writes: 0,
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
            in_use_by: sample.in_use_by(),
            access: Some(Access::sample()),
            kept: Some(Kept::sample(&sample.this_computer())),
            shells: Some(Shells::sample()),
            media: Some(MediaDevices::sample()),
            listing_media: None,
            awaiting_approval: HashSet::new(),
            asked: None,
            screen_grant: None,
            shell_waits: false,
            _open: None,
            _events: None,
            refresh: None,
            settings_change: None,
            write: None,
            writes: 0,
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

    /// Changes what paired computers may use here. Turning something off ends its use at once.
    pub fn change_sharing(&mut self, update: SharingPolicyUpdate, cx: &mut Context<Self>) {
        let Some(access) = &mut self.access else {
            return;
        };
        update.apply(&mut access.sharing);
        drop(self.write(cx, move |core| core.change_sharing_policy(update)));
    }

    /// Changes which remote actions paired computers may take here.
    pub fn set_remote_actions(&mut self, policy: SystemPolicy, cx: &mut Context<Self>) {
        let Some(access) = &mut self.access else {
            return;
        };
        access.remote_actions = policy;
        drop(self.write(cx, move |core| core.set_system_policy(policy)));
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
    ) -> Task<Result<(), vnilink::Error>> {
        let Some(kept) = &mut self.kept else {
            return Task::ready(Ok(()));
        };
        let before = kept.clone();
        change(kept);
        if *kept == before {
            return Task::ready(Ok(()));
        }
        let after = kept.clone();
        let written = self.write(cx, move |core| after.write(core, &before));
        cx.background_spawn(async move { written.await.unwrap_or(Ok(())) })
    }

    /// Shows a change made to what the engine keeps, writes it with `write` after the writes
    /// before it, then reads what the engine kept. The receiver says whether it was written.
    fn write(
        &mut self,
        cx: &mut Context<Self>,
        write: impl FnOnce(&vnilink::Core) -> Result<(), vnilink::Error> + Send + 'static,
    ) -> oneshot::Receiver<Result<(), vnilink::Error>> {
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
                .background_spawn(async move { write(core.core()) })
                .await;
            if let Err(error) = &result {
                tracing::warn!(target: "vnilink::workbench", %error, "a setting the engine keeps could not be changed");
            }
            this.update(cx, |engine, cx| {
                engine.writes -= 1;
                engine.refresh(cx);
            })
            .ok();
            done.send(result).ok();
        }));
        written
    }

    /// Answers admission request `request`. An answer to a request that already ended is
    /// ignored by the engine.
    pub fn answer_admission(&self, request: u64, allow: bool, cx: &mut Context<Self>) {
        let Status::Open(core) = &self.status else {
            return;
        };
        let core = core.clone();
        cx.background_spawn(async move {
            if let Err(error) = core.core().answer_admission_request(request, allow) {
                tracing::info!(target: "vnilink::workbench", %error, "an admission answer was not taken");
            }
        })
        .detach();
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
        match core.core().subscribe() {
            Ok(subscription) => self._events = Some(self.follow(subscription, cx)),
            Err(error) => {
                tracing::warn!(target: "vnilink::workbench", %error, "the engine's events could not be followed");
            }
        }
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
    fn follow(&self, subscription: vnilink::EventSubscription, cx: &mut Context<Self>) -> Task<()> {
        let (sender, mut receiver) = mpsc::unbounded();
        let thread = std::thread::Builder::new()
            .name("vnilink-workbench-events".into())
            .spawn(move || {
                while !sender.is_closed() {
                    if let Some(event) = subscription.recv_timeout(EVENT_WAIT) {
                        // Events the window missed are read again from the snapshot below.
                        if subscription.take_lagged() > 0 {
                            tracing::debug!(target: "vnilink::workbench", "engine events were dropped");
                        }
                        if sender.unbounded_send(event).is_err() {
                            break;
                        }
                    }
                }
            });
        if let Err(error) = thread {
            tracing::warn!(target: "vnilink::workbench", %error, "the engine's events could not be followed");
        }
        cx.spawn(async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this
                    .update(cx, |engine, cx| engine.handle(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn handle(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::AdmissionRequested {
                request_id,
                endpoint_id,
                ..
            } => {
                let from = self.name_of(&endpoint_id, cx);
                cx.emit(EngineEvent::AdmissionRequested {
                    request: request_id,
                    from,
                });
            }
            CoreEvent::AdmissionRequestEnded { request_id } => {
                cx.emit(EngineEvent::AdmissionEnded {
                    request: request_id,
                });
            }
            CoreEvent::AdmissionWaiting {
                endpoint_id,
                waiting,
            } => {
                if waiting {
                    self.awaiting_approval.insert(endpoint_id);
                } else {
                    self.awaiting_approval.remove(&endpoint_id);
                }
                self.refresh(cx);
            }
            CoreEvent::ControlRequested { endpoint_id } => {
                cx.emit(EngineEvent::ControlRequested {
                    endpoint: endpoint_id,
                });
            }
            CoreEvent::ControlRequestEnded { endpoint_id } => {
                cx.emit(EngineEvent::ControlRequestEnded {
                    endpoint: endpoint_id,
                });
            }
            CoreEvent::ControlCheck { endpoint_id, check } => {
                cx.emit(EngineEvent::ControlCheck {
                    endpoint: endpoint_id,
                    check: check.into(),
                });
            }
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
                self.refresh(cx);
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
                self.refresh(cx);
            }
            CoreEvent::FolderChanged { watch } => cx.emit(EngineEvent::FolderChanged { watch }),
            CoreEvent::HostingChanged { .. }
            | CoreEvent::DevicePaired { .. }
            | CoreEvent::DeviceAuthorized { .. }
            | CoreEvent::DeviceRevoked { .. }
            | CoreEvent::DeviceUnpaired { .. }
            | CoreEvent::PeerRenamed { .. }
            | CoreEvent::RouteChanged { .. }
            | CoreEvent::SessionChanged { .. }
            | CoreEvent::HostedServiceChanged { .. } => self.refresh(cx),
            _ => {}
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

    /// Reads the engine's state again, replacing a read still in progress.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Status::Open(core) = &self.status else {
            return;
        };
        let core = core.clone();
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let reading = cx
                .background_spawn(async move { read(core.core()) })
                .await;
            this.update(cx, |engine, cx| match reading {
                Ok(reading) => engine.publish(reading, cx),
                Err(error) => {
                    tracing::warn!(target: "vnilink::workbench", %error, "the engine could not be read");
                }
            })
            .ok();
        }));
    }

    fn publish(&mut self, reading: Reading, cx: &mut Context<Self>) {
        let devices: Vec<Device> = reading
            .devices
            .into_iter()
            .map(|device| {
                let awaiting = self.awaiting_approval.contains(&device.endpoint_id);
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
        self.in_use_by = reading.users.first().map(|peer| {
            devices
                .iter()
                .find(|device| device.id.as_ref() == peer)
                .map(|device| device.name.clone())
                .unwrap_or_else(|| unnamed(peer, cx))
        });
        self.devices = Devices::Ready(devices);
        self.hosting = reading.hosting;
        if self.writes == 0 {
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
        let wanted = Asked::from(Settings::global(cx).read(cx).get());
        let retry_shell = std::mem::take(&mut self.shell_waits);
        if self.asked.as_ref() == Some(&wanted) && !retry_shell {
            return;
        }
        let before = self.asked.replace(wanted.clone());
        let core = core.clone();
        let previous = self.settings_change.take();
        self.settings_change = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let applied = cx
                .background_spawn(async move { wanted.apply(&core, before.as_ref(), retry_shell) })
                .await;
            if applied.shell_waits {
                this.update(cx, |engine, _| engine.shell_waits = true).ok();
            }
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
    fn apply(&self, core: &VnilinkCore, before: Option<&Self>, retry_shell: bool) -> Applied {
        let mut applied = Applied::default();
        let changed = |differs: &dyn Fn(&Self) -> bool| before.is_none_or(differs);
        if changed(&|before| before.hosting != self.hosting) {
            let hosting = if self.hosting {
                core.start_hosting()
            } else {
                core.stop_hosting()
            };
            if let Err(error) = hosting {
                tracing::warn!(target: "vnilink::workbench", %error, wanted = self.hosting, "hosting could not be changed");
            }
        }
        if changed(&|before| before.codec != self.codec)
            && let Err(error) = core.core().set_desktop_codec_default(self.codec)
        {
            tracing::warn!(target: "vnilink::workbench", %error, "the video codec could not be set");
        }
        if let Some(quality) = self.quality
            && changed(&|before| before.quality != self.quality)
            && let Err(error) = core.core().set_desktop_quality_defaults(quality)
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
        if changed(&|before| before.media.camera != self.media.camera) {
            let offered = match &self.media.camera {
                Camera::Off => core.disable_camera(),
                Camera::All => core.enable_native_camera(vec![ALL_CAMERAS.to_owned()]),
                Camera::Only(id) => core.enable_native_camera(vec![id.clone()]),
            };
            if let Err(error) = offered {
                tracing::warn!(target: "vnilink::workbench", %error, "the cameras could not be offered");
            }
        }
        if changed(&|before| {
            before.media.microphone != self.media.microphone
                || before.media.system_audio != self.media.system_audio
        }) {
            let ids = |source: &AudioSource, default: &str| match source {
                AudioSource::SystemDefault => vec![default.to_owned()],
                AudioSource::Off => Vec::new(),
                AudioSource::Device(id) => vec![id.clone()],
            };
            let offered = core.enable_native_audio(
                ids(&self.media.microphone, DEFAULT_MICROPHONE),
                ids(&self.media.system_audio, DEFAULT_SYSTEM),
            );
            // A chosen device that is not connected offers no sound rather than the last
            // choice's.
            if let Err(error) = offered {
                tracing::warn!(target: "vnilink::workbench", %error, "the sound sources could not be offered");
                if let Err(error) = core.enable_native_audio(Vec::new(), Vec::new()) {
                    tracing::warn!(target: "vnilink::workbench", %error, "sound could not be turned off");
                }
            }
        }
        applied
    }
}

/// What asking the engine left to do.
#[derive(Debug, Default)]
struct Applied {
    /// The shell was refused while a terminal is open, so it is asked for again later.
    shell_waits: bool,
}

/// What the window shows of the engine now. Blocks: run it off the foreground.
fn read(core: &vnilink::Core) -> Result<Reading, vnilink::Error> {
    let snapshot = core.snapshot()?;
    let name = core.computer_name()?;
    let kept = Kept {
        name: name.chosen.clone(),
        system_name: name.system.clone(),
        power: core.power_policy()?,
        terminal: core.terminal_policy()?,
        relays: match core.relay_configuration()? {
            RelaySettings::Public => Vec::new(),
            RelaySettings::Custom(relays) => relays
                .iter()
                .map(|relay| Relay {
                    url: relay.url().to_owned(),
                    token: if relay.has_auth_token() {
                        RelayToken::Kept
                    } else {
                        RelayToken::None
                    },
                })
                .collect(),
        },
        relays_wait_for_restart: core.relay_restart_required()?,
    };
    let access = Access {
        sharing: core.sharing_policy()?,
        remote_actions: core.system_policy()?,
        supported: core.system_support()?.0,
    };
    let users = core
        .hosted_services()?
        .into_iter()
        .filter(|service| service.phase == ServicePhase::Active)
        .map(|service| service.peer_id)
        .collect();
    Ok(Reading {
        devices: snapshot.devices,
        hosting: snapshot.hosting,
        this_computer: name.chosen.or(name.system),
        users,
        access,
        kept,
        terminal_open: !core.hosted_terminal_sessions()?.is_empty(),
    })
}

/// The name of a computer that has not said its own: the start of its id.
fn unnamed(endpoint_id: &str, cx: &App) -> SharedString {
    let short: String = endpoint_id.chars().take(8).collect();
    crate::language::messages(cx).device_unnamed(short).into()
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use vnilink::{DeviceInfo, DevicePresence, Grants, OperatingSystem};

    use super::*;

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
    fn a_reading_taken_while_a_sharing_change_is_written_does_not_undo_it(cx: &mut TestAppContext) {
        let engine = cx.new(|_| Engine::sample(Sample::Empty));
        let reading = || Reading {
            devices: Vec::new(),
            hosting: true,
            this_computer: None,
            users: Vec::new(),
            access: Access::sample(),
            kept: Kept::sample("Studio Mac"),
            terminal_open: false,
        };
        let files = |engine: &Entity<Engine>, cx: &mut TestAppContext| {
            engine.read_with(cx, |engine, _| engine.access().expect("read").sharing.files)
        };
        engine.update(cx, |engine, cx| {
            engine.writes = 1;
            engine.change_sharing(
                SharingPolicyUpdate {
                    files: Some(false),
                    ..SharingPolicyUpdate::default()
                },
                cx,
            );
            engine.publish(reading(), cx);
        });
        assert!(!files(&engine, cx), "the change shows until it is written");

        engine.update(cx, |engine, cx| {
            engine.writes = 0;
            engine.publish(reading(), cx);
        });
        assert!(
            files(&engine, cx),
            "once written, the engine's reading wins"
        );
    }

    #[gpui::test]
    fn a_reading_names_each_computer_as_its_person_does_and_says_who_uses_this_one(
        cx: &mut TestAppContext,
    ) {
        let engine = cx.new(|_| Engine::sample(Sample::Empty));
        cx.update(crate::language::english);
        engine.update(cx, |engine, cx| {
            engine.awaiting_approval.insert("c0ffee00aa".into());
            engine.publish(
                Reading {
                    devices: vec![
                        device("b0b0b0b0b0", Some("build-box"), Some("Build box")),
                        device("c0ffee00aa", Some("studio"), None),
                        device("d00dd00d42", None, None),
                    ],
                    hosting: true,
                    this_computer: Some("Atelier".into()),
                    users: vec!["d00dd00d42".into()],
                    access: Access::sample(),
                    kept: Kept::sample("Studio Mac"),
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
