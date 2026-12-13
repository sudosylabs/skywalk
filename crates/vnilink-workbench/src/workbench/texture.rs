// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A picture held on the GPU, for the tabs that show another computer's pictures.

use gpui_kit::{Bounds, DevicePixels, DynamicTexture, Point, Size, Window};
use std::time::{Duration, Instant};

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
