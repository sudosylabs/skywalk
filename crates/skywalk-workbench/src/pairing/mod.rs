// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Pairing two computers, as the window walks its person through it.
//!
//! One computer makes an invitation: a signed `.skywalk` file it saves for the other, and six
//! digits its person reads out. The other opens the file and types those digits, which
//! remembers the inviter; it then connects, and shows six digits of its own that the
//! inviter's person types to approve it. Either side ends with both computers remembering
//! each other; what a paired computer may use is still only what Access & Security shares.
//!
//! [`Pairing`] is one entity for the application ([`Pairing::global`]), so a flow outlives
//! the sheet that shows it ([`sheet`]): an invitation keeps waiting while the sheet is
//! closed, and a computer asking to be approved opens it again. It calls the engine from
//! [`Engine::core`] off the foreground and follows the steps the engine announces
//! ([`EngineEvent`]); results that arrive after their flow was left are dropped.

pub mod sheet;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, PathPromptOptions, SharedString, Subscription,
    Task,
};
use skywalk_app::SkywalkCore;
use skywalk_app::domain::{Error, PairingPreview};

use crate::engine::{Engine, EngineEvent};

/// How long an invitation lasts. The engine allows at most 15 minutes.
const INVITATION_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// The largest file read as an invitation; a real one is well under a kilobyte.
const MAX_INVITATION_BYTES: u64 = 64 * 1024;

/// Digits in each check.
pub const CODE_DIGITS: usize = 6;

/// This computer's live invitation.
#[derive(Clone)]
pub struct Invitation {
    /// The digits its person reads to the other.
    pub check: SharedString,
    pub expires_at: SystemTime,
    /// Where it was saved, once it was.
    pub saved: Option<PathBuf>,
    bytes: Arc<[u8]>,
}

impl Invitation {
    /// The time it has left, none once it expired.
    pub fn remaining(&self, now: SystemTime) -> Duration {
        self.expires_at.duration_since(now).unwrap_or_default()
    }
}

/// Where the flow stands.
#[derive(Clone)]
pub enum Step {
    /// Nothing started: invite another computer, or open its invitation.
    Choosing,
    /// The invitation is being made.
    Creating,
    /// The invitation waits for the other computer.
    Inviting,
    /// The computer that opened the invitation asks to be approved by its digits.
    Approving {
        asker: String,
        /// Wrong answers the invitation still forgives, once the engine has said.
        tries_left: Option<u8>,
    },
    /// An invitation from `file` is open; its maker's digits pair with it.
    Opened { file: SharedString },
    /// Paired from an invitation: this computer connects to `with`, whose person approves
    /// it by `check`, the digits shown here once it asks.
    Confirming {
        with: String,
        check: Option<SharedString>,
    },
    /// Both computers remember each other.
    Paired { with: String },
    /// The flow cannot go on; start again.
    Ended(Ended),
}

/// Why a flow ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The invitation's time ran out.
    Expired,
    /// Too many wrong digits closed the invitation.
    Closed,
}

/// What went wrong in the last step, said once beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Only a computer that accepts connections can be approved through its invitation.
    NotHosting,
    WrongDigits,
    /// The asking computer was turned away; the invitation still lasts.
    Rejected,
    /// The asking computer stopped waiting; it asks again while the invitation lasts.
    StoppedWaiting,
    /// The other computer turned this one away, or could not be reached.
    TurnedAway,
    NotSaved,
    FileTooLarge,
    NotAnInvitation,
    FileExpired,
    ClockMismatch,
    OwnInvitation,
    AlreadyUsed,
    /// The engine refused for a reason the person cannot act on.
    Failed,
}

impl Problem {
    fn message(self, words: &crate::language::Messages) -> String {
        match self {
            Self::NotHosting => words.pair_error_not_hosting(),
            Self::WrongDigits => words.pair_error_wrong_digits(),
            Self::Rejected => words.pair_error_rejected(),
            Self::StoppedWaiting => words.pair_error_stopped_waiting(),
            Self::TurnedAway => words.pair_error_turned_away(),
            Self::NotSaved => words.pair_error_not_saved(),
            Self::FileTooLarge | Self::NotAnInvitation => words.pair_error_invalid_file(),
            Self::ClockMismatch => words.pair_error_clock_mismatch(),
            Self::FileExpired => words.pair_error_file_expired(),
            Self::OwnInvitation => words.pair_error_own_invitation(),
            Self::AlreadyUsed => words.pair_error_already_used(),
            Self::Failed => words.pair_error_failed(),
        }
    }
}

/// A step drawn from the design canvas, to review the sheet without another computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Choose,
    Invite,
    Approve,
    Enter,
    Confirm,
    Paired,
    Expired,
}

impl Sample {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "choose" => Self::Choose,
            "invite" => Self::Invite,
            "approve" => Self::Approve,
            "enter" => Self::Enter,
            "confirm" => Self::Confirm,
            "paired" => Self::Paired,
            "expired" => Self::Expired,
            _ => return None,
        })
    }
}

pub struct Pairing {
    step: Step,
    /// This computer's invitation, while it lasts.
    invitation: Option<Invitation>,
    /// The other computer's invitation, while it is open.
    preview: Option<PairingPreview>,
    /// A command is running; the sheet's controls wait for it.
    busy: bool,
    problem: Option<Problem>,
    /// Whether the sheet is on screen.
    shown: bool,
    /// Counts flows, so a result of one that was left is dropped.
    flow: u64,
    work: Option<Task<()>>,
    clock: Option<Task<()>>,
    /// An invitation opened before the installation was, opened once it is.
    waiting: Option<PathBuf>,
    _engine: Subscription,
    _engine_opened: Subscription,
}

struct GlobalPairing(Entity<Pairing>);

impl Global for GlobalPairing {}

impl Pairing {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let engine = cx.subscribe(&Engine::global(cx), |pairing, _, event, cx| {
            pairing.engine_event(event, cx)
        });
        let opened = cx.observe(&Engine::global(cx), |pairing, engine, cx| {
            if !engine.read(cx).is_opening()
                && let Some(path) = pairing.waiting.take()
            {
                pairing.open_invitation(path, cx);
            }
        });
        Self {
            step: Step::Choosing,
            invitation: None,
            preview: None,
            busy: false,
            problem: None,
            shown: false,
            flow: 0,
            work: None,
            clock: None,
            waiting: None,
            _engine: engine,
            _engine_opened: opened,
        }
    }

    /// Shows the sheet at `sample`'s step; nothing in it reaches the engine.
    pub fn show_sample(&mut self, sample: Sample, cx: &mut Context<Self>) {
        let invitation = Invitation {
            check: "482913".into(),
            expires_at: SystemTime::now() + Duration::from_secs(9 * 60 + 41),
            saved: Some(PathBuf::from("Studio Mac.skywalk")),
            bytes: Arc::from(&[][..]),
        };
        self.restart(match sample {
            Sample::Choose => Step::Choosing,
            Sample::Invite => Step::Inviting,
            Sample::Approve => Step::Approving {
                asker: String::new(),
                tries_left: Some(2),
            },
            Sample::Enter => Step::Opened {
                file: "Studio Mac.skywalk".into(),
            },
            Sample::Confirm => Step::Confirming {
                with: String::new(),
                check: Some("705268".into()),
            },
            Sample::Paired => Step::Paired {
                with: match crate::computers::Sample::List.devices() {
                    crate::computers::Devices::Ready(devices) => devices
                        .first()
                        .map(|device| device.id.to_string())
                        .unwrap_or_default(),
                    _ => String::new(),
                },
            },
            Sample::Expired => Step::Ended(Ended::Expired),
        });
        if matches!(sample, Sample::Invite | Sample::Approve) {
            self.invitation = Some(invitation);
            self.keep_time(cx);
        }
        self.shown = true;
        cx.notify();
    }

    pub fn set_global(pairing: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalPairing(pairing));
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalPairing>().0.clone()
    }

    pub fn step(&self) -> &Step {
        &self.step
    }

    pub fn invitation(&self) -> Option<&Invitation> {
        self.invitation.as_ref()
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn problem(&self) -> Option<Problem> {
        self.problem
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Shows the sheet where the flow stands; a finished flow starts over.
    pub fn show(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step, Step::Paired { .. } | Step::Ended(_)) {
            self.restart(Step::Choosing);
        }
        self.shown = true;
        cx.notify();
    }

    /// Hides the sheet. A live invitation keeps waiting and shows the sheet again when its
    /// computer asks; anything else is left.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.shown = false;
        if !matches!(self.step, Step::Inviting | Step::Approving { .. }) {
            self.restart(Step::Choosing);
        }
        cx.notify();
    }

    /// Starts a new flow at `step`, dropping what the last one still waits for.
    fn restart(&mut self, step: Step) {
        self.flow += 1;
        self.work = None;
        self.waiting = None;
        self.busy = false;
        self.problem = None;
        self.preview = None;
        self.step = step;
    }

    /// Makes an invitation, replacing one still waiting, and asks where to save it.
    pub fn invite(&mut self, cx: &mut Context<Self>) {
        self.shown = true;
        let engine = Engine::global(cx).read(cx);
        let (Some(core), hosting) = (engine.core(), engine.is_hosting()) else {
            self.restart(Step::Choosing);
            self.problem = Some(Problem::Failed);
            cx.notify();
            return;
        };
        if !hosting {
            self.restart(Step::Choosing);
            self.problem = Some(Problem::NotHosting);
            cx.notify();
            return;
        }
        self.restart(Step::Creating);
        self.busy = true;
        let flow = self.flow;
        self.work = Some(cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn(async move {
                    core.invite_for_control(INVITATION_LIFETIME)
                })
                .await;
            this.update(cx, |pairing, cx| {
                if pairing.flow != flow {
                    return;
                }
                pairing.busy = false;
                match made {
                    Ok(file) => {
                        pairing.invitation = Some(Invitation {
                            check: file.check.into(),
                            expires_at: SystemTime::UNIX_EPOCH
                                + Duration::from_millis(file.expires_at_ms),
                            saved: None,
                            bytes: file.bytes.into(),
                        });
                        pairing.step = Step::Inviting;
                        pairing.keep_time(cx);
                        pairing.save(cx);
                    }
                    Err(error) => {
                        tracing::warn!(target: "skywalk::workbench", %error, "an invitation could not be made");
                        pairing.step = Step::Choosing;
                        pairing.problem = Some(Problem::Failed);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Asks where to save the invitation, then writes it there.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        let Some(invitation) = &self.invitation else {
            return;
        };
        let bytes = invitation.bytes.clone();
        let name = file_name(
            Engine::global(cx).read(cx).this_computer(),
            &crate::language::messages(cx).pair_file_default(),
        );
        let folder = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = cx
                .background_spawn({
                    let path = path.clone();
                    let bytes = bytes.clone();
                    async move { std::fs::write(&path, &bytes) }
                })
                .await;
            this.update(cx, |pairing, cx| {
                match written {
                    Ok(()) => {
                        if let Some(invitation) = pairing
                            .invitation
                            .as_mut()
                            .filter(|invitation| invitation.bytes == bytes)
                        {
                            invitation.saved = Some(path);
                            pairing.problem = None;
                        }
                    }
                    Err(error) => {
                        tracing::info!(target: "skywalk::workbench", %error, "an invitation could not be saved");
                        pairing.problem = Some(Problem::NotSaved);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks which invitation to open, then opens it.
    pub fn choose_invitation(&mut self, cx: &mut Context<Self>) {
        self.shown = true;
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::language::messages(cx).pair_file_open().into()),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                this.update(cx, |pairing, cx| pairing.open_invitation(path, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Opens the invitation at `path`, which another computer saved.
    pub fn open_invitation(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.shown = true;
        let engine = Engine::global(cx).read(cx);
        if engine.is_opening() {
            // Opened from the system as VniLink starts: read once the installation is open.
            self.restart(Step::Choosing);
            self.busy = true;
            self.waiting = Some(path);
            cx.notify();
            return;
        }
        let Some(core) = engine.core() else {
            self.problem = Some(Problem::Failed);
            cx.notify();
            return;
        };
        let file: SharedString = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into();
        self.restart(Step::Choosing);
        self.busy = true;
        let flow = self.flow;
        self.work = Some(cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { read_invitation(&core, &path) })
                .await;
            this.update(cx, |pairing, cx| {
                if pairing.flow != flow {
                    return;
                }
                pairing.busy = false;
                match opened {
                    Ok(preview) => {
                        pairing.preview = Some(preview);
                        pairing.step = Step::Opened { file };
                    }
                    Err(problem) => pairing.problem = Some(problem),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Takes the digits the other computer shows: they approve the computer asking, or
    /// pair with the opened invitation.
    pub fn submit(&mut self, digits: SharedString, cx: &mut Context<Self>) {
        if self.busy || digits.len() != CODE_DIGITS {
            return;
        }
        let Some(core) = Engine::global(cx).read(cx).core() else {
            return;
        };
        let flow = self.flow;
        match self.step.clone() {
            Step::Approving { asker, .. } => {
                self.busy = true;
                self.problem = None;
                self.work = Some(cx.spawn(async move |this, cx| {
                    let approved = cx
                        .background_spawn(async move { core.approve_control(&digits) })
                        .await;
                    this.update(cx, |pairing, cx| {
                        if pairing.flow == flow {
                            pairing.approved(asker, approved, cx);
                        }
                    })
                    .ok();
                }));
            }
            Step::Opened { .. } => {
                let Some(preview) = self.preview.clone() else {
                    return;
                };
                self.busy = true;
                self.problem = None;
                self.work = Some(cx.spawn(async move |this, cx| {
                    let paired = cx
                        .background_spawn({
                            let core = core.clone();
                            async move { core.accept_preview(&preview, &digits) }
                        })
                        .await;
                    this.update(cx, |pairing, cx| {
                        if pairing.flow == flow {
                            pairing.paired(paired, cx);
                        }
                    })
                    .ok();
                }));
            }
            _ => return,
        }
        cx.notify();
    }

    fn approved(
        &mut self,
        asker: String,
        approved: Result<skywalk_app::domain::DeviceInfo, Error>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.problem = None;
        match approved {
            Ok(_) => {
                self.invitation = None;
                self.clock = None;
                self.step = Step::Paired { with: asker };
            }
            Err(Error::PairingCheckMismatch) => {
                self.problem = Some(Problem::WrongDigits);
                // A wrong answer turns the computer away; the last one closes the invitation.
                self.step = match self.step {
                    Step::Approving {
                        tries_left: Some(1),
                        ..
                    } => self.end(Ended::Closed),
                    _ => Step::Inviting,
                };
            }
            Err(Error::InvitationExpired) => self.step = self.end(Ended::Expired),
            Err(Error::NoControlRequest) => {
                self.problem = Some(Problem::StoppedWaiting);
                self.step = Step::Inviting;
            }
            Err(error) => {
                tracing::warn!(target: "skywalk::workbench", %error, "an approval was not taken");
                self.problem = Some(Problem::Failed);
                self.step = Step::Inviting;
            }
        }
        cx.notify();
    }

    fn paired(&mut self, paired: Result<String, Error>, cx: &mut Context<Self>) {
        self.busy = false;
        match paired {
            Ok(with) => {
                self.preview = None;
                // Accepting the file starts the dial before this callback.
                // Its first check may already have reached the workbench.
                let check = Engine::global(cx)
                    .read(cx)
                    .activity
                    .checks
                    .iter()
                    .find(|(peer, _)| peer == &with)
                    .map(|(_, digits)| SharedString::from(digits.clone()));
                self.step = Step::Confirming { with, check };
            }
            Err(Error::PairingCheckMismatch) => self.problem = Some(Problem::WrongDigits),
            Err(Error::InvitationTooFarAhead) => self.problem = Some(Problem::ClockMismatch),
            Err(Error::InvitationExpired) => self.problem = Some(Problem::FileExpired),
            Err(Error::InvitationReplayed) => self.problem = Some(Problem::AlreadyUsed),
            Err(error) => {
                tracing::warn!(target: "skywalk::workbench", %error, "pairing failed");
                self.problem = Some(Problem::Failed);
            }
        }
        cx.notify();
    }

    /// Turns the asking computer away; the invitation keeps waiting.
    pub fn reject(&mut self, cx: &mut Context<Self>) {
        if self.busy || !matches!(self.step, Step::Approving { .. }) {
            return;
        }
        if let Some(core) = Engine::global(cx).read(cx).core() {
            cx.background_spawn(async move {
                if let Err(error) = core.reject_control_request() {
                    tracing::info!(target: "skywalk::workbench", %error, "a rejection was not taken");
                }
            })
            .detach();
        }
        self.step = Step::Inviting;
        self.problem = Some(Problem::Rejected);
        cx.notify();
    }

    /// Connects again to the computer this one paired with, so it is asked again.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        let Step::Confirming { with, .. } = &self.step else {
            return;
        };
        let Some(core) = Engine::global(cx).read(cx).core() else {
            return;
        };
        let with = with.clone();
        self.problem = None;
        self.step = Step::Confirming {
            with: with.clone(),
            check: None,
        };
        cx.background_spawn(async move {
            if let Err(error) = core.reach_paired_device(&with) {
                tracing::info!(target: "skywalk::workbench", %error, "connecting again failed");
            }
        })
        .detach();
        cx.notify();
    }

    fn engine_event(&mut self, event: &EngineEvent, cx: &mut Context<Self>) {
        match (event, &self.step) {
            (EngineEvent::ControlRequested { endpoint }, Step::Inviting)
                if self.invitation.is_some() && !self.busy =>
            {
                self.step = Step::Approving {
                    asker: endpoint.clone(),
                    tries_left: None,
                };
                self.problem = None;
                // The person must answer: the sheet comes back if it was closed.
                self.shown = true;
                self.read_tries(endpoint.clone(), cx);
            }
            (EngineEvent::ControlRequestEnded { endpoint }, Step::Approving { asker, .. })
                if asker == endpoint && !self.busy =>
            {
                self.step = Step::Inviting;
                self.problem = Some(Problem::StoppedWaiting);
            }
            (EngineEvent::ControlCheck { endpoint, check }, Step::Confirming { with, .. })
                if with == endpoint =>
            {
                self.step = Step::Confirming {
                    with: with.clone(),
                    check: Some(check.clone()),
                };
                self.problem = None;
            }
            (EngineEvent::Reached { endpoint }, Step::Confirming { with, .. })
                if with == endpoint =>
            {
                self.step = Step::Paired { with: with.clone() };
                self.problem = None;
            }
            (
                EngineEvent::ControlCheckEnded { endpoint }
                | EngineEvent::ConnectFailed { endpoint },
                Step::Confirming { with, .. },
            ) if with == endpoint => {
                // A check also ends on approval, before the link becomes active.
                self.step = Step::Confirming {
                    with: with.clone(),
                    check: None,
                };
                if matches!(event, EngineEvent::ConnectFailed { .. }) {
                    self.problem = Some(Problem::TurnedAway);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    /// Reads how many wrong answers the invitation still forgives.
    fn read_tries(&mut self, asker: String, cx: &mut Context<Self>) {
        let Some(core) = Engine::global(cx).read(cx).core() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let request = cx
                .background_spawn(async move { core.control_request() })
                .await;
            let Ok(Some(request)) = request else {
                return;
            };
            this.update(cx, |pairing, cx| {
                if let Step::Approving {
                    asker: asking,
                    tries_left,
                } = &mut pairing.step
                    && *asking == asker
                    && request.endpoint_id == asker
                {
                    *tries_left = Some(request.tries_left);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Redraws once a second while an invitation lasts, and ends it when it expires.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        self.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let lasts = this
                    .update(cx, |pairing, cx| {
                        let Some(invitation) = &pairing.invitation else {
                            return false;
                        };
                        if invitation.remaining(SystemTime::now()).is_zero() {
                            pairing.invitation = None;
                            if matches!(pairing.step, Step::Inviting | Step::Approving { .. }) {
                                pairing.step = pairing.end(Ended::Expired);
                            }
                            cx.notify();
                            return false;
                        }
                        if pairing.shown {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !lasts {
                    break;
                }
            }
        }));
    }

    /// Ends the flow; the invitation it waited on is gone.
    fn end(&mut self, why: Ended) -> Step {
        self.invitation = None;
        self.busy = false;
        Step::Ended(why)
    }
}

/// The name an invitation is suggested to be saved by: this computer's, as the other sees it.
fn file_name(this_computer: &str, fallback: &str) -> String {
    let this_computer = if this_computer.trim().is_empty() {
        fallback
    } else {
        this_computer
    };
    let name: String = this_computer
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim();
    format!("{name}.{}", skywalk_app::domain::PAIRING_FILE_EXTENSION)
}

/// Reads and checks the invitation at `path`. Blocks: run it off the foreground.
fn read_invitation(core: &SkywalkCore, path: &Path) -> Result<PairingPreview, Problem> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(skywalk_app::domain::PAIRING_FILE_EXTENSION))
    {
        return Err(Problem::NotAnInvitation);
    }
    let size = std::fs::metadata(path)
        .map_err(|_| Problem::NotAnInvitation)?
        .len();
    if size == 0 || size > MAX_INVITATION_BYTES {
        return Err(Problem::FileTooLarge);
    }
    let bytes = std::fs::read(path).map_err(|_| Problem::NotAnInvitation)?;
    core.preview_invitation(&bytes).map_err(|error| match error {
        Error::InvitationExpired => Problem::FileExpired,
        Error::InvitationTooFarAhead => Problem::ClockMismatch,
        Error::InvitationReplayed => Problem::AlreadyUsed,
        Error::OwnInvitation => Problem::OwnInvitation,
        Error::InvalidPairingFile | Error::InvalidInvitation(_) => Problem::NotAnInvitation,
        error => {
            tracing::warn!(target: "skywalk::workbench", %error, "an invitation could not be opened");
            Problem::Failed
        }
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::computers::Sample;

    fn start(cx: &mut TestAppContext) -> (Entity<Engine>, Entity<Pairing>) {
        cx.update(|cx| {
            let engine = cx.new(|_| Engine::sample(Sample::Empty));
            Engine::set_global(engine.clone(), cx);
            let pairing = cx.new(Pairing::new);
            (engine, pairing)
        })
    }

    /// An invitation as the engine made it, lasting `lasts`.
    fn invitation(lasts: Duration) -> Invitation {
        Invitation {
            check: "482913".into(),
            expires_at: SystemTime::now() + lasts,
            saved: None,
            bytes: Arc::from(&b"invitation"[..]),
        }
    }

    /// The sheet as a person reads it: whether it is up, the step and what went wrong.
    fn seen(pairing: &Entity<Pairing>, cx: &mut TestAppContext) -> String {
        pairing.read_with(cx, |pairing, _| {
            let step = match pairing.step() {
                Step::Choosing => "choosing".to_owned(),
                Step::Creating => "creating".to_owned(),
                Step::Inviting => "inviting".to_owned(),
                Step::Approving { asker, tries_left } => {
                    format!("approving {asker} ({tries_left:?} tries)")
                }
                Step::Opened { file } => format!("opened {file}"),
                Step::Confirming { with, check } => format!("confirming {with} {check:?}"),
                Step::Paired { with } => format!("paired {with}"),
                Step::Ended(why) => format!("ended {why:?}"),
            };
            let shown = if pairing.is_shown() {
                "shown"
            } else {
                "hidden"
            };
            match pairing.problem() {
                Some(problem) => format!("{shown}, {step}: {problem:?}"),
                None => format!("{shown}, {step}"),
            }
        })
    }

    fn emit(engine: &Entity<Engine>, event: EngineEvent, cx: &mut TestAppContext) {
        engine.update(cx, |_, cx| cx.emit(event));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_computer_asking_through_the_invitation_brings_the_sheet_back(cx: &mut TestAppContext) {
        let (engine, pairing) = start(cx);
        pairing.update(cx, |pairing, cx| {
            pairing.invitation = Some(invitation(INVITATION_LIFETIME));
            pairing.step = Step::Inviting;
            pairing.show(cx);
            pairing.hide(cx);
        });
        let mut story = vec![seen(&pairing, cx)];
        for event in [
            EngineEvent::ControlRequested {
                endpoint: "laptop".into(),
            },
            // Another computer's request ending is not this one's.
            EngineEvent::ControlRequestEnded {
                endpoint: "stranger".into(),
            },
            EngineEvent::ControlRequestEnded {
                endpoint: "laptop".into(),
            },
            EngineEvent::ControlRequested {
                endpoint: "laptop".into(),
            },
        ] {
            emit(&engine, event, cx);
            story.push(seen(&pairing, cx));
        }
        pairing.update(cx, |pairing, cx| pairing.reject(cx));
        story.push(seen(&pairing, cx));
        assert_eq!(
            story,
            [
                "hidden, inviting",
                "shown, approving laptop (None tries)",
                "shown, approving laptop (None tries)",
                "shown, inviting: StoppedWaiting",
                "shown, approving laptop (None tries)",
                "shown, inviting: Rejected",
            ],
            "closing the sheet keeps the invitation waiting; its computer asking shows it again"
        );
    }

    #[gpui::test]
    fn a_wrong_answer_on_the_last_try_closes_the_invitation(cx: &mut TestAppContext) {
        let (_, pairing) = start(cx);
        let mut story = Vec::new();
        for tries_left in [Some(2), Some(1)] {
            pairing.update(cx, |pairing, cx| {
                pairing.invitation = Some(invitation(INVITATION_LIFETIME));
                pairing.step = Step::Approving {
                    asker: "laptop".into(),
                    tries_left,
                };
                pairing.approved("laptop".into(), Err(Error::PairingCheckMismatch), cx);
            });
            story.push(seen(&pairing, cx));
        }
        pairing.update(cx, |pairing, cx| {
            pairing.invitation = Some(invitation(INVITATION_LIFETIME));
            pairing.step = Step::Approving {
                asker: "laptop".into(),
                tries_left: Some(3),
            };
            pairing.approved("laptop".into(), Err(Error::InvitationExpired), cx);
        });
        story.push(seen(&pairing, cx));
        assert_eq!(
            story,
            [
                "hidden, inviting: WrongDigits",
                "hidden, ended Closed: WrongDigits",
                "hidden, ended Expired",
            ]
        );
        assert!(
            pairing.read_with(cx, |pairing, _| pairing.invitation().is_none()),
            "an ended flow has no invitation left"
        );
    }

    #[gpui::test]
    fn the_paired_computer_shows_its_digits_once_asking_and_ends_paired(cx: &mut TestAppContext) {
        let (engine, pairing) = start(cx);
        pairing.update(cx, |pairing, cx| {
            pairing.show(cx);
            pairing.paired(Ok("studio".into()), cx);
        });
        let mut story = vec![seen(&pairing, cx)];
        for event in [
            EngineEvent::ControlCheck {
                endpoint: "elsewhere".into(),
                check: "111111".into(),
            },
            EngineEvent::ControlCheck {
                endpoint: "studio".into(),
                check: "705268".into(),
            },
            EngineEvent::ConnectFailed {
                endpoint: "studio".into(),
            },
            EngineEvent::ControlCheck {
                endpoint: "studio".into(),
                check: "319004".into(),
            },
            EngineEvent::Reached {
                endpoint: "studio".into(),
            },
        ] {
            emit(&engine, event, cx);
            story.push(seen(&pairing, cx));
        }
        assert_eq!(
            story,
            [
                "shown, confirming studio None",
                "shown, confirming studio None",
                "shown, confirming studio Some(\"705268\")",
                "shown, confirming studio None: TurnedAway",
                "shown, confirming studio Some(\"319004\")",
                "shown, paired studio",
            ],
            "only the computer paired with counts, and a new ask shows its new digits"
        );
    }

    #[gpui::test]
    fn a_check_can_arrive_before_the_sheet_and_end_before_the_link_is_active(
        cx: &mut TestAppContext,
    ) {
        let (engine, pairing) = start(cx);
        engine.update(cx, |engine, _| {
            engine.activity.checks = vec![
                ("elsewhere".into(), "999999".into()),
                ("studio".into(), "005123".into()),
            ];
        });
        pairing.update(cx, |pairing, cx| {
            pairing.show(cx);
            pairing.paired(Ok("studio".into()), cx);
        });
        let mut story = vec![seen(&pairing, cx)];
        for event in [
            EngineEvent::ControlCheckEnded {
                endpoint: "elsewhere".into(),
            },
            EngineEvent::ControlCheckEnded {
                endpoint: "studio".into(),
            },
            EngineEvent::Reached {
                endpoint: "studio".into(),
            },
            EngineEvent::ConnectFailed {
                endpoint: "studio".into(),
            },
        ] {
            emit(&engine, event, cx);
            story.push(seen(&pairing, cx));
        }
        assert_eq!(
            story,
            [
                "shown, confirming studio Some(\"005123\")",
                "shown, confirming studio Some(\"005123\")",
                "shown, confirming studio None",
                "shown, paired studio",
                "shown, paired studio",
            ]
        );
    }

    #[gpui::test]
    fn an_invitation_that_runs_out_ends_the_flow(cx: &mut TestAppContext) {
        let (_, pairing) = start(cx);
        pairing.update(cx, |pairing, cx| {
            pairing.invitation = Some(invitation(Duration::ZERO));
            pairing.step = Step::Inviting;
            pairing.shown = true;
            pairing.keep_time(cx);
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(seen(&pairing, cx), "shown, ended Expired");
    }

    #[test]
    fn an_invitation_is_saved_by_this_computers_name() {
        assert_eq!(
            file_name("Studio Mac", "VniLink invitation"),
            "Studio Mac.skywalk"
        );
        assert_eq!(file_name("a/b:c", "VniLink invitation"), "a-b-c.skywalk");
        assert_eq!(
            file_name("  ", "VniLink invitation"),
            "VniLink invitation.skywalk"
        );
    }
}
