// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Pace generated pictures independently of the reader. Both engines use
//! the same monotonic clock. No device, screen or network setup is required.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use vnilink::audio::{AudioKind, AudioSource};
use vnilink::{EncodedFrame, RemoteAudioService, RemoteCameraService, ServiceKind};
#[cfg(target_os = "linux")]
use vnilink_linux::LinuxDecoder as Decoder;
#[cfg(target_os = "macos")]
use vnilink_macos::MacDecoder as Decoder;
use vnilink_media::{measure, CameraRate, EncodeParams, RawFrame, VideoDecoder, VideoEncoder};
use vnilink_testkit::audio::{self, StandInAudio};
use vnilink_testkit::bench::{Better, Report};
use vnilink_testkit::camera::{config, StandInCameras};
use vnilink_testkit::relay::LocalRelay;
use vnilink_testkit::Pair;
#[cfg(windows)]
use vnilink_windows::WindowsDecoder as Decoder;

const WIDTH: u16 = 1280;
const HEIGHT: u16 = 720;
const FPS: u8 = 30;
const PICTURES: usize = 360;

fn encoder(target: u32) -> impl VideoEncoder {
    #[cfg(target_os = "linux")]
    let encoder = vnilink_linux::LinuxEncoder::open(
        vnilink::VideoCodec::H264,
        WIDTH,
        HEIGHT,
        FPS,
        target,
        false,
        vnilink::YuvMatrix::Bt709,
    );
    #[cfg(target_os = "macos")]
    let encoder = vnilink_macos::MacEncoder::open_camera(WIDTH, HEIGHT, FPS, target);
    #[cfg(windows)]
    let encoder = vnilink_windows::WindowsEncoder::open(
        WIDTH,
        HEIGHT,
        FPS,
        target,
        vnilink::YuvMatrix::Bt709,
    );
    encoder.expect("a native H.264 encoder")
}

pub(super) fn run(kbps: u32, fixed: bool, with_audio: bool) {
    assert!((250..=100_000).contains(&kbps), "rate in kbit/s");
    let mode = if fixed { "fixed" } else { "adaptive" };
    let mix = if with_audio { "-audio" } else { "" };
    let mut report = Report::new(&format!("camera-{mode}{mix}-{kbps}"));
    let relay = LocalRelay::start();
    let link = relay.limited(Duration::from_millis(10), Some(u64::from(kbps) * 125));
    let pair = Pair::relayed(link.url(), Default::default(), Default::default());
    let factory = Arc::new(StandInCameras::default());
    pair.host
        .core
        .set_camera_factory(Some(factory.clone()))
        .unwrap();
    pair.host
        .core
        .set_service_sharing(ServiceKind::Camera, true)
        .unwrap();
    let sounds = with_audio.then(|| {
        let sounds = Arc::new(StandInAudio::default());
        pair.host
            .core
            .set_audio_factory(Some(sounds.clone()))
            .unwrap();
        pair.host
            .core
            .set_service_sharing(ServiceKind::SystemAudio, true)
            .unwrap();
        sounds
    });
    let connection = pair.connect_services();
    let audio = sounds.map(|sounds| {
        let owner = pair.attach(&connection, ServiceKind::SystemAudio);
        let stream = pair
            .controller
            .core
            .open_audio_service(owner.id, owner.generation, audio::config(AudioKind::System))
            .unwrap();
        (sounds.latest(AudioKind::System), stream)
    });
    let mut config = config();
    config.width = WIDTH;
    config.height = HEIGHT;
    let camera = pair.controller.open_camera(&connection, config).unwrap();
    let source = factory.latest();
    let mut rate = if fixed {
        CameraRate::new(FPS)
    } else {
        CameraRate::for_source(FPS, &source)
    };
    let mut encoder = encoder(rate.bitrate_bps());
    let mut sent = Vec::new();
    let mut owed = false;
    let start = Instant::now();
    let (received, drops, sound) = std::thread::scope(|scope| {
        let sound =
            audio.map(|(source, stream)| scope.spawn(move || sound_samples(source, stream, start)));
        let receiving = scope.spawn(move || receive(camera, start));
        for index in 0..PICTURES {
            let due = Duration::from_secs(index as u64) / u32::from(FPS);
            std::thread::sleep(due.saturating_sub(start.elapsed()));
            let raw = pattern(index as u64);
            let at = Instant::now();
            let sample = if fixed {
                // Keep the full-size keyframe and original target. Count
                // encoder skips separately so the control can finish too.
                let force = source.take_keyframe_request() || owed;
                let params = EncodeParams {
                    force_keyframe: force,
                    recovery: false,
                    bitrate_bps: CameraRate::MAX_BPS,
                    frame_rate: FPS,
                };
                match encoder.encode(&raw, &params) {
                    Err(error) if error.is_dropped() => {
                        owed = force;
                        None
                    }
                    result => {
                        owed = false;
                        Some(result.expect("encode fixed-rate picture"))
                    }
                }
            } else {
                rate.encode(&mut encoder, &source, &raw, at)
                    .expect("encode generated picture")
            };
            let Some(sample) = sample else {
                sent.push((at, rate.bitrate_bps(), 0));
                continue;
            };
            sent.push((at, rate.bitrate_bps(), sample.bytes().len()));
            source
                .publish(
                    EncodedFrame::h264(
                        sample.keyframe(),
                        raw.timestamp_us(),
                        sample.bytes().to_vec(),
                    )
                    .unwrap()
                    .with_captured_at(at),
                )
                .unwrap();
        }
        let (received, drops) = receiving.join().unwrap();
        (received, drops, sound.map(|worker| worker.join().unwrap()))
    });
    if let Some(sound) = sound {
        sound.record(&mut report);
    }
    let counts = source.camera_counts();
    assert!(!received.is_empty(), "the viewer decoded no pictures");
    let mut delays = Vec::new();
    let mut warm = Vec::new();
    let mut quality = Vec::new();
    for &Received { index, done, score } in &received {
        let delay = done.duration_since(sent[index].0).as_secs_f64() * 1000.;
        delays.push(delay);
        if index >= 120 {
            warm.push(delay);
            quality.extend(score);
        }
    }
    report.observe(json!({
        "sender":counts, "relay_bytes":relay.carried(),
        "capture_us_bps_bytes":sent.iter().map(|(at,target,bytes)| (at.duration_since(start).as_micros(),target,bytes)).collect::<Vec<_>>(),
        "index_decoded_us_psnr":received.iter().map(|r| (r.index,r.done.duration_since(start).as_micros(),r.score)).collect::<Vec<_>>()
    }));
    report.record("decoded", received.len() as f64, "pictures", Better::Higher);
    report.record(
        "encoder skips",
        sent.iter().filter(|(_, _, bytes)| *bytes == 0).count() as f64,
        "pictures",
        Better::Lower,
    );
    report.record(
        "sender drops",
        counts.dropped as f64,
        "pictures",
        Better::Lower,
    );
    report.record("receiver drops", drops as f64, "pictures", Better::Lower);
    report.record(
        "warm decoded",
        warm.len() as f64,
        "pictures",
        Better::Higher,
    );
    for (name, samples) in [("capture to decode", delays), ("after four seconds", warm)] {
        if samples.is_empty() {
            continue;
        }
        let mut samples = samples;
        for p in [50, 95, 100] {
            report.record(
                &format!("{name} p{p}"),
                super::percentile_ms(&mut samples, p),
                "ms",
                Better::Lower,
            );
        }
    }
    if !quality.is_empty() {
        report.record(
            "warm median RGB PSNR",
            super::percentile_ms(&mut quality, 50),
            "dB",
            Better::Higher,
        );
    }
    report.finish();
}

const PACKETS: u32 = PICTURES as u32 * 50 / FPS as u32;
const PERIOD: Duration = Duration::from_millis(20);

struct Sound {
    arrivals: Vec<(u64, Duration)>,
    dropped: u64,
    evicted: u64,
}

/// Keep the audio clock independent of encoding and decoding. Use the
/// scheduled time, so delays on the publishing thread count too.
fn sound_samples(source: Arc<AudioSource>, stream: RemoteAudioService, start: Instant) -> Sound {
    let mut encoder = audio::encoder();
    let mut sent = 0;
    let mut arrivals = Vec::new();
    let end = start + PERIOD * PACKETS + Duration::from_secs(2);
    while Instant::now() < end && arrivals.len() < PACKETS as usize && !stream.is_cancelled() {
        while sent < PACKETS && start.elapsed() >= PERIOD * sent {
            source
                .publish(audio::packet(&mut encoder))
                .expect("publish system sound");
            sent += 1;
        }
        while let Some((at, packet)) = stream.try_recv_timed() {
            let due = start + PERIOD * u32::try_from(packet.sequence).unwrap();
            arrivals.push((packet.sequence, at.saturating_duration_since(due)));
        }
        if arrivals.len() < PACKETS as usize {
            let next = if sent < PACKETS {
                start + PERIOD * sent
            } else {
                end
            };
            stream.wait(next.saturating_duration_since(Instant::now()));
        }
    }
    assert_eq!(sent, PACKETS, "the audio source ran to completion");
    stream.close();
    Sound {
        arrivals,
        dropped: source.dropped(),
        evicted: stream.lagged(),
    }
}

impl Sound {
    fn record(self, report: &mut Report) {
        report.record(
            "audio received",
            self.arrivals.len() as f64,
            "packets",
            Better::Higher,
        );
        report.record(
            "audio sender drops",
            self.dropped as f64,
            "packets",
            Better::Lower,
        );
        report.record(
            "audio receiver evictions",
            self.evicted as f64,
            "packets",
            Better::Lower,
        );
        for (name, count) in [("opening audio", 150), ("all audio", u64::from(PACKETS))] {
            let mut delays: Vec<_> = self
                .arrivals
                .iter()
                .filter(|(sequence, _)| *sequence < count)
                .map(|(_, elapsed)| elapsed.as_secs_f64() * 1000.)
                .collect();
            report.record(
                &format!("{name} missing"),
                (count as usize - delays.len()) as f64,
                "packets",
                Better::Lower,
            );
            if delays.is_empty() {
                continue;
            }
            for p in [50, 95, 100] {
                report.record(
                    &format!("{name} p{p}"),
                    super::percentile_ms(&mut delays, p),
                    "ms",
                    Better::Lower,
                );
            }
        }
        report.observe(json!({"audio_sequence_delay_us":self.arrivals.iter().map(|(seq,delay)|(*seq,delay.as_micros())).collect::<Vec<_>>()}));
    }
}

struct Received {
    index: usize,
    done: Instant,
    score: Option<f64>,
}

fn receive(camera: RemoteCameraService, start: Instant) -> (Vec<Received>, u64) {
    let mut decoder = Decoder::new();
    let mut received = Vec::new();
    // Allow two seconds for pictures still in transit after the last send.
    while start.elapsed() < Duration::from_secs(14) && !camera.is_cancelled() {
        let Some(frame) = camera.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        let decoded = decoder.decode(&frame).expect("a decodable picture");
        let done = Instant::now();
        let index = frame.timestamp_us / 33_333;
        // Sample image quality after timing decode. The readback and
        // comparison can still affect the next picture.
        let score = index
            .is_multiple_of(10)
            .then(|| measure::psnr(&pattern(index), &decoded));
        received.push(Received {
            index: index as usize,
            done,
            score,
        });
        if index as usize == PICTURES - 1 {
            break;
        }
    }
    let drops = camera.lagged();
    camera.close();
    (received, drops)
}

/// Pan a page with repeatable sensor noise. A static image eventually
/// compresses to a few bytes and stops exercising the sender queue.
fn pattern(index: u64) -> RawFrame {
    let page = measure::text_page(WIDTH, HEIGHT, index);
    let mut pixels = page.pixels().to_vec();
    pixels.rotate_left((index as usize * 3 % usize::from(HEIGHT)) * page.stride());
    let mut seed = (index as u32 + 1).wrapping_mul(0x9e3779b9);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let noise = (seed & 31) as i8 - 16;
        for channel in &mut pixel[..3] {
            *channel = channel.saturating_add_signed(noise);
        }
    }
    RawFrame::bgra(WIDTH, HEIGHT, page.timestamp_us(), pixels).unwrap()
}
