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
//! the picture. A tab that isn't painted, because another tab is in front or the window is
//! hidden, leaves the newest picture in the decoder until it can paint.
//!
//! Pointer, scroll and keys on the picture go to the other computer while this one controls
//! it; the window's own shortcuts, such as closing the tab, still act here first. In
//! Characters typing the tab takes text from input methods too: a composition stays here
//! until it is committed, and then goes as text. With Accessibility allowed, system
//! shortcuts such as ⌘Tab go to the other computer while the picture has the keyboard.
//! The release keys ([`release_keys`]) never go: they take the keyboard back and put it on
//! the session bar, and Escape there gives it back to the picture.
//!
//! The session bar ([`bar`]) runs the connection; any state but a live desktop is a card
//! ([`card`]) over the dimmed last picture, saying what happened and what can be done.

mod bar;
mod card;
mod ime;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext, Bounds, Context, ElementInputHandler, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, ParentElement, Pixels,
    Point, Render, ScrollEvent, SharedString, Size, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, actions, canvas, div, prelude::FluentBuilder as _, px, size,
};
use skywalk_app::{FfiDisplay, FfiPointerButton};

use self::bar::Bar;
pub use self::{bar::BAR_KEY_CONTEXT, card::CONFIRM_KEY_CONTEXT};
use super::texture::{Pending, Texture, Upload};
use crate::{
    computers::Device,
    desktop::{
        CursorImage, CursorUpdate, Desktop, DesktopSession, Frame, HeldModifiers, Phase, Wheel,
        local_point, placement, remote_point, usage_for_key_name,
    },
    icons::Icon,
    platform::Platform,
    settings::{
        Settings,
        model::{PictureSize, Typing},
    },
    theme::{Theme, space},
    ui::Tone,
    workbench::tabs::{Part, Surface, TabItem, TabService},
};
use std::time::Instant;

/// Shows `device`'s remote desktop: its tab when one is open, else a new one.
pub fn show(tabs: &Entity<TabService>, device: Device, window: &mut Window, cx: &mut App) {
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
            crate::workbench::tabs::open_new(tabs, window, cx, |window, cx| {
                RemoteTab::new(device, window, cx)
            });
        }
    }
}

/// How often the decoder is asked for a newer picture.
const FRAME_CHECK: Duration = Duration::from_millis(4);

actions!(
    remote,
    [
        /// Takes the keyboard back from the other computer and puts it on the session bar.
        ReleaseKeyboard,
        /// Gives the keyboard back to the picture from the session bar.
        ReturnToPicture,
        /// Answers the question before restarting or shutting down with Cancel.
        DismissConfirmation,
    ]
);

/// The keys that take the keyboard back from the picture: Control-Option-Escape on a Mac,
/// Control-Alt-Home elsewhere, where Control-Escape belongs to the Start menu.
pub fn release_keys(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOs => "ctrl-alt-escape",
        Platform::Windows | Platform::Linux => "ctrl-alt-home",
    }
}

/// The key context of a desktop's picture.
pub const KEY_CONTEXT: &str = "RemoteDesktop";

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
    presentation: super::texture::Presentation<Frame>,
    cursor: Cursor,
    /// The display the picture shows, and the layout version the picture came with.
    display: Option<(FfiDisplay, u64)>,
    /// How big this tab draws the picture; it starts as the setting says.
    picture_size: PictureSize,
    /// The tab's area and where the picture was last drawn in it, written while it is laid out.
    area: Rc<Cell<Bounds<Pixels>>>,
    shown: Rc<Cell<Bounds<Pixels>>>,
    /// The pointer over the tab, which a picture at its original size follows.
    pointer: Rc<Cell<Option<Point<Pixels>>>>,
    wheel: Wheel,
    modifiers: HeldModifiers,
    /// The buttons and keys the other computer was told are down, so each comes up once.
    pressed: Vec<FfiPointerButton>,
    keys: Vec<u16>,
    /// An input method's text that isn't committed yet.
    composing: Option<String>,
    /// Whether system shortcuts are taken for the other computer.
    capturing: bool,
    hovered: bool,
    bar: Bar,
    /// Restart or shut down is being asked, in a card with these focus handles.
    confirming: bool,
    confirm: FocusHandle,
    confirm_cancel: FocusHandle,
    frames: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The other computer's cursor, when it comes apart from the picture.
#[derive(Default)]
struct Cursor {
    image: Option<(Texture, (u16, u16))>,
    pending: Pending<CursorImage>,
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
        tab.picture = Texture::new(picture, &pixels, picture.width * 4, window);
        tab.display = Some((
            FfiDisplay {
                id: 1,
                origin_x: 0,
                origin_y: 0,
                width: 2560,
                height: 1440,
                rotation_deg: 0,
                scale_percent: 200,
                revision: 1,
            },
            1,
        ));
        tab
    }

    /// Shows a part of the sample tab that otherwise waits for a person: `details`, `confirm`
    /// or `more`.
    pub fn sample_show(&mut self, part: &str, window: &mut Window, cx: &mut Context<Self>) {
        match part {
            "details" => self.bar.details = true,
            "confirm" => self.confirm_power(window, cx),
            "more" => self.bar.open_more(window, cx),
            "notice" => {
                let name = self.device.name.clone();
                self.session.update(cx, |session, cx| {
                    session.say(
                        crate::language::messages(cx).system_scheduled(
                            "restart",
                            name.as_ref(),
                            30,
                        ),
                        cx,
                    )
                });
            }
            _ => {}
        }
        cx.notify();
    }

    fn with_session(
        device: Device,
        session: Entity<DesktopSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let picture_size = Settings::global(cx)
            .read(cx)
            .get()
            .remote_desktop
            .picture_size;
        let (bar, bar_subscriptions) = Bar::new(window, cx);
        let mut subscriptions = vec![
            cx.observe_in(&session, window, |this, _, window, cx| {
                this.session_changed(window, cx)
            }),
            cx.on_focus(&focus, window, Self::sync_keyboard),
            cx.on_blur(&focus, window, Self::sync_keyboard),
            cx.observe_window_activation(window, Self::sync_keyboard),
        ];
        subscriptions.extend(bar_subscriptions);
        cx.on_release(|this, cx| {
            skywalk_app::hide_pointer(false);
            if let Some(desktop) = this.session.read(cx).desktop() {
                desktop.service.capture_system_keys(false).ok();
            }
        })
        .detach();
        Self {
            device,
            session,
            focus,
            picture: None,
            presentation: Default::default(),
            cursor: Cursor::default(),
            display: None,
            picture_size,
            area: Rc::default(),
            shown: Rc::default(),
            pointer: Rc::default(),
            wheel: Wheel::default(),
            modifiers: HeldModifiers::default(),
            pressed: Vec::new(),
            keys: Vec::new(),
            composing: None,
            capturing: false,
            hovered: false,
            bar,
            confirming: false,
            confirm: cx.focus_handle(),
            confirm_cancel: cx.focus_handle(),
            frames: None,
            _subscriptions: subscriptions,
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
                self.presentation = Default::default();
                self.bar.reveal(cx);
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
                self.picture = None;
                self.presentation = Default::default();
                self.shown.set(Bounds::default());
                self.display = None;
                self.pressed.clear();
                self.keys.clear();
                self.modifiers.release();
                self.composing = None;
                self.cursor = Cursor::default();
                self.confirming = false;
            }
            _ => {}
        }
        self.sync_keyboard(window, cx);
        cx.notify();
    }

    /// Takes the newest picture and cursor; `false` once the desktop has closed.
    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(desktop) = self.session.read(cx).desktop().cloned() else {
            self.frames = None;
            return false;
        };
        let mut submitted = None;
        if !self
            .presentation
            .poll(Instant::now(), |frame, at| submitted = Some((frame, at)))
        {
            return true;
        }
        if let Some((frame, at)) = submitted {
            desktop.viewer.submitted(&frame, at);
            let (id, revision) = frame.display();
            self.session
                .update(cx, |session, cx| session.show_arriving(id, cx));
            if self.display.as_ref().map(|(display, at)| (display.id, *at)) != Some((id, revision))
            {
                let display = desktop.service.topology().ok().and_then(|displays| {
                    displays
                        .into_iter()
                        .find(|display| display.id == id && display.revision == revision)
                });
                self.display = display.map(|display| (display, revision));
                cx.notify();
            }
        }
        if let Some(frame) = self
            .presentation
            .pending
            .next(Instant::now(), || desktop.viewer.poll())
        {
            self.show(frame, window, cx);
        }
        if let Some(update) = desktop.viewer.poll_cursor() {
            self.move_cursor(update, desktop.viewer.separate_cursor());
            cx.notify();
        }
        if let Some(image) = self.cursor.pending.next(Instant::now(), || None) {
            let width = image.size.width * 4;
            if let Some(texture) = Texture::new(image.size, &image.bgra, width, window) {
                self.cursor.image = Some((texture, image.hotspot));
                self.cursor.pending = Pending::default();
                cx.notify();
            } else {
                self.cursor.pending.retry(image, Instant::now());
            }
        }
        true
    }

    fn show(&mut self, frame: Frame, window: &mut Window, cx: &mut Context<Self>) {
        match Texture::show(&mut self.picture, &frame, window) {
            Upload::Failed => {
                self.presentation.pending.retry(frame, Instant::now());
                return;
            }
            Upload::Replaced => cx.notify(),
            Upload::Updated => {}
        }
        frame.record_upload();
        if self
            .display
            .as_ref()
            .map(|(display, rev)| (display.id, *rev))
            != Some(frame.display())
        {
            // No stale pointer mapping between the draw and its acknowledgement.
            self.display = None;
        }
        self.presentation.prepare(frame);
        window.refresh();
    }

    fn move_cursor(&mut self, update: CursorUpdate, separate: bool) {
        self.cursor.at = update.at;
        self.cursor.visible = update.visible;
        self.cursor.separate = separate;
        if let Some(image) = update.image {
            self.cursor.image = None;
            self.cursor.pending.replace(image);
        }
    }

    fn desktop(&self, cx: &App) -> Option<Arc<Desktop>> {
        self.session.read(cx).desktop().cloned()
    }

    /// The desktop, while this computer's input acts on it.
    fn controlled(&self, cx: &App) -> Option<Arc<Desktop>> {
        let session = self.session.read(cx);
        match session.controlling() && session.phase() == &Phase::Live {
            true => session.desktop().cloned(),
            false => None,
        }
    }

    fn typing(cx: &App) -> Typing {
        Settings::global(cx).read(cx).get().input.typing
    }

    /// GPUI remembers the focused element when the operating system moves the keyboard to
    /// another window. A status update must never take shortcuts back from that window.
    fn takes_keyboard(&self, window: &Window, cx: &App) -> bool {
        let session = self.session.read(cx);
        window.is_window_active()
            && self.focus.is_focused(window)
            && !self.confirming
            && session.phase() == &Phase::Live
            && session.controlling()
    }

    fn sync_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.takes_keyboard(window, cx);
        if wanted == self.capturing {
            return;
        }
        self.capturing = wanted;
        if let Some(desktop) = self.desktop(cx)
            && let Err(error) = desktop.service.capture_system_keys(wanted)
        {
            // Without Accessibility, system shortcuts stay with this computer.
            tracing::debug!(%error, "system shortcuts stay here");
        }
        if !wanted {
            // Stop the hook before flushing input so its last key cannot outlive this focus.
            self.let_go(cx);
            skywalk_app::hide_pointer(false);
        }
    }

    /// A move outside the painted picture never targets the remote desktop.
    fn point(&self, position: Point<Pixels>, cx: &App) -> bool {
        let Some(desktop) = self.controlled(cx) else {
            return false;
        };
        self.position_pointer(position, |x, y, display, revision| {
            desktop.service.submit_pointer(x, y, display, revision)
        })
    }

    fn position_pointer(
        &self,
        position: Point<Pixels>,
        send: impl FnOnce(i32, i32, u64, u64) -> Result<(), skywalk_app::FfiError>,
    ) -> bool {
        let Some((display, revision)) = &self.display else {
            return false;
        };
        let Some((x, y)) = remote_point(position, self.shown.get(), display) else {
            return false;
        };
        if let Err(error) = send(x, y, display.id, *revision) {
            tracing::debug!(%error, "the pointer was not sent");
            return false;
        }
        true
    }

    fn button(
        &mut self,
        button: MouseButton,
        position: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let Some(desktop) = self.controlled(cx) else {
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
        match (position, held) {
            (Some(at), None) => {
                if self.position_pointer(at, |x, y, display, revision| {
                    desktop.service.press_at(button, x, y, display, revision)
                }) {
                    self.pressed.push(button);
                }
            }
            (None, Some(index)) => {
                if let Err(error) = desktop.service.submit_button(button, false) {
                    tracing::debug!(%error,"a button release was not sent");
                    self.let_go(cx);
                } else {
                    self.pressed.remove(index);
                }
            }
            _ => {}
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let previous = self.pointer.replace(Some(event.position));
        let inside = |point| self.shown.get().contains(&point);
        if self.picture_size == PictureSize::Original
            || previous.is_some_and(inside) != inside(event.position)
        {
            cx.notify();
        }
        self.bar
            .pointer_at(event.position.y - self.area.get().origin.y, cx);
        self.point(event.position, cx);
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.button(event.button, Some(event.position), cx);
        cx.stop_propagation();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.button(event.button, None, cx);
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.point(event.position, cx) {
            return;
        }
        let Some(desktop) = self.controlled(cx) else {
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
        let Some(desktop) = self.controlled(cx) else {
            return;
        };
        let Some(usage) = usage.or_else(|| usage_for_key_name(key)) else {
            return;
        };
        let held = self.keys.iter().position(|key| *key == usage);
        match (down, held) {
            (true, None) => self.keys.push(usage),
            (true, Some(_)) => {}
            (false, Some(index)) => {
                self.keys.remove(index);
            }
            // The other computer never heard this key go down: an input method took it.
            (false, None) => return,
        }
        if let Err(error) = desktop.service.submit_local_key(usage, down, text, false) {
            tracing::debug!(%error, "a key was not sent");
        }
        cx.stop_propagation();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys pressed on the session bar come through the picture too; they stay here.
        if self.composing.is_some() || !self.takes_keyboard(window, cx) {
            return;
        }
        let text = event
            .keystroke
            .key_char
            .clone()
            .filter(|text| !text.chars().any(char::is_control))
            .unwrap_or_default();
        let usage = skywalk_app::pressed_key_usage();
        self.key(usage, &event.keystroke.key, true, text, cx);
    }

    fn key_up(&mut self, event: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.takes_keyboard(window, cx) {
            return;
        }
        let usage = skywalk_app::pressed_key_usage();
        self.key(usage, &event.keystroke.key, false, String::new(), cx);
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_keyboard(window, cx) {
            return;
        }
        let Some(desktop) = self.controlled(cx) else {
            return;
        };
        let changes = self
            .modifiers
            .change(skywalk_app::pressed_key_usage(), event.modifiers);
        for (usage, down) in changes {
            if let Err(error) = desktop
                .service
                .submit_local_key(usage, down, String::new(), false)
            {
                tracing::debug!(%error, "a modifier was not sent");
            }
        }
    }

    /// Puts the keyboard on the session bar; leaving the picture lets go of what is held.
    fn release_keyboard(
        &mut self,
        _: &ReleaseKeyboard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bar.focus(window, cx);
    }

    fn return_to_picture(
        &mut self,
        _: &ReturnToPicture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
    }

    /// Lets go of every key and button, as when the picture loses the keyboard.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        self.modifiers.release();
        self.pressed.clear();
        self.keys.clear();
        self.composing = None;
        if let Some(desktop) = self.desktop(cx)
            && let Err(error) = desktop.service.release_input()
        {
            tracing::debug!(%error, "held keys were not let go");
        }
    }

    /// Sends text an input method committed.
    fn commit(&mut self, text: &str, cx: &mut Context<Self>) {
        self.composing = None;
        cx.notify();
        let Some(desktop) = self.controlled(cx) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if let Err(error) = desktop.service.submit_text(text.to_owned()) {
            tracing::debug!(%error, "typed text was not sent");
        }
    }

    fn picture(&self, can_hide: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.picture_size;
        let (area_cell, shown_cell) = (self.area.clone(), self.shown.clone());
        let pointer = self.pointer.clone();
        let receipt = self.presentation.receipt.clone();
        let picture = self
            .picture
            .as_ref()
            .map(|picture| (picture.texture.clone(), picture.size));
        let cursor = self
            .cursor
            .image
            .as_ref()
            .filter(|_| self.cursor.separate && self.cursor.visible)
            .map(|(image, hotspot)| (image.texture.clone(), image.size, *hotspot, self.cursor.at));
        let dimensions = picture.as_ref().map(|(_, size)| *size);
        // Input methods talk to the picture only while what is typed goes as characters.
        let takes_text = self.controlled(cx).is_some() && Self::typing(cx) == Typing::Characters;
        let input = takes_text.then(|| (self.focus.clone(), cx.entity()));
        canvas(
            move |area, window, _| {
                area_cell.set(area);
                let picture_size = dimensions?;
                let at = placement(
                    picture_size,
                    area,
                    window.scale_factor(),
                    choice,
                    pointer.get(),
                );
                Some(at)
            },
            move |area, at, window, cx| {
                if let Some((focus, tab)) = input {
                    window.handle_input(&focus, ElementInputHandler::new(area, tab), cx);
                }
                let (Some((texture, picture_size)), Some(at)) = (picture, at) else {
                    receipt.finish(false);
                    shown_cell.set(Bounds::default());
                    skywalk_app::hide_pointer(false);
                    return;
                };
                let mut overlay = false;
                window.with_content_mask(Some(gpui_kit::ContentMask { bounds: area }), |window| {
                    if let Err(error) = texture.paint(at, window) {
                        receipt.finish(false);
                        shown_cell.set(Bounds::default());
                        tracing::debug!(%error, "the picture was not painted");
                        return;
                    }
                    shown_cell.set(at);
                    receipt.finish(true);
                    let Some((image, image_size, (hot_x, hot_y), (x, y))) = cursor else {
                        return;
                    };
                    let corner = (x - i32::from(hot_x), y - i32::from(hot_y));
                    let (origin, scale) = local_point(corner, picture_size, at);
                    let drawn = size(
                        px(image_size.width as f32 * scale),
                        px(image_size.height as f32 * scale),
                    );
                    if let Err(error) = image.paint(Bounds::new(origin, drawn), window) {
                        tracing::debug!(%error, "the cursor was not painted");
                    } else {
                        let (hotspot, _) = local_point((x, y), picture_size, at);
                        overlay = area.contains(&hotspot) && at.contains(&hotspot);
                    }
                });
                let mouse = window.mouse_position();
                skywalk_app::hide_pointer(
                    can_hide && overlay && area.contains(&mouse) && at.contains(&mouse),
                );
            },
        )
        .absolute()
        .size_full()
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

    fn detail(&self, cx: &App) -> Option<SharedString> {
        Some(crate::language::messages(cx).tabs_desktop().into())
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

    fn surface(&self) -> Surface {
        Surface::Stage
    }

    /// A desktop this computer controls is one part that takes the keyboard itself; any other
    /// state is a card whose first button does.
    fn parts(&self, cx: &App) -> Vec<Part> {
        let session = self.session.read(cx);
        match *session.phase() == Phase::Live && session.controlling() && !self.confirming {
            true => vec![Part::Itself(self.focus.clone())],
            false => vec![Part::Within(self.focus.clone())],
        }
    }
}

impl Render for RemoteTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let phase = self.session.read(cx).phase().clone();
        let live = phase == Phase::Live;
        let controlling = live && self.session.read(cx).controlling();
        let focused = window.is_window_active() && self.focus.is_focused(window);
        let hide = controlling && self.hovered && self.cursor.separate && focused;
        if !hide || self.confirming {
            skywalk_app::hide_pointer(false);
        }
        let mut stage = div()
            .id("remote")
            // F6 and the release keys are kept from the other computer only while it is
            // controlled.
            .when(controlling && !self.confirming, |stage| {
                stage.key_context(KEY_CONTEXT)
            })
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.colors.stage)
            .child(self.picture(hide && !self.confirming, cx));
        if live && !self.confirming {
            stage = stage
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.hovered = *hovered;
                    if !*hovered {
                        this.bar.pointer_at(px(f32::MAX), cx);
                    }
                    cx.notify();
                }))
                .on_mouse_move(cx.listener(Self::mouse_move))
                .on_any_mouse_down(cx.listener(Self::mouse_down))
                .on_scroll(cx.listener(Self::scroll))
                .on_key_down(cx.listener(Self::key_down))
                .on_key_up(cx.listener(Self::key_up))
                .on_modifiers_changed(cx.listener(Self::modifiers_changed));
            if controlling {
                stage = stage
                    .on_action(cx.listener(Self::release_keyboard))
                    .on_action(cx.listener(Self::return_to_picture));
            }
            for button in BUTTONS {
                stage = stage
                    .on_mouse_up(button, cx.listener(Self::mouse_up))
                    .on_mouse_up_out(button, cx.listener(Self::mouse_up));
            }
        }
        match &phase {
            Phase::Live => {
                stage = stage.children(self.overlays(focused, window, cx));
                if self.confirming {
                    stage = stage.child(self.confirm_card(cx));
                }
            }
            phase => stage = stage.child(self.card(phase, cx)),
        }
        // The stage hangs from the titlebar's line, which the active tab is cut from.
        div()
            .size_full()
            .px(space::S2)
            .pb(space::S2)
            .bg(theme.colors.window)
            .child(
                stage
                    .rounded_b(theme.radius.lg)
                    .border_l_1()
                    .border_r_1()
                    .border_b_1()
                    .border_color(theme.colors.line),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{KeyBinding, TestAppContext, base::test_support::snapshots};

    use super::*;
    use crate::{
        computers::{Devices, Sample},
        platform::Platform,
        theme::Scheme,
    };

    /// Whether the control a screen reader calls `label` has the keyboard.
    fn has_keys(label: &str, cx: &mut gpui_kit::VisualTestContext) -> bool {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            snapshots(window)
                .iter()
                .any(|element| element.label() == Some(label) && element.focused() == Some(true))
        })
    }

    fn live_tab(cx: &mut TestAppContext) -> (Entity<RemoteTab>, &mut gpui_kit::VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
        });
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        cx.add_window_view(|window, cx| {
            RemoteTab::sample(devices[0].clone(), Phase::Live, window, cx)
        })
    }

    #[gpui::test]
    fn a_status_change_cannot_recapture_shortcuts_in_an_inactive_window(cx: &mut TestAppContext) {
        let (tab, cx) = live_tab(cx);
        cx.update(|window, cx| {
            window.activate_window();
            tab.read(cx).focus.clone().focus(window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            tab.update(cx, |tab, _| {
                assert!(
                    tab.capturing,
                    "the live picture takes shortcuts while active"
                );
                tab.keys.push(4);
                tab.composing = Some("draft".into());
            });
        });
        let other = cx.add_empty_window();
        other.update(|window, _| window.activate_window());
        other.run_until_parked();
        cx.update(|window, cx| {
            let tab = tab.read(cx);
            assert!(tab.focus.is_focused(window) && !window.is_window_active());
            assert!(
                tab.keys.is_empty() && tab.composing.is_none(),
                "activation loss releases input"
            );
            tab.session.clone().update(cx, |_, cx| cx.notify());
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(
                !tab.read(cx).capturing,
                "a status change leaves shortcuts local"
            );
            window.activate_window();
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(tab.read(cx).capturing, "activation restores capture"));
    }

    #[gpui::test]
    fn a_click_needs_a_position_in_the_picture_and_an_accepted_move(cx: &mut TestAppContext) {
        use gpui_kit::point;

        let (tab, cx) = live_tab(cx);
        cx.update(|_, cx| {
            let tab = tab.read(cx);
            let area = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(800.)));
            tab.shown.set(placement(
                size(1920, 1080),
                area,
                1.,
                PictureSize::Fit,
                None,
            ));
            let center = area.center();
            assert!(tab.position_pointer(center, |x, y, display, revision| {
                assert_eq!((x, y, display, revision), (1280, 720, 1, 1));
                Ok(())
            }));
            assert!(
                !tab.position_pointer(point(px(400.), px(20.)), |_, _, _, _| {
                    panic!("a click in the upper margin must not move or press")
                })
            );
            assert!(
                !tab.position_pointer(center, |_, _, _, _| Err(skywalk_app::FfiError::Busy)),
                "a refused move cannot click the previous position"
            );
        });
    }

    #[gpui::test]
    fn the_release_keys_put_the_keyboard_on_the_bar_and_escape_gives_it_back(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys([
                KeyBinding::new(
                    release_keys(Platform::CURRENT),
                    ReleaseKeyboard,
                    Some(KEY_CONTEXT),
                ),
                KeyBinding::new("escape", ReturnToPicture, Some(BAR_KEY_CONTEXT)),
            ]);
        });
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        let device = devices[0].clone();
        let (tab, cx) =
            cx.add_window_view(|window, cx| RemoteTab::sample(device, Phase::Live, window, cx));
        cx.update(|window, cx| {
            let focus = tab.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        let picture_has_keys = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| tab.read(cx).focus.is_focused(window))
        };
        assert!(picture_has_keys(cx), "the picture starts with the keyboard");

        cx.simulate_keystrokes(release_keys(Platform::CURRENT));
        assert!(
            has_keys("Picture size", cx) && !picture_has_keys(cx),
            "the bar's first control takes the keyboard"
        );

        cx.simulate_keystrokes("right");
        assert!(has_keys("Display", cx), "the arrow keys move along the bar");

        cx.simulate_keystrokes("escape");
        assert!(picture_has_keys(cx), "Escape gives the keyboard back");
    }

    #[gpui::test]
    fn the_power_question_starts_on_cancel_keeps_the_keyboard_and_escape_cancels(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::base::Root;

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            crate::settings::Settings::set_for_test(cx);
            cx.bind_keys(crate::app::key_bindings(Platform::CURRENT));
        });
        let Devices::Ready(devices) = Sample::List.devices() else {
            unreachable!("the list sample is ready");
        };
        let device = devices[0].clone();
        let mut tab = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let remote = cx.new(|cx| RemoteTab::sample(device, Phase::Live, window, cx));
            tab = Some(remote.clone());
            Root::new(remote, window, cx)
        });
        let tab = tab.expect("the tab was made");
        cx.update(|window, cx| tab.update(cx, |tab, cx| tab.sample_show("confirm", window, cx)));
        let mut story = vec![];
        for key in ["", "tab", "tab", "tab", "shift-tab"] {
            if !key.is_empty() {
                cx.simulate_keystrokes(key);
            }
            let focused = ["Cancel", "Shut Down", "Restart"]
                .into_iter()
                .find(|label| has_keys(label, cx))
                .unwrap_or("outside the question");
            story.push(focused);
        }
        assert_eq!(
            story,
            ["Cancel", "Shut Down", "Restart", "Cancel", "Restart"],
            "the keyboard starts on Cancel and stays in the question"
        );
        cx.simulate_keystrokes("escape");
        let (asking, picture) = cx.update(|window, cx| {
            let tab = tab.read(cx);
            (tab.confirming, tab.focus.is_focused(window))
        });
        assert_eq!(
            (asking, picture),
            (false, true),
            "Escape cancels, back to the picture"
        );
    }
}
