// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The sheet that walks a person through pairing, over the window: one card for the step
//! [`Pairing`] is at. Six-digit codes are typed into gpui-base's one-time-code input and
//! drawn as six boxes; Escape hides the sheet, Enter takes a complete code.

use std::time::{Duration, SystemTime};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, Window, actions,
    base::{FocusTrapElement as _, OtpEvent, OtpInput, OtpState},
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::{CODE_DIGITS, Ended, Pairing, Problem, Step};
use crate::{
    engine::Engine,
    icons::Icon,
    settings::Settings,
    theme::{Theme, inset_ring, size, space, text},
    ui::{ButtonKind, TextButton},
};

actions!(pairing, [Dismiss, Submit]);

/// The key context the sheet's bindings apply in.
pub const KEY_CONTEXT: &str = "PairingSheet";

/// The sheet's width.
const WIDTH: f32 = 380.;

pub struct PairingSheet {
    pairing: Entity<Pairing>,
    code: Entity<OtpState>,
    focus: FocusHandle,
    /// The step last drawn, so a new step clears the code and takes focus.
    shown_step: Option<StepKind>,
    _pairing: Subscription,
    _code: Subscription,
}

/// The steps the sheet tells apart when deciding where focus goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepKind {
    Choosing,
    Creating,
    Inviting,
    Approving,
    Opened,
    Confirming,
    Paired,
    Ended,
}

impl StepKind {
    fn of(step: &Step) -> Self {
        match step {
            Step::Choosing => Self::Choosing,
            Step::Creating => Self::Creating,
            Step::Inviting => Self::Inviting,
            Step::Approving { .. } => Self::Approving,
            Step::Opened { .. } => Self::Opened,
            Step::Confirming { .. } => Self::Confirming,
            Step::Paired { .. } => Self::Paired,
            Step::Ended(_) => Self::Ended,
        }
    }

    fn takes_code(self) -> bool {
        matches!(self, Self::Approving | Self::Opened)
    }
}

impl PairingSheet {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pairing = Pairing::global(cx);
        let code = cx.new(|cx| OtpState::new(CODE_DIGITS, window, cx));
        let observed = cx.observe_in(&pairing, window, |sheet, _, window, cx| {
            sheet.follow(window, cx)
        });
        let typed = cx.subscribe(&code, |_, _, event: &OtpEvent, cx| {
            if matches!(event, OtpEvent::Change) {
                cx.notify();
            }
        });
        let mut sheet = Self {
            pairing,
            code,
            focus: cx.focus_handle(),
            shown_step: None,
            _pairing: observed,
            _code: typed,
        };
        sheet.follow(window, cx);
        sheet
    }

    /// A new step starts with an empty code and focus where the person acts next.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pairing = self.pairing.read(cx);
        let kind = pairing.is_shown().then(|| StepKind::of(pairing.step()));
        if kind == self.shown_step {
            return;
        }
        self.shown_step = kind;
        self.code
            .update(cx, |code, cx| code.set_value("", window, cx));
        match kind {
            Some(kind) if kind.takes_code() => {
                self.code.update(cx, |code, cx| code.focus(window, cx));
            }
            Some(_) => self.focus.focus(window, cx),
            None => {}
        }
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        self.pairing.update(cx, |pairing, cx| pairing.hide(cx));
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        let digits = self.code.read(cx).value().clone();
        self.pairing
            .update(cx, |pairing, cx| pairing.submit(digits, cx));
    }

    fn code_is_complete(&self, cx: &App) -> bool {
        // `OtpState::len` is the code's length, not what was typed.
        self.code.read(cx).value().chars().count() == CODE_DIGITS
    }

    /// The card for the step pairing is at.
    fn card(&self, cx: &mut Context<Self>) -> Card {
        let pairing = self.pairing.read(cx);
        let busy = pairing.is_busy();
        let complete = self.code_is_complete(cx);
        let sheet = cx.entity().downgrade();
        let act = move |action: fn(&mut Pairing, &mut Context<Pairing>)| {
            let sheet = sheet.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                sheet
                    .update(cx, |sheet, cx| sheet.pairing.update(cx, action))
                    .ok();
            }
        };
        let submit = {
            let sheet = cx.entity().downgrade();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                sheet
                    .update(cx, |sheet, cx| sheet.submit(&Submit, window, cx))
                    .ok();
            }
        };
        let close = |label: &'static str| {
            TextButton::new("close", label, ButtonKind::Secondary)
                .on_click(act(|pairing, cx| pairing.hide(cx)))
        };
        let invitation = pairing.invitation().cloned();
        match pairing.step().clone() {
            Step::Choosing => Card {
                icon: Some(Icon::Devices),
                title: "Pair a computer".into(),
                help: Some(
                    "One computer makes an invitation; the other opens it. Do this on both computers."
                        .into(),
                ),
                body: None,
                actions: vec![
                    close("Cancel").into_any_element(),
                    TextButton::new("open", "Open an invitation…", ButtonKind::Secondary)
                        .disabled(busy)
                        .on_click(act(|pairing, cx| pairing.choose_invitation(cx)))
                        .into_any_element(),
                    TextButton::new("invite", "Invite", ButtonKind::Primary)
                        .disabled(busy)
                        .on_click(act(|pairing, cx| pairing.invite(cx)))
                        .into_any_element(),
                ],
                extra: (pairing.problem() == Some(Problem::NotHosting)).then(|| {
                    TextButton::new("accept", "Accept connections", ButtonKind::Secondary)
                        .on_click(|_, _, cx| accept_connections(cx))
                        .into_any_element()
                }),
            },
            Step::Creating => Card {
                icon: Some(Icon::OpenInvitation),
                title: "Invite another computer".into(),
                help: Some("Making an invitation…".into()),
                body: None,
                actions: vec![close("Cancel").into_any_element()],
                extra: None,
            },
            Step::Inviting => {
                let Some(invitation) = invitation else {
                    // The invitation expired a moment ago; the next step says so.
                    return Card {
                        icon: Some(Icon::OpenInvitation),
                        title: "Invite another computer".into(),
                        help: None,
                        body: None,
                        actions: vec![close("Close").into_any_element()],
                        extra: None,
                    };
                };
                let file = match &invitation.saved {
                    Some(path) => file_row(
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                            .into(),
                        TextButton::new(
                            "reveal",
                            Theme::get(cx).platform.reveal_label(),
                            ButtonKind::Ghost,
                        )
                        .on_click({
                            let path = path.clone();
                            move |_, _, cx| cx.reveal_path(&path)
                        }),
                        cx,
                    ),
                    None => file_row(
                        "Not saved yet".into(),
                        TextButton::new("save", "Save…", ButtonKind::Secondary)
                            .on_click(act(|pairing, cx| pairing.save(cx))),
                        cx,
                    ),
                };
                Card {
                    icon: Some(Icon::OpenInvitation),
                    title: "Invite another computer".into(),
                    help: Some(
                        "Send the file to the other person, then read them these digits. Keep VniLink open."
                            .into(),
                    ),
                    body: Some(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S4)
                            .child(file)
                            .child(shown_code(
                                "This computer's code",
                                &invitation.check,
                                cx,
                            ))
                            .child(time_left(invitation.remaining(SystemTime::now()), cx))
                            .into_any_element(),
                    ),
                    actions: vec![close("Close").into_any_element()],
                    extra: None,
                }
            }
            Step::Approving { tries_left, .. } => Card {
                icon: Some(Icon::Computers),
                title: "Approve the computer asking?".into(),
                help: Some(
                    "A computer opened your invitation. Type the six digits shown on it; approve only if they match."
                        .into(),
                ),
                body: Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::S2)
                        .child(self.code_input("Code shown on the other computer", busy, cx))
                        .when_some(tries_left, |body, tries| {
                            body.child(
                                div()
                                    .text_size(text::SMALL)
                                    .text_color(Theme::get(cx).colors.text_muted)
                                    .child(match tries {
                                        1 => "1 try left, then the invitation closes".to_owned(),
                                        tries => {
                                            format!("{tries} tries left, then the invitation closes")
                                        }
                                    }),
                            )
                        })
                        .into_any_element(),
                ),
                actions: vec![
                    TextButton::new("reject", "Reject", ButtonKind::Danger)
                        .disabled(busy)
                        .on_click(act(|pairing, cx| pairing.reject(cx)))
                        .into_any_element(),
                    TextButton::new(
                        "approve",
                        if busy { "Approving…" } else { "Approve" },
                        ButtonKind::Primary,
                    )
                    .disabled(busy || !complete)
                    .on_click(submit)
                    .into_any_element(),
                ],
                extra: None,
            },
            Step::Opened { file } => Card {
                icon: Some(Icon::OpenInvitation),
                title: "Enter their code".into(),
                help: Some(
                    format!("Ask the person who made {file} for the six digits on their screen.")
                        .into(),
                ),
                body: Some(
                    self.code_input("Code shown on the other computer", busy, cx)
                        .into_any_element(),
                ),
                actions: vec![
                    close("Cancel").into_any_element(),
                    TextButton::new(
                        "pair",
                        if busy { "Pairing…" } else { "Pair" },
                        ButtonKind::Primary,
                    )
                    .disabled(busy || !complete)
                    .on_click(submit)
                    .into_any_element(),
                ],
                extra: None,
            },
            Step::Confirming { check, .. } => {
                let turned_away = pairing.problem() == Some(Problem::TurnedAway);
                let mut actions = vec![close("Close").into_any_element()];
                if turned_away {
                    actions.push(
                        TextButton::new("retry", "Try again", ButtonKind::Primary)
                            .on_click(act(|pairing, cx| pairing.retry(cx)))
                            .into_any_element(),
                    );
                }
                Card {
                    icon: Some(Icon::Computers),
                    title: "Confirm on the other computer".into(),
                    help: Some(
                        "Read these digits to the other person so they can approve this computer."
                            .into(),
                    ),
                    body: Some(match &check {
                        Some(check) => div()
                            .flex()
                            .flex_col()
                            .gap(space::S3)
                            .child(shown_code("This computer's code", check, cx))
                            .when(!turned_away, |body| {
                                body.child(waiting("Waiting for them to approve this computer…", cx))
                            })
                            .into_any_element(),
                        None if turned_away => div().into_any_element(),
                        None => waiting("Connecting to the other computer…", cx).into_any_element(),
                    }),
                    actions,
                    extra: None,
                }
            }
            Step::Paired { with } => {
                let name = Engine::global(cx).read(cx).name_of(&with);
                Card {
                    icon: Some(Icon::Check),
                    title: format!("{name} is paired").into(),
                    help: Some(
                        "It can use only what Access & Security shares, and asks before each use."
                            .into(),
                    ),
                    body: None,
                    actions: vec![
                        TextButton::new("done", "Done", ButtonKind::Primary)
                            .on_click(act(|pairing, cx| pairing.hide(cx)))
                            .into_any_element(),
                    ],
                    extra: None,
                }
            }
            Step::Ended(why) => Card {
                icon: Some(Icon::Warning),
                title: match why {
                    Ended::Expired => "Invitation expired",
                    Ended::Closed => "Invitation closed",
                }
                .into(),
                help: Some(
                    match why {
                        Ended::Expired => "Its time ran out before the other computer was approved.",
                        Ended::Closed => {
                            "Too many wrong digits were typed, so it no longer lets a computer ask."
                        }
                    }
                    .into(),
                ),
                body: None,
                actions: vec![
                    close("Close").into_any_element(),
                    TextButton::new("again", "New invitation", ButtonKind::Primary)
                        .on_click(act(|pairing, cx| pairing.invite(cx)))
                        .into_any_element(),
                ],
                extra: None,
            },
        }
    }

    /// Six boxes the person types the other computer's code into.
    fn code_input(&self, label: &'static str, busy: bool, cx: &App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let code = self.code.read(cx);
        let typed: Vec<char> = code.value().chars().collect();
        let focused = code.cursor_visible(cx) || typed.len() < CODE_DIGITS;
        let cursor = typed.len();
        div()
            .id("code")
            .role(Role::TextInput)
            .aria_label(label)
            .child(
                OtpInput::new(&self.code)
                    .disabled(busy)
                    .flex()
                    .justify_center()
                    .gap(space::S1H)
                    .children((0..CODE_DIGITS).map(|index| {
                        let mut ring = vec![inset_ring(colors.line_strong, px(1.))];
                        if index == cursor && focused && !busy {
                            ring.extend(theme.focus_ring(colors.overlay));
                        }
                        div()
                            .when(index == CODE_DIGITS / 2, |cell| cell.ml(space::S1H))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(34.))
                            .h(px(44.))
                            .rounded(theme.radius.md)
                            .bg(colors.field)
                            .shadow(ring)
                            .text_size(px(22.))
                            .font_family("monospace")
                            .font_weight(FontWeight::SEMIBOLD)
                            .children(typed.get(index).map(|digit| digit.to_string()))
                    })),
            )
    }
}

/// What one step's card holds.
struct Card {
    icon: Option<Icon>,
    title: SharedString,
    help: Option<SharedString>,
    body: Option<AnyElement>,
    /// Its buttons, the main one last.
    actions: Vec<AnyElement>,
    /// A button beside the problem, when it offers a way out.
    extra: Option<AnyElement>,
}

impl Render for PairingSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let problem = self.pairing.read(cx).problem();
        let Card {
            icon,
            title,
            help,
            body,
            actions,
            extra,
        } = self.card(cx);
        div()
            .id("pairing-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(colors.scrim)
            .occlude()
            .child(
                div()
                    .id("pairing-sheet")
                    .key_context(KEY_CONTEXT)
                    .track_focus(&self.focus)
                    .on_action(cx.listener(Self::dismiss))
                    .on_action(cx.listener(Self::submit))
                    .role(Role::Dialog)
                    .aria_label(title.clone())
                    .w(px(WIDTH))
                    .flex()
                    .flex_col()
                    .gap(space::S4)
                    .p(space::S5)
                    .rounded(theme.radius.lg)
                    .bg(colors.overlay)
                    .shadow(theme.float())
                    .text_color(colors.text)
                    .when_some(icon, |card, icon| {
                        card.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(36.))
                                .rounded(theme.radius.lg)
                                .shadow(vec![inset_ring(colors.line_strong, px(1.))])
                                .child(icon.render(
                                    size::ICON_BUTTON_GLYPH,
                                    // Done is the one step drawn in colour.
                                    if icon == Icon::Check && !theme.is_high_contrast() {
                                        colors.ok
                                    } else {
                                        colors.text_muted
                                    },
                                )),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S1H)
                            .child(
                                div()
                                    .text_size(text::PAGE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .when_some(help, |heading, help| {
                                heading.child(
                                    div()
                                        .text_size(text::SMALL)
                                        .line_height(gpui_kit::relative(1.5))
                                        .text_color(colors.text_muted)
                                        .child(help),
                                )
                            }),
                    )
                    .children(body)
                    .when_some(problem, |card, problem| {
                        card.child(
                            div()
                                .id("pairing-problem")
                                .role(Role::Alert)
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(space::S2)
                                .child(
                                    div()
                                        .text_size(text::SMALL)
                                        .line_height(gpui_kit::relative(1.5))
                                        .text_color(colors.waiting)
                                        .child(problem.message()),
                                )
                                .children(extra),
                        )
                    })
                    .child(div().flex().justify_end().gap(space::S2).children(actions))
                    .focus_trap("pairing-trap", &self.focus),
            )
    }
}

/// The saved file, or that it is not saved, with what can be done about it.
fn file_row(name: SharedString, action: TextButton, cx: &App) -> impl IntoElement {
    let theme = Theme::get(cx);
    div()
        .flex()
        .items_center()
        .gap(space::S2H)
        .px(space::S2H)
        .py(space::S1H)
        .rounded(theme.radius.md)
        .shadow(theme.hairline())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(text::BODY)
                .child(name),
        )
        .child(action)
}

/// Six digits for the person to read out, in two groups of three.
fn shown_code(label: &'static str, check: &str, cx: &App) -> impl IntoElement {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let spoken: String = check
        .chars()
        .map(|digit| digit.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    div()
        .id("shown-code")
        .role(Role::Label)
        .aria_label(SharedString::from(format!("{label}: {spoken}")))
        .flex()
        .justify_center()
        .gap(space::S1H)
        .children(check.chars().enumerate().map(|(index, digit)| {
            div()
                .when(index == CODE_DIGITS / 2, |cell| cell.ml(space::S1H))
                .flex()
                .items_center()
                .justify_center()
                .w(px(34.))
                .h(px(44.))
                .rounded(theme.radius.md)
                .bg(colors.field)
                .shadow(vec![inset_ring(colors.line, px(1.))])
                .text_size(px(22.))
                .font_family("monospace")
                .font_weight(FontWeight::SEMIBOLD)
                .child(digit.to_string())
        }))
}

/// How long the invitation lasts, as a bar and minutes and seconds.
fn time_left(remaining: Duration, cx: &App) -> impl IntoElement {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let fraction = remaining.as_secs_f32() / super::INVITATION_LIFETIME.as_secs_f32();
    let seconds = remaining.as_secs();
    div()
        .flex()
        .items_center()
        .gap(space::S2H)
        .child(
            div()
                .flex_1()
                .h(px(4.))
                .rounded(theme.radius.xs)
                .bg(colors.line)
                .child(
                    div()
                        .h_full()
                        .w(gpui_kit::relative(fraction.clamp(0., 1.)))
                        .rounded(theme.radius.xs)
                        .bg(colors.ink),
                ),
        )
        .child(
            div()
                .text_size(text::LABEL)
                .text_color(colors.text_muted)
                .child(format!("{}:{:02} left", seconds / 60, seconds % 60)),
        )
}

/// A line saying what the sheet waits for.
fn waiting(what: &'static str, cx: &App) -> impl IntoElement {
    div()
        .id("waiting")
        .role(Role::Status)
        .text_center()
        .text_size(text::SMALL)
        .text_color(Theme::get(cx).colors.text_muted)
        .child(what)
}

/// Turns on accepting connections, as the toggle on Home does.
fn accept_connections(cx: &mut App) {
    Settings::global(cx)
        .update(cx, |settings, cx| {
            settings.update(|settings| settings.general.accept_connections = true, cx)
        })
        .detach();
}
