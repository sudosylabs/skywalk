// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A button that opens a menu of commands and choices below it. The owner describes the
//! entries each time the menu opens, so they always show the current state; a chosen entry
//! closes the menu and runs once the menu is out of the way. The arrow keys move between the
//! entries that can be chosen, Return or Space chooses, and Escape closes and puts focus back
//! on the button.

use std::rc::Rc;

use gpui_kit::{
    App, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Window,
    accesskit::{Role, Toggled},
    anchored,
    base::{A11yDisabledExt, Button},
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    icons::Icon,
    theme::{Theme, size, space, text},
};

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Entries = Rc<dyn Fn(&App) -> Vec<MenuEntry>>;
type Label = Rc<dyn Fn(&App) -> SharedString>;

/// One line of a menu.
pub enum MenuEntry {
    /// A heading over the entries after it.
    Heading(SharedString),
    Separator,
    Item(MenuItem),
}

/// A command, or a choice that shows a check when it is the current one.
pub struct MenuItem {
    label: SharedString,
    detail: Option<SharedString>,
    checked: Option<bool>,
    disabled: bool,
    danger: bool,
    run: Run,
}

impl MenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            detail: None,
            checked: None,
            disabled: false,
            danger: false,
            run: Rc::new(run),
        }
    }

    /// A choice, checked when it is the current one.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Words after the label, quieter, such as a display's size.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A command that ends something, drawn in the danger colour.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn into_entry(self) -> MenuEntry {
        MenuEntry::Item(self)
    }

    /// The entry as a person reads it: its label, and `✓` after a checked choice.
    #[cfg(test)]
    pub fn seen(&self) -> String {
        match self.checked {
            Some(true) => format!("{} ✓", self.label),
            _ => self.label.to_string(),
        }
    }

    /// Chooses the entry, as a click does.
    #[cfg(test)]
    pub fn choose(&self, window: &mut Window, cx: &mut App) {
        (self.run)(window, cx);
    }
}

/// What the button shows.
pub enum Trigger {
    /// Words, which can change, with a chevron after them.
    Text(Label),
    /// An icon alone; the menu's label names it.
    Icon(Icon),
    /// No button: the menu opens where it is asked to ([`Menu::open_at`]), as a context menu
    /// does, and gives focus back to what had it.
    Context,
}

pub struct Menu {
    id: SharedString,
    label: SharedString,
    trigger: Trigger,
    entries: Entries,
    open: Option<Vec<MenuEntry>>,
    highlighted: Option<usize>,
    button: FocusHandle,
    list: FocusHandle,
    /// Where a context menu opened, and what had focus before it.
    at: Option<gpui_kit::Point<gpui_kit::Pixels>>,
    return_focus: Option<FocusHandle>,
}

impl Menu {
    /// `label` names the menu for screen readers, and is its tooltip when it shows an icon.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        trigger: Trigger,
        entries: impl Fn(&App) -> Vec<MenuEntry> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            trigger,
            entries: Rc::new(entries),
            open: None,
            highlighted: None,
            button: cx.focus_handle(),
            list: cx.focus_handle(),
            at: None,
            return_focus: None,
        }
    }

    /// Opens a context menu at `position` in the window, with the first entry highlighted
    /// when a key opened it.
    pub fn open_at(
        &mut self,
        position: gpui_kit::Point<gpui_kit::Pixels>,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.return_focus = window.focused(cx);
        self.at = Some(position);
        self.open = Some((self.entries)(cx));
        self.highlighted = None;
        if by_key {
            self.move_highlight(1, cx);
        }
        self.list.focus(window, cx);
        cx.notify();
    }

    /// Puts the keyboard on the menu's button.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.button.focus(window, cx);
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.close(window, cx);
            return;
        }
        let entries = (self.entries)(cx);
        self.highlighted = None;
        self.open = Some(entries);
        self.list.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            match (&self.trigger, self.return_focus.take()) {
                (Trigger::Context, Some(focus)) => focus.focus(window, cx),
                (Trigger::Context, None) => {}
                _ => self.button.focus(window, cx),
            }
            cx.notify();
        }
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let run = match self.open.as_ref().and_then(|entries| entries.get(index)) {
            Some(MenuEntry::Item(item)) if !item.disabled => item.run.clone(),
            _ => return,
        };
        self.close(window, cx);
        window.defer(cx, move |window, cx| run(window, cx));
    }

    fn move_highlight(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(entries) = &self.open else {
            return;
        };
        let choosable: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry, MenuEntry::Item(item) if !item.disabled))
            .map(|(index, _)| index)
            .collect();
        if choosable.is_empty() {
            return;
        }
        let at = self
            .highlighted
            .and_then(|current| choosable.iter().position(|index| *index == current));
        let next = match (at, step > 0) {
            (None, true) => 0,
            (None, false) => choosable.len() - 1,
            (Some(at), true) => (at + 1).min(choosable.len() - 1),
            (Some(at), false) => at.saturating_sub(1),
        };
        self.highlighted = Some(choosable[next]);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => self.move_highlight(1, cx),
            "up" => self.move_highlight(-1, cx),
            "enter" | "space" => {
                if let Some(index) = self.highlighted {
                    self.choose(index, window, cx);
                }
            }
            "escape" => self.close(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let entries = self.open.as_deref().unwrap_or_default();
        let rows = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                MenuEntry::Heading(heading) => div()
                    .id(index)
                    .px(space::S2)
                    .pt(space::S2)
                    .pb(space::S1)
                    .text_size(text::LABEL)
                    .text_color(colors.text_muted)
                    .child(heading.clone())
                    .into_any_element(),
                MenuEntry::Separator => div()
                    .id(index)
                    .my(space::S1)
                    .h(px(1.))
                    .bg(colors.line)
                    .into_any_element(),
                MenuEntry::Item(item) => {
                    let highlighted = self.highlighted == Some(index);
                    let foreground = match (item.disabled, item.danger) {
                        (true, _) => colors.disabled,
                        (false, true) => colors.danger,
                        (false, false) => colors.text,
                    };
                    let (background, foreground) = match (highlighted, high_contrast) {
                        (true, true) => (colors.ink, colors.on_ink),
                        (true, false) => (colors.hover, foreground),
                        (false, _) => (gpui_kit::transparent_black(), foreground),
                    };
                    let role = match item.checked {
                        Some(_) => Role::MenuItemCheckBox,
                        None => Role::MenuItem,
                    };
                    let row = div()
                        .id(index)
                        .role(role)
                        .aria_label(item.label.clone())
                        .when_some(item.checked, |row, checked| {
                            row.aria_toggled(match checked {
                                true => Toggled::True,
                                false => Toggled::False,
                            })
                        })
                        .when(highlighted, |row| row.aria_active_descendant())
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .h(px(28.))
                        .pl(space::S1H)
                        .pr(space::S3)
                        .rounded(theme.radius.sm)
                        .bg(background)
                        .text_color(foreground)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .justify_center()
                                .w(size::ICON_TAB)
                                .when(item.checked == Some(true), |mark| {
                                    mark.child(Icon::Check.render(size::ICON_TAB, foreground))
                                }),
                        )
                        .child(div().flex_1().whitespace_nowrap().child(item.label.clone()))
                        .when_some(item.detail.clone(), |row, detail| {
                            row.child(
                                div()
                                    .pl(space::S3)
                                    .whitespace_nowrap()
                                    .text_color(colors.text_muted)
                                    .child(detail),
                            )
                        })
                        .when(!item.disabled, |row| {
                            row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered && this.highlighted != Some(index) {
                                    this.highlighted = Some(index);
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(
                                move |this, _, window, cx| this.choose(index, window, cx),
                            ))
                        });
                    match item.disabled {
                        true => row.a11y_disabled(true).into_any_element(),
                        false => row.into_any_element(),
                    }
                }
            });
        div()
            .id("menu")
            .track_focus(&self.list)
            .role(Role::Menu)
            .aria_label(self.label.clone())
            .mt(space::S1)
            .min_w(px(200.))
            .p(space::S1)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::BODY)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .children(rows.collect::<Vec<_>>())
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let focused = theme.focus_ring(colors.overlay);
        let open = self.open.is_some();
        let button = Button::new(SharedString::from(format!("{}-button", self.id)))
            .track_focus(&self.button)
            .accessibility_label(self.label.clone())
            .aria_expanded(open)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S1)
            .h(size::CONTROL)
            .rounded(theme.radius.md)
            .text_size(text::CONTROL)
            .text_color(colors.text)
            .when(open, |button| button.bg(colors.hover))
            .hover(|style| style.bg(colors.hover))
            .focus_visible(|style| style.shadow(focused))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)));
        let button = match &self.trigger {
            Trigger::Text(label) => button
                .px(space::S2)
                .child(label(cx))
                .child(Icon::ChevronDown.render(size::ICON_TAB, colors.text_muted)),
            Trigger::Icon(icon) => button
                .justify_center()
                .w(size::CONTROL)
                .child(icon.render(size::ICON_BUTTON_GLYPH, colors.text)),
            Trigger::Context => button,
        };
        let _ = window;
        if let Trigger::Context = self.trigger {
            let at = self.at.unwrap_or_default();
            return div().when(open, |menu| {
                menu.child(
                    deferred(
                        anchored()
                            .position(at)
                            .snap_to_window_with_margin(px(8.))
                            .child(self.list(cx)),
                    )
                    .with_priority(1),
                )
            });
        }
        div().flex().flex_col().child(button).when(open, |menu| {
            menu.child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(8.))
                        .child(self.list(cx)),
                )
                .with_priority(1),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{platform::Platform, theme::Scheme};

    fn menu<'a>(
        cx: &'a mut TestAppContext,
        chosen: Rc<RefCell<Vec<&'static str>>>,
    ) -> (Entity<Menu>, &'a mut VisualTestContext) {
        let (menu, cx) = cx.add_window_view(|_, cx| {
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Menu::new(
                "test",
                "Test",
                Trigger::Icon(Icon::More),
                move |_| {
                    let item = |label: &'static str| {
                        let chosen = chosen.clone();
                        MenuItem::new(label, move |_, _| chosen.borrow_mut().push(label))
                    };
                    vec![
                        MenuEntry::Heading("Typing".into()),
                        item("Characters").checked(true).into_entry(),
                        item("Physical keys").disabled(true).into_entry(),
                        MenuEntry::Separator,
                        item("Disconnect").danger().into_entry(),
                    ]
                },
                cx,
            )
        });
        (menu, cx)
    }

    #[gpui::test]
    fn the_arrows_skip_what_cannot_be_chosen_and_return_chooses_and_closes(
        cx: &mut TestAppContext,
    ) {
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let (menu, cx) = menu(cx, chosen.clone());
        cx.update(|window, cx| menu.update(cx, |menu, cx| menu.toggle(window, cx)));
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        let open = cx.update(|_, cx| menu.read(cx).is_open());
        assert_eq!((chosen.borrow().clone(), open), (vec!["Disconnect"], false));
    }
}
