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
mod viewer;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui_kit::{App, AppContext, Context, Subscription, Task, WeakEntity};
use vnilink_app::{
    DesktopAudio, DesktopService, FfiDesktopControlState, FfiDesktopEnd, FfiError, FfiKeyboardMode,
    FfiServiceInfo, FfiServiceKind, FfiSessionPhase, VnilinkCore,
};

pub use keys::{HeldModifiers, KeyChange, usage_for_key_name};
pub use picture::{Wheel, local_point, placement, remote_point};
pub use viewer::{CursorImage, CursorUpdate, Frame, Viewer};

use crate::{
    computers::Device,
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
    pub retry: Option<&'static str>,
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

    pub fn wording(&self, name: &str) -> Wording {
        let back = "Nothing redials. Keys and the pointer are back on this computer.";
        let (title, body, retry) = match self {
            Self::Disconnected => (
                format!("Disconnected from {name}."),
                "Keys and the pointer are back on this computer.".to_owned(),
                Some("Connect again"),
            ),
            Self::HostEnded => (
                format!("{name} ended the connection."),
                back.to_owned(),
                Some("Connect again"),
            ),
            Self::HostQuit => (
                format!("VniLink quit on {name}."),
                format!("Try again once VniLink is open on {name}."),
                Some("Try again"),
            ),
            Self::Revoked => (
                format!("{name} no longer shares its screen with this computer."),
                format!("Someone at {name} turned off screen sharing in Access & Security."),
                Some("Try again"),
            ),
            Self::NotShared => (
                format!("{name} doesn’t share its screen with this computer."),
                format!("Someone at {name} needs to turn on screen sharing in Access & Security."),
                Some("Try again"),
            ),
            Self::Declined => (
                format!("{name} declined this computer."),
                format!("Someone at {name} chose not to let this computer in."),
                Some("Try again"),
            ),
            Self::Unanswered => (
                format!("Nobody at {name} answered."),
                format!(
                    "Someone at {name} needs to allow this computer. Try again when they’re there."
                ),
                Some("Try again"),
            ),
            Self::Busy => (
                format!("Another computer is using {name}."),
                "Try again once it has disconnected.".to_owned(),
                Some("Try again"),
            ),
            Self::HostPermission => (
                format!("{name} hasn’t allowed VniLink to share its screen"),
                format!(
                    "Someone at {name} needs to allow VniLink to record the screen in its \
                     system settings. Then try again."
                ),
                Some("Try again"),
            ),
            Self::DisplayGone => (
                format!("The display shown from {name} went away."),
                "Try again to show another display.".to_owned(),
                Some("Try again"),
            ),
            Self::HostFailed => (
                format!("{name} couldn’t send its screen."),
                format!("Try again. If it happens again, restart VniLink on {name}."),
                Some("Try again"),
            ),
            Self::Lost => (
                format!("The connection to {name} was lost."),
                back.to_owned(),
                Some("Connect again"),
            ),
            Self::Unreachable => (
                format!("VniLink couldn’t reach {name}."),
                format!("Check that {name} is on and VniLink is open there, then try again."),
                Some("Try again"),
            ),
            Self::NotPaired => (
                format!("{name} isn’t paired with this computer anymore."),
                "Pair the two computers again to connect.".to_owned(),
                None,
            ),
            Self::EngineClosed => (
                "VniLink’s connection engine isn’t running.".to_owned(),
                "Restart VniLink, then try again.".to_owned(),
                Some("Try again"),
            ),
            Self::NotOnThisComputer => (
                "This computer can’t show a remote desktop yet.".to_owned(),
                "VniLink shows other computers’ desktops on a Mac so far.".to_owned(),
                None,
            ),
            Self::Failed => (
                format!("Something went wrong showing {name}."),
                "Try again. If it happens again, the log says what went wrong.".to_owned(),
                Some("Try again"),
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
                retire(&core, &owner);
                return Err(error);
            }
        };
        let audio = DesktopAudio::start(core.clone(), &service);
        Ok(Self {
            core,
            connection,
            owner,
            service,
            viewer,
            audio,
        })
    }

    /// Stops the picture and the sound and gives the service back. Blocks.
    fn close(&self) {
        self.viewer.stop();
        self.audio.close();
        self.service.close();
        retire(&self.core, &self.owner);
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
        Check {
            ended,
            reconnecting,
            controlling,
        }
    }
}

struct Check {
    ended: Option<Ending>,
    reconnecting: bool,
    controlling: bool,
}

/// How keys reach the other computer, from the Input settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Typed {
    mode: FfiKeyboardMode,
    swap: bool,
}

impl Typed {
    fn new(input: &Input, other_is_mac: bool) -> Self {
        let mode = match input.typing {
            Typing::Characters => FfiKeyboardMode::Character,
            Typing::PhysicalKeys => FfiKeyboardMode::Map,
            Typing::TranslateShortcuts => FfiKeyboardMode::Translate,
        };
        let swap = match input.swap_modifiers {
            SwapModifiers::BetweenMacAndPc => cfg!(target_os = "macos") != other_is_mac,
            SwapModifiers::Always => true,
            SwapModifiers::Never => false,
        };
        Self { mode, swap }
    }
}

fn retire(core: &VnilinkCore, owner: &FfiServiceInfo) {
    if let Err(error) = core.close_controller_service(owner.id, owner.generation) {
        tracing::debug!(%error, "the desktop service was already closed");
    }
    if let Err(error) = core.forget_controller_service(owner.id) {
        tracing::debug!(%error, "the desktop service was already forgotten");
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
        Self {
            device,
            phase,
            core: None,
            connection: None,
            desktop: None,
            controlling: true,
            typed: None,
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
        if self.phase != phase || self.controlling != check.controlling {
            self.phase = phase;
            self.controlling = check.controlling;
            cx.notify();
        }
        true
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone() else {
            return;
        };
        let other_is_mac = self.device.os == "macOS";
        let typed = Typed::new(&Settings::global(cx).read(cx).get().input, other_is_mac);
        if self.typed == Some(typed) {
            return;
        }
        self.typed = Some(typed);
        cx.background_spawn(async move { desktop.apply(typed) })
            .detach();
    }

    fn end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        if let Ending::Failed = ending {
            tracing::warn!(device = %self.device.id, "the desktop ended for an unexpected reason");
        }
        self.phase = Phase::Ended(ending);
        self.connecting = None;
        self.watching = None;
        self._settings = None;
        self.controlling = false;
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
            FfiSessionPhase::Failed { message } => {
                tracing::info!(%message, "the connection for the desktop failed");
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
            .map(|ending| ending.wording("Studio Mac").title)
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
            Typed::new(&input(SwapModifiers::BetweenMacAndPc), true).swap,
            Typed::new(&input(SwapModifiers::BetweenMacAndPc), false).swap,
            Typed::new(&input(SwapModifiers::Always), true).swap,
            Typed::new(&input(SwapModifiers::Never), false).swap,
        ];
        let here_is_mac = cfg!(target_os = "macos");
        assert_eq!(swaps, [!here_is_mac, here_is_mac, true, false]);
    }
}
