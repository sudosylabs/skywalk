// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The titlebar: the open tabs, the search field, and on Windows and Linux the window's own
//! controls. It is also where the window is dragged from.
//!
//! The tabs are one tab list ("Open views") with Home first: one tab stop, the arrow keys move
//! between tabs and Enter opens one, as gpui-base's tab list provides.

use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowControlArea,
    base::{Button, Tab, Tabs},
    div,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    icons::Icon,
    platform::Platform,
    theme::{Theme, inset_ring, size, space, text},
    ui::presence_dot,
    workbench::tabs::{TabService, TabsChanged},
};

pub struct Titlebar {
    tabs: Entity<TabService>,
    _tabs_changed: Subscription,
}

impl Titlebar {
    pub fn new(tabs: Entity<TabService>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&tabs, |_, _, _: &TabsChanged, cx| cx.notify());
        Self {
            tabs,
            _tabs_changed: subscription,
        }
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let service = self.tabs.read(cx);
        let count = service.tabs().len();
        let items: Vec<AnyElement> = service
            .tabs()
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let id = tab.id();
                let selected = service.is_active(id);
                let permanent = tab.permanent(cx);
                let label = tab.label(cx);
                let icon = tab.icon(cx);
                let presence = tab.presence(cx);
                let (background, foreground, lift) = match (selected, theme.is_high_contrast()) {
                    (true, true) => (colors.selected, colors.on_ink, None),
                    (true, false) => (colors.selected, colors.text, Some(colors.line)),
                    (false, true) => (colors.window, colors.text, Some(colors.text)),
                    (false, false) => (colors.window, colors.text_muted, None),
                };
                let tabs = self.tabs.clone();
                let close_tabs = self.tabs.clone();
                let middle_tabs = self.tabs.clone();
                let focused = theme.focus_ring(colors.window);
                let group = SharedString::from(format!("tab-{index}"));
                Tab::new(("tab", id.as_u64()))
                    .selected(selected)
                    .accessibility_label(label.clone())
                    .set_position(index + 1, count)
                    .group(group.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(size::CONTROL)
                    .rounded(theme.radius.md)
                    .bg(background)
                    .text_color(foreground)
                    .text_size(text::CONTROL)
                    .when_some(lift, |tab, line| tab.shadow(vec![inset_ring(line, px(1.))]))
                    .when(!selected, |tab| {
                        tab.hover(|style| style.bg(colors.hover).text_color(colors.text))
                    })
                    .focus_visible(|style| style.shadow(focused))
                    .on_click(move |_, window, cx| {
                        tabs.update(cx, |tabs, cx| tabs.select(id, window, cx));
                    })
                    .when(permanent, |tab| {
                        tab.w(size::CONTROL)
                            .justify_center()
                            .child(icon.render(size::ICON_TAB, foreground))
                    })
                    .when(!permanent, |tab| {
                        tab.w(size::TAB_WIDTH)
                            .gap(space::S1H)
                            .pl(space::S2H)
                            .pr(space::S1)
                            .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                                cx.stop_propagation();
                                middle_tabs.update(cx, |tabs, cx| tabs.close(id, window, cx));
                            })
                            .child(icon.render(size::ICON_TAB, foreground))
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .when_some(presence, |tab, tone| tab.child(presence_dot(tone, cx)))
                            .child(
                                Button::new(("close", id.as_u64()))
                                    .accessibility_label(SharedString::from(format!(
                                        "Close {label}"
                                    )))
                                    .tab_stop(false)
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(18.))
                                    .rounded(theme.radius.sm)
                                    .when(!selected, |close| {
                                        close
                                            .invisible()
                                            .group_hover(group, |style| style.visible())
                                    })
                                    .hover(|style| style.bg(colors.pressed))
                                    .on_click(move |_, window, cx| {
                                        // The tab under the button would select an index that is gone.
                                        cx.stop_propagation();
                                        close_tabs
                                            .update(cx, |tabs, cx| tabs.close(id, window, cx));
                                    })
                                    .child(Icon::Close.render(px(11.), foreground)),
                            )
                    })
                    .into_any_element()
            })
            .collect();
        Tabs::new("open-views")
            .aria_label("Open views")
            .flex()
            .items_center()
            .gap(space::S1)
            .min_w_0()
            .overflow_hidden()
            // A press on a tab selects it; it must not also start dragging the window.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(items)
    }

    fn search(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        // Searching and connecting by name or invitation is not built yet; the field is drawn so
        // the titlebar has its final shape.
        div()
            .id("search")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
            .text_size(text::CONTROL)
            .text_color(colors.text_faint)
            .child(Icon::Search.render(size::ICON_TAB, colors.text_faint))
            .child("Search or connect")
    }

    fn window_controls(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let maximized = window.is_maximized();
        let control =
            |id: &'static str, icon: Icon, label: &'static str, area: WindowControlArea| {
                let hover = match area {
                    WindowControlArea::Close => gpui_kit::rgb(0xc42b1c).into(),
                    _ => colors.hover,
                };
                Button::new(id)
                    .accessibility_label(label)
                    .tab_stop(false)
                    .window_control_area(area)
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(46.))
                    .h(size::TITLEBAR)
                    .hover(|style| style.bg(hover))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        match area {
                            WindowControlArea::Min => window.minimize_window(),
                            WindowControlArea::Max => window.zoom_window(),
                            WindowControlArea::Close => window.remove_window(),
                            WindowControlArea::Drag => {}
                        }
                    })
                    .child(icon.render(px(12.), colors.text_secondary))
            };
        div()
            .flex()
            .flex_none()
            .ml(space::S2)
            .child(control(
                "minimize",
                Icon::Minimize,
                "Minimize",
                WindowControlArea::Min,
            ))
            .child(control(
                "maximize",
                if maximized {
                    Icon::Restore
                } else {
                    Icon::Maximize
                },
                if maximized { "Restore" } else { "Maximize" },
                WindowControlArea::Max,
            ))
            .child(control(
                "close-window",
                Icon::Close,
                "Close",
                WindowControlArea::Close,
            ))
    }
}

impl Render for Titlebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let platform = theme.platform;
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_center()
            .h(size::TITLEBAR)
            .w_full()
            .pl(platform.leading_inset())
            .when(!platform.draws_window_controls(), |bar| bar.pr(space::S2))
            .bg(theme.colors.window)
            .text_color(theme.colors.text)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    window.titlebar_double_click();
                } else if Platform::CURRENT != Platform::Windows {
                    window.start_window_move();
                }
            })
            .child(self.tab_strip(cx))
            .child(div().flex_1().min_w(space::S6))
            .child(self.search(cx))
            .when(platform.draws_window_controls(), |bar| {
                bar.child(self.window_controls(window, cx))
            })
            .font_weight(FontWeight::NORMAL)
    }
}
