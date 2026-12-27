// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! On Linux, Windows or macOS set SKYWALK_BENCH_CAMERA_KBPS for a local relay
//! capped at that many kbit/s with 40 ms of added round-trip delay.
//! A generated 720p page exercises the platform encoder and decoder.
//! Set SKYWALK_BENCH_CAMERA_FIXED=1 to compare the original 4 Mbit/s rate.
//! Add SKYWALK_BENCH_CAMERA_AUDIO=1 to start synthetic system sound first
//! and measure the first three seconds of audio separately from the full run.
//!
//! For one live capture, build the Linux or Windows agent with native-probes
//! and pass --camera with the exact local device name. For a sustained run
//! use --camera-90s instead (the local agent stops capture after 94 seconds).
//! On macOS, pair as usual and
//! set SKYWALK_BENCH_NATIVE=1. The receiver decodes for 8 or 90 seconds and
//! retains only timing, payload sizes and counts. Set
//! SKYWALK_BENCH_CAMERA_PREFLIGHT=1 to run the application's H.264 check
//! before opening the camera. Its cost is reported separately.
//!
//! How quickly the Camera service brings the host's pictures to the
//! viewer on this computer: each picture's time from the camera to the
//! viewer at 30 a second, at a typical and a large size, and how many
//! arrive.
//!
//! With `--peer` the camera is the test agent's on another computer. Each
//! picture carries the agent's clock when it was sent, converted to this
//! computer's clock with the offset estimated just before each run
//! (`peer::ClockOffset`); a picture's time across is then known within half
//! the estimate's fastest round trip, which the run records with its peer.

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "camera/rate.rs"]
mod rate;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use skywalk::{EncodedFrame, ServiceKind};
use skywalk_testkit::bench::{Better, Report};
use skywalk_testkit::camera::{config, CameraHost};
use skywalk_testkit::peer::{clock, ClockOffset, Remote};

const PICTURES: u64 = 150;
/// Questions of the agent's time behind each offset estimate.
const PINGS: usize = 20;
/// How long the agent may take to send its pictures.
const SEND_WAIT: Duration = Duration::from_secs(60);

/// Sends `PICTURES` of `bytes` each at 30 a second; their latencies and
/// how many arrived.
fn stream(host: &CameraHost, bytes: usize) -> (Vec<Duration>, usize) {
    let camera = host.open(config()).unwrap();
    let source = host.cameras.latest();
    let mut latency = Vec::new();
    for index in 0..PICTURES {
        let sent = Instant::now();
        // A keyframe every second, and whenever the host asks for one, as
        // the cameras' own encoders do.
        let keyframe = index % 30 == 0 || source.take_keyframe_request();
        source
            .publish(EncodedFrame::h264(keyframe, index, vec![7; bytes]).unwrap())
            .unwrap();
        if camera.recv_timeout(Duration::from_millis(500)).is_some() {
            latency.push(sent.elapsed());
        }
        std::thread::sleep(Duration::from_millis(33).saturating_sub(sent.elapsed()));
    }
    camera.close();
    // The camera is one viewer's at a time; the host lets it go after the close.
    skywalk_testkit::wait_for(
        "the host to release the camera",
        Duration::from_secs(10),
        || {
            host.pair
                .host
                .core
                .hosted_services()
                .ok()?
                .is_empty()
                .then_some(())
        },
    );
    let arrived = latency.len();
    (latency, arrived)
}

/// Opens the agent's camera, which sends `PICTURES` of `bytes` each at 30
/// a second stamped with its clock; their latencies on this computer's
/// clock and how many arrived.
fn stream_from(
    remote: &mut Remote,
    offset: &ClockOffset,
    bytes: usize,
    report: &mut Report,
    name: &str,
) -> (Vec<f64>, usize) {
    remote
        .host
        .start(
            "camera",
            json!({ "pictures": PICTURES, "bytes": bytes, "fps": 30 }),
        )
        .expect("the camera scenario");
    let endpoint = remote.host.endpoint().to_owned();
    let connection = remote
        .suite
        .connect_services_to(&endpoint)
        .expect("a services connection to the agent");
    let opening = Instant::now();
    let owner = remote
        .suite
        .core
        .attach_controller_service(connection.id, connection.generation, ServiceKind::Camera)
        .expect("a camera service");
    let camera = remote
        .suite
        .core
        .open_camera_service(owner.id, owner.generation, config())
        .expect("the agent's camera");
    let monitor = remote.monitor(connection.id, format!("camera-{bytes}"));
    let camera = Arc::new(camera);
    let done = Arc::new(AtomicBool::new(false));
    let receiving = {
        let (camera, done, offset) = (Arc::clone(&camera), Arc::clone(&done), *offset);
        std::thread::spawn(move || {
            let mut latency = Vec::new();
            let mut read_ms = Vec::new();
            let mut received = Vec::new();
            while !done.load(Ordering::Acquire) {
                if let Some(frame) = camera.recv_timeout(Duration::from_millis(20)) {
                    // The stamp is the agent's clock when it sent the picture.
                    // Signed: within the clock's error a time may come out
                    // below zero, and is kept as it came out.
                    let at = Instant::now();
                    let arrived = clock::us_at(at) as f64;
                    read_ms.push(at.duration_since(opening).as_secs_f64() * 1e3);
                    let sent = offset.suite_us(frame.timestamp_us) as f64;
                    received.push((
                        frame.timestamp_us,
                        clock::us_at(at),
                        frame.timing.host_us,
                        frame.timing.queued_us,
                    ));
                    latency.push((arrived - sent) / 1e3);
                }
            }
            (latency, read_ms, received)
        })
    };
    let sent = remote.host.wait("sent", SEND_WAIT);
    // The last pictures are on their way.
    std::thread::sleep(Duration::from_millis(500));
    done.store(true, Ordering::Release);
    let (latency, read_ms, received) = receiving.join().expect("the receiving thread");
    remote.measured(monitor);
    report.record(
        &format!("{name} receive queue drops"),
        camera.lagged() as f64,
        "pictures",
        Better::Lower,
    );
    camera.close();
    let trace = remote.host.wait("trace", SEND_WAIT).expect("camera trace");
    report.observe(json!({"picture_bytes":bytes, "offset_us":offset.offset_us,
        "sender":trace, "stamp_read_host_queue_us":received}));
    remote
        .suite
        .core
        .disconnect_session(connection.id)
        .expect("the connection ends");
    let records = remote.host.stop().expect("the scenario ends");
    let sent = sent.unwrap_or_else(|error| {
        panic!(
            "the agent did not send its pictures: {error}\nthe agent recorded:\n{}",
            records.join("\n")
        )
    });
    assert_eq!(
        sent["sent"], PICTURES,
        "the agent sent every picture: {sent}"
    );
    if let Some(first) = read_ms.first() {
        report.record(
            &format!("{name} attach to first read"),
            *first,
            "ms",
            Better::Lower,
        );
        if let Some(gap) = read_ms
            .windows(2)
            .map(|p| p[1] - p[0])
            .max_by(f64::total_cmp)
        {
            report.record(
                &format!("{name} longest read gap"),
                gap,
                "ms",
                Better::Lower,
            );
        }
        report.observe(json!({"picture_bytes":bytes,"read_since_attach_ms":read_ms}));
    }
    let arrived = latency.len();
    (latency, arrived)
}

/// The `percent` percentile of `samples`, in ms, which may be below zero
/// within a clock's error; zero for none.
fn percentile_ms(samples: &mut [f64], percent: usize) -> f64 {
    samples.sort_by(f64::total_cmp);
    if samples.is_empty() {
        return 0.0;
    }
    samples[(samples.len() * percent / 100).min(samples.len() - 1)]
}

/// Only a local command-line selection on the agent can expose a live
/// device. Decode each picture in memory and retain timings alone.
#[cfg(target_os = "macos")]
fn native(mut remote: Remote) {
    use skywalk_media::VideoDecoder;
    let mut report = Report::new("camera-native");
    let preflight =
        (std::env::var("SKYWALK_BENCH_CAMERA_PREFLIGHT").as_deref() == Ok("1")).then(|| {
            let start = Instant::now();
            skywalk_macos::probe_h264().expect("H.264 preflight");
            start.elapsed()
        });
    let before = remote.host.clock_offset(PINGS).expect("agent clock");
    let facts = remote
        .host
        .start("camera-live", json!({}))
        .expect("owner-selected camera");
    use skywalk_testkit::peer::agent::CameraRun;
    let run = if facts["seconds"] == CameraRun::Sustained.duration().as_secs() {
        CameraRun::Sustained
    } else {
        CameraRun::Short
    };
    let connection = remote
        .suite
        .connect_services_to(remote.host.endpoint())
        .expect("camera connection");
    let opening = Instant::now();
    let camera = remote
        .suite
        .open_camera(&connection, skywalk_testkit::peer::camera_request())
        .expect("open live camera");
    let opened = opening.elapsed();
    let negotiated_fps = camera.config().fps;
    let feedback = camera
        .trace_feedback()
        .expect("viewer acknowledgement trace");
    let monitor = remote.monitor(connection.id, "camera-live");
    let mut decoder = skywalk_macos::MacDecoder::new();
    let mut received = Vec::new();
    let mut decoded = Vec::new();
    let mut first = None;
    let start = Instant::now();
    while start.elapsed() < run.duration() && !camera.is_cancelled() {
        let Some(frame) = camera.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        let at = clock::now_us();
        let picture = decoder.decode(&frame).expect("decode live H.264");
        let done = clock::now_us();
        first.get_or_insert((opening.elapsed(), done.saturating_sub(at)));
        received.push((
            frame.timestamp_us,
            at,
            frame.timing.host_us,
            frame.timing.queued_us,
        ));
        decoded.push((frame.timestamp_us, done, picture.native_picture().is_some()));
    }
    let elapsed = start.elapsed();
    remote.measured(monitor);
    camera.close();
    let trace = remote
        .host
        .wait("trace", Duration::from_secs(10))
        .expect("camera trace");
    remote.suite.core.disconnect_session(connection.id).unwrap();
    remote.host.stop().expect("stop camera");
    let after = remote.host.clock_offset(PINGS).expect("agent clock");
    let feedback: Vec<_> = feedback
        .try_iter()
        .map(|event| {
            json!({
                "seq": event.sequence,
                "received_us": clock::us_at(event.received),
                "writing_us": clock::us_at(event.writing),
                "submitted_us": clock::us_at(event.submitted),
                "lost_packets": event.lost_packets
            })
        })
        .collect();
    report.against(remote.bench_peer_timed(before.bound_us(&after)));
    assert!(
        elapsed >= run.duration(),
        "live capture ended early after {elapsed:?}"
    );
    let (first, decode_us) = first.expect("live camera pictures");
    report.record(
        "first decoded",
        first.as_secs_f64() * 1000.,
        "ms",
        Better::Lower,
    );
    report.record(
        "service open",
        opened.as_secs_f64() * 1000.,
        "ms",
        Better::Lower,
    );
    report.record(
        "first decode",
        decode_us as f64 / 1000.,
        "ms",
        Better::Lower,
    );
    // Measure timestamps carried by delivered frames. Missing pictures
    // lower this rate even when the device itself kept its nominal fps.
    let span = received.last().unwrap().0.saturating_sub(received[0].0);
    if span > 0 {
        report.record(
            "delivered cadence",
            (received.len() - 1) as f64 * 1_000_000. / span as f64,
            "fps",
            Better::Higher,
        );
    }
    report.record(
        "decoded frames",
        received.len() as f64,
        "pictures",
        Better::Higher,
    );
    report.record(
        "receive queue drops",
        camera.lagged() as f64,
        "pictures",
        Better::Lower,
    );
    if let Some(duration) = preflight {
        report.record(
            "H.264 preflight",
            duration.as_secs_f64() * 1000.,
            "ms",
            Better::Lower,
        );
    }
    report.observe(
        json!({"sender":trace,"offset_us":before.offset_us,"stamp_read_host_queue_us":received,
        "decoded":decoded,"elapsed_us":elapsed.as_micros(),"negotiated_fps":negotiated_fps,
        "camera_queue_drops":camera.lagged(), "viewer_feedback":feedback,
        "missed_feedback":camera.missed_feedback()}),
    );
    report.finish();
}

fn main() {
    if let Ok(kbps) = std::env::var("SKYWALK_BENCH_CAMERA_KBPS") {
        assert!(
            std::env::var_os(skywalk_testkit::peer::PEER).is_none(),
            "the rate bench is local"
        );
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        return rate::run(
            kbps.parse().expect("kbit/s"),
            std::env::var("SKYWALK_BENCH_CAMERA_FIXED").as_deref() == Ok("1"),
            std::env::var("SKYWALK_BENCH_CAMERA_AUDIO").as_deref() == Ok("1"),
        );
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        panic!("camera rate {kbps} requires Linux, Windows or macOS");
    }
    let mut remote = Remote::from_env();
    if std::env::var("SKYWALK_BENCH_NATIVE").as_deref() == Ok("1") {
        #[cfg(target_os = "macos")]
        return native(remote.expect("paired live camera agent"));
        #[cfg(not(target_os = "macos"))]
        panic!("live camera decoding needs macOS");
    }
    let mut report = Report::new("camera");
    let host = remote
        .is_none()
        .then(|| CameraHost::start().expect("a host sharing its camera"));
    let mut bound_us: Option<u64> = None;
    for (name, bytes) in [("picture", 30 * 1024), ("large picture", 400 * 1024)] {
        let (mut latency, arrived) = match (remote.as_mut(), host.as_ref()) {
            (Some(remote), _) => {
                let offset = remote.host.clock_offset(PINGS).expect("the agent's clock");
                let streamed = stream_from(remote, &offset, bytes, &mut report, name);
                // Estimated again after the run: the clocks drift apart meanwhile.
                let after = remote.host.clock_offset(PINGS).expect("the agent's clock");
                let bound = offset.bound_us(&after);
                bound_us = Some(bound_us.map_or(bound, |worst| worst.max(bound)));
                streamed
            }
            (None, Some(host)) => {
                let (latency, arrived) = stream(host, bytes);
                (
                    latency
                        .iter()
                        .map(|sample| sample.as_secs_f64() * 1e3)
                        .collect(),
                    arrived,
                )
            }
            (None, None) => unreachable!("a camera here when no peer is named"),
        };
        report.observe(json!({"picture_bytes": bytes, "arrival_latency_ms": latency}));
        if arrived == 0 {
            panic!("no camera samples for {name}");
        }
        report.record(
            &format!("{name} maximum"),
            percentile_ms(&mut latency, 100),
            "ms",
            Better::Lower,
        );
        report.record(
            &format!("{name} latency p50"),
            percentile_ms(&mut latency, 50),
            "ms",
            Better::Lower,
        );
        report.record(
            &format!("{name} latency p95"),
            percentile_ms(&mut latency, 95),
            "ms",
            Better::Lower,
        );
        report.record(
            &format!("{name} delivered"),
            arrived as f64 / PICTURES as f64 * 100.0,
            "%",
            Better::Higher,
        );
    }
    drop(host);
    if let Some(remote) = remote.as_ref() {
        report.against(match bound_us {
            Some(bound) => remote.bench_peer_timed(bound),
            None => remote.bench_peer(),
        });
    }
    let regressed = report.finish();
    if !regressed.is_empty() {
        eprintln!("regressed: {}", regressed.join(", "));
        std::process::exit(1);
    }
}
