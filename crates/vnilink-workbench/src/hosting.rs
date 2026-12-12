// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Keeps this computer's main display hosted, so paired computers can view and control it.
//!
//! [`Hosting`] hosts the main display while the installation is open and macOS allows Screen
//! Recording. The host idles until a viewer connects, and captures only while someone watches;
//! whether a paired computer may watch is still the engine's decision, from its sharing policy
//! and that computer's grants. The display is read every [`CHECK_EVERY`]: when the main
//! display changes, or its size does, the host is replaced. Starting and stopping a host
//! block, so they run off the foreground, one at a time.
//!
//! A host that fails to start is tried again after a wait that doubles each time, from five
//! seconds to five minutes, and at once when the display or a permission changes.
//!
//! Only macOS hosts from here; hosting a Windows or Linux display is not built yet.

use std::{sync::Arc, time::Duration};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use vnilink_app::{MacHost, MainDisplay, OsPermission, VnilinkCore, main_display};

use crate::{engine::Engine, permissions::Permissions};

/// How often the main display is read again.
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// How long a display whose host failed `failures` times in a row waits before it is tried
/// again: five seconds, doubling, at most five minutes.
fn retry_after(failures: u32) -> Duration {
    let wait = Duration::from_secs(5).saturating_mul(1 << failures.saturating_sub(1).min(16));
    wait.min(Duration::from_secs(5 * 60))
}

pub struct Hosting {
    /// The main display now, as last read.
    display: Option<MainDisplay>,
    /// The display hosted, and its host.
    hosted: Option<(MainDisplay, MacHost)>,
    /// A display whose host could not start: tried again after [`retry_after`] the failures
    /// in a row so far, or sooner when something changes.
    refused: Option<MainDisplay>,
    failures: u32,
    retry: Option<Task<()>>,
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
    /// Starts following the engine, the permissions and the display. The [`Engine`] and
    /// [`Permissions`] globals must be set.
    pub fn start(cx: &mut App) {
        let hosting = cx.new(Self::new);
        cx.set_global(GlobalHosting { _hosting: hosting });
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                let display = cx.background_spawn(async { main_display() }).await;
                if this
                    .update(cx, |hosting, cx| hosting.show_display(display, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let subscriptions = vec![
            cx.observe(&Engine::global(cx), |hosting, _, cx| hosting.apply(cx)),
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
            display: main_display(),
            hosted: None,
            refused: None,
            failures: 0,
            retry: None,
            applying: None,
            apply_again: false,
            _watch: watch,
            _subscriptions: subscriptions,
        };
        hosting.apply(cx);
        hosting
    }

    fn show_display(&mut self, display: Option<MainDisplay>, cx: &mut Context<Self>) {
        if display != self.display {
            self.display = display;
            self.forgive();
            self.apply(cx);
        }
    }

    /// Something changed that may let a refused display start: try it now, from the first
    /// wait again.
    fn forgive(&mut self) {
        self.refused = None;
        self.failures = 0;
        self.retry = None;
    }

    /// The display to host now, and the engine to host it with.
    fn wanted(&self, cx: &App) -> Option<(MainDisplay, Arc<VnilinkCore>)> {
        let core = Engine::global(cx).read(cx).core()?;
        if !Permissions::global(cx)
            .read(cx)
            .allows(OsPermission::ScreenRecording)
        {
            return None;
        }
        let display = self
            .display
            .filter(|display| self.refused != Some(*display))?;
        Some((display, core))
    }

    /// Hosts the wanted display, replacing a host of another; one change at a time.
    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.applying.is_some() {
            self.apply_again = true;
            return;
        }
        let wanted = self.wanted(cx);
        let hosted = self.hosted.as_ref().map(|(display, _)| *display);
        if wanted.as_ref().map(|(display, _)| *display) == hosted {
            return;
        }
        let old = self.hosted.take();
        self.applying = Some(cx.spawn(async move |this, cx| {
            let started = cx
                .background_spawn(async move {
                    if let Some((_, host)) = old {
                        host.stop();
                    }
                    let (display, core) = wanted?;
                    Some((display, core.host_display(display)))
                })
                .await;
            this.update(cx, |hosting, cx| {
                hosting.applying = None;
                match started {
                    Some((display, Ok(host))) => {
                        let MainDisplay { id, width, height, .. } = display;
                        tracing::info!(target: "vnilink::workbench", display_id = id, width, height, "the main display is hosted");
                        hosting.hosted = Some((display, host));
                        hosting.failures = 0;
                    }
                    Some((display, Err(error))) => {
                        let display_id = display.id;
                        hosting.failures += 1;
                        let wait = retry_after(hosting.failures);
                        tracing::warn!(target: "vnilink::workbench", %error, display_id, retry_in_s = wait.as_secs(), "the main display could not be hosted");
                        hosting.refused = Some(display);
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
