// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Repeated Files cancellation and Desktop reconnect on one shared
//! connection. Report release time and count what remains after explicit
//! cleanup, including entries in the engines' own staging directories.

use skywalk_testkit::bench::{median, percentile, Better, Report};
use skywalk_testkit::churn::{cycle, prepared, Retained};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const CYCLES: usize = 20;
    let pair = prepared()?;
    let baseline = Retained::count(&pair)?;
    // A long-lived endpoint keeps its own tasks, its latest host session
    // and a Files connection per peer. Report these separately from owner
    // registries, for which even a single entry after cleanup is a failure.
    let engine_counts = || {
        [
            pair.host.core.runtime_counts(),
            pair.controller.core.runtime_counts(),
        ]
    };
    let initial = engine_counts();
    cycle(&pair, CYCLES)?;
    let warm = engine_counts();
    let mut samples = Vec::with_capacity(CYCLES);
    for index in 0..CYCLES {
        samples.push(cycle(&pair, index)?);
    }
    let retained = Retained::count(&pair)?;
    let mut report = Report::new("churn");
    let (host, controller) = (retained.host, retained.controller);
    for (phase, counts) in [
        ("initial", initial),
        ("warm", warm),
        ("final", engine_counts()),
    ] {
        for (role, current) in ["host", "controller"].into_iter().zip(counts) {
            for (resource, count) in [
                ("runtime tasks", current.live_tasks),
                ("incoming session records", current.incoming_sessions),
                ("Files fetch connections", current.fetching_connections),
                ("Files serve connections", current.serving_connections),
            ] {
                report.record(
                    &format!("{phase} {role} {resource}"),
                    count as f64,
                    "entries",
                    Better::Unscored,
                );
            }
        }
    }
    let maximum = *samples.iter().max().expect("at least one cycle");
    for (name, value) in [
        ("cancel and reconnect p50", median(&mut samples)),
        ("cancel and reconnect p95", percentile(&mut samples, 95)),
        ("cancel and reconnect maximum", maximum),
    ] {
        report.record(name, value.as_secs_f64() * 1e3, "ms", Better::Lower);
    }
    for (name, value) in [
        ("controller sessions retained", retained.controller_sessions),
        ("live host sessions", retained.live_host_sessions),
        ("service records retained", retained.services),
        ("jobs retained", retained.jobs),
        ("staging trees retained", retained.staging_trees),
        ("job journals retained", retained.journals),
        (
            "desktop streams",
            host.desktop_streams + controller.desktop_streams,
        ),
        (
            "datagram routers",
            host.datagram_routers + controller.datagram_routers,
        ),
        (
            "pending input releases",
            host.pending_input_releases + controller.pending_input_releases,
        ),
        (
            "folder watches",
            host.folder_watches + controller.folder_watches,
        ),
        (
            "pending admissions",
            host.job_admissions + controller.job_admissions,
        ),
        ("job workers", host.job_workers + controller.job_workers),
        ("pending job polls", host.job_polls + controller.job_polls),
        (
            "cancel handles",
            host.job_cancel_handles + controller.job_cancel_handles,
        ),
        (
            "prefetch groups",
            host.prefetch_groups + controller.prefetch_groups,
        ),
        (
            "disk reservations",
            host.disk_reservations + controller.disk_reservations,
        ),
    ] {
        report.record(name, value as f64, "entries", Better::Lower);
    }
    let regressed = report.finish();
    assert_eq!(
        retained, baseline,
        "records still held after {CYCLES} cycles"
    );
    if !regressed.is_empty() {
        return Err(format!("regressed: {}", regressed.join(", ")).into());
    }
    Ok(())
}
