// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The privacy permissions macOS asks its person for before Skywalk may share this computer,
//! and the main display a host serves.
//!
//! [`permission_status`] only reads: it never shows a dialog. [`request_permission`] shows
//! the system's own question where macOS still asks one, and lists Skywalk in System Settings
//! where it does not; call it only for a person who chose to allow something. Neither waits
//! for an answer: read the status again to learn it.

use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureDevice, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo,
};
use std::ffi::c_void;

type Ref = *const c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
    fn CGDisplayModeGetWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetHeight(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: Ref) -> usize;
    fn CGDisplayModeRelease(mode: Ref);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> bool;
    static kAXTrustedCheckOptionPrompt: Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryCreate(
        allocator: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> Ref;
    fn CFRelease(value: Ref);
    static kCFBooleanTrue: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}

/// A permission macOS keeps in Privacy & Security.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MacPermission {
    /// Paired computers see this screen, and hear its sound.
    ScreenRecording,
    /// Paired computers move the pointer and type here.
    Accessibility,
    Camera,
    Microphone,
}

/// What macOS says of a permission now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacPermissionStatus {
    Allowed,
    /// Refused, restricted by a profile, or not yet given in System Settings.
    NotAllowed,
    /// macOS has not asked yet; [`request_permission`] asks.
    NotRequested,
}

/// What macOS says of `permission` now. Shows nothing to the person.
pub fn permission_status(permission: MacPermission) -> MacPermissionStatus {
    let allowed = |allowed| {
        if allowed {
            MacPermissionStatus::Allowed
        } else {
            MacPermissionStatus::NotAllowed
        }
    };
    match permission {
        // SAFETY: takes no pointer, shows no dialog and only reads this process's state.
        MacPermission::ScreenRecording => allowed(unsafe { CGPreflightScreenCaptureAccess() }),
        // SAFETY: as above.
        MacPermission::Accessibility => allowed(unsafe { AXIsProcessTrusted() }),
        MacPermission::Camera => device_status(media_type(permission)),
        MacPermission::Microphone => device_status(media_type(permission)),
    }
}

/// Asks macOS for `permission`: its own dialog where it still asks, otherwise it only lists
/// Skywalk under the permission in System Settings. Returns before the person answers.
pub fn request_permission(permission: MacPermission) {
    match permission {
        MacPermission::ScreenRecording => {
            // SAFETY: takes no pointer; macOS shows its dialog once and lists the app.
            let _allowed_already = unsafe { CGRequestScreenCaptureAccess() };
        }
        MacPermission::Accessibility => {
            // SAFETY: the key, value and callbacks are CoreFoundation constants; the created
            // dictionary is checked for null and released once, after the call that reads it.
            unsafe {
                let keys = [kAXTrustedCheckOptionPrompt];
                let values = [kCFBooleanTrue];
                let options = CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    values.as_ptr(),
                    1,
                    &raw const kCFTypeDictionaryKeyCallBacks,
                    &raw const kCFTypeDictionaryValueCallBacks,
                );
                if options.is_null() {
                    tracing::warn!(target: skywalk::trace::HOSTING, "the Accessibility question could not be asked");
                    return;
                }
                let _trusted_already = AXIsProcessTrustedWithOptions(options);
                CFRelease(options);
            }
        }
        MacPermission::Camera | MacPermission::Microphone => {
            let Some(kind) = media_type(permission) else {
                return;
            };
            let answered = block2::RcBlock::new(|_allowed: objc2::runtime::Bool| {});
            // SAFETY: `kind` is an AVFoundation media-type constant and the block is a valid,
            // retained completion handler that touches nothing.
            unsafe {
                AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &answered)
            };
        }
    }
}

fn media_type(permission: MacPermission) -> Option<&'static AVMediaType> {
    // SAFETY: reads AVFoundation's media-type constants, which live for the process.
    unsafe {
        match permission {
            MacPermission::Camera => AVMediaTypeVideo,
            MacPermission::Microphone => AVMediaTypeAudio,
            MacPermission::ScreenRecording | MacPermission::Accessibility => None,
        }
    }
}

fn device_status(kind: Option<&'static AVMediaType>) -> MacPermissionStatus {
    let Some(kind) = kind else {
        return MacPermissionStatus::NotAllowed;
    };
    // SAFETY: reads the authorization status for a media-type constant; no prompt is raised.
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) };
    match status {
        AVAuthorizationStatus::Authorized => MacPermissionStatus::Allowed,
        AVAuthorizationStatus::NotDetermined => MacPermissionStatus::NotRequested,
        _ => MacPermissionStatus::NotAllowed,
    }
}

/// The main display as a host serves it: its id, its size in points, which input uses, and
/// in pixels, which capture uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MainDisplay {
    pub id: u32,
    pub width: u16,
    pub height: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

/// The main display now; `None` while there is none, as with the lid closed and no other
/// display, or when its size is out of range. Needs no permission.
pub fn main_display() -> Option<MainDisplay> {
    // SAFETY: the main display id takes no pointer; the display mode is checked for null, read
    // and released once.
    unsafe {
        let id = CGMainDisplayID();
        if id == 0 {
            return None;
        }
        let mode = CGDisplayCopyDisplayMode(id);
        if mode.is_null() {
            return None;
        }
        let (width, height) = (CGDisplayModeGetWidth(mode), CGDisplayModeGetHeight(mode));
        let pixels = (
            CGDisplayModeGetPixelWidth(mode),
            CGDisplayModeGetPixelHeight(mode),
        );
        CGDisplayModeRelease(mode);
        Some(MainDisplay {
            id,
            width: u16::try_from(width).ok()?,
            height: u16::try_from(height).ok()?,
            pixel_width: u16::try_from(pixels.0).ok()?,
            pixel_height: u16::try_from(pixels.1).ok()?,
        })
    }
}
