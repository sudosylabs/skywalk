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
    words: &crate::language::Messages,
) -> String {
    match (request, result) {
        (SystemRequest::Privacy(_), Ok(SystemAnswer::Privacy(true))) => {
            words.system_privacy_on(name)
        }
        (SystemRequest::Privacy(_), Ok(_)) => words.system_privacy_off(),
        (SystemRequest::Action(action), Ok(SystemAnswer::Operation(operation))) => {
            let action = action_id(action);
            match operation.state {
                FfiOperationState::Scheduled => words.system_scheduled(
                    action,
                    name,
                    operation.notice_remaining_ms.div_ceil(1000),
                ),
                FfiOperationState::Refused => words.system_refused(action, name),
                FfiOperationState::Cancelled => words.system_cancelled(action, name),
                FfiOperationState::Failed if operation.detail.is_empty() => {
                    words.system_failed(action, name)
                }
                FfiOperationState::Failed => {
                    words.system_failed_detail(action, name, &operation.detail)
                }
                FfiOperationState::Admitted | FfiOperationState::Executed => {
                    words.system_executed(action, name)
                }
            }
        }
        (SystemRequest::Privacy(_), Err(error)) => match error {
            FfiError::NotAdmitted | FfiError::Unauthorized | FfiError::Declined => {
                words.system_privacy_denied(name)
            }
            FfiError::Unanswered => words.desktop_unanswered_title(name),
            FfiError::Unsupported { .. } => words.system_privacy_unsupported(name),
            _ => words.system_privacy_failed(),
        },
        (SystemRequest::Action(action), Err(error)) => {
            let action = action_id(action);
            match error {
                FfiError::NotAdmitted | FfiError::Unauthorized | FfiError::Declined => {
                    words.system_denied(action, name)
                }
                FfiError::Unanswered => words.desktop_unanswered_title(name),
                FfiError::Unsupported { .. } => words.system_unsupported(action, name),
                _ => words.system_unavailable(action, name),
            }
        }
        (SystemRequest::Action(_), Ok(SystemAnswer::Privacy(_))) => String::new(),
    }
}

/// Selector used by the catalog for complete sentences about an operation.
fn action_id(action: FfiSystemAction) -> &'static str {
    match action {
        FfiSystemAction::Lock => "lock",
        FfiSystemAction::Restart => "restart",
        FfiSystemAction::Shutdown => "shutdown",
    }
}
