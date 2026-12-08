// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The cards over a remote tab's dimmed picture: what is happening when the desktop isn't
//! live, and the question before restarting or shutting down the other computer.

use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Pixels, Styled, div,
    prelude::FluentBuilder, px,
};
use vnilink_app::FfiSystemAction;

use super::RemoteTab;
use crate::{
    desktop::{Phase, SystemRequest},
    theme::{Theme, space, text},
    ui::{ButtonKind, TextButton},
    workbench::CloseTab,
};

const CARD_WIDTH: Pixels = px(400.);

impl RemoteTab {
    pub(super) fn card(&self, phase: &Phase, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.device.name.as_ref();
        let close = || {
            TextButton::new("remote-close", "Close tab", ButtonKind::Secondary)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx))
        };
        let cancel = |label: &'static str| {
            TextButton::new("remote-cancel", label, ButtonKind::Secondary)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx))
        };
        let (title, body, buttons): (String, String, Vec<TextButton>) = match phase {
            Phase::Connecting => (
                format!("Connecting to {name}…"),
                "This can take a few seconds.".to_owned(),
                vec![cancel("Cancel")],
            ),
            Phase::Waiting => (
                format!("Waiting for {name}"),
                format!(
                    "Someone at {name} needs to accept this computer. Unanswered requests are \
                     declined after 2 minutes."
                ),
                vec![cancel("Cancel")],
            ),
            Phase::Reconnecting => (
                format!("Reconnecting to {name}…"),
                "The connection dropped. Keys and the pointer stay here until it’s back."
                    .to_owned(),
                vec![
                    TextButton::new("remote-disconnect", "Disconnect", ButtonKind::Secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session
                                .update(cx, |session, cx| session.disconnect(cx));
                        })),
                ],
            ),
            Phase::Ended(ending) => {
                let wording = ending.wording(name);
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
        let action = |id: &'static str, label: &'static str, kind, action| {
            TextButton::new(id, label, kind).on_click(cx.listener(move |this, _, window, cx| {
                this.confirming = false;
                window.focus(&this.focus, cx);
                this.session.update(cx, |session, cx| {
                    session.ask(SystemRequest::Action(action), cx)
                });
            }))
        };
        let buttons = vec![
            TextButton::new("remote-confirm-cancel", "Cancel", ButtonKind::Secondary).on_click(
                cx.listener(|this, _, window, cx| {
                    this.confirming = false;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }),
            ),
            action(
                "remote-shut-down",
                "Shut Down",
                ButtonKind::Danger,
                FfiSystemAction::Shutdown,
            ),
            action(
                "remote-restart",
                "Restart",
                ButtonKind::Primary,
                FfiSystemAction::Restart,
            ),
        ];
        self.card_with(
            format!("Restart or shut down {name}?"),
            format!(
                "Anything unsaved there may be lost. Someone at {name} is told first and can \
                 cancel."
            ),
            buttons,
            cx,
        )
    }

    fn card_with(
        &self,
        title: String,
        body: String,
        buttons: Vec<TextButton>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .when(self.picture.is_some(), |scrim| scrim.bg(colors.scrim))
            .child(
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
                    ),
            )
    }
}
