// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! How the picture is doing, in words: what is wrong with it now, and its details. The
//! wording is the one the desktop's picture details have always used.

use vnilink_app::domain::VideoCodec;
use vnilink_app::{FfiAdaptationReason, FfiCondition, FfiDesktopMediaStatus, FfiRateLimit};

use crate::language::Messages;

/// The picture's media status and the codec it is sent in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureStatus {
    pub media: FfiDesktopMediaStatus,
    /// The codec's wire id.
    pub codec: u8,
}

impl PictureStatus {
    /// What is most wrong with the picture now, beside the session bar; a relay isn't wrong.
    pub fn condition(&self, name: &str, words: &Messages) -> Option<String> {
        self.media
            .conditions
            .iter()
            .find(|condition| **condition != FfiCondition::RelayPath)
            .map(|condition| condition_text(*condition, name, words))
    }

    /// The picture details, as label and value.
    pub fn details(&self, name: &str, words: &Messages) -> Vec<(String, String)> {
        let media = &self.media;
        let relayed = media.conditions.contains(&FfiCondition::RelayPath);
        let software = media.conditions.contains(&FfiCondition::DecoderSoftware);
        let codec = match VideoCodec::from_wire_id(self.codec) {
            Some(VideoCodec::H264) => "H.264".to_owned(),
            Some(VideoCodec::H265) => "HEVC".to_owned(),
            Some(VideoCodec::Vp8) => "VP8".to_owned(),
            Some(VideoCodec::Vp9) => "VP9".to_owned(),
            Some(VideoCodec::Av1) => "AV1".to_owned(),
            None => words.picture_unknown(),
        };
        let decoder = match media.decoder_hardware {
            Some(true) => words.picture_hardware(),
            Some(false) => words.picture_software(),
            None if software => words.picture_software(),
            None => words.picture_unknown(),
        };
        let mut rows = vec![
            (
                words.picture_path(),
                if relayed {
                    words.picture_relayed()
                } else {
                    words.picture_direct()
                },
            ),
            (
                words.picture_rate(),
                words.picture_fps(media.received_fps.to_string()),
            ),
            (
                words.picture_round_trip(),
                words.picture_rtt(media.rtt_ms.to_string()),
            ),
            (
                words.picture_bandwidth(),
                bitrate_text(media.received_kbps, words),
            ),
            (words.picture_codec(), words.picture_decoder(codec, decoder)),
        ];
        let quality = quality_text(media, name, words);
        if !quality.is_empty() {
            rows.push((words.picture_quality(), quality));
        }
        rows
    }
}

fn bitrate_text(kbps: u32, words: &Messages) -> String {
    match kbps >= 1000 {
        true => words.picture_mbps(format!("{:.1}", f64::from(kbps) / 1000.)),
        false => words.picture_kbps(kbps.to_string()),
    }
}

/// Why the quality is lowered, or what holds the bitrate where it is; empty when nothing does.
fn quality_text(media: &FfiDesktopMediaStatus, name: &str, words: &Messages) -> String {
    match media.reason {
        FfiAdaptationReason::NetworkPressure => return words.picture_network_pressure(),
        FfiAdaptationReason::ReceiverPressure => {
            return words.picture_receiver_pressure();
        }
        FfiAdaptationReason::EncoderPressure => return words.picture_encoder_pressure(name),
        FfiAdaptationReason::Recovering => return words.picture_recovering(),
        FfiAdaptationReason::WarmingUp
        | FfiAdaptationReason::Stable
        | FfiAdaptationReason::Idle => {}
    }
    match media.limit {
        FfiRateLimit::Setting => words.picture_limit_setting(),
        FfiRateLimit::Relay => words.picture_limit_relay(),
        FfiRateLimit::Network => words.picture_limit_network(),
        FfiRateLimit::Encoder => words.picture_limit_encoder(name),
        FfiRateLimit::Receiver => words.picture_limit_receiver(),
        FfiRateLimit::None => String::new(),
    }
}

fn condition_text(condition: FfiCondition, name: &str, words: &Messages) -> String {
    match condition {
        FfiCondition::LinkBlackout => words.picture_link_blackout(name),
        FfiCondition::RelayBacklog => words.picture_relay_backlog(),
        FfiCondition::LinkCongestion => words.picture_link_congestion(),
        FfiCondition::LinkLoss => words.picture_link_loss(),
        FfiCondition::HostSecureDesktop => words.picture_host_secure_desktop(name),
        FfiCondition::EncoderSlow => words.picture_encoder_slow(name),
        FfiCondition::DecoderSlow => words.picture_decoder_slow(),
        FfiCondition::DecoderRecovering => words.picture_decoder_recovering(),
        FfiCondition::EncoderSoftware => words.picture_encoder_software(name),
        FfiCondition::DecoderSoftware => words.picture_decoder_software(),
        FfiCondition::RelayPath => words.picture_relay_path(),
    }
}

/// A status for the `--remote live` sample.
pub fn sample() -> PictureStatus {
    PictureStatus {
        media: FfiDesktopMediaStatus {
            decoder_hardware: None,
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
        let words = crate::language::english_catalog();
        let rows: Vec<_> = status
            .details("Studio Mac", &words)
            .into_iter()
            .map(|(label, value)| (label, value.replace(['\u{2068}', '\u{2069}'], "")))
            .collect();
        assert_eq!(
            (rows, status.condition("Studio Mac", &words)),
            (
                vec![
                    ("Path".to_owned(), "Through a relay".to_owned()),
                    ("Frame rate".to_owned(), "60 fps".to_owned()),
                    ("Round trip".to_owned(), "18 ms".to_owned()),
                    ("Bandwidth".to_owned(), "800 kb/s".to_owned()),
                    ("Codec".to_owned(), "HEVC · software".to_owned()),
                    ("Quality".to_owned(), "Limited by Studio Mac".to_owned()),
                ],
                Some("This computer is decoding in software".to_owned()),
            )
        );
    }
}
