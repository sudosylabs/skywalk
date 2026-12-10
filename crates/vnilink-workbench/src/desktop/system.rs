// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Wording for the answers from the other computer's System service.

use vnilink_app::{FfiError, FfiOperationState, FfiSystemAction, SystemAnswer, SystemRequest};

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
