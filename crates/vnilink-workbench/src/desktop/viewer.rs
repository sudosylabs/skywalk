// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The decoder that turns the other computer's stream into pictures, in the sizes a view
//! draws with. The engine's [`DesktopViewer`] does the decoding, with this computer's own
//! decoder on macOS, Windows and Linux.

use std::sync::Arc;

use gpui_kit::{Size, size};
use vnilink_app::{DesktopService, DesktopViewer, FfiError, Picture, VnilinkCore};

/// The other computer's cursor, when it sends it apart from the picture.
pub struct CursorUpdate {
    /// Where its hotspot is, in picture pixels.
    pub at: (i32, i32),
    pub visible: bool,
    /// A new shape, when it changed.
    pub image: Option<CursorImage>,
}

/// A cursor shape: premultiplied BGRA rows with no padding.
pub struct CursorImage {
    pub size: Size<u32>,
    pub hotspot: (u16, u16),
    pub bgra: Vec<u8>,
}

pub struct Viewer(DesktopViewer);

impl Viewer {
    pub fn submitted(&self, frame: &Frame, at: std::time::Instant) {
        self.0.submitted(&frame.0, at);
    }
    pub fn open(core: &VnilinkCore, service: Arc<DesktopService>) -> Result<Self, FfiError> {
        core.desktop_viewer(service).map(Self)
    }

    pub fn poll(&self) -> Option<Frame> {
        self.0.poll().map(Frame)
    }

    pub fn poll_cursor(&self) -> Option<CursorUpdate> {
        self.0.poll_cursor().map(|update| CursorUpdate {
            at: (update.x, update.y),
            visible: update.visible,
            image: update.image.map(|image| CursorImage {
                size: size(u32::from(image.width), u32::from(image.height)),
                hotspot: (image.hotspot_x, image.hotspot_y),
                bgra: image.bgra,
            }),
        })
    }

    /// Whether the cursor comes apart from the picture, to be drawn over it here.
    pub fn separate_cursor(&self) -> bool {
        self.0.separate_cursor()
    }

    pub fn error(&self) -> Option<String> {
        self.0.error()
    }

    /// Stops decoding; waits for the decoder's thread, so not on the main thread.
    pub fn stop(&self) {
        self.0.stop();
    }
}

/// One decoded picture, of a desktop or a camera.
#[derive(Clone)]
pub struct Frame(Arc<Picture>);

impl Frame {
    #[cfg(any(windows, target_os = "macos"))]
    pub fn video_surface(&self) -> Option<vnilink_app::VideoSurface> {
        self.0.video_surface()
    }

    pub fn record_upload(&self) {
        self.0.record_upload();
    }
    pub fn record_submission(&self, at: std::time::Instant) {
        self.0.record_submission(at);
    }

    pub(crate) fn new(picture: Arc<Picture>) -> Self {
        Self(picture)
    }

    pub fn size(&self) -> Size<u32> {
        let (width, height) = self.0.size();
        size(u32::from(width), u32::from(height))
    }

    pub fn stride(&self) -> usize {
        self.0.stride()
    }

    pub fn pixels(&self) -> &[u8] {
        self.0.pixels()
    }

    /// The display it shows, and which version of the displays' layout it belongs to.
    pub fn display(&self) -> (u64, u64) {
        (self.0.display_id(), self.0.revision())
    }
}
