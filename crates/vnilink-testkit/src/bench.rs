// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A performance suite's results: written as JSON to
//! `.build/bench/<service>/<run>.json` (or under `VNILINK_BENCH_DIR`), and
//! compared with the previous run on this computer, so "slower than
//! usual" is a number. A run records the platform and build profile, never
//! the computer's name or its user's.
//!
//! A run against the test agent on another computer ([`Report::against`])
//! goes to `peer-<os>-<arch>/` beside them and records the peer's platform
//! and path, never its name or fingerprint. It is compared only with runs
//! against the same kind of peer over the same kind of path, and a
//! regression is reported without failing: a network varies more than
//! [`REGRESSION`] allows.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// A change in this direction past [`REGRESSION`] is reported as a regression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Better {
    Higher,
    Lower,
    /// Keep a sample in the run without treating a change as a regression.
    Unscored,
}

/// How far a measurement may move the wrong way before it is called a
/// regression: loopback runs on a shared computer vary by about this much.
pub const REGRESSION: f64 = 0.15;

/// The folder runs go in when `VNILINK_BENCH_DIR` does not say.
const DEFAULT_FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.build/bench");

struct Measurement {
    name: String,
    unit: &'static str,
    value: f64,
    better: Better,
}

/// The other computer a run measured against, and the path between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub platform: crate::peer::Platform,
    pub paths: Vec<PathSample>,
    /// For a run that converted the agent's times to this computer's
    /// clock: how far off a converted time may be, half the fastest round
    /// trip of the clock estimate (`peer::ClockOffset`), in microseconds.
    pub clock_error_us: Option<u64>,
}

/// Cumulative transport counters on the measured service session. The
/// pairing channel may already have closed or may use another route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathSample {
    pub workload: String,
    pub elapsed_ms: u64,
    pub selected: Option<vnilink::SessionPath>,
}

impl PathSample {
    fn record(&self) -> Value {
        let path = self.selected.as_ref().map(|p| {
            json!({
                "relay": p.relay, "rtt_ms": p.rtt_ms, "tx_bytes": p.tx_bytes,
                "rx_bytes": p.rx_bytes, "cwnd": p.cwnd, "lost_packets": p.lost_packets,
                "congestion_events": p.congestion_events, "black_holes": p.black_holes_detected
            })
        });
        json!({"workload": self.workload, "elapsed_ms": self.elapsed_ms, "selected": path})
    }
}

impl Peer {
    fn record(&self) -> Value {
        let mut direct = false;
        let mut relay = false;
        let mut rtts = Vec::new();
        for path in self.paths.iter().filter_map(|s| s.selected.as_ref()) {
            direct |= !path.relay;
            relay |= path.relay;
            rtts.push(path.rtt_ms);
        }
        rtts.sort_unstable();
        let route = match (direct, relay) {
            (false, false) => "unknown",
            (true, true) => "mixed",
            (true, false) => "direct",
            (false, true) => "relay",
        };
        let mut record = json!({
            "os": self.platform.os,
            "arch": self.platform.arch,
            "profile": self.platform.profile,
            "path": route,
            "sampling_version": 1,
            "path_samples": self.paths.iter().map(PathSample::record).collect::<Vec<_>>(),
            "rtt_ms": rtts.get(rtts.len()/2),
        });
        if let Some(error) = self.clock_error_us {
            record["clock_error_ms"] = json!(error as f64 / 1e3);
        }
        record
    }
}

/// What makes two runs' peers comparable: everything but what the network
/// was like that run, its round trip and the clock estimate's error.
fn peer_key(run: &Value) -> Option<Value> {
    let mut peer = run.get("peer")?.clone();
    let peer_fields = peer.as_object_mut()?;
    peer_fields.remove("rtt_ms");
    peer_fields.remove("path_samples");
    peer_fields.remove("clock_error_ms");
    Some(peer)
}

/// One run of one service's performance suite.
pub struct Report {
    service: String,
    measurements: Vec<Measurement>,
    peer: Option<Peer>,
    observations: Vec<Value>,
}

impl Report {
    pub fn new(service: &str) -> Self {
        Self {
            service: service.to_owned(),
            measurements: Vec::new(),
            peer: None,
            observations: Vec::new(),
        }
    }

    /// Marks this run as measured against `peer` on another computer.
    pub fn against(&mut self, peer: Peer) {
        self.peer = Some(peer);
    }

    /// Ordered, content-free detail for diagnosing tails, outside the regression metrics.
    pub fn observe(&mut self, detail: Value) {
        self.observations.push(detail);
    }

    /// Records one result and prints it.
    pub fn record(&mut self, name: &str, value: f64, unit: &'static str, better: Better) {
        println!("{name}: {value:.2} {unit}");
        self.measurements.push(Measurement {
            name: name.to_owned(),
            unit,
            value,
            better,
        });
    }

    fn folder(&self) -> PathBuf {
        let folder = std::env::var_os("VNILINK_BENCH_DIR")
            .filter(|folder| !folder.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_FOLDER), PathBuf::from)
            .join(&self.service);
        match &self.peer {
            Some(peer) => folder.join(format!("peer-{}-{}", peer.platform.os, peer.platform.arch)),
            None => folder,
        }
    }

    /// Writes this run, compares it with the previous one, and returns the
    /// measurements that regressed: none for a run against a peer, whose
    /// regressions are printed only.
    pub fn finish(self) -> Vec<String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let mut run = json!({
            "service": self.service,
            "observations": self.observations,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "measurements": self.measurements.iter().map(|measurement| json!({
                "name": measurement.name,
                "unit": measurement.unit,
                "value": measurement.value,
                "better": match measurement.better {
                    Better::Higher => "higher",
                    Better::Lower => "lower",
                    Better::Unscored => "unscored",
                },
            })).collect::<Vec<_>>(),
        });
        if let Some(peer) = &self.peer {
            run["peer"] = peer.record();
            if let Some(error) = peer.clock_error_us {
                println!(
                    "times read on the agent are converted to this computer's clock, each within {:.2} ms (half the fastest round trip of the estimates around each run, and how far they drifted)",
                    error as f64 / 1e3
                );
            }
        }
        // A paired suite can stream the result to the other computer
        // through a pipe. Never compare a pipe to a local baseline.
        if self.peer.is_some() {
            if let Some(output) = std::env::var_os("VNILINK_BENCH_PIPE") {
                use std::io::Write;
                let mut pipe = std::fs::OpenOptions::new()
                    .write(true)
                    .open(output)
                    .expect("open benchmark pipe");
                pipe.write_all(&serde_json::to_vec(&run).expect("JSON"))
                    .expect("write benchmark pipe");
                return Vec::new();
            }
        }
        let folder = self.folder();
        std::fs::create_dir_all(&folder).expect("the bench folder");
        let folder = std::fs::canonicalize(&folder).expect("the bench folder");
        let previous = latest_run(&folder);
        let path = folder.join(format!("{now}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&run).expect("JSON"))
            .expect("the run's results");
        println!("results: {}", path.display());
        let Some((name, previous)) = previous else {
            println!("no previous run to compare with");
            return Vec::new();
        };
        if previous.get("profile") != run.get("profile") {
            println!("the previous run ({name}) was another build profile; not compared");
            return Vec::new();
        }
        if peer_key(&previous) != peer_key(&run) {
            println!(
                "the previous run ({name}) measured another kind of peer or path; not compared"
            );
            return Vec::new();
        }
        println!("compared with {name}:");
        let mut regressed = Vec::new();
        for measurement in &self.measurements {
            let Some(before) = previous_value(&previous, &measurement.name) else {
                continue;
            };
            if before == 0.0 {
                continue;
            }
            let change = (measurement.value - before) / before;
            let worse = match measurement.better {
                Better::Higher => -change,
                Better::Lower => change,
                Better::Unscored => continue,
            };
            let verdict = if worse > REGRESSION {
                regressed.push(measurement.name.clone());
                "REGRESSED"
            } else if worse < -REGRESSION {
                "improved"
            } else {
                "unchanged"
            };
            println!(
                "  {}: {before:.2} -> {:.2} {} ({:+.0}%) {verdict}",
                measurement.name,
                measurement.value,
                measurement.unit,
                change * 100.0
            );
        }
        if self.peer.is_some() && !regressed.is_empty() {
            println!("a network varies more than one computer; regressions against a peer are reported, not failed");
            return Vec::new();
        }
        regressed
    }
}

/// The newest run in `folder`, by its name, which is its start time.
fn latest_run(folder: &std::path::Path) -> Option<(String, Value)> {
    let mut runs: Vec<(u128, PathBuf)> = std::fs::read_dir(folder)
        .ok()?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let stamp = path.file_stem()?.to_str()?.parse().ok()?;
            Some((stamp, path))
        })
        .collect();
    runs.sort();
    let (_, path) = runs.pop()?;
    let run = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    Some((path.file_name()?.to_string_lossy().into_owned(), run))
}

fn previous_value(run: &Value, name: &str) -> Option<f64> {
    run.get("measurements")?
        .as_array()?
        .iter()
        .find(|measurement| measurement.get("name").and_then(Value::as_str) == Some(name))?
        .get("value")?
        .as_f64()
}

/// The median of `samples`; zero for none.
pub fn median(samples: &mut [Duration]) -> Duration {
    samples.sort();
    samples.get(samples.len() / 2).copied().unwrap_or_default()
}

/// The `percent` percentile of `samples`; zero for none.
pub fn percentile(samples: &mut [Duration], percent: usize) -> Duration {
    samples.sort();
    if samples.is_empty() {
        return Duration::ZERO;
    }
    samples[(samples.len() * percent / 100).min(samples.len() - 1)]
}

/// Times `work`.
pub fn timed<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let value = work();
    (value, started.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_path_is_unknown_and_changes_are_not_direct() {
        let mut peer = Peer {
            platform: crate::peer::Platform::this(),
            paths: Vec::new(),
            clock_error_us: None,
        };
        let sample = |relay| PathSample {
            workload: "test".into(),
            elapsed_ms: 10,
            selected: Some(vnilink::SessionPath {
                relay,
                selected: true,
                rtt_ms: 3,
                tx_bytes: 10,
                rx_bytes: 100,
                cwnd: 1000,
                congestion_events: 0,
                lost_packets: 0,
                black_holes_detected: 0,
            }),
        };
        peer.paths.push(PathSample {
            selected: None,
            ..sample(false)
        });
        assert_eq!(peer.record()["path"], "unknown");
        assert!(peer.record()["rtt_ms"].is_null());
        peer.paths.push(sample(false));
        let key = || peer_key(&json!({"peer":peer.record()}));
        let direct = key();
        peer.paths.push(sample(false));
        assert_eq!(direct, peer_key(&json!({"peer":peer.record()})));
        peer.paths.push(sample(true));
        assert_eq!(peer.record()["path"], "mixed");
        assert_ne!(direct, peer_key(&json!({"peer":peer.record()})));
    }
}
