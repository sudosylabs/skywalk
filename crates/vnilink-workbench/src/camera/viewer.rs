// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The decoder that turns another computer's camera into pictures, as a desktop's are.

use std::sync::Arc;

use vnilink_app::{CameraService, FfiError, VnilinkCore};

use crate::desktop::Frame;

pub struct CameraViewer(vnilink_app::CameraViewer);

impl CameraViewer {
    pub fn open(core: &VnilinkCore, camera: Arc<CameraService>) -> Result<Self, FfiError> {
        core.camera_viewer(camera).map(Self)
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
