// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Lifecycle measurements on one pair of loopback engines, keeping them
//! alive across every cycle so retained records accumulate visibly.

use std::time::{Duration, Instant};

use vnilink::{diagnostics::OperationCounts, JobState, ServiceKind, SessionPhase};

use crate::desktop::{keyframe, next_picture, InputLog, SCREEN};
use crate::files::{write_files, Job, Way};
use crate::{wait_for, Pair, DEFAULT_WAIT};

/// What the engines still expose once the services stopped, both sides
/// forgot the cancelled job, and the controller released its connection.
/// Counts include the worker and routing registries. Endpoint background
/// tasks, native handles and resident memory are outside this count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Retained {
    pub controller_sessions: usize,
    pub live_host_sessions: usize,
    pub services: usize,
    pub jobs: usize,
    pub staging_trees: usize,
    pub journals: usize,
    pub host: OperationCounts,
    pub controller: OperationCounts,
}

impl Retained {
    pub fn count(pair: &Pair) -> Result<Self, Box<dyn std::error::Error>> {
        let host = &pair.host.core;
        let controller = &pair.controller.core;
        let mut counts = Self {
            controller_sessions: controller.controller_sessions()?.len(),
            live_host_sessions: host.hosted_sessions()?.len(),
            services: controller.controller_services()?.len() + host.hosted_services()?.len(),
            jobs: controller.job_list()?.len() + host.job_list()?.len(),
            host: host.operation_counts(),
            controller: controller.operation_counts(),
            ..Self::default()
        };
        for engine in [&pair.host, &pair.controller] {
            let entries = |folder: &str| -> std::io::Result<usize> {
                match std::fs::read_dir(engine.transfers().join(folder)) {
                    Ok(mut entries) => entries.try_fold(0, |count, entry| entry.map(|_| count + 1)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
                    Err(error) => Err(error),
                }
            };
            counts.staging_trees += entries("staging")?;
            counts.journals += entries("jobs")?;
        }
        Ok(counts)
    }
}

/// A host with synthetic files and a desktop that never touches a real display.
pub fn prepared() -> Result<Pair, vnilink::Error> {
    let pair = Pair::for_files();
    InputLog::install(&pair.host, SCREEN)?;
    write_files(
        &pair.controller.folder().join("set"),
        &[("a", 16_384), ("b", 32_768)],
    );
    Ok(pair)
}

/// Time a cancellation with a live sibling, a connection loss and recovery,
/// a picture on the new desktop, and the release of both owners.
pub fn cycle(pair: &Pair, index: usize) -> Result<Duration, Box<dyn std::error::Error>> {
    let (host, controller) = (&pair.host.core, &pair.controller.core);
    let start = Instant::now();
    let files = pair.open_files();
    let session = &files.connection;
    let folder = pair.controller.location();
    let watch = controller.watch_folder(folder.root, &folder.path(""))?;
    let owner = pair.attach(session, ServiceKind::Desktop);
    let old = controller.open_desktop_service(owner.id, owner.generation)?;

    let job = Job::submit(pair, &files, Way::Upload, "set", &format!("round-{index}"))?;
    let first = host.job_poll(job.host)?;
    assert_eq!(first.files_done, 1, "the first of two files landed");
    controller.files_service_job_cancel(
        files.service.id,
        files.service.generation,
        job.controller,
    )?;
    assert_eq!(host.job_snapshot(job.host)?.state, JobState::Cancelled);
    controller.files_service_job_forget(
        files.service.id,
        files.service.generation,
        job.controller,
    )?;
    host.job_forget(job.host)?;
    controller.unwatch_folder(watch);
    files.close();
    controller.retire_controller_service(files.service.id)?;
    pair.host.wait_released(Some(ServiceKind::Files));
    assert!(!old.is_cancelled(), "the sibling desktop is still live");

    controller.drop_controller_link(session.id)?;
    wait_for("the next connection generation", DEFAULT_WAIT, || {
        let now = controller.controller_session(session.id).ok()?;
        (now.phase == SessionPhase::Active && now.generation > session.generation).then_some(())
    });
    let owner = controller.controller_service(owner.id)?;
    let fresh = controller.open_desktop_service(owner.id, owner.generation)?;
    old.close();
    let remote = pair.host.serving(ServiceKind::Desktop, &pair.controller);
    let pictures = fresh.subscribe_video()?;
    host.publish_desktop_video(remote.id, remote.generation, keyframe(1, vec![1; 1024]))?;
    assert_eq!(
        next_picture(&pictures, "the reconnected picture").timestamp_us,
        1
    );
    drop(pictures);
    fresh.close();
    controller.retire_controller_service(owner.id)?;
    pair.host.wait_released(None);
    controller.disconnect_session(session.id)?;
    wait_for("both ends of the connection to stop", DEFAULT_WAIT, || {
        let now = controller.controller_session(session.id).ok()?;
        (matches!(now.phase, SessionPhase::Closed | SessionPhase::Failed(_))
            && host.hosted_sessions().ok()?.is_empty())
        .then_some(())
    });
    controller.forget_controller_session(session.id)?;
    drop((old, fresh, files));

    // Closing a record can signal a router or an input release without
    // waiting for its task. Include that work in the release time.
    wait_for(
        "the last owner to release its workers and routes",
        DEFAULT_WAIT,
        || {
            (controller.operation_counts() == OperationCounts::default()
                && host.operation_counts() == OperationCounts::default())
            .then_some(())
        },
    );
    Ok(start.elapsed())
}
