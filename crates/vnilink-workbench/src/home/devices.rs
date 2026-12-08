// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Home's Devices page: the paired computers as cards, with their presence and a picture of
//! their screen, and the states before there are any to show. It shows what the
//! [`Engine`] publishes.

use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, WeakEntity, Window, base::Button, div, prelude::FluentBuilder as _, px, rgb,
};

use crate::{
    computers::{Device, Devices, Presence, Screen, Unavailable},
    engine::Engine,
    icons::Icon,
    pairing::Pairing,
    theme::{Theme, inset_ring, size, space, text},
    ui::{ButtonKind, Segmented, TextButton, presence_dot, vertical_divider},
    workbench::{remote::RemoteTab, tabs::TabService},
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
        let device = device.clone();
        let existing = tabs
            .read(cx)
            .tabs()
            .iter()
            .find(|tab| {
                tab.view()
                    .downcast::<RemoteTab>()
                    .is_ok_and(|remote| remote.read(cx).device_id() == &device.id)
            })
            .map(|tab| tab.id());
        match existing {
            Some(id) => tabs.update(cx, |tabs, cx| tabs.select(id, window, cx)),
            None => {
                crate::workbench::tabs::open_new(&tabs, window, cx, |window, cx| {
                    RemoteTab::new(device, window, cx)
                });
            }
        }
    }

    fn header(&self, devices: &Devices, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let (note, filter, pair) = match devices {
            Devices::Loading => (Some("Loading computers…".to_owned()), false, true),
            Devices::Unavailable(_) => (None, false, true),
            Devices::Ready(list) if list.is_empty() => (None, false, false),
            Devices::Ready(list) => (Some(list.len().to_string()), true, true),
        };
        let unavailable = matches!(devices, Devices::Unavailable(_));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2H)
            .h(size::PANEL_HEADER)
            .px(space::S5)
            .border_b_1()
            .border_color(colors.line)
            .child(
                div()
                    .text_size(text::PAGE)
                    .font_weight(FontWeight::MEDIUM)
                    .child("Devices"),
            )
            .when_some(note, |head, note| {
                head.child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_faint)
                        .child(note),
                )
            })
            .child(div().flex_1())
            .when(filter, |head| {
                let selected = match self.filter {
                    Filter::All => 0,
                    Filter::Online => 1,
                };
                let page = cx.entity().downgrade();
                head.child(
                    Segmented::new("filter", "Show", ["All", "Online"], selected).on_change(
                        move |index, _, cx| {
                            page.update(cx, |page, cx| {
                                page.filter = if index == 0 {
                                    Filter::All
                                } else {
                                    Filter::Online
                                };
                                cx.notify();
                            })
                            .ok();
                        },
                    ),
                )
                .child(vertical_divider(cx))
            })
            .when(pair, |head| {
                head.child(
                    TextButton::new("pair", "Pair a computer", ButtonKind::Secondary)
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
            .accessibility_label(SharedString::from(format!(
                "{}, {}",
                device.name,
                device.presence.status()
            )))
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
            .child(screen(device, &theme))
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
                                    .child(device.presence.status()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::LABEL)
                            .text_color(colors.text_faint)
                            .child(device.os.clone()),
                    ),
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
        let (icon, title, help, primary, secondary): (Icon, &str, SharedString, Option<&str>, Option<&str>) = match state {
            Message::Empty => (
                Icon::Devices,
                "Bring your computers together",
                "Pair this computer with another to see it here. One of them makes an invitation; the other opens it.".into(),
                Some("Invite another computer"),
                Some("Open an invitation…"),
            ),
            Message::Unavailable(reason) => (
                Icon::Warning,
                "Devices unavailable",
                match reason {
                    Unavailable::Locked => "VniLink keeps its key in your keychain, which is locked. Unlock it, then restart VniLink.",
                    Unavailable::Unreadable => "This computer's VniLink data was found but cannot be read. Restart VniLink to try again.",
                    Unavailable::Failed => "Unable to read devices from the connection engine. Restart VniLink to try again.",
                }
                .into(),
                None,
                Some("Restart VniLink"),
            ),
            Message::NoneOnline(count) => (
                Icon::Computers,
                "No computers online",
                match count {
                    1 => "Your paired computer is offline. It may be asleep, off, or not running VniLink.".into(),
                    _ => SharedString::from(format!(
                        "Your {count} paired computers are offline. They may be asleep, off, or not running VniLink."
                    )),
                },
                None,
                Some("Show all"),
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

/// The card's picture of the computer's screen, or what stands in for it.
fn screen(device: &Device, theme: &Theme) -> impl IntoElement {
    let colors = &theme.colors;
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
    match (&device.screen, device.presence.screen_note()) {
        (
            Screen::Picture {
                wallpaper,
                front,
                back,
            },
            None,
        ) => {
            let window = |color: u32| -> Hsla { rgb(color).into() };
            frame
                .bg(window(*wallpaper))
                .when(device.presence == Presence::Reconnecting, |frame| {
                    frame.opacity(0.55)
                })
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
                .into_any_element()
        }
        (Screen::Loading, None) => frame
            .bg(colors.hover)
            .text_size(text::SMALL)
            .text_color(colors.text_faint)
            .child(
                div()
                    .size(px(14.))
                    .rounded_full()
                    .border_2()
                    .border_color(colors.line_strong),
            )
            .child("Loading screen…")
            .into_any_element(),
        (Screen::None, None) => frame
            .bg(colors.hover)
            .text_size(text::SMALL)
            .text_color(if theme.is_high_contrast() {
                colors.text
            } else {
                colors.text_faint
            })
            .child("No picture of its screen yet")
            .into_any_element(),
        (_, note) => frame
            .bg(colors.hover)
            .px(px(28.))
            .text_center()
            .text_size(text::SMALL)
            .line_height(gpui_kit::relative(1.45))
            .text_color(if theme.is_high_contrast() {
                colors.text
            } else {
                colors.text_faint
            })
            .when_some(note, |frame, note| frame.child(note))
            .into_any_element(),
    }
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
            .aria_label("Devices")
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
