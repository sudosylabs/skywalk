// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A connection to another computer's desktop, for the tab that shows it.
//!
//! [`DesktopSession`] connects to the computer, waits for the connection to be ready, asks
//! to be let in to its desktop (which can wait for someone there to accept), then opens the
//! desktop: its service, a [`Viewer`] that decodes the picture, and its sound. While it is
//! live it watches for the end, for a reconnect and for who has control, and it applies the
//! Input settings as they change. Every engine call that can wait runs in the background.
//!
//! Once it ends, nothing redials: the tab says why ([`Ending`]) and offers to try again.
//! Closing the tab, ending, or trying again closes the service and disconnects the
//! connection in the background, so a closed tab never leaves the other computer shared.

mod keys;
mod picture;
mod status;
mod system;
mod viewer;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui_kit::{App, AppContext, Context, SharedString, Subscription, Task, WeakEntity};
use vnilink_app::{
    DesktopAudio, DesktopService, DesktopSystem, FfiDesktopControlState, FfiDesktopEnd, FfiDisplay,
    FfiError, FfiKeyboardMode, FfiServiceInfo, FfiServiceKind, FfiSessionPhase, SystemAnswer,
    VnilinkCore,
};

pub use keys::{HeldModifiers, KeyChange, usage_for_key_name};
pub use picture::{Wheel, local_point, placement, remote_point};
pub use status::PictureStatus;
pub use viewer::{CursorImage, CursorUpdate, Frame, Viewer};
pub use vnilink_app::SystemRequest;

use crate::{
    computers::{Device, System},
    engine::Engine,
    settings::{
        Settings,
        model::{Input, SwapModifiers, Typing},
    },
};

/// How long a connection may take to become ready before the tab gives up on it.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// How long a quick admission is given before the tab says it is waiting for a person.
const WAITING_SHOWN_AFTER: Duration = Duration::from_millis(800);
const CONNECT_CHECK: Duration = Duration::from_millis(100);
const LIVE_CHECK: Duration = Duration::from_millis(250);
/// How long a notice about a command stays.
const NOTICE_TIME: Duration = Duration::from_secs(5);

/// Where the connection to a desktop is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    /// Someone at the other computer has to accept this one.
    Waiting,
    Live,
    /// The connection dropped and the engine is bringing it back.
    Reconnecting,
    Ended(Ending),
}

/// Why a desktop ended, or could not be shown; each says what happened in the canvas's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// This computer disconnected.
    Disconnected,
    /// The other computer ended the connection.
    HostEnded,
    /// VniLink quit on the other computer.
    HostQuit,
    /// The other computer stopped sharing its screen with this one while it was shown.
    Revoked,
    /// The other computer doesn't share its screen with this one.
    NotShared,
    Declined,
    Unanswered,
    /// Another computer has control of it.
    Busy,
    /// The other computer may not record its screen.
    HostPermission,
    /// The display shown went away.
    DisplayGone,
    /// The other computer could not capture or encode its screen.
    HostFailed,
    /// The connection was lost while the desktop was shown.
    Lost,
    /// The connection was never ready.
    Unreachable,
    /// The two computers are no longer paired.
    NotPaired,
    /// This computer's connection engine isn't open.
    EngineClosed,
    /// This computer can't show a remote desktop yet.
    NotOnThisComputer,
    /// Anything else; what it was is in the log.
    Failed,
}

/// What the tab says about an ending: a title, what to do, and its button besides Close tab.
pub struct Wording {
    pub title: String,
    pub body: String,
    pub retry: Option<String>,
}

impl Phase {
    /// The phase a `--remote` sample names.
    pub fn sample(name: &str) -> Option<Self> {
        let ending = match name {
            "connecting" => return Some(Self::Connecting),
            "waiting" => return Some(Self::Waiting),
            "live" => return Some(Self::Live),
            "reconnecting" => return Some(Self::Reconnecting),
            "disconnected" => Ending::Disconnected,
            "host-ended" => Ending::HostEnded,
            "host-quit" => Ending::HostQuit,
            "revoked" => Ending::Revoked,
            "not-shared" => Ending::NotShared,
            "declined" => Ending::Declined,
            "unanswered" => Ending::Unanswered,
            "busy" => Ending::Busy,
            "host-permission" => Ending::HostPermission,
            "display-gone" => Ending::DisplayGone,
            "host-failed" => Ending::HostFailed,
            "lost" => Ending::Lost,
            "unreachable" => Ending::Unreachable,
            "not-paired" => Ending::NotPaired,
            "engine-closed" => Ending::EngineClosed,
            "not-on-this-computer" => Ending::NotOnThisComputer,
            "failed" => Ending::Failed,
            _ => return None,
        };
        Some(Self::Ended(ending))
    }
}

impl Ending {
    pub fn from_error(error: &FfiError) -> Self {
        match error {
            FfiError::Declined => Self::Declined,
            FfiError::Unanswered => Self::Unanswered,
            FfiError::NotAdmitted => Self::NotShared,
            FfiError::Busy => Self::Busy,
            FfiError::NotPaired | FfiError::Unauthorized => Self::NotPaired,
            FfiError::Timeout | FfiError::Network { .. } => Self::Unreachable,
            FfiError::ShutDown => Self::EngineClosed,
            _ => Self::Failed,
        }
    }

    pub fn from_end(end: FfiDesktopEnd) -> Self {
        match end {
            FfiDesktopEnd::HostEncoderFailed | FfiDesktopEnd::HostCaptureFailed => Self::HostFailed,
            FfiDesktopEnd::HostPermission => Self::HostPermission,
            FfiDesktopEnd::DisplayGone => Self::DisplayGone,
            FfiDesktopEnd::HostStopped
            | FfiDesktopEnd::HostDisconnected
            | FfiDesktopEnd::PeerClosed => Self::HostEnded,
            FfiDesktopEnd::HostShutdown => Self::HostQuit,
            FfiDesktopEnd::Revoked => Self::Revoked,
            FfiDesktopEnd::LinkLost | FfiDesktopEnd::RelayUnreachable => Self::Lost,
        }
    }

    pub fn wording(&self, name: &str, words: &crate::language::Messages) -> Wording {
        let (title, body, retry) = match self {
            Self::Disconnected => (
                words.desktop_disconnected_title(name),
                words.desktop_disconnected_help(),
                Some(words.desktop_connect_again()),
            ),
            Self::HostEnded => (
                words.desktop_host_ended_title(name),
                words.desktop_keys_back(),
                Some(words.desktop_connect_again()),
            ),
            Self::HostQuit => (
                words.desktop_host_quit_title(name),
                words.desktop_host_quit_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::Revoked => (
                words.desktop_revoked_title(name),
                words.desktop_revoked_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::NotShared => (
                words.desktop_not_shared_title(name),
                words.desktop_not_shared_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::Declined => (
                words.desktop_declined_title(name),
                words.desktop_declined_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::Unanswered => (
                words.desktop_unanswered_title(name),
                words.desktop_unanswered_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::Busy => (
                words.desktop_busy_title(name),
                words.desktop_busy_help(),
                Some(words.desktop_try_again()),
            ),
            Self::HostPermission => (
                words.desktop_host_permission_title(name),
                words.desktop_host_permission_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::DisplayGone => (
                words.desktop_display_gone_title(name),
                words.desktop_display_gone_help(),
                Some(words.desktop_try_again()),
            ),
            Self::HostFailed => (
                words.desktop_host_failed_title(name),
                words.desktop_host_failed_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::Lost => (
                words.desktop_lost_title(name),
                words.desktop_keys_back(),
                Some(words.desktop_connect_again()),
            ),
            Self::Unreachable => (
                words.desktop_unreachable_title(name),
                words.desktop_unreachable_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::NotPaired => (
                words.desktop_not_paired_title(name),
                words.desktop_not_paired_help(),
                None,
            ),
            Self::EngineClosed => (
                words.desktop_engine_closed_title(),
                words.desktop_engine_closed_help(),
                Some(words.desktop_try_again()),
            ),
            Self::NotOnThisComputer => (
                words.desktop_not_on_this_computer_title(),
                words.desktop_not_on_this_computer_help(),
                None,
            ),
            Self::Failed => (
                words.desktop_failed_title(name),
                words.desktop_failed_help(),
                Some(words.desktop_try_again()),
            ),
        };
        Wording { title, body, retry }
    }
}

/// An open desktop: the connection, the service, its picture and its sound.
pub struct Desktop {
    core: Arc<VnilinkCore>,
    connection: u64,
    owner: FfiServiceInfo,
    pub service: Arc<DesktopService>,
    pub viewer: Viewer,
    pub audio: Arc<DesktopAudio>,
    /// The codec's wire id.
    codec: u8,
    /// The system service, once something asked for it.
    system: DesktopSystem,
}

impl Desktop {
    /// Attaches to and opens the desktop of a connection the host admitted this computer to.
    /// Blocks.
    fn open(core: Arc<VnilinkCore>, connection: u64, generation: u64) -> Result<Self, FfiError> {
        let owner =
            core.attach_controller_service(connection, generation, FfiServiceKind::Desktop)?;
        let opened = core
            .open_desktop_service(owner.id, owner.generation)
            .and_then(|service| match Viewer::open(&core, service.clone()) {
                Ok(viewer) => Ok((service, viewer)),
                Err(error) => {
                    service.close();
                    Err(error)
                }
            });
        let (service, viewer) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                core.retire_controller_service(&owner);
                return Err(error);
            }
        };
        let audio = DesktopAudio::start(core.clone(), &service);
        let codec = service.desktop_info().map_or(0, |info| info.codec);
        let system = DesktopSystem::new(core.clone(), connection);
        Ok(Self {
            core,
            connection,
            owner,
            service,
            viewer,
            audio,
            codec,
            system,
        })
    }

    /// Stops the picture and the sound and gives the service back. Blocks.
    fn close(&self) {
        self.system.close();
        self.viewer.stop();
        self.audio.close();
        self.service.close();
        self.core.retire_controller_service(&self.owner);
    }

    /// Tells the other computer how keys are typed. Blocks.
    fn apply(&self, input: Typed) {
        let results = [
            ("keyboard mode", self.service.set_keyboard_mode(input.mode)),
            (
                "modifier swap",
                self.service.set_swap_control_and_command(input.swap),
            ),
        ];
        for (what, result) in results {
            if let Err(error) = result {
                tracing::warn!(%error, "the desktop's {what} was not set");
            }
        }
    }

    /// How the desktop is doing now. Blocks.
    fn check(&self) -> Check {
        let ended = self.service.end().map(Ending::from_end).or_else(|| {
            if let Some(error) = self.viewer.error() {
                tracing::warn!(%error, "the desktop's picture failed");
                return Some(Ending::Failed);
            }
            self.service.is_cancelled().then_some(Ending::Lost)
        });
        let phase = self
            .core
            .controller_session(self.connection)
            .map(|info| info.phase);
        let reconnecting = matches!(phase, Ok(FfiSessionPhase::Reconnecting));
        let ended = ended.or(match phase {
            Ok(FfiSessionPhase::Failed { .. } | FfiSessionPhase::Closed) | Err(_) => {
                Some(Ending::Lost)
            }
            Ok(_) => None,
        });
        let controlling = matches!(
            self.service.control_state(),
            Ok(FfiDesktopControlState::Controlling)
        );
        let displays = self.service.topology().unwrap_or_default();
        let picture = self.service.media_status().ok().map(|media| PictureStatus {
            media,
            codec: self.codec,
        });
        Check {
            ended,
            reconnecting,
            controlling,
            picture,
            displays,
        }
    }
}

struct Check {
    ended: Option<Ending>,
    reconnecting: bool,
    controlling: bool,
    picture: Option<PictureStatus>,
    displays: Vec<FfiDisplay>,
}

/// How keys reach the other computer, from the Input settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Typed {
    mode: FfiKeyboardMode,
    swap: bool,
}

impl Typed {
    fn new(input: &Input, other_is_mac: bool, swap: Option<bool>) -> Self {
        let mode = match input.typing {
            Typing::Characters => FfiKeyboardMode::Character,
            Typing::PhysicalKeys => FfiKeyboardMode::Map,
            Typing::TranslateShortcuts => FfiKeyboardMode::Translate,
        };
        let swap = swap.unwrap_or(match input.swap_modifiers {
            SwapModifiers::BetweenMacAndPc => cfg!(target_os = "macos") != other_is_mac,
            SwapModifiers::Always => true,
            SwapModifiers::Never => false,
        });
        Self { mode, swap }
    }
}

/// One tab's connection to a computer's desktop.
pub struct DesktopSession {
    device: Device,
    phase: Phase,
    core: Option<Arc<VnilinkCore>>,
    /// The connection begun for this desktop, to disconnect however it ends.
    connection: Option<u64>,
    desktop: Option<Arc<Desktop>>,
    controlling: bool,
    typed: Option<Typed>,
    /// Swap Control and Command as chosen for this connection, over the setting.
    swap: Option<bool>,
    picture: Option<PictureStatus>,
    displays: Vec<FfiDisplay>,
    privacy: bool,
    /// A request to the other computer's system is on its way.
    system_request: Option<Task<()>>,
    notice: Option<SharedString>,
    notice_shown: Option<Task<()>>,
    connecting: Option<Task<()>>,
    watching: Option<Task<()>>,
    _settings: Option<Subscription>,
    _release: Option<Subscription>,
}

impl DesktopSession {
    pub fn new(device: Device, cx: &mut Context<Self>) -> Self {
        let release = cx.on_release(|this: &mut Self, cx: &mut App| this.close(cx));
        let mut this = Self {
            device,
            phase: Phase::Connecting,
            core: None,
            connection: None,
            desktop: None,
            controlling: false,
            typed: None,
            swap: None,
            picture: None,
            displays: Vec::new(),
            privacy: false,
            system_request: None,
            notice: None,
            notice_shown: None,
            connecting: None,
            watching: None,
            _settings: None,
            _release: Some(release),
        };
        this.connect(cx);
        this
    }

    /// A session shown in a phase without connecting, for a sample.
    pub fn sample(device: Device, phase: Phase) -> Self {
        let display = |id, origin_x, width, height| FfiDisplay {
            id,
            origin_x,
            origin_y: 0,
            width,
            height,
            rotation_deg: 0,
            scale_percent: 200,
            revision: 1,
        };
        let live = phase == Phase::Live;
        Self {
            device,
            phase,
            core: None,
            connection: None,
            desktop: None,
            controlling: true,
            typed: None,
            swap: None,
            picture: live.then(status::sample),
            displays: vec![display(1, 0, 2560, 1440), display(2, 2560, 1920, 1080)],
            privacy: false,
            system_request: None,
            notice: None,
            notice_shown: None,
            connecting: None,
            watching: None,
            _settings: None,
            _release: None,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The open desktop, while it is live or reconnecting.
    pub fn desktop(&self) -> Option<&Arc<Desktop>> {
        self.desktop.as_ref()
    }

    /// Whether this computer's keys and pointer act on the other one.
    pub fn controlling(&self) -> bool {
        self.controlling
    }

    /// How the picture is arriving, while the desktop is live.
    pub fn picture(&self) -> Option<&PictureStatus> {
        self.picture.as_ref()
    }

    /// The other computer's displays.
    pub fn displays(&self) -> &[FfiDisplay] {
        &self.displays
    }

    /// Whether privacy mode is on at the other computer.
    pub fn privacy(&self) -> bool {
        self.privacy
    }

    /// Whether a request to the other computer's system is still on its way.
    pub fn asking(&self) -> bool {
        self.system_request.is_some()
    }

    /// What became of the last request, for a few seconds.
    pub fn notice(&self) -> Option<&SharedString> {
        self.notice.as_ref()
    }

    /// Whether Control and Command change places on the way.
    pub fn swapped(&self) -> bool {
        self.typed.is_some_and(|typed| typed.swap)
    }

    /// Whether one of the two keyboards has Command and the other doesn't.
    pub fn keyboards_differ(&self) -> bool {
        cfg!(target_os = "macos") != self.other_is_mac()
    }

    /// Whether the other computer can translate shortcuts: a Linux computer, running X11.
    pub fn translates_shortcuts(&self) -> bool {
        self.device.system == Some(System::Linux)
    }

    fn other_is_mac(&self) -> bool {
        self.device.system == Some(System::Macos)
    }

    /// Swaps Control and Command for this connection, whatever the setting says.
    pub fn set_swapped(&mut self, swap: bool, cx: &mut Context<Self>) {
        self.swap = Some(swap);
        self.apply_settings(cx);
        cx.notify();
    }

    /// Shows the other computer's display `id`.
    pub fn show_display(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone() else {
            return;
        };
        cx.background_spawn(async move {
            if let Err(error) = desktop.service.select_displays(vec![id]) {
                tracing::info!(%error, "the other display was not shown");
            }
        })
        .detach();
    }

    /// Asks the other computer's system for `request`, and says what came of it.
    pub fn ask(&mut self, request: SystemRequest, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone() else {
            return;
        };
        if self.asking() {
            return;
        }
        let name = self.device.name.clone();
        self.system_request = Some(cx.spawn(async move |this, cx| {
            let answer = cx
                .background_spawn(async move { desktop.system.ask(request) })
                .await;
            if let Err(error) = &answer {
                tracing::info!(%error, ?request, "the other computer's system did not do it");
            }
            this.update(cx, |this, cx| {
                let notice =
                    system::outcome(request, &answer, &name, crate::language::messages(cx));
                this.system_request = None;
                if let Ok(SystemAnswer::Privacy(on)) = answer {
                    this.privacy = on;
                }
                this.say(notice, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Shows `notice` for a few seconds.
    pub fn say(&mut self, notice: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(notice.into());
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

    /// Connects again after an ending.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Ended(_)) {
            self.connect(cx);
        }
    }

    /// Ends the desktop from this computer.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.end(Ending::Disconnected, cx);
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Connecting;
        cx.notify();
        let Some(core) = Engine::global(cx).read(cx).core() else {
            self.end(Ending::EngineClosed, cx);
            return;
        };
        if cfg!(not(target_os = "macos")) {
            self.end(Ending::NotOnThisComputer, cx);
            return;
        }
        self.core = Some(core.clone());
        let endpoint = self.device.id.to_string();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let opened = open(core, endpoint, this.clone(), cx).await;
            this.update(cx, |this, cx| match opened {
                Ok(desktop) => this.go_live(desktop, cx),
                Err(ending) => this.end(ending, cx),
            })
            .ok();
        }));
    }

    fn go_live(&mut self, desktop: Desktop, cx: &mut Context<Self>) {
        if self.phase == Phase::Ended(Ending::Disconnected) {
            // Disconnected while it opened: close what opened too.
            let desktop = Arc::new(desktop);
            cx.background_spawn(async move { desktop.close() }).detach();
            return;
        }
        let desktop = Arc::new(desktop);
        self.desktop = Some(desktop.clone());
        self.phase = Phase::Live;
        self.typed = None;
        self.apply_settings(cx);
        let settings = Settings::global(cx);
        self._settings = Some(cx.observe(&settings, |this, _, cx| this.apply_settings(cx)));
        cx.background_spawn(async move {
            if let Ok(FfiDesktopControlState::Viewing) = desktop.service.control_state()
                && let Err(error) = desktop.service.acquire_control()
            {
                tracing::info!(%error, "this computer did not take control of the desktop");
            }
        })
        .detach();
        self.watching = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_CHECK).await;
                let Ok(Some(desktop)) = this.read_with(cx, |this, _| this.desktop.clone()) else {
                    return;
                };
                let check = cx.background_spawn(async move { desktop.check() }).await;
                if !matches!(
                    this.update(cx, |this, cx| this.checked(check, cx)),
                    Ok(true)
                ) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Takes in a check of the live desktop; `false` once it has ended.
    fn checked(&mut self, check: Check, cx: &mut Context<Self>) -> bool {
        if let Some(ending) = check.ended {
            self.end(ending, cx);
            return false;
        }
        let phase = match check.reconnecting {
            true => Phase::Reconnecting,
            false => Phase::Live,
        };
        if self.phase != phase
            || self.controlling != check.controlling
            || self.picture != check.picture
            || self.displays != check.displays
        {
            self.phase = phase;
            self.controlling = check.controlling;
            self.picture = check.picture;
            self.displays = check.displays;
            cx.notify();
        }
        true
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone() else {
            return;
        };
        let typed = Typed::new(
            &Settings::global(cx).read(cx).get().input,
            self.other_is_mac(),
            self.swap,
        );
        if self.typed == Some(typed) {
            return;
        }
        self.typed = Some(typed);
        cx.background_spawn(async move { desktop.apply(typed) })
            .detach();
    }

    fn end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        if let Ending::Failed = ending {
            tracing::warn!("the desktop ended for an unexpected reason");
        }
        self.phase = Phase::Ended(ending);
        self.connecting = None;
        self.watching = None;
        self._settings = None;
        self.controlling = false;
        self.picture = None;
        self.privacy = false;
        self.system_request = None;
        self.close(cx);
        cx.notify();
    }

    /// Closes the desktop and disconnects, in the background.
    fn close(&mut self, cx: &mut App) {
        let desktop = self.desktop.take();
        let connection = self.connection.take();
        let core = self.core.clone();
        if desktop.is_none() && connection.is_none() {
            return;
        }
        cx.background_spawn(async move {
            if let Some(desktop) = desktop {
                desktop.close();
            }
            if let (Some(core), Some(connection)) = (core, connection) {
                if let Err(error) = core.disconnect_session(connection) {
                    tracing::debug!(%error, "the desktop's connection was already closed");
                }
                if let Err(error) = core.forget_controller_session(connection) {
                    tracing::debug!(%error, "the desktop's connection was already forgotten");
                }
            }
        })
        .detach();
    }
}

/// Connects to `endpoint`, waits to be let in, and opens its desktop.
async fn open(
    core: Arc<VnilinkCore>,
    endpoint: String,
    this: WeakEntity<DesktopSession>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<Desktop, Ending> {
    let failed = |error: FfiError| {
        tracing::warn!(%error, "the desktop could not be opened");
        Ending::from_error(&error)
    };
    let begun = {
        let core = core.clone();
        cx.background_spawn(async move { core.begin_connect_services(endpoint) })
            .await
            .map_err(failed)?
    };
    this.update(cx, |this, _| this.connection = Some(begun.id))
        .map_err(|_| Ending::Disconnected)?;

    let started = Instant::now();
    let generation = loop {
        let core = core.clone();
        let info = cx
            .background_spawn(async move { core.controller_session(begun.id) })
            .await
            .map_err(failed)?;
        match info.phase {
            FfiSessionPhase::Active => break info.generation,
            FfiSessionPhase::Failed { .. } => {
                tracing::info!("the connection for the desktop failed");
                return Err(Ending::Unreachable);
            }
            FfiSessionPhase::Stopping | FfiSessionPhase::Closed => {
                return Err(Ending::Unreachable);
            }
            _ if started.elapsed() > CONNECT_LIMIT => return Err(Ending::Unreachable),
            _ => cx.background_executor().timer(CONNECT_CHECK).await,
        }
    };

    let (answered, answer) = oneshot::channel();
    core.admit(
        begun.id,
        generation,
        FfiServiceKind::Desktop,
        move |result| {
            answered.send(result).ok();
        },
    );
    let shown = this.clone();
    let _waiting = cx.spawn(async move |cx| {
        cx.background_executor().timer(WAITING_SHOWN_AFTER).await;
        shown
            .update(cx, |this, cx| {
                if this.phase == Phase::Connecting {
                    this.phase = Phase::Waiting;
                    cx.notify();
                }
            })
            .ok();
    });
    answer
        .await
        .unwrap_or(Err(FfiError::NoSession))
        .map_err(failed)?;
    this.update(cx, |this, cx| {
        if this.phase == Phase::Waiting {
            this.phase = Phase::Connecting;
            cx.notify();
        }
    })
    .ok();

    cx.background_spawn(async move { Desktop::open(core, begun.id, generation) })
        .await
        .map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn closing_during_connection_handoff_cannot_open_a_desktop(cx: &mut gpui_kit::TestAppContext) {
        close_during_handoff(cx).expect("the loopback desktop fixture completes");
    }

    #[cfg(target_os = "macos")]
    fn close_during_handoff(cx: &mut gpui_kit::TestAppContext) -> Result<(), FfiError> {
        use crate::computers::{Presence, Screen};
        let host = VnilinkCore::create_loopback_for_test()?;
        let controller = Arc::new(VnilinkCore::create_loopback_for_test()?);
        host.start_hosting()?;
        controller.accept_invitation(host.create_invitation(60)?)?;
        host.accept_invitation(controller.create_invitation(60)?)?;
        let device = Device {
            id: host.endpoint_id().into(),
            name: "Test computer".into(),
            system: None,
            route: None,
            presence: Presence::Connected,
            screen: Screen::None,
        };
        let open = |cx: &mut App| cx.new(|cx| DesktopSession::new(device.clone(), cx));
        let session = cx.update(|cx| {
            let engine = cx.new(|_| Engine::loopback(controller.clone()));
            Engine::set_global(engine, cx);
            open(cx)
        });

        let executor = cx.executor();
        while controller.controller_sessions()?.is_empty() {
            assert!(executor.tick(), "the desktop starts its connection");
        }
        assert!(
            cx.read(|cx| session.read(cx).connection.is_none()),
            "the view has not received the connection yet"
        );
        drop(session);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(
            controller.controller_services()?.is_empty(),
            "a closed desktop cannot acquire a service"
        );
        let reopened = cx.update(open);
        while cx.read(|cx| reopened.read(cx).connection.is_none()) {
            assert!(
                executor.tick(),
                "the reopened desktop receives its connection"
            );
        }
        assert_eq!(
            controller.controller_sessions()?.len(),
            1,
            "reopening uses a single connection to the paired computer"
        );
        let connection = cx.read(|cx| reopened.read(cx).connection.expect("a resumed connection"));
        drop(reopened);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(
            controller.controller_services()?.is_empty(),
            "closing again leaves no desktop service"
        );
        assert!(
            match controller.controller_session(connection) {
                Ok(info) => matches!(
                    info.phase,
                    FfiSessionPhase::Stopping | FfiSessionPhase::Closed
                ),
                Err(FfiError::NoSession) => true,
                Err(error) => return Err(error),
            },
            "closing the reopened view releases its connection"
        );
        controller.shutdown();
        host.shutdown();
        Ok(())
    }

    #[test]
    fn engine_answers_become_the_endings_the_tab_explains() {
        let errors = [
            FfiError::Declined,
            FfiError::Unanswered,
            FfiError::NotAdmitted,
            FfiError::Busy,
            FfiError::Unauthorized,
            FfiError::Timeout,
            FfiError::Malformed,
        ];
        let ends = [
            FfiDesktopEnd::HostPermission,
            FfiDesktopEnd::PeerClosed,
            FfiDesktopEnd::HostShutdown,
            FfiDesktopEnd::Revoked,
            FfiDesktopEnd::RelayUnreachable,
        ];
        let titles = errors
            .iter()
            .map(Ending::from_error)
            .chain(ends.into_iter().map(Ending::from_end))
            .map(|ending| {
                ending
                    .wording("Studio Mac", &crate::language::english_catalog())
                    .title
                    .replace(['\u{2068}', '\u{2069}'], "")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            titles,
            [
                "Studio Mac declined this computer.",
                "Nobody at Studio Mac answered.",
                "Studio Mac doesn’t share its screen with this computer.",
                "Another computer is using Studio Mac.",
                "Studio Mac isn’t paired with this computer anymore.",
                "VniLink couldn’t reach Studio Mac.",
                "Something went wrong showing Studio Mac.",
                "Studio Mac hasn’t allowed VniLink to share its screen",
                "Studio Mac ended the connection.",
                "VniLink quit on Studio Mac.",
                "Studio Mac no longer shares its screen with this computer.",
                "The connection to Studio Mac was lost.",
            ]
        );
    }

    #[test]
    fn modifiers_are_swapped_between_a_mac_and_a_pc_unless_the_setting_says_otherwise() {
        let input = |swap_modifiers| Input {
            swap_modifiers,
            ..Input::default()
        };
        let swaps = [
            Typed::new(&input(SwapModifiers::BetweenMacAndPc), true, None).swap,
            Typed::new(&input(SwapModifiers::BetweenMacAndPc), false, None).swap,
            Typed::new(&input(SwapModifiers::Always), true, None).swap,
            Typed::new(&input(SwapModifiers::Never), false, None).swap,
        ];
        let here_is_mac = cfg!(target_os = "macos");
        assert_eq!(swaps, [!here_is_mac, here_is_mac, true, false]);
    }
}
