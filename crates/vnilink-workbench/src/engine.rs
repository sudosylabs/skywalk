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
//! allowed and supported) is the engine's; [`Engine::change_sharing`] and
//! [`Engine::set_remote_actions`] show a change at once and write it off the foreground, and
//! the next reading shows what the engine kept.
//!
//! The person's choice to accept connections is a setting the workbench saves; the engine
//! keeps hosting only while it runs, so [`Engine`] applies the setting when the installation
//! opens and whenever it changes.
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

use futures::{StreamExt as _, channel::mpsc};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use vnilink::{
    CoreEvent, DevicePresence, ServicePhase, SessionPhase, SessionRole, SharingPolicy,
    SharingPolicyUpdate, SystemPolicy, SystemSupport,
};
use vnilink_app::{Channel, FfiError, VnilinkCore};

use crate::{
    computers::{Device, Devices, Presence, Sample, Screen, Unavailable, system_name},
    settings::Settings,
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
    /// Computers this one waits at to be allowed.
    awaiting_approval: HashSet<String>,
    /// The hosting the engine was last asked for, so a settings change that leaves it as it
    /// is asks for nothing.
    hosting_asked: Option<bool>,
    _open: Option<Task<()>>,
    _events: Option<Task<()>>,
    refresh: Option<Task<()>>,
    hosting_change: Option<Task<()>>,
    /// Writes the last access change; a later one waits its turn behind it.
    access_change: Option<Task<()>>,
    /// Access changes not yet written. A reading taken meanwhile does not show access, which
    /// would undo a change on screen until it is written.
    access_writes: usize,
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
            engine.apply_hosting(cx)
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
            awaiting_approval: HashSet::new(),
            hosting_asked: None,
            _open: Some(open),
            _events: None,
            refresh: None,
            hosting_change: None,
            access_change: None,
            access_writes: 0,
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
            awaiting_approval: HashSet::new(),
            hosting_asked: None,
            _open: None,
            _events: None,
            refresh: None,
            hosting_change: None,
            access_change: None,
            access_writes: 0,
            _settings: None,
            _quit: None,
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
        self.write_access(cx, move |core| core.change_sharing_policy(update));
    }

    /// Changes which remote actions paired computers may take here.
    pub fn set_remote_actions(&mut self, policy: SystemPolicy, cx: &mut Context<Self>) {
        let Some(access) = &mut self.access else {
            return;
        };
        access.remote_actions = policy;
        self.write_access(cx, move |core| core.set_system_policy(policy));
    }

    /// Shows the change made to [`Engine::access`], writes it with `write` after the writes
    /// before it, then reads what the engine kept.
    fn write_access(
        &mut self,
        cx: &mut Context<Self>,
        write: impl FnOnce(&vnilink::Core) -> Result<(), vnilink::Error> + Send + 'static,
    ) {
        cx.notify();
        let Status::Open(core) = &self.status else {
            return;
        };
        let core = core.clone();
        self.access_writes += 1;
        let before = self.access_change.take();
        self.access_change = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let written = cx
                .background_spawn(async move { write(core.core()) })
                .await;
            if let Err(error) = written {
                tracing::warn!(target: "vnilink::workbench", %error, "what this computer shares could not be changed");
            }
            this.update(cx, |engine, cx| {
                engine.access_writes -= 1;
                engine.refresh(cx);
            })
            .ok();
        }));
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
        let core = Arc::new(opened.core);
        match core.core().subscribe() {
            Ok(subscription) => self._events = Some(self.follow(subscription, cx)),
            Err(error) => {
                tracing::warn!(target: "vnilink::workbench", %error, "the engine's events could not be followed");
            }
        }
        self.status = Status::Open(core);
        self.apply_hosting(cx);
        self.refresh(cx);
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
                let from = self.name_of(&endpoint_id);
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
            CoreEvent::HostingChanged { .. }
            | CoreEvent::DevicePaired { .. }
            | CoreEvent::DeviceAuthorized { .. }
            | CoreEvent::DeviceRevoked { .. }
            | CoreEvent::DeviceUnpaired { .. }
            | CoreEvent::PeerRenamed { .. }
            | CoreEvent::SessionChanged { .. }
            | CoreEvent::HostedServiceChanged { .. } => self.refresh(cx),
            _ => {}
        }
    }

    /// The name a paired computer is shown by, from the last snapshot.
    pub fn name_of(&self, endpoint_id: &str) -> SharedString {
        match &self.devices {
            Devices::Ready(devices) => devices
                .iter()
                .find(|device| device.id.as_ref() == endpoint_id)
                .map(|device| device.name.clone())
                .unwrap_or_else(|| unnamed(endpoint_id)),
            Devices::Loading | Devices::Unavailable(_) => unnamed(endpoint_id),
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
                        .unwrap_or_else(|| unnamed(&device.endpoint_id)),
                    os: system_name(device.os).into(),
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
                .unwrap_or_else(|| unnamed(peer))
        });
        self.devices = Devices::Ready(devices);
        self.hosting = reading.hosting;
        if self.access_writes == 0 {
            self.access = Some(reading.access);
        }
        self.this_computer = reading.this_computer.unwrap_or_default().into();
        cx.notify();
    }

    /// Asks the engine to host, or to stop, as the setting says.
    fn apply_hosting(&mut self, cx: &mut Context<Self>) {
        let Status::Open(core) = &self.status else {
            return;
        };
        let wanted = Settings::global(cx)
            .read(cx)
            .get()
            .general
            .accept_connections;
        if self.hosting_asked == Some(wanted) {
            return;
        }
        self.hosting_asked = Some(wanted);
        let core = core.clone();
        self.hosting_change = Some(cx.background_spawn(async move {
            let changed = if wanted {
                core.start_hosting()
            } else {
                core.stop_hosting()
            };
            if let Err(error) = changed {
                tracing::warn!(target: "vnilink::workbench", %error, wanted, "hosting could not be changed");
            }
        }));
    }
}

/// What the window shows of the engine now. Blocks: run it off the foreground.
fn read(core: &vnilink::Core) -> Result<Reading, vnilink::Error> {
    let snapshot = core.snapshot()?;
    let name = core.computer_name()?;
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
    })
}

/// The name of a computer that has not said its own: the start of its id.
fn unnamed(endpoint_id: &str) -> SharedString {
    let short: String = endpoint_id.chars().take(8).collect();
    format!("Computer {short}").into()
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
            endpoint_id: id.to_owned(),
            hostname: hostname.map(str::to_owned),
            pet_name: pet_name.map(str::to_owned),
            relays: Vec::new(),
            direct: Vec::new(),
            grants: Grants::default(),
        }
    }

    /// The cards as a person reads them: name, system and status.
    fn cards(engine: &Engine) -> Vec<String> {
        let Devices::Ready(devices) = engine.devices() else {
            unreachable!("a reading publishes a list");
        };
        devices
            .iter()
            .map(|device| {
                format!(
                    "{} ({}): {}",
                    device.name,
                    device.os,
                    device.presence.status()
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
        };
        let files = |engine: &Entity<Engine>, cx: &mut TestAppContext| {
            engine.read_with(cx, |engine, _| engine.access().expect("read").sharing.files)
        };
        engine.update(cx, |engine, cx| {
            engine.access_writes = 1;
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
            engine.access_writes = 0;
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
                },
                cx,
            );
        });
        let engine = engine.read_with(cx, |engine, _| {
            (
                cards(engine),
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
                    "Computer d00dd00d (Linux): Connected".to_owned(),
                ],
                "Atelier".into(),
                true,
                Some("Computer d00dd00d".into()),
            ),
            "a chosen name wins over the hostname, a computer with neither is named by its id, \
             and the computer using this one is named as its card is"
        );
    }
}
