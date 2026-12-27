// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Camera capture owns one rate controller for the lifetime of the encoder.
//! Sample before encoding, so the current picture cannot count against itself.

use std::time::{Duration, Instant};

use skywalk::camera::{CameraBacklog, CameraSource, CameraStart, OpeningDelivery};

use crate::{EncodeParams, EncodedSample, Error, RawFrame, VideoEncoder};

const WINDOW: Duration = Duration::from_millis(500);
const LOSS_WINDOW: Duration = Duration::from_millis(400);
const MIN_BPS: u32 = 500_000;
const MAX_DEFERRAL: Duration = Duration::from_millis(100);
const RECOVER_AFTER: Duration = Duration::from_secs(2);
const MAX_SILENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Startup {
    Measuring,
    Probing,
    Cautious,
    Done,
}

/// One picture is a conservative signal, including its whole round trip.
/// Require room for two 50% increases and audio before probing quickly.
fn room_to_probe(delivery: OpeningDelivery) -> bool {
    let bits = delivery.bytes as u128 * 8;
    bits * 1_000_000_000 >= delivery.elapsed.as_nanos() * u128::from(3 * MIN_BPS)
}

/// Adjust the encoder's target rate to sustained sender pressure without
/// changing the negotiated frame rate or replacing the encoder.
pub struct CameraRate {
    startup: Startup,
    bitrate: u32,
    fps: u8,
    start: Option<Instant>,
    samples: u32,
    behind: u32,
    dropped: u64,
    clear_since: Option<Instant>,
    fixed: bool,
    owed: bool,
    skipped_since: Option<Instant>,
    deferred_since: Option<Instant>,
    losses_at_floor: u8,
}

impl CameraRate {
    pub const MAX_BPS: u32 = 4_000_000;

    pub fn new(fps: u8) -> Self {
        Self {
            startup: Startup::Done,
            bitrate: Self::MAX_BPS,
            fps,
            start: None,
            samples: 0,
            behind: 0,
            dropped: 0,
            clear_since: None,
            fixed: false,
            owed: false,
            skipped_since: None,
            deferred_since: None,
            losses_at_floor: 0,
        }
    }

    /// Begin a shared relay at the floor so the first encoder burst
    /// leaves room for sound before the sender has feedback.
    pub fn for_source(fps: u8, source: &CameraSource) -> Self {
        let mut rate = Self::new(fps);
        if source.start() == CameraStart::SharedRelay {
            rate.bitrate = MIN_BPS;
            rate.startup = Startup::Measuring;
        }
        rate
    }

    pub fn bitrate_bps(&self) -> u32 {
        self.bitrate
    }

    /// Camera pictures keep arriving, so even the opening keyframe can
    /// trade detail for a shorter wait. A skipped picture has no successor
    /// depending on it. Carry any refresh request to the next attempt.
    pub fn encode(
        &mut self,
        encoder: &mut impl VideoEncoder,
        source: &CameraSource,
        frame: &RawFrame,
        now: Instant,
    ) -> Result<Option<EncodedSample>, Error> {
        if !self.should_encode(encoder, source, now) {
            return Ok(None);
        }
        let force = source.take_keyframe_request() || self.owed;
        let params = EncodeParams {
            force_keyframe: force,
            recovery: force,
            bitrate_bps: self.bitrate,
            frame_rate: self.fps,
        };
        match encoder.encode(frame, &params) {
            Err(error) if error.is_dropped() => {
                // After a slow opening, a queue kept empty by encoder
                // skips is not evidence that the relay can carry more.
                if self.startup == Startup::Cautious {
                    self.startup = Startup::Done;
                }
                self.owed = force;
                let since = *self.skipped_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= MAX_SILENCE {
                    return Err(Error::EncodeRejected(
                        "camera encoder stopped producing pictures",
                    ));
                }
                Ok(None)
            }
            Err(error) => Err(error),
            Ok(sample) => {
                self.owed = force && !sample.keyframe();
                self.skipped_since = None;
                Ok(Some(sample))
            }
        }
    }

    /// Sample before consuming a refresh request. At the bitrate floor a
    /// slow keyframe can fill the queue with deltas before it arrives,
    /// forcing another keyframe. Skip raw captures briefly instead.
    pub fn should_encode(
        &mut self,
        encoder: &mut impl VideoEncoder,
        source: &CameraSource,
        now: Instant,
    ) -> bool {
        self.update(encoder, source, now);
        if source.is_cancelled() {
            return false;
        }
        if self.losses_at_floor >= 2 && source.backlog().queued >= 2 {
            let since = *self.deferred_since.get_or_insert(now);
            if now.saturating_duration_since(since) < MAX_DEFERRAL {
                return false;
            }
        }
        self.deferred_since = None;
        true
    }

    /// Retune only on the capture thread. Keep the stream running at its
    /// last accepted rate if the driver cannot change it in place.
    pub fn update(&mut self, encoder: &mut impl VideoEncoder, source: &CameraSource, now: Instant) {
        if self.fixed || source.is_cancelled() {
            return;
        }
        if self.startup == Startup::Measuring {
            if let Some(delivery) = source.opening_delivery() {
                self.startup = if room_to_probe(delivery) {
                    Startup::Probing
                } else {
                    Startup::Cautious
                };
            }
        }
        let Some(next) = self.sample(now, source.backlog()) else {
            return;
        };
        match encoder.retune(next, self.fps) {
            Ok(true) => {
                self.bitrate = next;
                self.losses_at_floor = 0;
                tracing::debug!(target: skywalk::trace::CAMERA, bitrate_bps = next, "camera encoder rate changed");
            }
            Ok(false) => self.fixed = true,
            Err(error) => {
                tracing::warn!(target: skywalk::trace::CAMERA, %error, "camera encoder declined rate change");
                self.fixed = true;
            }
        }
    }

    fn sample(&mut self, now: Instant, queue: CameraBacklog) -> Option<u32> {
        let start = *self.start.get_or_insert(now);
        self.samples += 1;
        // One picture may simply be crossing threads. Loss is stronger
        // evidence than depth, since a reset empties a congested queue.
        self.behind += u32::from(queue.queued >= 2);
        let lost = queue.dropped > self.dropped;
        let window = if lost { LOSS_WINDOW } else { WINDOW };
        if now.saturating_duration_since(start) < window || self.samples < 4 {
            return None;
        }
        self.start = Some(now);
        self.dropped = queue.dropped;
        let samples = std::mem::take(&mut self.samples);
        let behind = std::mem::take(&mut self.behind);
        let clear = !lost && behind * 4 < samples;
        // Small pictures are pipelined. Without an isolated measurement,
        // require a clear first window before increasing quickly.
        if self.startup == Startup::Measuring {
            self.startup = if clear {
                Startup::Probing
            } else {
                Startup::Done
            };
        }
        if !clear && (self.bitrate > MIN_BPS || self.losses_at_floor > 0) {
            self.startup = Startup::Done;
        }
        // A single reset can coincide with reaching the floor. Require
        // losses across two full windows at that rate before deferring.
        // While deferral prevents losses, an empty queue immediately
        // allows encoding. Retire the limit when the rate rises again.
        if self.bitrate == MIN_BPS && self.losses_at_floor < 2 {
            self.losses_at_floor = if lost { self.losses_at_floor + 1 } else { 0 };
        }
        // A brief batch can fill a queue even on a fast path.
        let next = if lost || behind * 3 >= samples * 2 {
            self.clear_since = None;
            (self.bitrate * 7 / 10).max(MIN_BPS)
        } else {
            if !clear {
                self.clear_since = None;
                return None;
            }
            self.increase(start, now)?
        };
        (next != self.bitrate).then_some(next)
    }

    fn increase(&mut self, start: Instant, now: Instant) -> Option<u32> {
        // A slow opening can include device or relay startup. Give the
        // queue two clear seconds before trying smaller steps in that case.
        let clear = *self.clear_since.get_or_insert(start);
        if self.startup != Startup::Probing && now.saturating_duration_since(clear) < RECOVER_AFTER
        {
            return None;
        }
        let step = match self.startup {
            Startup::Probing => self.bitrate / 2,
            Startup::Cautious => self.bitrate / 4,
            Startup::Done | Startup::Measuring => {
                self.clear_since = Some(now);
                self.bitrate / 8
            }
        };
        let next = (self.bitrate + step).min(Self::MAX_BPS);
        if next == Self::MAX_BPS {
            self.startup = Startup::Done;
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingEncoder {
        requests: Vec<(u32, u8)>,
        refuse: bool,
        skip: bool,
    }

    impl VideoEncoder for RecordingEncoder {
        fn encode(&mut self, _: &RawFrame, _: &EncodeParams) -> Result<EncodedSample, Error> {
            if self.skip {
                return Err(Error::EncodeRejected(crate::FRAME_DROPPED));
            }
            unreachable!("the rate controller only retunes the encoder")
        }

        fn retune(&mut self, bitrate: u32, fps: u8) -> Result<bool, Error> {
            self.requests.push((bitrate, fps));
            Ok(!self.refuse)
        }
    }

    fn queued() -> Result<std::sync::Arc<CameraSource>, skywalk::Error> {
        let source = CameraSource::new();
        source.publish(skywalk::EncodedFrame::h264(true, 0, vec![1])?)?;
        assert!(
            source.backlog().queued == 1,
            "one picture can be passing between threads"
        );
        source.publish(skywalk::EncodedFrame::h264(false, 33_333, vec![2])?)?;
        assert_eq!(source.backlog().queued, 2);
        Ok(source)
    }

    #[test]
    fn only_a_shared_relay_starts_low_and_a_clear_queue_restores_quality() {
        let start = Instant::now();
        let direct = CameraSource::new();
        assert_eq!(
            CameraRate::for_source(30, &direct).bitrate_bps(),
            CameraRate::MAX_BPS,
            "retain full rate without competing audio"
        );
        let relay = CameraSource::with_start(CameraStart::SharedRelay);
        let mut rate = CameraRate::for_source(30, &relay);
        let mut encoder = RecordingEncoder::default();
        assert_eq!(
            rate.bitrate_bps(),
            MIN_BPS,
            "reserve the opening upload for audio"
        );
        for ms in (0..=3000).step_by(100) {
            rate.update(&mut encoder, &relay, start + Duration::from_millis(ms));
        }
        assert_eq!(
            rate.bitrate_bps(),
            CameraRate::MAX_BPS,
            "a healthy relay reaches full quality"
        );
        assert!(
            encoder
                .requests
                .iter()
                .all(|&(rate, fps)| rate <= CameraRate::MAX_BPS && fps == 30),
            "preserve the frame rate and cap"
        );
    }

    #[test]
    fn a_slow_opening_or_fresh_pressure_ends_fast_increases() {
        let mut rate =
            CameraRate::for_source(30, &CameraSource::with_start(CameraStart::SharedRelay));
        let at = Instant::now();
        for tick in 0..=5 {
            let change = rate.sample(
                at + Duration::from_millis(tick * 100),
                CameraBacklog {
                    queued: 2,
                    dropped: 0,
                },
            );
            assert_eq!(change, None, "a backed up relay cannot raise its target");
        }
        for tick in 6..25 {
            let change = rate.sample(
                at + Duration::from_millis(tick * 100),
                CameraBacklog::default(),
            );
            assert_eq!(change, None, "recovery waits two clear seconds");
        }
        assert_eq!(
            rate.sample(at + Duration::from_millis(2500), CameraBacklog::default()),
            Some(562_500),
            "normal increases resume cautiously"
        );
        let sample = |ms| OpeningDelivery {
            bytes: 18750,
            elapsed: Duration::from_millis(ms),
        };
        assert!(room_to_probe(sample(100)), "1.5 Mbit/s permits probing");
        assert!(
            !room_to_probe(sample(101)),
            "slower feedback rules out fast increases"
        );
    }

    #[test]
    fn encoder_skips_after_a_slow_opening_restore_normal_recovery() -> Result<(), Error> {
        let relay = CameraSource::with_start(CameraStart::SharedRelay);
        let mut rate = CameraRate::for_source(30, &relay);
        rate.startup = Startup::Cautious;
        let mut encoder = RecordingEncoder {
            skip: true,
            ..Default::default()
        };
        let frame = RawFrame::bgra(2, 2, 0, vec![0; 16])?;
        let now = Instant::now();
        assert!(rate.encode(&mut encoder, &relay, &frame, now)?.is_none());
        for ms in (100..=3000).step_by(100) {
            rate.update(&mut encoder, &relay, now + Duration::from_millis(ms));
        }
        assert_eq!(
            encoder.requests,
            [(562_500, 30)],
            "use the normal two-second probe"
        );
        Ok(())
    }

    #[test]
    fn a_slow_measured_opening_waits_for_a_drain_then_probes_until_pressure_returns() {
        let relay = CameraSource::with_start(CameraStart::SharedRelay);
        let mut rate = CameraRate::for_source(30, &relay);
        rate.startup = Startup::Cautious;
        let mut encoder = RecordingEncoder::default();
        let start = Instant::now();
        for ms in (0..=1900).step_by(100) {
            rate.update(&mut encoder, &relay, start + Duration::from_millis(ms));
        }
        assert!(encoder.requests.is_empty(), "wait two clear seconds");
        for ms in (2000..=2500).step_by(100) {
            rate.update(&mut encoder, &relay, start + Duration::from_millis(ms));
        }
        assert_eq!(
            encoder.requests,
            [(625_000, 30), (781_250, 30)],
            "use smaller increases"
        );
        for ms in (2600..=3000).step_by(100) {
            rate.sample(
                start + Duration::from_millis(ms),
                CameraBacklog {
                    queued: 2,
                    dropped: 0,
                },
            );
        }
        for ms in (3100..=4900).step_by(100) {
            rate.update(&mut encoder, &relay, start + Duration::from_millis(ms));
        }
        assert_eq!(
            encoder.requests.len(),
            2,
            "pressure ends startup and restores the normal wait"
        );
    }

    #[test]
    fn repeated_loss_at_the_floor_defers_raw_frames_without_spending_a_refresh(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let full = queued()?;
        let mut rate = CameraRate::new(30);
        rate.bitrate = MIN_BPS;
        let mut encoder = RecordingEncoder::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for ms in (0..=800).step_by(100) {
            rate.sample(
                at(ms),
                CameraBacklog {
                    queued: 3,
                    dropped: ms / 400,
                },
            );
            if ms == 400 {
                assert!(
                    rate.should_encode(&mut encoder, &full, at(ms)),
                    "one lost group alone does not defer a picture"
                );
            }
        }
        let frame = RawFrame::bgra(2, 2, 0, vec![0; 16])?;
        for ms in [800, 899] {
            assert!(
                rate.encode(&mut encoder, &full, &frame, at(ms))?.is_none(),
                "defer before the encoder takes a refresh request"
            );
        }
        assert!(
            rate.should_encode(&mut encoder, &full, at(900)),
            "a blocked queue cannot postpone capture indefinitely"
        );
        assert!(
            full.take_keyframe_request(),
            "the next encode still owes a keyframe"
        );
        assert!(
            !rate.should_encode(&mut encoder, &full, at(901)),
            "pressure remains"
        );
        let clear = CameraSource::new();
        assert!(
            rate.should_encode(&mut encoder, &clear, at(902)),
            "resume on drain"
        );
        // The 800–1300 ms window still includes the stalled samples.
        // The first entirely clear window starts at 1300 ms.
        for ms in (1000..=3200).step_by(100) {
            assert!(
                rate.should_encode(&mut encoder, &clear, at(ms)),
                "drain resumes capture"
            );
        }
        assert_eq!(rate.bitrate_bps(), MIN_BPS, "wait for sustained relief");
        assert!(rate.should_encode(&mut encoder, &clear, at(3300)));
        assert!(
            rate.bitrate_bps() > MIN_BPS,
            "a sustained drain allows recovery"
        );
        assert!(
            rate.should_encode(&mut encoder, &full, at(3301)),
            "stop deferring after a rate increase"
        );
        full.close();
        assert!(
            !rate.should_encode(&mut encoder, &full, at(3400)),
            "honor cancellation"
        );
        Ok(())
    }

    #[test]
    fn short_bursts_leave_quality_alone_and_a_sustained_backlog_retunes_in_place(
    ) -> Result<(), skywalk::Error> {
        let full = queued()?;
        let clear = CameraSource::new();
        let mut rate = CameraRate::new(30);
        let mut encoder = RecordingEncoder::default();
        let start = Instant::now();
        for ms in [0, 100, 200, 300, 400, 500] {
            rate.update(
                &mut encoder,
                if ms < 200 { &full } else { &clear },
                start + Duration::from_millis(ms),
            );
        }
        assert!(encoder.requests.is_empty());
        for ms in [600, 700, 800, 900, 999] {
            rate.update(&mut encoder, &full, start + Duration::from_millis(ms));
        }
        assert!(
            encoder.requests.is_empty(),
            "wait for the entire observation window"
        );
        rate.update(&mut encoder, &full, start + Duration::from_secs(1));
        assert_eq!(encoder.requests, [(2_800_000, 30)]);
        assert_eq!(rate.bitrate_bps(), 2_800_000);
        for ms in (1100..3000).step_by(100) {
            rate.update(&mut encoder, &clear, start + Duration::from_millis(ms));
        }
        assert_eq!(
            encoder.requests.len(),
            1,
            "do not rebound on a single clear interval"
        );
        rate.update(&mut encoder, &clear, start + Duration::from_secs(3));
        assert_eq!(encoder.requests[1], (3_150_000, 30));
        Ok(())
    }

    #[test]
    fn rate_changes_respect_the_floor_ceiling_and_stop() -> Result<(), skywalk::Error> {
        let full = queued()?;
        let clear = CameraSource::new();
        let start = Instant::now();
        let mut rate = CameraRate::new(24);
        let mut encoder = RecordingEncoder::default();
        for tick in 0..=70 {
            rate.update(
                &mut encoder,
                &full,
                start + Duration::from_millis(tick * 100),
            );
        }
        assert_eq!(rate.bitrate_bps(), MIN_BPS);
        for tick in 71..=800 {
            rate.update(
                &mut encoder,
                &clear,
                start + Duration::from_millis(tick * 100),
            );
        }
        assert_eq!(rate.bitrate_bps(), CameraRate::MAX_BPS);
        assert!(encoder
            .requests
            .iter()
            .all(|&(rate, fps)| (MIN_BPS..=CameraRate::MAX_BPS).contains(&rate) && fps == 24));
        let before = encoder.requests.len();
        full.close();
        for tick in 801..=820 {
            rate.update(
                &mut encoder,
                &full,
                start + Duration::from_millis(tick * 100),
            );
        }
        assert_eq!(encoder.requests.len(), before);
        Ok(())
    }

    #[test]
    fn an_encoder_that_declines_retuning_keeps_its_last_accepted_rate() -> Result<(), skywalk::Error>
    {
        let full = queued()?;
        let start = Instant::now();
        let mut encoder = RecordingEncoder::default();
        let mut rate = CameraRate::new(30);
        for tick in 0..=40 {
            encoder.refuse = tick > 5;
            rate.update(
                &mut encoder,
                &full,
                start + Duration::from_millis(tick * 100),
            );
        }
        assert_eq!(
            encoder.requests.len(),
            2,
            "one refusal stops further attempts"
        );
        assert_eq!(rate.bitrate_bps(), 2_800_000);
        Ok(())
    }

    #[test]
    fn loss_still_counts_after_a_reset_and_only_counts_once() {
        let mut rate = CameraRate::new(30);
        let start = Instant::now();
        let cleared = CameraBacklog {
            queued: 0,
            dropped: 9,
        };
        for ms in [0, 100, 200, 399] {
            assert_eq!(
                rate.sample(start + Duration::from_millis(ms), cleared),
                None
            );
        }
        let next = rate.sample(start + LOSS_WINDOW, cleared);
        assert_eq!(next, Some(2_800_000));
        for ms in [500, 600, 700, 800, 900] {
            assert_eq!(
                rate.sample(start + Duration::from_millis(ms), cleared),
                None
            );
        }
    }
}
