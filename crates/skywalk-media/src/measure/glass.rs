// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Glass-to-glass latency read from a display: the stimulus strip and its
//! copy in the viewer come from the same captured picture, so the
//! difference between their values is the latency, with no clock to share.
//! Copies of copies (the viewer shows the display it is on) are older still
//! and are ignored. Each platform's `glass_latency` example captures the
//! display and hands its pictures here. See [`super::timecode`] for the strip.

use std::io::Write;
use std::time::{Duration, Instant};

use super::timecode::{age, find};
use crate::{Error, RawFrame};

/// Counts observable changes only. A single strip cannot prove that the
/// stimulus or the viewer advanced. Long waits stay visible even when the
/// latency estimator has no trustworthy pair to include in a percentile.
#[derive(Default)]
struct Coverage {
    source: Option<u32>,
    viewer: Option<u32>,
    source_values: usize,
    viewer_values: usize,
    held: usize,
    unmatched: usize,
    outside_range: usize,
    last_change_ms: f64,
    gap_ms: f64,
}

impl Coverage {
    fn observe(&mut self, at_ms: f64, source: Option<u32>, delay: Option<u32>) {
        self.gap_ms = self.gap_ms.max(at_ms - self.last_change_ms);
        let Some(source) = source else {
            self.unmatched += 1;
            return;
        };
        if self.source.replace(source) != Some(source) {
            self.source_values += 1;
        }
        let Some(delay) = delay else {
            self.unmatched += 1;
            return;
        };
        if delay >= 2_000 {
            self.outside_range += 1;
            return;
        }
        let viewer = age(source, delay);
        if self.viewer.replace(viewer) == Some(viewer) {
            self.held += 1;
        } else {
            self.viewer_values += 1;
            self.last_change_ms = at_ms;
        }
    }

    fn longest_gap(&self, end_ms: f64) -> f64 {
        self.gap_ms.max(end_ms - self.last_change_ms)
    }
}

/// Reads every new picture `next` gives for `seconds` and writes one JSON
/// line per picture to `out`: when the display showed it, every strip
/// found, and the latency in ms when both strips were read. A picture is
/// new when its [`RawFrame::captured_at`] is; `next` returns `None` when it
/// has none. Returns the line the example prints.
pub fn read_latency(
    seconds: u64,
    out: &std::path::Path,
    mut next: impl FnMut() -> Result<Option<RawFrame>, Error>,
) -> std::io::Result<String> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(out)?);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(seconds);
    let (mut last, mut pictures, mut latencies) = (None, 0u32, Vec::new());
    let mut coverage = Coverage::default();
    while Instant::now() < deadline {
        let frame = next().map_err(|error| std::io::Error::other(error.to_string()))?;
        let Some(frame) =
            frame.filter(|frame| frame.captured_at().is_some() && frame.captured_at() != last)
        else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        last = frame.captured_at();
        pictures += 1;
        let scan = Instant::now();
        let observer_lag = last
            .map(|at| scan.saturating_duration_since(at))
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.;
        let codes = find(&frame, 3);
        let scan_ms = scan.elapsed().as_secs_f64() * 1000.;
        // The newest strip is the stimulus; its copy in the viewer is the
        // next older one. Equal values are the same strip read twice.
        let newest = codes
            .iter()
            .map(|code| code.value)
            .find(|&value| codes.iter().all(|other| age(value, other.value) < 1 << 19));
        let candidate = newest.and_then(|newest| {
            codes
                .iter()
                .map(|code| age(newest, code.value))
                .filter(|&ms| ms > 0)
                .min()
        });
        let latency = candidate.filter(|&ms| ms < 2_000);
        latencies.extend(latency);
        let at_ms = last
            .map(|at| at.saturating_duration_since(started).as_secs_f64() * 1000.0)
            .unwrap_or_default();
        coverage.observe(at_ms, newest, candidate);
        let found: Vec<String> = codes
            .iter()
            .map(|code| {
                format!(
                    r#"{{"value":{},"x":{},"y":{},"cell":{:.2},"rows":{}}}"#,
                    code.value, code.x, code.y, code.cell, code.rows
                )
            })
            .collect();
        writeln!(
            file,
            r#"{{"shownMs":{at_ms:.3},"observerLagMs":{observer_lag:.3},"scanMs":{scan_ms:.3},"codes":[{}],"latencyMs":{}}}"#,
            found.join(","),
            latency.map_or("null".to_owned(), |ms| ms.to_string()),
        )?;
    }
    file.flush()?;
    latencies.sort_unstable();
    let percentile = |p: f64| -> String {
        if latencies.is_empty() {
            return "-".into();
        }
        let at = ((latencies.len() - 1) as f64 * p).round() as usize;
        latencies[at].to_string()
    };
    Ok(format!(
        "pictures {pictures}, read {}, latency ms p50 {} p95 {} p99 {} max {}, observed source values {}, viewer values {}, held {}, unmatched {}, outside range {}, longest gap ms {:.1}",
        latencies.len(),
        percentile(0.5),
        percentile(0.95),
        percentile(0.99),
        percentile(1.0),
        coverage.source_values, coverage.viewer_values, coverage.held,
        coverage.unmatched, coverage.outside_range,
        coverage.longest_gap(seconds as f64 * 1000.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_frames_missing_pairs_and_trailing_freezes_are_visible_across_wrap() {
        let mut c = Coverage::default();
        c.observe(10., Some((1 << 20) - 1), Some(10));
        c.observe(20., Some(9), Some(20));
        c.observe(30., None, None);
        c.observe(2010., Some(1999), Some(2010));
        c.observe(2050., Some(2039), Some(15));
        assert_eq!((c.source_values, c.viewer_values, c.held), (4, 2, 1));
        assert_eq!((c.unmatched, c.outside_range), (1, 1));
        assert_eq!(c.longest_gap(2100.), 2040.);
        assert_eq!(c.longest_gap(5000.), 2950.);
    }
}
