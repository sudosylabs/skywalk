// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What a window showing another computer needs from AppKit beyond its toolkit: the physical
//! key of the event being handled, and hiding this computer's pointer while the other
//! computer's is drawn in its place.
//!
//! Both run on the main thread, where AppKit delivers events; called elsewhere they do nothing.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSCursor, NSEventType};

/// The macOS virtual key code of the key event AppKit is delivering now: a key going down or
/// up, or a modifier changing. `None` outside a key event and off the main thread.
pub fn current_key_code() -> Option<u16> {
    let main = MainThreadMarker::new()?;
    let event = NSApplication::sharedApplication(main).currentEvent()?;
    match event.r#type() {
        NSEventType::KeyDown | NSEventType::KeyUp | NSEventType::FlagsChanged => {
            Some(event.keyCode())
        }
        _ => None,
    }
}

/// Whether this module hid the pointer; AppKit counts hides, so each one is undone once.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// Hides this computer's pointer, or shows it again. Hiding twice hides once.
pub fn set_pointer_hidden(hidden: bool) {
    if MainThreadMarker::new().is_none() || HIDDEN.swap(hidden, Ordering::AcqRel) == hidden {
        return;
    }
    if hidden {
        NSCursor::hide();
    } else {
        NSCursor::unhide();
    }
}
