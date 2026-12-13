// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A picture held on the GPU, for the tabs that show another computer's pictures.

use gpui_kit::{Bounds, DevicePixels, DynamicTexture, Point, Size, Window};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A successful upload only prepares a frame. The canvas acknowledges
/// submission once, and the next poll retires it before replacing the texture.
/// Submission is observable in GPUI. Physical scanout remains unknown.
#[derive(Clone, Copy, Default)]
enum Paint {
    #[default]
    Idle,
    Waiting,
    Submitted(Instant),
    Rejected,
}

#[derive(Clone, Default)]
pub struct Receipt(Rc<Cell<Paint>>);

impl Receipt {
    pub fn finish(&self, accepted: bool) {
        if matches!(self.0.get(), Paint::Waiting) {
            self.0.set(if accepted {
                Paint::Submitted(Instant::now())
            } else {
                Paint::Rejected
            });
        }
    }
}

pub struct Presentation<T> {
    frame: Option<T>,
    pub receipt: Receipt,
    pub pending: Pending<T>,
}

impl<T> Default for Presentation<T> {
    fn default() -> Self {
        Self {
            frame: None,
            receipt: Receipt::default(),
            pending: Pending::default(),
        }
    }
}

impl<T> Presentation<T> {
    pub fn prepare(&mut self, frame: T) {
        debug_assert!(self.frame.is_none());
        self.frame = Some(frame);
        self.receipt.0.set(Paint::Waiting);
    }

    /// Keep a failed final frame for a bounded retry. Never advance the
    /// displayed state from a texture update alone.
    pub fn poll(&mut self, now: Instant, submitted: impl FnOnce(T, Instant)) -> bool {
        match self.receipt.0.get() {
            Paint::Waiting => return false,
            Paint::Idle => return true,
            Paint::Submitted(at) => {
                self.pending = Pending::default();
                submitted(self.frame.take().expect("prepared picture"), at);
            }
            Paint::Rejected => {
                self.pending
                    .retry(self.frame.take().expect("prepared picture"), now);
            }
        }
        self.receipt.0.set(Paint::Idle);
        true
    }

    pub fn accepted(&self) -> Option<&T> {
        self.frame
            .as_ref()
            .filter(|_| matches!(self.receipt.0.get(), Paint::Submitted(_)))
    }
}

/// Keep the last failed upload until another picture supersedes it. The
/// decoder owns the latest frame while the canvas is waiting for paint.
pub struct Pending<T> {
    failed: Option<(T, Instant)>,
    delay: Duration,
}

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self {
            failed: None,
            delay: Duration::ZERO,
        }
    }
}

impl<T> Pending<T> {
    pub fn next(&mut self, now: Instant, poll: impl FnOnce() -> Option<T>) -> Option<T> {
        if self.failed.as_ref().is_some_and(|(_, retry)| now < *retry) {
            return None;
        }
        let retry = self.failed.take();
        poll().or_else(|| retry.map(|(frame, _)| frame))
    }

    pub fn replace(&mut self, frame: T) {
        self.failed = Some((frame, Instant::now()));
        self.delay = Duration::ZERO;
    }

    pub fn retry(&mut self, frame: T, now: Instant) {
        self.delay = (self.delay * 2).clamp(Duration::from_millis(32), Duration::from_secs(1));
        self.failed = Some((frame, now + self.delay));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Upload {
    Replaced,
    Updated,
    Failed,
}

/// A GPU texture holding a BGRA picture, released with it.
pub struct Texture {
    pub texture: DynamicTexture,
    pub size: Size<u32>,
}

impl Texture {
    /// Holds `pixels`, a BGRA picture `size` big with `stride` bytes from one row to the next;
    /// `None`, logged, when the GPU won't take it.
    pub fn new(size: Size<u32>, pixels: &[u8], stride: u32, window: &mut Window) -> Option<Self> {
        match window.create_dynamic_texture(device_size(size), pixels, stride) {
            Ok(texture) => Some(Self { texture, size }),
            Err(error) => {
                tracing::warn!(%error, "the picture could not be drawn");
                None
            }
        }
    }

    /// Puts a picture into `shown`: over the one there when they are the same size, else in
    /// a new texture. Says whether the texture is new, which needs the view drawn again.
    pub fn show(
        shown: &mut Option<Self>,
        size: Size<u32>,
        pixels: &[u8],
        stride: u32,
        window: &mut Window,
    ) -> Upload {
        if let Some(texture) = shown.as_ref().filter(|texture| texture.size == size) {
            let whole = Bounds::new(Point::default(), device_size(size));
            if let Err(error) =
                window.update_dynamic_texture(texture.texture, whole, pixels, stride)
            {
                tracing::debug!(%error, "a picture was skipped");
                return Upload::Failed;
            }
            return Upload::Updated;
        }
        let Some(next) = Self::new(size, pixels, stride, window) else {
            return Upload::Failed;
        };
        *shown = Some(next);
        Upload::Replaced
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        self.texture.remove();
    }
}

fn device_size(size: Size<u32>) -> Size<DevicePixels> {
    Size {
        width: DevicePixels(size.width as i32),
        height: DevicePixels(size.height as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_successful_draw_acknowledges_a_prepared_frame() {
        let now = Instant::now();
        let mut p = Presentation::default();
        p.prepare(7);
        let unexpected = |_, _| panic!("unsubmitted frame");
        assert!(!p.poll(now, unexpected));
        p.receipt.finish(false);
        assert!(p.poll(now, unexpected));
        let retry = p
            .pending
            .next(now + Duration::from_secs(2), || None)
            .unwrap();
        p.prepare(retry);
        p.receipt.finish(true);
        p.receipt.finish(false);
        assert_eq!(p.accepted(), Some(&7));
        assert!(p.poll(now, |frame, _| assert_eq!(frame, 7)));
        assert!(p.poll(now, unexpected));
        let retired = p.receipt.clone();
        p = Presentation::default();
        p.prepare(8);
        retired.finish(true);
        assert!(!p.poll(now, unexpected));
    }

    #[test]
    fn upload_backoff_preserves_final_frame_but_prefers_fresher_work() {
        let now = Instant::now();
        let mut pending = Pending::default();
        pending.retry(1, now);
        assert_eq!(pending.next(now, || panic!("too early")), None);
        let later = now + Duration::from_secs(1);
        assert_eq!(pending.next(later, || None), Some(1));
        pending.retry(1, later);
        assert_eq!(
            pending.next(later + Duration::from_secs(1), || Some(2)),
            Some(2)
        );
        assert_eq!(pending.next(later, || None), None);
    }
}
