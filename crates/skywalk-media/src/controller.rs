// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! One controlling session: decode ordered frames for the UI to paint.
//!
//! The mirror of [`crate::HostSession`]. The transport delivers encoded
//! frames in order; the platform decoder turns them into BGRA pictures. A
//! `DecodeRejected` frame is skipped — the decoder has not seen a keyframe
//! yet or the frame is corrupt — while `Unsupported` ends the loop so the
//! UI can name the missing codec instead of showing a black screen.
//!
//! The loop takes a `next` closure rather than a
//! [`skywalk::VideoSubscription`] directly so tests can feed vectors. UI
//! callers pass `|timeout| subscription.recv_timeout(timeout)`.
// trace: records every ignored failure

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use skywalk::{EncodedFrame, FrameRole, FrameTiming};

use crate::error::Error;
use crate::frame::RawFrame;
use crate::pump::VideoDecoder;

/// What the controller did with one encoded frame.
#[derive(Debug)]
pub enum ControllerOutput {
    Decoded(DecodedFrame),
    Skipped,
}

/// A decoded picture with the source its encoded frame attested: topology
/// display id and revision. Viewers map pointer input by this id instead
/// of guessing from picture dimensions.
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub frame: RawFrame,
    pub display_id: u64,
    pub revision: u64,
    pub role: FrameRole,
    pub timing: FrameTiming,
    pub hardware: Option<bool>,
    pub recoveries: u64,
}

/// Decoder for one controlling session.
pub struct ControllerVideo<D> {
    decoder: D,
    decoded: u64,
    skipped: u64,
    live: Option<(u64, u64, u64)>,
    refined: bool,
    hardware: Option<bool>,
    recovering: bool,
    recoveries: u64,
}

impl<D: VideoDecoder> ControllerVideo<D> {
    pub fn new(decoder: D) -> Self {
        Self {
            decoder,
            decoded: 0,
            skipped: 0,
            live: None,
            refined: false,
            hardware: None,
            recovering: false,
            recoveries: 0,
        }
    }

    /// Decodes one frame. `DecodeRejected` becomes `Skipped`; any other
    /// error is returned so the caller can report it.
    pub fn push(&mut self, frame: &EncodedFrame) -> Result<ControllerOutput, Error> {
        let source = (frame.display_id, frame.revision);
        let still = frame.role == FrameRole::Still;
        let result = if still {
            // A refinement is independently decodable, even on a live AV1 stream.
            if frame.codec != skywalk::VideoCodec::Av1
                || !frame.keyframe
                || !self.live.is_some_and(|(id, revision, changed)| {
                    source == (id, revision) && frame.timestamp_us >= changed
                })
            {
                self.skipped += 1;
                return Ok(ControllerOutput::Skipped);
            }
            crate::still::decode_i444(&frame.payload)
                .map(|decoded| decoded.with_timestamp(frame.timestamp_us))
        } else {
            self.decoder.decode(frame)
        };
        match result {
            Ok(picture) => {
                self.decoded += 1;
                if still {
                    self.refined = true;
                } else {
                    self.hardware = self.decoder.hardware(frame.codec);
                    if self.recovering && frame.keyframe {
                        self.recoveries += 1;
                        self.recovering = false;
                    }
                    if frame.role == FrameRole::Changed
                        || self
                            .live
                            .is_none_or(|(id, revision, _)| source != (id, revision))
                    {
                        self.live = Some((source.0, source.1, frame.timestamp_us));
                        self.refined = false;
                    } else if self.refined {
                        // Advance codec references without replacing sharper text.
                        return Ok(ControllerOutput::Skipped);
                    }
                }
                Ok(ControllerOutput::Decoded(DecodedFrame {
                    frame: picture,
                    display_id: frame.display_id,
                    revision: frame.revision,
                    role: frame.role,
                    timing: frame.timing,
                    hardware: self.hardware,
                    recoveries: self.recoveries,
                }))
            }
            Err(Error::DecodeRejected(reason)) => {
                if !still {
                    self.recovering = true;
                    if frame.role == FrameRole::Changed {
                        self.live = None;
                        self.refined = false;
                    }
                }
                self.skipped += 1;
                tracing::debug!(
                    target: skywalk::trace::DECODE,
                    reason,
                    keyframe = frame.keyframe,
                    skipped = self.skipped,
                    "a picture could not be decoded and was skipped"
                );
                Ok(ControllerOutput::Skipped)
            }
            Err(error) => Err(error),
        }
    }

    pub fn decoded(&self) -> u64 {
        self.decoded
    }

    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}

/// Pulls encoded frames until `stop` is set, decodes each, and hands BGRA
/// pictures with their attested source to `paint`.
///
/// `paint` runs on the caller's thread; it must copy or hand off the pixels
/// without blocking the loop for long.
pub fn serve_controller<D, N>(
    next: &mut N,
    controller: &mut ControllerVideo<D>,
    stop: &AtomicBool,
    mut paint: impl FnMut(&DecodedFrame),
) -> Result<(), Error>
where
    D: VideoDecoder,
    N: FnMut(Duration) -> Option<EncodedFrame>,
{
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(frame) = next(Duration::from_millis(200)) else {
            continue;
        };
        let output = controller.push(&frame).inspect_err(|error| {
            tracing::warn!(
                target: skywalk::trace::DECODE,
                failure = skywalk::trace::Failure::failure_name(error),
                reason = skywalk::trace::Failure::failure_reason(error),
                "the decoder failed: the picture stops"
            );
        })?;
        match output {
            ControllerOutput::Decoded(decoded) => paint(&decoded),
            ControllerOutput::Skipped => {}
        }
    }
}
