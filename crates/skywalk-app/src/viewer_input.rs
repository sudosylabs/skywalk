// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What a remote picture's window needs from this computer's own input: the
//! physical key behind the event being handled, and hiding the pointer while
//! the remote pointer stands in for it.

/// The HID usage of the physical key behind the key event the main thread is
/// handling now. `None` off the main thread, outside a key event, or where
/// this platform's windowing layer doesn't say which key it was.
pub fn pressed_key_usage() -> Option<u16> {
    #[cfg(target_os = "macos")]
    {
        skywalk_macos::current_key_code().and_then(skywalk::usage_for_native_key)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Hides this computer's pointer, or shows it again. Calls that don't change
/// whether it is hidden do nothing; only the main thread can change it.
pub fn hide_pointer(hidden: bool) {
    #[cfg(target_os = "macos")]
    skywalk_macos::set_pointer_hidden(hidden);
    #[cfg(not(target_os = "macos"))]
    let _ = hidden;
}
