// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The tab a computer opens in: the other computer's desktop.
//!
//! The tab owns a [`DesktopSession`] and draws it. While the desktop is live it polls the
//! decoder for the newest picture and draws it from one GPU texture that each picture
//! refreshes in place, with the other computer's cursor over it when that comes apart from
//! the picture. Pointer, scroll and keys on the picture go to the other computer; the
//! window's own shortcuts, such as closing the tab, still act here first. A floating
//! toolbar names the computer and ends the connection; any other state is a card over the
//! dimmed last picture, saying what happened and what can be done.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::{
    App, AppContext, Bounds, Context, DevicePixels, DynamicTexture, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, ParentElement, Pixels,
    Point, Render, ScrollEvent, SharedString, Size, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, canvas, div, prelude::FluentBuilder, px, size,
};
use vnilink_app::{FfiDisplay, FfiPointerButton};

use crate::{
    computers::Device,
    desktop::{
        CursorUpdate, Desktop, DesktopSession, Frame, HeldModifiers, Phase, Wheel, local_point,
        placement, remote_point, usage_for_key_name,
    },
    icons::Icon,
    settings::Settings,
    theme::{Theme, space, text},
    ui::{ButtonKind, TextButton, Tone, presence_dot},
    workbench::{CloseTab, tabs::TabItem},
};

/// How often the decoder is asked for a newer picture.
const FRAME_CHECK: Duration = Duration::from_millis(4);
const CARD_WIDTH: Pixels = px(400.);

const BUTTONS: [MouseButton; 5] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::Navigate(NavigationDirection::Back),
    MouseButton::Navigate(NavigationDirection::Forward),
];

pub struct RemoteTab {
    device: Device,
    session: Entity<DesktopSession>,
    focus: FocusHandle,
    picture: Option<Texture>,
    cursor: Cursor,
    /// The display the picture shows, and the layout version the picture came with.
    display: Option<(FfiDisplay, u64)>,
    /// Where the picture was last drawn, written while it is laid out.
    shown: Rc<Cell<Bounds<Pixels>>>,
    wheel: Wheel,
    modifiers: HeldModifiers,
    /// The buttons the other computer was told are down.
    pressed: Vec<FfiPointerButton>,
    hovered: bool,
    muted: bool,
    frames: Option<Task<()>>,
    _session: Subscription,
    _blur: Subscription,
}

/// A GPU texture holding a picture, released with it.
struct Texture {
    texture: DynamicTexture,
    size: Size<u32>,
}

impl Drop for Texture {
    fn drop(&mut self) {
        self.texture.remove();
    }
}

/// The other computer's cursor, when it comes apart from the picture.
#[derive(Default)]
struct Cursor {
    image: Option<(Texture, (u16, u16))>,
    at: (i32, i32),
    visible: bool,
    separate: bool,
}

impl RemoteTab {
    pub fn new(device: Device, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| DesktopSession::new(device.clone(), cx));
        Self::with_session(device, session, window, cx)
    }

    /// A tab showing `phase` without connecting, over a made-up picture, for a sample.
    pub fn sample(
        device: Device,
        phase: Phase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let session = cx.new(|_| DesktopSession::sample(device.clone(), phase));
        let mut tab = Self::with_session(device, session, window, cx);
        let picture = size(1920, 1080);
        let pixels = sample_picture(picture);
        tab.picture = window
            .create_dynamic_texture(device_size(picture), &pixels, picture.width * 4)
            .ok()
            .map(|texture| Texture {
                texture,
                size: picture,
            });
        tab
    }

    fn with_session(
        device: Device,
        session: Entity<DesktopSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let observed = cx.observe_in(&session, window, |this, _, window, cx| {
            this.session_changed(window, cx)
        });
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.let_go(cx);
            vnilink_app::hide_pointer(false);
        });
        cx.on_release(|_, _| vnilink_app::hide_pointer(false))
            .detach();
        Self {
            device,
            session,
            focus,
            picture: None,
            cursor: Cursor::default(),
            display: None,
            shown: Rc::default(),
            wheel: Wheel::default(),
            modifiers: HeldModifiers::default(),
            pressed: Vec::new(),
            hovered: false,
            muted: false,
            frames: None,
            _session: observed,
            _blur: blur,
        }
    }

    /// The computer this tab is connected to; a computer has at most one tab.
    pub fn device_id(&self) -> &SharedString {
        &self.device.id
    }

    fn session_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.session.read(cx).desktop().is_some();
        match (live, self.frames.is_some()) {
            (true, false) => {
                self.frames = Some(cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(FRAME_CHECK).await;
                        let pulled = this.update_in(cx, |this, window, cx| this.pull(window, cx));
                        if !matches!(pulled, Ok(true)) {
                            return;
                        }
                    }
                }));
            }
            (false, true) => {
                self.frames = None;
                self.pressed.clear();
                self.modifiers.release();
                self.cursor = Cursor::default();
            }
            _ => {}
        }
        cx.notify();
    }

    /// Takes the newest picture and cursor; `false` once the desktop has closed.
    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(desktop) = self.session.read(cx).desktop().cloned() else {
            self.frames = None;
            return false;
        };
        if let Some(frame) = desktop.viewer.poll() {
            self.show(&frame, &desktop, window, cx);
        }
        if let Some(update) = desktop.viewer.poll_cursor() {
            self.move_cursor(update, desktop.viewer.separate_cursor(), window);
            cx.notify();
        }
        true
    }

    fn show(
        &mut self,
        frame: &Frame,
        desktop: &Desktop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picture = frame.size();
        let stride = frame.stride() as u32;
        match &self.picture {
            Some(shown) if shown.size == picture => {
                let whole = Bounds::new(Point::default(), device_size(picture));
                if let Err(error) =
                    window.update_dynamic_texture(shown.texture, whole, frame.pixels(), stride)
                {
                    tracing::debug!(%error, "a picture was skipped");
                }
            }
            _ => {
                self.picture = None;
                match window.create_dynamic_texture(device_size(picture), frame.pixels(), stride) {
                    Ok(texture) => {
                        self.picture = Some(Texture {
                            texture,
                            size: picture,
                        });
                        cx.notify();
                    }
                    Err(error) => tracing::warn!(%error, "the picture could not be drawn"),
                }
            }
        }
        let (id, revision) = frame.display();
        if self.display.as_ref().map(|(display, at)| (display.id, *at)) != Some((id, revision)) {
            let display = desktop
                .service
                .topology()
                .ok()
                .and_then(|displays| displays.into_iter().find(|display| display.id == id));
            self.display = display.map(|display| (display, revision));
        }
    }

    fn move_cursor(&mut self, update: CursorUpdate, separate: bool, window: &mut Window) {
        self.cursor.at = update.at;
        self.cursor.visible = update.visible;
        self.cursor.separate = separate;
        if let Some(image) = update.image {
            self.cursor.image = None;
            let width = image.size.width * 4;
            if let Ok(texture) =
                window.create_dynamic_texture(device_size(image.size), &image.bgra, width)
            {
                let texture = Texture {
                    texture,
                    size: image.size,
                };
                self.cursor.image = Some((texture, image.hotspot));
            }
        }
    }

    fn desktop(&self, cx: &App) -> Option<std::sync::Arc<Desktop>> {
        self.session.read(cx).desktop().cloned()
    }

    fn point(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(desktop), Some((display, revision))) = (self.desktop(cx), &self.display) else {
            return;
        };
        let Some((x, y)) = remote_point(position, self.shown.get(), display) else {
            return;
        };
        if let Err(error) = desktop.service.submit_pointer(x, y, display.id, *revision) {
            tracing::debug!(%error, "the pointer was not sent");
        }
    }

    fn button(&mut self, button: MouseButton, down: bool, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop(cx) else {
            return;
        };
        let swap = Settings::global(cx).read(cx).get().input.swap_mouse_buttons;
        let button = match (button, swap) {
            (MouseButton::Left, false) | (MouseButton::Right, true) => FfiPointerButton::Left,
            (MouseButton::Right, false) | (MouseButton::Left, true) => FfiPointerButton::Right,
            (MouseButton::Middle, _) => FfiPointerButton::Middle,
            (MouseButton::Navigate(NavigationDirection::Back), _) => FfiPointerButton::Back,
            (MouseButton::Navigate(NavigationDirection::Forward), _) => FfiPointerButton::Forward,
        };
        let held = self.pressed.iter().position(|pressed| *pressed == button);
        match (down, held) {
            (true, None) => self.pressed.push(button),
            (false, Some(index)) => {
                self.pressed.remove(index);
            }
            _ => return,
        }
        if let Err(error) = desktop.service.submit_button(button, down) {
            tracing::debug!(%error, "a button was not sent");
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.point(event.position, cx);
        self.button(event.button, true, cx);
        cx.stop_propagation();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.button(event.button, false, cx);
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop(cx) else {
            return;
        };
        let reverse = Settings::global(cx).read(cx).get().input.reverse_scrolling;
        if let Some((across, down)) = self.wheel.scroll(event.delta, reverse)
            && let Err(error) = desktop.service.submit_precise_wheel(across, down)
        {
            tracing::debug!(%error, "a scroll was not sent");
        }
        cx.stop_propagation();
    }

    fn key(
        &mut self,
        usage: Option<u16>,
        key: &str,
        down: bool,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(desktop) = self.desktop(cx) else {
            return;
        };
        let Some(usage) = usage.or_else(|| usage_for_key_name(key)) else {
            return;
        };
        if let Err(error) = desktop.service.submit_local_key(usage, down, text, false) {
            tracing::debug!(%error, "a key was not sent");
        }
        cx.stop_propagation();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let text = event
            .keystroke
            .key_char
            .clone()
            .filter(|text| !text.chars().any(char::is_control))
            .unwrap_or_default();
        let usage = vnilink_app::pressed_key_usage();
        self.key(usage, &event.keystroke.key, true, text, cx);
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let usage = vnilink_app::pressed_key_usage();
        self.key(usage, &event.keystroke.key, false, String::new(), cx);
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(desktop) = self.desktop(cx) else {
            return;
        };
        let changes = self
            .modifiers
            .change(vnilink_app::pressed_key_usage(), event.modifiers);
        for (usage, down) in changes {
            if let Err(error) = desktop
                .service
                .submit_local_key(usage, down, String::new(), false)
            {
                tracing::debug!(%error, "a modifier was not sent");
            }
        }
    }

    /// Lets go of every key and button, as when the picture loses the keyboard.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        self.modifiers.release();
        self.pressed.clear();
        if let Some(desktop) = self.desktop(cx)
            && let Err(error) = desktop.service.release_input()
        {
            tracing::debug!(%error, "held keys were not let go");
        }
    }

    fn picture(&self, cx: &App) -> impl IntoElement {
        let choice = Settings::global(cx)
            .read(cx)
            .get()
            .remote_desktop
            .picture_size;
        let shown = self.shown.clone();
        let picture = self
            .picture
            .as_ref()
            .map(|picture| (picture.texture, picture.size));
        let cursor = self
            .cursor
            .image
            .as_ref()
            .filter(|_| self.cursor.separate && self.cursor.visible)
            .map(|(image, hotspot)| (image.texture, image.size, *hotspot, self.cursor.at));
        canvas(
            move |area, window, _| {
                let (_, picture_size) = picture?;
                let at = placement(picture_size, area, window.scale_factor(), choice);
                shown.set(at);
                Some(at)
            },
            move |_, at, window, _| {
                let (Some((texture, picture_size)), Some(at)) = (picture, at) else {
                    return;
                };
                if let Err(error) = window.paint_dynamic_texture(at, texture) {
                    tracing::debug!(%error, "the picture was not painted");
                }
                let Some((image, image_size, (hot_x, hot_y), (x, y))) = cursor else {
                    return;
                };
                let corner = (x - i32::from(hot_x), y - i32::from(hot_y));
                let (origin, scale) = local_point(corner, picture_size, at);
                let drawn = size(
                    px(image_size.width as f32 * scale),
                    px(image_size.height as f32 * scale),
                );
                if let Err(error) = window.paint_dynamic_texture(Bounds::new(origin, drawn), image)
                {
                    tracing::debug!(%error, "the cursor was not painted");
                }
            },
        )
        .absolute()
        .size_full()
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let session = self.session.read(cx);
        let controlling = session.controlling();
        let name = &self.device.name;
        let label = match controlling {
            true => format!("Controlling {name}"),
            false => format!("Viewing {name}"),
        };
        let tone = if controlling { Tone::Ok } else { Tone::Waiting };
        div()
            .absolute()
            .top(space::S3)
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("remote-toolbar")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .pl(space::S3)
                    .pr(space::S1)
                    .py(space::S1)
                    .rounded(theme.radius.lg)
                    .bg(colors.overlay)
                    .shadow(theme.float())
                    .text_size(text::CONTROL)
                    .text_color(colors.text)
                    .child(presence_dot(tone, cx))
                    .child(label)
                    .child(
                        TextButton::new(
                            "remote-mute",
                            if self.muted { "Unmute" } else { "Mute" },
                            ButtonKind::Ghost,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.muted = !this.muted;
                            if let Some(desktop) = this.desktop(cx) {
                                desktop.audio.set_muted(this.muted);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        TextButton::new("remote-disconnect", "Disconnect", ButtonKind::Danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.session
                                    .update(cx, |session, cx| session.disconnect(cx));
                            })),
                    ),
            )
    }

    fn card(&self, phase: &Phase, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let name = self.device.name.as_ref();
        let close = || {
            TextButton::new("remote-close", "Close tab", ButtonKind::Secondary)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx))
        };
        let cancel = |label: &'static str| {
            TextButton::new("remote-cancel", label, ButtonKind::Secondary)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx))
        };
        let (title, body, buttons): (String, String, Vec<TextButton>) = match phase {
            Phase::Connecting => (
                format!("Connecting to {name}…"),
                "This can take a few seconds.".to_owned(),
                vec![cancel("Cancel")],
            ),
            Phase::Waiting => (
                format!("Waiting for {name}"),
                format!(
                    "Someone at {name} needs to accept this computer. Unanswered requests are \
                     declined after 2 minutes."
                ),
                vec![cancel("Cancel")],
            ),
            Phase::Reconnecting => (
                format!("Reconnecting to {name}…"),
                "The connection dropped. Keys and the pointer stay here until it’s back."
                    .to_owned(),
                vec![
                    TextButton::new("remote-disconnect", "Disconnect", ButtonKind::Secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session
                                .update(cx, |session, cx| session.disconnect(cx));
                        })),
                ],
            ),
            Phase::Ended(ending) => {
                let wording = ending.wording(name);
                let mut buttons = vec![close()];
                if let Some(retry) = wording.retry {
                    buttons.push(
                        TextButton::new("remote-retry", retry, ButtonKind::Primary).on_click(
                            cx.listener(|this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.session.update(cx, |session, cx| session.retry(cx));
                            }),
                        ),
                    );
                }
                (wording.title, wording.body, buttons)
            }
            Phase::Live => unreachable!("a live desktop shows no card"),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .when(self.picture.is_some(), |scrim| scrim.bg(colors.scrim))
            .child(
                div()
                    .id("remote-card")
                    .occlude()
                    .w(CARD_WIDTH)
                    .flex()
                    .flex_col()
                    .gap(space::S2)
                    .p(space::S6)
                    .rounded(theme.radius.lg)
                    .bg(colors.panel)
                    .shadow(theme.float())
                    .child(
                        div()
                            .text_size(text::PAGE)
                            .text_color(colors.text)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(text::BODY)
                            .text_color(colors.text_secondary)
                            .child(body),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(space::S2)
                            .pt(space::S3)
                            .children(buttons),
                    ),
            )
    }
}

fn device_size(size: Size<u32>) -> Size<DevicePixels> {
    Size {
        width: DevicePixels(size.width as i32),
        height: DevicePixels(size.height as i32),
    }
}

/// A calm gradient standing in for another computer's screen in a sample.
fn sample_picture(picture: Size<u32>) -> Vec<u8> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let mut pixels = vec![0; width * height * 4];
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (index % width, index / width);
        let across = (x * 255 / width) as u8;
        let down = (y * 255 / height) as u8;
        pixel.copy_from_slice(&[150 + down / 3, 90 + across / 4, 40 + down / 5, 255]);
    }
    pixels
}

impl Focusable for RemoteTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabItem for RemoteTab {
    fn label(&self, _: &App) -> SharedString {
        self.device.name.clone()
    }

    fn icon(&self, _: &App) -> Icon {
        Icon::RemoteDesktop
    }

    fn presence(&self, cx: &App) -> Option<Tone> {
        Some(match self.session.read(cx).phase() {
            Phase::Live => Tone::Ok,
            Phase::Connecting | Phase::Waiting | Phase::Reconnecting => Tone::Waiting,
            Phase::Ended(_) => Tone::Idle,
        })
    }
}

impl Render for RemoteTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let phase = self.session.read(cx).phase().clone();
        let live = phase == Phase::Live;
        let controlling = live && self.session.read(cx).controlling();
        let hide =
            controlling && self.hovered && self.cursor.separate && self.focus.is_focused(window);
        vnilink_app::hide_pointer(hide);
        let mut stage = div()
            .id("remote")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.colors.stage)
            .child(self.picture(cx));
        if live {
            stage =
                stage
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.hovered = *hovered;
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        this.point(event.position, cx)
                    }))
                    .on_any_mouse_down(cx.listener(Self::mouse_down))
                    .on_scroll(cx.listener(Self::scroll))
                    .on_key_down(cx.listener(Self::key_down))
                    .on_key_up(cx.listener(Self::key_up))
                    .on_modifiers_changed(cx.listener(Self::modifiers_changed));
            for button in BUTTONS {
                stage = stage
                    .on_mouse_up(button, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(button, cx.listener(Self::mouse_up));
            }
            stage = stage.child(self.toolbar(cx));
        } else {
            stage = stage.child(self.card(&phase, cx));
        }
        stage
    }
}
