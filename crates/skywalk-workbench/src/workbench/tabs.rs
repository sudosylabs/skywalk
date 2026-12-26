// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The tab service: which views are open in the window's titlebar, which one is shown, and
//! what happens when one closes. It keeps the contract of the Electron workbench's
//! `ITabService` (`src/workbench/services/tabs/tabService.ts`):
//!
//! - A tab owns its view or session. Selecting another tab never disposes it; closing does.
//! - Permanent tabs (Home) stay first and cannot be closed or moved.
//! - Opening a view that is already open selects it.
//! - Closing asks the view first ([`TabItem::can_close`]); a second close while the first is
//!   asking joins it. The tab to the left is selected next, and takes keyboard focus, so focus
//!   never stays on a tab that is gone.
//! - A view names its parts ([`TabItem::parts`]): the areas F6 moves between after the
//!   titlebar.

use std::collections::HashSet;

use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable,
    Render, SharedString, Task, Window,
};

use crate::{
    icons::Icon,
    theme::{Scheme, Theme},
    ui::Tone,
};

/// An area of the window that F6 and Shift+F6 move the keyboard between, as VS Code's parts.
#[derive(Clone)]
pub enum Part {
    /// An area that takes the keyboard itself, as a remote desktop's picture does.
    Itself(FocusHandle),
    /// An area whose first control takes the keyboard, as a sidebar or a page.
    Within(FocusHandle),
}

impl Part {
    fn handle(&self) -> &FocusHandle {
        match self {
            Self::Itself(handle) | Self::Within(handle) => handle,
        }
    }

    /// Whether the keyboard is in this part.
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.handle().contains_focused(window, cx)
    }

    /// Puts the keyboard in this part: on the part itself, or on its first control. A part
    /// with no control keeps the keyboard on its own area.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = match self {
            Self::Itself(handle) => return handle.focus(window, cx),
            Self::Within(handle) => handle,
        };
        handle.focus(window, cx);
        window.focus_next(cx);
        if !handle.contains_focused(window, cx) {
            handle.focus(window, cx);
        }
    }
}

/// The surface a tab's view meets the titlebar with. The active tab is cut from it, so it
/// takes its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    /// The window's chrome, which shows the window's material where there is one: Home,
    /// whose sidebar is chrome.
    Chrome,
    /// The window's own opaque colour: Files.
    #[default]
    Window,
    /// A remote desktop's page: the stage it shows the picture on, which is dark in every
    /// scheme. In the light scheme the tab takes the page's light colour instead, so it reads
    /// as a light tab over the dark picture rather than a dark notch in a light titlebar.
    Stage,
}

impl Surface {
    pub fn color(self, theme: &Theme) -> gpui_kit::Hsla {
        match (self, theme.scheme) {
            // The workbench paints the chrome under everything, so a tab joined to it draws
            // nothing of its own and the material is never tinted twice.
            (Self::Chrome, _) => gpui_kit::hsla(0., 0., 0., 0.),
            (Self::Window, _) => theme.colors.window,
            (Self::Stage, Scheme::Light) => theme.colors.panel,
            (Self::Stage, Scheme::Dark | Scheme::HighContrast) => theme.colors.stage,
        }
    }
}

/// A view that can be shown in a tab.
pub trait TabItem: Render + Focusable {
    fn label(&self, cx: &App) -> SharedString;

    fn icon(&self, cx: &App) -> Icon;

    /// What the tab shows of its subject, such as Files for a computer's Files tab. The strip
    /// writes it after the label when another tab has the same label, and the tab's spoken name
    /// always includes it.
    fn detail(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    /// Permanent tabs stay first and cannot be closed or moved.
    fn permanent(&self) -> bool {
        false
    }

    /// The presence of the computer the tab shows, drawn as a dot beside its label.
    fn presence(&self, _cx: &App) -> Option<Tone> {
        None
    }

    /// The surface the view meets the titlebar with.
    fn surface(&self) -> Surface {
        Surface::Window
    }

    /// Whether the tab may close now. A view with work to keep can ask its person first.
    fn can_close(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Task<bool> {
        Task::ready(true)
    }

    /// The view's parts, in order. By default the view is one part.
    fn parts(&self, cx: &App) -> Vec<Part> {
        vec![Part::Within(self.focus_handle(cx))]
    }
}

/// A type-erased open tab, as the service and the titlebar hold it.
pub trait TabHandle: 'static {
    fn id(&self) -> EntityId;
    fn label(&self, cx: &App) -> SharedString;
    fn icon(&self, cx: &App) -> Icon;
    fn detail(&self, cx: &App) -> Option<SharedString>;
    fn permanent(&self, cx: &App) -> bool;
    fn presence(&self, cx: &App) -> Option<Tone>;
    fn surface(&self, cx: &App) -> Surface;
    fn view(&self) -> AnyView;
    fn focus(&self, window: &mut Window, cx: &mut App);
    /// Whether keyboard focus is in the tab's view.
    fn contains_focus(&self, window: &Window, cx: &App) -> bool;
    fn can_close(&self, window: &mut Window, cx: &mut App) -> Task<bool>;
    fn parts(&self, cx: &App) -> Vec<Part>;
}

impl<T: TabItem> TabHandle for Entity<T> {
    fn id(&self) -> EntityId {
        self.entity_id()
    }

    fn label(&self, cx: &App) -> SharedString {
        self.read(cx).label(cx)
    }

    fn icon(&self, cx: &App) -> Icon {
        self.read(cx).icon(cx)
    }

    fn detail(&self, cx: &App) -> Option<SharedString> {
        self.read(cx).detail(cx)
    }

    fn permanent(&self, cx: &App) -> bool {
        self.read(cx).permanent()
    }

    fn presence(&self, cx: &App) -> Option<Tone> {
        self.read(cx).presence(cx)
    }

    fn surface(&self, cx: &App) -> Surface {
        self.read(cx).surface()
    }

    fn view(&self) -> AnyView {
        self.clone().into()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.read(cx).focus_handle(cx).contains_focused(window, cx)
    }

    fn can_close(&self, window: &mut Window, cx: &mut App) -> Task<bool> {
        self.update(cx, |item, cx| item.can_close(window, cx))
    }

    fn parts(&self, cx: &App) -> Vec<Part> {
        self.read(cx).parts(cx)
    }
}

/// The open tabs changed: one opened, closed, moved or was selected.
pub struct TabsChanged;

pub struct TabService {
    tabs: Vec<Box<dyn TabHandle>>,
    active: Option<EntityId>,
    closing: HashSet<EntityId>,
}

impl EventEmitter<TabsChanged> for TabService {}

impl TabService {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            closing: HashSet::new(),
        }
    }

    pub fn tabs(&self) -> &[Box<dyn TabHandle>] {
        &self.tabs
    }

    pub fn active(&self) -> Option<&dyn TabHandle> {
        let active = self.active?;
        self.tabs
            .iter()
            .find(|tab| tab.id() == active)
            .map(|tab| tab.as_ref())
    }

    pub fn is_active(&self, id: EntityId) -> bool {
        self.active == Some(id)
    }

    /// Opens `tab`, or selects it when it is already open, and gives it focus.
    pub fn open(&mut self, tab: Box<dyn TabHandle>, window: &mut Window, cx: &mut Context<Self>) {
        let id = tab.id();
        if !self.tabs.iter().any(|open| open.id() == id) {
            let index = match tab.permanent(cx) {
                true => self
                    .tabs
                    .iter()
                    .take_while(|open| open.permanent(cx))
                    .count(),
                false => self.tabs.len(),
            };
            self.tabs.insert(index, tab);
        }
        self.select(id, window, cx);
    }

    pub fn select(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id() == id) else {
            return;
        };
        tab.focus(window, cx);
        if self.active != Some(id) {
            self.active = Some(id);
            cx.emit(TabsChanged);
            cx.notify();
        }
    }

    /// Moves a closable tab to `index`, after the permanent ones.
    pub fn move_tab(&mut self, id: EntityId, index: usize, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        let permanent = self.tabs.iter().take_while(|tab| tab.permanent(cx)).count();
        if from < permanent {
            return;
        }
        let tab = self.tabs.remove(from);
        let to = index.clamp(permanent, self.tabs.len());
        self.tabs.insert(to, tab);
        cx.emit(TabsChanged);
        cx.notify();
    }

    /// Closes a tab once its view agrees. Permanent tabs never close.
    pub fn close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id() == id) else {
            return;
        };
        if tab.permanent(cx) || !self.closing.insert(id) {
            return;
        }
        let allowed = tab.can_close(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let allowed = allowed.await;
            this.update_in(cx, |this, window, cx| {
                this.closing.remove(&id);
                if allowed {
                    this.remove(id, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn remove(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        self.tabs.remove(index);
        if self.active == Some(id) {
            self.active = None;
            if let Some(next) = self.tabs.get(index.saturating_sub(1)).map(|tab| tab.id()) {
                self.select(next, window, cx);
            }
        }
        cx.emit(TabsChanged);
        cx.notify();
    }
}

impl Default for TabService {
    fn default() -> Self {
        Self::new()
    }
}

/// Opens `item` in `tabs` as a new tab.
pub fn open<T: TabItem>(
    tabs: &Entity<TabService>,
    item: Entity<T>,
    window: &mut Window,
    cx: &mut App,
) {
    tabs.update(cx, |tabs, cx| tabs.open(Box::new(item), window, cx));
}

/// Builds a tab's view and opens it.
pub fn open_new<T: TabItem>(
    tabs: &Entity<TabService>,
    window: &mut Window,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<T>) -> T,
) -> Entity<T> {
    let item = cx.new(|cx| build(window, cx));
    open(tabs, item.clone(), window, cx);
    item
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Render, TestAppContext, VisualTestContext, div};

    use super::*;

    struct Item {
        label: &'static str,
        permanent: bool,
        closes: bool,
        focus: gpui_kit::FocusHandle,
    }

    impl Focusable for Item {
        fn focus_handle(&self, _: &App) -> gpui_kit::FocusHandle {
            self.focus.clone()
        }
    }

    impl Render for Item {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
            div()
        }
    }

    impl TabItem for Item {
        fn label(&self, _: &App) -> SharedString {
            self.label.into()
        }

        fn icon(&self, _: &App) -> Icon {
            Icon::RemoteDesktop
        }

        fn permanent(&self) -> bool {
            self.permanent
        }

        fn can_close(&mut self, _: &mut Window, _: &mut Context<Self>) -> Task<bool> {
            Task::ready(self.closes)
        }
    }

    struct Root;

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
            div()
        }
    }

    /// The strip as a person reads it: labels in order, the selected one starred, and which one
    /// has keyboard focus.
    fn strip(tabs: &Entity<TabService>, cx: &mut VisualTestContext) -> String {
        cx.update(|window, cx| {
            let service = tabs.read(cx);
            let mut line: Vec<String> = service
                .tabs()
                .iter()
                .map(|tab| {
                    let star = if service.is_active(tab.id()) { "*" } else { "" };
                    format!("{star}{}", tab.label(cx))
                })
                .collect();
            let focused = service
                .tabs()
                .iter()
                .find(|tab| tab.contains_focus(window, cx))
                .map(|tab| tab.label(cx).to_string())
                .unwrap_or_else(|| "nothing".into());
            line.push(format!("(focus: {focused})"));
            line.join(" ")
        })
    }

    fn item(
        label: &'static str,
        permanent: bool,
        closes: bool,
        cx: &mut VisualTestContext,
    ) -> Entity<Item> {
        cx.update(|_, cx| {
            cx.new(|cx| Item {
                label,
                permanent,
                closes,
                focus: cx.focus_handle(),
            })
        })
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<TabService>, &mut VisualTestContext) {
        let (_, cx) = cx.add_window_view(|_, _| Root);
        let tabs = cx.update(|_, cx| cx.new(|_| TabService::new()));
        (tabs, cx)
    }

    #[gpui::test]
    fn closing_selects_the_tab_to_the_left_and_focuses_it(cx: &mut TestAppContext) {
        let (tabs, cx) = setup(cx);
        let home = item("Home", true, true, cx);
        let studio = item("Studio Mac", false, true, cx);
        let build = item("Build box", false, true, cx);
        let mut story = Vec::new();
        cx.update(|window, cx| {
            open(&tabs, home.clone(), window, cx);
            open(&tabs, studio.clone(), window, cx);
            open(&tabs, build.clone(), window, cx);
        });
        story.push(strip(&tabs, cx));
        cx.update(|window, cx| {
            tabs.update(cx, |tabs, cx| tabs.close(build.entity_id(), window, cx))
        });
        cx.run_until_parked();
        story.push(strip(&tabs, cx));
        cx.update(|window, cx| {
            tabs.update(cx, |tabs, cx| tabs.close(home.entity_id(), window, cx))
        });
        cx.run_until_parked();
        story.push(strip(&tabs, cx));
        assert_eq!(
            story,
            [
                "Home Studio Mac *Build box (focus: Build box)",
                "Home *Studio Mac (focus: Studio Mac)",
                "Home *Studio Mac (focus: Studio Mac)",
            ]
        );
    }

    #[gpui::test]
    fn opening_an_open_view_selects_it_and_a_refusal_keeps_the_tab(cx: &mut TestAppContext) {
        let (tabs, cx) = setup(cx);
        let home = item("Home", true, true, cx);
        let files = item("Files", false, false, cx);
        let mut story = Vec::new();
        cx.update(|window, cx| {
            open(&tabs, files.clone(), window, cx);
            open(&tabs, home.clone(), window, cx);
        });
        story.push(strip(&tabs, cx));
        cx.update(|window, cx| open(&tabs, files.clone(), window, cx));
        story.push(strip(&tabs, cx));
        cx.update(|window, cx| {
            tabs.update(cx, |tabs, cx| tabs.close(files.entity_id(), window, cx))
        });
        cx.run_until_parked();
        story.push(strip(&tabs, cx));
        assert_eq!(
            story,
            [
                "*Home Files (focus: Home)",
                "Home *Files (focus: Files)",
                "Home *Files (focus: Files)"
            ]
        );
    }
}
