// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The other computer's system service on a desktop's connection: privacy mode, locking,
//! and restarting or shutting down. It is opened the first time one of them is asked for,
//! which asks the other computer to admit it as the desktop was, and closes with the desktop.
//! Every call here blocks.

use std::sync::{Arc, mpsc};

use vnilink_app::{
    FfiError, FfiOperationState, FfiServiceInfo, FfiServiceKind, FfiSystemAction,
    FfiSystemOperation, SystemServiceHandle, VnilinkCore,
};

use super::retire;

pub(super) struct System {
    owner: FfiServiceInfo,
    handle: Arc<SystemServiceHandle>,
}

impl System {
    pub(super) fn open(core: &VnilinkCore, connection: u64) -> Result<Self, FfiError> {
        let generation = core.controller_session(connection)?.generation;
        let (answered, answer) = mpsc::channel();
        core.admit(
            connection,
            generation,
            FfiServiceKind::System,
            move |result| {
                answered.send(result).ok();
            },
        );
        answer.recv().unwrap_or(Err(FfiError::NoSession))?;
        let owner =
            core.attach_controller_service(connection, generation, FfiServiceKind::System)?;
        match core.open_system_service(owner.id, owner.generation) {
            Ok(handle) => Ok(Self { owner, handle }),
            Err(error) => {
                retire(core, &owner);
                Err(error)
            }
        }
    }

    pub(super) fn is_open(&self) -> bool {
        !self.handle.is_cancelled()
    }

    /// Turns privacy mode on or off: the other screen blank and, where it can, its keyboard
    /// and mouse blocked. Says whether it is on now.
    pub(super) fn set_privacy(&self, on: bool) -> Result<bool, FfiError> {
        let block_input = on && self.handle.support()?.support.input_block;
        let state = self.handle.set_privacy(on, block_input)?;
        Ok(state.display_private || state.input_blocked)
    }

    pub(super) fn execute(&self, action: FfiSystemAction) -> Result<FfiSystemOperation, FfiError> {
        self.handle.execute(action)
    }

    pub(super) fn close(&self, core: &VnilinkCore) {
        self.handle.close();
        retire(core, &self.owner);
    }
}

/// A request for the other computer's system service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemRequest {
    Privacy(bool),
    Action(FfiSystemAction),
}

/// What the tab says once a request is answered, for the computer called `name`.
pub fn outcome(
    request: SystemRequest,
    result: &Result<SystemAnswer, FfiError>,
    name: &str,
) -> String {
    let action_words = |action| match action {
        FfiSystemAction::Lock => ("lock", "locked"),
        FfiSystemAction::Restart => ("restart", "restarting"),
        FfiSystemAction::Shutdown => ("shut down", "shutting down"),
    };
    match (request, result) {
        (SystemRequest::Privacy(_), Ok(SystemAnswer::Privacy(true))) => format!(
            "Privacy mode on: the screen of {name} is blank there and its keyboard and mouse are \
             blocked."
        ),
        (SystemRequest::Privacy(_), Ok(_)) => "Privacy mode off.".to_owned(),
        (SystemRequest::Action(action), Ok(SystemAnswer::Operation(operation))) => {
            let (verb, doing) = action_words(action);
            match operation.state {
                FfiOperationState::Scheduled => format!(
                    "{name} will {verb} in {} seconds. Someone there can cancel it.",
                    operation.notice_remaining_ms.div_ceil(1000)
                ),
                FfiOperationState::Refused => format!("Someone at {name} refused to {verb} it."),
                FfiOperationState::Cancelled => format!("The {verb} of {name} was cancelled."),
                FfiOperationState::Failed if operation.detail.is_empty() => {
                    format!("{name} couldn’t {verb}.")
                }
                FfiOperationState::Failed => {
                    format!("{name} couldn’t {verb}: {}", operation.detail)
                }
                FfiOperationState::Admitted | FfiOperationState::Executed => match action {
                    FfiSystemAction::Lock => format!("{name} is locked."),
                    _ => format!("{name} is {doing}."),
                },
            }
        }
        (SystemRequest::Privacy(_), Err(error)) => match error {
            FfiError::NotAdmitted | FfiError::Unauthorized | FfiError::Declined => {
                format!("{name} doesn’t let this computer use privacy mode.")
            }
            FfiError::Unanswered => format!("Nobody at {name} answered."),
            FfiError::Unsupported { .. } => format!("{name} can’t blank its screen."),
            _ => "Privacy mode couldn’t be changed.".to_owned(),
        },
        (SystemRequest::Action(action), Err(error)) => {
            let (verb, _) = action_words(action);
            let done = match action {
                FfiSystemAction::Lock => "locked",
                FfiSystemAction::Restart => "restarted",
                FfiSystemAction::Shutdown => "shut down",
            };
            match error {
                FfiError::NotAdmitted | FfiError::Unauthorized | FfiError::Declined => {
                    format!("{name} doesn’t let this computer {verb} it.")
                }
                FfiError::Unanswered => format!("Nobody at {name} answered."),
                FfiError::Unsupported { .. } => format!("{name} can’t be {done} from here."),
                _ => format!("{name} couldn’t be {done}."),
            }
        }
        (SystemRequest::Action(_), Ok(SystemAnswer::Privacy(_))) => String::new(),
    }
}

/// What the system service answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemAnswer {
    /// Whether privacy mode is on now.
    Privacy(bool),
    Operation(FfiSystemOperation),
}
