// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! One balanced Media Foundation startup. `MFStartup` counts its callers and
//! `MFShutdown` must answer each, or every encoder and decoder opened leaves
//! the platform one reference higher for the life of the process.
//!
//! Media Foundation needs COM on the thread that starts it. A thread of the
//! app's own, such as a viewer's decoder, may have none, so starting joins the
//! multithreaded apartment first, as capture does; a thread already in an
//! apartment keeps it.
// trace: records every ignored failure
use windows::Win32::Media::MediaFoundation::{
    MFShutdown, MFStartup, MFSTARTUP_NOSOCKET, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// Media Foundation, started for as long as this value lives. A transform
/// must be released before it, so owners declare it after their transforms.
#[derive(Debug)]
pub(crate) struct MediaFoundation(());

impl MediaFoundation {
    pub(crate) fn start() -> windows::core::Result<Self> {
        // SAFETY: joining an apartment has no preconditions; the thread stays in it.
        unsafe {
            ignored_hr!(
                vnilink::trace::ENCODE,
                "a thread with COM already set up keeps it",
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()
            );
        }
        // SAFETY: COM is usable on the thread, MFStartup's one precondition.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }?;
        Ok(Self(()))
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: balances the MFStartup that made this value.
        unsafe {
            ignored_hr!(
                vnilink::trace::ENCODE,
                "Media Foundation that cannot shut down ends with the process",
                MFShutdown()
            );
        }
    }
}
