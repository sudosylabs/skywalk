// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Home's Devices page: the paired computers as cards, with their presence and a picture of
//! their screen, and the states before there are any to show. It shows what the
//! [`Engine`] publishes. The grid is one tab stop, the selected card; the arrow keys move
//! the selection between cards, Home and End to the first and last.

use std::{cell::RefCell, collections::HashMap, f32::consts::PI, rc::Rc, time::Duration};

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context, Entity,
    FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ObjectFit, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, Subscription, Svg, WeakEntity, Window, actions,
    base::{Button, LayoutDirection},
    canvas, div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _,
    px, relative, rgb,
};

use super::PanelHeader;
use crate::screenshots::Screenshots;
use crate::{
    computers::{Device, Devices, Presence, Screen, System, Unavailable},
    engine::Engine,
    icons::Icon,
    pairing::Pairing,
    platform::Platform,
    theme::{Theme, inset_ring, motion, size, space, text},
    ui::{
        ButtonKind, Menu, MenuEntry, MenuItem, Segmented, TextButton, Trigger, presence_dot,
        vertical_divider,
    },
    workbench::tabs::TabService,
};

actions!(devices, [OpenCardMenu]);

/// The key context of a computer card, where Shift+F10 and the Menu key open its menu.
pub const CARD_KEY_CONTEXT: &str = "DeviceCard";

/// How many cards a row of the grid holds.
const COLUMNS: usize = 3;

/// The cards shown, in order, each with the handle that gives it the keyboard.
type Cards = Rc<Vec<(SharedString, FocusHandle)>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    All,
    Online,
}

pub struct DevicesPage {
    engine: Entity<Engine>,
    tabs: WeakEntity<TabService>,
    filter: Filter,
    selected: Option<SharedString>,
    focus: FocusHandle,
    /// The menu a card opens on a right click, Shift+F10 or the Menu key, and the computer it
    /// is open for.
    card_menu: Entity<Menu>,
    menu_for: Rc<RefCell<Option<Device>>>,
    /// Where each card was last drawn, so a menu opened from the keyboard opens at its card.
    card_bounds: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    /// Each card's focus, kept from frame to frame while its computer is paired.
    card_focus: HashMap<SharedString, FocusHandle>,
    _engine: Subscription,
    _screenshots: Option<Subscription>,
}

impl DevicesPage {
    pub fn new(tabs: WeakEntity<TabService>, cx: &mut Context<Self>) -> Self {
        let engine = Engine::global(cx);
        let selected = first(engine.read(cx).devices());
        let subscription = cx.observe(&engine, |page, engine, cx| {
            // The first computers to arrive are selected, as a list that opens with them is.
            if page.selected.is_none() {
                page.selected = first(engine.read(cx).devices());
            }
            cx.notify();
        });
        let menu_for: Rc<RefCell<Option<Device>>> = Rc::default();
        let card_menu = cx.new(|cx| {
            let (menu_for, tabs) = (menu_for.clone(), tabs.clone());
            Menu::new(
                "device-card-menu",
                crate::language::messages(cx).devices_devices(),
                Trigger::Context,
                move |cx| card_entries(menu_for.borrow().clone(), &tabs, cx),
                cx,
            )
        });
        Self {
            engine,
            tabs,
            filter: Filter::All,
            selected,
            focus: cx.focus_handle(),
            card_menu,
            menu_for,
            card_bounds: Rc::default(),
            card_focus: HashMap::new(),
            _engine: subscription,
            _screenshots: Screenshots::global(cx)
                .map(|screenshots| cx.observe(&screenshots, |_, _, cx| cx.notify())),
        }
    }

    /// Opens a card's menu: at the pointer, or at the card's corner from the keyboard.
    fn open_card_menu(
        &mut self,
        device: &Device,
        at: Option<gpui_kit::Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(device.id.clone());
        self.menu_for.replace(Some(device.clone()));
        let by_key = at.is_none();
        let at = at.unwrap_or_else(|| {
            self.card_bounds
                .borrow()
                .get(&device.id)
                .map(|bounds| bounds.bottom_left() - gpui_kit::point(px(0.), px(48.)))
                .unwrap_or_default()
        });
        self.card_menu
            .update(cx, |menu, cx| menu.open_at(at, by_key, window, cx));
        cx.notify();
    }

    fn open(&mut self, device: &Device, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(device.id.clone());
        cx.notify();
        let Some(tabs) = self.tabs.upgrade() else {
            return;
        };
        crate::workbench::remote::show(&tabs, device.clone(), window, cx);
    }

    fn header(&self, devices: &Devices, cx: &mut Context<Self>) -> impl IntoElement {
        let (note, filter, pair) = match devices {
            Devices::Loading => (
                Some(crate::language::messages(cx).devices_loading_computers()),
                false,
                true,
            ),
            Devices::Unavailable(_) => (None, false, true),
            Devices::Ready(list) if list.is_empty() => (None, false, false),
            Devices::Ready(list) => (Some(list.len().to_string()), true, true),
        };
        let unavailable = matches!(devices, Devices::Unavailable(_));
        PanelHeader::new(crate::language::messages(cx).devices_devices())
            .note(note)
            .when(filter, |head| {
                let selected = match self.filter {
                    Filter::All => 0,
                    Filter::Online => 1,
                };
                let page = cx.entity().downgrade();
                head.action(
                    Segmented::new(
                        "filter",
                        crate::language::messages(cx).devices_show(),
                        [
                            crate::language::messages(cx).devices_all(),
                            crate::language::messages(cx).devices_online(),
                        ],
                        selected,
                    )
                    .on_change(move |index, _, cx| {
                        page.update(cx, |page, cx| {
                            page.filter = if index == 0 {
                                Filter::All
                            } else {
                                Filter::Online
                            };
                            cx.notify();
                        })
                        .ok();
                    }),
                )
                .action(vertical_divider(cx))
            })
            .when(pair, |head| {
                head.action(
                    TextButton::new(
                        "pair",
                        crate::language::messages(cx).pair_title(),
                        ButtonKind::Secondary,
                    )
                    .focus_on_click()
                    .disabled(unavailable)
                    .on_click(|_, _, cx| {
                        Pairing::global(cx).update(cx, |pairing, cx| pairing.show(cx))
                    }),
                )
            })
    }

    /// Selects the card `key` moves to from the card at `index`, and gives it the keyboard.
    fn move_selection(
        &mut self,
        cards: &Cards,
        index: usize,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = match (key, LayoutDirection::global(cx).is_rtl()) {
            // In a right-to-left layout the next card sits to the left.
            ("left", true) => "right",
            ("right", true) => "left",
            (key, _) => key,
        };
        let Some((id, focus)) = grid_step(index, cards.len(), key).map(|next| &cards[next]) else {
            return false;
        };
        self.selected = Some(id.clone());
        focus.focus(window, cx);
        cx.notify();
        true
    }

    fn card(
        &self,
        index: usize,
        device: &Device,
        cards: &Cards,
        stop: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx).clone();
        let colors = theme.colors.clone();
        let selected = self.selected.as_ref() == Some(&device.id);
        let high_contrast = theme.is_high_contrast();
        let outline = match (selected, high_contrast) {
            (true, true) => inset_ring(colors.selected_ring, px(2.)),
            (true, false) => inset_ring(colors.selected_ring, px(1.)),
            (false, _) => inset_ring(colors.line, px(1.)),
        };
        let mut focused = vec![outline.clone()];
        focused.extend(theme.focus_ring(colors.panel));
        let entity = cx.entity().downgrade();
        let opened = device.clone();
        let (pointed, keyed, menu_page) = (entity.clone(), entity.clone(), entity.clone());
        let (pointed_device, menu_device) = (device.clone(), device.clone());
        let keyed_cards = cards.clone();
        let bounds = self.card_bounds.clone();
        let id = device.id.clone();
        Button::new(("device", index))
            .accessibility_label(SharedString::from(
                crate::language::messages(cx).devices_card_label(
                    device.name.as_ref(),
                    device.presence.status(crate::language::messages(cx)),
                ),
            ))
            .selected(selected)
            .track_focus(&cards[index].1)
            .tab_stop(stop)
            .flex()
            .flex_col()
            .items_stretch()
            .justify_start()
            .gap(space::S2)
            .p(space::S1H)
            .rounded(theme.radius.lg)
            .when(selected && !high_contrast, |card| card.bg(colors.selected))
            .shadow(vec![outline])
            .hover(|style| style.bg(colors.hover))
            .focus_visible(|style| style.shadow(focused))
            .on_click(move |_, window, cx| {
                entity
                    .update(cx, |page, cx| page.open(&opened, window, cx))
                    .ok();
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                pointed
                    .update(cx, |page, cx| {
                        page.open_card_menu(&pointed_device, Some(event.position), window, cx)
                    })
                    .ok();
                cx.stop_propagation();
            })
            .key_context(CARD_KEY_CONTEXT)
            .on_action(move |_: &OpenCardMenu, window, cx| {
                menu_page
                    .update(cx, |page, cx| {
                        page.open_card_menu(&menu_device, None, window, cx)
                    })
                    .ok();
            })
            .on_key_down(move |event, window, cx| {
                let keystroke = &event.keystroke;
                if keystroke.modifiers.modified() {
                    return;
                }
                let moved = keyed
                    .update(cx, |page, cx| {
                        page.move_selection(&keyed_cards, index, &keystroke.key, window, cx)
                    })
                    .unwrap_or(false);
                if moved {
                    cx.stop_propagation();
                }
            })
            .child(
                canvas(
                    move |card, _, _| {
                        bounds.borrow_mut().insert(id.clone(), card);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(screen(device, &theme, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2H)
                    .px(space::S1)
                    .pb(space::S1)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(text::BODY)
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .line_height(gpui_kit::relative(text::TRUNCATED_LINE))
                                    .child(device.name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::S1H)
                                    .text_size(text::SMALL)
                                    .text_color(colors.text_muted)
                                    .child(presence_dot(device.presence.tone(), cx))
                                    .child(device.presence.status(crate::language::messages(cx))),
                            ),
                    )
                    .when_some(device.system, |card, system| {
                        card.child(
                            div()
                                .text_size(text::LABEL)
                                .text_color(colors.text_faint)
                                .child(system.name()),
                        )
                    }),
            )
            .into_any_element()
    }

    fn grid(&mut self, devices: &[Device], cx: &mut Context<Self>) -> impl IntoElement {
        let shown: Vec<&Device> = devices
            .iter()
            .filter(|device| self.filter == Filter::All || device.presence.is_online())
            .collect();
        self.card_focus
            .retain(|id, _| devices.iter().any(|device| &device.id == id));
        let cards: Cards = Rc::new(
            shown
                .iter()
                .map(|device| {
                    let focus = self
                        .card_focus
                        .entry(device.id.clone())
                        .or_insert_with(|| cx.focus_handle());
                    (device.id.clone(), focus.clone())
                })
                .collect(),
        );
        // The grid's one tab stop: the selected card, or the first while it is filtered out.
        let stop = shown
            .iter()
            .position(|device| self.selected.as_ref() == Some(&device.id))
            .unwrap_or(0);
        let cards: Vec<_> = shown
            .iter()
            .enumerate()
            .map(|(index, device)| self.card(index, device, &cards, index == stop, cx))
            .collect();
        div()
            .id("device-grid")
            .flex_1()
            .overflow_y_scroll()
            .p(space::S5)
            .child(
                div()
                    .grid()
                    .grid_cols(COLUMNS as u16)
                    .gap(space::S4)
                    .children(cards),
            )
    }

    fn skeleton(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let placeholder = theme.colors.hover;
        let card = |_| {
            div()
                .flex()
                .flex_col()
                .gap(space::S2)
                .p(space::S1H)
                .rounded(theme.radius.lg)
                .shadow(vec![inset_ring(colors.line, px(1.))])
                .child(
                    div()
                        .h(size::SCREENSHOT)
                        .rounded(theme.radius.shot)
                        .bg(placeholder),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .p(space::S1)
                        .child(
                            div()
                                .h(px(10.))
                                .w(px(110.))
                                .rounded(theme.radius.xs)
                                .bg(placeholder),
                        )
                        .child(
                            div()
                                .h(px(8.))
                                .w(px(150.))
                                .rounded(theme.radius.xs)
                                .bg(placeholder),
                        ),
                )
        };
        div().flex_1().p(space::S5).child(
            div()
                .grid()
                .grid_cols(3)
                .gap(space::S4)
                .children((0..3).map(card)),
        )
    }

    fn message(&self, state: Message, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let icon_color = if theme.is_high_contrast() {
            colors.text
        } else {
            colors.text_faint
        };
        let words = crate::language::messages(cx);
        let (icon, title, help, primary, secondary) = match state {
            Message::Empty => (
                Icon::Devices,
                SharedString::from(words.pair_empty_title()),
                SharedString::from(words.pair_empty_help()),
                Some(SharedString::from(words.pair_invitation_title())),
                Some(SharedString::from(words.pair_open())),
            ),
            Message::Unavailable(reason) => (
                Icon::Warning,
                crate::language::messages(cx)
                    .devices_devices_unavailable()
                    .into(),
                match reason {
                    Unavailable::Locked => Platform::CURRENT.locked_key_help(words),
                    Unavailable::Unreadable => crate::language::messages(cx).devices_unreadable(),
                    Unavailable::Failed => crate::language::messages(cx).devices_engine_failed(),
                }
                .into(),
                None,
                Some(
                    crate::language::messages(cx)
                        .devices_restart_skywalk()
                        .into(),
                ),
            ),
            Message::NoneOnline(count) => (
                Icon::Computers,
                crate::language::messages(cx)
                    .devices_no_computers_online()
                    .into(),
                words.devices_offline_count(count).into(),
                None,
                Some(crate::language::messages(cx).devices_show_all().into()),
            ),
        };
        let page = cx.entity().downgrade();
        div()
            .id("devices-message")
            .role(gpui_kit::Role::Status)
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(space::S4)
            .px(space::S10)
            .pb(px(60.))
            .child(icon.render(size::ICON_EMPTY, icon_color))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(space::S1H)
                    .child(
                        div()
                            .text_size(text::PAGE)
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .max_w(px(380.))
                            .text_center()
                            .text_size(text::BODY)
                            .line_height(gpui_kit::relative(1.5))
                            .text_color(colors.text_muted)
                            .child(help),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(space::S2)
                    .mt(space::S1)
                    .when_some(primary, |row, label| {
                        row.child(
                            TextButton::new("message-primary", label, ButtonKind::Primary)
                                .focus_on_click()
                                .on_click(move |_, _, cx| {
                                    if let Message::Empty = state {
                                        Pairing::global(cx)
                                            .update(cx, |pairing, cx| pairing.invite(cx));
                                    }
                                }),
                        )
                    })
                    .when_some(secondary, |row, label| {
                        row.child(
                            TextButton::new("message-secondary", label, ButtonKind::Secondary)
                                .when(matches!(state, Message::Empty), TextButton::focus_on_click)
                                .on_click(move |_, _, cx| match state {
                                    Message::NoneOnline(_) => {
                                        page.update(cx, |page, cx| {
                                            page.filter = Filter::All;
                                            cx.notify();
                                        })
                                        .ok();
                                    }
                                    Message::Unavailable(_) => cx.restart(),
                                    Message::Empty => Pairing::global(cx)
                                        .update(cx, |pairing, cx| pairing.choose_invitation(cx)),
                                }),
                        )
                    }),
            )
    }
}

#[derive(Clone, Copy)]
enum Message {
    Empty,
    Unavailable(Unavailable),
    NoneOnline(usize),
}

/// The computer a page selects first: the first listed.
/// The card a key moves to from the card at `index` of `count`, in rows of [`COLUMNS`]: the
/// arrows step across and down without wrapping, Home and End go to the ends.
fn grid_step(index: usize, count: usize, key: &str) -> Option<usize> {
    let next = match key {
        "left" => index.checked_sub(1)?,
        "right" => index + 1,
        "up" => index.checked_sub(COLUMNS)?,
        "down" => index + COLUMNS,
        "home" => 0,
        "end" => count.checked_sub(1)?,
        _ => return None,
    };
    (next < count && next != index).then_some(next)
}

fn first(devices: &Devices) -> Option<SharedString> {
    match devices {
        Devices::Ready(devices) => devices.first().map(|device| device.id.clone()),
        Devices::Loading | Devices::Unavailable(_) => None,
    }
}

/// The card's picture of the computer's screen, or what stands in for it: the picture, dimmed
/// while the computer reconnects; its system's logo, asleep while it is offline; or a line
/// saying why there is none. A line sweeps along the bottom while a picture is on its way.
fn screen(device: &Device, theme: &Theme, cx: &App) -> impl IntoElement {
    let colors = &theme.colors;
    let words = crate::language::messages(cx);
    let quiet = if theme.is_high_contrast() {
        colors.text
    } else {
        colors.text_faint
    };
    // A logo and its z's are a step brighter than a line of text.
    let mark = if theme.is_high_contrast() {
        colors.text
    } else {
        colors.text_muted
    };
    let frame = div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::S2H)
        .w_full()
        .h(size::SCREENSHOT)
        .rounded(theme.radius.shot)
        .overflow_hidden()
        .shadow(vec![inset_ring(colors.line, px(1.))]);
    let waiting = matches!(
        device.presence,
        Presence::Connecting | Presence::Reconnecting
    ) || device.screen == Screen::Loading;
    let shot = (device.presence == Presence::Connected)
        .then(|| Screenshots::global(cx).and_then(|shots| shots.read(cx).shot(&device.id)))
        .flatten();
    if let Some(shot) = shot {
        return frame
            .bg(colors.hover)
            .child(img(shot).size_full().object_fit(ObjectFit::Cover));
    }
    let frame = match (&device.screen, device.presence) {
        (
            Screen::Picture {
                wallpaper,
                front,
                back,
            },
            Presence::Connected | Presence::Connecting | Presence::Reconnecting,
        ) => {
            let window = |color: u32| -> Hsla { rgb(color).into() };
            frame
                .bg(window(*wallpaper))
                .child(
                    div()
                        .absolute()
                        .left(px(36.))
                        .top(px(29.))
                        .w(px(150.))
                        .h(px(90.))
                        .rounded(px(5.))
                        .bg(window(*front)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(132.))
                        .top(px(54.))
                        .w(px(126.))
                        .h(px(77.))
                        .rounded(px(5.))
                        .bg(window(*back)),
                )
                .when(device.presence != Presence::Connected, |frame| {
                    frame.child(div().absolute().inset_0().bg(colors.window.opacity(0.5)))
                })
        }
        (_, Presence::Offline) => match device.system {
            Some(system) => frame.child(asleep(&device.id, system, mark, cx)),
            None => frame
                .bg(colors.hover)
                .px(px(28.))
                .text_center()
                .text_size(text::SMALL)
                .line_height(gpui_kit::relative(1.45))
                .text_color(quiet)
                .child(words.devices_presence_offline_help()),
        },
        (_, presence) => match (presence.screen_note(words), device.system) {
            (Some(note), _) => frame
                .bg(colors.hover)
                .px(px(28.))
                .text_center()
                .text_size(text::SMALL)
                .line_height(gpui_kit::relative(1.45))
                .text_color(quiet)
                .child(note),
            (None, Some(system)) if waiting => {
                frame.bg(colors.hover).child(logo(system, mark, theme))
            }
            (None, None) if waiting => frame
                .bg(colors.hover)
                .text_size(text::SMALL)
                .text_color(quiet)
                .child(words.devices_loading_screen()),
            (None, _) => frame
                .bg(colors.hover)
                .text_size(text::SMALL)
                .text_color(quiet)
                .child(words.devices_no_picture()),
        },
    };
    frame.when(waiting, |frame| frame.child(sweep(&device.id, theme, cx)))
}

/// A system's logo where a screen would be.
fn logo(system: System, color: Hsla, theme: &Theme) -> Svg {
    let opacity = if theme.is_high_contrast() { 1. } else { 0.7 };
    system.logo().render(px(30.), color.opacity(opacity))
}

/// The logo of a computer that is asleep: it breathes, with three z's rising beside it. Still
/// when the system asks for reduced motion.
fn asleep(id: &SharedString, system: System, color: Hsla, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let still = cx.reduce_motion();
    let logo = logo(system, color, theme);
    let logo = if still {
        logo.into_any_element()
    } else {
        logo.with_animation(
            SharedString::from(format!("asleep-{id}")),
            Animation::new(Duration::from_millis(motion::BREATH)).repeat(),
            |logo, t| logo.opacity(1. - 0.55 * (PI * t).sin().powi(2)),
        )
        .into_any_element()
    };
    // Each z, from the smallest: where it sits from the logo's top right, its size, and how
    // far into the rise it starts.
    let zs = [(0., 0., 9., 0.), (8., 10., 11., 0.2), (17., 21., 13., 0.4)];
    div()
        .relative()
        .child(logo)
        .children(
            zs.into_iter()
                .enumerate()
                .map(|(index, (x, y, size, lead))| {
                    let z = div()
                        .absolute()
                        .left(px(47. + x))
                        .bottom(px(25. + y))
                        .text_size(px(size))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color)
                        .opacity(0.8)
                        .child("z");
                    if still {
                        return z.into_any_element();
                    }
                    z.with_animation(
                        SharedString::from(format!("asleep-{id}-z{index}")),
                        Animation::new(Duration::from_millis(motion::Z_RISE)).repeat(),
                        move |z, t| {
                            // Fades out as it rises, then comes back from below where it started.
                            let t = (t + 1. - lead) % 1.;
                            let (lift, opacity) = if t < 0.45 {
                                (t / 0.45, 0.8 * (1. - t / 0.45))
                            } else {
                                let back = (t - 0.45) / 0.55;
                                (back - 1., 0.8 * back)
                            };
                            z.mt(px(-4. * lift)).ml(px(3. * lift)).opacity(opacity)
                        },
                    )
                    .into_any_element()
                }),
        )
        .into_any_element()
}

/// The line along a screen's bottom while a picture is on its way: a light sweeping across, or
/// a still line when the system asks for reduced motion.
fn sweep(id: &SharedString, theme: &Theme, cx: &App) -> AnyElement {
    let ink = theme.colors.ink;
    let track = div().absolute().left_0().right_0().bottom_0().h(px(2.));
    if cx.reduce_motion() {
        return track.bg(ink.opacity(0.6)).into_any_element();
    }
    let half = |from: Hsla, to: Hsla| {
        div().flex_1().h_full().bg(linear_gradient(
            90.,
            linear_color_stop(from, 0.),
            linear_color_stop(to, 1.),
        ))
    };
    let light = div()
        .absolute()
        .top_0()
        .w(relative(0.5))
        .h_full()
        .flex()
        .child(half(ink.opacity(0.), ink))
        .child(half(ink, ink.opacity(0.)));
    track
        .overflow_hidden()
        .child(light.with_animation(
            SharedString::from(format!("sweep-{id}")),
            Animation::new(Duration::from_millis(motion::SWEEP)).repeat(),
            |light, t| light.left(relative(1.5 * t - 0.5)),
        ))
        .into_any_element()
}

impl Focusable for DevicesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DevicesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let devices = self.engine.read(cx).devices().clone();
        let body = match &devices {
            Devices::Loading => self.skeleton(cx).into_any_element(),
            Devices::Unavailable(reason) => self
                .message(Message::Unavailable(*reason), cx)
                .into_any_element(),
            Devices::Ready(list) if list.is_empty() => {
                self.message(Message::Empty, cx).into_any_element()
            }
            Devices::Ready(list)
                if self.filter == Filter::Online
                    && !list.iter().any(|device| device.presence.is_online()) =>
            {
                self.message(Message::NoneOnline(list.len()), cx)
                    .into_any_element()
            }
            Devices::Ready(list) => self.grid(list, cx).into_any_element(),
        };
        div()
            .id("devices")
            .track_focus(&self.focus)
            .aria_label(crate::language::messages(cx).devices_devices())
            .flex()
            .flex_col()
            .size_full()
            .child(self.header(&devices, cx))
            .child(body)
            .child(self.card_menu.clone())
    }
}

/// A card's menu: what can be opened on its computer.
fn card_entries(device: Option<Device>, tabs: &WeakEntity<TabService>, cx: &App) -> Vec<MenuEntry> {
    let Some(device) = device else {
        return Vec::new();
    };
    let words = crate::language::messages(cx);
    let forget = device.clone();
    let (desktop, files, terminal, camera) =
        (device.clone(), device.clone(), device.clone(), device);
    let (desktop_tabs, files_tabs, terminal_tabs, camera_tabs) =
        (tabs.clone(), tabs.clone(), tabs.clone(), tabs.clone());
    vec![
        MenuItem::new(words.devices_open_desktop(), move |window, cx| {
            if let Some(tabs) = desktop_tabs.upgrade() {
                crate::workbench::remote::show(&tabs, desktop.clone(), window, cx);
            }
        })
        .into_entry(),
        MenuItem::new(words.files_open(), move |window, cx| {
            if let Some(tabs) = files_tabs.upgrade() {
                crate::workbench::files::show(&tabs, files.clone(), window, cx);
            }
        })
        .into_entry(),
        MenuItem::new(words.terminal_open(), move |window, cx| {
            if let Some(tabs) = terminal_tabs.upgrade() {
                crate::workbench::terminal::show(&tabs, terminal.clone(), window, cx);
            }
        })
        .into_entry(),
        MenuItem::new(words.camera_open(), move |window, cx| {
            if let Some(tabs) = camera_tabs.upgrade() {
                crate::workbench::camera::show(&tabs, camera.clone(), window, cx);
            }
        })
        .into_entry(),
        MenuItem::new(words.devices_forget(), move |window, cx| {
            let words = crate::language::messages(cx);
            let answer = window.prompt(
                gpui_kit::PromptLevel::Warning,
                &words.devices_forget_title(forget.name.as_ref()),
                Some(&words.devices_forget_help()),
                &[
                    words.settings_cancel().as_str(),
                    words.devices_forget_confirm().as_str(),
                ],
                cx,
            );
            let endpoint = forget.id.to_string();
            let engine = Engine::global(cx).clone();
            cx.spawn(async move |cx| {
                if answer.await.ok() == Some(1) {
                    engine.update(cx, |engine, cx| {
                        engine.host_action(cx, move |core| core.unpair(endpoint).is_ok());
                    });
                }
            })
            .detach();
        })
        .into_entry(),
    ]
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{computers::Sample, theme::Scheme};

    #[test]
    fn the_arrows_step_through_rows_of_cards_without_wrapping() {
        let steps = |index| {
            ["left", "right", "up", "down", "home", "end"].map(|key| grid_step(index, 5, key))
        };
        assert_eq!(steps(0), [None, Some(1), None, Some(3), None, Some(4)]);
        assert_eq!(steps(2), [Some(1), Some(3), None, None, Some(0), Some(4)]);
        assert_eq!(steps(4), [Some(3), None, Some(1), None, Some(0), None]);
        assert_eq!(
            grid_step(0, 0, "end"),
            None,
            "an empty grid has no last card"
        );
    }

    fn sample() -> Vec<Device> {
        match Sample::List.devices() {
            Devices::Ready(devices) => devices,
            Devices::Loading | Devices::Unavailable(_) => unreachable!("the list sample is ready"),
        }
    }

    /// The tab strip as a person reads it: labels in order, the selected one starred.
    fn strip(tabs: &Entity<TabService>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| {
            let service = tabs.read(cx);
            service
                .tabs()
                .iter()
                .map(|tab| {
                    let star = if service.is_active(tab.id()) { "*" } else { "" };
                    format!("{star}{}", tab.label(cx))
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
    }

    #[gpui::test]
    fn a_computer_opens_in_one_tab_even_when_another_has_its_name(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
        });
        let tabs = cx.new(|_| TabService::new());
        let weak = tabs.downgrade();
        let (page, cx) = cx.add_window_view(|_, cx| DevicesPage::new(weak, cx));
        let devices = sample();
        let first = devices[0].clone();
        let namesake = Device {
            id: "namesake".into(),
            ..first.clone()
        };
        let second = devices[1].clone();
        let mut story = Vec::new();
        for device in [&first, &second, &first, &namesake] {
            page.update_in(cx, |page, window, cx| page.open(device, window, cx));
            story.push(strip(&tabs, cx));
        }
        assert_eq!(
            story,
            [
                format!("*{}", first.name),
                format!("{} *{}", first.name, second.name),
                format!("*{} {}", first.name, second.name),
                format!("{0} {1} *{0}", first.name, second.name),
            ]
        );
    }

    #[gpui::test]
    fn shift_f10_and_the_menu_key_open_a_card_menu_that_opens_the_computers_files(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys(crate::app::key_bindings(Platform::CURRENT));
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
        });
        let tabs = cx.new(|_| TabService::new());
        let weak = tabs.downgrade();
        let (page, cx) = cx.add_window_view(|_, cx| DevicesPage::new(weak, cx));
        let first = sample()[0].clone();
        let menu = page.read_with(cx, |page, _| page.card_menu.clone());
        let focus_first_card = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let card = page.read(cx).card_focus[&first.id].clone();
                window.focus(&card, cx);
            });
        };
        // Shift+F10 and the Menu key, which open a context menu on every system, act on the card
        // that has the keyboard.
        for keys in ["shift-f10", "menu"] {
            focus_first_card(cx);
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            assert!(menu.read_with(cx, |menu, _| menu.is_open()), "{keys}");
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(!menu.read_with(cx, |menu, _| menu.is_open()), "{keys}");
        }
        focus_first_card(cx);
        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        // Open Desktop is highlighted first; Open Files is next.
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        let opened = cx.update(|_, cx| {
            tabs.read(cx)
                .tabs()
                .iter()
                .map(|tab| {
                    let kind = match tab.view().downcast::<crate::workbench::files::FilesTab>() {
                        Ok(_) => "files",
                        Err(_) => "desktop",
                    };
                    format!("{kind}: {}", tab.label(cx))
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(opened, [format!("files: {}", first.name)]);
        assert!(!menu.read_with(cx, |menu, _| menu.is_open()));
    }
}
