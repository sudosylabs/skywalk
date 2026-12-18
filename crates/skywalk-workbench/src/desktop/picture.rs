// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Where the other computer's picture sits in its tab, and what a point on it means there.
//!
//! The picture arrives in its own pixels. Fit shows each of them on one pixel of this
//! screen, made smaller when the tab can't hold the picture; Stretch fills the tab. Both keep
//! the picture's shape and centre it. A point is sent as a pixel of the display the picture
//! came from, in the desktop coordinates the other computer gave for it.

use gpui_kit::{Bounds, Pixels, Point, ScrollDelta, Size, point, px, size};
use skywalk_app::FfiDisplay;
use skywalk_app::domain::{MAX_PRECISE_WHEEL, WHEEL_DETENT};

use crate::settings::model::PictureSize;

/// Where a picture of `picture` pixels is drawn in `area`, on a screen of `scale_factor`
/// pixels to the point.
///
/// At its original size a picture larger than the area follows `pointer`: the pointer a
/// fraction of the way across the area is over the picture that same fraction of the way
/// across it, so moving toward an edge brings that edge in. The wheel stays with the other
/// computer, which is why the picture doesn't scroll.
pub fn placement(
    picture: Size<u32>,
    area: Bounds<Pixels>,
    scale_factor: f32,
    choice: PictureSize,
    pointer: Option<Point<Pixels>>,
) -> Bounds<Pixels> {
    if picture.width == 0 || picture.height == 0 || scale_factor <= 0. {
        return Bounds::new(area.center(), Size::default());
    }
    let natural = size(
        picture.width as f32 / scale_factor,
        picture.height as f32 / scale_factor,
    );
    let fill = f32::min(
        f32::from(area.size.width) / natural.width,
        f32::from(area.size.height) / natural.height,
    );
    let scale = match choice {
        PictureSize::Fit => fill.min(1.),
        PictureSize::Stretch => fill,
        PictureSize::Original => 1.,
    };
    let shown = size(px(natural.width * scale), px(natural.height * scale));
    let along = |start: Pixels, length: Pixels, picture: Pixels, at: Option<Pixels>| {
        let fraction = match (picture > length, at) {
            (true, Some(at)) => (f32::from(at - start) / f32::from(length)).clamp(0., 1.),
            _ => 0.5,
        };
        start + (length - picture) * fraction
    };
    let origin = point(
        along(
            area.origin.x,
            area.size.width,
            shown.width,
            pointer.map(|at| at.x),
        ),
        along(
            area.origin.y,
            area.size.height,
            shown.height,
            pointer.map(|at| at.y),
        ),
    );
    Bounds::new(origin, shown)
}

/// The pixel of `display` under `position`, when the picture drawn at `shown` is under it.
pub fn remote_point(
    position: Point<Pixels>,
    shown: Bounds<Pixels>,
    display: &FfiDisplay,
) -> Option<(i32, i32)> {
    if !shown.contains(&position) || display.width == 0 || display.height == 0 {
        return None;
    }
    let along = |offset: Pixels, length: Pixels, pixels: u16| -> i32 {
        let fraction = f32::from(offset) / f32::from(length);
        let pixel = (fraction * f32::from(pixels)).floor() as i32;
        pixel.clamp(0, i32::from(pixels) - 1)
    };
    Some((
        display.origin_x + along(position.x - shown.origin.x, shown.size.width, display.width),
        display.origin_y
            + along(
                position.y - shown.origin.y,
                shown.size.height,
                display.height,
            ),
    ))
}

/// Where a picture pixel `(x, y)` is drawn, and how many points one picture pixel takes.
pub fn local_point(
    (x, y): (i32, i32),
    picture: Size<u32>,
    shown: Bounds<Pixels>,
) -> (Point<Pixels>, f32) {
    let scale = match picture.width {
        0 => 0.,
        width => f32::from(shown.size.width) / width as f32,
    };
    let at = point(
        shown.origin.x + px(x as f32 * scale),
        shown.origin.y + px(y as f32 * scale),
    );
    (at, scale)
}

/// Scroll of this computer's pointer turned into the other computer's precise wheel units,
/// keeping the fraction too small to send for the next scroll.
#[derive(Debug, Default)]
pub struct Wheel {
    rest: (f32, f32),
}

/// Wheel units for a point of a trackpad's scroll.
const UNITS_PER_POINT: f32 = 1.2;

impl Wheel {
    /// `(across, down)` to send, positive scrolling right and down; `None` while less than a
    /// unit has built up. `reverse` turns both directions around.
    pub fn scroll(&mut self, delta: ScrollDelta, reverse: bool) -> Option<(i32, i32)> {
        let (x, y) = match delta {
            ScrollDelta::Pixels(moved) => (
                f32::from(moved.x) * UNITS_PER_POINT,
                f32::from(moved.y) * UNITS_PER_POINT,
            ),
            ScrollDelta::Lines(lines) => {
                (lines.x * WHEEL_DETENT as f32, lines.y * WHEEL_DETENT as f32)
            }
        };
        // GPUI's delta moves the content; the wheel moves the view, the other way.
        let sign = if reverse { 1. } else { -1. };
        let limit = MAX_PRECISE_WHEEL as f32;
        self.rest.0 = (self.rest.0 + x * sign).clamp(-limit, limit);
        self.rest.1 = (self.rest.1 + y * sign).clamp(-limit, limit);
        let sent = (self.rest.0.trunc(), self.rest.1.trunc());
        self.rest.0 -= sent.0;
        self.rest.1 -= sent.1;
        (sent != (0., 0.)).then_some((sent.0 as i32, sent.1 as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(width: u16, height: u16) -> FfiDisplay {
        FfiDisplay {
            id: 1,
            origin_x: 100,
            origin_y: 50,
            width,
            height,
            rotation_deg: 0,
            scale_percent: 100,
            revision: 1,
        }
    }

    fn area(width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(10.), px(20.)), size(px(width), px(height)))
    }

    #[test]
    fn fit_shows_a_pixel_on_a_pixel_and_shrinks_only_a_picture_too_big_for_the_tab() {
        let picture = size(1920, 1080);
        let roomy = placement(picture, area(1200., 800.), 2., PictureSize::Fit, None);
        let cramped = placement(picture, area(480., 800.), 2., PictureSize::Fit, None);
        let stretched = placement(picture, area(1200., 800.), 2., PictureSize::Stretch, None);
        assert_eq!(
            [roomy, cramped, stretched].map(|shown| (
                f32::from(shown.origin.x),
                f32::from(shown.origin.y),
                f32::from(shown.size.width),
                f32::from(shown.size.height)
            )),
            [
                (130., 150., 960., 540.),
                (10., 285., 480., 270.),
                (10., 82.5, 1200., 675.),
            ]
        );
    }

    #[test]
    fn original_size_brings_in_the_edge_the_pointer_moves_toward() {
        let picture = size(1920, 1080);
        let at = |pointer: Option<(f32, f32)>| {
            let pointer = pointer.map(|(x, y)| point(px(x), px(y)));
            let shown = placement(
                picture,
                area(480., 800.),
                1.,
                PictureSize::Original,
                pointer,
            );
            (
                f32::from(shown.origin.x),
                f32::from(shown.origin.y),
                f32::from(shown.size.width),
            )
        };
        assert_eq!(
            [
                at(None),
                at(Some((10., 20.))),
                at(Some((490., 20.))),
                at(Some((250., 500.)))
            ],
            [
                (-710., -120., 1920.),
                (10., 20., 1920.),
                (-1430., 20., 1920.),
                (-710., -148., 1920.),
            ]
        );
    }

    #[test]
    fn a_point_maps_to_the_display_pixel_under_it_and_outside_the_picture_to_nothing() {
        let shown = Bounds::new(point(px(0.), px(0.)), size(px(960.), px(540.)));
        let display = display(1920, 1080);
        let at = |x: f32, y: f32| remote_point(point(px(x), px(y)), shown, &display);
        assert_eq!(
            [
                at(0., 0.),
                at(480., 270.),
                at(959.99, 539.99),
                at(961., 10.)
            ],
            [Some((100, 50)), Some((1060, 590)), Some((2019, 1129)), None]
        );
    }

    #[test]
    fn scrolling_carries_what_is_too_small_to_send_and_reverse_turns_it_around() {
        let mut wheel = Wheel::default();
        let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.), px(y)));
        let line = ScrollDelta::Lines(point(0., 1.));
        let sent = [
            wheel.scroll(pixels(-0.5), false),
            wheel.scroll(pixels(-0.5), false),
            Wheel::default().scroll(line, false),
            Wheel::default().scroll(line, true),
        ];
        assert_eq!(sent, [None, Some((0, 1)), Some((0, -120)), Some((0, 120))]);
    }
}
