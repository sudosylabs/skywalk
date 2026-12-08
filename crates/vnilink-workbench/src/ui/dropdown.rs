// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A choice from a list that opens below its button. gpui-base's `Select` supplies the combobox
//! role and the keys that open, confirm and dismiss it; this view draws the button and the list
//! and moves the highlight with the arrow keys.

use gpui_kit::{
    Context, EventEmitter, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window,
    accesskit::Role,
    anchored,
    base::{
        Select,
        actions::{SelectDown, SelectUp},
    },
    deferred, div,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    icons::Icon,
    theme::{Theme, inset_ring, size, space, text},
};

/// A person chose the option at this index.
pub struct DropdownChanged(pub usize);

pub struct Dropdown {
    id: SharedString,
    label: SharedString,
    options: Vec<SharedString>,
    selected: Option<usize>,
    disabled: bool,
    open: bool,
    highlighted: usize,
    button: FocusHandle,
    list: FocusHandle,
}

impl EventEmitter<DropdownChanged> for Dropdown {}

impl Dropdown {
    /// `label` names the choice for screen readers; the row beside it shows the same words.
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = impl Into<SharedString>>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.into_iter().map(Into::into).collect(),
            selected: None,
            disabled: false,
            open: false,
            highlighted: 0,
            button: cx.focus_handle(),
            list: cx.focus_handle(),
        }
    }

    pub fn set_options(
        &mut self,
        options: impl IntoIterator<Item = impl Into<SharedString>>,
        cx: &mut Context<Self>,
    ) {
        self.options = options.into_iter().map(Into::into).collect();
        self.selected = self.selected.filter(|index| *index < self.options.len());
        cx.notify();
    }

    /// Shows `selected` as chosen; `None` shows the button empty.
    pub fn set_selected(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        self.selected = selected.filter(|index| *index < self.options.len());
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled {
            self.open = false;
        }
        cx.notify();
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open && !self.disabled && !self.options.is_empty();
        if self.open {
            self.highlighted = self.selected.unwrap_or(0);
            self.list.focus(window, cx);
        }
        cx.notify();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.button.focus(window, cx);
        if self.selected != Some(index) {
            self.selected = Some(index);
            cx.emit(DropdownChanged(index));
        }
        cx.notify();
    }

    fn move_highlight(&mut self, step: isize, cx: &mut Context<Self>) {
        let last = self.options.len().saturating_sub(1) as isize;
        self.highlighted = (self.highlighted as isize + step).clamp(0, last) as usize;
        cx.notify();
    }
}

impl Render for Dropdown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let radius = theme.radius.md;
        let mut ring = vec![inset_ring(colors.line_strong, px(1.))];
        if self.button.is_focused(window) {
            ring.extend(theme.focus_ring(colors.panel));
        }
        let value = self
            .selected
            .and_then(|index| self.options.get(index))
            .cloned();
        let entity = cx.entity();
        let button = div()
            .id("button")
            .flex()
            .items_center()
            .gap(space::S2)
            .h(size::CONTROL)
            .min_w(px(180.))
            .pl(space::S2H)
            .pr(space::S2)
            .rounded(radius)
            .bg(colors.field)
            .shadow(ring)
            .text_size(text::BODY)
            .text_color(colors.text)
            .when(self.disabled && !high_contrast, |button| {
                button.opacity(0.45)
            })
            .when(self.disabled && high_contrast, |button| {
                button.text_color(colors.disabled)
            })
            .when(!self.disabled, |button| {
                button.hover(|style| style.bg(colors.hover))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .children(value.clone()),
            )
            .child(Icon::ChevronDown.render(size::ICON_TAB, colors.text_muted))
            .when(!self.disabled, |button| {
                button.on_click(
                    cx.listener(|this, _, window, cx| this.set_open(!this.open, window, cx)),
                )
            });
        let list = self.open.then(|| {
            deferred(
                anchored().snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("options")
                        .track_focus(&self.list)
                        .role(Role::ListBox)
                        .aria_label(self.label.clone())
                        .mt(space::S1)
                        .min_w(px(180.))
                        .p(space::S1)
                        .rounded(theme.radius.lg)
                        .bg(colors.overlay)
                        .shadow(theme.float())
                        .text_size(text::BODY)
                        .on_action(
                            cx.listener(|this, _: &SelectUp, _, cx| this.move_highlight(-1, cx)),
                        )
                        .on_action(
                            cx.listener(|this, _: &SelectDown, _, cx| this.move_highlight(1, cx)),
                        )
                        .on_mouse_down_out(
                            cx.listener(|this, _, window, cx| this.set_open(false, window, cx)),
                        )
                        .children(self.options.iter().enumerate().map(|(index, option)| {
                            let highlighted = index == self.highlighted;
                            let chosen = Some(index) == self.selected;
                            let (background, foreground) = match (highlighted, high_contrast) {
                                (true, true) => (colors.ink, colors.on_ink),
                                (true, false) => (colors.hover, colors.text),
                                (false, _) => (gpui_kit::transparent_black(), colors.text),
                            };
                            div()
                                .id(index)
                                .role(Role::ListBoxOption)
                                .aria_label(option.clone())
                                .aria_selected(chosen)
                                .when(highlighted, |option| option.aria_active_descendant())
                                .flex()
                                .items_center()
                                .gap(space::S2)
                                .h(px(28.))
                                .px(space::S2)
                                .rounded(theme.radius.sm)
                                .bg(background)
                                .text_color(foreground)
                                .child(div().flex_1().whitespace_nowrap().child(option.clone()))
                                .when(chosen, |option| {
                                    option.child(Icon::Check.render(size::ICON_TAB, foreground))
                                })
                                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                    if *hovered && this.highlighted != index {
                                        this.highlighted = index;
                                        cx.notify();
                                    }
                                }))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose(index, window, cx)
                                }))
                        })),
                ),
            )
            .with_priority(1)
        });
        Select::new(self.id.clone())
            .open(self.open)
            .disabled(self.disabled)
            .focus_handle(&self.button)
            .content_focus_handle(&self.list)
            .accessibility_label(self.label.clone())
            .when_some(value, |select, value| select.accessibility_value(value))
            .on_open_change({
                let entity = entity.clone();
                move |open, window, cx| {
                    entity.update(cx, |this, cx| this.set_open(open, window, cx));
                }
            })
            .on_confirm(move |window, cx| {
                entity.update(cx, |this, cx| {
                    let index = this.highlighted;
                    this.choose(index, window, cx)
                });
            })
            .flex()
            .flex_col()
            .rounded(radius)
            .child(button)
            .children(list)
    }
}
