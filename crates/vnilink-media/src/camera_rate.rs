// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Camera capture owns one rate controller for the lifetime of the encoder.
//! Sample before encoding, so the current picture cannot count against itself.

use std::time::{Duration, Instant};

use vnilink::camera::{CameraBacklog, CameraSource};

use crate::{EncodeParams, EncodedSample, Error, RawFrame, VideoEncoder};

const WINDOW: Duration = Duration::from_millis(500);
const LOSS_WINDOW: Duration = Duration::from_millis(400);
const MIN_BPS: u32 = 500_000;
const RECOVER_AFTER: Duration = Duration::from_secs(2);
const MAX_SILENCE: Duration = Duration::from_secs(5);

/// Adjust the encoder's target rate to sustained sender pressure without
/// changing the negotiated frame rate or replacing the encoder.
pub struct CameraRate {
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
}

impl CameraRate {
    pub const MAX_BPS: u32 = 4_000_000;

    pub fn new(fps: u8) -> Self {
        Self {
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
        }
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
        self.update(encoder, source, now);
        if source.is_cancelled() {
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

    /// Retune only on the capture thread. Keep the stream running at its
    /// last accepted rate if the driver cannot change it in place.
    pub fn update(&mut self, encoder: &mut impl VideoEncoder, source: &CameraSource, now: Instant) {
        if self.fixed || source.is_cancelled() {
            return;
        }
        let Some(next) = self.sample(now, source.backlog()) else {
            return;
        };
        match encoder.retune(next, self.fps) {
            Ok(true) => {
                self.bitrate = next;
                tracing::debug!(target: vnilink::trace::CAMERA, bitrate_bps = next, "camera encoder rate changed");
            }
            Ok(false) => self.fixed = true,
            Err(error) => {
                tracing::warn!(target: vnilink::trace::CAMERA, %error, "camera encoder declined rate change");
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
        // A brief batch can fill a queue even on a fast path.
        let next = if lost || behind * 3 >= samples * 2 {
            self.clear_since = None;
            (self.bitrate * 7 / 10).max(MIN_BPS)
        } else {
            if behind * 4 >= samples {
                self.clear_since = None;
                return None;
            }
            let clear = *self.clear_since.get_or_insert(start);
            if now.saturating_duration_since(clear) < RECOVER_AFTER {
                return None;
            }
            self.clear_since = Some(now);
            (self.bitrate + self.bitrate / 8).min(Self::MAX_BPS)
        };
        (next != self.bitrate).then_some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingEncoder {
        requests: Vec<(u32, u8)>,
        refuse: bool,
    }

    impl VideoEncoder for RecordingEncoder {
        fn encode(&mut self, _: &RawFrame, _: &EncodeParams) -> Result<EncodedSample, Error> {
            unreachable!("the rate controller only retunes the encoder")
        }

        fn retune(&mut self, bitrate: u32, fps: u8) -> Result<bool, Error> {
            self.requests.push((bitrate, fps));
            Ok(!self.refuse)
        }
    }

    fn queued() -> Result<std::sync::Arc<CameraSource>, vnilink::Error> {
        let source = CameraSource::new();
        source.publish(vnilink::EncodedFrame::h264(true, 0, vec![1])?)?;
        assert!(
            source.backlog().queued == 1,
            "one picture can be passing between threads"
        );
        source.publish(vnilink::EncodedFrame::h264(false, 33_333, vec![2])?)?;
        assert_eq!(source.backlog().queued, 2);
        Ok(source)
    }

    #[test]
    fn short_bursts_leave_quality_alone_and_a_sustained_backlog_retunes_in_place(
    ) -> Result<(), vnilink::Error> {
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
    fn rate_changes_respect_the_floor_ceiling_and_stop() -> Result<(), vnilink::Error> {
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
    fn an_encoder_that_declines_retuning_keeps_its_last_accepted_rate() -> Result<(), vnilink::Error>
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
