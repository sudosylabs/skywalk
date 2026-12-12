// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Clipboard access is deliberate in both directions. Receiving text only
//! enables Copy for that desktop. Nothing observes the local clipboard.
use std::sync::Arc;

use gpui_kit::{App, AppContext as _, ClipboardItem, Context};
use vnilink_app::{ClipboardStatus, FfiError, domain::MAX_CLIPBOARD_TEXT};

use super::{DesktopSession, Phase};
use crate::language::{Messages, messages};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Feedback {
    Empty,
    TooLarge,
    Denied,
    Failed,
    Sent,
    Copied,
}

impl Feedback {
    pub fn sent(result: Result<(), FfiError>) -> Self {
        match result {
            Ok(()) => Self::Sent,
            Err(FfiError::ClipboardDenied) => Self::Denied,
            Err(_) => Self::Failed,
        }
    }

    pub fn message(self, words: &Messages) -> String {
        match self {
            Self::Empty => words.clipboard_empty(),
            Self::TooLarge => words.clipboard_too_large(),
            Self::Denied => words.clipboard_denied(),
            Self::Failed => words.clipboard_failed(),
            Self::Sent => words.clipboard_sent(),
            Self::Copied => words.clipboard_copied(),
        }
    }
}

pub(crate) fn read(cx: &App) -> Result<String, Feedback> {
    text_to_send(cx.read_from_clipboard().and_then(|item| item.text()))
}

fn text_to_send(text: Option<String>) -> Result<String, Feedback> {
    let text = text
        .filter(|text| !text.is_empty())
        .ok_or(Feedback::Empty)?;
    if text.len() > MAX_CLIPBOARD_TEXT {
        return Err(Feedback::TooLarge);
    }
    Ok(text)
}

impl DesktopSession {
    pub fn can_send_clipboard(&self) -> bool {
        self.phase == Phase::Live
            && self.clipboard_task.is_none()
            && self.clipboard != ClipboardStatus::Unavailable
    }

    pub fn can_copy_clipboard(&self) -> bool {
        self.can_send_clipboard() && self.clipboard == ClipboardStatus::Received
    }

    pub fn send_clipboard(&mut self, cx: &mut Context<Self>) {
        if !self.can_send_clipboard() {
            return;
        }
        let Some(desktop) = &self.desktop else { return };
        let text = match read(cx) {
            Ok(text) => text,
            Err(feedback) => {
                self.say(feedback.message(messages(cx)), cx);
                return;
            }
        };
        let service = desktop.service.clone();
        self.clipboard_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { service.submit_clipboard(text) })
                .await;
            this.update(cx, |this, cx| {
                this.clipboard_task = None;
                this.say(Feedback::sent(result).message(messages(cx)), cx);
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn copy_clipboard(&mut self, cx: &mut Context<Self>) {
        if !self.can_copy_clipboard() {
            return;
        }
        let Some(desktop) = &self.desktop else { return };
        let target = desktop.service.clone();
        self.clipboard_task = Some(cx.spawn(async move |this, cx| {
            let service = target.clone();
            let text = cx
                .background_spawn(async move {
                    if service.clipboard_status() != ClipboardStatus::Received {
                        return Err(Feedback::Denied);
                    }
                    service
                        .clipboard_text()
                        .map_err(|_| Feedback::Failed)?
                        .filter(|text| !text.is_empty())
                        .ok_or(Feedback::Empty)
                })
                .await;
            this.update(cx, |this, cx| {
                this.clipboard_task = None;
                if !this.can_copy_clipboard()
                    || !this
                        .desktop
                        .as_ref()
                        .is_some_and(|desktop| Arc::ptr_eq(&desktop.service, &target))
                {
                    return;
                }
                let feedback = match text {
                    Ok(text) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        Feedback::Copied
                    }
                    Err(feedback) => feedback,
                };
                this.say(feedback.message(messages(cx)), cx);
            })
            .ok();
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nonempty_text_within_the_byte_limit_is_sent() {
        assert_eq!(text_to_send(None), Err(Feedback::Empty));
        assert_eq!(text_to_send(Some(String::new())), Err(Feedback::Empty));
        let text = "é".repeat(MAX_CLIPBOARD_TEXT / 2);
        assert_eq!(
            text_to_send(Some(format!("{text}!"))),
            Err(Feedback::TooLarge)
        );
        assert_eq!(text_to_send(Some(text.clone())), Ok(text));
    }
}
