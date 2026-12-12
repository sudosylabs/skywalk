// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The window presents decisions owned by the application. Rendering from the
//! latest reading removes a question immediately when its requester leaves.

use crate::{
    engine::{Engine, HostProblem},
    language::messages,
    pairing::Pairing,
    theme::{Theme, space, text},
    ui::{ButtonKind, TextButton},
};
use gpui_kit::{
    AnyElement, App, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement as _, Styled, accesskit::Live, canvas, div,
};

pub(super) fn present(cx: &App) -> bool {
    let engine = Engine::global(cx).read(cx);
    !engine.activity.notices.is_empty()
        || !engine.activity.requests.is_empty()
        || engine.host_problem.is_some()
}

/// Closing or covering the window removes the local user's chance to cancel.
/// Withdraw immediately, including while a frame receipt is still queued.
pub(super) fn withdraw(cx: &App) {
    if let Some(core) = Engine::global(cx).read(cx).core() {
        core.withdraw_local_notices();
    }
}

pub(super) fn notices(focus: &FocusHandle, cx: &App) -> Option<AnyElement> {
    let engine = Engine::global(cx).read(cx);
    let words = messages(cx);
    let mut rows = Vec::new();
    let row = |id: (&'static str, u64), label: String| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2)
            .p(space::S2)
            .bg(Theme::get(cx).colors.panel)
            .text_size(text::SMALL)
            .child(
                div()
                    .id(id)
                    .flex_1()
                    .min_w_0()
                    .role(Role::Alert)
                    .aria_label(SharedString::from(label.clone()))
                    .a11y_synthetic_children(|tree| tree.parent_node().set_live(Live::Assertive))
                    .child(label),
            )
    };
    // Only the visible operation earns a renewal. A second simultaneous
    // request cannot displace the local cancel button or run unseen.
    if let Some(notice) = engine.activity.notices.first() {
        let id = notice.operation_id;
        let name = engine.name_of(&notice.endpoint_id, cx);
        let seconds = notice.remaining_ms.div_ceil(1000).to_string();
        let label = match notice.action {
            vnilink_app::domain::SystemAction::Restart => {
                words.host_restart(name.as_ref(), &seconds)
            }
            vnilink_app::domain::SystemAction::Shutdown => {
                words.host_shutdown(name.as_ref(), &seconds)
            }
            vnilink_app::domain::SystemAction::Lock => words.host_lock(name.as_ref()),
        };
        let cancel = match notice.action {
            vnilink_app::domain::SystemAction::Restart => words.host_cancel_restart(name.as_ref()),
            vnilink_app::domain::SystemAction::Shutdown => {
                words.host_cancel_shutdown(name.as_ref())
            }
            vnilink_app::domain::SystemAction::Lock => words.host_cancel_lock(name.as_ref()),
        };
        rows.push(
            row(("host-notice", id), label)
                .relative()
                .child(
                    TextButton::new(
                        SharedString::from(format!("host-cancel-{id}")),
                        words.host_cancel(),
                        ButtonKind::Primary,
                    )
                    .accessibility_label(cancel)
                    .on_click(move |_, _, cx| {
                        Engine::global(cx).update(cx, |engine, cx| engine.cancel_notice(id, cx))
                    }),
                )
                // A render can be superseded, clipped or hidden by pairing. Only
                // painting the whole row in the active window renews the countdown.
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            if !window.is_window_active() {
                                return;
                            }
                            if bounds.is_empty()
                                || bounds.intersect(&window.content_mask().bounds) != bounds
                                || Pairing::global(cx).read(cx).is_shown()
                            {
                                withdraw(cx);
                                return;
                            }
                            let engine = Engine::global(cx).read(cx);
                            if engine
                                .activity
                                .notices
                                .first()
                                .is_some_and(|visible| visible.operation_id == id)
                            {
                                engine.show_notice(id, cx);
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element(),
        );
    }
    if let Some(request) = engine.activity.requests.first() {
        let id = request.id;
        let from = engine.name_of(&request.endpoint_id, cx);
        let button = |allow: bool, label: String| {
            TextButton::new(
                SharedString::from(format!("consent-{id}-{allow}")),
                label,
                ButtonKind::Secondary,
            )
            .accessibility_label(if allow {
                words.host_allow_peer(from.as_ref())
            } else {
                words.host_decline_peer(from.as_ref())
            })
            .on_click(move |_, _, cx| {
                Engine::global(cx).update(cx, |engine, cx| engine.answer_admission(id, allow, cx))
            })
        };
        rows.push(
            row(
                ("host-request", id),
                format!(
                    "{} {}",
                    words.consent_request(from.as_ref()),
                    words.consent_help()
                ),
            )
            .child(button(false, words.consent_decline()))
            .child(button(true, words.consent_allow()))
            .into_any_element(),
        );
    }
    if let Some(problem) = engine.host_problem {
        let message = match problem {
            HostProblem::Unconfirmed => words.host_action_failed(),
            HostProblem::AlreadyStarted => words.host_cancel_too_late(),
            HostProblem::AlreadyEnded => words.host_action_ended(),
        };
        rows.push(
            row(("host-failure", 0), message)
                .child(
                    TextButton::new(
                        "dismiss-host-error",
                        words.diagnostics_ok(),
                        ButtonKind::Secondary,
                    )
                    .on_click(|_, _, cx| {
                        Engine::global(cx).update(cx, |engine, cx| {
                            engine.host_problem = None;
                            cx.notify();
                        })
                    }),
                )
                .into_any_element(),
        );
    }
    (!rows.is_empty()).then(|| {
        div()
            .id("host-requests")
            .track_focus(focus)
            .role(Role::Group)
            .aria_label(words.host_activity())
            .flex()
            .flex_col()
            .flex_none()
            .children(rows)
            .into_any_element()
    })
}
