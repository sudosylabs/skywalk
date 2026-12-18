// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A terminal tab as an input method's text: a composition shown at the cursor, and text sent
//! to the shell once committed.
//!
//! The shell's line is on the other computer, so the tab's text is only the composition in
//! progress. A dead key or an input method's first strokes mark text here; committing it, or
//! ending the composition, sends it. Keys the input method doesn't take reach the tab as keys.

use std::ops::Range;

use gpui_kit::{Bounds, Context, EntityInputHandler, Pixels, UTF16Selection, Window, size};

use super::TerminalTab;

impl TerminalTab {
    fn composing_length(&self) -> usize {
        self.composing
            .as_deref()
            .map_or(0, |text| text.encode_utf16().count())
    }

    /// Sends text the platform typed or an input method committed.
    fn commit(&mut self, text: &str, cx: &mut Context<Self>) {
        self.composing = None;
        cx.notify();
        if !text.is_empty() {
            self.send(text.as_bytes(), cx);
        }
    }
}

impl EntityInputHandler for TerminalTab {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let units: Vec<u16> = self.composing.as_deref()?.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted_range = Some(range.clone());
        String::from_utf16(&units[range]).ok()
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composing_length();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.as_ref().map(|_| 0..self.composing_length())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.composing.take() {
            self.commit(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    /// Where the input method shows its candidates: under the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.get()?;
        let cursor = self.session.read(cx).screen().cursor();
        let origin = match cursor {
            Some(cursor) => gpui_kit::point(
                layout.origin.x + layout.cell.width * cursor.column as f32,
                layout.origin.y + layout.cell.height * cursor.row as f32,
            ),
            None => element_bounds.origin,
        };
        Some(Bounds::new(
            origin,
            size(layout.cell.width, layout.cell.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui_kit::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
