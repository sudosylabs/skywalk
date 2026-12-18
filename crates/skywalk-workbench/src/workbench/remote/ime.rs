// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A remote tab as an input method's text: a composition that waits here, and text that goes
//! to the other computer once committed.
//!
//! The other computer has no text field this side can see, so the tab's text is only the
//! composition in progress. A dead key or an input method's first strokes mark text here;
//! committing it, or ending the composition, sends the text. Keys an input method doesn't
//! take still reach the tab as keys.

use std::ops::Range;

use gpui_kit::{
    Bounds, Context, EntityInputHandler, Pixels, UTF16Selection, Window, point, px, size,
};

use super::RemoteTab;

impl RemoteTab {
    fn composing_length(&self) -> usize {
        self.composing
            .as_deref()
            .map_or(0, |text| text.encode_utf16().count())
    }
}

impl EntityInputHandler for RemoteTab {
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

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.composing.take()
            && self.takes_keyboard(window, cx)
        {
            self.commit(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.takes_keyboard(window, cx) {
            self.commit(text, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing =
            (self.takes_keyboard(window, cx) && !text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    /// Where the input method shows its candidates: above the composition, which the tab
    /// shows at its bottom left.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(
            point(
                element_bounds.left() + px(16.),
                element_bounds.bottom() - px(44.),
            ),
            size(px(1.), px(18.)),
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
