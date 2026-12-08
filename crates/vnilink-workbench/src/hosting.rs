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
//! Only macOS hosts from here; hosting a Windows or Linux display is not built yet.

use std::{sync::Arc, time::Duration};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use vnilink_app::{MacHost, MainDisplay, OsPermission, VnilinkCore, main_display};

use crate::{engine::Engine, permissions::Permissions};

/// How often the main display is read again.
const CHECK_EVERY: Duration = Duration::from_secs(2);

pub struct Hosting {
    /// The main display now, as last read.
    display: Option<MainDisplay>,
    /// The display hosted, and its host.
    hosted: Option<(MainDisplay, MacHost)>,
    /// A display whose host could not start; not tried again until something changes.
    refused: Option<MainDisplay>,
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
                hosting.refused = None;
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
            self.refused = None;
            self.apply(cx);
        }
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
                    }
                    Some((display, Err(error))) => {
                        let display_id = display.id;
                        tracing::warn!(target: "vnilink::workbench", %error, display_id, "the main display could not be hosted");
                        hosting.refused = Some(display);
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
