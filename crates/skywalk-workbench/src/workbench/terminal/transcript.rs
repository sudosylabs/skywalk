// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A stable, local reading view over the terminal's recent output. The shell can keep
//! writing without moving the selected line or announcing every arriving byte.

use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, base::TestSupportExt,
    div, prelude::FluentBuilder as _,
};

use super::{CloseOutput, ReadOutput, TerminalTab};
use crate::{
    language::messages,
    theme::{Theme, size, space, text},
    ui::{ButtonKind, TextButton},
};

pub(super) const KEY_CONTEXT: &str = "TerminalOutput";

pub(super) struct Transcript {
    lines: Vec<SharedString>,
    current: usize,
    scroll: ScrollHandle,
}

impl TerminalTab {
    pub(super) fn read_output(
        &mut self,
        _: &ReadOutput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = self.session.read(cx).screen().transcript();
        let scroll = ScrollHandle::new();
        let current = lines.len().saturating_sub(1);
        scroll.scroll_to_item(current);
        self.transcript = Some(Transcript {
            lines: lines.into_iter().map(SharedString::from).collect(),
            current,
            scroll,
        });
        self.selecting = false;
        self.composing = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close_output(&mut self, _: &CloseOutput, window: &mut Window, cx: &mut Context<Self>) {
        self.transcript = None;
        self.composing = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn read_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(output) = self.transcript.as_mut() else {
            return;
        };
        let last = output.lines.len().saturating_sub(1);
        let page = ((output.scroll.bounds().size.height / size::CONTROL).floor() as usize).max(1);
        let row = output.current;
        let next = match event.keystroke.key.as_str() {
            "home" => 0,
            "end" => last,
            "up" => row.saturating_sub(1),
            "down" => (row + 1).min(last),
            "pageup" => row.saturating_sub(page),
            "pagedown" => (row + page).min(last),
            _ => return,
        };
        output.select(next);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Transcript {
    fn select(&mut self, index: usize) {
        self.current = index;
        self.scroll.scroll_to_item(index);
    }

    pub(super) fn view(&self, tab: &TerminalTab, cx: &mut Context<TerminalTab>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = messages(cx);
        let title: SharedString = words.terminal_output_title(tab.device.name.as_ref()).into();
        let empty = self.lines.is_empty();
        let rows = self
            .lines
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let selected = index == self.current;
                let label = if text.is_empty() {
                    words.terminal_output_blank().into()
                } else {
                    text.clone()
                };
                div()
                    .id(("terminal-line", index))
                    .test_support()
                    .role(Role::ListBoxOption)
                    .aria_label(label.clone())
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(self.lines.len())
                    .aria_selected(selected)
                    .min_h(size::CONTROL)
                    .py(space::S1)
                    .px(space::S2)
                    .when(selected, |row| {
                        let (bg, fg) = if theme.is_high_contrast() {
                            (colors.ink, colors.on_ink)
                        } else {
                            (colors.selected, colors.text)
                        };
                        row.aria_active_descendant()
                            .bg(bg)
                            .text_color(fg)
                            .shadow(theme.focus_ring(bg))
                    })
                    .on_click(cx.listener(move |tab, _, window, cx| {
                        if let Some(output) = &mut tab.transcript {
                            output.select(index);
                            tab.focus.focus(window, cx);
                            cx.notify();
                        }
                    }))
                    .child(label)
            })
            .collect::<Vec<_>>();
        div()
            .id("terminal-output")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(TerminalTab::close_output))
            .flex()
            .flex_col()
            .size_full()
            .p(space::S3)
            .gap(space::S2)
            .bg(colors.panel)
            .text_color(colors.text)
            .text_size(text::BODY)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(
                        TextButton::new(
                            "terminal-return",
                            words.terminal_output_return(),
                            ButtonKind::Secondary,
                        )
                        .on_click(cx.listener(|tab, _, window, cx| {
                            tab.close_output(&CloseOutput, window, cx)
                        })),
                    ),
            )
            .child(
                div()
                    .text_color(colors.text_secondary)
                    .child(words.terminal_output_help()),
            )
            .child(
                div()
                    .id("terminal-output-lines")
                    .test_support()
                    .track_focus(&tab.focus)
                    .role(Role::ListBox)
                    .aria_label(title)
                    .aria_description(words.terminal_output_help())
                    .on_key_down(cx.listener(TerminalTab::read_key))
                    .flex_1()
                    .min_h_0()
                    .font_family(theme.platform.mono_font())
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .id("terminal-output-empty")
                                .role(Role::Status)
                                .child(words.terminal_output_empty()),
                        )
                    })
                    .children(rows),
            )
            .into_any_element()
    }
}
