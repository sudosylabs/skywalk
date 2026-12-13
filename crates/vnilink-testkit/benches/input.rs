// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! How soon the host applies what a viewer does: a pointer moved every 8 ms
//! (a 125 Hz mouse), and a key pressed, from the viewer's submit to the
//! host's apply, over a loopback link with a screen being watched.

use std::time::{Duration, Instant};

use vnilink::{usage, InputEvent};
use vnilink_testkit::bench::{median, percentile, Better, Report};
use vnilink_testkit::desktop::{DesktopSession, Script, ScriptedScreen, DISPLAY, SCREEN};
use vnilink_testkit::wait_for;

/// Positions are unique per move: the pointer's x and y, each under the
/// screen's width, name its index.
const MOVES: i32 = 64 * 32;
const KEYS: usize = 60;
const MOUSE_PERIOD: Duration = Duration::from_millis(8);

/// The pointer position the `index`th move takes.
fn position(index: i32) -> InputEvent {
    InputEvent::pointer(
        index % i32::from(SCREEN.0),
        index / i32::from(SCREEN.0),
        DISPLAY,
        1,
    )
}

fn index_of(x: i32, y: i32) -> i32 {
    y * i32::from(SCREEN.0) + x
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn main() {
    let mut report = Report::new("input");
    if let Some(mut remote) = vnilink_testkit::peer::Remote::from_env() {
        peer(&mut remote, &mut report);
        report.finish();
        return;
    }
    let session = DesktopSession::prepared(ScriptedScreen::new(Script::Still), false, |_| {});
    session.service.select_displays(&[DISPLAY]).unwrap();

    let mut sent = Vec::new();
    let started = Instant::now();
    for index in 0..MOVES {
        let due = started + MOUSE_PERIOD * u32::try_from(index).unwrap_or(u32::MAX);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        sent.push(Instant::now());
        session.service.submit_input(position(index)).unwrap();
    }
    let last = position(MOVES - 1);
    let applied = wait_for("the last pointer position", Duration::from_secs(10), || {
        let applied = session.applied.lock().unwrap().clone();
        applied
            .iter()
            .any(|(_, event)| *event == last)
            .then_some(applied)
    });
    let mut delays = Vec::new();
    let mut taken = std::collections::BTreeSet::new();
    for (at, event) in &applied {
        if let InputEvent::Pointer { x, y, .. } = event {
            if !taken.insert((*x, *y)) {
                continue;
            }
            if let Some(sent) = usize::try_from(index_of(*x, *y))
                .ok()
                .and_then(|at| sent.get(at))
            {
                delays.push(at.saturating_duration_since(*sent));
            }
        }
    }
    report.record(
        "pointer to applied p50",
        milliseconds(median(&mut delays)),
        "ms",
        Better::Lower,
    );
    report.record(
        "pointer to applied p95",
        milliseconds(percentile(&mut delays, 95)),
        "ms",
        Better::Lower,
    );
    report.record(
        "pointer positions applied",
        taken.len() as f64 / f64::from(MOVES),
        "of sent",
        Better::Higher,
    );

    let mut key_delays = Vec::new();
    for _ in 0..KEYS {
        let before = session.applied.lock().unwrap().len();
        let sent = Instant::now();
        session
            .service
            .submit_input(InputEvent::key_down(usage::A))
            .unwrap();
        let applied = wait_for("the key", Duration::from_secs(10), || {
            let applied = session.applied.lock().unwrap().clone();
            applied[before..]
                .iter()
                .find(|(_, event)| *event == InputEvent::key_down(usage::A))
                .map(|(at, _)| *at)
        });
        key_delays.push(applied.saturating_duration_since(sent));
        session
            .service
            .submit_input(InputEvent::key_up(usage::A))
            .unwrap();
        wait_for("the key up", Duration::from_secs(10), || {
            session.applied.lock().unwrap()[before..]
                .iter()
                .any(|(_, event)| *event == InputEvent::key_up(usage::A))
                .then_some(())
        });
    }
    report.record(
        "key to applied p50",
        milliseconds(median(&mut key_delays)),
        "ms",
        Better::Lower,
    );
    report.record(
        "key to applied p95",
        milliseconds(percentile(&mut key_delays, 95)),
        "ms",
        Better::Lower,
    );
    drop(session);
    let regressed = report.finish();
    if !regressed.is_empty() {
        eprintln!("regressed: {}", regressed.join(", "));
        std::process::exit(1);
    }
}

fn peer(remote: &mut vnilink_testkit::peer::Remote, report: &mut Report) {
    use vnilink_testkit::peer::clock;
    let offset = remote.host.clock_offset(12).unwrap();
    remote
        .host
        .start(
            "desktop",
            serde_json::json!({"script":"still","synthetic_input":true}),
        )
        .unwrap();
    let connection = remote
        .suite
        .connect_services_to(remote.host.endpoint())
        .unwrap();
    let service = remote.suite.open_desktop(&connection).unwrap();
    service.select_displays(&[DISPLAY]).unwrap();
    wait_for("the fake input lease", Duration::from_secs(8), || {
        matches!(
            service.control_state(),
            Ok(vnilink::DesktopControlState::Controlling)
        )
        .then_some(())
    });
    let monitor = remote.monitor(connection.id, "synthetic input");
    let mut sent = Vec::new();
    for index in 0..128 {
        sent.push(clock::now_us());
        service.submit_input(position(index)).unwrap();
        std::thread::sleep(MOUSE_PERIOD);
    }
    let mut keys = Vec::new();
    for _ in 0..32 {
        keys.push(clock::now_us());
        service
            .submit_input(InputEvent::key_down(usage::A))
            .unwrap();
        std::thread::sleep(Duration::from_millis(15));
        service.submit_input(InputEvent::key_up(usage::A)).unwrap();
        std::thread::sleep(Duration::from_millis(15));
    }
    let data = remote.host.wait("input", Duration::from_secs(5)).unwrap();
    remote.measured(monitor);
    service.close();
    remote.suite.core.disconnect_session(connection.id).unwrap();
    remote.host.stop().unwrap();
    let after = remote.host.clock_offset(12).unwrap();
    report.against(remote.bench_peer_timed(offset.bound_us(&after)));
    let pointers: Vec<(i32, i32, u64)> = serde_json::from_value(data["pointers"].clone()).unwrap();
    let presses: Vec<u64> = serde_json::from_value(data["presses"].clone()).unwrap();
    assert_eq!(presses.len(), keys.len());
    let latency = |at, sent: u64| (offset.suite_us(at) as f64 - sent as f64) / 1000.;
    let mut unique = std::collections::BTreeMap::new();
    for (x, y, at) in pointers {
        let index = index_of(x, y) as usize;
        if let Some(&sent) = sent.get(index) {
            unique.entry(index).or_insert_with(|| latency(at, sent));
        }
    }
    assert!(unique.contains_key(&127), "last pointer position was lost");
    report.record(
        "distinct pointer positions",
        unique.len() as f64 / 128.,
        "of sent",
        Better::Higher,
    );
    let presses: Vec<f64> = presses
        .into_iter()
        .zip(keys)
        .map(|(at, sent)| latency(at, sent))
        .collect();
    report.observe(serde_json::json!({"pointer_ms":unique,"key_down_ms":presses}));
    for (kind, mut samples) in [
        ("pointer", unique.into_values().collect::<Vec<_>>()),
        ("key", presses),
    ] {
        samples.sort_by(f64::total_cmp);
        for p in [50, 95, 100] {
            report.record(
                &format!("{kind} to fake adapter p{p}"),
                samples[(samples.len() * p / 100).min(samples.len() - 1)],
                "ms",
                Better::Lower,
            );
        }
    }
}
