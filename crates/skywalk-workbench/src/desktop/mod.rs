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

pub(crate) mod clipboard;
mod keys;
mod picture;
mod status;
mod system;
mod viewer;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{App, AppContext, Context, SharedString, Subscription, Task, WeakEntity};
use skywalk_app::{
    ClipboardStatus, DesktopAudio, DesktopService, DesktopSystem, FfiCloseCause,
    FfiDesktopControlState, FfiDesktopEnd, FfiDisplay, FfiError, FfiKeyboardMode, FfiServiceInfo,
    FfiServiceKind, FfiSessionPhase, FfiStreamFailure, SkywalkCore, SystemAnswer,
};

pub use keys::{HeldModifiers, KeyChange, usage_for_key_name};
pub use picture::{Wheel, local_point, placement, remote_point};
pub use skywalk_app::SystemRequest;
pub use status::PictureStatus;
pub use system::Privacy;
pub use viewer::{CursorImage, CursorUpdate, Frame, Viewer};

use crate::{
    computers::{Device, System},
    connection::{self, Refused, Step},
    engine::Engine,
    platform::Platform,
    settings::{
        Settings,
        model::{Input, SwapModifiers, Typing},
    },
};

const LIVE_CHECK: Duration = Duration::from_millis(250);
/// Leave room for the host to open capture and retry once. The admission
/// dialog has its own deadline and never spends this time.
const FIRST_PICTURE: Duration = Duration::from_secs(30);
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
    /// Skywalk quit on the other computer.
    HostQuit,
    /// The other computer stopped sharing its screen with this one while it was shown.
    Revoked,
    /// The other computer doesn't share its screen with this one.
    NotShared,
    ApprovalRequired,
    Declined,
    Unanswered,
    /// Another computer has control of it.
    Busy,
    /// The other computer may not record its screen.
    HostPermission,
    /// There is no usable display or capture backend.
    Unavailable,
    /// The peer uses an incompatible version of the desktop protocol.
    Unsupported,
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
            "approval-required" => Ending::ApprovalRequired,
            "unavailable" => Ending::Unavailable,
            "unsupported" => Ending::Unsupported,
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
            FfiError::NotAdmitted => Self::ApprovalRequired,
            FfiError::Busy => Self::Busy,
            FfiError::NotPaired => Self::NotPaired,
            FfiError::Unauthorized => Self::NotShared,
            FfiError::SystemRefused { .. } => Self::HostPermission,
            FfiError::Unsupported { .. } => Self::Unavailable,
            FfiError::IncompatibleVersion => Self::Unsupported,
            FfiError::NoSession | FfiError::StaleSession => Self::Lost,
            FfiError::NotHosting | FfiError::Timeout | FfiError::Network { .. } => {
                Self::Unreachable
            }
            FfiError::ShutDown => Self::EngineClosed,
            _ => Self::Failed,
        }
    }

    fn from_close(cause: FfiCloseCause) -> Option<Self> {
        match cause {
            FfiCloseCause::Revoked => Some(Self::Revoked),
            FfiCloseCause::DeviceLoss => Some(Self::Unavailable),
            FfiCloseCause::Failed(FfiStreamFailure::Permission) => Some(Self::HostPermission),
            FfiCloseCause::Failed(FfiStreamFailure::DisplayGone) => Some(Self::DisplayGone),
            FfiCloseCause::Failed(FfiStreamFailure::Capture | FfiStreamFailure::Encoder) => {
                Some(Self::HostFailed)
            }
            _ => None,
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
                words.desktop_keys_back(),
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
            Self::ApprovalRequired => (
                words.desktop_approval_required_title(name),
                words.desktop_approval_required_help(name),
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
            Self::Unavailable => (
                words.desktop_unavailable_title(name),
                words.desktop_unavailable_help(name),
                Some(words.desktop_try_again()),
            ),
            Self::Unsupported => (
                words.desktop_unsupported_title(name),
                words.desktop_unsupported_help(),
                None,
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
    core: Arc<SkywalkCore>,
    connection: u64,
    owner: FfiServiceInfo,
    closed: std::sync::Once,
    pub service: Arc<DesktopService>,
    pub viewer: Viewer,
    pub audio: Arc<DesktopAudio>,
    /// The codec's wire id.
    codec: u8,
    /// The system service, once something asked for it.
    system: DesktopSystem,
}

// A successful background open may outlive the tab awaiting it. Normal
// closure already ran on the executor by the time the last reference drops.
impl Drop for Desktop {
    fn drop(&mut self) {
        self.close();
    }
}

impl Desktop {
    /// Attaches to and opens the desktop of a connection the host admitted this computer to.
    /// Blocks.
    fn open(
        core: Arc<SkywalkCore>,
        connection: u64,
        generation: u64,
        muted: bool,
    ) -> Result<Self, FfiError> {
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
        let audio = DesktopAudio::start(core.clone(), &service, muted);
        let codec = service.desktop_info().map_or(0, |info| info.codec);
        let system = DesktopSystem::new(core.clone(), connection);
        Ok(Self {
            core,
            connection,
            owner,
            closed: std::sync::Once::new(),
            service,
            viewer,
            audio,
            codec,
            system,
        })
    }

    /// Stops the picture and the sound and gives the service back. Blocks.
    fn close(&self) {
        self.closed.call_once(|| {
            self.system.close();
            self.viewer.stop();
            self.audio.close();
            self.service.close();
            self.core.retire_controller_service(&self.owner);
        });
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
        let ended = match self.service.end() {
            Some(end) => Some(Ending::from_end(end)),
            None if self.service.is_cancelled() => Some(
                connection::close_cause(&self.core, &self.owner)
                    .and_then(Ending::from_close)
                    .unwrap_or(Ending::Lost),
            ),
            None => self.viewer.error().map(|error| {
                tracing::warn!(%error, "the desktop's picture failed");
                Ending::Failed
            }),
        };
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
            clipboard: self.service.clipboard_status(),
            ended,
            reconnecting,
            controlling,
            picture,
            displays,
        }
    }
}

struct Check {
    clipboard: ClipboardStatus,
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
            SwapModifiers::BetweenMacAndPc => {
                (Platform::CURRENT == Platform::MacOs) != other_is_mac
            }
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
    core: Option<Arc<SkywalkCore>>,
    /// The connection begun for this desktop, to disconnect however it ends.
    connection: Option<u64>,
    desktop: Option<Arc<Desktop>>,
    /// The stream is open, but no frame has reached a texture yet.
    waiting_for_picture: Option<Instant>,
    clipboard: ClipboardStatus,
    clipboard_task: Option<Task<()>>,
    controlling: bool,
    typed: Option<Typed>,
    /// Swap Control and Command as chosen for this connection, over the setting.
    swap: Option<bool>,
    picture: Option<PictureStatus>,
    displays: Vec<FfiDisplay>,
    privacy: Privacy,
    privacy_watch: Option<Task<()>>,
    /// A retry replaces the playback worker but keeps the tab's listening preference.
    muted: bool,
    /// The display the other computer was asked to show and take input on, for this
    /// desktop. Its pointer refuses input until one is.
    selected: Option<u64>,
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
            waiting_for_picture: None,
            clipboard: ClipboardStatus::Unavailable,
            clipboard_task: None,
            controlling: false,
            typed: None,
            swap: None,
            picture: None,
            displays: Vec::new(),
            privacy: Privacy::Off,
            privacy_watch: None,
            muted: false,
            selected: None,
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
            waiting_for_picture: None,
            clipboard: ClipboardStatus::Unavailable,
            clipboard_task: None,
            controlling: true,
            typed: None,
            swap: None,
            picture: live.then(status::sample),
            displays: vec![display(1, 0, 2560, 1440), display(2, 2560, 1920, 1080)],
            privacy: Privacy::Off,
            privacy_watch: None,
            muted: false,
            selected: None,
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

    /// The open desktop, including while its first picture is on the way.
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

    /// Chooses `id`, the display whose pictures arrive, unless one was chosen already: the
    /// other computer takes input only on a chosen display. Zero names none.
    pub fn show_arriving(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.waiting_for_picture.take().is_some() {
            if self.phase == Phase::Connecting {
                self.phase = Phase::Live;
                cx.notify();
            }
            // An idle portal host restores its input grant with the picture.
            if let Some(desktop) = self.desktop.clone() {
                cx.background_spawn(async move {
                    if let Ok(FfiDesktopControlState::Viewing) = desktop.service.control_state()
                        && let Err(error) = desktop.service.acquire_control()
                    {
                        tracing::info!(%error, "this computer did not take control of the desktop");
                    }
                })
                .detach();
            }
        }
        if self.selected.is_none() && id != 0 {
            self.show_display(id, cx);
        }
    }

    /// The other computer's displays.
    pub fn displays(&self) -> &[FfiDisplay] {
        &self.displays
    }

    /// What the host most recently confirmed for this desktop's System service.
    pub fn privacy(&self) -> Privacy {
        self.privacy
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Live {
            return;
        }
        self.muted = !self.muted;
        if let Some(desktop) = &self.desktop {
            desktop.audio.set_muted(self.muted);
        }
        cx.notify();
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
        (Platform::CURRENT == Platform::MacOs) != self.other_is_mac()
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

    /// Shows the other computer's display `id`, and takes input on it.
    pub fn show_display(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone() else {
            return;
        };
        self.selected = Some(id);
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
        if matches!(request, SystemRequest::Privacy(_)) {
            self.privacy_watch = None;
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
                if let SystemRequest::Privacy(_) = request {
                    this.privacy = match answer {
                        Ok(SystemAnswer::Privacy(state)) => state.into(),
                        Err(
                            FfiError::NotAdmitted
                            | FfiError::Declined
                            | FfiError::Unanswered
                            | FfiError::Unauthorized
                            | FfiError::Unsupported { .. }
                            | FfiError::Busy,
                        ) if this.privacy == Privacy::Off => Privacy::Off,
                        _ => Privacy::Unknown,
                    };
                    this.watch_privacy(cx);
                }
                this.say(notice, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// An owner can release privacy at the host without ending the desktop. Keep this
    /// round trip separate from the desktop checks so a slow answer cannot stall them.
    fn watch_privacy(&mut self, cx: &mut Context<Self>) {
        if self.privacy == Privacy::Off {
            return;
        }
        let Some(desktop) = self.desktop.clone() else {
            return;
        };
        self.privacy_watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let owner = desktop.clone();
                let observed = cx
                    .background_spawn(async move { owner.system.privacy() })
                    .await;
                let ended = matches!(
                    observed,
                    Err(FfiError::NoSession | FfiError::StaleSession | FfiError::ShutDown)
                );
                let privacy = observed.map(Privacy::from).unwrap_or(Privacy::Unknown);
                if this
                    .update(cx, |this, cx| this.privacy_changed(privacy, cx))
                    .is_err()
                    || privacy == Privacy::Off
                    || ended
                {
                    break;
                }
            }
        }));
    }

    fn privacy_changed(&mut self, privacy: Privacy, cx: &mut Context<Self>) {
        if self.privacy != privacy {
            self.privacy = privacy;
            self.say(
                privacy.message(&self.device.name, crate::language::messages(cx)),
                cx,
            );
        }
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
        self.core = Some(core.clone());
        let endpoint = self.device.id.to_string();
        let muted = self.muted;
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let opened = open(core, endpoint, muted, this.clone(), cx).await;
            this.update(cx, |this, cx| match opened {
                Ok(desktop) => this.opened(desktop, cx),
                Err(ending) => this.end(ending, cx),
            })
            .ok();
        }));
    }

    fn opened(&mut self, desktop: Desktop, cx: &mut Context<Self>) {
        if self.phase == Phase::Ended(Ending::Disconnected) {
            // Disconnected while it opened: close what opened too.
            let desktop = Arc::new(desktop);
            cx.background_spawn(async move { desktop.close() }).detach();
            return;
        }
        self.desktop = Some(Arc::new(desktop));
        self.selected = None;
        self.phase = Phase::Connecting;
        self.waiting_for_picture = Some(Instant::now());
        self.typed = None;
        self.apply_settings(cx);
        let settings = Settings::global(cx);
        self._settings = Some(cx.observe(&settings, |this, _, cx| this.apply_settings(cx)));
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
        let phase = match (check.reconnecting, self.waiting_for_picture) {
            (true, _) => Phase::Reconnecting,
            (false, Some(began)) if began.elapsed() >= FIRST_PICTURE => {
                self.end(Ending::HostFailed, cx);
                return false;
            }
            (false, Some(_)) => Phase::Connecting,
            (false, None) => Phase::Live,
        };
        if self.phase != phase
            || self.controlling != check.controlling
            || self.clipboard != check.clipboard
            || self.picture != check.picture
            || self.displays != check.displays
        {
            if self.clipboard != ClipboardStatus::Received
                && check.clipboard == ClipboardStatus::Received
            {
                let words = crate::language::messages(cx);
                self.say(words.clipboard_received(self.device.name.as_ref()), cx);
            }
            self.phase = phase;
            self.controlling = check.controlling;
            self.clipboard = check.clipboard;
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
        self.waiting_for_picture = None;
        self.connecting = None;
        self.watching = None;
        self._settings = None;
        self.controlling = false;
        self.picture = None;
        self.privacy = Privacy::Off;
        self.privacy_watch = None;
        self.notice = None;
        self.notice_shown = None;
        self.system_request = None;
        self.clipboard = ClipboardStatus::Unavailable;
        self.clipboard_task = None;
        self.close(cx);
        cx.notify();
    }

    /// Closes the desktop in the background.
    fn close(&mut self, cx: &mut App) {
        self.connection = None;
        if let Some(desktop) = self.desktop.take() {
            cx.background_spawn(async move { desktop.close() }).detach();
        }
    }
}

/// Connects to `endpoint`, waits to be let in, and opens its desktop.
async fn open(
    core: Arc<SkywalkCore>,
    endpoint: String,
    muted: bool,
    this: WeakEntity<DesktopSession>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<Desktop, Ending> {
    let failed = |error: FfiError| {
        tracing::warn!(%error, "the desktop could not be opened");
        Ending::from_error(&error)
    };
    let told = move |step: Step, cx: &mut gpui_kit::AsyncApp| {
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
    };
    let admitted = connection::admit(core.clone(), endpoint, FfiServiceKind::Desktop, cx, told)
        .await
        .map_err(|refused| match refused {
            Refused::Error(error) => failed(error),
            Refused::Unreachable => Ending::Unreachable,
            Refused::Gone => Ending::Disconnected,
        })?;
    cx.background_spawn(async move {
        Desktop::open(core, admitted.connection, admitted.generation, muted)
    })
    .await
    .map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_connection_needs_a_drawable_picture_before_it_is_live(cx: &mut gpui_kit::TestAppContext) {
        let crate::computers::Devices::Ready(devices) = crate::computers::Sample::List.devices()
        else {
            unreachable!("the list contains a computer");
        };
        let connected = || Check {
            clipboard: ClipboardStatus::Unavailable,
            ended: None,
            reconnecting: false,
            controlling: true,
            picture: Some(status::sample()),
            displays: Vec::new(),
        };
        cx.update(|cx| {
            let session = cx.new(|_| DesktopSession::sample(devices[0].clone(), Phase::Connecting));
            session.update(cx, |session, cx| {
                session.waiting_for_picture = Some(Instant::now());
                assert!(session.checked(connected(), cx));
                assert_eq!(session.phase, Phase::Connecting);
                session.show_arriving(0, cx);
                assert_eq!(session.phase, Phase::Live);
                assert!(session.checked(connected(), cx));
                session.waiting_for_picture = Some(Instant::now() - FIRST_PICTURE);
                assert!(!session.checked(connected(), cx));
                assert_eq!(session.phase, Phase::Ended(Ending::HostFailed));
            });
        });
    }

    #[gpui::test]
    fn privacy_reports_change_without_losing_the_tab_mute_preference(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let crate::computers::Devices::Ready(devices) = crate::computers::Sample::List.devices()
        else {
            unreachable!("the list contains a computer");
        };
        cx.update(|cx| {
            crate::language::english(cx);
            let session = cx.new(|_| DesktopSession::sample(devices[0].clone(), Phase::Live));
            session.update(cx, |session, cx| {
                session.toggle_sound(cx);
                session.privacy_changed(Privacy::Both, cx);
                session.privacy_changed(Privacy::Screen, cx);
                assert!(
                    session
                        .notice()
                        .is_some_and(|notice| notice.contains("still work"))
                );
                session.privacy_changed(Privacy::Unknown, cx);
                assert!(
                    session
                        .notice()
                        .is_some_and(|notice| notice.contains("could not be confirmed"))
                );
                session.privacy_changed(Privacy::Off, cx);
                assert_eq!(
                    session.notice().map(|message| message.as_ref()),
                    Some("Privacy mode off.")
                );
                session.disconnect(cx);
                assert!(session.muted(), "a retry inherits the listening preference");
                assert!(
                    session.notice().is_none(),
                    "a previous privacy receipt cannot outlive this desktop"
                );
            });
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn closing_during_connection_handoff_cannot_open_a_desktop(cx: &mut gpui_kit::TestAppContext) {
        close_during_handoff(cx).expect("the loopback desktop fixture completes");
    }

    #[cfg(target_os = "macos")]
    fn close_during_handoff(cx: &mut gpui_kit::TestAppContext) -> Result<(), FfiError> {
        use crate::computers::{Presence, Screen};
        let host = SkywalkCore::create_loopback_for_test()?;
        let controller = Arc::new(SkywalkCore::create_loopback_for_test()?);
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
            !matches!(
                controller.controller_session(connection)?.phase,
                FfiSessionPhase::Stopping | FfiSessionPhase::Closed
            ),
            "closing the view leaves the shared connection available"
        );
        controller.shutdown();
        host.shutdown();
        Ok(())
    }

    #[test]
    fn desktop_recovery_follows_the_facade_error_and_the_live_stream_end() {
        use skywalk_app::domain::Error;
        let words = crate::language::english_catalog();
        for (error, expected, advice, retry) in [
            (
                Error::NotPaired,
                Ending::NotPaired,
                "Pair the two computers",
                false,
            ),
            (
                Error::Unauthorized,
                Ending::NotShared,
                "Access & Security",
                true,
            ),
            (
                Error::NotAdmitted,
                Ending::ApprovalRequired,
                "approve the connection",
                true,
            ),
            (
                Error::Declined,
                Ending::Declined,
                "before sending another request",
                true,
            ),
            (
                Error::Unanswered,
                Ending::Unanswered,
                "Try again when they’re there",
                true,
            ),
            (
                Error::Unsupported("capture"),
                Ending::Unavailable,
                "active display",
                true,
            ),
            (
                Error::SystemRefused("capture"),
                Ending::HostPermission,
                "system settings",
                true,
            ),
            (
                Error::IncompatibleVersion,
                Ending::Unsupported,
                "Update Skywalk",
                false,
            ),
        ] {
            let ending = Ending::from_error(&FfiError::from(error));
            assert_eq!(ending, expected);
            let wording = ending.wording("Studio", &words);
            assert!(wording.body.contains(advice), "{}", wording.body);
            assert_eq!(wording.retry.is_some(), retry);
        }
        let revoked = Ending::from_end(FfiDesktopEnd::Revoked);
        assert_eq!(
            Ending::from_close(FfiCloseCause::Revoked),
            Some(revoked.clone())
        );
        let wording = revoked.wording("Studio", &words);
        assert!(wording.body.contains("turn screen sharing back on"));
        assert!(wording.retry.is_some());
        assert_eq!(
            Ending::from_close(FfiCloseCause::Failed(FfiStreamFailure::Permission)),
            Some(Ending::HostPermission)
        );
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
                "Studio Mac needs to approve this computer.",
                "Another computer is using Studio Mac.",
                "Studio Mac doesn’t share its screen with this computer.",
                "Skywalk couldn’t reach Studio Mac.",
                "Something went wrong showing Studio Mac.",
                "Studio Mac hasn’t allowed Skywalk to share its screen",
                "Studio Mac ended the connection.",
                "Skywalk quit on Studio Mac.",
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
