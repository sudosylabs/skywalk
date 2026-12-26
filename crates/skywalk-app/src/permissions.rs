// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The permissions this computer's system asks its person for before Skywalk may share it.
//!
//! Only macOS asks; on Windows and Linux [`OsPermission::asked_here`] is empty. Statuses are
//! read live and never saved. [`SkywalkCore::report_os_permissions`] tells the engine which
//! services the system lets it offer, so a paired computer is told why one is unavailable
//! instead of finding it broken.

use crate::{FfiCapability, FfiError, SkywalkCore};

/// A permission the system keeps for Skywalk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OsPermission {
    /// Paired computers see this screen.
    ScreenRecording,
    /// Paired computers move the pointer and type here.
    Accessibility,
    Camera,
    Microphone,
}

/// What the system says of a permission now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsPermissionStatus {
    Allowed,
    /// Refused, or not yet given in the system's settings.
    NotAllowed,
    /// The system has not asked its person yet; [`request_os_permission`] asks.
    NotRequested,
}

impl OsPermission {
    /// The permissions this system asks for, in the order its settings list them.
    pub fn asked_here() -> &'static [Self] {
        if cfg!(target_os = "macos") {
            &[
                Self::ScreenRecording,
                Self::Accessibility,
                Self::Camera,
                Self::Microphone,
            ]
        } else {
            &[]
        }
    }

    /// The engine capability the permission lets it offer.
    fn capability(self) -> FfiCapability {
        match self {
            Self::ScreenRecording => FfiCapability::DesktopView,
            Self::Accessibility => FfiCapability::DesktopControl,
            Self::Camera => FfiCapability::Camera,
            Self::Microphone => FfiCapability::Microphone,
        }
    }
}

/// What the system says of `permission` now. Shows nothing to the person; a permission this
/// system does not ask for is allowed.
pub fn os_permission_status(permission: OsPermission) -> OsPermissionStatus {
    #[cfg(target_os = "macos")]
    {
        match skywalk_macos::permission_status(mac(permission)) {
            skywalk_macos::MacPermissionStatus::Allowed => OsPermissionStatus::Allowed,
            skywalk_macos::MacPermissionStatus::NotAllowed => OsPermissionStatus::NotAllowed,
            skywalk_macos::MacPermissionStatus::NotRequested => OsPermissionStatus::NotRequested,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = permission;
        OsPermissionStatus::Allowed
    }
}

/// Asks the system for `permission` on behalf of a person who chose to allow it: the system's
/// own question where it still asks one, otherwise Skywalk is listed in its settings. Returns
/// before the person answers.
pub fn request_os_permission(permission: OsPermission) {
    #[cfg(target_os = "macos")]
    skywalk_macos::request_permission(mac(permission));
    #[cfg(not(target_os = "macos"))]
    let _ = permission;
}

#[cfg(target_os = "macos")]
fn mac(permission: OsPermission) -> skywalk_macos::MacPermission {
    match permission {
        OsPermission::ScreenRecording => skywalk_macos::MacPermission::ScreenRecording,
        OsPermission::Accessibility => skywalk_macos::MacPermission::Accessibility,
        OsPermission::Camera => skywalk_macos::MacPermission::Camera,
        OsPermission::Microphone => skywalk_macos::MacPermission::Microphone,
    }
}

impl SkywalkCore {
    /// Tells the engine which of its services the system allows, from `statuses`.
    pub fn report_os_permissions(
        &self,
        statuses: &[(OsPermission, OsPermissionStatus)],
    ) -> Result<(), FfiError> {
        for (permission, status) in statuses {
            self.report_os_permission(
                permission.capability(),
                *status != OsPermissionStatus::Allowed,
            )?;
        }
        Ok(())
    }
}
