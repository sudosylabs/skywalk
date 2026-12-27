// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Receiver-local freshness. The producer publishes whole resampled blocks.
//! Only the callback advances the read head, including when retiring old sound.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Maximum adaptive target plus a 60 ms allowance for delivery and decode.
pub(crate) const MAX_AGE: Duration = Duration::from_millis(180);

/// A mute transition invalidates queued sound even if the device stopped
/// calling back for the entire mute interval.
pub struct PlaybackGate {
    origin: Instant,
    // Last unmute, in nanoseconds since origin. MAX means closed.
    since: AtomicU64,
}

impl Default for PlaybackGate {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            since: AtomicU64::new(0),
        }
    }
}

impl PlaybackGate {
    pub fn set_muted(&self, muted: bool) {
        if muted {
            self.since.store(u64::MAX, Ordering::Release);
        } else {
            let since = self.origin.elapsed().as_nanos() as u64;
            let _ =
                self.since
                    .compare_exchange(u64::MAX, since, Ordering::AcqRel, Ordering::Acquire);
        }
    }

    pub(crate) fn boundary(&self) -> Option<Instant> {
        let since = self.since.load(Ordering::Acquire);
        (since != u64::MAX).then(|| self.origin + Duration::from_nanos(since))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub received: Instant,
    pub channels: [f32; 2],
}

pub(crate) struct Playout {
    frames: rtrb::Consumer<Frame>,
    priming: bool,
    /// Occupancy and time at the last increase while waiting for the target.
    filling: Option<(usize, Instant)>,
}

#[derive(Default)]
pub(crate) struct Rendered {
    pub expired: u64,
    pub underrun: bool,
    pub age: Option<Duration>,
}

impl Playout {
    pub fn new(frames: rtrb::Consumer<Frame>) -> Self {
        Self {
            frames,
            priming: true,
            filling: None,
        }
    }

    pub fn render(
        &mut self,
        now: Instant,
        boundary: Option<Instant>,
        target: usize,
        count: usize,
        mut write: impl FnMut(usize, [f32; 2]),
    ) -> Rendered {
        let mut result = Rendered::default();
        if count == 0 {
            return result;
        }
        // Bound callback work even when a producer is running concurrently.
        let available = self.frames.slots();
        let mut written = 0;
        for _ in 0..available {
            let Ok(frame) = self.frames.peek() else { break };
            let age = now.saturating_duration_since(frame.received);
            if boundary.is_none_or(|since| frame.received < since) || age >= MAX_AGE {
                let _ = self.frames.pop();
                self.priming = true;
                self.filling = None;
                result.expired += 1;
                continue;
            }
            // A short alert can end before the target fills. Give it a
            // deadline after the last increase, without truncating a raised
            // jitter target while the ring is still filling.
            if self.priming {
                let queued = self.frames.slots();
                let (previous, changed) = self.filling.get_or_insert((queued, frame.received));
                if queued != *previous {
                    *previous = queued;
                    *changed = now;
                }
                if queued < target
                    && now.saturating_duration_since(*changed) < crate::MIN_TARGET
                    && age < crate::MAX_TARGET
                {
                    break;
                }
                self.filling = None;
                self.priming = false;
            }
            result.age.get_or_insert(age);
            write(written, frame.channels);
            let _ = self.frames.pop();
            written += 1;
            if written == count {
                break;
            }
        }
        if written < count && !self.priming {
            result.underrun = true;
            self.priming = true;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_alert_has_a_deadline_and_a_stall_discards_only_expired_frames() {
        let (mut tx, rx) = rtrb::RingBuffer::new(4);
        let mut out = Playout::new(rx);
        let start = Instant::now();
        let frame = Frame {
            received: start,
            channels: [0.5, -0.5],
        };
        tx.push(frame).unwrap();
        let silent = |_, _| panic!("unexpected audio");
        out.render(start, Some(start), 2, 1, silent);
        assert!(out
            .render(
                start + crate::MIN_TARGET,
                Some(start),
                2,
                1,
                |_, ch| assert_eq!(ch, frame.channels)
            )
            .age
            .is_some());
        tx.push(frame).unwrap();
        let now = start + MAX_AGE;
        tx.push(Frame {
            received: now,
            ..frame
        })
        .unwrap();
        let result = out.render(now, Some(start), 1, 1, |_, _| {});
        assert_eq!(result.expired, 1);
        assert_eq!(result.age, Some(Duration::ZERO));
    }

    #[test]
    fn a_raised_target_survives_the_short_alert_deadline_while_filling() {
        let (mut tx, rx) = rtrb::RingBuffer::new(8);
        let mut out = Playout::new(rx);
        let start = Instant::now();
        for index in 0..5 {
            let now = start + Duration::from_millis(index * 20);
            tx.push(Frame {
                received: now,
                channels: [0.2; 2],
            })
            .unwrap();
            let rendered = out.render(now, Some(start), 5, 1, |_, _| {});
            assert_eq!(rendered.age.is_some(), index == 4);
        }
    }

    #[test]
    fn quick_mute_round_trip_cannot_resurrect_queued_samples() {
        let gate = PlaybackGate::default();
        let (mut tx, rx) = rtrb::RingBuffer::new(2);
        let mut out = Playout::new(rx);
        tx.push(Frame {
            received: Instant::now(),
            channels: [1.; 2],
        })
        .unwrap();
        gate.set_muted(true);
        assert_eq!(gate.boundary(), None);
        std::thread::sleep(Duration::from_millis(1));
        gate.set_muted(false);
        let r = out.render(Instant::now(), gate.boundary(), 1, 1, |_, _| {
            panic!("pre-mute audio")
        });
        assert_eq!(r.expired, 1);
    }
}
