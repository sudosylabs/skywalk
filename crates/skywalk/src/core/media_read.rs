// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Linux and macOS receivers can see periodic batches on a power-saving wireless
//! link. After a delayed batch, probe the selected LAN path briefly while
//! sound or pictures keep arriving. The stream lease owns the read and its
//! timer. No application data or device settings are involved.

use std::future::Future;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::{endpoint::Connection, TransportAddr};

use super::{live_session, lock, Shared};
use crate::{Error, ServiceInfo};

const INTERVAL: Duration = Duration::from_millis(10);
const IDLE: Duration = Duration::from_millis(200);
const PROBE_WINDOW: Duration = Duration::from_secs(10);
const REPEAT_WINDOW: Duration = Duration::from_secs(60);

/// One rate limit across audio and camera readers on a session.
#[derive(Clone, Default)]
pub(super) struct Budget(Arc<Mutex<Option<Instant>>>);

impl Budget {
    fn reserve(&self, now: Instant) -> bool {
        let mut last = lock(&self.0);
        if last.is_some_and(|at| now.saturating_duration_since(at) < INTERVAL) {
            return false;
        }
        *last = Some(now);
        true
    }
}

#[derive(Default)]
pub(super) struct Cadence {
    budget: Budget,
    last: Option<Instant>,
    delayed: bool,
    until: Option<Instant>,
    next: Option<Instant>,
}

impl Cadence {
    /// There is no frame cadence to observe while the host starts a camera.
    /// A slow start gets a short window of its own. It ends with the reply
    /// and never seeds the burst detector used during playback.
    pub(super) fn opening(&self, now: Instant) -> Self {
        Self {
            budget: self.budget.clone(),
            next: Some(now + Duration::from_millis(100)),
            until: Some(now + Duration::from_millis(500)),
            ..Self::default()
        }
    }

    pub(super) fn new(shared: &Shared, info: &ServiceInfo) -> Result<Self, Error> {
        let state = lock(&shared.state);
        let session = live_session(&state, false, info.connection_id)?;
        if session.generation != info.generation {
            return Err(Error::StaleSession);
        }
        Ok(Self {
            budget: session.media_pings.clone(),
            ..Self::default()
        })
    }

    pub(super) fn received(&mut self, now: Instant) {
        let Some(last) = self.last.replace(now) else {
            return;
        };
        let gap = now.saturating_duration_since(last);
        if gap >= IDLE {
            self.until = None;
            self.next = None;
        }
        // A slow frame rate alone is not evidence of batching. Require
        // a second picture or audio packet almost immediately after a gap.
        if self.delayed && gap <= Duration::from_millis(8) && self.next.is_none() {
            // Some wireless paths resume batching within a few frames of
            // expiry. Back off how often we retest those paths. Batches
            // during an active window still cannot extend its deadline.
            let repeated = self.until.is_some_and(|end| now >= end && now - end < IDLE);
            let window = if repeated {
                REPEAT_WINDOW
            } else {
                PROBE_WINDOW
            };
            self.until = Some(now + window);
            self.next = Some(now);
        }
        self.delayed = gap >= Duration::from_millis(50);
    }

    fn deadline(&self, now: Instant) -> Option<Instant> {
        let next = self.next?.max(now);
        (next < self.until? && self.last.is_none_or(|last| next < last + IDLE)).then_some(next)
    }

    /// Keep polling the same read across timer wakes. Restarting a partial
    /// length-prefixed read would lose the framing of the whole stream.
    pub(super) async fn read<F: Future>(&mut self, link: &Connection, read: F) -> F::Output {
        self.read_with(read, || {
            let paths = link.paths();
            let Some(path) = paths.iter().find(|p| p.is_selected()) else {
                return false;
            };
            matches!(path.remote_addr(), TransportAddr::Ip(addr) if local(addr.ip())) && path.ping()
        })
        .await
    }

    async fn read_with<F: Future>(
        &mut self,
        read: F,
        mut probe: impl FnMut() -> bool,
    ) -> F::Output {
        tokio::pin!(read);
        while let Some(next) = self.deadline(Instant::now()) {
            tokio::select! {
                biased;
                result = &mut read => return result,
                _ = tokio::time::sleep_until(next.into()) => {}
            }
            let now = Instant::now();
            // The runtime may have slept past the idle or probe deadline.
            if self.deadline(now).is_none() {
                break;
            }
            if self.budget.reserve(now) && !probe() {
                self.until = None;
                break;
            }
            self.next = Some(now + INTERVAL);
        }
        self.next = None;
        read.await
    }
}

fn local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_waits_for_a_slow_reply_and_expires_without_a_frame() {
        let start = Instant::now();
        let playback = Cadence::default();
        let opening = playback.opening(start);
        assert_eq!(
            opening.deadline(start),
            Some(start + Duration::from_millis(100))
        );
        assert!(opening
            .deadline(start + Duration::from_millis(500))
            .is_none());
        assert!(opening.budget.reserve(start));
        assert!(!playback.budget.reserve(start));
        assert!(playback.deadline(start).is_none());
    }

    #[test]
    fn only_a_burst_after_a_gap_starts_a_bounded_probe() {
        let start = Instant::now();
        let mut cadence = Cadence::default();
        for ms in [0, 20, 40, 100, 160] {
            cadence.received(start + Duration::from_millis(ms));
            assert!(cadence.deadline(start).is_none());
        }
        let burst = start + Duration::from_millis(163);
        cadence.received(burst);
        assert_eq!(cadence.deadline(burst), Some(burst));
        assert!(cadence.deadline(burst + IDLE).is_none(), "stop on silence");
        for ms in [50, 51, 100, 160, 161] {
            cadence.received(burst + Duration::from_millis(ms));
        }
        let end = burst + PROBE_WINDOW;
        cadence.received(end - INTERVAL);
        assert!(
            cadence.deadline(end).is_none(),
            "batches cannot extend a window"
        );
    }

    #[tokio::test]
    async fn only_bunching_immediately_after_expiry_earns_a_longer_window() {
        let end = Instant::now();
        for (gap, window) in [
            (100, REPEAT_WINDOW),
            (200, PROBE_WINDOW),
            (500, PROBE_WINDOW),
        ] {
            let mut cadence = Cadence {
                last: Some(end - Duration::from_millis(10)),
                next: Some(end),
                until: Some(end),
                ..Cadence::default()
            };
            cadence
                .read_with(std::future::ready(()), || panic!("expired probe"))
                .await;
            let burst = end + Duration::from_millis(gap);
            cadence.received(burst - Duration::from_millis(2));
            cadence.received(burst);
            assert_eq!(cadence.until, Some(burst + window));
            assert_eq!(cadence.deadline(burst), Some(burst));
            assert!(cadence.deadline(burst + IDLE).is_none());
            cadence.received(burst + Duration::from_millis(80));
            cadence.received(burst + Duration::from_millis(82));
            assert_eq!(cadence.until, Some(burst + window));
        }
    }

    #[tokio::test]
    async fn a_path_change_keeps_the_partially_read_frame() {
        let now = Instant::now();
        let mut cadence = Cadence::default();
        for ms in [65, 5, 0] {
            cadence.received(now - Duration::from_millis(ms));
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut remaining = Some(send);
        let prefix = std::cell::Cell::new(None);
        let frame = async {
            prefix.set(Some(2));
            tokio::time::timeout(Duration::from_secs(2), receive)
                .await
                .unwrap()
                .unwrap()
        };
        let bytes = cadence
            .read_with(frame, || {
                assert_eq!(prefix.get(), Some(2));
                remaining.take().unwrap().send([7, 8]).unwrap();
                false
            })
            .await;
        assert_eq!(bytes, [7, 8]);
        assert!(remaining.is_none());
        assert!(cadence.next.is_none());
        assert!(cadence.until.is_none(), "route loss forgets the old window");
    }

    #[test]
    fn simultaneous_services_share_one_rate_limit() {
        let now = Instant::now();
        let audio = Budget::default();
        let camera = audio.clone();
        assert!(audio.reserve(now));
        assert!(!camera.reserve(now + INTERVAL / 2));
        assert!(camera.reserve(now + INTERVAL));
        assert!(!audio.reserve(now));
    }

    #[test]
    fn public_and_loopback_addresses_never_qualify() {
        for ip in ["127.0.0.1", "::1", "192.0.2.1", "2001:db8::1"] {
            assert!(!local(ip.parse().unwrap()));
        }
        for ip in ["10.1.1.1", "::ffff:192.168.3.4", "fd00::1"] {
            assert!(local(ip.parse().unwrap()));
        }
    }
}
