// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The first steps every computer's tab takes: connect to the computer, wait for the
//! connection to be ready, and ask to be let in to one of its services, which can wait for
//! someone there to accept. What the tab then opens (a desktop, its files) is its own.
//!
//! Presence owns the shared connection. A tab observes it through [`Step`] and owns
//! only its service. A tab that is gone stops the steps with [`Refused::Gone`].
//!
//! A service tab that is not open says why with an [`Ending`], worded for its [`Service`].

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui_kit::{AppContext as _, AsyncApp};
use skywalk_app::{
    FfiCloseCause, FfiError, FfiServiceInfo, FfiServiceKind, FfiServicePhase, FfiSessionPhase,
    FfiStreamFailure, SkywalkCore,
};

use crate::language::Messages;

/// How long a connection may take to become ready before the tab gives up on it.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// How long a quick admission is given before the tab says it is waiting for a person.
const WAITING_SHOWN_AFTER: Duration = Duration::from_millis(800);
const CONNECT_CHECK: Duration = Duration::from_millis(100);

/// Where the steps are, as the tab hears of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The connection the tab shares with presence and its siblings.
    Begun(u64),
    /// Someone at the other computer has to accept this one.
    Waiting,
    /// They answered, or no one had to.
    Answered,
}

/// The connection a service was admitted on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admitted {
    pub connection: u64,
    pub generation: u64,
}

/// Why the steps stopped.
#[derive(Debug)]
pub enum Refused {
    /// The engine refused or failed a step.
    Error(FfiError),
    /// The connection was never ready, or failed before it was.
    Unreachable,
    /// The tab went away.
    Gone,
}

/// Connects to `endpoint` and asks to be let in to its `kind` service. `told` hears each
/// step and returns `false` once the tab is gone.
pub async fn admit(
    core: Arc<SkywalkCore>,
    endpoint: String,
    kind: FfiServiceKind,
    cx: &mut AsyncApp,
    told: impl Fn(Step, &mut AsyncApp) -> bool + 'static,
) -> Result<Admitted, Refused> {
    let told = std::rc::Rc::new(told);
    let begun = {
        let core = core.clone();
        cx.background_spawn(async move { core.begin_connect_services(endpoint) })
            .await
            .map_err(Refused::Error)?
    };
    if !told(Step::Begun(begun.id), cx) {
        return Err(Refused::Gone);
    }

    let started = Instant::now();
    let generation = loop {
        let core = core.clone();
        let info = cx
            .background_spawn(async move { core.controller_session(begun.id) })
            .await
            .map_err(Refused::Error)?;
        match info.phase {
            FfiSessionPhase::Active => break info.generation,
            FfiSessionPhase::Failed { .. }
            | FfiSessionPhase::Stopping
            | FfiSessionPhase::Closed => {
                tracing::info!(?kind, "the connection for the service failed");
                return Err(Refused::Unreachable);
            }
            _ if started.elapsed() > CONNECT_LIMIT => return Err(Refused::Unreachable),
            _ => cx.background_executor().timer(CONNECT_CHECK).await,
        }
    };

    let (answered, answer) = oneshot::channel();
    let _admission = core.begin_admission(begun.id, generation, kind, move |result| {
        answered.send(result).ok();
    });
    let waiting = told.clone();
    let _waiting = cx.spawn(async move |cx| {
        cx.background_executor().timer(WAITING_SHOWN_AFTER).await;
        waiting(Step::Waiting, cx);
    });
    answer
        .await
        .unwrap_or(Err(FfiError::NoSession))
        .map_err(Refused::Error)?;
    if !told(Step::Answered, cx) {
        return Err(Refused::Gone);
    }
    Ok(Admitted {
        connection: begun.id,
        generation,
    })
}

/// The service a tab opens, for the words its endings use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Files,
    Terminal,
    Camera,
}

/// Why a computer's service is not open in its tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The other computer doesn't share the service with this one.
    NotShared,
    /// The other computer withdrew access while the service was open.
    Revoked,
    ApprovalRequired,
    Busy,
    Declined,
    Unanswered,
    /// The connection was lost, or never ready.
    Lost,
    /// Its version of VniLink doesn't offer the service.
    Unsupported,
    /// The service or its hardware could not be opened.
    Unavailable,
    /// Its system didn't let VniLink start the service, such as a camera nobody allowed.
    SystemRefused,
    /// The two computers are no longer paired.
    NotPaired,
    /// This computer's connection engine isn't open.
    EngineClosed,
    /// Anything else; what it was is in the log.
    Failed,
}

/// What the tab says about an ending: a title, what to do, and whether trying again can help.
pub struct Wording {
    pub title: String,
    pub body: String,
    pub retry: bool,
}

/// Read the live record only when a service ends. The handle's own info
/// describes the original attach, and a later generation can reuse its ID.
/// This call blocks and belongs on the background executor.
pub fn close_cause(core: &SkywalkCore, owner: &FfiServiceInfo) -> Option<FfiCloseCause> {
    let current = core.controller_service(owner.id).ok()?;
    closed(owner, &current)
}

fn closed(owner: &FfiServiceInfo, current: &FfiServiceInfo) -> Option<FfiCloseCause> {
    if current.id != owner.id
        || current.generation != owner.generation
        || current.connection_id != owner.connection_id
        || current.kind != owner.kind
        || current.peer_id != owner.peer_id
    {
        return None;
    }
    let FfiServicePhase::Closed { cause } = current.phase else {
        return None;
    };
    Some(cause)
}

pub fn service_ending(core: &SkywalkCore, owner: &FfiServiceInfo) -> Option<Ending> {
    known_ending(close_cause(core, owner)?)
}

fn known_ending(cause: FfiCloseCause) -> Option<Ending> {
    match cause {
        FfiCloseCause::Revoked => Some(Ending::Revoked),
        FfiCloseCause::DeviceLoss | FfiCloseCause::Failed(FfiStreamFailure::DisplayGone) => {
            Some(Ending::Unavailable)
        }
        FfiCloseCause::Failed(FfiStreamFailure::Permission) => Some(Ending::SystemRefused),
        FfiCloseCause::Failed(FfiStreamFailure::Capture | FfiStreamFailure::Encoder) => {
            Some(Ending::Failed)
        }
        // A pipe closing alone carries no evidence of a permission change.
        FfiCloseCause::OwnerClose
        | FfiCloseCause::ParentLoss
        | FfiCloseCause::Replaced
        | FfiCloseCause::Shutdown
        | FfiCloseCause::PeerClose
        | FfiCloseCause::IdleExpired => None,
    }
}

impl Ending {
    pub fn from_error(error: &FfiError) -> Self {
        match error {
            FfiError::Unauthorized | FfiError::TransferDenied => Self::NotShared,
            FfiError::NotAdmitted => Self::ApprovalRequired,
            FfiError::Busy => Self::Busy,
            FfiError::Declined => Self::Declined,
            FfiError::Unanswered => Self::Unanswered,
            FfiError::NotPaired => Self::NotPaired,
            FfiError::Timeout
            | FfiError::Network { .. }
            | FfiError::NoSession
            | FfiError::StaleSession => Self::Lost,
            FfiError::Unsupported { .. } => Self::Unavailable,
            FfiError::IncompatibleVersion => Self::Unsupported,
            FfiError::SystemRefused { .. } => Self::SystemRefused,
            FfiError::ShutDown => Self::EngineClosed,
            _ => Self::Failed,
        }
    }

    /// A sample's ending, by name.
    pub fn sample(name: &str) -> Option<Self> {
        Some(match name {
            "not-shared" => Self::NotShared,
            "revoked" => Self::Revoked,
            "approval-required" => Self::ApprovalRequired,
            "busy" => Self::Busy,
            "declined" => Self::Declined,
            "unanswered" => Self::Unanswered,
            "lost" => Self::Lost,
            "unsupported" => Self::Unsupported,
            "unavailable" => Self::Unavailable,
            "system-refused" => Self::SystemRefused,
            "not-paired" => Self::NotPaired,
            "failed" => Self::Failed,
            _ => return None,
        })
    }

    pub fn wording(self, service: Service, name: &str, words: &Messages) -> Wording {
        let (title, body, retry) = match (self, service) {
            (Self::Busy, _) => (
                words.service_busy_title(name),
                words.service_busy_help(),
                true,
            ),
            (Self::ApprovalRequired, _) => (
                words.desktop_approval_required_title(name),
                words.desktop_approval_required_help(name),
                true,
            ),
            (Self::Revoked, Service::Files) => (
                words.files_revoked_title(name),
                words.files_not_shared_help(name),
                true,
            ),
            (Self::Revoked, Service::Terminal) => (
                words.terminal_revoked_title(name),
                words.terminal_not_shared_help(name),
                true,
            ),
            (Self::Revoked, Service::Camera) => (
                words.camera_revoked_title(name),
                words.camera_revoked_help(name),
                true,
            ),
            (Self::NotShared, Service::Files) => (
                words.files_not_shared_title(name),
                words.files_not_shared_help(name),
                true,
            ),
            (Self::NotShared, Service::Terminal) => (
                words.terminal_not_shared_title(name),
                words.terminal_not_shared_help(name),
                true,
            ),
            (Self::NotShared, Service::Camera) => (
                words.camera_not_shared_title(name),
                words.camera_not_shared_help(name),
                true,
            ),
            (Self::Declined, Service::Files) => (
                words.files_declined_title(name),
                words.files_declined_help(name),
                true,
            ),
            (Self::Declined, Service::Terminal) => (
                words.terminal_declined_title(name),
                words.files_declined_help(name),
                true,
            ),
            (Self::Declined, Service::Camera) => (
                words.camera_declined_title(name),
                words.files_declined_help(name),
                true,
            ),
            (Self::Unanswered, _) => (
                words.files_unanswered_title(name),
                words.files_unanswered_help(name),
                true,
            ),
            (Self::Lost, Service::Files) => {
                (words.files_lost_title(name), words.files_lost_help(), true)
            }
            (Self::Lost, Service::Terminal) => (
                words.files_lost_title(name),
                words.terminal_lost_help(),
                true,
            ),
            (Self::Lost, Service::Camera) => {
                (words.files_lost_title(name), words.camera_lost_help(), true)
            }
            (Self::Unsupported, Service::Files) => (
                words.files_unsupported_title(name),
                words.files_unsupported_help(),
                false,
            ),
            (Self::Unsupported, Service::Terminal) => (
                words.terminal_unsupported_title(name),
                words.terminal_unsupported_help(),
                false,
            ),
            (Self::Unsupported, Service::Camera) => (
                words.camera_unsupported_title(name),
                words.camera_unsupported_help(),
                false,
            ),
            (Self::Unavailable, Service::Files) => (
                words.files_unavailable_title(name),
                words.files_unavailable_help(name),
                true,
            ),
            (Self::Unavailable, Service::Terminal) => (
                words.terminal_unavailable_title(name),
                words.terminal_unavailable_help(name),
                true,
            ),
            (Self::Unavailable, Service::Camera) => (
                words.camera_unavailable_title(name),
                words.camera_unavailable_help(name),
                true,
            ),
            (Self::SystemRefused, Service::Camera) => (
                words.camera_system_refused_title(name),
                words.camera_system_refused_help(name),
                true,
            ),
            (Self::SystemRefused, _) => (
                words.desktop_system_refused_title(name),
                words.desktop_system_refused_help(name),
                true,
            ),
            (Self::NotPaired, _) => (
                words.desktop_not_paired_title(name),
                words.desktop_not_paired_help(),
                false,
            ),
            (Self::EngineClosed, _) => (
                words.desktop_engine_closed_title(),
                words.desktop_engine_closed_help(),
                true,
            ),
            (Self::Failed, Service::Files) => (
                words.files_failed_title(name),
                words.desktop_failed_help(),
                true,
            ),
            (Self::Failed, Service::Terminal) => (
                words.terminal_failed_title(name),
                words.desktop_failed_help(),
                true,
            ),
            (Self::Failed, Service::Camera) => (
                words.camera_failed_title(name),
                words.desktop_failed_help(),
                true,
            ),
        };
        Wording { title, body, retry }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facade_preserves_the_reason_and_the_next_step_for_each_service() {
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
                Error::SystemRefused("access"),
                Ending::SystemRefused,
                "privacy settings",
                true,
            ),
            (
                Error::IncompatibleVersion,
                Ending::Unsupported,
                "Update VniLink",
                false,
            ),
        ] {
            let ending = Ending::from_error(&FfiError::from(error));
            assert_eq!(ending, expected);
            for service in [Service::Files, Service::Terminal, Service::Camera] {
                let wording = ending.wording(service, "Studio", &words);
                assert!(
                    wording.body.contains(advice),
                    "{service:?}: {}",
                    wording.body
                );
                assert_eq!(wording.retry, retry);
            }
        }
        let unavailable = Ending::from_error(&FfiError::from(Error::Unsupported("backend")));
        assert_eq!(unavailable, Ending::Unavailable);
        for (service, advice) in [
            (Service::Files, "drive is connected"),
            (Service::Terminal, "shell can open"),
            (Service::Camera, "camera is connected"),
        ] {
            let wording = unavailable.wording(service, "Studio", &words);
            assert!(wording.retry && wording.body.contains(advice));
        }
    }

    #[test]
    fn an_active_service_uses_only_its_own_recorded_close_cause() {
        let owner = FfiServiceInfo {
            id: 8,
            connection_id: 3,
            generation: 1,
            peer_id: "studio".into(),
            kind: FfiServiceKind::Camera,
            phase: FfiServicePhase::Active,
        };
        let mut current = owner.clone();
        assert_eq!(closed(&owner, &current), None);
        current.phase = FfiServicePhase::Closed {
            cause: FfiCloseCause::Revoked,
        };
        let ending = closed(&owner, &current).and_then(known_ending).unwrap();
        assert_eq!(ending, Ending::Revoked);
        let words = crate::language::english_catalog();
        for service in [Service::Files, Service::Terminal, Service::Camera] {
            let wording = ending.wording(service, "Studio", &words);
            assert!(wording.title.contains("stopped sharing"));
            assert!(wording.retry && wording.body.contains("Access & Security"));
        }
        current.generation += 1;
        assert_eq!(closed(&owner, &current), None);
        assert_eq!(known_ending(FfiCloseCause::PeerClose), None);
        assert_eq!(
            known_ending(FfiCloseCause::DeviceLoss),
            Some(Ending::Unavailable)
        );
        assert_eq!(
            known_ending(FfiCloseCause::Failed(FfiStreamFailure::Permission)),
            Some(Ending::SystemRefused)
        );
    }

    #[test]
    fn an_ending_is_worded_for_the_service_it_ended() {
        let words = crate::language::english_catalog();
        let title = |ending: Ending, service| {
            ending
                .wording(service, "Build box", &words)
                .title
                .replace(['\u{2068}', '\u{2069}'], "")
        };
        assert_eq!(
            [
                title(Ending::Declined, Service::Terminal),
                title(Ending::Declined, Service::Files),
                title(Ending::NotShared, Service::Terminal),
                title(Ending::Unsupported, Service::Terminal),
                title(Ending::NotShared, Service::Camera),
                title(
                    Ending::from_error(&FfiError::SystemRefused {
                        message: "the camera".into()
                    }),
                    Service::Camera
                ),
            ],
            [
                "Build box declined the Terminal request.",
                "Build box didn’t allow this computer.",
                "Build box doesn’t share its terminal.",
                "Build box can’t open a terminal.",
                "Build box doesn’t share its camera.",
                "Build box doesn’t let VniLink use its camera.",
            ]
        );
        assert!(
            !Ending::Unsupported
                .wording(Service::Terminal, "Build box", &words)
                .retry
        );
    }
}
