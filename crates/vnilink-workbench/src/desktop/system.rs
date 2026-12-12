// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Wording for the answers from the other computer's System service.

use vnilink_app::{
    FfiError, FfiOperationState, FfiPrivacyState, FfiSystemAction, SystemAnswer, SystemRequest,
};

/// The two restrictions can be supported and released independently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Privacy {
    #[default]
    Off,
    Screen,
    Input,
    Both,
    Unknown,
}

impl From<FfiPrivacyState> for Privacy {
    fn from(state: FfiPrivacyState) -> Self {
        match (state.display_private, state.input_blocked) {
            (false, false) => Self::Off,
            (true, false) => Self::Screen,
            (false, true) => Self::Input,
            (true, true) => Self::Both,
        }
    }
}

impl Privacy {
    pub fn message(self, name: &str, words: &crate::language::Messages) -> String {
        match self {
            Self::Off => words.system_privacy_off(),
            Self::Screen => words.system_privacy_screen(name),
            Self::Input => words.system_privacy_input(name),
            Self::Both => words.system_privacy_on(name),
            Self::Unknown => words.system_privacy_unknown(name),
        }
    }
}

/// What the tab says once a request is answered, for the computer called `name`.
pub fn outcome(
    request: SystemRequest,
    result: &Result<SystemAnswer, FfiError>,
    name: &str,
    words: &crate::language::Messages,
) -> String {
    match (request, result) {
        (SystemRequest::Privacy(_), Ok(SystemAnswer::Privacy(state))) => {
            Privacy::from(*state).message(name, words)
        }
        (SystemRequest::Privacy(_), Ok(_)) => words.system_privacy_failed(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_screen_does_not_imply_blocked_input() {
        let words = crate::language::english_catalog();
        let answer = |display_private, input_blocked| {
            outcome(
                SystemRequest::Privacy(true),
                &Ok(SystemAnswer::Privacy(FfiPrivacyState {
                    display_private,
                    input_blocked,
                    holder_connection: Some(7),
                })),
                "Studio PC",
                &words,
            )
            .replace(['\u{2068}', '\u{2069}'], "")
        };
        assert_eq!(
            answer(true, false),
            "The screen on Studio PC is blank. Its keyboard and mouse still work."
        );
        assert_eq!(
            answer(false, true),
            "The keyboard and mouse on Studio PC are blocked. Its screen is still visible."
        );
        assert_eq!(
            answer(true, true),
            "The screen on Studio PC is blank and its keyboard and mouse are blocked."
        );
        assert_eq!(answer(false, false), "Privacy mode off.");
    }
}
