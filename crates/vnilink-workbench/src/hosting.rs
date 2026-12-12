// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Keeps this computer's screen hosted, so paired computers can view and control it.
//!
//! [`Hosting`] hosts the screen while the installation is open, screen sharing is on and the
//! system allows it. What it hosts is each system's own:
//!
//! - macOS: the main display, while Screen Recording is allowed. The display is read every
//!   [`CHECK_EVERY`]: when the main display changes, or its size does, the host is replaced.
//! - Windows: the primary screen, through Desktop Duplication; the host follows its size.
//! - Linux: the screen someone at this computer chooses in the desktop portal's dialog. The
//!   portal's consent is kept in the installation, so the dialog appears once; a declined or
//!   ended consent is asked again only when screen sharing is turned on again.
//!
//! A host idles until a viewer connects, and captures only while someone watches; whether a
//! paired computer may watch is still the engine's decision, from its sharing policy and that
//! computer's grants. A host that fails to start is tried again after a wait that doubles
//! each time, from five seconds to five minutes, and at once when something it needs changes.
//! Starting and stopping a host block, so they run off the foreground, one at a time.

use std::{sync::Arc, time::Duration};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use vnilink_app::{FfiError, OsPermission, VnilinkCore};

use crate::{engine::Engine, permissions::Permissions};

/// How often the screen and the host are looked at again.
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// What is hosted: on macOS a display, by its id and size; elsewhere the one screen the
/// system captures.
#[cfg(target_os = "macos")]
type Screen = vnilink_app::MainDisplay;
#[cfg(not(target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Screen;

#[cfg(target_os = "macos")]
type Host = vnilink_app::MacHost;
#[cfg(windows)]
type Host = vnilink_app::WindowsHost;
#[cfg(target_os = "linux")]
type Host = vnilink_app::LinuxHost;

/// The screen to host now, if there is one.
fn current_screen() -> Option<Screen> {
    #[cfg(target_os = "macos")]
    {
        vnilink_app::main_display()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(Screen)
    }
}

/// Starts hosting `screen`. On Linux this asks the portal, whose dialog someone at this
/// computer answers while the host waits. Blocks.
fn start(
    core: &VnilinkCore,
    screen: Screen,
    grant: Option<std::path::PathBuf>,
) -> Result<Host, FfiError> {
    #[cfg(target_os = "macos")]
    {
        let _ = grant;
        core.host_display(screen)
    }
    #[cfg(windows)]
    {
        let _ = (screen, grant);
        core.windows_host()
    }
    #[cfg(target_os = "linux")]
    {
        let _ = screen;
        core.linux_host(grant)
    }
}

/// Why a running host ended for good, if it did: only a Linux host does, when its portal
/// consent is declined, unanswered or ended on this computer.
fn ended(host: &Host) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        host.has_ended().then(|| {
            host.error()
                .unwrap_or_else(|| "the screen is no longer shared".to_owned())
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = host;
        None
    }
}

/// How long a screen whose host failed `failures` times in a row waits before it is tried
/// again: five seconds, doubling, at most five minutes.
fn retry_after(failures: u32) -> Duration {
    let wait = Duration::from_secs(5).saturating_mul(1 << failures.saturating_sub(1).min(16));
    wait.min(Duration::from_secs(5 * 60))
}

pub struct Hosting {
    /// The screen now, as last read.
    screen: Option<Screen>,
    /// The screen hosted, and its host.
    hosted: Option<(Screen, Host)>,
    /// A screen whose host could not start: tried again after [`retry_after`] the failures
    /// in a row so far, or sooner when something changes.
    refused: Option<Screen>,
    failures: u32,
    retry: Option<Task<()>>,
    /// A host that ended for good, as a declined portal consent: not started again until
    /// screen sharing is turned on again.
    ended: bool,
    /// Whether screen sharing was on at the last look.
    sharing: bool,
    /// Starts or stops a host; a change meanwhile is applied once it is done.
    applying: Option<Task<()>>,
    apply_again: bool,
    _watch: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// Keeps the one [`Hosting`] for the application's life.
struct GlobalHosting {
    _hosting: Entity<Hosting>,
}

impl Global for GlobalHosting {}

impl Hosting {
    /// Starts following the engine, the permissions and the screen. The [`Engine`] and
    /// [`Permissions`] globals must be set.
    pub fn start(cx: &mut App) {
        let hosting = cx.new(Self::new);
        cx.set_global(GlobalHosting { _hosting: hosting });
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                let screen = cx.background_spawn(async { current_screen() }).await;
                if this
                    .update(cx, |hosting, cx| hosting.look(screen, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let subscriptions = vec![
            cx.observe(&Engine::global(cx), |hosting, _, cx| {
                hosting.engine_changed(cx)
            }),
            cx.observe(&Permissions::global(cx), |hosting, _, cx| {
                hosting.forgive();
                hosting.apply(cx)
            }),
            cx.on_app_quit(|hosting, cx| {
                let host = hosting.hosted.take();
                cx.background_spawn(async move {
                    if let Some((_, host)) = host {
                        host.stop();
                    }
                })
            }),
        ];
        let mut hosting = Self {
            screen: current_screen(),
            hosted: None,
            refused: None,
            failures: 0,
            retry: None,
            ended: false,
            sharing: false,
            applying: None,
            apply_again: false,
            _watch: watch,
            _subscriptions: subscriptions,
        };
        hosting.engine_changed(cx);
        hosting
    }

    /// Takes in the screen as read now, and whether the host still runs.
    fn look(&mut self, screen: Option<Screen>, cx: &mut Context<Self>) {
        if let Some(why) = self.hosted.as_ref().and_then(|(_, host)| ended(host)) {
            tracing::info!(target: "vnilink::workbench", %why, "the screen is no longer hosted");
            let host = self.hosted.take();
            cx.background_spawn(async move { drop(host) }).detach();
            self.ended = true;
        }
        if screen != self.screen {
            self.screen = screen;
            self.forgive();
        }
        self.apply(cx);
    }

    /// Screen sharing turned on again lets an ended host ask again.
    fn engine_changed(&mut self, cx: &mut Context<Self>) {
        let sharing = Engine::global(cx)
            .read(cx)
            .access()
            .is_some_and(|access| access.sharing.view);
        if sharing && !self.sharing {
            self.ended = false;
            self.forgive();
        }
        self.sharing = sharing;
        self.apply(cx);
    }

    /// Something changed that may let a refused screen start: try it now, from the first
    /// wait again.
    fn forgive(&mut self) {
        self.refused = None;
        self.failures = 0;
        self.retry = None;
    }

    /// The screen to host now, the engine to host it with, and where a portal keeps its
    /// consent.
    fn wanted(&self, cx: &App) -> Option<(Screen, Arc<VnilinkCore>, Option<std::path::PathBuf>)> {
        let engine = Engine::global(cx).read(cx);
        let core = engine.core()?;
        if !self.sharing || self.ended {
            return None;
        }
        if !Permissions::global(cx)
            .read(cx)
            .allows(OsPermission::ScreenRecording)
        {
            return None;
        }
        let screen = self.screen.filter(|screen| self.refused != Some(*screen))?;
        Some((screen, core, engine.screen_grant()))
    }

    /// Hosts the wanted screen, replacing a host of another; one change at a time.
    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.applying.is_some() {
            self.apply_again = true;
            return;
        }
        let wanted = self.wanted(cx);
        let hosted = self.hosted.as_ref().map(|(screen, _)| *screen);
        if wanted.as_ref().map(|(screen, ..)| *screen) == hosted {
            return;
        }
        let old = self.hosted.take();
        self.applying = Some(cx.spawn(async move |this, cx| {
            let started = cx
                .background_spawn(async move {
                    if let Some((_, host)) = old {
                        host.stop();
                    }
                    let (screen, core, grant) = wanted?;
                    Some((screen, start(&core, screen, grant)))
                })
                .await;
            this.update(cx, |hosting, cx| {
                hosting.applying = None;
                match started {
                    Some((screen, Ok(host))) => {
                        tracing::info!(target: "vnilink::workbench", ?screen, "the screen is hosted");
                        hosting.hosted = Some((screen, host));
                        hosting.failures = 0;
                    }
                    Some((screen, Err(error))) => {
                        hosting.failures += 1;
                        let wait = retry_after(hosting.failures);
                        tracing::warn!(target: "vnilink::workbench", %error, ?screen, retry_in_s = wait.as_secs(), "the screen could not be hosted");
                        hosting.refused = Some(screen);
                        hosting.retry = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(wait).await;
                            this.update(cx, |hosting, cx| {
                                hosting.refused = None;
                                hosting.apply(cx);
                            })
                            .ok();
                        }));
                    }
                    None => {}
                }
                if std::mem::take(&mut hosting.apply_again) {
                    hosting.apply(cx);
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_host_waits_longer_each_time_up_to_five_minutes() {
        let waits: Vec<u64> = (1..=9)
            .map(|failures| retry_after(failures).as_secs())
            .collect();
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
    }
}
