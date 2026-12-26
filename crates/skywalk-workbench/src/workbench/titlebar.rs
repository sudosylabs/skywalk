// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The titlebar: the open tabs and, on Windows and Linux the window's own
//! controls. It is also where the window is dragged from.
//!
//! The tabs are one tab list, "Open views", with Home first: one tab stop, the arrow keys move
//! between tabs and Enter opens one, as gpui-base's tab list provides. The list is the
//! window's first part ([`Part`]), where F6 starts.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, PathBuilder, Pixels, Render, Role, ScrollEvent,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowControlArea,
    base::{Button, Tab, Tabs},
    canvas, div, fill, point,
    prelude::FluentBuilder as _,
    px,
};

use crate::{
    icons::Icon,
    platform::Platform,
    theme::{Theme, size, space, text},
    ui::presence_dot,
    workbench::tabs::{Part, TabService, TabsChanged},
};

pub struct Titlebar {
    tabs: Entity<TabService>,
    /// The tab list's area, the window's first part.
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// GPUI's tabs own the roving keyboard focus. A non-tab-stop parent lets the strip
    /// follow that focus even before the person activates a different tab.
    positions: Vec<FocusHandle>,
    last_focused: Option<usize>,
    last_width: Pixels,
    reveal_selected: bool,
    _tabs_changed: Subscription,
}

impl Titlebar {
    pub fn new(tabs: Entity<TabService>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&tabs, |this, _, _: &TabsChanged, cx| {
            this.reveal_selected = true;
            cx.notify();
        });
        Self {
            tabs,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            positions: Vec::new(),
            last_focused: None,
            last_width: px(0.),
            reveal_selected: true,
            _tabs_changed: subscription,
        }
    }

    pub fn part(&self) -> Part {
        Part::Within(self.focus.clone())
    }

    fn follow_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.read(cx).tabs().len();
        self.positions
            .resize_with(count, || cx.focus_handle().tab_stop(false));
        // GPUI resolves the new tab before layout and delivers focus callbacks
        // afterwards. Reveal it in the frame that draws its focus ring.
        let focused = self
            .positions
            .iter()
            .position(|handle| handle.contains_focused(window, cx));
        let width = window.viewport_size().width;
        if self.reveal_selected || self.last_width != width || self.last_focused != focused {
            let service = self.tabs.read(cx);
            let selected = service
                .tabs()
                .iter()
                .position(|tab| service.is_active(tab.id()));
            if let Some(position) = focused.or(selected) {
                self.scroll.scroll_to_item(position);
            }
            self.last_width = width;
            self.last_focused = focused;
            self.reveal_selected = false;
        }
    }

    fn scroll_tabs(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(window.line_height());
        if delta.x == px(0.) && self.scroll.max_offset().x > px(0.) {
            self.scroll
                .set_offset(point(self.scroll.offset().x + delta.y, px(0.)));
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn tab_strip(&self, cut: &Cut, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let service = self.tabs.read(cx);
        let count = service.tabs().len();
        let labels: Vec<SharedString> = service.tabs().iter().map(|tab| tab.label(cx)).collect();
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
                let detail = tab.detail(cx);
                let accessible = tab_name(&label, detail.as_ref(), cx);
                // A computer's tabs share its name; the detail tells them apart.
                let shared = labels.iter().filter(|other| **other == label).count() > 1;
                let shown_detail = detail.filter(|_| shared);
                let width = match shown_detail {
                    Some(_) => size::TAB_WIDTH_WITH_DETAIL,
                    None => size::TAB_WIDTH,
                };
                let presence = tab.presence(cx);
                let surface = tab.surface(cx).color(&theme);
                let foreground = match selected || high_contrast {
                    true => colors.text,
                    false => colors.text_muted,
                };
                let tabs = self.tabs.clone();
                let close_tabs = self.tabs.clone();
                let middle_tabs = self.tabs.clone();
                let focused = theme.focus_ring(colors.window);
                let group = SharedString::from(format!("tab-{index}"));
                let row = div()
                    .flex()
                    .items_center()
                    .gap(space::S1H)
                    .when(permanent, |row| {
                        // Home cannot close, so it is only as wide as its name.
                        row.px(space::S2H)
                            .child(icon.render(size::ICON_TAB, foreground))
                            .child(label.clone())
                    })
                    .when(!permanent, |row| {
                        // The close glyph sits as far from the right edge as the icon from
                        // the left.
                        row.w_full()
                            .pl(space::S2H)
                            .pr(space::S1H)
                            .child(icon.render(size::ICON_TAB, foreground))
                            .child(div().min_w_0().truncate().child(label.clone()))
                            .when_some(shown_detail, |row, detail| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.text_muted)
                                        .font_weight(FontWeight::NORMAL)
                                        .child(detail),
                                )
                            })
                            .child(div().flex_1())
                            .when_some(presence, |row, tone| row.child(presence_dot(tone, cx)))
                            .child(
                                Button::new(("close", id.as_u64()))
                                    .accessibility_label(SharedString::from(
                                        crate::language::messages(cx)
                                            .tabs_close_title(accessible.as_ref()),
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
                let tab = Tab::new(("tab", id.as_u64()))
                    .selected(selected)
                    .accessibility_label(accessible)
                    .set_position(index + 1, count)
                    .group(group.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(size::TAB)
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
                            .child(joined(surface, edge, theme.radius.md, cut.clone()))
                    })
                    .when(!selected, |tab| {
                        tab.hover(|style| style.bg(colors.hover).text_color(colors.text))
                    })
                    .when(!permanent, |tab| {
                        tab.w(width)
                            .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                                cx.stop_propagation();
                                middle_tabs.update(cx, |tabs, cx| tabs.close(id, window, cx));
                            })
                    })
                    .focus_visible(|style| style.shadow(focused))
                    .on_click(move |_, window, cx| {
                        tabs.update(cx, |tabs, cx| tabs.select(id, window, cx));
                    })
                    .child(row);
                div()
                    .track_focus(&self.positions[index])
                    .flex_none()
                    .h(size::TAB)
                    .child(tab)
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
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(Self::scroll_tabs))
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
            let icon = icon.render(px(12.), colors.text_secondary);
            if Platform::CURRENT == Platform::Windows {
                // Windows presses these itself: the area answers the hit test as its caption
                // button, and the press must reach the system unhandled, so no mouse listener
                // may sit on it.
                return div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .window_control_area(area)
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(46.))
                    .h(size::TITLEBAR)
                    .hover(|style| style.bg(hover))
                    .child(icon)
                    .into_any_element();
            }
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
                .child(icon)
                .into_any_element()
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
        self.follow_tabs(window, cx);
        let theme = Theme::get(cx).clone();
        let platform = theme.platform;
        let cut = Cut::default();
        let line = theme.colors.line;
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_center()
            .h(size::TITLEBAR)
            .w_full()
            .relative()
            .text_color(theme.colors.text)
            // The line the views hang from. The titlebar has no fill of its own (the workbench
            // paints the chrome under it), so the active tab cannot cover the line: it is drawn
            // on each side of the tab instead.
            .child({
                let cut = cut.clone();
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| paint_line(bounds, cut.get(), line, window),
                )
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(1.))
            })
            // The area the window is dragged from: the tabs and the space after them. The window
            // controls sit beside it, not in it, as the system asks the window which area is
            // under the pointer and takes the first one that holds it.
            .child(
                div()
                    .id("titlebar-drag")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .pl(platform.leading_inset())
                    .when(!platform.draws_window_controls(), |area| area.pr(space::S2))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |event, window, _| {
                        if event.click_count == 2 {
                            window.titlebar_double_click();
                        } else if Platform::CURRENT != Platform::Windows {
                            window.start_window_move();
                        }
                    })
                    .child(
                        div()
                            .track_focus(&self.focus)
                            // The area is a part only for F6: a press on it leaves the keyboard
                            // alone.
                            .on_any_mouse_down(|_, window, _| window.prevent_default())
                            .flex()
                            .h_full()
                            .min_w_0()
                            .child(self.tab_strip(&cut, cx)),
                    )
                    .child(div().flex_1().min_w(space::S6)),
            )
            .when(platform.draws_window_controls(), |bar| {
                bar.child(self.window_controls(window, cx))
            })
            .font_weight(FontWeight::NORMAL)
    }
}

/// A computer can have several tabs with the same visible name. Name the service
/// represented by its icon for assistive technology and the close button.
fn tab_name(label: &SharedString, detail: Option<&SharedString>, cx: &App) -> SharedString {
    match detail {
        Some(detail) => crate::language::messages(cx)
            .tabs_service(label.as_ref(), detail.as_ref())
            .into(),
        None => label.clone(),
    }
}

/// How far the active tab's curves reach past its sides.
const SHOULDER: Pixels = px(8.);

/// Where the active tab's outline leaves the titlebar's line, left and right: recorded as the
/// tab is laid out, read when the line is painted.
type Cut = Rc<Cell<Option<(Pixels, Pixels)>>>;

/// The titlebar's line, with a gap where the active tab's outline takes it up and around.
fn paint_line(
    bounds: Bounds<Pixels>,
    cut: Option<(Pixels, Pixels)>,
    color: Hsla,
    window: &mut Window,
) {
    let (left, right) = cut
        .map(|(left, right)| {
            (
                left.clamp(bounds.left(), bounds.right()),
                right.clamp(bounds.left(), bounds.right()),
            )
        })
        .unwrap_or((bounds.right(), bounds.right()));
    for (start, end) in [(bounds.left(), left), (right, bounds.right())] {
        if end > start {
            let segment =
                Bounds::from_corners(point(start, bounds.top()), point(end, bounds.bottom()));
            window.paint_quad(fill(segment, color));
        }
    }
}

/// The active tab's outline, which carries the titlebar's line up and around the tab, and the
/// curves that join the tab to that line on each side, filled with the view's colour.
fn joined(surface: Hsla, edge: Hsla, radius: Pixels, cut: Cut) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            // The outline starts and ends one curve outside the tab's sides.
            let curve = SHOULDER - px(1.);
            let half = px(0.5);
            cut.set(Some((
                bounds.left() + SHOULDER + half - curve,
                bounds.right() - SHOULDER - half + curve,
            )));
        },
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
        fill.arc_to(
            point(curve, curve),
            px(0.),
            false,
            out < px(0.),
            point(side + out, line),
        );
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
    outline.arc_to(
        point(curve, curve),
        px(0.),
        false,
        false,
        point(left, line - curve),
    );
    outline.line_to(point(left, top + corner));
    outline.arc_to(
        point(corner, corner),
        px(0.),
        false,
        true,
        point(left + corner, top),
    );
    outline.line_to(point(right - corner, top));
    outline.arc_to(
        point(corner, corner),
        px(0.),
        false,
        true,
        point(right, top + corner),
    );
    outline.line_to(point(right, line - curve));
    outline.arc_to(
        point(curve, curve),
        px(0.),
        false,
        false,
        point(right + curve, line),
    );
    if let Ok(path) = outline.build() {
        window.paint_path(path, edge);
    }
}
