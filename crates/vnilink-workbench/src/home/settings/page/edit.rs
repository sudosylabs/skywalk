// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Settings page edits. Each typed field owns its delayed save while its page is cached.
//! Enter and blur cancel the delay and commit that field's current text. The local store and
//! the engine serialize their own writes, and the section shows any refusal.

use std::time::Duration;

use gpui_kit::{AppContext as _, Context, Entity, SharedString, Subscription, Task, Window, px};

use super::{Control, FieldKind, RowId, RowKind, SettingsPage};
use crate::{
    engine::{Engine, Kept},
    settings::{Settings, UserSettings},
    ui::{FieldEvent, TextField},
};

const TYPING_PAUSE: Duration = Duration::from_millis(500);

pub(super) struct FieldEdit {
    pub(super) field: Entity<TextField>,
    pending: Option<Task<()>>,
}

impl FieldEdit {
    pub(super) fn control(
        position: RowId,
        label: String,
        kind: FieldKind,
        window: &mut Window,
        cx: &mut Context<SettingsPage>,
    ) -> (Control, Vec<Subscription>) {
        let field = cx.new(|cx| {
            let field = TextField::new(label, window, cx);
            match kind {
                FieldKind::Number(unit) => field.number(
                    unit.map(|unit| unit.label(crate::language::messages(cx)).into()),
                    cx,
                ),
                FieldKind::ComputerName => field.with_width(px(240.)),
            }
        });
        let subscription = cx.subscribe_in(
            &field,
            window,
            move |page, _, event: &FieldEvent, window, cx| match event {
                FieldEvent::Edited => page.save_after_pause(position, window, cx),
                FieldEvent::Committed => page.save_typed(position, true, cx),
                FieldEvent::Submitted => {}
            },
        );
        let edit = Self {
            field,
            pending: None,
        };
        (Control::Field(edit), vec![subscription])
    }
}

impl SettingsPage {
    /// Saves `change`, and shows in `section` why it was not saved, if it was not.
    pub(super) fn save(
        &mut self,
        section: usize,
        change: impl FnOnce(&mut UserSettings) + 'static,
        cx: &mut Context<Self>,
    ) {
        let saved = Settings::global(cx).update(cx, |settings, cx| settings.update(change, cx));
        self.refusals[section] = None;
        cx.spawn(async move |this, cx| {
            let failure = saved.await.err();
            this.update(cx, |this, cx| {
                this.refusals[section] =
                    failure.map(|error| error.message(crate::language::messages(cx)).into());
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Asks the engine for `change` to what it keeps, and shows in `section` why it was not
    /// made, if it was not.
    pub(super) fn save_kept(
        &mut self,
        section: usize,
        change: impl FnOnce(&mut Kept) + 'static,
        cx: &mut Context<Self>,
    ) {
        let written = Engine::global(cx).update(cx, |engine, cx| engine.change_kept(change, cx));
        self.refusals[section] = None;
        cx.spawn(async move |this, cx| {
            let failure = written.await.err();
            this.update(cx, |this, cx| {
                this.refusals[section] =
                    failure.map(|error| kept_refusal(error, crate::language::messages(cx)));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save_after_pause(&mut self, position: RowId, window: &mut Window, cx: &mut Context<Self>) {
        let RowId { section, row } = position;
        let Control::Field(edit) = &mut self.controls[section][row] else {
            return;
        };
        edit.pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            this.update(cx, |this, cx| this.save_typed(position, false, cx))
                .ok();
        }));
    }

    /// Saves what is typed in a field. `finished` says the person is done typing, so a value the
    /// setting refuses is explained; after a pause it is left until they are.
    pub(super) fn save_typed(&mut self, position: RowId, finished: bool, cx: &mut Context<Self>) {
        let RowId { section, row } = position;
        let Control::Field(edit) = &mut self.controls[section][row] else {
            return;
        };
        edit.pending = None;
        let text = edit.field.read(cx).text(cx);
        let refused = match &self.page.sections[section].rows[row].kind {
            RowKind::Number { get, parse, .. } => {
                let saved = Settings::global(cx);
                if get(saved.read(cx).get()) == text.trim() {
                    None
                } else {
                    match parse(&text) {
                        Ok(change) => {
                            self.save(section, change, cx);
                            return;
                        }
                        Err(refusal) => Some(refusal),
                    }
                }
            }
            RowKind::KeptField { get, set, .. } => {
                let Some(mut next) = Engine::global(cx).read(cx).kept().cloned() else {
                    return;
                };
                if get(&next) == text.trim() {
                    None
                } else {
                    match set(&mut next, &text) {
                        Ok(()) => {
                            let set = set.clone();
                            self.save_kept(section, move |kept| _ = set(kept, &text), cx);
                            return;
                        }
                        Err(refusal) => Some(refusal),
                    }
                }
            }
            _ => return,
        };
        match refused {
            None => {
                self.refusals[section] = None;
                cx.notify();
            }
            Some(refusal) if finished => {
                self.refusals[section] =
                    Some(refusal.message(crate::language::messages(cx)).into());
                cx.notify();
            }
            Some(_) => {}
        }
    }
}

/// Why the engine did not keep a change, as the settings page says it.
pub(super) fn kept_refusal(
    error: vnilink_app::domain::Error,
    words: &crate::language::Messages,
) -> SharedString {
    match error {
        vnilink_app::domain::Error::Busy => words.settings_error_terminal_busy().into(),
        // The page checks a relay's address before it is added, so the engine refuses only one
        // that is listed already under another spelling.
        vnilink_app::domain::Error::InvalidRelayUrl { .. } => {
            words.settings_error_relay_exists().into()
        }
        _ => words.settings_error_engine_save().into(),
    }
}
