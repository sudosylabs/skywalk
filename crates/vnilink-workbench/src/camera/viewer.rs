// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The decoder that turns another computer's camera into pictures. As for a desktop, only
//! macOS has one in the workbench yet; elsewhere the tab says so before it connects.

use std::sync::Arc;

use vnilink_app::{CameraService, FfiError, VnilinkCore};

use crate::desktop::Frame;

#[cfg(target_os = "macos")]
mod platform {
    use vnilink_app::MacCameraViewer;

    use super::*;

    /// Whether this computer can show another computer's camera.
    pub const AVAILABLE: bool = true;

    pub struct CameraViewer(MacCameraViewer);

    impl CameraViewer {
        pub fn open(core: &VnilinkCore, camera: Arc<CameraService>) -> Result<Self, FfiError> {
            core.mac_camera_viewer(camera).map(Self)
        }

        /// The newest picture, once.
        pub fn poll(&self) -> Option<Frame> {
            self.0.poll().map(Frame::new)
        }

        /// Why decoding stopped, if it did.
        pub fn error(&self) -> Option<String> {
            self.0.error()
        }

        /// Stops decoding; waits for the decoder's thread, so not on the main thread.
        pub fn stop(&self) {
            self.0.stop();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    pub const AVAILABLE: bool = false;

    enum Never {}

    pub struct CameraViewer(Never);

    impl CameraViewer {
        pub fn open(_: &VnilinkCore, _: Arc<CameraService>) -> Result<Self, FfiError> {
            Err(FfiError::Unsupported {
                message: "this computer can't show a camera yet".into(),
            })
        }

        pub fn poll(&self) -> Option<Frame> {
            match self.0 {}
        }

        pub fn error(&self) -> Option<String> {
            match self.0 {}
        }

        pub fn stop(&self) {
            match self.0 {}
        }
    }
}

pub use platform::{AVAILABLE, CameraViewer};
