// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The Connection page's own parts: whether computers meet through Iroh's public relays or the
//! person's own, the list of their own with the sheet that adds one, and how each connected
//! computer is reached now.
//!
//! The engine keeps the relays: an empty list is the public relays. Choosing your own relays
//! with none listed opens the sheet, and nothing changes until one is added; choosing the
//! public relays again asks first, since the listed relays and their tokens are removed.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, ParentElement, PromptLevel, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, actions,
    base::{Button, FocusTrapElement as _},
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::{SettingsPage, edit::kept_refusal};
use crate::{
    computers::{Devices, Presence},
    engine::{Engine, RelayToken},
    icons::Icon,
    language::messages,
    theme::{Theme, inset_ring, space, text},
    ui::{
        ButtonKind, FieldEvent, IconButton, Segmented, TextButton, TextField, Tone, presence_dot,
    },
};

/// Where Iroh explains its public relays and their limits.
const RELAY_DOCUMENTATION: &str = "https://docs.iroh.computer/relays/rate-limiting";

/// The most relays the engine keeps.
const MOST_RELAYS: usize = 8;

actions!(relay_sheet, [Dismiss]);

/// The key context the sheet's bindings apply in.
pub const KEY_CONTEXT: &str = "RelaySheet";

/// The relays the engine keeps now; none while it has not been read.
fn kept_relays(cx: &App) -> Vec<crate::engine::Relay> {
    Engine::global(cx)
        .read(cx)
        .kept()
        .map(|kept| kept.relays.clone())
        .unwrap_or_default()
}

impl SettingsPage {
    /// Opens the sheet that adds a relay, remembering what had focus to give it back.
    pub(super) fn open_relay_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.relay_sheet.is_some() || kept_relays(cx).len() >= MOST_RELAYS {
            return;
        }
        self.relay_return_focus = window.focused(cx);
        let sheet = cx.new(|cx| RelaySheet::new(window, cx));
        self._relay_sheet = Some(cx.subscribe_in(
            &sheet,
            window,
            |page, _, _: &RelaySheetClosed, window, cx| page.close_relay_sheet(window, cx),
        ));
        self.relay_sheet = Some(sheet);
        cx.notify();
    }

    fn close_relay_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.relay_sheet = None;
        self._relay_sheet = None;
        if let Some(focus) = self.relay_return_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Chooses the public relays (`false`) or the person's own (`true`).
    fn choose_own_relays(
        &mut self,
        section: usize,
        own: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let listed = kept_relays(cx).len();
        match (own, listed) {
            (true, 0) => self.open_relay_sheet(window, cx),
            (false, count) if count > 0 => {
                let words = messages(cx);
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &words.settings_use_public_relays_title(),
                    Some(&words.settings_use_public_relays_detail(count)),
                    // Cancel comes first, so Return keeps the relays.
                    &[
                        words.settings_cancel().as_str(),
                        words.settings_use_public_relays().as_str(),
                    ],
                    cx,
                );
                cx.spawn(async move |page, cx| {
                    if answer.await.ok() != Some(1) {
                        // The choice shown is the relays kept, which did not change.
                        page.update(cx, |_, cx| cx.notify()).ok();
                        return;
                    }
                    page.update(cx, |page, cx| {
                        page.save_kept(section, |kept| kept.relays.clear(), cx)
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
    }

    /// Removes the selected relay.
    fn remove_selected_relay(&mut self, section: usize, cx: &mut Context<Self>) {
        let Some(url) = self.selected_relay.take() else {
            return;
        };
        self.save_kept(
            section,
            move |kept| kept.relays.retain(|relay| relay.url != url),
            cx,
        );
    }
}

/// The Connect through row: the choice, what the chosen one means under it, and for the public
/// relays a link to Iroh's explanation of their limits.
pub(super) fn mode(
    id: &str,
    section: usize,
    page: WeakEntity<SettingsPage>,
    cx: &App,
) -> AnyElement {
    let colors = &Theme::get(cx).colors;
    let words = messages(cx);
    let own = !kept_relays(cx).is_empty();
    let unread = Engine::global(cx).read(cx).kept().is_none();
    let help = div()
        .text_size(text::SMALL)
        .line_height(gpui_kit::relative(1.45))
        .text_color(colors.text_muted)
        .child(if own {
            words.settings_own_relays_help()
        } else {
            words.settings_public_relays_help()
        });
    let label = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .max_w(px(420.))
        .gap(px(3.))
        .child(
            div()
                .text_size(text::BODY)
                .text_color(colors.text)
                .child(words.settings_connect_through()),
        )
        .child(help)
        .when(!own, |label| label.child(link(id, cx)));
    let choice = Segmented::new(
        SharedString::from(id.to_owned()),
        words.settings_connect_through(),
        [words.settings_public_relays(), words.settings_own_relays()],
        usize::from(own),
    )
    .on_change(move |index, window, cx| {
        page.update(cx, |page, cx| {
            page.choose_own_relays(section, index == 1, window, cx)
        })
        .ok();
    });
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(space::S5)
        .py(space::S3)
        .child(label)
        .when(!unread, |row| row.child(choice))
        .into_any_element()
}

/// The link to Iroh's relay documentation, which opens in the browser.
fn link(id: &str, cx: &App) -> impl IntoElement {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let focused = theme.focus_ring(colors.panel);
    Button::new(SharedString::from(format!("{id}-documentation")))
        .role(Role::Link)
        .accessibility_label(messages(cx).settings_relay_documentation())
        .self_start()
        .rounded(theme.radius.sm)
        .text_size(text::SMALL)
        .text_color(colors.text)
        .underline()
        .focus_visible(|style| style.shadow(focused))
        .on_click(|_, _, cx| cx.open_url(RELAY_DOCUMENTATION))
        .child(messages(cx).settings_relay_documentation())
}

/// The person's relays as a list: each address, and whether its token is saved; under them, a
/// bar that adds a relay or removes the selected one, and how many of the eight are listed.
pub(super) fn list(
    id: &str,
    section: usize,
    selected: Option<&str>,
    page: WeakEntity<SettingsPage>,
    cx: &App,
) -> AnyElement {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let high_contrast = theme.is_high_contrast();
    let words = messages(cx);
    let relays = kept_relays(cx);
    let count = relays.len();
    let rows: Vec<_> = relays
        .into_iter()
        .enumerate()
        .map(|(index, relay)| {
            let chosen = selected == Some(relay.url.as_str());
            let page = page.clone();
            let url = relay.url.clone();
            let focused = theme.focus_ring(colors.panel);
            Button::new(SharedString::from(format!("{id}-relay-{index}")))
                .role(Role::ListBoxOption)
                .accessibility_label(SharedString::from(relay.url.clone()))
                .selected(chosen)
                .flex()
                .items_center()
                .gap(space::S2H)
                .h(px(36.))
                .px(space::S3)
                .when(index > 0, |row| row.border_t_1().border_color(colors.line))
                .when(chosen, |row| {
                    if high_contrast {
                        row.bg(colors.ink).text_color(colors.on_ink)
                    } else {
                        row.bg(colors.selected)
                    }
                })
                .focus_visible(|style| style.shadow(focused))
                .on_click(move |_, _, cx| {
                    let url = url.clone();
                    page.update(cx, |page, cx| {
                        page.selected_relay = Some(url);
                        cx.notify();
                    })
                    .ok();
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::SMALL)
                        .line_height(gpui_kit::relative(text::TRUNCATED_LINE))
                        .child(relay.url),
                )
                .when(relay.token != RelayToken::None, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(text::LABEL)
                            .text_color(if chosen && high_contrast {
                                colors.on_ink
                            } else {
                                colors.text_muted
                            })
                            .child(words.settings_token_saved()),
                    )
                })
        })
        .collect();
    let add = {
        let page = page.clone();
        IconButton::new(
            SharedString::from(format!("{id}-add")),
            Icon::Add,
            words.settings_add_a_relay(),
        )
        .disabled(count >= MOST_RELAYS)
        .on_click(move |_, window, cx| {
            page.update(cx, |page, cx| page.open_relay_sheet(window, cx))
                .ok();
        })
    };
    let remove = IconButton::new(
        SharedString::from(format!("{id}-remove")),
        Icon::Minimize,
        words.settings_remove_relay(),
    )
    .disabled(selected.is_none())
    .on_click(move |_, _, cx| {
        page.update(cx, |page, cx| page.remove_selected_relay(section, cx))
            .ok();
    });
    div()
        .py(space::S1)
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(theme.radius.lg)
                .overflow_hidden()
                .bg(colors.field)
                .shadow(vec![inset_ring(colors.line_strong, px(1.))])
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-relays")))
                        .role(Role::ListBox)
                        .aria_label(words.settings_relay_list())
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S1)
                        .px(space::S1)
                        .h(px(32.))
                        .border_t_1()
                        .border_color(colors.line_strong)
                        .child(add)
                        .child(remove)
                        .child(div().flex_1())
                        .child(
                            div()
                                .pr(space::S2)
                                .text_size(text::LABEL)
                                .text_color(colors.text_faint)
                                .child(words.settings_relay_count(count)),
                        ),
                ),
        )
        .into_any_element()
}

/// Each computer connected now, and whether it is reached directly or through a relay.
pub(super) fn routes(cx: &App) -> AnyElement {
    let colors = &Theme::get(cx).colors;
    let words = messages(cx);
    let connected: Vec<_> = match Engine::global(cx).read(cx).devices() {
        Devices::Ready(devices) => devices
            .iter()
            .filter(|device| device.presence == Presence::Connected)
            .cloned()
            .collect(),
        Devices::Loading | Devices::Unavailable(_) => Vec::new(),
    };
    if connected.is_empty() {
        return div()
            .py(space::S3)
            .text_size(text::BODY)
            .text_color(colors.text_muted)
            .child(words.settings_none_connected())
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .children(connected.into_iter().enumerate().map(|(index, device)| {
            let (tone, route) = match device.route {
                Some(skywalk_app::domain::Route::Direct) => {
                    (Tone::Ok, words.settings_route_direct())
                }
                Some(skywalk_app::domain::Route::Relay) => {
                    (Tone::Idle, words.settings_route_relay())
                }
                None => (Tone::Ok, words.settings_route_unknown()),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .py(space::S3)
                .when(index > 0, |row| row.border_t_1().border_color(colors.line))
                .child(
                    div()
                        .text_size(text::BODY)
                        .text_color(colors.text)
                        .child(device.name),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S1H)
                        .text_size(text::SMALL)
                        .text_color(colors.text_muted)
                        .child(presence_dot(tone, cx))
                        .child(route),
                )
        }))
        .into_any_element()
}

/// Says the sheet is done with, whether a relay was added or not.
pub struct RelaySheetClosed;

/// The sheet that adds a relay: its address, and the token a relay you run may ask for.
pub struct RelaySheet {
    address: Entity<TextField>,
    token: Entity<TextField>,
    focus: FocusHandle,
    /// Why the relay was not added.
    refusal: Option<SharedString>,
    /// Whether the engine is saving it.
    adding: bool,
    _fields: Vec<Subscription>,
}

impl EventEmitter<RelaySheetClosed> for RelaySheet {}

impl Focusable for RelaySheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RelaySheet {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| {
            let mut field = TextField::new(messages(cx).settings_relay_address(), window, cx)
                .with_width(px(400.));
            field.set_placeholder("https://relay.example.com", window, cx);
            field
        });
        let token = cx.new(|cx| {
            let mut field = TextField::new(messages(cx).settings_relay_token(), window, cx)
                .with_width(px(400.))
                .masked(window, cx);
            field.set_placeholder(messages(cx).settings_relay_token_placeholder(), window, cx);
            field
        });
        // Return in either field adds the relay; leaving the address for the token does not.
        let fields = [&address, &token]
            .into_iter()
            .map(|field| {
                cx.subscribe_in(field, window, |sheet, _, event: &FieldEvent, window, cx| {
                    match event {
                        FieldEvent::Submitted => sheet.add(window, cx),
                        FieldEvent::Edited => {
                            sheet.refusal = None;
                            cx.notify();
                        }
                        FieldEvent::Committed => {}
                    }
                })
            })
            .collect();
        address.update(cx, |field, cx| field.focus(window, cx));
        Self {
            address,
            token,
            focus: cx.focus_handle(),
            refusal: None,
            adding: false,
            _fields: fields,
        }
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(RelaySheetClosed);
    }

    /// Adds the relay typed, or says why it can't be.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        let text = self.address.read(cx).text(cx).to_string();
        if text.trim().is_empty() {
            return;
        }
        let relays = kept_relays(cx);
        let relay = match crate::home::settings::relay_to_add(
            &text,
            &self.token.read(cx).text(cx),
            &relays,
        ) {
            Ok(relay) => relay,
            Err(refusal) => {
                self.refusal = Some(refusal.message(messages(cx)).into());
                cx.notify();
                return;
            }
        };
        let written = Engine::global(cx).update(cx, |engine, cx| {
            engine.change_kept(|kept| kept.relays.push(relay), cx)
        });
        self.adding = true;
        self.refusal = None;
        cx.spawn_in(window, async move |sheet, cx| {
            let failure = written.await.err();
            sheet
                .update(cx, |sheet, cx| {
                    sheet.adding = false;
                    match failure {
                        None => cx.emit(RelaySheetClosed),
                        Some(error) => {
                            sheet.refusal = Some(kept_refusal(error, messages(cx)));
                            cx.notify();
                        }
                    }
                })
                .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for RelaySheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let words = messages(cx);
        let title = SharedString::from(words.settings_add_a_relay());
        let field = |label: String, field: &Entity<TextField>, help: String| {
            div()
                .flex()
                .flex_col()
                .gap(space::S1H)
                .child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_secondary)
                        .child(label),
                )
                .child(field.clone())
                .child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_muted)
                        .child(help),
                )
        };
        let sheet = cx.entity().downgrade();
        let add = move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            sheet.update(cx, |sheet, cx| sheet.add(window, cx)).ok();
        };
        let sheet = cx.entity().downgrade();
        let cancel = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
            sheet.update(cx, |_, cx| cx.emit(RelaySheetClosed)).ok();
        };
        let empty = self.address.read(cx).text(cx).trim().is_empty();
        div()
            .id("relay-scrim")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .bg(colors.scrim)
            .occlude()
            .child(
                div()
                    .id("relay-sheet")
                    .key_context(KEY_CONTEXT)
                    .track_focus(&self.focus)
                    .on_action(cx.listener(Self::dismiss))
                    .role(Role::Dialog)
                    .a11y_synthetic_children(|tree| tree.parent_node().set_modal())
                    .aria_label(title.clone())
                    .w(px(440.))
                    .flex()
                    .flex_col()
                    .gap(space::S4)
                    .p(space::S5)
                    .rounded_b(theme.radius.lg)
                    .bg(colors.overlay)
                    .shadow(theme.float())
                    .text_color(colors.text)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S1)
                            .child(
                                div()
                                    .text_size(text::SECTION)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(text::SMALL)
                                    .line_height(gpui_kit::relative(1.45))
                                    .text_color(colors.text_muted)
                                    .child(words.settings_add_relay_help()),
                            ),
                    )
                    .child(field(
                        words.settings_relay_address(),
                        &self.address,
                        words.settings_relay_address_help(),
                    ))
                    .child(field(
                        words.settings_relay_token(),
                        &self.token,
                        words.settings_relay_token_help(),
                    ))
                    .when_some(self.refusal.clone(), |sheet, refusal| {
                        sheet.child(
                            div()
                                .id("relay-refusal")
                                .role(Role::Alert)
                                .text_size(text::SMALL)
                                .text_color(colors.danger)
                                .child(refusal),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(space::S2)
                            .pt(space::S1)
                            .child(
                                TextButton::new(
                                    "relay-cancel",
                                    words.settings_cancel(),
                                    ButtonKind::Secondary,
                                )
                                .on_click(cancel),
                            )
                            .child(
                                TextButton::new(
                                    "relay-add",
                                    words.settings_add_relay(),
                                    ButtonKind::Primary,
                                )
                                .disabled(empty || self.adding)
                                .on_click(add),
                            ),
                    )
                    .focus_trap("relay-trap", &self.focus),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        computers::Sample,
        home::{pages::PageId, settings},
        platform::Platform,
        settings::Settings,
        theme::Scheme,
    };

    /// The Connection page over the sample engine, which keeps one relay with its token.
    fn connection(cx: &mut TestAppContext) -> (Entity<SettingsPage>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
        });
        cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Connection).expect("a settings page");
            SettingsPage::new(definition, "Connection".into(), window, cx)
        })
    }

    /// Each relay as the list shows it, with whether its token is saved.
    fn relays(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| {
            kept_relays(cx)
                .into_iter()
                .map(|relay| match relay.token {
                    RelayToken::None => relay.url,
                    RelayToken::Kept | RelayToken::New(_) => format!("{} (token)", relay.url),
                })
                .collect()
        })
    }

    fn sheet(
        page: &Entity<SettingsPage>,
        cx: &mut VisualTestContext,
    ) -> Option<Entity<RelaySheet>> {
        page.read_with(cx, |page, _| page.relay_sheet.clone())
    }

    /// Types an address and a token in the open sheet and presses Add Relay.
    fn add(page: &Entity<SettingsPage>, address: &str, token: &str, cx: &mut VisualTestContext) {
        let sheet = sheet(page, cx).expect("the sheet is open");
        cx.update(|window, cx| {
            sheet.update(cx, |sheet, cx| {
                for (field, text) in [(&sheet.address, address), (&sheet.token, token)] {
                    field.update(cx, |field, cx| field.replace(text.to_owned(), window, cx));
                }
                sheet.add(window, cx);
            })
        });
        cx.run_until_parked();
    }

    fn refusal(page: &Entity<SettingsPage>, cx: &mut VisualTestContext) -> Option<SharedString> {
        let sheet = sheet(page, cx).expect("the sheet is open");
        sheet.read_with(cx, |sheet, _| sheet.refusal.clone())
    }

    #[gpui::test]
    fn a_relay_is_added_through_the_sheet_once_and_removed(cx: &mut TestAppContext) {
        let (page, cx) = connection(cx);
        assert_eq!(relays(cx), ["https://relay.example.net (token)"]);
        cx.update(|window, cx| page.update(cx, |page, cx| page.open_relay_sheet(window, cx)));

        add(&page, "ftp://relay.example.org", "", cx);
        assert_eq!(
            refusal(&page, cx).as_deref(),
            Some("Enter an HTTPS address, or HTTP for a loopback address.")
        );
        add(&page, "https://relay.example.org", "two words", cx);
        assert_eq!(
            refusal(&page, cx).as_deref(),
            Some("Enter the token without spaces.")
        );
        add(&page, "https://relay.example.net", "", cx);
        assert_eq!(
            refusal(&page, cx).as_deref(),
            Some("This relay is already listed.")
        );

        add(&page, " https://relay.example.org ", "s3cret", cx);
        assert_eq!(
            relays(cx),
            [
                "https://relay.example.net (token)",
                "https://relay.example.org (token)"
            ]
        );
        assert!(
            sheet(&page, cx).is_none(),
            "the sheet closes once the relay is kept"
        );

        page.update(cx, |page, cx| {
            page.selected_relay = Some("https://relay.example.net".to_owned());
            page.remove_selected_relay(0, cx);
        });
        cx.run_until_parked();
        assert_eq!(relays(cx), ["https://relay.example.org (token)"]);
    }

    #[gpui::test]
    fn choosing_the_public_relays_asks_before_removing_the_listed_ones(cx: &mut TestAppContext) {
        let (page, cx) = connection(cx);
        let choose_public = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                page.update(cx, |page, cx| page.choose_own_relays(0, false, window, cx))
            });
        };

        choose_public(cx);
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(relays(cx), ["https://relay.example.net (token)"]);

        choose_public(cx);
        cx.simulate_prompt_answer("Use Public Relays");
        cx.run_until_parked();
        assert!(relays(cx).is_empty(), "the public relays are an empty list");
    }

    #[gpui::test]
    fn choosing_your_own_relays_with_none_listed_opens_the_sheet(cx: &mut TestAppContext) {
        let (page, cx) = connection(cx);
        cx.update(|_, cx| {
            Engine::global(cx).update(cx, |engine, cx| {
                engine.change_kept(|kept| kept.relays.clear(), cx).detach()
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            page.update(cx, |page, cx| page.choose_own_relays(0, true, window, cx))
        });
        assert!(sheet(&page, cx).is_some());

        let opened = sheet(&page, cx).expect("the sheet is open");
        cx.update(|window, cx| opened.update(cx, |sheet, cx| sheet.dismiss(&Dismiss, window, cx)));
        cx.run_until_parked();
        assert!(sheet(&page, cx).is_none(), "Escape closes the sheet");
        assert!(relays(cx).is_empty(), "closing it adds nothing");
    }
}
