// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The terminal's screen, painted cell by cell.
//!
//! Laying out measures one cell of the platform's fixed-width font, fits as many rows and
//! columns as the space holds and gives the session that size. Painting draws, in order: the
//! backgrounds of runs and of what is selected or found, the cursor's block, every run's text
//! at its column with each glyph forced to the cell's width, then the character under a
//! solid cursor again in the stage's colour, and what an input method is composing.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    App, BorderStyle, Bounds, ElementInputHandler, Entity, FocusHandle, FontStyle, FontWeight,
    Hsla, IntoElement, ParentElement as _, Pixels, Point, RenderOnce, Rgba, SharedString,
    StrikethroughStyle, Styled, TextAlign, TextRun, UnderlineStyle, Window, canvas, div, fill,
    font, outline, point, px, size,
};

use super::TerminalTab;
use crate::{
    platform::Platform,
    terminal::{
        TerminalSession,
        screen::{Colour, Cursor, Line, Look, Mark, Size},
    },
};

/// The terminal's type size.
const FONT_SIZE: Pixels = px(13.);
/// A line's height, as a multiple of the type size.
const LINE_HEIGHT: f32 = 1.3;

/// Where the grid was laid out: its top left corner and one cell's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub origin: Point<Pixels>,
    pub cell: gpui_kit::Size<Pixels>,
}

impl Layout {
    /// The row and column under `position`, held to the grid's top left.
    pub fn cell_at(&self, position: Point<Pixels>) -> (u16, u16) {
        let row = ((position.y - self.origin.y) / self.cell.height)
            .floor()
            .max(0.);
        let column = ((position.x - self.origin.x) / self.cell.width)
            .floor()
            .max(0.);
        (row as u16, column as u16)
    }

    fn at(&self, row: u16, column: u16) -> Point<Pixels> {
        point(
            self.origin.x + self.cell.width * column as f32,
            self.origin.y + self.cell.height * row as f32,
        )
    }

    fn cells(&self, row: u16, column: u16, columns: u16) -> Bounds<Pixels> {
        Bounds::new(
            self.at(row, column),
            size(self.cell.width * columns as f32, self.cell.height),
        )
    }
}

#[derive(IntoElement)]
pub(super) struct Grid {
    pub tab: Entity<TerminalTab>,
    pub session: Entity<TerminalSession>,
    pub focus: FocusHandle,
    pub focused: bool,
    /// Whether the shell is there to show a cursor for.
    pub cursor: bool,
    pub layout: Rc<Cell<Option<Layout>>>,
    pub composing: Option<String>,
    pub selection: Hsla,
    pub found: Hsla,
    pub current: Hsla,
}

/// What laying out read of the screen, for painting.
struct Laid {
    layout: Layout,
    lines: Vec<Line>,
    cursor: Option<Cursor>,
}

impl RenderOnce for Grid {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            tab,
            session,
            focus,
            focused,
            cursor: shows_cursor,
            layout: layout_cell,
            composing,
            selection,
            found,
            current,
        } = self;
        let family = Platform::CURRENT.mono_font();
        div().size_full().child(
            canvas(
                move |bounds, window, cx| {
                    let text_system = window.text_system();
                    let font_id = text_system.resolve_font(&font(family));
                    let width = text_system
                        .advance(font_id, FONT_SIZE, 'm')
                        .map(|advance| advance.width)
                        .unwrap_or(FONT_SIZE * 0.6);
                    let cell = size(width, (FONT_SIZE * LINE_HEIGHT).round());
                    let layout = Layout {
                        origin: bounds.origin,
                        cell,
                    };
                    layout_cell.set(Some(layout));
                    let fits = Size {
                        rows: (bounds.size.height / cell.height).floor() as u16,
                        columns: (bounds.size.width / cell.width).floor() as u16,
                    };
                    session.update(cx, |session, cx| session.resize(fits, cx));
                    let screen = session.read(cx).screen();
                    Laid {
                        layout,
                        lines: screen.lines(),
                        cursor: screen.cursor().filter(|_| shows_cursor),
                    }
                },
                move |bounds, laid, window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, tab), cx);
                    let marks = Marks {
                        selection,
                        found,
                        current,
                    };
                    paint(
                        &laid,
                        family,
                        focused,
                        composing.as_deref(),
                        marks,
                        window,
                        cx,
                    );
                },
            )
            .size_full(),
        )
    }
}

/// The colours of what the person picked out.
#[derive(Clone, Copy)]
struct Marks {
    selection: Hsla,
    found: Hsla,
    current: Hsla,
}

impl Marks {
    fn of(self, mark: Mark) -> Option<Hsla> {
        match mark {
            Mark::None => None,
            Mark::Selected => Some(self.selection),
            Mark::Found => Some(self.found),
            Mark::Current => Some(self.current),
        }
    }
}

pub(super) fn colour(colour: Colour) -> Hsla {
    Rgba {
        r: colour.r as f32 / 255.,
        g: colour.g as f32 / 255.,
        b: colour.b as f32 / 255.,
        a: 1.,
    }
    .into()
}

fn run_font(family: &'static str, look: &Look) -> gpui_kit::Font {
    let mut run_font = font(family);
    if look.bold {
        run_font.weight = FontWeight::BOLD;
    }
    if look.italic {
        run_font.style = FontStyle::Italic;
    }
    run_font
}

/// Shapes and paints `text` from a cell, each glyph `columns` cells wide.
#[allow(clippy::too_many_arguments)]
fn paint_text(
    text: &str,
    look: &Look,
    colour: Hsla,
    family: &'static str,
    at: Point<Pixels>,
    glyph: Pixels,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: text.len(),
        font: run_font(family, look),
        color: colour,
        background_color: None,
        underline: look.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(colour),
            wavy: false,
        }),
        strikethrough: look.strikeout.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(colour),
        }),
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        FONT_SIZE,
        &[run],
        Some(glyph),
    );
    if let Err(error) = shaped.paint(at, line_height, TextAlign::Left, None, window, cx) {
        tracing::debug!(%error, "a run of the terminal was not painted");
    }
}

fn paint(
    laid: &Laid,
    family: &'static str,
    focused: bool,
    composing: Option<&str>,
    marks: Marks,
    window: &mut Window,
    cx: &mut App,
) {
    let layout = laid.layout;
    let line_height = layout.cell.height;

    for (row, line) in laid.lines.iter().enumerate() {
        let mut column = 0;
        for run in &line.runs {
            let background = marks.of(run.look.mark).or(run.look.bg.map(colour));
            if let Some(background) = background {
                window.paint_quad(fill(
                    layout.cells(row as u16, column, run.columns),
                    background,
                ));
            }
            column += run.columns;
        }
    }

    let solid = focused && composing.is_none();
    if let Some(cursor) = laid.cursor {
        let width = if cursor.wide { 2 } else { 1 };
        let block = layout.cells(cursor.row, cursor.column, width);
        let ink = colour(crate::terminal::screen::FOREGROUND);
        match solid {
            true => window.paint_quad(fill(block, ink)),
            false => window.paint_quad(outline(block, ink, BorderStyle::Solid)),
        }
    }

    for (row, line) in laid.lines.iter().enumerate() {
        let mut column = 0;
        for run in &line.runs {
            let blank = run.text.chars().all(|character| character == ' ');
            if !blank || run.look.underline || run.look.strikeout {
                let cells = if run.wide { 2. } else { 1. };
                paint_text(
                    &run.text,
                    &run.look,
                    colour(run.look.fg),
                    family,
                    layout.at(row as u16, column),
                    layout.cell.width * cells,
                    line_height,
                    window,
                    cx,
                );
            }
            column += run.columns;
        }
    }

    let Some(cursor) = laid.cursor else {
        return;
    };
    let at = layout.at(cursor.row, cursor.column);
    if solid && cursor.character != ' ' {
        let look = laid.lines[cursor.row as usize]
            .runs
            .iter()
            .scan(0, |column, run| {
                let start = *column;
                *column += run.columns;
                Some((start, run))
            })
            .find(|(start, run)| (*start..*start + run.columns).contains(&cursor.column))
            .map(|(_, run)| run.look)
            .unwrap_or(Look {
                fg: crate::terminal::screen::FOREGROUND,
                bg: None,
                bold: false,
                italic: false,
                underline: false,
                strikeout: false,
                mark: Mark::None,
            });
        let cells = if cursor.wide { 2. } else { 1. };
        paint_text(
            &cursor.character.to_string(),
            &look,
            colour(crate::terminal::screen::BACKGROUND),
            family,
            at,
            layout.cell.width * cells,
            line_height,
            window,
            cx,
        );
    }
    if let Some(composing) = composing {
        let look = Look {
            fg: crate::terminal::screen::FOREGROUND,
            bg: None,
            bold: false,
            italic: false,
            underline: true,
            strikeout: false,
            mark: Mark::None,
        };
        let columns = composing.chars().count().max(1) as u16;
        window.paint_quad(fill(
            layout.cells(cursor.row, cursor.column, columns),
            colour(crate::terminal::screen::BACKGROUND),
        ));
        paint_text(
            composing,
            &look,
            colour(look.fg),
            family,
            at,
            layout.cell.width,
            line_height,
            window,
            cx,
        );
    }
}
