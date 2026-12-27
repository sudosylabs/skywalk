// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Admission before a scan, a peer request or a resume, and job identifiers
//! that outlive a forgotten job on either computer.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::{lock, Error, Shared, ACTIVE_STATES, MAX_ACTIVE_JOBS};

pub(in crate::core) struct Admissions {
    pending: AtomicUsize,
    /// Serialized separately from the records. Writing the counter holds
    /// neither the jobs lock nor the state lock.
    next: Mutex<u64>,
}

impl Default for Admissions {
    fn default() -> Self {
        Self {
            pending: AtomicUsize::new(0),
            next: Mutex::new(1),
        }
    }
}

/// A slot reserved until an active record takes its place or the attempt ends.
pub(super) struct Reservation<'a>(&'a AtomicUsize);

impl<'a> Reservation<'a> {
    pub(super) fn acquire(shared: &'a Shared) -> Result<Self, Error> {
        // Count and reserve under the same lock as insertion and reactivation.
        let jobs = lock(&shared.jobs);
        let pending = &shared.job_admissions.pending;
        let active = jobs
            .values()
            .filter(|record| ACTIVE_STATES.contains(&record.state))
            .count();
        if active + pending.load(Ordering::Relaxed) >= MAX_ACTIVE_JOBS {
            return Err(Error::Busy);
        }
        pending.fetch_add(1, Ordering::Relaxed);
        Ok(Self(pending))
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

const ID_FAILED: &str = "the next transfer number could not be saved";

impl Admissions {
    #[cfg(feature = "test-probes")]
    pub(in crate::core) fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }

    /// Reserve a local id before the other computer can see it. An id the
    /// other computer supplied must never be minted locally afterwards.
    pub(super) fn allocate(shared: &Shared, peer_id: Option<u64>) -> Result<u64, Error> {
        let dir = super::super::transfer::transfer_directory(shared)?;
        let mut next = lock(&shared.job_admissions.next);
        let id = *next;
        let following = id
            .max(peer_id.unwrap_or(0))
            .checked_add(1)
            .ok_or(Error::Busy)?;
        save_next(&dir, following).map_err(|_| Error::InvalidSetting(ID_FAILED))?;
        *next = following;
        Ok(id)
    }

    /// Incoming requests run on the network executor. Keep the durable
    /// write and any wait behind another writer off its workers.
    pub(super) async fn allocate_incoming(
        shared: &std::sync::Arc<Shared>,
        peer_id: Option<u64>,
    ) -> Result<u64, Error> {
        let shared = shared.clone();
        tokio::task::spawn_blocking(move || Self::allocate(&shared, peer_id))
            .await
            .map_err(|_| Error::InvalidSetting(ID_FAILED))?
    }

    /// Old installations have only journals. Keep their largest local
    /// or wire id even after the last of those records is forgotten.
    pub(super) fn restore(&self, dir: &std::path::Path, largest: u64, clean: bool) {
        let mut next = lock(&self.next);
        let read = std::fs::File::open(dir.join("next-job")).and_then(|mut file| {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            file.by_ref().take(9).read_to_end(&mut bytes)?;
            Ok(bytes)
        });
        let saved = match read {
            Ok(bytes) => <[u8; 8]>::try_from(bytes)
                .ok()
                .map(u64::from_le_bytes)
                .filter(|id| *id != 0),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && clean => Some(1),
            _ => None,
        };
        let Some(saved) = saved else {
            // Keep recovered work accessible, without reusing an unknown id.
            *next = u64::MAX;
            tracing::warn!(target: crate::trace::FILES, "the next transfer number could not be recovered");
            return;
        };
        *next = (*next).max(saved).max(largest.saturating_add(1));
        if *next > saved && save_next(dir, *next).is_err() {
            *next = u64::MAX;
            tracing::warn!(target: crate::trace::FILES, "the next transfer number could not be saved");
        }
    }
}

fn save_next(dir: &std::path::Path, next: u64) -> std::io::Result<()> {
    use std::io::Write as _;
    let temp = dir.join(format!("next-job-{}.tmp", rand::random::<u64>()));
    let mut file = std::fs::File::create_new(&temp)?;
    let result = (|| {
        file.write_all(&next.to_le_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, dir.join("next-job"))
    })();
    if let Err(error) = result {
        crate::ignored!(
            crate::trace::FILES,
            "a temporary transfer counter could not be removed",
            std::fs::remove_file(temp)
        );
        return Err(error);
    }
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::loopback_core;

    #[test]
    fn parallel_admissions_count_all_in_flight_work_and_release_every_slot() {
        let core = loopback_core();
        const ATTEMPTS: usize = MAX_ACTIVE_JOBS * 2;
        let gate = std::sync::Barrier::new(ATTEMPTS);
        std::thread::scope(|scope| {
            let attempts: Vec<_> = (0..ATTEMPTS)
                .map(|_| {
                    scope.spawn(|| {
                        let held = Reservation::acquire(&core.shared);
                        gate.wait();
                        held.is_ok()
                    })
                })
                .collect();
            let admitted = attempts
                .into_iter()
                .map(|task| task.join().unwrap())
                .filter(|ok| *ok)
                .count();
            assert_eq!(admitted, MAX_ACTIVE_JOBS);
        });
        let _slot = Reservation::acquire(&core.shared).unwrap();
        for id in 1..MAX_ACTIVE_JOBS as u64 {
            lock(&core.shared.jobs).insert(id, super::super::JobRecord::test_receiver_of(id, 1));
        }
        assert!(matches!(
            Reservation::acquire(&core.shared),
            Err(Error::Busy)
        ));
        drop(_slot);
        assert!(Reservation::acquire(&core.shared).is_ok());
        core.shutdown();
    }

    #[test]
    fn a_restart_remembers_forgotten_and_adopted_numbers() {
        let root = std::env::temp_dir().join(format!("skywalk-job-ids-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("blobs");
        for (adopted, expected) in [(Some(40), 1), (None, 41), (None, 42)] {
            let core = loopback_core();
            core.set_transfer_directory(&dir).unwrap();
            let id = Admissions::allocate(&core.shared, adopted).unwrap();
            assert_eq!(id, expected);
            let mut record = super::super::JobRecord::test_receiver_of(id, 1);
            record.enter(crate::JobState::Complete);
            lock(&core.shared.jobs).insert(id, record);
            super::super::save_jobs(&core.shared).unwrap();
            core.job_forget(id).unwrap();
            assert!(!dir.join(format!("jobs/{id}.jsonl")).exists());
            core.shutdown();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
