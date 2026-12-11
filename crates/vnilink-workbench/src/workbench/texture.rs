// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A picture held on the GPU, for the tabs that show another computer's pictures.

use gpui_kit::{Bounds, DevicePixels, DynamicTexture, Point, Size, Window};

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
    ) -> bool {
        if let Some(texture) = shown.as_ref().filter(|texture| texture.size == size) {
            let whole = Bounds::new(Point::default(), device_size(size));
            if let Err(error) =
                window.update_dynamic_texture(texture.texture, whole, pixels, stride)
            {
                tracing::debug!(%error, "a picture was skipped");
            }
            return false;
        }
        *shown = None;
        *shown = Self::new(size, pixels, stride, window);
        true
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
