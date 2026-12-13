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
    let mut report = Report::new("audio");
    if let Some(mut remote) = vnilink_testkit::peer::Remote::from_env() {
        peer(&mut remote, &mut report);
        report.finish();
        return;
    }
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

fn peer(remote: &mut vnilink_testkit::peer::Remote, report: &mut Report) {
    use vnilink_testkit::peer::clock;
    let before = remote.host.clock_offset(12).unwrap();
    remote.host.start("audio", serde_json::Value::Null).unwrap();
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
    let monitor = remote.monitor(connection.id, "system audio");
    let (sent, mut arrivals) = std::thread::scope(|scope| {
        let receiving = scope.spawn(|| {
            let end = Instant::now() + Duration::from_secs(7);
            let mut arrivals = std::collections::BTreeMap::new();
            while arrivals.len() < PACKETS as usize
                && Instant::now() < end
                && !system.is_cancelled()
            {
                system.wait(PACE);
                while let Some((at, packet)) = system.try_recv_timed() {
                    arrivals.entry(packet.sequence).or_insert(clock::us_at(at));
                }
            }
            arrivals
        });
        let stamps = remote
            .host
            .wait("packets", Duration::from_secs(10))
            .unwrap();
        let sent: Vec<(u64, u64)> = serde_json::from_value(stamps).unwrap();
        (sent, receiving.join().unwrap())
    });
    remote.measured(monitor);
    system.close();
    remote.suite.core.disconnect_session(connection.id).unwrap();
    remote.host.stop().unwrap();
    let after = remote.host.clock_offset(12).unwrap();
    report.against(remote.bench_peer_timed(before.bound_us(&after)));
    assert_eq!(sent.len(), PACKETS as usize);
    let mut samples = Vec::new();
    for (sequence, at) in sent {
        let delay = arrivals
            .remove(&sequence)
            .map(|received| (received as f64 - before.suite_us(at) as f64) / 1000.);
        report.observe(serde_json::json!({"sequence":sequence,"arrival_ms":delay}));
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
