// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The workbench's controls: gpui-base supplies their behaviour (focus, keys, roles and
//! states read by screen readers) and the tokens supply their look. Every focusable control
//! draws the one focus ring from [`Theme::focus_ring`], for keyboard focus only.

mod dropdown;
mod field;
mod menu;

pub use self::{
    dropdown::{Dropdown, DropdownChanged},
    field::{FieldEvent, TextField},
    menu::{Menu, MenuEntry, MenuItem, Trigger},
};

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window,
    base::{Button, Radio, RadioGroup, Switch},
    div,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    icons::Icon,
    theme::{Theme, inset_ring, size, space, text},
};

/// What a button does, which decides how much it stands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one action a page or card is for: light ink on dark.
    Primary,
    /// Other actions: an outline.
    Secondary,
    /// Actions in a toolbar or beside text: no outline until hovered.
    Ghost,
    /// Actions that cannot be undone.
    Danger,
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// A text button, 28 px tall.
#[derive(IntoElement)]
pub struct TextButton {
    id: ElementId,
    label: SharedString,
    accessibility_label: Option<SharedString>,
    kind: ButtonKind,
    icon: Option<Icon>,
    disabled: bool,
    focus_on_click: bool,
    focus: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
}

impl TextButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            accessibility_label: None,
            kind,
            icon: None,
            disabled: false,
            focus_on_click: false,
            focus: None,
            on_click: None,
        }
    }

    /// Gives the button `focus`, so its owner can put the keyboard on it.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Include the target when the visible action appears several times in a view.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Give a dialog opened by this button a focus target to return to, including
    /// when a screen reader activates the button without first focusing it.
    pub fn focus_on_click(mut self) -> Self {
        self.focus_on_click = true;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for TextButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self.focus.clone().or_else(|| {
            self.focus_on_click.then(|| {
                window
                    .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone()
            })
        });
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let high_contrast = theme.is_high_contrast();
        let (background, foreground, outline) = match self.kind {
            ButtonKind::Primary => (colors.ink, colors.on_ink, None),
            ButtonKind::Secondary => (transparent(), colors.text, Some(colors.line_strong)),
            ButtonKind::Ghost => (transparent(), colors.text, None),
            ButtonKind::Danger => (colors.danger.opacity(0.16), colors.danger, None),
        };
        let (foreground, outline) = match (self.disabled, high_contrast) {
            (true, true) => (colors.disabled, Some(colors.disabled)),
            _ => (foreground, outline),
        };
        let resting: Vec<_> = outline
            .map(|line| inset_ring(line, px(1.)))
            .into_iter()
            .collect();
        let mut focused = resting.clone();
        focused.extend(theme.focus_ring(colors.panel));
        let hover = match self.kind {
            ButtonKind::Primary => colors.ink.opacity(0.88),
            ButtonKind::Danger => colors.danger.opacity(0.24),
            ButtonKind::Secondary | ButtonKind::Ghost => colors.hover,
        };
        let on_click = self.on_click;
        Button::new(self.id)
            .when_some(focus.as_ref(), |button, focus| button.track_focus(focus))
            .disabled(self.disabled)
            .accessibility_label(
                self.accessibility_label
                    .unwrap_or_else(|| self.label.clone()),
            )
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S1H)
            .h(size::CONTROL)
            .px(space::S3)
            .rounded(theme.radius.md)
            .bg(background)
            .text_color(foreground)
            .text_size(text::CONTROL)
            .font_weight(match self.kind {
                ButtonKind::Primary | ButtonKind::Danger => FontWeight::SEMIBOLD,
                ButtonKind::Secondary | ButtonKind::Ghost => FontWeight::MEDIUM,
            })
            .whitespace_nowrap()
            .shadow(resting)
            .when(self.disabled && !high_contrast, |button| {
                button.opacity(0.45)
            })
            .when(!self.disabled, |button| {
                button.hover(|style| style.bg(hover))
            })
            .focus_visible(|style| style.shadow(focused))
            .when_some(self.icon, |button, icon| {
                button.child(icon.render(size::ICON_TAB, foreground))
            })
            .child(self.label)
            .when_some(on_click.filter(|_| !self.disabled), |button, handler| {
                button.on_click(move |event, window, cx| {
                    if let Some(focus) = &focus {
                        focus.focus(window, cx);
                    }
                    handler(event, window, cx)
                })
            })
    }
}

/// An icon-only button, 26 px square. `label` names it for screen readers and its tooltip.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            disabled: false,
            on_click: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let focused = theme.focus_ring(colors.window);
        let on_click = self.on_click;
        let glyph = if self.disabled && theme.is_high_contrast() {
            colors.disabled
        } else {
            colors.text_muted
        };
        Button::new(self.id)
            .accessibility_label(self.label)
            .disabled(self.disabled)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size::ICON_BUTTON)
            .rounded(theme.radius.md)
            .text_color(colors.text_muted)
            .when(self.disabled && !theme.is_high_contrast(), |button| {
                button.opacity(0.45)
            })
            .when(!self.disabled, |button| {
                button.hover(|style| style.bg(colors.hover).text_color(colors.text))
            })
            .focus_visible(|style| style.shadow(focused))
            .child(self.icon.render(size::ICON_BUTTON_GLYPH, glyph))
            .when_some(on_click, |button, handler| {
                button.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}

/// What a control calls when a person changes its value.
type ChangeHandler<T> = dyn Fn(T, &mut Window, &mut App) + 'static;

/// An on/off switch, 28 × 16. The row it sits in names it through `label`.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    label: SharedString,
    checked: bool,
    disabled: bool,
    on_change: Option<Box<ChangeHandler<bool>>>,
}

impl Toggle {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked,
            disabled: false,
            on_change: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let high_contrast = theme.is_high_contrast();
        let (track, knob, outline) = match (self.checked, high_contrast) {
            (true, _) => (colors.ink, colors.on_ink, None),
            (false, true) => (transparent(), colors.text, Some(colors.text)),
            (false, false) => (colors.line_strong, colors.text_muted, None),
        };
        let resting: Vec<_> = outline
            .map(|line| inset_ring(line, px(1.)))
            .into_iter()
            .collect();
        let mut focused = resting.clone();
        focused.extend(theme.focus_ring(colors.panel));
        let on_change = self.on_change;
        Switch::new(self.id)
            .checked(self.checked)
            .disabled(self.disabled)
            .accessibility_label(self.label)
            .flex()
            .flex_none()
            .items_center()
            .when(self.checked, |switch| switch.justify_end())
            .w(size::SWITCH_WIDTH)
            .h(size::SWITCH_HEIGHT)
            .p(px(2.))
            .rounded_full()
            .bg(track)
            .shadow(resting)
            .when(self.disabled && !high_contrast, |switch| {
                switch.opacity(0.45)
            })
            .focus_visible(|style| style.shadow(focused))
            .child(div().size(px(12.)).rounded_full().bg(knob))
            .when_some(on_change, |switch, handler| {
                switch.on_change(move |checked, _, window, cx| handler(checked, window, cx))
            })
    }
}

/// A choice among a few options, shown together: one tab stop, the arrow keys choose and apply
/// at once, like radio buttons.
#[derive(IntoElement)]
pub struct Segmented {
    id: SharedString,
    label: SharedString,
    options: Vec<SharedString>,
    selected: usize,
    on_change: Option<std::rc::Rc<ChangeHandler<usize>>>,
}

impl Segmented {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.into_iter().map(Into::into).collect(),
            selected,
            on_change: None,
        }
    }

    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let radius = theme.radius.md;
        let focused = theme.focus_ring(colors.panel);
        let count = self.options.len();
        RadioGroup::new(self.id.clone())
            .axis(gpui_kit::Axis::Horizontal)
            .aria_label(self.label)
            .flex()
            .gap(px(2.))
            .children(self.options.into_iter().enumerate().map(|(index, option)| {
                let checked = index == self.selected;
                let on_change = self.on_change.clone();
                let (background, foreground) = match (checked, high_contrast) {
                    (true, true) => (colors.ink, colors.on_ink),
                    (true, false) => (colors.selected, colors.text),
                    (false, _) => (transparent(), colors.text_muted),
                };
                Radio::new((self.id.clone(), index))
                    .checked(checked)
                    .accessibility_label(option.clone())
                    .set_position(index + 1, count)
                    .flex()
                    .items_center()
                    .h(size::SEGMENT)
                    .px(space::S2H)
                    .rounded(radius)
                    .bg(background)
                    .text_color(foreground)
                    .text_size(text::CONTROL)
                    .when(high_contrast && !checked, |radio| {
                        radio.shadow(vec![inset_ring(colors.text, px(1.))])
                    })
                    .when(!checked, |radio| {
                        radio.hover(|style| style.bg(colors.hover))
                    })
                    .focus_visible(|style| style.shadow(focused.clone()))
                    .child(option)
                    .when_some(on_change, |radio, handler| {
                        radio.on_change(move |checked, _, window, cx| {
                            if checked {
                                handler(index, window, cx);
                            }
                        })
                    })
            }))
    }
}

/// How a computer is reached, as its presence dot shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Waiting,
    Idle,
}

/// A 6 px presence dot. In high contrast anything but connected is hollow, so the mark differs
/// by shape as well as by the words beside it.
pub fn presence_dot(tone: Tone, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let color = match tone {
        Tone::Ok => colors.ok,
        Tone::Waiting => colors.waiting,
        Tone::Idle => colors.idle,
    };
    let hollow = theme.is_high_contrast() && tone != Tone::Ok;
    div()
        .size(size::DOT)
        .flex_none()
        .rounded_full()
        .when(hollow, |dot| dot.shadow(vec![inset_ring(color, px(1.))]))
        .when(!hollow, |dot| dot.bg(color))
        .into_any_element()
}

/// A horizontal hairline.
pub fn divider(cx: &App) -> impl IntoElement {
    div()
        .h(px(1.))
        .w_full()
        .flex_none()
        .bg(Theme::get(cx).colors.line)
}

/// A vertical hairline between groups of controls.
pub fn vertical_divider(cx: &App) -> impl IntoElement {
    div()
        .w(px(1.))
        .h(px(16.))
        .mx(space::S1)
        .flex_none()
        .bg(Theme::get(cx).colors.line)
}

fn transparent() -> Hsla {
    gpui_kit::hsla(0., 0., 0., 0.)
}

/// What a tab shows in its middle when it has nothing else to show: the computer it is
/// still reaching, or why it ended and what can be done. It fills what it is put in and
/// centres itself there.
#[derive(IntoElement)]
pub struct StatusCard {
    id: ElementId,
    icon: Icon,
    title: SharedString,
    body: Option<SharedString>,
    buttons: Vec<TextButton>,
}

impl StatusCard {
    pub fn new(id: impl Into<ElementId>, icon: Icon, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            title: title.into(),
            body: None,
            buttons: Vec::new(),
        }
    }

    /// What to know or do; nothing is shown for empty words.
    pub fn body(mut self, body: impl Into<SharedString>) -> Self {
        self.body = Some(body.into()).filter(|body| !body.is_empty());
        self
    }

    /// A button along the bottom, after those added before it.
    pub fn button(mut self, button: TextButton) -> Self {
        self.buttons.push(button);
        self
    }
}

impl RenderOnce for StatusCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(space::S6)
            .child(
                div()
                    .id(self.id)
                    .role(gpui_kit::Role::Status)
                    .w(px(360.))
                    .flex()
                    .flex_col()
                    .gap(space::S2H)
                    .p(space::S5)
                    .rounded(theme.radius.lg)
                    .bg(colors.overlay)
                    .shadow(theme.float())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2H)
                            .child(self.icon.render(size::ICON_SIDEBAR, colors.text_secondary))
                            .child(
                                div()
                                    .text_size(text::PAGE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.text)
                                    .child(self.title),
                            ),
                    )
                    .children(self.body.map(|body| {
                        div()
                            .text_size(text::BODY)
                            .text_color(colors.text_muted)
                            .child(body)
                    }))
                    .when(!self.buttons.is_empty(), |card| {
                        card.child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(space::S2)
                                .pt(space::S2)
                                .children(self.buttons),
                        )
                    }),
            )
    }
}
