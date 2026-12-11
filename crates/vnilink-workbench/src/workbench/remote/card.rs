// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The cards over a remote tab's dimmed picture: what is happening when the desktop isn't
//! live, and the question before restarting or shutting down the other computer. The question
//! is a modal dialog: the keyboard starts on Cancel and stays in it, and Escape cancels.

use gpui_kit::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled, Window, base::FocusTrapElement as _, div,
    prelude::FluentBuilder, px,
};
use vnilink_app::FfiSystemAction;

use super::{DismissConfirmation, RemoteTab};
use crate::{
    desktop::{Phase, SystemRequest},
    theme::{Theme, space, text},
    ui::{ButtonKind, TextButton},
    workbench::CloseTab,
};

const CARD_WIDTH: Pixels = px(400.);

/// The key context of the question before restarting or shutting down.
pub const CONFIRM_KEY_CONTEXT: &str = "RemoteConfirm";

impl RemoteTab {
    pub(super) fn card(&self, phase: &Phase, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.device.name.as_ref();
        let words = crate::language::messages(cx);
        let close = || {
            TextButton::new(
                "remote-close",
                words.desktop_close_tab(),
                ButtonKind::Secondary,
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx))
        };
        let cancel = |label: String| {
            TextButton::new("remote-cancel", label, ButtonKind::Secondary)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx))
        };
        let (title, body, buttons): (String, String, Vec<TextButton>) = match phase {
            Phase::Connecting => (
                words.desktop_connecting(name),
                words.desktop_connecting_help(),
                vec![cancel(words.desktop_cancel())],
            ),
            Phase::Waiting => (
                words.desktop_waiting(name),
                words.desktop_waiting_help(name),
                vec![cancel(words.desktop_cancel())],
            ),
            Phase::Reconnecting => (
                words.desktop_reconnecting(name),
                words.desktop_reconnecting_help(),
                vec![
                    TextButton::new(
                        "remote-disconnect",
                        words.desktop_disconnect(),
                        ButtonKind::Secondary,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session
                            .update(cx, |session, cx| session.disconnect(cx));
                    })),
                ],
            ),
            Phase::Ended(ending) => {
                let wording = ending.wording(name, words);
                let mut buttons = vec![close()];
                if let Some(retry) = wording.retry {
                    buttons.push(
                        TextButton::new("remote-retry", retry, ButtonKind::Primary).on_click(
                            cx.listener(|this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.session.update(cx, |session, cx| session.retry(cx));
                            }),
                        ),
                    );
                }
                (wording.title, wording.body, buttons)
            }
            Phase::Live => unreachable!("a live desktop shows no card"),
        };
        self.card_with(title, body, buttons, cx)
    }

    /// Asks before restarting or shutting down the other computer.
    pub(super) fn confirm_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.device.name.as_ref();
        let words = crate::language::messages(cx);
        let action = |id: &'static str, label: String, kind, action| {
            TextButton::new(id, label, kind).on_click(cx.listener(move |this, _, window, cx| {
                this.confirming = false;
                window.focus(&this.focus, cx);
                this.session.update(cx, |session, cx| {
                    session.ask(SystemRequest::Action(action), cx)
                });
            }))
        };
        let buttons = vec![
            TextButton::new(
                "remote-confirm-cancel",
                words.desktop_cancel(),
                ButtonKind::Secondary,
            )
            .track_focus(&self.confirm_cancel)
            .on_click(cx.listener(|this, _, window, cx| this.dismiss_confirmation(window, cx))),
            action(
                "remote-shut-down",
                words.desktop_shut_down(),
                ButtonKind::Danger,
                FfiSystemAction::Shutdown,
            ),
            action(
                "remote-restart",
                words.desktop_restart(),
                ButtonKind::Primary,
                FfiSystemAction::Restart,
            ),
        ];
        let title = words.desktop_confirm_power(name);
        let card = self
            .card_box(
                title.clone(),
                words.desktop_confirm_power_help(name),
                buttons,
                cx,
            )
            .key_context(CONFIRM_KEY_CONTEXT)
            .track_focus(&self.confirm)
            .on_action(cx.listener(|this, _: &DismissConfirmation, window, cx| {
                this.dismiss_confirmation(window, cx)
            }))
            .role(Role::Dialog)
            .a11y_synthetic_children(|tree| tree.parent_node().set_modal())
            .aria_label(SharedString::from(title))
            .focus_trap("remote-confirm-trap", &self.confirm);
        self.scrim(card, cx)
    }

    /// Asks before restarting or shutting down, with the keyboard on Cancel.
    pub(super) fn confirm_power(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = true;
        self.confirm_cancel.focus(window, cx);
        cx.notify();
    }

    fn dismiss_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The card over the dimmed picture.
    fn card_with(
        &self,
        title: String,
        body: String,
        buttons: Vec<TextButton>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let card = self.card_box(title, body, buttons, cx);
        self.scrim(card, cx)
    }

    fn scrim(&self, card: impl IntoElement, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = &Theme::get(cx).colors;
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .when(self.picture.is_some(), |scrim| scrim.bg(colors.scrim))
            .child(card)
    }

    fn card_box(
        &self,
        title: String,
        body: String,
        buttons: Vec<TextButton>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        div()
            .id("remote-card")
            .occlude()
            .w(CARD_WIDTH)
            .flex()
            .flex_col()
            .gap(space::S2)
            .p(space::S6)
            .rounded(theme.radius.lg)
            .bg(colors.panel)
            .shadow(theme.float())
            .child(
                div()
                    .text_size(text::PAGE)
                    .text_color(colors.text)
                    .child(title),
            )
            .child(
                div()
                    .text_size(text::BODY)
                    .text_color(colors.text_secondary)
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(space::S2)
                    .pt(space::S3)
                    .children(buttons),
            )
    }
}
