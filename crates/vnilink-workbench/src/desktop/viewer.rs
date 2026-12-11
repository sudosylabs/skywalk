// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The decoder that turns the other computer's stream into pictures. Only macOS has one in
//! the workbench yet; elsewhere [`Viewer`] can't be made, and the tab says so before it
//! connects.

use std::sync::Arc;

use gpui_kit::Size;
use vnilink_app::{DesktopService, FfiError, VnilinkCore};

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

#[cfg(target_os = "macos")]
mod platform {
    use gpui_kit::size;
    use vnilink_app::{MacFrame, MacViewer};

    use super::*;

    pub struct Viewer(MacViewer);

    impl Viewer {
        pub fn open(core: &VnilinkCore, service: Arc<DesktopService>) -> Result<Self, FfiError> {
            core.mac_desktop_viewer(service).map(Self)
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

    /// One decoded picture.
    #[derive(Clone)]
    pub struct Frame(Arc<MacFrame>);

    impl Frame {
        pub(crate) fn new(frame: Arc<MacFrame>) -> Self {
            Self(frame)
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
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    #[derive(Clone)]
    enum Never {}

    pub struct Viewer(Never);

    impl Viewer {
        pub fn open(_: &VnilinkCore, _: Arc<DesktopService>) -> Result<Self, FfiError> {
            Err(FfiError::Unsupported {
                message: "this computer can't show a remote desktop yet".into(),
            })
        }

        pub fn poll(&self) -> Option<Frame> {
            match self.0 {}
        }

        pub fn poll_cursor(&self) -> Option<CursorUpdate> {
            match self.0 {}
        }

        pub fn separate_cursor(&self) -> bool {
            match self.0 {}
        }

        pub fn error(&self) -> Option<String> {
            match self.0 {}
        }

        pub fn stop(&self) {
            match self.0 {}
        }
    }

    #[derive(Clone)]
    pub struct Frame(Never);

    impl Frame {
        pub fn size(&self) -> Size<u32> {
            match self.0 {}
        }

        pub fn stride(&self) -> usize {
            match self.0 {}
        }

        pub fn pixels(&self) -> &[u8] {
            match self.0 {}
        }

        pub fn display(&self) -> (u64, u64) {
            match self.0 {}
        }
    }
}

pub use platform::{Frame, Viewer};
