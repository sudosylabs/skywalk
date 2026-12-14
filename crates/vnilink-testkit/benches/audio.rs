// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! How the audio services sound on this computer: each packet's time from
//! the host's source to the controller, and how many are lost, at the
//! real pace of 20 ms packets.

use std::time::{Duration, Instant};

use vnilink::audio::AudioKind;
use vnilink::ServiceKind;
use vnilink_testkit::audio::{encoder, packet, AudioHost};
use vnilink_testkit::bench::{median, percentile, Better, Report};

const PACKETS: u64 = 250;
const PACE: Duration = Duration::from_millis(20);

fn main() {
    let motion = std::env::var("VNILINK_BENCH_MOTION").as_deref() == Ok("1");
    if let Some(mut remote) = vnilink_testkit::peer::Remote::from_env() {
        let mut report = Report::new(if motion { "audio-motion" } else { "audio" });
        peer(&mut remote, &mut report, motion);
        report.finish();
        return;
    }
    assert!(!motion, "motion needs a synthetic peer");
    let mut report = Report::new("audio");
    let host =
        AudioHost::start(&[ServiceKind::SystemAudio]).expect("a host sharing its system sound");
    let system = host.open(AudioKind::System).unwrap();
    let source = host.audio.latest(AudioKind::System);
    let mut encoding = encoder();
    let mut latency = Vec::new();
    let mut received = Vec::new();
    for _ in 0..PACKETS {
        let sent = Instant::now();
        source.publish(packet(&mut encoding)).unwrap();
        while sent.elapsed() < Duration::from_millis(500) {
            if let Some(arrived) = system.try_recv() {
                latency.push(sent.elapsed());
                received.push(arrived.sequence);
                break;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        std::thread::sleep(PACE.saturating_sub(sent.elapsed()));
    }
    let lost = PACKETS - received.len() as u64;
    report.record(
        "packet latency p50",
        median(&mut latency).as_secs_f64() * 1e3,
        "ms",
        Better::Lower,
    );
    report.record(
        "packet latency p95",
        percentile(&mut latency, 95).as_secs_f64() * 1e3,
        "ms",
        Better::Lower,
    );
    report.record(
        "packets lost",
        lost as f64 / PACKETS as f64 * 100.0,
        "%",
        Better::Lower,
    );
    drop(system);
    drop(host);
    let regressed = report.finish();
    if !regressed.is_empty() {
        eprintln!("regressed: {}", regressed.join(", "));
        std::process::exit(1);
    }
}

fn peer(remote: &mut vnilink_testkit::peer::Remote, report: &mut Report, motion: bool) {
    use vnilink_testkit::peer::clock;
    let before = remote.host.clock_offset(12).unwrap();
    remote
        .host
        .start("audio", serde_json::json!({"motion":motion}))
        .unwrap();
    let connection = remote
        .suite
        .connect_services_to(remote.host.endpoint())
        .unwrap();
    let core = &remote.suite.core;
    let owner = core
        .attach_controller_service(
            connection.id,
            connection.generation,
            ServiceKind::SystemAudio,
        )
        .unwrap();
    let system = core
        .open_audio_service(
            owner.id,
            owner.generation,
            vnilink_testkit::audio::config(AudioKind::System),
        )
        .unwrap();
    // Keep both services on one connection and verify video really flowed.
    let desktop = motion.then(|| remote.suite.open_desktop(&connection).unwrap());
    let video = desktop
        .as_ref()
        .map(|desktop| desktop.subscribe_video().unwrap());
    let monitor = remote.monitor(
        connection.id,
        if motion {
            "system audio with scripted desktop"
        } else {
            "system audio"
        },
    );
    // Anchor the local monotonic clock once, outside the measured loop.
    // The wall clock only relates this run to independent local traces.
    // Packet delays still use the two peers' sampled monotonic offset.
    let suite_us = clock::now_us();
    let unix_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros();
    report.observe(serde_json::json!({"suite_us":suite_us,"unix_us":unix_us}));
    let (sent, (mut arrivals, pictures)) = std::thread::scope(|scope| {
        let receiving = scope.spawn(|| {
            let end = Instant::now() + Duration::from_secs(7);
            let mut arrivals = std::collections::BTreeMap::new();
            let mut pictures = Vec::new();
            while arrivals.len() < PACKETS as usize
                && Instant::now() < end
                && !system.is_cancelled()
            {
                system.wait(PACE);
                if let Some(video) = &video {
                    while let Some(frame) = video.recv_timeout(Duration::ZERO) {
                        pictures.push((clock::now_us(), frame.timing.queued_us));
                    }
                }
                while let Some((at, packet)) = system.try_recv_timed() {
                    arrivals.entry(packet.sequence).or_insert(clock::us_at(at));
                }
            }
            (arrivals, pictures)
        });
        let stamps = remote
            .host
            .wait("packets", Duration::from_secs(10))
            .unwrap();
        let sent: Vec<(u64, u64)> = serde_json::from_value(stamps).unwrap();
        (sent, receiving.join().unwrap())
    });
    remote.measured(monitor);
    drop(video);
    if let Some(desktop) = desktop {
        desktop.close();
        assert!(pictures.len() > 1, "no concurrent motion recorded");
        report.observe(serde_json::json!({"scripted_video_read_us_and_queue_us":pictures}));
        report.record(
            "concurrent desktop pictures",
            pictures.len() as f64,
            "pictures",
            Better::Higher,
        );
    }
    report.record(
        "audio receive queue evictions",
        system.lagged() as f64,
        "packets",
        Better::Lower,
    );
    system.close();
    remote.suite.core.disconnect_session(connection.id).unwrap();
    remote.host.stop().unwrap();
    let after = remote.host.clock_offset(12).unwrap();
    report.against(remote.bench_peer_timed(before.bound_us(&after)));
    assert_eq!(sent.len(), PACKETS as usize);
    let mut samples = Vec::new();
    for (sequence, at) in sent {
        let sent_us = before.suite_us(at);
        let received_us = arrivals.remove(&sequence);
        let delay = received_us.map(|received| (received as f64 - sent_us as f64) / 1000.);
        report.observe(serde_json::json!({
            "sequence": sequence, "arrival_ms": delay,
            "sent_us": sent_us, "received_us": received_us
        }));
        if let Some(ms) = delay {
            samples.push(ms);
        }
    }
    assert!(!samples.is_empty(), "no audio packets arrived");
    samples.sort_by(f64::total_cmp);
    for percentile in [50, 95, 100] {
        report.record(
            &format!("publish to receiver p{percentile}"),
            samples[(samples.len() * percentile / 100).min(samples.len() - 1)],
            "ms",
            Better::Lower,
        );
    }
    report.record(
        "packets lost",
        100. * (PACKETS as usize - samples.len()) as f64 / PACKETS as f64,
        "%",
        Better::Lower,
    );
}
