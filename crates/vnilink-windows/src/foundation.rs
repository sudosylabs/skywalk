// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Media Foundation and Desktop Duplication can move between workers. A COM
//! initialization count belongs to a thread, so these owners hold an MTA usage
//! cookie instead. It keeps the apartment alive until the last resource drops
//! and leaves the caller's own COM initialization count alone.
// trace: records every ignored failure
use windows::Win32::Media::MediaFoundation::{
    MFShutdown, MFStartup, MFSTARTUP_NOSOCKET, MF_VERSION,
};
use windows::Win32::System::Com::{CoDecrementMTAUsage, CoIncrementMTAUsage, CO_MTA_USAGE_COOKIE};

#[derive(Debug)]
pub(crate) struct Apartment(CO_MTA_USAGE_COOKIE);

// SAFETY: CoDecrementMTAUsage explicitly accepts a cookie on another thread.
// Only Drop can consume the private cookie and it does so exactly once.
unsafe impl Send for Apartment {}
// SAFETY: a shared reference grants no access to the cookie.
unsafe impl Sync for Apartment {}

impl Apartment {
    pub(crate) fn acquire() -> windows::core::Result<Self> {
        // SAFETY: called during ordinary backend startup, outside DllMain.
        unsafe { CoIncrementMTAUsage() }.map(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: acquire obtained this cookie and no other owner can release it.
        unsafe {
            ignored_hr!(
                vnilink::trace::ENCODE,
                "COM could not release the media apartment",
                CoDecrementMTAUsage(self.0)
            );
        }
    }
}

/// Media Foundation, started for as long as this value lives. A transform
/// must be released before it, so owners declare it after their transforms.
#[derive(Debug)]
pub(crate) struct MediaFoundation {
    _apartment: Apartment,
}

impl MediaFoundation {
    pub(crate) fn start() -> windows::core::Result<Self> {
        let apartment = Apartment::acquire()?;
        // SAFETY: COM is usable on the thread, MFStartup's one precondition.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }?;
        Ok(Self {
            _apartment: apartment,
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
    };

    #[test]
    fn movable_media_owners_leave_a_workers_com_count_unchanged() {
        std::thread::spawn(|| {
            // SAFETY: every successful initialization is balanced here on this worker.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .unwrap();
            for _ in 0..3 {
                drop(MediaFoundation::start().unwrap());
            }
            let capture = Apartment::acquire().unwrap();
            std::thread::spawn(move || drop(capture)).join().unwrap();
            // SAFETY: releases this worker's one explicit MTA initialization.
            unsafe { CoUninitialize() };
            // A leaked S_FALSE from a nested initialization would still pin
            // this thread to the MTA and forbid changing apartments.
            // SAFETY: the previous COM initialization has been released.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .unwrap();
            // SAFETY: balances the successful STA initialization on this worker.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
