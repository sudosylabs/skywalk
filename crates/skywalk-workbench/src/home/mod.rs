// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Home, the permanent first tab: a sidebar of pages beside one inset panel. Devices comes
//! first, then the settings pages; the card at the sidebar's foot is this computer, with the
//! switch that lets others connect to it.
//!
//! Pages are listed in [`pages`] and built the first time they are shown; a page keeps its
//! state while another is shown.

pub mod devices;
pub mod pages;
pub mod settings;

use std::collections::HashMap;

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window,
    base::{Tab, Tabs},
    div,
    prelude::FluentBuilder as _,
    px,
};

use self::pages::{Group, PAGES, PageId};
use crate::{
    computers::Devices,
    desktop::clipboard::{self, Feedback},
    engine::Engine,
    icons::Icon,
    settings::Settings,
    theme::{Theme, inset_ring, size, space, text},
    ui::{ButtonKind, TextButton, Toggle, Tone, presence_dot},
    workbench::tabs::{Part, Surface, TabItem, TabService},
};

pub struct Home {
    tabs: WeakEntity<TabService>,
    page: PageId,
    views: HashMap<PageId, AnyView>,
    focus: FocusHandle,
    /// The sidebar and the panel, Home's two parts.
    sidebar: FocusHandle,
    panel: FocusHandle,
    _settings: Subscription,
    _engine: Subscription,
    sending_clipboard: Option<Task<()>>,
    clipboard_reply: Option<(skywalk_app::ClipboardTarget, Feedback)>,
}

/// Selects the permanent Home tab and shows one of its pages.
pub(crate) fn show_page(
    tabs: &Entity<TabService>,
    page: PageId,
    window: &mut Window,
    cx: &mut App,
) {
    let home = tabs
        .read(cx)
        .tabs()
        .iter()
        .find_map(|tab| tab.view().downcast::<Home>().ok());
    if let Some(home) = home {
        tabs.update(cx, |tabs, cx| tabs.select(home.entity_id(), window, cx));
        home.update(cx, |home, cx| home.show(page, cx));
    }
}

/// The top of a Home panel, with optional status beside its title and actions at the right.
#[derive(IntoElement)]
struct PanelHeader {
    title: SharedString,
    note: Option<String>,
    actions: Vec<AnyElement>,
}

impl PanelHeader {
    fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            note: None,
            actions: Vec::new(),
        }
    }

    fn note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
    }

    fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for PanelHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &Theme::get(cx).colors;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2H)
            .h(size::PANEL_HEADER)
            .px(space::S5)
            .border_b_1()
            .border_color(colors.line)
            .child(
                div()
                    .text_size(text::PAGE)
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.title),
            )
            .when_some(self.note, |header, note| {
                header.child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_faint)
                        .child(note),
                )
            })
            .when(!self.actions.is_empty(), |header| {
                header.child(div().flex_1()).children(self.actions)
            })
    }
}

impl Home {
    pub fn new(tabs: WeakEntity<TabService>, page: PageId, cx: &mut Context<Self>) -> Self {
        Self {
            tabs,
            page,
            views: HashMap::new(),
            focus: cx.focus_handle(),
            sidebar: cx.focus_handle(),
            panel: cx.focus_handle(),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            sending_clipboard: None,
            clipboard_reply: None,
            _engine: cx.observe(&Engine::global(cx), |_, _, cx| cx.notify()),
        }
    }

    pub fn show(&mut self, page: PageId, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    fn view(&mut self, page: PageId, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(view) = self.views.get(&page) {
            return view.clone();
        }
        let view = pages::build(page, self.tabs.clone(), window, cx);
        self.views.insert(page, view.clone());
        view
    }

    fn navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let count = match Engine::global(cx).read(cx).devices() {
            Devices::Ready(list) if !list.is_empty() => Some(list.len()),
            _ => None,
        };
        let mut rows = Vec::new();
        for (index, page) in PAGES.iter().enumerate() {
            if page.group == Group::Settings && PAGES[index - 1].group != Group::Settings {
                rows.push(
                    div()
                        .px(space::S2H)
                        .pt(space::S5)
                        .pb(space::S1H)
                        .text_size(text::LABEL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_faint)
                        .child(crate::language::messages(cx).home_settings())
                        .into_any_element(),
                );
            }
            let title: SharedString = (page.title)(crate::language::messages(cx)).into();
            let selected = page.id == self.page;
            let (background, foreground) = match (selected, high_contrast) {
                (true, true) => (colors.selected, colors.on_ink),
                (true, false) => (colors.selected, colors.text),
                // On the chrome: no fill, so the material shows through.
                (false, _) => (gpui_kit::transparent_black(), colors.text_muted),
            };
            let home = cx.entity().downgrade();
            let id = page.id;
            let focused = theme.focus_ring(colors.window);
            rows.push(
                Tab::new(("page", index))
                    .selected(selected)
                    .accessibility_label(title.clone())
                    .set_position(index + 1, PAGES.len())
                    .flex()
                    .items_center()
                    .gap(space::S2H)
                    .h(size::SIDEBAR_ROW)
                    .px(space::S2H)
                    .rounded(theme.radius.md)
                    .bg(background)
                    .text_color(foreground)
                    .text_size(text::BODY)
                    // The ring tells the page that is open from the row under the pointer,
                    // whose fill alone is nearly as strong; device cards mark selection alike.
                    .when(selected && !high_contrast, |row| {
                        row.shadow(vec![inset_ring(colors.selected_ring, px(1.))])
                    })
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(colors.hover).text_color(colors.text))
                    })
                    .focus_visible(|style| style.shadow(focused))
                    .on_click(move |_, _, cx| {
                        home.update(cx, |home, cx| home.show(id, cx)).ok();
                    })
                    .child(page.icon.render(size::ICON_SIDEBAR, foreground))
                    .child(div().flex_1().child(title))
                    .when(page.id == PageId::Devices, |row| {
                        row.when_some(count, |row, count| {
                            let color = if selected && high_contrast {
                                colors.on_ink
                            } else {
                                colors.text_faint
                            };
                            row.child(
                                div()
                                    .text_size(text::LABEL)
                                    .text_color(color)
                                    .child(count.to_string()),
                            )
                        })
                    })
                    .into_any_element(),
            );
        }
        Tabs::new("home-navigation")
            .axis(gpui_kit::Axis::Vertical)
            .aria_label(crate::language::messages(cx).home_home_navigation())
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(rows)
    }

    fn send_clipboard(&mut self, target: skywalk_app::ClipboardTarget, cx: &mut Context<Self>) {
        if self.sending_clipboard.is_some() {
            return;
        }
        let engine = Engine::global(cx).read(cx);
        if !engine.activity.clipboard_targets.contains(&target) {
            return;
        }
        let Some(core) = engine.core() else { return };
        let text = match clipboard::read(cx) {
            Ok(text) => text,
            Err(error) => {
                self.clipboard_reply = Some((target, error));
                cx.notify();
                return;
            }
        };
        self.clipboard_reply = None;
        self.sending_clipboard = Some(cx.spawn(async move |home, cx| {
            let viewer = target.clone();
            let result = cx
                .background_spawn(async move { core.send_clipboard_to(&viewer, text) })
                .await;
            home.update(cx, |home, cx| {
                home.sending_clipboard = None;
                home.clipboard_reply = Some((target, Feedback::sent(result)));
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn this_computer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let settings = Settings::global(cx);
        let wanted = settings.read(cx).wants_hosting();
        let error = settings.read(cx).hosting_error();
        let engine = Engine::global(cx).read(cx);
        let accepting = engine.is_hosting();
        let state = match (
            engine.is_opening(),
            engine.has_failed() || engine.hosting_failed(),
            accepting,
            wanted,
        ) {
            (true, ..) => crate::language::messages(cx).home_starting(),
            (_, true, ..) => crate::language::messages(cx).home_unavailable(),
            (_, _, true, true) => crate::language::messages(cx).home_accepting_connections(),
            (_, _, false, true) => {
                crate::language::messages(cx).home_starting_to_accept_connections()
            }
            (_, _, true, false) => crate::language::messages(cx).home_stopping(),
            (_, _, false, false) => crate::language::messages(cx).home_not_accepting_connections(),
        };
        let name = engine.this_computer().clone();
        let mut users = engine
            .activity
            .peers
            .iter()
            .map(|(connection, peer)| {
                let target = engine
                    .activity
                    .clipboard_targets
                    .iter()
                    .find(|target| target.connection_id() == *connection)
                    .cloned();
                let mut services = engine
                    .activity
                    .services
                    .iter()
                    .filter(|(id, _)| id == connection)
                    .map(|(_, kind)| service_name(*kind, cx))
                    .collect::<Vec<_>>();
                services.sort();
                services.dedup();
                (
                    Some(*connection),
                    engine.name_of(peer, cx),
                    target,
                    services.join(", "),
                )
            })
            .collect::<Vec<_>>();
        if accepting
            && users.is_empty()
            && let Some(sample) = engine.in_use_by()
        {
            users.push((None, sample.clone(), None, String::new()));
        }
        let failed = engine.has_failed();
        div()
            .id("host-activity")
            .max_h(gpui_kit::relative(0.55))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(space::S2H)
            .p(space::S2H)
            .rounded(theme.radius.lg)
            .shadow(vec![inset_ring(colors.line, px(1.))])
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(text::BODY)
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(text::SMALL)
                                    .text_color(colors.text_muted)
                                    .child(state),
                            ),
                    )
                    .child(
                        Toggle::new(
                            "accept-connections",
                            crate::language::messages(cx).home_accept_connections(),
                            wanted,
                        )
                        .disabled(failed || settings.read(cx).error().is_some())
                        .on_change(|checked, _, cx| {
                            Settings::global(cx)
                                .update(cx, |settings, cx| settings.set_hosting(checked, cx));
                        }),
                    ),
            )
            .when_some(error, |card, error| {
                card.child(
                    div()
                        .text_size(text::SMALL)
                        .child(error.message(crate::language::messages(cx))),
                )
                .child(
                    TextButton::new(
                        "reveal-settings",
                        crate::language::messages(cx).settings_reveal_file(),
                        ButtonKind::Secondary,
                    )
                    .on_click(|_, _, cx| {
                        let path = Settings::global(cx).read(cx).file().to_path_buf();
                        cx.reveal_path(&path);
                    }),
                )
            })
            .children(
                users
                    .into_iter()
                    .map(|(connection, name, target, services)| {
                        let reply = self
                            .clipboard_reply
                            .as_ref()
                            .filter(|(sent_to, _)| Some(sent_to) == target.as_ref())
                            .map(|(_, reply)| reply.message(crate::language::messages(cx)));
                        div()
                            .flex_none()
                            .border_t_1()
                            .border_color(colors.line)
                            .pt(space::S2)
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(space::S2)
                                    .text_size(text::SMALL)
                                    .line_height(gpui_kit::relative(1.45))
                                    .text_color(colors.text_secondary)
                                    .child(div().pt(px(5.)).child(presence_dot(Tone::Ok, cx)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(SharedString::from(
                                                crate::language::messages(cx)
                                                    .home_in_use(name.as_ref()),
                                            ))
                                            .when(!services.is_empty(), |row| {
                                                row.child(
                                                    div().text_size(text::SMALL).child(services),
                                                )
                                            }),
                                    ),
                            )
                            .when_some(connection, |row, id| {
                                row.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(space::S1)
                                        .pt(space::S1)
                                        .when_some(target, |actions, target| {
                                            actions.child(
                                                TextButton::new(
                                                    SharedString::from(format!("clipboard-{id}")),
                                                    crate::language::messages(cx).clipboard_send(),
                                                    ButtonKind::Secondary,
                                                )
                                                .accessibility_label(
                                                    crate::language::messages(cx)
                                                        .clipboard_send_to(name.as_ref()),
                                                )
                                                .disabled(self.sending_clipboard.is_some())
                                                .on_click(cx.listener(move |home, _, _, cx| {
                                                    home.send_clipboard(target.clone(), cx);
                                                })),
                                            )
                                        })
                                        .child(
                                            TextButton::new(
                                                SharedString::from(format!("disconnect-{id}")),
                                                crate::language::messages(cx).host_disconnect(),
                                                ButtonKind::Secondary,
                                            )
                                            .accessibility_label(
                                                crate::language::messages(cx)
                                                    .host_disconnect_peer(name.as_ref()),
                                            )
                                            .on_click(
                                                move |_, _, cx| {
                                                    Engine::global(cx).update(cx, |engine, cx| {
                                                        engine.host_action(cx, move |core| {
                                                            core.stop_hosted_peer(id).is_ok()
                                                        })
                                                    })
                                                },
                                            ),
                                        ),
                                )
                            })
                            .when_some(reply, |row, reply| {
                                row.child(
                                    div()
                                        .id("host-clipboard-status")
                                        .role(gpui_kit::Role::Status)
                                        .text_size(text::SMALL)
                                        .text_color(colors.text_secondary)
                                        .child(reply),
                                )
                            })
                    }),
            )
    }
}

fn service_name(kind: skywalk_app::FfiServiceKind, cx: &App) -> String {
    use skywalk_app::FfiServiceKind;
    let words = crate::language::messages(cx);
    match kind {
        FfiServiceKind::Desktop => words.settings_page_remote_desktop(),
        FfiServiceKind::Files => words.settings_files(),
        FfiServiceKind::Terminal => words.settings_terminal(),
        FfiServiceKind::Camera => words.settings_camera(),
        FfiServiceKind::Microphone => words.host_microphone(),
        FfiServiceKind::SystemAudio => words.host_system_audio(),
        FfiServiceKind::System => words.host_system_actions(),
        FfiServiceKind::ScreenSnapshot => words.host_screen_preview(),
    }
}

impl Focusable for Home {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabItem for Home {
    fn label(&self, cx: &App) -> SharedString {
        crate::language::messages(cx).home_home().into()
    }

    fn icon(&self, _: &App) -> Icon {
        Icon::Home
    }

    fn permanent(&self) -> bool {
        true
    }

    /// Home's sidebar is the window's chrome, so its tab is too.
    fn surface(&self) -> Surface {
        Surface::Chrome
    }

    fn parts(&self, _: &App) -> Vec<Part> {
        vec![
            Part::Within(self.sidebar.clone()),
            Part::Within(self.panel.clone()),
        ]
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let page = self.view(self.page, window, cx);
        div()
            .id("home")
            .track_focus(&self.focus)
            .flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .id("sidebar")
                    .track_focus(&self.sidebar)
                    .flex()
                    .flex_col()
                    .flex_none()
                    .justify_between()
                    .w(size::SIDEBAR)
                    .h_full()
                    .p(space::S2)
                    .child(
                        div()
                            .id("sidebar-pages")
                            .overflow_y_scroll()
                            .child(self.navigation(cx)),
                    )
                    .child(self.this_computer(cx)),
            )
            .child(
                div()
                    .id("panel")
                    .track_focus(&self.panel)
                    .role(gpui_kit::Role::Main)
                    .flex_1()
                    .min_w_0()
                    .mt(space::S2)
                    .mr(space::S2)
                    .mb(space::S2)
                    .rounded(theme.radius.lg)
                    .overflow_hidden()
                    .bg(colors.panel)
                    .shadow(theme.hairline())
                    .child(page),
            )
    }
}
