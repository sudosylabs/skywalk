// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The titlebar's search, as VS Code's command center is: one field that finds a paired
//! computer to connect to, a settings page or setting, or a command such as pairing, and runs
//! what is chosen.
//!
//! Closed, it is a button in the titlebar; [`QuickOpen::open`] (the button, or the search
//! shortcut) puts a field in its place with the results below it. Every word typed must start
//! a word of a result's name or of what it belongs to. The arrow keys move through the results,
//! Return runs the highlighted one, and Escape, or a click elsewhere, closes it.

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, WeakEntity, Window, accesskit::Role, base::Button, deferred, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    computers::{Device, Devices},
    diagnostics,
    engine::Engine,
    home::{
        self,
        pages::{Group, PAGES, PageId},
        settings,
    },
    icons::Icon,
    pairing::Pairing,
    platform::Platform,
    theme::{Theme, inset_ring, size, space, text},
    ui::{FieldEvent, TextField},
    workbench::{remote, tabs::TabService},
};

/// The height results scroll in.
const RESULTS_HEIGHT: gpui_kit::Pixels = px(420.);

/// What a result does when it is chosen.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// Connect to a paired computer: its remote desktop tab.
    Computer(Device),
    /// A page of Home.
    Page(PageId),
    Command(Command),
}

impl Target {
    /// Whether both choose the same thing, a computer by its id whatever its presence.
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Computer(one), Self::Computer(other)) => one.id == other.id,
            (one, other) => one == other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    PairComputer,
    OpenInvitation,
    ExportDiagnostics,
    OpenLogsFolder,
}

impl Command {
    const ALL: [Self; 4] = [
        Self::PairComputer,
        Self::OpenInvitation,
        Self::ExportDiagnostics,
        Self::OpenLogsFolder,
    ];

    fn keywords(self, words: &crate::language::Messages) -> SharedString {
        match self {
            Self::PairComputer | Self::OpenInvitation => words.pair_search_keywords().into(),
            Self::ExportDiagnostics | Self::OpenLogsFolder => "".into(),
        }
    }

    fn label(self, words: &crate::language::Messages) -> SharedString {
        match self {
            Self::PairComputer => words.pair_search_start().into(),
            Self::OpenInvitation => words.pair_open().into(),
            Self::ExportDiagnostics => words.search_export().into(),
            Self::OpenLogsFolder => words.search_logs().into(),
        }
    }
}

/// One result.
#[derive(Clone, Debug, PartialEq)]
struct Pick {
    label: SharedString,
    /// What the result belongs to or does, quieter beside it.
    detail: SharedString,
    /// Words that find it besides its label.
    keywords: SharedString,
    target: Target,
}

pub struct QuickOpen {
    tabs: WeakEntity<TabService>,
    field: Entity<TextField>,
    /// The results for what is typed, while open.
    open: Option<Vec<Pick>>,
    highlighted: usize,
    /// Keeps the highlighted result in view.
    scroll: ScrollHandle,
    button: FocusHandle,
    _field: Subscription,
    /// Finds the results again when the paired computers change while it is open.
    _engine: Subscription,
}

impl QuickOpen {
    pub fn new(tabs: WeakEntity<TabService>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(
                crate::language::messages(cx).search_search_or_connect(),
                window,
                cx,
            )
            .with_width(size::SEARCH);
            field.set_placeholder(
                crate::language::messages(cx).search_placeholder(),
                window,
                cx,
            );
            field
        });
        let subscription = cx.subscribe(&field, |this, _, event: &FieldEvent, cx| {
            if let FieldEvent::Edited = event {
                this.search(cx);
            }
        });
        let engine = cx.observe(&Engine::global(cx), |this, _, cx| {
            let Some(picks) = &this.open else {
                return;
            };
            // The highlight stays on what it was on, if that is still found.
            let highlighted = picks.get(this.highlighted).map(|pick| pick.target.clone());
            this.search(cx);
            if let Some(index) = highlighted.and_then(|target| {
                this.open
                    .as_ref()?
                    .iter()
                    .position(|pick| pick.target.is(&target))
            }) {
                this.highlighted = index;
            }
        });
        Self {
            tabs,
            field,
            open: None,
            highlighted: 0,
            scroll: ScrollHandle::new(),
            button: cx.focus_handle(),
            _field: subscription,
            _engine: engine,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Shows the field with `query` in it, and its results below it: with nothing typed,
    /// every computer, page and command.
    pub fn open(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let query = SharedString::from(query.to_owned());
        self.field
            .update(cx, |field, cx| field.replace(query, window, cx));
        self.open = Some(Vec::new());
        self.search(cx);
        self.field.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            self.button.focus(window, cx);
            cx.notify();
        }
    }

    /// Finds the results for what is typed.
    fn search(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        let query = self.field.read(cx).text(cx).to_string();
        self.open = Some(picks(&query, cx));
        self.highlighted = 0;
        cx.notify();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pick) = self.open.as_ref().and_then(|picks| picks.get(index)) else {
            return;
        };
        let target = pick.target.clone();
        self.close(window, cx);
        let tabs = self.tabs.clone();
        window.defer(cx, move |window, cx| run(target, &tabs, window, cx));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.open.as_ref().map_or(0, Vec::len);
        match event.keystroke.key.as_str() {
            "down" if count > 0 => self.highlighted = (self.highlighted + 1).min(count - 1),
            "up" => self.highlighted = self.highlighted.saturating_sub(1),
            "enter" => self.choose(self.highlighted, window, cx),
            "escape" => self.close(window, cx),
            _ => return,
        }
        self.scroll.scroll_to_item(self.highlighted);
        cx.stop_propagation();
        cx.notify();
    }

    /// The closed field: a button that opens it.
    fn button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let focused = theme.focus_ring(colors.window);
        Button::new("search")
            .track_focus(&self.button)
            .accessibility_label(crate::language::messages(cx).search_search_or_connect())
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation()
            })
            .on_click(cx.listener(|this, _, window, cx| this.open("", window, cx)))
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2)
            .w(size::SEARCH)
            .h(size::CONTROL)
            .px(space::S2H)
            .rounded(theme.radius.md)
            .bg(colors.field)
            .shadow(vec![inset_ring(colors.line_strong, px(1.))])
            .focus_visible(move |style| style.shadow(focused))
            .text_size(text::CONTROL)
            .text_color(colors.text_faint)
            .child(Icon::Search.render(size::ICON_TAB, colors.text_faint))
            .child(
                div()
                    .flex_1()
                    .child(crate::language::messages(cx).search_search_or_connect()),
            )
            .child(shortcut())
    }

    fn results(&self, picks: &[Pick], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let rows: Vec<_> = picks
            .iter()
            .enumerate()
            .map(|(index, pick)| {
                let highlighted = index == self.highlighted;
                let (background, foreground, quiet) = match (highlighted, high_contrast) {
                    (true, true) => (colors.ink, colors.on_ink, colors.on_ink),
                    (true, false) => (colors.hover, colors.text, colors.text_muted),
                    (false, _) => (
                        gpui_kit::transparent_black(),
                        colors.text,
                        colors.text_muted,
                    ),
                };
                div()
                    .id(index)
                    .role(Role::ListBoxOption)
                    .aria_label(pick.label.clone())
                    .when(highlighted, |row| row.aria_active_descendant())
                    .flex()
                    .items_center()
                    .gap(space::S3)
                    .h(px(30.))
                    .px(space::S2)
                    .rounded(theme.radius.sm)
                    .bg(background)
                    .text_color(foreground)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(pick.label.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_size(text::SMALL)
                            .text_color(quiet)
                            .child(pick.detail.clone()),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.highlighted != index {
                            this.highlighted = index;
                            cx.notify();
                        }
                    }))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.choose(index, window, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .id("search-results")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .max_h(RESULTS_HEIGHT)
            .role(Role::ListBox)
            .aria_label(crate::language::messages(cx).search_results())
            .mt(space::S1)
            .w(px(360.))
            .p(space::S1)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::BODY)
            .when(rows.is_empty(), |list| {
                list.child(
                    div()
                        .px(space::S2)
                        .py(space::S2)
                        .text_color(colors.text_muted)
                        .child(crate::language::messages(cx).search_nothing_matches()),
                )
            })
            .children(rows)
    }
}

impl Render for QuickOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(picks) = self.open.clone() else {
            return div().child(self.button(cx)).into_any_element();
        };
        let results = self.results(&picks, cx);
        div()
            .id("search-open")
            .relative()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation()
            })
            .capture_key_down(cx.listener(Self::key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(self.field.clone())
            .child(
                deferred(div().absolute().top(size::CONTROL).right_0().child(results))
                    .with_priority(1),
            )
            .into_any_element()
    }
}

/// The search shortcut, as the button shows it.
fn shortcut() -> &'static str {
    match Platform::CURRENT {
        Platform::MacOs => "⌘K",
        Platform::Windows | Platform::Linux => "Ctrl+K",
    }
}

/// The results for `query`: computers, then commands, then pages and settings. With nothing
/// typed, every computer, page and command; settings show once something is. A result is
/// found by its label, and a computer or pairing command also by "connect".
fn picks(query: &str, cx: &App) -> Vec<Pick> {
    let messages = crate::language::messages(cx);
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let matches = |pick: &Pick| {
        let haystack = format!("{} {}", pick.label, pick.keywords).to_lowercase();
        words.iter().all(|word| {
            haystack
                .split(|c: char| !c.is_alphanumeric())
                .any(|part| part.starts_with(word.as_str()))
        })
    };
    let mut all = Vec::new();
    if let Devices::Ready(devices) = Engine::global(cx).read(cx).devices() {
        all.extend(devices.iter().map(|device| Pick {
            label: device.name.clone(),
            detail: messages.search_connect().into(),
            keywords: messages.search_device_keywords().into(),
            target: Target::Computer(device.clone()),
        }));
    }
    all.extend(Command::ALL.into_iter().map(|command| Pick {
        label: command.label(messages),
        detail: messages.search_command().into(),
        keywords: command.keywords(messages),
        target: Target::Command(command),
    }));
    for page in PAGES {
        let detail = match page.group {
            Group::Main => messages.search_home(),
            Group::Settings => messages.search_settings(),
        };
        all.push(Pick {
            label: (page.title)(messages).into(),
            detail: detail.into(),
            keywords: "".into(),
            target: Target::Page(page.id),
        });
    }
    if !words.is_empty() {
        for page in PAGES {
            let Some(definition) = settings::page(page.id) else {
                continue;
            };
            let title: SharedString = (page.title)(messages).into();
            all.extend(
                definition
                    .sections
                    .iter()
                    .flat_map(|section| &section.rows)
                    .map(|row| Pick {
                        label: (row.title)(messages).into(),
                        detail: title.clone(),
                        keywords: "".into(),
                        target: Target::Page(page.id),
                    }),
            );
        }
    }
    let mut picks: Vec<Pick> = Vec::new();
    for pick in all.into_iter().filter(matches) {
        // A row in two sections of a page, such as Power's, is one result.
        let repeated = picks
            .iter()
            .any(|kept| kept.label == pick.label && kept.target == pick.target);
        if !repeated {
            picks.push(pick);
        }
    }
    picks
}

/// Does what `target` names.
fn run(target: Target, tabs: &WeakEntity<TabService>, window: &mut Window, cx: &mut App) {
    match target {
        Target::Computer(device) => {
            if let Some(tabs) = tabs.upgrade() {
                remote::show(&tabs, device, window, cx);
            }
        }
        Target::Page(page) => {
            if let Some(tabs) = tabs.upgrade() {
                home::show_page(&tabs, page, window, cx);
            }
        }
        Target::Command(Command::PairComputer) => {
            Pairing::global(cx).update(cx, |pairing, cx| pairing.show(cx));
        }
        Target::Command(Command::OpenInvitation) => {
            Pairing::global(cx).update(cx, |pairing, cx| pairing.choose_invitation(cx));
        }
        Target::Command(Command::ExportDiagnostics) => diagnostics::export(window, cx),
        Target::Command(Command::OpenLogsFolder) => diagnostics::open_logs_folder(window, cx),
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        computers::Sample,
        theme::Scheme,
        workbench::{Workbench, remote::RemoteTab},
    };

    fn workbench(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let pairing = cx.new(Pairing::new);
            Pairing::set_global(pairing, cx);
        });
        cx.add_window_view(|window, cx| Workbench::new(PageId::Devices, window, cx))
    }

    #[gpui::test]
    fn every_word_typed_starts_a_word_of_what_it_finds(cx: &mut TestAppContext) {
        let (_, cx) = workbench(cx);
        let labels = |query: &str, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                picks(query, cx)
                    .into_iter()
                    .map(|pick| pick.label.to_string())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(labels("stud", cx), ["Studio Mac"]);
        assert_eq!(labels("idle sess", cx), ["End idle sessions after"]);
        assert_eq!(
            labels("terminal", cx),
            ["Terminal", "Terminal", "Terminals at once"],
            "the page, the sharing switch and the limit; not each row of the page"
        );
        assert_eq!(
            labels("connect", cx).len(),
            8,
            "the four computers, Connection, accepting connections and pairing's two commands"
        );
        assert!(
            labels("tudio", cx).is_empty(),
            "words match from their start"
        );
    }

    #[gpui::test]
    fn a_translated_search_keyword_opens_pairing_with_enter(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench(cx);
        cx.update(|window, cx| {
            cx.set_global(crate::language::polish_fixture());
            workbench.update(cx, |workbench, cx| workbench.search("połącz", window, cx));
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(cx.update(|_, cx| Pairing::global(cx).read(cx).is_shown()));
    }

    #[gpui::test]
    fn searching_a_translated_page_title_finds_the_same_settings_page(cx: &mut TestAppContext) {
        let (_, cx) = workbench(cx);
        cx.update(|_, cx| {
            cx.set_global(crate::language::polish_fixture());
            let found = picks("ogól", cx);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].label.as_ref(), "Ogólne");
            assert_eq!(found[0].target, Target::Page(PageId::General));
        });
    }

    #[gpui::test]
    fn return_connects_to_the_computer_found(cx: &mut TestAppContext) {
        let (workbench, cx) = workbench(cx);
        cx.update(|window, cx| {
            workbench.update(cx, |workbench, cx| workbench.search("build", window, cx))
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let remote = cx.update(|_, cx| {
            let tabs = workbench.read(cx).tabs().read(cx);
            tabs.active()
                .and_then(|tab| tab.view().downcast::<RemoteTab>().ok())
                .map(|remote| remote.read(cx).device_id().to_string())
        });
        assert_eq!(remote.as_deref(), Some("build-box"));
    }
}
