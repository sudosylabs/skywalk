// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Home's Devices page: the paired computers as cards, with their presence and a picture of
//! their screen, and the states before there are any to show. It shows what the
//! [`Engine`] publishes.

use std::{f32::consts::PI, time::Duration};

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, Entity, FocusHandle, Focusable,
    FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Svg, WeakEntity, Window, base::Button, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px, relative, rgb,
};

use super::PanelHeader;
use crate::{
    computers::{Device, Devices, Presence, Screen, System, Unavailable},
    engine::Engine,
    icons::Icon,
    pairing::Pairing,
    theme::{Theme, inset_ring, motion, size, space, text},
    ui::{ButtonKind, Segmented, TextButton, presence_dot, vertical_divider},
    workbench::tabs::TabService,
};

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
    _engine: Subscription,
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
        Self {
            engine,
            tabs,
            filter: Filter::All,
            selected,
            focus: cx.focus_handle(),
            _engine: subscription,
        }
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

    fn card(&self, index: usize, device: &Device, cx: &mut Context<Self>) -> AnyElement {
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
        Button::new(("device", index))
            .accessibility_label(SharedString::from(
                crate::language::messages(cx).devices_card_label(
                    device.name.as_ref(),
                    device.presence.status(crate::language::messages(cx)),
                ),
            ))
            .selected(selected)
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

    fn grid(&self, devices: &[Device], cx: &mut Context<Self>) -> impl IntoElement {
        let cards: Vec<_> = devices
            .iter()
            .filter(|device| self.filter == Filter::All || device.presence.is_online())
            .enumerate()
            .map(|(index, device)| self.card(index, device, cx))
            .collect();
        div()
            .id("device-grid")
            .flex_1()
            .overflow_y_scroll()
            .p(space::S5)
            .child(div().grid().grid_cols(3).gap(space::S4).children(cards))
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
                    Unavailable::Locked => crate::language::messages(cx).devices_locked(),
                    Unavailable::Unreadable => crate::language::messages(cx).devices_unreadable(),
                    Unavailable::Failed => crate::language::messages(cx).devices_engine_failed(),
                }
                .into(),
                None,
                Some(
                    crate::language::messages(cx)
                        .devices_restart_vnilink()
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
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{computers::Sample, platform::Platform, theme::Scheme};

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
}
