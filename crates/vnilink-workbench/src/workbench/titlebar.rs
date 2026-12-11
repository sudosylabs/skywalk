// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The titlebar: the open tabs and, on Windows and Linux the window's own
//! controls. It is also where the window is dragged from.
//!
//! The tabs are one tab list (crate::language::messages(cx).tabs_open_views()) with Home first: one tab stop, the arrow keys move
//! between tabs and Enter opens one, as gpui-base's tab list provides.

use gpui_kit::{
    AnyElement, Bounds, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, PathBuilder, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowControlArea,
    base::{Button, Tab, Tabs},
    canvas, div, point,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    icons::Icon,
    platform::Platform,
    theme::{Theme, size, space, text},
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
        let high_contrast = theme.is_high_contrast();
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
                let surface = tab.surface(cx).color(&colors);
                let foreground = match selected || high_contrast {
                    true => colors.text,
                    false => colors.text_muted,
                };
                let tabs = self.tabs.clone();
                let close_tabs = self.tabs.clone();
                let middle_tabs = self.tabs.clone();
                let focused = theme.focus_ring(colors.window);
                let group = SharedString::from(format!("tab-{index}"));
                // The tab's own row; below it the stem that reaches the titlebar's line.
                let row = div()
                    .flex()
                    .items_center()
                    .h(size::CONTROL)
                    .gap(space::S1H)
                    .rounded(theme.radius.md)
                    .when(!selected, |row| {
                        row.group_hover(group.clone(), |style| style.bg(colors.hover))
                    })
                    .when(permanent, |row| {
                        // Home cannot close, so it is only as wide as its name.
                        row.px(space::S2H)
                            .child(icon.render(size::ICON_TAB, foreground))
                            .child(label.clone())
                    })
                    .when(!permanent, |row| {
                        row.w_full()
                            .pl(space::S2H)
                            .pr(space::S1)
                            .child(icon.render(size::ICON_TAB, foreground))
                            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                            .when_some(presence, |row, tone| row.child(presence_dot(tone, cx)))
                            .child(
                                Button::new(("close", id.as_u64()))
                                    .accessibility_label(SharedString::from(
                                        crate::language::messages(cx)
                                            .tabs_close_title(label.as_ref()),
                                    ))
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
                                            .group_hover(group.clone(), |style| style.visible())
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
                    });
                Tab::new(("tab", id.as_u64()))
                    .selected(selected)
                    .accessibility_label(label.clone())
                    .set_position(index + 1, count)
                    .group(group.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .h(size::CONTROL + space::S2H)
                    .pb(space::S2H)
                    .rounded_t(theme.radius.md)
                    .text_color(foreground)
                    .text_size(text::CONTROL)
                    .when(selected, |tab| {
                        let edge = match high_contrast {
                            true => colors.selected,
                            false => colors.line,
                        };
                        tab.bg(surface)
                            .font_weight(FontWeight::MEDIUM)
                            .child(joined(surface, edge, theme.radius.md))
                    })
                    .when(!selected, |tab| {
                        tab.hover(|style| style.text_color(colors.text))
                    })
                    .when(!permanent, |tab| {
                        tab.w(size::TAB_WIDTH)
                            .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                                cx.stop_propagation();
                                middle_tabs.update(cx, |tabs, cx| tabs.close(id, window, cx));
                            })
                    })
                    .focus_visible(|style| style.shadow(focused))
                    .on_click(move |_, window, cx| {
                        tabs.update(cx, |tabs, cx| tabs.select(id, window, cx));
                    })
                    .child(row)
                    .into_any_element()
            })
            .collect();
        Tabs::new("open-views")
            .aria_label(crate::language::messages(cx).tabs_open_views())
            .flex()
            .items_end()
            .h_full()
            .gap(space::S1)
            .min_w_0()
            // The joined tab's curves reach past its sides, into the gap beside it.
            .px(SHOULDER)
            .overflow_hidden()
            // A press on a tab selects it; it must not also start dragging the window.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(items)
    }

    fn window_controls(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let maximized = window.is_maximized();
        let control = |id: &'static str, icon: Icon, label: String, area: WindowControlArea| {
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
                crate::language::messages(cx).tabs_minimize(),
                WindowControlArea::Min,
            ))
            .child(control(
                "maximize",
                if maximized {
                    Icon::Restore
                } else {
                    Icon::Maximize
                },
                if maximized {
                    crate::language::messages(cx).tabs_restore()
                } else {
                    crate::language::messages(cx).tabs_maximize()
                },
                WindowControlArea::Max,
            ))
            .child(control(
                "close-window",
                Icon::Close,
                crate::language::messages(cx).tabs_close(),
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
            .relative()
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
            // The line the views hang from; the active tab is cut from it, so it is drawn first.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(theme.colors.line),
            )
            .child(self.tab_strip(cx))
            .child(div().flex_1().min_w(space::S6))
            .when(platform.draws_window_controls(), |bar| {
                bar.child(self.window_controls(window, cx))
            })
            .font_weight(FontWeight::NORMAL)
    }
}

/// How far the active tab's curves reach past its sides.
const SHOULDER: Pixels = px(8.);

/// The active tab's outline, which carries the titlebar's line up and around the tab, and the
/// curves that join the tab to that line on each side, filled with the view's colour.
fn joined(surface: Hsla, edge: Hsla, radius: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint_joined(bounds, surface, edge, radius, window),
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(-SHOULDER)
    .right(-SHOULDER)
}

fn paint_joined(
    bounds: Bounds<Pixels>,
    surface: Hsla,
    edge: Hsla,
    radius: Pixels,
    window: &mut Window,
) {
    // Lines are 1 px wide, so their centres sit half a pixel in.
    let half = px(0.5);
    let curve = SHOULDER - px(1.);
    let corner = radius - half;
    let top = bounds.top() + half;
    let bottom = bounds.bottom();
    let line = bottom - half;
    let left = bounds.left() + SHOULDER + half;
    let right = bounds.right() - SHOULDER - half;

    // Each curve is filled with the view's colour, over the titlebar's line beneath it.
    for (side, out) in [(left, -curve), (right, curve)] {
        let inside = side - out.signum() * px(1.);
        let mut fill = PathBuilder::fill();
        fill.move_to(point(side, line - curve));
        fill.arc_to(point(curve, curve), px(0.), false, out < px(0.), point(side + out, line));
        fill.line_to(point(side + out, bottom));
        fill.line_to(point(inside, bottom));
        fill.line_to(point(inside, line - curve));
        fill.close();
        if let Ok(path) = fill.build() {
            window.paint_path(path, surface);
        }
    }

    let mut outline = PathBuilder::stroke(px(1.));
    outline.move_to(point(left - curve, line));
    outline.arc_to(point(curve, curve), px(0.), false, false, point(left, line - curve));
    outline.line_to(point(left, top + corner));
    outline.arc_to(point(corner, corner), px(0.), false, true, point(left + corner, top));
    outline.line_to(point(right - corner, top));
    outline.arc_to(point(corner, corner), px(0.), false, true, point(right, top + corner));
    outline.line_to(point(right, line - curve));
    outline.arc_to(point(curve, curve), px(0.), false, false, point(right + curve, line));
    if let Ok(path) = outline.build() {
        window.paint_path(path, edge);
    }
}
