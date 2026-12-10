// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A one-line text field, 28 px tall, with an optional unit after it. gpui-base's input owns
//! the editing, selection, IME and the text read by screen readers; this view draws the box.

use gpui_kit::{
    AppContext as _, Context, EventEmitter, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, Subscription, Window,
    accesskit::Role,
    base::input::{Input, InputAccessibility, InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
    px,
};

use crate::theme::{Theme, inset_ring, size, space, text};

/// What happened in a field.
pub enum FieldEvent {
    /// The text changed; it may be incomplete.
    Edited,
    /// Return was pressed, for a field that acts only when asked; `Committed` follows.
    Submitted,
    /// Return was pressed or the field lost focus: the text is what the person meant.
    Committed,
}

pub struct TextField {
    input: gpui_kit::Entity<InputState>,
    unit: Option<SharedString>,
    placeholder: SharedString,
    width: Pixels,
    disabled: bool,
    focused: bool,
    _events: Subscription,
}

impl EventEmitter<FieldEvent> for TextField {}

impl TextField {
    /// `label` names the field for screen readers; the row beside it shows the same words.
    pub fn new(
        label: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = label.into();
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_accessibility(
                InputAccessibility::new(Some(Role::TextInput)).with_label(Some(label)),
            );
            input
        });
        let events = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.emit(FieldEvent::Edited),
            InputEvent::PressEnter { .. } => {
                cx.emit(FieldEvent::Submitted);
                cx.emit(FieldEvent::Committed);
            }
            InputEvent::Focus => {
                this.focused = true;
                cx.notify();
            }
            InputEvent::Blur => {
                this.focused = false;
                cx.emit(FieldEvent::Committed);
                cx.notify();
            }
        });
        Self {
            input,
            unit: None,
            placeholder: SharedString::default(),
            width: px(88.),
            disabled: false,
            focused: false,
            _events: events,
        }
    }

    /// Writes `unit` after the field. A field without one keeps the space empty, so fields in a
    /// column of rows line up whichever have units.
    pub fn with_unit(mut self, unit: Option<&'static str>) -> Self {
        self.unit = Some(SharedString::from(unit.unwrap_or_default()));
        self
    }

    /// Hides what is typed, for a secret.
    pub fn masked(self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.input
            .update(cx, |input, cx| input.set_masked(true, window, cx));
        self
    }

    pub fn with_width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn text(&self, cx: &gpui_kit::App) -> SharedString {
        self.input.read(cx).value()
    }

    /// Shows `text`, unless the person is typing in the field.
    pub fn show(
        &mut self,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused {
            return;
        }
        let text = text.into();
        if self.input.read(cx).value() != text {
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    /// Puts the keyboard in the field.
    pub fn focus(&self, window: &mut Window, cx: &mut gpui_kit::App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Puts `text` in the field, even while the person is typing in it.
    pub fn replace(
        &mut self,
        text: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    /// Shows `placeholder` while the field is empty.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        self.input
            .update(cx, |input, cx| input.set_disabled(disabled, cx));
        cx.notify();
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let high_contrast = theme.is_high_contrast();
        let mut ring = vec![inset_ring(colors.line_strong, px(1.))];
        if self.focused {
            ring.extend(theme.focus_ring(colors.panel));
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(self.width)
                    .h(size::CONTROL)
                    .px(space::S2H)
                    .rounded(theme.radius.md)
                    .bg(colors.field)
                    .shadow(ring)
                    .text_size(text::BODY)
                    .text_color(if self.disabled && high_contrast {
                        colors.disabled
                    } else {
                        colors.text
                    })
                    .when(self.disabled && !high_contrast, |field| field.opacity(0.45))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input))),
            )
            .when_some(self.unit.clone(), |row, unit| {
                row.child(
                    div()
                        .w(px(40.))
                        .text_size(text::SMALL)
                        .text_color(colors.text_muted)
                        .child(unit),
                )
            })
    }
}
