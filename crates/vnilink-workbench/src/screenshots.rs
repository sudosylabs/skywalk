// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A screenshot of each connected computer, for its card on the Devices page.
//!
//! [`Screenshots`] takes one over a computer's open connection when it connects, again every
//! [`REFRESH_EVERY`] while it stays connected, and forgets it when it disconnects. It never
//! connects to take one, and never makes the other computer's system ask: a computer that
//! doesn't share its screen, or whose system hasn't allowed it, simply has no screenshot.
//! Taking one blocks, so it runs off the foreground, one computer at a time.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, Image, ImageFormat, SharedString, Task,
};
use vnilink_app::{FfiScreenSnapshot, FfiSessionPhase, VnilinkCore};

use crate::{computers::Presence, engine::Engine};

/// How often a connected computer's screenshot is taken again.
const REFRESH_EVERY: Duration = Duration::from_secs(30);

pub struct Screenshots {
    /// Each connected computer's last screenshot, by id.
    shots: HashMap<SharedString, Arc<Image>>,
    /// The computers to take one of now, connected and not taken since they connected or since
    /// the last refresh.
    due: Vec<SharedString>,
    /// The computers connected at the last look.
    connected: HashSet<SharedString>,
    taking: Option<Task<()>>,
    current_peer: Option<Preview>,
    _refresh: Task<()>,
    _engine: gpui_kit::Subscription,
}

struct GlobalScreenshots(Entity<Screenshots>);

impl Global for GlobalScreenshots {}

impl Screenshots {
    /// Starts taking screenshots of the computers the engine says are connected.
    pub fn start(cx: &mut App) {
        let screenshots = cx.new(|cx| {
            let engine = Engine::global(cx);
            let refresh = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH_EVERY).await;
                    let Ok(()) = this.update(cx, |this: &mut Self, cx| {
                        this.due = this.connected.iter().cloned().collect();
                        this.take_next(cx);
                    }) else {
                        return;
                    };
                }
            });
            let mut this = Self {
                shots: HashMap::new(),
                due: Vec::new(),
                connected: HashSet::new(),
                taking: None,
                current_peer: None,
                _refresh: refresh,
                _engine: cx.observe(&engine, |this, _, cx| this.engine_changed(cx)),
            };
            this.engine_changed(cx);
            this
        });
        cx.set_global(GlobalScreenshots(screenshots));
    }

    /// The screenshots, when they are being taken; a design sample takes none.
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalScreenshots>()
            .map(|global| global.0.clone())
    }

    /// The last screenshot of the computer `id`, while it is connected.
    pub fn shot(&self, id: &str) -> Option<Arc<Image>> {
        self.shots.get(id).cloned()
    }

    fn engine_changed(&mut self, cx: &mut Context<Self>) {
        let connected: HashSet<SharedString> = match Engine::global(cx).read(cx).devices() {
            crate::computers::Devices::Ready(devices) => devices
                .iter()
                .filter(|device| device.presence == Presence::Connected)
                .map(|device| device.id.clone())
                .collect(),
            _ => HashSet::new(),
        };
        if self
            .current_peer
            .as_ref()
            .is_some_and(|preview| !connected.contains(&preview.peer))
        {
            self.current_peer = None;
            self.taking = None;
        }
        let gone = self.shots.len();
        self.shots.retain(|id, _| connected.contains(id));
        self.due.retain(|id| connected.contains(id));
        for id in connected.difference(&self.connected) {
            self.due.push(id.clone());
        }
        let changed = gone != self.shots.len();
        self.connected = connected;
        self.take_next(cx);
        if changed {
            cx.notify();
        }
    }

    /// Takes the next due screenshot, unless one is being taken.
    fn take_next(&mut self, cx: &mut Context<Self>) {
        if self.taking.is_some() {
            return;
        }
        let Some(id) = self.due.pop() else {
            return;
        };
        let Some(core) = Engine::global(cx).read(cx).core() else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.current_peer = Some(Preview {
            peer: id.clone(),
            cancel: cancel.clone(),
        });
        let peer = id.clone();
        self.taking = Some(cx.spawn(async move |this, cx| {
            let shot = cx
                .background_spawn(async move { take(&core, &peer, &cancel) })
                .await;
            this.update(cx, |this, cx| {
                this.taking = None;
                this.current_peer = None;
                let removed = this.shots.remove(&id).is_some();
                if removed {
                    cx.notify();
                }
                if let Some(jpeg) = shot
                    && this.connected.contains(&id)
                {
                    this.shots
                        .insert(id, Arc::new(Image::from_bytes(ImageFormat::Jpeg, jpeg)));
                    cx.notify();
                }
                this.take_next(cx);
            })
            .ok();
        }));
    }
}

/// Cancels the underlying request even if the foreground task is dropped
/// after it has dispatched its blocking work.
struct Preview {
    peer: SharedString,
    cancel: Arc<AtomicBool>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

/// A screenshot of the computer `peer` over its open connection, as JPEG; `None` when there is
/// no open connection or it doesn't give one. Blocks.
fn take(core: &VnilinkCore, peer: &str, cancel: &Arc<AtomicBool>) -> Option<Vec<u8>> {
    let session = core
        .controller_sessions()
        .ok()?
        .into_iter()
        .find(|session| session.peer_id == peer && session.phase == FfiSessionPhase::Active)?;
    match core.request_screen_snapshot(session.id, session.generation, cancel, false) {
        Ok(FfiScreenSnapshot::Ready { jpeg, .. }) => {
            let current = core.controller_session(session.id).ok()?;
            (current.generation == session.generation && current.phase == FfiSessionPhase::Active)
                .then_some(jpeg)
        }
        Ok(_) => None,
        Err(error) => {
            tracing::debug!(target: "vnilink::workbench", %error, "a screenshot was not taken");
            None
        }
    }
}
