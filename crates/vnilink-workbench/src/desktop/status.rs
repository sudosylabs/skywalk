// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! How the picture is doing, in words: what is wrong with it now, and its details. The
//! wording is the one the desktop's picture details have always used.

use vnilink::VideoCodec;
use vnilink_app::{FfiAdaptationReason, FfiCondition, FfiDesktopMediaStatus, FfiRateLimit};

/// The picture's media status and the codec it is sent in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureStatus {
    pub media: FfiDesktopMediaStatus,
    /// The codec's wire id.
    pub codec: u8,
}

impl PictureStatus {
    /// What is most wrong with the picture now, beside the session bar; a relay isn't wrong.
    pub fn condition(&self, name: &str) -> Option<String> {
        self.media
            .conditions
            .iter()
            .find(|condition| **condition != FfiCondition::RelayPath)
            .map(|condition| condition_text(*condition, name))
    }

    /// The picture details, as label and value.
    pub fn details(&self, name: &str) -> Vec<(&'static str, String)> {
        let media = &self.media;
        let relayed = media.conditions.contains(&FfiCondition::RelayPath);
        let software = media.conditions.contains(&FfiCondition::DecoderSoftware);
        let codec = match VideoCodec::from_wire_id(self.codec) {
            Some(VideoCodec::H264) => "H.264",
            Some(VideoCodec::H265) => "HEVC",
            Some(VideoCodec::Vp8) => "VP8",
            Some(VideoCodec::Vp9) => "VP9",
            Some(VideoCodec::Av1) => "AV1",
            None => "Unknown",
        };
        let decoder = if software { "software" } else { "hardware" };
        let mut rows = vec![
            (
                "Path",
                if relayed { "Through a relay" } else { "Direct" }.to_owned(),
            ),
            ("Frame rate", format!("{} fps", media.received_fps)),
            ("Round trip", format!("{} ms", media.rtt_ms)),
            ("Bandwidth", bitrate_text(media.received_kbps)),
            ("Codec", format!("{codec} · {decoder}")),
        ];
        let quality = quality_text(media, name);
        if !quality.is_empty() {
            rows.push(("Quality", quality));
        }
        rows
    }
}

fn bitrate_text(kbps: u32) -> String {
    match kbps >= 1000 {
        true => format!("{:.1} Mb/s", f64::from(kbps) / 1000.),
        false => format!("{kbps} kb/s"),
    }
}

/// Why the quality is lowered, or what holds the bitrate where it is; empty when nothing does.
fn quality_text(media: &FfiDesktopMediaStatus, name: &str) -> String {
    match media.reason {
        FfiAdaptationReason::NetworkPressure => return "Lowered for the network".to_owned(),
        FfiAdaptationReason::ReceiverPressure => {
            return "Lowered: this computer is behind".to_owned();
        }
        FfiAdaptationReason::EncoderPressure => return format!("Lowered: {name} is behind"),
        FfiAdaptationReason::Recovering => return "Improving".to_owned(),
        FfiAdaptationReason::WarmingUp
        | FfiAdaptationReason::Stable
        | FfiAdaptationReason::Idle => {}
    }
    match media.limit {
        FfiRateLimit::Setting => "At your bandwidth limit".to_owned(),
        FfiRateLimit::Relay => "Limited by the relay".to_owned(),
        FfiRateLimit::Network => "Limited by the network".to_owned(),
        FfiRateLimit::Encoder => format!("Limited by {name}"),
        FfiRateLimit::Receiver => "Limited by this computer".to_owned(),
        FfiRateLimit::None => String::new(),
    }
}

fn condition_text(condition: FfiCondition, name: &str) -> String {
    match condition {
        FfiCondition::LinkBlackout => format!("No picture from {name}"),
        FfiCondition::RelayBacklog => "Relayed connection is delayed".to_owned(),
        FfiCondition::LinkCongestion => "Slow network: lowered quality".to_owned(),
        FfiCondition::LinkLoss => "Network is losing data".to_owned(),
        FfiCondition::HostSecureDesktop => format!("{name} is on a sign-in or admin prompt"),
        FfiCondition::EncoderSlow => format!("{name} can’t encode fast enough"),
        FfiCondition::DecoderSlow => "This computer can’t decode fast enough".to_owned(),
        FfiCondition::DecoderRecovering => "Picture recovering from a decoding error".to_owned(),
        FfiCondition::EncoderSoftware => format!("{name} is encoding in software"),
        FfiCondition::DecoderSoftware => "This computer is decoding in software".to_owned(),
        FfiCondition::RelayPath => "Connected through a relay".to_owned(),
    }
}

/// A status for the `--remote live` sample.
pub fn sample() -> PictureStatus {
    PictureStatus {
        media: FfiDesktopMediaStatus {
            reason: FfiAdaptationReason::Stable,
            received_kbps: 12_400,
            received_fps: 60,
            receiver_queue_ms: 2,
            host_queue_ms: 3,
            send_loss_per_mille: 0,
            rtt_ms: 18,
            decode_us: 2100,
            encode_us: 3900,
            capture_us: 1800,
            limit: FfiRateLimit::None,
            conditions: Vec::new(),
        },
        codec: VideoCodec::H265.wire_id(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_say_the_path_rates_codec_and_what_holds_the_quality() {
        let mut status = sample();
        status.media.conditions = vec![FfiCondition::RelayPath, FfiCondition::DecoderSoftware];
        status.media.limit = FfiRateLimit::Encoder;
        status.media.received_kbps = 800;
        assert_eq!(
            (status.details("Studio Mac"), status.condition("Studio Mac")),
            (
                vec![
                    ("Path", "Through a relay".to_owned()),
                    ("Frame rate", "60 fps".to_owned()),
                    ("Round trip", "18 ms".to_owned()),
                    ("Bandwidth", "800 kb/s".to_owned()),
                    ("Codec", "HEVC · software".to_owned()),
                    ("Quality", "Limited by Studio Mac".to_owned()),
                ],
                Some("This computer is decoding in software".to_owned()),
            )
        );
    }
}
