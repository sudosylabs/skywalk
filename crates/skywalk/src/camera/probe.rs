// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Bounded, opt-in camera measurements. No image bytes leave the producer
//! through this interface. The normal application builds without these hooks.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::Instant;

use super::CameraSource;

/// One cumulative viewer acknowledgement. Submission ends when the
/// transport accepts the write, before any retransmission or delivery.
pub struct CameraFeedback {
    pub sequence: u32,
    pub received: Instant,
    pub writing: Instant,
    pub submitted: Instant,
    /// Cumulative losses on the viewer's selected outgoing path.
    pub lost_packets: Option<u64>,
}

#[derive(Default)]
pub(crate) struct FeedbackTrace {
    events: std::sync::OnceLock<SyncSender<CameraFeedback>>,
    missed: AtomicU64,
}

impl FeedbackTrace {
    pub(crate) fn subscribe(&self) -> Option<Receiver<CameraFeedback>> {
        let (events, receiver) = sync_channel(8192);
        self.events.set(events).ok()?;
        Some(receiver)
    }

    pub(crate) fn observe(&self, event: impl FnOnce() -> CameraFeedback) {
        if let Some(events) = self.events.get() {
            if events.try_send(event()).is_err() {
                self.missed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub(crate) fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }
}

pub enum CameraEvent {
    Published {
        stamp: u64,
        captured: Option<Instant>,
        bytes: usize,
        keyframe: bool,
        waiting: bool,
    },
    Refresh,
    Writing {
        stamp: u64,
        sequence: u32,
        queue_us: u32,
        outstanding: usize,
    },
    Written {
        sequence: u32,
    },
    Feedback {
        sequence: u32,
        outstanding: usize,
    },
}

pub(super) struct CameraTrace {
    events: SyncSender<(Instant, CameraEvent)>,
    missed: AtomicU64,
}

impl CameraSource {
    /// Four events per picture for 90 seconds at 30 fps plus startup,
    /// acknowledgements and recovery. Only allocated by an explicit trace.
    pub const TRACE_CAPACITY: usize = 16_384;

    /// One observer per capture. Never block the capture or network task
    /// on a measurement reader. Report any overflow with the final counts.
    pub fn trace_camera(&self) -> Option<Receiver<(Instant, CameraEvent)>> {
        let (events, receiver) = sync_channel(Self::TRACE_CAPACITY);
        self.trace
            .set(CameraTrace {
                events,
                missed: AtomicU64::new(0),
            })
            .ok()?;
        Some(receiver)
    }

    pub(crate) fn observe(&self, event: impl FnOnce() -> CameraEvent) {
        if let Some(trace) = self.trace.get() {
            if trace.events.try_send((Instant::now(), event())).is_err() {
                trace.missed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn camera_counts(&self) -> CameraCounts {
        let queue = self.frames.telemetry();
        CameraCounts {
            offered: queue.received_frames,
            dropped: queue.dropped,
            queued: queue.queued,
            missed_events: self
                .trace
                .get()
                .map_or(0, |t| t.missed.load(Ordering::Relaxed)),
        }
    }
}

#[derive(Debug, serde::Serialize)]
pub struct CameraCounts {
    pub offered: u64,
    pub dropped: u64,
    pub queued: u16,
    pub missed_events: u64,
}
