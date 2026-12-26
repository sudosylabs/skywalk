// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Pictures written to a reliable stream that its viewer has not yet
//! acknowledged. A stream holds whatever is written to it, so on a link
//! slower than the pictures it would deliver them seconds late. A picture
//! is sent only while the oldest unacknowledged one is recent; otherwise it
//! waits in the sender's queue, which drops what grows old and starts again
//! from a keyframe, as the desktop's send gate does.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How much longer than the link's round trip the oldest unacknowledged
/// picture may wait before no more are sent.
pub(crate) const PICTURE_LAG: Duration = Duration::from_millis(100);

/// The most pictures unacknowledged at once, whatever their age.
pub(crate) const MOST_IN_FLIGHT: usize = 32;

#[derive(Default)]
pub(crate) struct InFlight {
    /// Each unacknowledged picture's number and when it was written.
    sent: VecDeque<(u32, Instant)>,
    /// The fastest acknowledgement seen: the link's round trip at best.
    fastest: Option<Duration>,
    /// Current smoothed transport RTT for camera streams. The age gate
    /// stays independent, so a growing queue cannot extend its deadline.
    camera_rtt: Option<Duration>,
    /// Prefix written before the most recent migration. Feedback still
    /// releases these pictures, but cannot measure the current route.
    previous_path_count: usize,
    /// Only while the same relay carries live audio.
    shared_relay: Option<RelayFeedback>,
}

/// A relay can buffer a slow upload long after QUIC has handed it off.
/// Avoid feeding that backlog at the expense of the sound on this link.
struct RelayFeedback {
    floor: Duration,
    trip: Duration,
    previous_backlog: bool,
    opening_bytes: Option<usize>,
    /// Maximum outstanding pictures while timely feedback resumes.
    limit: usize,
}

impl RelayFeedback {
    fn backlog(&self) -> Option<Duration> {
        let extra = self.trip.saturating_sub(self.floor);
        (extra > PICTURE_LAG.max(self.floor.saturating_mul(2))).then_some(extra)
    }
}

impl InFlight {
    /// Avoid interrupting smaller uploads that fit between audio packets.
    pub(crate) const LARGE_CAMERA_PICTURE: usize = 16 * 1024;

    /// A shared relay can queue a whole upload before the next audio packet
    /// exists. Once only one picture is in flight, its excess feedback
    /// time estimates how long the relay needs to carry that picture.
    pub(crate) fn camera_pacing(&self) -> Duration {
        self.shared_relay
            .as_ref()
            .filter(|relay| relay.previous_backlog)
            .and_then(RelayFeedback::backlog)
            .map_or(Duration::ZERO, |lag| lag.min(PICTURE_LAG * 2))
    }

    /// Whether a picture may be written at `now`.
    pub(crate) fn may_send(&self, now: Instant) -> bool {
        if self.sent.len() >= MOST_IN_FLIGHT {
            return false;
        }
        self.sent.front().is_none_or(|(_, at)| {
            now.saturating_duration_since(*at) <= self.fastest.unwrap_or_default() + PICTURE_LAG
        })
    }

    /// A large picture's acknowledgement includes its transmission time.
    /// Count a round trip at the selected path's current rate. Its idle
    /// minimum can starve the link under load. Preserve outstanding sequence
    /// numbers across path migration, but forget the old route's timings.
    pub(crate) fn camera_path(&mut self, rtt: Duration, changed: bool, shared_relay: bool) {
        if changed {
            self.fastest = None;
            self.previous_path_count = self.sent.len();
        }
        if changed || !shared_relay {
            self.shared_relay = None;
        }
        if shared_relay && !rtt.is_zero() {
            let relay = self.shared_relay.get_or_insert(RelayFeedback {
                floor: rtt,
                trip: Duration::ZERO,
                previous_backlog: false,
                opening_bytes: None,
                limit: MOST_IN_FLIGHT,
            });
            relay.floor = relay.floor.min(rtt);
        }
        self.camera_rtt = (!rtt.is_zero()).then_some(rtt);
    }

    /// Allow a camera one round trip of pictures plus two for jitter. On a
    /// short path a sender catching up cannot flush the whole queue into QUIC.
    pub(crate) fn camera_ready(&self, now: Instant, fps: u16) -> bool {
        if let Some(relay) = &self.shared_relay {
            // Until the first acknowledgement the opening keyframe may
            // still occupy the whole uplink. Do not queue deltas behind it.
            if relay.opening_bytes.is_some() {
                return false;
            }
            if self.sent.len() >= relay.limit {
                return false;
            }
        }
        let baseline = self.fastest.unwrap_or_default();
        let trip = self
            .camera_rtt
            .unwrap_or(baseline)
            .min(baseline + PICTURE_LAG);
        let flight = trip.as_nanos() * u128::from(fps);
        let limit = flight.div_ceil(1_000_000_000) + 2;
        (self.sent.len() as u128) < limit && self.may_send(now)
    }

    pub(crate) fn camera_sent(&mut self, number: u32, now: Instant, bytes: usize) {
        if self.fastest.is_none() && self.sent.is_empty() && bytes >= Self::LARGE_CAMERA_PICTURE {
            if let Some(relay) = &mut self.shared_relay {
                relay.opening_bytes = Some(bytes);
            }
        }
        self.sent(number, now);
    }

    /// Picture `number` was written at `now`.
    pub(crate) fn sent(&mut self, number: u32, now: Instant) {
        self.sent.push_back((number, now));
    }

    /// The viewer received every picture up to `number`, which it said at
    /// `now`. Numbers wrap; one not sent, or already acknowledged, changes
    /// nothing.
    pub(crate) fn acknowledged(
        &mut self,
        number: u32,
        now: Instant,
    ) -> Option<crate::camera::OpeningDelivery> {
        let index = self.sent.iter().position(|(sent, _)| *sent == number)?;
        // Queue order also handles acknowledgements across sequence wrap.
        let (_, at) = self.sent[index];
        self.sent.drain(..=index);
        let on_current_path = index >= self.previous_path_count;
        self.previous_path_count = self.previous_path_count.saturating_sub(index + 1);
        let mut opening = None;
        if on_current_path {
            let trip = now.saturating_duration_since(at);
            if let Some(relay) = &mut self.shared_relay {
                opening = relay
                    .opening_bytes
                    .take()
                    .map(|bytes| crate::camera::OpeningDelivery {
                        bytes,
                        elapsed: trip,
                    });
                relay.previous_backlog = relay.backlog().is_some();
                relay.trip = trip;
                // A small delta can cross quickly even though the relay
                // cannot carry the whole waiting queue. Reopen one slot
                // per timely acknowledgement instead of flushing a burst.
                relay.limit = if relay.backlog().is_some() {
                    if relay.previous_backlog {
                        1
                    } else {
                        2
                    }
                } else {
                    (relay.limit + 1).min(MOST_IN_FLIGHT)
                };
            }
            self.fastest = Some(self.fastest.map_or(trip, |fastest| fastest.min(trip)));
        }
        opening
    }

    /// How many pictures are unacknowledged.
    #[cfg(any(test, feature = "test-probes"))]
    pub(crate) fn len(&self) -> usize {
        self.sent.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn pictures_go_while_the_oldest_unacknowledged_is_recent() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        assert!(
            flight.may_send(start),
            "nothing in flight lets a picture go"
        );
        flight.sent(0, start);
        assert!(
            flight.may_send(start + PICTURE_LAG),
            "a picture just within the lag lets the next go"
        );
        assert!(
            !flight.may_send(start + PICTURE_LAG + ms(1)),
            "an older unacknowledged picture holds the next back"
        );
    }

    #[test]
    fn an_acknowledgement_frees_every_picture_up_to_it_and_learns_the_round_trip() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        for number in 0..3 {
            flight.sent(number, start + ms(10 * u64::from(number)));
        }
        flight.acknowledged(1, start + ms(40));
        assert_eq!(
            flight.len(),
            1,
            "pictures 0 and 1 are acknowledged together"
        );
        // The round trip learnt is picture 1's, 30 ms, so picture 2 may wait
        // 30 ms more than the lag alone.
        let limit = start + ms(20) + ms(30) + PICTURE_LAG;
        assert!(
            flight.may_send(limit),
            "the link's round trip extends the wait"
        );
        assert!(
            !flight.may_send(limit + ms(1)),
            "past the round trip and the lag, pictures are held"
        );
    }

    #[test]
    fn a_stale_or_unknown_acknowledgement_changes_nothing() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.sent(5, start);
        flight.acknowledged(4, start + ms(1));
        assert_eq!(
            flight.len(),
            1,
            "an acknowledgement before the picture frees nothing"
        );
        assert!(
            !flight.may_send(start + PICTURE_LAG + ms(1)),
            "an acknowledgement that freed nothing teaches no round trip"
        );
    }

    #[test]
    fn camera_bursts_wait_for_real_feedback_and_expand_over_long_paths() {
        let now = Instant::now();
        let mut flight = InFlight::default();
        flight.sent(7, now);
        flight.sent(8, now);
        flight.acknowledged(9, now + ms(2));
        assert!(
            !flight.camera_ready(now + ms(3), 30),
            "future feedback cannot open the gate"
        );
        flight.acknowledged(7, now + ms(80));
        for n in 9..13 {
            assert!(
                flight.camera_ready(now + ms(81), 30),
                "allow the measured round trip"
            );
            flight.sent(n, now + ms(81));
        }
        assert!(
            !flight.camera_ready(now + ms(82), 30),
            "stop after five pictures"
        );
    }

    #[test]
    fn a_slow_first_picture_does_not_inflate_a_short_camera_path() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.camera_path(ms(10), true, false);
        flight.sent(0, start);
        let now = start + ms(120);
        flight.acknowledged(0, now);
        for sequence in 1..=3 {
            assert!(flight.camera_ready(now, 30));
            flight.sent(sequence, now);
        }
        assert!(
            !flight.camera_ready(now, 30),
            "a slow first picture alone does not enlarge the window"
        );
        flight.camera_path(ms(70), false, false);
        assert!(
            flight.camera_ready(now, 30),
            "the loaded route needs more in flight"
        );
        flight.sent(4, now);
        flight.sent(5, now);
        assert!(!flight.camera_ready(now, 30), "only two pictures of slack");
        assert!(
            !flight.camera_ready(now + ms(221), 1_000),
            "a load spike cannot extend the age deadline"
        );
        flight.acknowledged(2, now + ms(10));
        flight.camera_path(ms(10), true, false);
        assert!(
            !flight.camera_ready(now + ms(11), 30),
            "shrink on the new route"
        );
        assert_eq!(flight.len(), 3, "migration preserves outstanding pictures");
    }

    #[test]
    fn old_camera_feedback_releases_pictures_without_teaching_the_new_path() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.camera_path(ms(120), true, false);
        flight.sent(u32::MAX, start);
        flight.sent(0, start + ms(33));
        let switched = start + ms(450);
        flight.camera_path(ms(5), true, false);
        flight.acknowledged(0, switched);
        assert!(flight.camera_ready(switched, 30), "free the old pictures");
        flight.sent(1, switched);
        assert!(
            !flight.camera_ready(switched + PICTURE_LAG + ms(1), 30),
            "an old acknowledgement cannot extend the new route's deadline"
        );
        flight.acknowledged(1, switched + ms(110));
        assert_eq!(flight.fastest, Some(ms(110)), "learn the first new trip");
    }

    #[test]
    fn a_cumulative_camera_ack_can_span_routes() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.sent(5, start);
        flight.camera_path(ms(12), true, false);
        flight.sent(6, start + ms(20));
        flight.acknowledged(7, start + ms(22));
        flight.acknowledged(6, start + ms(34));
        assert_eq!(flight.len(), 0, "both pictures arrived");
        assert_eq!(flight.fastest, Some(ms(14)), "time the newest picture");
    }

    #[test]
    fn audio_on_a_relay_limits_camera_backlog_and_recovers() {
        let start = Instant::now();
        for (rtt, lag, expected) in [
            (40, 0, 4),
            (40, 100, 4),
            (40, 101, 2),
            (100, 200, 5),
            (100, 201, 2),
        ] {
            let mut flight = InFlight::default();
            flight.camera_path(ms(rtt), true, true);
            flight.camera_sent(0, start, 16 * 1024);
            assert!(
                !flight.camera_ready(start, 30),
                "wait for the opening picture on a shared relay"
            );
            let now = start + ms(rtt + lag);
            flight.acknowledged(0, now);
            for seq in 2..2 + expected {
                assert!(flight.camera_ready(now, 30));
                flight.sent(seq, now);
            }
            assert!(!flight.camera_ready(now, 30), "lag {lag} ms");
            let clear = now + ms(rtt);
            flight.acknowledged(1 + expected, clear);
            flight.sent(9, clear);
            flight.sent(10, clear);
            assert!(
                flight.camera_ready(clear, 30),
                "timely feedback restores the window"
            );
        }
    }

    #[test]
    fn only_congested_feedback_can_pace_pictures_on_the_current_shared_relay() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.camera_path(ms(40), true, true);
        assert!(flight.camera_pacing().is_zero());
        for (number, lag, expected) in [
            (0, 100, 0),
            (1, 102, 0),
            (2, 800, 200),
            (3, 0, 0),
            (4, 240, 0),
            (5, 150, 150),
        ] {
            let at = start + ms(1000 * u64::from(number));
            flight.sent(number, at);
            flight.acknowledged(number, at + ms(40 + lag));
            assert_eq!(
                flight.camera_pacing(),
                ms(expected),
                "feedback excess {lag} ms"
            );
        }
        flight.camera_path(ms(40), true, true);
        assert!(
            flight.camera_pacing().is_zero(),
            "a new path starts unpaced"
        );
    }

    #[test]
    fn a_relay_limit_ends_with_the_sound_or_the_route() {
        let start = Instant::now();
        for changed in [true, false] {
            let mut flight = InFlight::default();
            flight.camera_path(ms(40), true, true);
            flight.sent(0, start);
            let now = start + ms(300);
            flight.acknowledged(0, now);
            flight.sent(1, now);
            flight.acknowledged(1, now + ms(300));
            assert_eq!(flight.camera_pacing(), ms(200));
            let now = now + ms(300);
            flight.sent(2, now);
            assert!(!flight.camera_ready(now, 30), "drain sustained backlog");
            flight.sent(3, now);
            assert!(!flight.camera_ready(now, 30));
            flight.camera_path(ms(40), changed, false);
            assert!(flight.camera_pacing().is_zero());
            assert!(flight.camera_ready(now, 30));
            assert_eq!(flight.len(), 2, "the previous pictures still need feedback");
        }
    }

    #[test]
    fn small_opening_pictures_and_route_changes_do_not_block_the_camera() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.camera_path(ms(40), true, true);
        flight.camera_sent(0, start, 16 * 1024 - 1);
        assert!(flight.camera_ready(start, 30), "pipeline small pictures");
        flight.acknowledged(0, start + ms(40));
        flight.camera_path(ms(30), true, true);
        flight.camera_sent(1, start + ms(40), 16 * 1024);
        assert!(
            !flight.camera_ready(start + ms(41), 30),
            "wait for the large picture"
        );
        flight.camera_path(ms(10), true, false);
        assert!(
            flight.camera_ready(start + ms(42), 30),
            "release the direct path"
        );
    }

    #[test]
    fn timely_feedback_reopens_a_shared_relay_one_slot_at_a_time() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.camera_path(ms(40), true, true);
        for number in 0..2 {
            let at = start + ms(200 * u64::from(number));
            assert!(flight.camera_ready(at, 30), "allow the next picture");
            flight.sent(number, at);
            flight.acknowledged(number, at + ms(200));
        }
        let now = start + ms(400);
        flight.sent(2, now);
        flight.acknowledged(3, now + ms(20));
        assert!(
            !flight.camera_ready(now + ms(20), 30),
            "ignore future feedback"
        );
        flight.acknowledged(2, now + ms(40));
        assert!(flight.camera_pacing().is_zero(), "the relay has drained");
        let mut next = 3;
        for limit in 2..=4 {
            let at = now + ms(40 * (limit - 1));
            for _ in 0..limit {
                assert!(flight.camera_ready(at, 30), "allow {limit} pictures");
                flight.sent(next, at);
                next += 1;
            }
            flight.acknowledged(next, at);
            assert!(
                !flight.camera_ready(at, 30),
                "future feedback cannot raise the limit"
            );
            flight.acknowledged(next - 1, at + ms(40));
        }
    }

    #[test]
    fn numbers_wrap() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        flight.sent(u32::MAX, start);
        flight.sent(0, start);
        flight.acknowledged(0, start + ms(5));
        assert_eq!(
            flight.len(),
            0,
            "an acknowledgement after the wrap frees both"
        );
    }

    #[test]
    fn no_more_than_a_bounded_number_is_unacknowledged() {
        let start = Instant::now();
        let mut flight = InFlight::default();
        for number in 0..MOST_IN_FLIGHT as u32 {
            flight.sent(number, start);
        }
        assert!(
            !flight.may_send(start),
            "a full flight holds pictures back however recent"
        );
    }
}
