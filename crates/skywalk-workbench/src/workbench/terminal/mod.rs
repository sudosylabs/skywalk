// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The tab a computer's shell opens in: its screen on the dark stage, a line above it naming
//! the computer, the shell and the size, and Find over the scrollback.
//!
//! The tab owns a [`TerminalSession`] and draws its [`Screen`](crate::terminal::screen) as a
//! grid ([`grid`]): each run of cells is shaped with the platform's fixed-width font and placed
//! at its column, so a fallback glyph or a wide character cannot push the rest of the line.
//! The grid's size follows the tab's, and the session gives the shell that size.
//!
//! Keys the platform types as text come through the input method ([`ime`]), so dead keys and
//! composed characters work as they do in any text field; every other key is encoded as xterm
//! sends it ([`crate::terminal::keys`]). The workbench keeps its own chords: ⌘ keys on macOS,
//! Ctrl+Shift keys elsewhere, where Ctrl+W and the like go to the shell and Ctrl+Shift+W
//! closes the tab. The pointer selects (a word on a double click, a line on a triple) and the
//! wheel scrolls the scrollback, or the program that has the whole screen.
//!
//! While the shell is not live the screen keeps what it showed and a line below it says why:
//! it exited, and Enter opens another; or the connection is coming back. A tab that never got
//! a shell says why in the middle, as the Files tab does.

mod grid;
mod ime;
mod transcript;

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, NoAction, ParentElement, Pixels, Point, Render, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window, actions, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    computers::Device,
    connection::{Ending, Service},
    icons::Icon,
    platform::Platform,
    terminal::{Phase, TerminalSession, keys, screen::Size},
    theme::{Theme, size, space, text},
    ui::{ButtonKind, FieldEvent, IconButton, StatusCard, TextButton, TextField, Tone},
    workbench::{
        CloseTab,
        tabs::{Surface, TabItem, TabService},
    },
};

use self::grid::Layout;

actions!(
    terminal,
    [
        /// Copies what is selected on the screen.
        Copy,
        /// Pastes the clipboard's text into the shell.
        Paste,
        /// Opens Find, or puts the keyboard back in it.
        Find,
        CloseFind,
        /// Reads recent terminal output locally without sending keys to the shell.
        ReadOutput,
        CloseOutput,
        /// Goes up to the older match. Find starts at the newest, so it is what Enter does.
        FindPrevious,
        /// Goes down to the newer match.
        FindNext,
        /// Scrolls the scrollback up a page.
        ScrollPageUp,
        /// Scrolls the scrollback down a page.
        ScrollPageDown,
    ]
);

/// The key context of a terminal's screen.
pub const KEY_CONTEXT: &str = "Terminal";
/// The key context of its Find bar.
pub const FIND_KEY_CONTEXT: &str = "TerminalFind";

/// The terminal's bindings. On macOS they are ⌘ chords, which the shell never sees. Elsewhere
/// they are Ctrl+Shift chords, and the workbench's own Ctrl chords go to the shell instead.
pub fn key_bindings(platform: Platform) -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("shift-pageup", ScrollPageUp, context),
        KeyBinding::new("shift-pagedown", ScrollPageDown, context),
        KeyBinding::new("escape", CloseFind, Some(FIND_KEY_CONTEXT)),
        KeyBinding::new("enter", FindPrevious, Some(FIND_KEY_CONTEXT)),
        KeyBinding::new("shift-enter", FindNext, Some(FIND_KEY_CONTEXT)),
        KeyBinding::new("escape", CloseOutput, Some(transcript::KEY_CONTEXT)),
    ];
    match platform {
        Platform::MacOs => bindings.extend([
            KeyBinding::new("cmd-c", Copy, context),
            KeyBinding::new("cmd-v", Paste, context),
            KeyBinding::new("cmd-f", Find, context),
            KeyBinding::new("cmd-shift-r", ReadOutput, context),
        ]),
        Platform::Windows | Platform::Linux => bindings.extend([
            KeyBinding::new("ctrl-shift-c", Copy, context),
            KeyBinding::new("ctrl-shift-v", Paste, context),
            KeyBinding::new("shift-insert", Paste, context),
            KeyBinding::new("ctrl-shift-f", Find, context),
            KeyBinding::new("ctrl-shift-r", ReadOutput, context),
            KeyBinding::new("ctrl-shift-w", CloseTab, context),
            KeyBinding::new("ctrl-w", NoAction, context),
            KeyBinding::new("ctrl-q", NoAction, context),
            KeyBinding::new("ctrl-o", NoAction, context),
            KeyBinding::new("ctrl-,", NoAction, context),
        ]),
    }
    bindings
}

/// Shows `device`'s shell: its tab when one is open, else a new one.
pub fn show(tabs: &Entity<TabService>, device: Device, window: &mut Window, cx: &mut App) {
    let existing = tabs
        .read(cx)
        .tabs()
        .iter()
        .find(|tab| {
            tab.view()
                .downcast::<TerminalTab>()
                .is_ok_and(|terminal| terminal.read(cx).device.id == device.id)
        })
        .map(|tab| tab.id());
    match existing {
        Some(id) => tabs.update(cx, |tabs, cx| tabs.select(id, window, cx)),
        None => {
            crate::workbench::tabs::open_new(tabs, window, cx, |window, cx| {
                TerminalTab::new(device, window, cx)
            });
        }
    }
}

/// A `--terminal` sample: the tab in one state, without connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    /// A build's output, the prompt waiting.
    Live,
    /// The shell exited with an error.
    Exited,
    /// The connection is coming back.
    Reconnecting,
    /// Find, on the second of three matches.
    Find,
    /// No shell, for this reason.
    Ended(Ending),
}

impl Sample {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "live" => Self::Live,
            "exited" => Self::Exited,
            "reconnecting" => Self::Reconnecting,
            "find" => Self::Find,
            other => Self::Ended(Ending::sample(other)?),
        })
    }
}

/// The size a tab's screen starts at, before it is first laid out.
const FIRST_SIZE: Size = Size {
    rows: 24,
    columns: 80,
};

pub struct TerminalTab {
    device: Device,
    session: Entity<TerminalSession>,
    focus: FocusHandle,
    find: Option<Entity<TextField>>,
    transcript: Option<transcript::Transcript>,
    /// Where the grid was laid out, for the pointer.
    layout: Rc<Cell<Option<Layout>>>,
    /// Whether the pointer is selecting.
    selecting: bool,
    /// Wheel movement not yet a whole line.
    wheel: f32,
    /// What an input method is composing, shown at the cursor until committed.
    composing: Option<String>,
    sample: bool,
    _subscriptions: Vec<Subscription>,
}

impl TerminalTab {
    pub fn new(device: Device, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| TerminalSession::new(device.clone(), FIRST_SIZE, cx));
        Self::with_session(device, session, false, window, cx)
    }

    /// The tab in a [`Sample`] state, without connecting.
    pub fn sample(
        device: Device,
        sample: Sample,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let phase = match sample {
            Sample::Live | Sample::Find => Phase::Live,
            Sample::Exited => Phase::Exited(Some(1)),
            Sample::Reconnecting => Phase::Reconnecting,
            Sample::Ended(ending) => Phase::Ended(ending),
        };
        let output = match sample {
            Sample::Ended(_) => Vec::new(),
            Sample::Exited | Sample::Reconnecting | Sample::Find => samples::FAILED_TEST.to_vec(),
            Sample::Live => samples::PASSING_TEST.to_vec(),
        };
        let session =
            cx.new(|_| TerminalSession::sample(device.clone(), phase, FIRST_SIZE, "zsh", &output));
        let mut this = Self::with_session(device, session, true, window, cx);
        if sample == Sample::Find {
            cx.defer_in(window, |this, window, cx| {
                this.open_find(&Find, window, cx);
                if let Some(find) = &this.find {
                    find.update(cx, |find, cx| find.replace("admission", window, cx));
                }
                this.session.update(cx, |session, _| {
                    let screen = session.screen_mut();
                    screen.find("admission");
                    screen.find_next(false);
                });
            });
        }
        this.sample = true;
        this
    }

    fn with_session(
        device: Device,
        session: Entity<TerminalSession>,
        sample: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![cx.observe(&session, |_, _, cx| cx.notify())];
        Self {
            device,
            session,
            focus: cx.focus_handle(),
            find: None,
            transcript: None,
            layout: Rc::new(Cell::new(None)),
            selecting: false,
            wheel: 0.,
            composing: None,
            sample,
            _subscriptions: subscriptions,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Sends text or keys to the shell.
    fn send(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if self.sample || self.transcript.is_some() {
            return;
        }
        self.session.update(cx, |session, cx| {
            session.screen_mut().clear_selection();
            session.input(bytes, cx);
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.composing.is_some() || !self.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        // What the platform types as text comes through the input method instead.
        if keys::is_typed_text(keystroke) {
            return;
        }
        let modes = self.session.read(cx).screen().modes();
        if let Some(bytes) = keys::encode(keystroke, modes) {
            self.send(&bytes, cx);
            cx.stop_propagation();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.session.read(cx).screen().selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let modes = self.session.read(cx).screen().modes();
        self.send(&keys::paste(&text, modes), cx);
    }

    fn page(&mut self, up: bool, cx: &mut Context<Self>) {
        self.session
            .update(cx, |session, _| session.screen_mut().scroll_page(up));
        cx.notify();
    }

    fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let find = match &self.find {
            Some(find) => find.clone(),
            None => {
                let words = crate::language::messages(cx);
                let (label, placeholder) = (words.terminal_find_label(), words.terminal_find());
                let find = cx.new(|cx| {
                    let mut field = TextField::new(label, window, cx)
                        .with_icon(Icon::Search)
                        .with_width(px(240.));
                    field.set_placeholder(placeholder, window, cx);
                    field
                });
                self._subscriptions
                    .push(cx.subscribe(&find, |this, find, event, cx| {
                        match event {
                            FieldEvent::Edited => {
                                let query = find.read(cx).text(cx);
                                this.session.update(cx, |session, _| {
                                    session.screen_mut().find(&query);
                                });
                                cx.notify();
                            }
                            // Enter is bound to FindPrevious in the bar's context.
                            FieldEvent::Submitted | FieldEvent::Committed => {}
                        }
                    }));
                self.find = Some(find.clone());
                find
            }
        };
        find.update(cx, |find, cx| find.focus(window, cx));
        cx.notify();
    }

    fn close_find(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.session
            .update(cx, |session, _| session.screen_mut().end_find());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn find_next(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.session
            .update(cx, |session, _| session.screen_mut().find_next(forward));
        cx.notify();
    }

    /// The cell under a point of the window, if the grid is laid out.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(u16, u16)> {
        self.layout.get().map(|layout| layout.cell_at(position))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((row, column)) = self.cell_at(event.position) else {
            return;
        };
        self.selecting = true;
        self.session.update(cx, |session, _| {
            session
                .screen_mut()
                .select_from(row, column, event.click_count)
        });
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let Some((row, column)) = self.cell_at(event.position) else {
            return;
        };
        self.session
            .update(cx, |session, _| session.screen_mut().select_to(row, column));
        cx.notify();
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.get() else {
            return;
        };
        self.wheel += f32::from(event.delta.pixel_delta(layout.cell.height).y)
            / f32::from(layout.cell.height);
        let lines = self.wheel.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.wheel -= lines as f32;
        let modes = self.session.read(cx).screen().modes();
        if modes.alt_screen {
            // A program with the whole screen has no scrollback: it scrolls itself, by the
            // arrows, as other terminals let it.
            let arrow = keys::encode(
                &gpui_kit::Keystroke::parse(if lines > 0 { "up" } else { "down" })
                    .expect("an arrow is a keystroke"),
                modes,
            )
            .unwrap_or_default();
            let bytes = arrow.repeat(lines.unsigned_abs() as usize);
            self.send(&bytes, cx);
        } else {
            self.session
                .update(cx, |session, _| session.screen_mut().scroll(lines));
        }
        cx.notify();
    }

    /// The shell takes ordinary Tab presses, so the reading shortcut must be
    /// discoverable without first moving the keyboard out of the terminal.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = crate::language::messages(cx);
        let session = self.session.read(cx);
        let screen_size = session.screen().size();
        let mut parts = vec![self.device.name.to_string()];
        if let Some(shell) = session.shell() {
            parts.push(shell.to_owned());
        }
        parts.push(words.terminal_size(screen_size.columns, screen_size.rows));
        let skipped = if session.refused_input() {
            Some(words.terminal_input_refused())
        } else {
            session.skipped().then(|| words.terminal_skipped())
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2H)
            .h(size::CONTROL + space::S2)
            .px(space::S3)
            .border_b_1()
            .border_color(colors.line)
            .text_size(text::SMALL)
            .text_color(colors.text_muted)
            .child(Icon::Terminal.render(size::ICON_TAB, colors.text_muted))
            .child(div().flex_1().min_w_0().truncate().child(parts.join(" · ")))
            .when_some(skipped, |header, skipped| {
                header.child(div().text_color(colors.waiting).child(skipped))
            })
            .child(
                TextButton::new(
                    "terminal-read",
                    words.terminal_read_output(match theme.platform {
                        Platform::MacOs => "⌘⇧R",
                        Platform::Windows | Platform::Linux => "Ctrl+Shift+R",
                    }),
                    ButtonKind::Ghost,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.read_output(&ReadOutput, window, cx)),
                ),
            )
            .child(
                IconButton::new("terminal-find", Icon::Search, words.terminal_find())
                    .on_click(cx.listener(|this, _, window, cx| this.open_find(&Find, window, cx))),
            )
            .into_any_element()
    }

    fn find_bar(&self, find: &Entity<TextField>, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = crate::language::messages(cx);
        let count = match self.session.read(cx).screen().found() {
            None => String::new(),
            Some((_, 0)) => words.terminal_find_none(),
            Some((current, total)) => words.terminal_find_count(current, total),
        };
        div()
            .id("terminal-find-bar")
            .key_context(FIND_KEY_CONTEXT)
            .on_action(cx.listener(Self::close_find))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.find_next(false, cx)))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.find_next(true, cx)))
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .py(space::S1H)
            .border_b_1()
            .border_color(colors.line)
            .child(div().w(px(240.)).child(find.clone()))
            .child(
                div()
                    .id("terminal-find-count")
                    .role(gpui_kit::Role::Status)
                    .min_w(px(72.))
                    .text_size(text::SMALL)
                    .text_color(colors.text_muted)
                    .child(count),
            )
            .child(
                IconButton::new(
                    "terminal-find-previous",
                    Icon::ChevronUp,
                    words.terminal_find_previous(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.find_next(false, cx))),
            )
            .child(
                IconButton::new(
                    "terminal-find-next",
                    Icon::ChevronDown,
                    words.terminal_find_next(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.find_next(true, cx))),
            )
            .child(
                IconButton::new(
                    "terminal-find-close",
                    Icon::Close,
                    words.terminal_find_close(),
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.close_find(&CloseFind, window, cx)),
                ),
            )
            .into_any_element()
    }

    /// The line below the screen while the shell is not live: why, and what to do.
    fn status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = crate::language::messages(cx);
        let name = self.device.name.as_ref();
        let (title, body, disconnect) = match self.session.read(cx).phase() {
            Phase::Exited(Some(code)) => (
                words.terminal_exited(name, code),
                words.terminal_new_shell(),
                false,
            ),
            Phase::Exited(None) => (
                words.terminal_ended(name),
                words.terminal_new_shell(),
                false,
            ),
            Phase::Reconnecting => (
                words.terminal_reconnecting(name),
                words.terminal_reconnecting_help(),
                true,
            ),
            _ => return None,
        };
        Some(
            div()
                .id("terminal-status")
                .role(gpui_kit::Role::Status)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::S3)
                .px(space::S3)
                .py(space::S2)
                .border_t_1()
                .border_color(colors.line)
                .text_size(text::SMALL)
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(space::S1)
                        .child(
                            div()
                                .text_color(colors.text)
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .child(div().text_color(colors.text_muted).child(body)),
                )
                .when(disconnect, |status| {
                    status.child(
                        TextButton::new(
                            "terminal-disconnect",
                            words.terminal_disconnect(),
                            ButtonKind::Secondary,
                        )
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx)),
                    )
                })
                .into_any_element(),
        )
    }

    /// Why there is no shell, in the middle of the stage.
    fn ending(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let words = crate::language::messages(cx);
        let name = self.device.name.as_ref();
        let (title, body, retry) = match self.session.read(cx).phase() {
            Phase::Connecting => (words.terminal_connecting(name), String::new(), false),
            Phase::Waiting => (
                words.desktop_waiting(name),
                words.desktop_waiting_help(name),
                false,
            ),
            Phase::Ended(ending) => {
                let wording = ending.wording(Service::Terminal, name, words);
                (wording.title, wording.body, wording.retry)
            }
            Phase::Live | Phase::Reconnecting | Phase::Exited(_) => return None,
        };
        let ended = matches!(self.session.read(cx).phase(), Phase::Ended(_));
        let mut card = StatusCard::new("terminal-ending", Icon::Terminal, title).body(body);
        if ended {
            card = card.button(
                TextButton::new(
                    "terminal-close",
                    words.terminal_close_tab(),
                    ButtonKind::Secondary,
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(CloseTab), cx)),
            );
        }
        if retry {
            card = card.button(
                TextButton::new(
                    "terminal-retry",
                    words.terminal_try_again(),
                    ButtonKind::Primary,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session.update(cx, |session, cx| session.retry(cx))
                })),
            );
        }
        Some(div().absolute().inset_0().child(card).into_any_element())
    }
}

impl Focusable for TerminalTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabItem for TerminalTab {
    fn label(&self, _: &App) -> SharedString {
        self.device.name.clone()
    }

    fn detail(&self, cx: &App) -> Option<SharedString> {
        Some(crate::language::messages(cx).tabs_terminal().into())
    }

    fn icon(&self, _: &App) -> Icon {
        Icon::Terminal
    }

    fn presence(&self, cx: &App) -> Option<Tone> {
        Some(match self.session.read(cx).phase() {
            Phase::Live => Tone::Ok,
            Phase::Connecting | Phase::Waiting | Phase::Reconnecting => Tone::Waiting,
            Phase::Exited(_) | Phase::Ended(_) => Tone::Idle,
        })
    }

    fn surface(&self) -> Surface {
        Surface::Stage
    }
}

impl Render for TerminalTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(transcript) = &self.transcript {
            return transcript.view(self, cx);
        }
        let header = self.header(cx);
        let find_bar = self.find.clone().map(|find| self.find_bar(&find, cx));
        let status = self.status(cx);
        let ending = self.ending(cx);
        let region = SharedString::from(
            crate::language::messages(cx).terminal_region(self.device.name.as_ref()),
        );
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let grid = grid::Grid {
            tab: cx.entity(),
            session: self.session.clone(),
            focus: self.focus.clone(),
            focused: self.focus.is_focused(window),
            cursor: matches!(
                self.session.read(cx).phase(),
                Phase::Live | Phase::Reconnecting
            ),
            layout: self.layout.clone(),
            composing: self.composing.clone(),
            selection: colors.selected,
            found: colors.waiting.opacity(0.35),
            current: colors.waiting,
        };
        let (panel, stage, text) = (colors.panel, colors.stage, colors.text);
        div()
            .id("terminal")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::read_output))
            .on_action(cx.listener(|this, _: &ScrollPageUp, _, cx| this.page(true, cx)))
            .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| this.page(false, cx)))
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(panel)
            .text_color(text)
            .child(header)
            .children(find_bar)
            .child(
                div()
                    .id("terminal-screen")
                    .role(gpui_kit::Role::Terminal)
                    .aria_label(region)
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .p(space::S2)
                    .bg(stage)
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selecting = false),
                    )
                    .on_scroll(cx.listener(Self::scroll_wheel))
                    .child(grid)
                    .children(ending),
            )
            .children(status)
            .into_any_element()
    }
}

/// What the samples show the shell having written.
mod samples {
    pub const PASSING_TEST: &[u8] = b"\x1b[32mbuilder@buildbox\x1b[0m \x1b[34m~/src/skywalk\x1b[0m (main) $ git pull --ff-only\r\n\
Updating 45f87ae..9c1d2e0\r\nFast-forward\r\n crates/skywalk/src/core/fs.rs      | 42 \x1b[32m+++++++++++\x1b[31m-----\x1b[0m\r\n\
\x20crates/skywalk/src/transfer/codec.rs | 17 \x1b[32m++++\x1b[31m--\x1b[0m\r\n 2 files changed, 41 insertions(+), 18 deletions(-)\r\n\
\x1b[32mbuilder@buildbox\x1b[0m \x1b[34m~/src/skywalk\x1b[0m (main) $ cargo test -p skywalk --release\r\n\
\x1b[1;32m   Compiling\x1b[0m skywalk v0.1.0 (/home/builder/src/skywalk/crates/skywalk)\r\n\
\x1b[1;32m    Finished\x1b[0m `release` profile [optimized] target(s) in 1m 12s\r\n\
\x1b[1;32m     Running\x1b[0m unittests src/lib.rs (target/release/deps/skywalk-3f2a9c)\r\n\r\nrunning 412 tests\r\n\
test core::admission::tests::declines_at_deadline ... \x1b[32mok\x1b[0m\r\n\
test core::fs::tests::refuses_unproven_folder_delete ... \x1b[32mok\x1b[0m\r\n\
test transfer::codec::tests::segment_round_trip ... \x1b[32mok\x1b[0m\r\n\
test transfer::window::tests::paces_receiver ... \x1b[32mok\x1b[0m\r\n\r\n\
test result: \x1b[32mok\x1b[0m. 412 passed; 0 failed; 0 ignored; finished in 8.31s\r\n\r\n\
\x1b[32mbuilder@buildbox\x1b[0m \x1b[34m~/src/skywalk\x1b[0m (main) $ ";

    pub const FAILED_TEST: &[u8] =
        b"\x1b[32mbuilder@buildbox\x1b[0m \x1b[34m~/src/skywalk\x1b[0m $ cargo test -p skywalk\r\n\
\x1b[1;32m   Compiling\x1b[0m skywalk v0.1.0\r\n\
test core::admission::tests::declines_at_deadline ... ok\r\n\
test core::admission::tests::admits_paired ... ok\r\n\
test transfer::codec::tests::segment_round_trip ... \x1b[31mFAILED\x1b[0m\r\n\
test result: \x1b[31mFAILED\x1b[0m. 411 passed; 1 failed; see core::admission above\r\n\
\x1b[32mbuilder@buildbox\x1b[0m \x1b[34m~/src/skywalk\x1b[0m $ exit 1\r\n";
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{computers::Sample as Devices, engine::Engine, theme::Scheme};

    /// The Terminal tab in `sample`'s state, on the canvas's first computer, with the keys
    /// bound and the keyboard on its screen.
    fn tab(
        sample: Sample,
        cx: &mut TestAppContext,
    ) -> (Entity<TerminalTab>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            cx.bind_keys(crate::app::key_bindings(Platform::CURRENT));
            let engine = cx.new(|_| Engine::sample(Devices::List));
            Engine::set_global(engine, cx);
        });
        let device = match Devices::List.devices() {
            crate::computers::Devices::Ready(list) => list[0].clone(),
            _ => unreachable!("the list sample has computers"),
        };
        let (tab, cx) =
            cx.add_window_view(|window, cx| TerminalTab::sample(device, sample, window, cx));
        cx.update(|window, cx| {
            let focus = tab.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        (tab, cx)
    }

    fn chord(key: &str) -> String {
        match Platform::CURRENT {
            Platform::MacOs => format!("cmd-{key}"),
            Platform::Windows | Platform::Linux => format!("ctrl-shift-{key}"),
        }
    }

    #[gpui_kit::test]
    fn find_counts_matches_as_it_is_typed_and_escape_gives_the_keyboard_back(
        cx: &mut TestAppContext,
    ) {
        let (tab, cx) = tab(Sample::Exited, cx);
        cx.simulate_keystrokes(&chord("f"));
        assert!(
            tab.read_with(cx, |tab, _| tab.find.is_some()),
            "Find opened"
        );
        cx.simulate_input("admission");
        let found = |cx: &mut VisualTestContext| {
            tab.read_with(cx, |tab, cx| tab.session.read(cx).screen().found())
        };
        assert_eq!(
            found(cx),
            Some((3, 3)),
            "the newest match is the current one"
        );
        cx.simulate_keystrokes("enter");
        assert_eq!(found(cx), Some((2, 3)), "Enter goes up, to older output");
        cx.simulate_keystrokes("escape");
        assert_eq!(found(cx), None);
        let focused = tab.update_in(cx, |tab, window, _| {
            (tab.find.is_none(), tab.focus.is_focused(window))
        });
        assert_eq!(
            focused,
            (true, true),
            "Find closed, and the screen has the keyboard"
        );
    }

    #[gpui_kit::test]
    fn read_output_keeps_a_stable_accessible_selection_until_escape(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Exited, cx);
        let chord = match Platform::CURRENT {
            Platform::MacOs => "cmd-shift-r",
            Platform::Windows | Platform::Linux => "ctrl-shift-r",
        };
        cx.simulate_keystrokes(chord);
        let selected = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .find(|item| item.selected() == Some(true))
                    .and_then(|item| item.label().map(str::to_owned))
                    .expect("one readable line is selected")
            })
        };
        let last = selected(cx);
        cx.simulate_keystrokes("home");
        let first = selected(cx);
        assert_ne!(first, last);
        cx.simulate_keystrokes("down");
        let second = selected(cx);
        assert_ne!(first, second);
        tab.update(cx, |tab, cx| {
            tab.session.update(cx, |session, cx| {
                session.screen_mut().feed(b"\r\nnew output");
                cx.notify();
            });
        });
        assert_eq!(
            selected(cx),
            second,
            "output does not steal the reading position"
        );
        cx.simulate_keystrokes("end");
        assert_eq!(selected(cx), last);
        cx.simulate_keystrokes("escape");
        assert!(tab.update_in(cx, |tab, window, _| tab.transcript.is_none()
            && tab.focus.is_focused(window)));
        cx.simulate_keystrokes(chord);
        assert_eq!(
            selected(cx),
            "new output",
            "the next snapshot includes new output"
        );
    }

    #[gpui_kit::test]
    fn copy_takes_what_is_selected(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Exited, cx);
        tab.update(cx, |tab, cx| {
            tab.session.update(cx, |session, _| {
                // FAILED, on the result line, dragged across.
                let screen = session.screen_mut();
                screen.select_from(5, 13, 1);
                screen.select_to(5, 18);
            })
        });
        cx.simulate_keystrokes(&chord("c"));
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("FAILED"));
    }

    #[test]
    fn elsewhere_than_macos_the_workbench_chords_go_to_the_shell() {
        let bindings = key_bindings(Platform::Linux);
        let in_terminal = |keys: &'static str| {
            let keystroke = gpui_kit::Keystroke::parse(keys).expect("a keystroke");
            bindings
                .iter()
                .find(|binding| {
                    binding.keystrokes().len() == 1 && binding.keystrokes()[0].inner() == &keystroke
                })
                .map(|binding| binding.action().name())
        };
        assert_eq!(in_terminal("ctrl-w"), Some("zed::NoAction"));
        assert_eq!(in_terminal("ctrl-shift-w"), Some("workbench::CloseTab"));
        assert_eq!(in_terminal("ctrl-shift-c"), Some("terminal::Copy"));
    }
}
