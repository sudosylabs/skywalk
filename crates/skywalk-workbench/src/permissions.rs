// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What this computer's system lets Skywalk do: Screen Recording, Accessibility, the camera and
//! the microphone, on macOS. Windows and Linux ask for none of them.
//!
//! [`Permissions`] is one entity for the whole application ([`Permissions::global`]). It reads
//! the statuses every [`CHECK_EVERY`], since the person changes them in the system's settings,
//! not here, and the system says nothing when they do. Each change is told to the engine, so a
//! paired computer hears why a service is unavailable; once Accessibility is allowed, the
//! engine starts taking remote input.
//!
//! [`Permissions::ask`] is the person's choice to allow one: the system's own question where it
//! still asks, otherwise its settings, open at the permission. Nothing here asks on its own.

use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use skywalk_app::{OsPermission, OsPermissionStatus, os_permission_status, request_os_permission};

use crate::engine::Engine;

/// How often the statuses are read again.
const CHECK_EVERY: Duration = Duration::from_secs(2);

type Statuses = Vec<(OsPermission, OsPermissionStatus)>;

enum Registration {
    Retry,
    Reported,
    InputEnabled,
}

pub struct Permissions {
    statuses: Statuses,
    /// Whether the engine has been told the statuses shown.
    reported: bool,
    /// Whether the engine installed the input adapter.
    input_enabled: bool,
    reporting: Option<Task<()>>,
    _watch: Option<Task<()>>,
    _engine: Option<Subscription>,
}

struct GlobalPermissions(Entity<Permissions>);

impl Global for GlobalPermissions {}

impl Permissions {
    /// Reads the statuses now and every [`CHECK_EVERY`], and tells the engine of them.
    /// [`Engine`]'s global must be set.
    pub fn watch(cx: &mut Context<Self>) -> Self {
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                let statuses = cx.background_spawn(async { read() }).await;
                if this
                    .update(cx, |permissions, cx| permissions.show(statuses, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let engine = cx.observe(&Engine::global(cx), |permissions, _, cx| {
            permissions.report(cx)
        });
        Self {
            statuses: read(),
            reported: false,
            input_enabled: false,
            reporting: None,
            _watch: Some(watch),
            _engine: Some(engine),
        }
    }

    /// Fixed statuses, read from nothing, for reviewing the window and for tests.
    pub fn fixed(statuses: Statuses) -> Self {
        Self {
            statuses,
            reported: true,
            input_enabled: false,
            reporting: None,
            _watch: None,
            _engine: None,
        }
    }

    /// The design canvas's computer: the screen allowed, the rest not yet.
    pub fn sample() -> Self {
        Self::fixed(
            OsPermission::asked_here()
                .iter()
                .map(|&permission| {
                    let status = match permission {
                        OsPermission::ScreenRecording => OsPermissionStatus::Allowed,
                        OsPermission::Accessibility => OsPermissionStatus::NotAllowed,
                        OsPermission::Camera | OsPermission::Microphone => {
                            OsPermissionStatus::NotRequested
                        }
                    };
                    (permission, status)
                })
                .collect(),
        )
    }

    pub fn set_global(permissions: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalPermissions(permissions));
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalPermissions>().0.clone()
    }

    /// What the system says of `permission`; `None` for one it does not ask for.
    pub fn status(&self, permission: OsPermission) -> Option<OsPermissionStatus> {
        self.statuses
            .iter()
            .find(|(asked, _)| *asked == permission)
            .map(|(_, status)| *status)
    }

    /// Whether the system lets Skywalk use what `permission` covers. One it does not ask
    /// for is allowed.
    pub fn allows(&self, permission: OsPermission) -> bool {
        self.status(permission)
            .is_none_or(|status| status == OsPermissionStatus::Allowed)
    }

    /// Asks the system for `permission` if it has never been asked; otherwise does nothing.
    pub fn ask_if_unasked(&self, permission: OsPermission) {
        if self.status(permission) == Some(OsPermissionStatus::NotRequested) {
            request_os_permission(permission);
        }
    }

    /// The person chose to allow `permission`: asks the system where it still asks, and
    /// otherwise opens its settings at the permission.
    pub fn ask(&mut self, permission: OsPermission, cx: &mut Context<Self>) {
        match self.status(permission) {
            Some(OsPermissionStatus::NotRequested) => request_os_permission(permission),
            Some(OsPermissionStatus::NotAllowed) => {
                // The screen and Accessibility list only an app that asked; asking again
                // shows no second question once the system has had its answer.
                if matches!(
                    permission,
                    OsPermission::ScreenRecording | OsPermission::Accessibility
                ) {
                    request_os_permission(permission);
                }
                if let Some(url) = settings_url(permission) {
                    cx.open_url(url);
                }
            }
            Some(OsPermissionStatus::Allowed) | None => {}
        }
    }

    fn show(&mut self, statuses: Statuses, cx: &mut Context<Self>) {
        if statuses != self.statuses {
            self.statuses = statuses;
            self.reported = false;
            cx.notify();
        }
        // A busy adapter can become available without any OS status change.
        self.report(cx);
    }

    /// Keep a single update in flight so an earlier answer cannot overwrite a
    /// later permission change. A failed operation waits for the next check.
    fn report(&mut self, cx: &mut Context<Self>) {
        if self.reported || self.reporting.is_some() {
            return;
        }
        let Some(core) = Engine::global(cx).read(cx).core() else {
            return;
        };
        // On Linux the screen host alone installs the input adapter from the
        // portal grant. Registering X11 here would bypass that choice.
        let enable_input = !cfg!(target_os = "linux")
            && !self.input_enabled
            && self.allows(OsPermission::Accessibility);
        let statuses = self.statuses.clone();
        self.reporting = Some(cx.spawn(async move |this, cx| {
            let (statuses, registration) = cx.background_spawn(async move {
                let registration = if let Err(error) = core.report_os_permissions(&statuses) {
                    tracing::warn!(target: "skywalk::workbench", %error, "the engine was not told this computer's permissions");
                    Registration::Retry
                } else if !enable_input {
                    Registration::Reported
                } else if let Err(error) = core.enable_native_input_without_prompt() {
                    tracing::warn!(target: "skywalk::workbench", %error, "remote input could not be started");
                    Registration::Retry
                } else {
                    Registration::InputEnabled
                };
                (statuses, registration)
            }).await;
            this.update(cx, |permissions, cx| {
                permissions.reporting = None;
                if permissions.registered(&statuses, registration) {
                    permissions.report(cx);
                }
            }).ok();
        }));
    }

    /// A newer decision needs immediate reporting. A failed operation
    /// on the current statuses waits for the next permission check.
    fn registered(&mut self, statuses: &Statuses, registration: Registration) -> bool {
        let changed = self.statuses != *statuses;
        self.input_enabled |= matches!(registration, Registration::InputEnabled);
        self.reported = !changed && !matches!(registration, Registration::Retry);
        changed
    }
}

/// The statuses now. Shows nothing to the person.
fn read() -> Statuses {
    OsPermission::asked_here()
        .iter()
        .map(|&permission| (permission, os_permission_status(permission)))
        .collect()
}

/// Where the system's settings show `permission`.
fn settings_url(permission: OsPermission) -> Option<&'static str> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    Some(match permission {
        OsPermission::ScreenRecording => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        OsPermission::Accessibility => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
        OsPermission::Camera => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"
        }
        OsPermission::Microphone => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
    })
}

/// What the system must allow for sharing turned on by `update`: the screen to be seen,
/// Accessibility to be controlled, the camera to be shown.
pub fn needed_for(update: &skywalk_app::domain::SharingPolicyUpdate) -> Vec<OsPermission> {
    [
        (update.view, OsPermission::ScreenRecording),
        (update.control, OsPermission::Accessibility),
        (update.camera, OsPermission::Camera),
    ]
    .into_iter()
    .filter(|(on, _)| *on == Some(true))
    .map(|(_, permission)| permission)
    .collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_sharing_on_asks_for_what_it_needs_and_off_asks_nothing() {
        let update = |view, control, camera| skywalk_app::domain::SharingPolicyUpdate {
            view,
            control,
            camera,
            ..Default::default()
        };
        assert_eq!(
            needed_for(&update(Some(true), Some(true), None)),
            [OsPermission::ScreenRecording, OsPermission::Accessibility]
        );
        assert_eq!(
            needed_for(&update(None, None, Some(true))),
            [OsPermission::Camera]
        );
        assert!(needed_for(&update(Some(false), Some(false), Some(false))).is_empty());
    }

    #[test]
    fn a_busy_input_adapter_is_retried_without_a_permission_change() {
        let allowed = vec![(OsPermission::Accessibility, OsPermissionStatus::Allowed)];
        let mut permissions = Permissions::fixed(allowed.clone());
        assert!(!permissions.registered(&allowed, Registration::Retry));
        assert!(!permissions.input_enabled);
        assert!(!permissions.reported);
        assert!(!permissions.registered(&allowed, Registration::InputEnabled));
        assert!(permissions.input_enabled);
        assert!(permissions.reported);

        permissions.statuses[0].1 = OsPermissionStatus::NotAllowed;
        assert!(permissions.registered(&allowed, Registration::InputEnabled));
        assert!(
            !permissions.reported,
            "a late success must not hide a revocation"
        );
    }

    #[test]
    fn a_permission_the_system_does_not_ask_for_is_allowed() {
        let permissions = Permissions::fixed(vec![
            (OsPermission::ScreenRecording, OsPermissionStatus::Allowed),
            (OsPermission::Accessibility, OsPermissionStatus::NotAllowed),
            (OsPermission::Camera, OsPermissionStatus::NotRequested),
        ]);
        let allowed = [
            OsPermission::ScreenRecording,
            OsPermission::Accessibility,
            OsPermission::Camera,
            OsPermission::Microphone,
        ]
        .map(|permission| permissions.allows(permission));
        assert_eq!(allowed, [true, false, false, true]);
    }
}
