// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What a terminal tab shows: the other computer's shell output, read as a terminal reads
//! it, into a grid of cells with its scrollback.
//!
//! [`Screen`] wraps `alacritty_terminal`'s model and parser, as Zed's terminal does; the
//! shell runs on the other computer, so nothing here starts a process. What the shell asks
//! of the terminal (its colours, a device report) is answered through [`Screen::replies`],
//! which the session sends back as input. A shell cannot set this computer's clipboard
//! (OSC 52 is off): copying is something the person does.
//!
//! The tab reads the visible part as [`Line`]s of [`Run`]s, each a stretch of cells with one
//! look, and finds text in the whole scrollback with [`Screen::find`].

use std::{cell::RefCell, rc::Rc};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{Column, Direction, Line as GridLine, Point, Side},
    selection::{Selection, SelectionType},
    term::{
        Config, Osc52, TermMode,
        cell::Flags,
        search::{Match, RegexIter, RegexSearch},
    },
    vte::ansi::{Color, NamedColor, Processor, Rgb},
};

/// Lines kept above the screen.
const SCROLLBACK: usize = 10_000;
/// A read-only view freezes recent output while the shell keeps writing. Combining
/// characters occupy no columns, so the text in each row needs its own bound too.
const TRANSCRIPT_ROWS: usize = 256;
const TRANSCRIPT_CHARS_PER_ROW: usize = 2048;
/// The most matches a find marks; past these it says there are more.
pub const MOST_FOUND: usize = 1000;

/// How many rows and columns of cells the tab has room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub columns: u16,
}

impl Size {
    /// The engine's bounds: at least one cell, at most 512 rows and 1024 columns.
    pub fn clamped(self) -> Self {
        Self {
            rows: self.rows.clamp(1, 512),
            columns: self.columns.clamp(1, 1024),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }

    fn screen_lines(&self) -> usize {
        self.rows as usize
    }

    fn columns(&self) -> usize {
        self.columns as usize
    }
}

/// A colour, as the shell asked for it once the palette is applied.
pub type Colour = Rgb;

/// How a stretch of cells looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub fg: Colour,
    /// `None` is the stage behind the terminal.
    pub bg: Option<Colour>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub mark: Mark,
}

/// Whether the person picked out a cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    None,
    Selected,
    /// A match of the find.
    Found,
    /// The match the find is on.
    Current,
}

/// Cells next to each other on one line that look the same. A wide character, which takes
/// two columns, is a run of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    /// The columns the run takes.
    pub columns: u16,
    pub wide: bool,
    pub look: Look,
}

/// One visible line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub runs: Vec<Run>,
}

impl Line {
    pub fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }
}

/// Where the cursor is drawn, on the visible lines, and the character it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: u16,
    pub column: u16,
    pub character: char,
    pub wide: bool,
}

/// The modes the shell set that change what keys and pastes send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// Arrow keys send `ESC O` rather than `ESC [`.
    pub app_cursor: bool,
    /// Pasted text is wrapped so the shell knows it was pasted.
    pub bracketed_paste: bool,
    /// A full-screen program (an editor, a pager) has the screen; there is no scrollback.
    pub alt_screen: bool,
}

/// What the terminal model tells its owner. Kept by the listener while the parser runs, and
/// taken after.
#[derive(Clone, Default)]
struct Told(Rc<RefCell<Vec<Event>>>);

impl EventListener for Told {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

/// A find over the scrollback and the screen.
struct Found {
    regex: RegexSearch,
    matches: Vec<Match>,
    current: usize,
}

/// The terminal's grid, what the shell's output did to it, and what the person picked out.
pub struct Screen {
    term: Term<Told>,
    parser: Processor,
    told: Told,
    size: Size,
    title: Option<String>,
    replies: Vec<u8>,
    found: Option<Found>,
}

impl Screen {
    pub fn new(size: Size) -> Self {
        let size = size.clamped();
        let told = Told::default();
        let config = Config {
            scrolling_history: SCROLLBACK,
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &size, told.clone()),
            parser: Processor::new(),
            told,
            size,
            title: None,
            replies: Vec::new(),
            found: None,
        }
    }

    /// Reads output from the shell.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.feed_part(bytes);
        self.refresh_find();
    }

    pub(super) fn deadline(&self) -> Option<std::time::Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// The parser buffers DEC 2026 output but does not run its own timer.
    pub(super) fn finish_update(&mut self) {
        if self.deadline().is_some() {
            self.parser.stop_sync(&mut self.term);
            self.feed_part(&[]);
            self.refresh_find();
        }
    }

    pub(super) fn interrupt(&mut self) {
        self.finish_update();
        self.parser = Processor::new();
    }

    pub(super) fn feed_part(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        let told = std::mem::take(&mut *self.told.0.borrow_mut());
        for event in told {
            match event {
                Event::Title(title) => self.title = Some(title),
                Event::ResetTitle => self.title = None,
                Event::PtyWrite(text) => self.replies.extend(text.into_bytes()),
                Event::ColorRequest(index, format) => {
                    let colour = self.term.colors()[index].unwrap_or_else(|| palette(index));
                    self.replies.extend(format(colour).into_bytes());
                }
                // The rest are about a window or a local process this terminal doesn't have.
                _ => {}
            }
        }
    }

    /// Takes what the terminal answers the shell, to send back as input.
    pub fn replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Gives the grid room for `size`; `false` when it already had it.
    pub fn resize(&mut self, size: Size) -> bool {
        let size = size.clamped();
        if size == self.size {
            return false;
        }
        self.size = size;
        self.term.resize(size);
        true
    }

    /// The title the shell gave itself.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn modes(&self) -> Modes {
        let mode = self.term.mode();
        Modes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
        }
    }

    /// Scrolls the view by `lines`, up when positive.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_page(&mut self, up: bool) {
        self.term.scroll_display(match up {
            true => Scroll::PageUp,
            false => Scroll::PageDown,
        });
    }

    /// Back to the newest output, as typing does.
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// How far up the scrollback the view is, in lines.
    pub fn scrolled(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Recent rows through the bottom of the current viewport, in reading order. Like
    /// the drawn grid this excludes concealed text, wide-character spacers and escapes.
    pub fn transcript(&self) -> Vec<String> {
        let grid = self.term.grid();
        let end = self.term.bottommost_line().0 - self.scrolled() as i32;
        let mut lines = Vec::new();
        // A tall viewport can have hundreds of unused rows below the prompt.
        // Include it without scanning the entire scrollback of an empty terminal.
        let scan = TRANSCRIPT_ROWS.max(usize::from(self.size.rows));
        for line in (self.term.topmost_line().0..=end).rev().take(scan) {
            let row = &grid[GridLine(line)];
            let mut text = String::new();
            let mut remaining = TRANSCRIPT_CHARS_PER_ROW;
            for column in 0..self.size.columns as usize {
                let cell = &row[Column(column)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if remaining == 0 {
                    break;
                }
                remaining -= 1;
                if cell.flags.contains(Flags::HIDDEN) {
                    text.push(' ');
                    continue;
                }
                text.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    let count = remaining.min(extra.len());
                    text.extend(&extra[..count]);
                    remaining -= count;
                }
            }
            text.truncate(text.trim_end().len());
            if !text.is_empty() || !lines.is_empty() {
                lines.push(text);
                if lines.len() == TRANSCRIPT_ROWS {
                    break;
                }
            }
        }
        lines.reverse();
        lines
    }

    /// Where the cursor is, if the shell shows it and the view shows its line.
    pub fn cursor(&self) -> Option<Cursor> {
        if !self.term.mode().contains(TermMode::SHOW_CURSOR) {
            return None;
        }
        let point = self.term.grid().cursor.point;
        let row = point.line.0 + self.scrolled() as i32;
        let cell = &self.term.grid()[point];
        (0..self.size.rows as i32).contains(&row).then_some(Cursor {
            row: row as u16,
            column: point.column.0 as u16,
            character: if cell.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                cell.c
            },
            wide: cell.flags.contains(Flags::WIDE_CHAR),
        })
    }

    /// The visible lines, top first.
    pub fn lines(&self) -> Vec<Line> {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let selection = content.selection;
        let colors = content.colors;
        let mut lines = vec![Line::default(); self.size.rows as usize];
        for indexed in content.display_iter {
            let cell = indexed.cell;
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let row = indexed.point.line.0 + offset;
            let Some(line) = usize::try_from(row).ok().and_then(|row| lines.get_mut(row)) else {
                continue;
            };
            let mark = if selection.is_some_and(|range| range.contains(indexed.point)) {
                Mark::Selected
            } else {
                self.mark_at(indexed.point)
            };
            let mut fg = resolve(cell.fg, colors);
            let mut bg = match cell.bg {
                Color::Named(NamedColor::Background) => None,
                colour => Some(resolve(colour, colors)),
            };
            if cell.flags.contains(Flags::INVERSE) {
                let back =
                    bg.unwrap_or_else(|| resolve(Color::Named(NamedColor::Background), colors));
                bg = Some(fg);
                fg = back;
            }
            if cell.flags.contains(Flags::DIM) {
                fg = dim(fg);
            }
            let look = Look {
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: cell.flags.contains(Flags::STRIKEOUT),
                mark,
            };
            let wide = cell.flags.contains(Flags::WIDE_CHAR);
            let hidden = cell.flags.contains(Flags::HIDDEN);
            let character = if hidden { ' ' } else { cell.c };
            match line.runs.last_mut() {
                Some(run) if run.look == look && !run.wide && !wide => {
                    run.text.push(character);
                    run.columns += 1;
                }
                _ => line.runs.push(Run {
                    text: character.to_string(),
                    columns: if wide { 2 } else { 1 },
                    wide,
                    look,
                }),
            }
            if !hidden && let Some(extra) = cell.zerowidth() {
                let run = line.runs.last_mut().expect("a run was just pushed to");
                run.text.extend(extra.iter());
            }
        }
        lines
    }

    fn mark_at(&self, point: Point) -> Mark {
        let Some(found) = &self.found else {
            return Mark::None;
        };
        // Matches are in order, so the one that could hold `point` is found by halving.
        let at = found.matches.partition_point(|found| *found.end() < point);
        match found.matches.get(at) {
            Some(range) if range.contains(&point) && at == found.current => Mark::Current,
            Some(range) if range.contains(&point) => Mark::Found,
            _ => Mark::None,
        }
    }

    /// The grid cell under a visible `row` and `column`.
    fn point(&self, row: u16, column: u16) -> Point {
        let line = row as i32 - self.scrolled() as i32;
        let column = column.min(self.size.columns.saturating_sub(1));
        Point::new(GridLine(line), Column(column as usize))
    }

    /// Starts picking out text at a cell: by character, or by word on a double click and by
    /// line on a triple.
    pub fn select_from(&mut self, row: u16, column: u16, clicks: usize) {
        let kind = match clicks {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(kind, self.point(row, column), Side::Left));
    }

    /// Extends what is picked out to a cell.
    pub fn select_to(&mut self, row: u16, column: u16) {
        let point = self.point(row, column);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, Side::Right);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// What is picked out, as text.
    pub fn selected(&self) -> Option<String> {
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        // Alacritty copies the underlying characters even when SGR 8 hid them.
        // Never put a selection containing concealed text on the clipboard.
        if self.concealed(range.start, range.end) {
            return None;
        }
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Finds `query` in the scrollback and the screen, ignoring case, and goes to the last
    /// match: the newest. Returns how many there are.
    pub fn find(&mut self, query: &str) -> usize {
        if query.is_empty() {
            self.found = None;
            return 0;
        }
        // The query is text, not a pattern: what the person types is what is found.
        let pattern = escape(&query.to_lowercase());
        let Ok(regex) = RegexSearch::new(&pattern) else {
            self.found = None;
            return 0;
        };
        self.found = Some(Found {
            regex,
            matches: Vec::new(),
            current: 0,
        });
        self.refresh_find();
        self.show_current();
        self.found.as_ref().map_or(0, |f| f.matches.len())
    }

    fn concealed(&self, start: Point, end: Point) -> bool {
        (start.line.0..=end.line.0).any(|line| {
            let first = if line == start.line.0 {
                start.column.0
            } else {
                0
            };
            let last = if line == end.line.0 {
                end.column.0
            } else {
                self.term.last_column().0
            };
            (first..=last).any(|col| {
                self.term.grid()[Point::new(GridLine(line), Column(col))]
                    .flags
                    .contains(Flags::HIDDEN)
            })
        })
    }

    /// Recompute once per batch. Do not scroll the viewport as output arrives.
    pub(super) fn refresh_find(&mut self) {
        let Some(mut found) = self.found.take() else {
            return;
        };
        let current = found.matches.get(found.current).cloned();
        let start = Point::new(self.term.topmost_line(), Column(0));
        let end = Point::new(self.term.bottommost_line(), self.term.last_column());
        let mut matches = std::collections::VecDeque::with_capacity(MOST_FOUND);
        for hit in RegexIter::new(start, end, Direction::Right, &self.term, &mut found.regex) {
            if self.concealed(*hit.start(), *hit.end()) {
                continue;
            }
            if matches.len() == MOST_FOUND {
                matches.pop_front();
            }
            matches.push_back(hit);
        }
        found.current = current
            .and_then(|selected| matches.iter().position(|m| *m == selected))
            .unwrap_or_else(|| matches.len().saturating_sub(1));
        found.matches = matches.into();
        self.found = Some(found);
    }

    /// Goes to the next match, down when `forward`, wrapping around.
    pub fn find_next(&mut self, forward: bool) {
        let Some(found) = &mut self.found else {
            return;
        };
        let count = found.matches.len();
        if count == 0 {
            return;
        }
        found.current = match forward {
            true => (found.current + 1) % count,
            false => (found.current + count - 1) % count,
        };
        self.show_current();
    }

    /// Which match the find is on, from one, and how many there are.
    pub fn found(&self) -> Option<(usize, usize)> {
        self.found.as_ref().map(|found| match found.matches.len() {
            0 => (0, 0),
            count => (found.current + 1, count),
        })
    }

    pub fn end_find(&mut self) {
        self.found = None;
    }

    fn show_current(&mut self) {
        let point = self
            .found
            .as_ref()
            .and_then(|found| found.matches.get(found.current))
            .map(|range| *range.start());
        if let Some(point) = point {
            self.term.scroll_to_point(point);
        }
    }

    /// Every line from the top of the scrollback, as text: what a test reads.
    #[cfg(test)]
    fn all_text(&self) -> Vec<String> {
        let grid = self.term.grid();
        (self.term.topmost_line().0..=self.term.bottommost_line().0)
            .map(|line| {
                let row = &grid[GridLine(line)];
                (0..self.size.columns as usize)
                    .map(|column| row[Column(column)].c)
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }
}

/// Escapes what a regex would read as other than itself.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// A colour the shell named, in this terminal's palette.
fn resolve(colour: Color, colors: &alacritty_terminal::term::color::Colors) -> Colour {
    match colour {
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => colors[index as usize].unwrap_or_else(|| palette(index as usize)),
        Color::Named(name) => colors[name].unwrap_or_else(|| palette(name as usize)),
    }
}

const fn rgb(value: u32) -> Colour {
    Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

/// The sixteen named colours, legible on the dark stage every scheme puts a terminal on.
const NAMED: [Colour; 16] = [
    rgb(0x1d1f21),
    rgb(0xe0605e),
    rgb(0x8fc06a),
    rgb(0xe6c264),
    rgb(0x6fa3e6),
    rgb(0xc48fd8),
    rgb(0x67c1c4),
    rgb(0xd5d8dc),
    rgb(0x6b7078),
    rgb(0xf07f7d),
    rgb(0xa8d68a),
    rgb(0xf2d684),
    rgb(0x8fbaf2),
    rgb(0xd7a9e8),
    rgb(0x8ad5d7),
    rgb(0xf5f6f7),
];
pub const FOREGROUND: Colour = rgb(0xe3e5e8);
/// The theme's stage, which every scheme puts a terminal on.
pub const BACKGROUND: Colour = rgb(0x1c1c1e);

/// The colour at `index` of the xterm palette: the named sixteen, a 6×6×6 cube, 24 greys,
/// then the foreground, background and cursor.
fn palette(index: usize) -> Colour {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..16 => NAMED[index],
        16..232 => {
            let cube = index - 16;
            Rgb {
                r: LEVELS[cube / 36],
                g: LEVELS[cube / 6 % 6],
                b: LEVELS[cube % 6],
            }
        }
        232..256 => {
            let level = 8 + (index - 232) as u8 * 10;
            Rgb {
                r: level,
                g: level,
                b: level,
            }
        }
        _ if index == NamedColor::Background as usize => BACKGROUND,
        _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&index) => {
            dim(NAMED[index - NamedColor::DimBlack as usize])
        }
        _ if index == NamedColor::DimForeground as usize => dim(FOREGROUND),
        _ => FOREGROUND,
    }
}

/// A faint colour: two thirds of the way from black.
fn dim(colour: Colour) -> Colour {
    let third = |value: u8| (value as u16 * 2 / 3) as u8;
    Rgb {
        r: third(colour.r),
        g: third(colour.g),
        b: third(colour.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(rows: u16, columns: u16) -> Screen {
        Screen::new(Size { rows, columns })
    }

    #[test]
    fn the_transcript_keeps_a_prompt_above_a_tall_empty_screen() {
        let mut screen = screen(512, 16);
        screen.feed(b"ready");
        assert_eq!(screen.transcript(), ["ready"]);
    }

    #[test]
    fn the_transcript_bounds_scrollback_and_keeps_only_visible_characters() {
        let mut screen = screen(4, 48);
        for _ in 0..TRANSCRIPT_ROWS + 4 {
            screen.feed(b"earlier\r\n");
        }
        screen.feed("A界e\u{301} \u{1b}[8mconcealed\u{1b}[0m".as_bytes());
        let transcript = screen.transcript();
        assert_eq!(transcript.len(), TRANSCRIPT_ROWS);
        assert_eq!(transcript.last().unwrap(), "A界e\u{301}");
        assert!(transcript.iter().all(|row| !row.contains("concealed")));
        screen.scroll_page(true);
        assert_eq!(
            screen.transcript().last().unwrap(),
            "earlier",
            "review follows the scrolled viewport"
        );
    }

    #[test]
    fn output_lands_in_the_grid_with_its_colours() {
        let mut screen = screen(3, 20);
        screen.feed(b"plain \x1b[1;31mred\x1b[0m\r\nnext");
        let lines = screen.lines();
        assert_eq!(lines[0].text().trim_end(), "plain red");
        assert_eq!(lines[1].text().trim_end(), "next");
        let red = lines[0]
            .runs
            .iter()
            .find(|run| run.text == "red")
            .expect("a run of its own");
        assert_eq!(red.look.fg, NAMED[1]);
        assert!(red.look.bold);
        assert_eq!(red.look.bg, None);
        assert_eq!(
            screen.cursor(),
            Some(Cursor {
                row: 1,
                column: 4,
                character: ' ',
                wide: false
            })
        );
    }

    #[test]
    fn a_wide_character_takes_two_columns_and_one_place_in_the_text() {
        let mut screen = screen(1, 6);
        screen.feed("a界b".as_bytes());
        let line = &screen.lines()[0];
        assert_eq!(line.text().trim_end(), "a界b");
        assert_eq!(line.runs.iter().map(|run| run.columns).sum::<u16>(), 6);
        let wide: Vec<_> = line
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.wide))
            .collect();
        assert_eq!(wide[..3], [("a", false), ("界", true), ("b  ", false)]);
    }

    #[test]
    fn what_the_shell_asks_is_answered_as_input() {
        let mut screen = screen(2, 10);
        // Where is the cursor?
        screen.feed(b"ab\x1b[6n");
        assert_eq!(screen.replies(), b"\x1b[1;3R");
        assert!(screen.replies().is_empty());
    }

    #[test]
    fn the_shell_sets_the_title_and_the_modes_keys_follow() {
        let mut screen = screen(2, 10);
        screen.feed(b"\x1b]0;builder@buildbox\x07\x1b[?1h\x1b[?2004h");
        assert_eq!(screen.title(), Some("builder@buildbox"));
        assert_eq!(
            screen.modes(),
            Modes {
                app_cursor: true,
                bracketed_paste: true,
                alt_screen: false
            }
        );
    }

    #[test]
    fn a_shell_cannot_set_this_computers_clipboard() {
        let mut screen = screen(2, 10);
        screen.feed(b"\x1b]52;c;aGVsbG8=\x07");
        assert!(screen.replies().is_empty());
        assert!(screen.told.0.borrow().is_empty());
    }

    #[test]
    fn scrolled_back_output_stays_until_the_view_comes_down() {
        let mut screen = screen(2, 10);
        screen.feed(b"one\r\ntwo\r\nthree\r\nfour");
        screen.scroll(2);
        assert_eq!(screen.scrolled(), 2);
        assert_eq!(screen.lines()[0].text().trim_end(), "one");
        assert_eq!(screen.cursor(), None);
        screen.scroll_to_bottom();
        assert_eq!(screen.lines()[1].text().trim_end(), "four");
    }

    #[test]
    fn resizing_keeps_what_was_written() {
        let mut screen = screen(2, 10);
        screen.feed(b"kept");
        assert!(screen.resize(Size {
            rows: 4,
            columns: 20
        }));
        assert!(!screen.resize(Size {
            rows: 4,
            columns: 20
        }));
        assert_eq!(screen.all_text()[0], "kept");
        assert_eq!(
            Size {
                rows: 0,
                columns: 5000
            }
            .clamped(),
            Size {
                rows: 1,
                columns: 1024
            }
        );
    }

    #[test]
    fn interrupted_redraw_flushes_and_replies_survive() {
        let mut screen = screen(3, 30);
        screen.feed(b"\x1b[?2026hhello\x1b[6n");
        assert!(screen.deadline().is_some());
        assert!(!screen.lines()[0].text().contains("hello"));
        screen.finish_update();
        assert!(screen.deadline().is_none());
        assert!(screen.lines()[0].text().contains("hello"));
        assert!(!screen.replies().is_empty());
        screen.feed(b"\x1b[?2026h!\x1b[?2026l");
        assert!(screen.deadline().is_none());
        assert!(screen.lines()[0].text().contains("hello!"));
    }

    #[test]
    fn concealment_covers_cursor_search_and_selection() {
        let mut screen = screen(2, 30);
        screen.feed(b"\x1b[8msecret\r");
        assert_eq!(screen.cursor().unwrap().character, ' ');
        screen.select_from(0, 0, 1);
        screen.select_to(0, 5);
        assert!(screen.selected().is_none());
        assert_eq!(screen.find("secret"), 0);
    }

    #[test]
    fn output_keeps_the_current_match_when_still_present() {
        let mut screen = screen(3, 30);
        screen.feed(b"cat cat");
        screen.find("cat");
        screen.find_next(true);
        screen.feed(b" cat");
        assert_eq!(screen.found(), Some((1, 3)));
    }

    #[test]
    fn find_goes_from_the_newest_match_and_wraps() {
        let mut screen = screen(2, 30);
        screen.feed(b"admission one\r\nother\r\nAdmission two\r\nadmission (three)");
        assert_eq!(screen.find("ADMISSION"), 3);
        assert_eq!(screen.found(), Some((3, 3)));
        screen.find_next(true);
        assert_eq!(screen.found(), Some((1, 3)));
        assert!(
            screen.scrolled() > 0,
            "the first match is in the scrollback"
        );
        // Characters a pattern would read are found as themselves.
        assert_eq!(screen.find("(three)"), 1);
        let current = screen.lines()[1]
            .runs
            .iter()
            .find(|run| run.look.mark == Mark::Current)
            .map(|run| run.text.clone());
        assert_eq!(current.as_deref(), Some("(three)"));
        assert_eq!(screen.find("absent"), 0);
        assert_eq!(screen.found(), Some((0, 0)));
        screen.end_find();
        assert_eq!(screen.found(), None);
    }

    #[test]
    fn a_selection_reads_back_as_text() {
        let mut screen = screen(2, 20);
        screen.feed(b"cargo test -p skywalk");
        screen.select_from(0, 6, 1);
        screen.select_to(0, 9);
        assert_eq!(screen.selected().as_deref(), Some("test"));
        screen.select_from(0, 16, 2);
        assert_eq!(screen.selected().as_deref(), Some("skywalk"));
        screen.clear_selection();
        assert_eq!(screen.selected(), None);
    }

    #[test]
    fn the_palette_has_the_cube_and_the_greys() {
        assert_eq!(palette(16), rgb(0x000000));
        assert_eq!(palette(231), rgb(0xffffff));
        assert_eq!(palette(196), rgb(0xff0000));
        assert_eq!(palette(232), rgb(0x080808));
        assert_eq!(palette(255), rgb(0xeeeeee));
        assert_eq!(palette(NamedColor::Background as usize), BACKGROUND);
    }
}
