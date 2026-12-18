// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A host on another computer: the test agent (`skywalk-testkit agent`)
//! runs a scenario's host half on its own engine, and a suite on this
//! computer runs the controller half against it through a [`RemoteHost`].
//!
//! The two pair as the application pairs: the agent writes a `.skywalk` file
//! and prints its check digits; the suite opens the file and confirms those
//! digits ([`PEER_CHECK`]), then connects, and the agent's owner types the
//! digits the suite printed. Nobody is approved without a person reading
//! digits across. Each side's identity lives in memory and ends with its
//! process; the agent serves one controller per run.
//!
//! The suite then opens the agent's channel (`skywalk::probes::AgentChannel`)
//! and speaks [`Request`]s, each answered by one [`Reply`], as JSON. Both
//! sides must be built from the same sources ([`revision`]): the protocol
//! is edited in place, never negotiated. Scenarios are compiled into the
//! agent; a suite names one and never sends a command or a path to run.
//! A record names the area and the peer's fingerprint, never content.
//!
//! Times cross as each side's monotonic clock, related by an estimated
//! offset ([`clock`]). No file crosses between the two sides.

pub mod agent;
pub mod clock;
pub mod processes;
mod scenarios;
pub use scenarios::live::request as camera_request;

use std::fmt;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use skywalk::probes::AgentChannel;
use skywalk::{SessionPath, SessionPhase};

use crate::{Engine, Reach};

pub use clock::{ClockOffset, ClockSample};

/// The agent's pairing file a suite runs against, from `--peer`.
pub const PEER: &str = "SKYWALK_PEER";
/// The check digits the agent printed beside that file, from `--peer-check`.
pub const PEER_CHECK: &str = "SKYWALK_PEER_CHECK";

/// How long the agent's owner has to type the suite's digits: the engine
/// waits a minute for an answer, and the dial a little more.
const APPROVAL_WAIT: Duration = Duration::from_secs(75);
/// How long a request may take to be answered when it does not say.
const ANSWER_WAIT: Duration = Duration::from_secs(60);
/// How long a stop may take to be answered: a launched side is given 30 s
/// to quit and 10 s more to be ended (`scenarios::launch`), well inside.
const STOP_WAIT: Duration = Duration::from_secs(90);
/// The longest an `Await` waits on the agent.
pub const AWAIT_MOST: Duration = Duration::from_secs(10 * 60);

/// A request or reply with its sequence number: each reply carries its
/// request's, so an answer that arrives after its request gave up is told
/// apart from the next one's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Numbered<T> {
    pub id: u64,
    pub message: T,
}

/// What a computer runs: its operating system, architecture and build
/// profile. Never its name or its user's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Platform {
    pub os: String,
    pub arch: String,
    pub profile: String,
}

impl Platform {
    /// This process's platform.
    pub fn this() -> Self {
        Self {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
            .to_owned(),
        }
    }
}

/// What the suite asks of the agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    /// The first request: both sides must run the same [`revision`].
    Hello {
        revision: String,
        platform: Platform,
    },
    /// Starts the scenario `scenario` with `params`; one at a time.
    Start { scenario: String, params: Value },
    /// Waits up to `within_ms` for the running scenario's `what`.
    Await { what: String, within_ms: u64 },
    /// Ends the running scenario, returning what the agent recorded.
    Stop,
    /// The agent's clock now ([`clock::now_us`]); the suite asks several
    /// times to estimate how far it is from its own ([`ClockOffset`]).
    Clock,
}

/// The agent's answer to one [`Request`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// The answer to Hello: the agent's platform.
    Welcome { platform: Platform },
    /// The scenario started; `facts` are what the controller half needs.
    Ready { facts: Value },
    /// What was awaited happened.
    Done { facts: Value },
    /// The scenario ended; the agent's records since it started, as JSON
    /// lines.
    Report { records: Vec<String> },
    /// The agent's clock when it answered, in microseconds.
    Clock { us: u64 },
    /// The request was not carried out, and why.
    Refused { reason: String },
}

/// Why a peer could not be paired with or did not answer.
#[derive(Debug)]
pub enum PeerError {
    /// The engine refused, such as wrong digits or an expired file.
    Engine(skywalk::Error),
    /// The other side refused a request, saying why.
    Refused(String),
    /// The other side answered something this side does not speak.
    Malformed,
    /// The pairing file could not be read.
    File(std::io::Error),
}

impl fmt::Display for PeerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(error) => write!(formatter, "{error}"),
            Self::Refused(reason) => write!(formatter, "the agent refused: {reason}"),
            Self::Malformed => write!(formatter, "the other side answered out of protocol"),
            Self::File(error) => write!(formatter, "the pairing file could not be read: {error}"),
        }
    }
}

impl std::error::Error for PeerError {}

impl From<skywalk::Error> for PeerError {
    fn from(error: skywalk::Error) -> Self {
        Self::Engine(error)
    }
}

/// The revision both sides must share: a digest of the agent protocol and
/// its scenarios, so a suite and an agent built from different sources refuse
/// each other instead of misreading each other. Line endings are ignored, as a
/// Windows checkout writes them differently.
pub fn revision() -> String {
    const SOURCES: [&str; 12] = [
        include_str!("peer.rs"),
        include_str!("peer/agent.rs"),
        include_str!("peer/clock.rs"),
        include_str!("peer/processes.rs"),
        include_str!("peer/scenarios.rs"),
        include_str!("peer/scenarios/audio.rs"),
        include_str!("audio.rs"),
        include_str!("peer/scenarios/camera.rs"),
        include_str!("peer/scenarios/live.rs"),
        include_str!("peer/scenarios/desktop.rs"),
        include_str!("peer/scenarios/terminal.rs"),
        include_str!("terminal.rs"),
    ];
    let mut hasher = blake3::Hasher::new();
    for source in SOURCES {
        hasher.update(source.replace('\r', "").as_bytes());
    }
    hasher.finalize().to_hex()[..16].to_owned()
}

/// Sends one message on `channel`.
fn send<T: Serialize>(channel: &AgentChannel, message: &T) -> Result<(), PeerError> {
    let bytes = serde_json::to_vec(message).map_err(|_| PeerError::Malformed)?;
    Ok(channel.send(bytes)?)
}

/// The next message on `channel`, waiting up to `within`.
fn receive<T: for<'de> Deserialize<'de>>(
    channel: &AgentChannel,
    within: Duration,
) -> Result<T, PeerError> {
    let bytes = channel.recv(within)?;
    serde_json::from_slice(&bytes).map_err(|_| PeerError::Malformed)
}

/// The suite's side of a run against the agent: its own engine, which
/// other computers can reach, and its handle on the agent.
pub struct Remote {
    pub suite: Engine,
    pub host: RemoteHost,
    paths: Vec<crate::bench::PathSample>,
}

pub struct PathMonitor {
    stop: std::sync::mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<Vec<crate::bench::PathSample>>>,
}

impl PathMonitor {
    fn finish(&mut self) -> Vec<crate::bench::PathSample> {
        let _ = self.stop.send(());
        self.worker
            .take()
            .map(|w| w.join().expect("path sampler"))
            .unwrap_or_default()
    }
}

impl Drop for PathMonitor {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = self.stop.send(());
            let _ = worker.join();
        }
    }
}

impl Remote {
    /// The agent this run names ([`PEER`]), paired with an engine of the
    /// suite's own; `None` when the run names none. Fails the suite when
    /// the agent cannot be paired with: a run that names one never falls
    /// back to this computer alone.
    pub fn from_env() -> Option<Self> {
        std::env::var_os(PEER).filter(|file| !file.is_empty())?;
        let suite = Engine::reachable("controller", Reach::Network);
        let host = match RemoteHost::from_env(&suite)? {
            Ok(host) => host,
            Err(error) => panic!("the agent named by --peer could not be reached: {error}"),
        };
        Some(Self {
            suite,
            host,
            paths: Vec::new(),
        })
    }

    /// Sample before disconnecting. No polling on a latency-sensitive
    /// worker, and no detached sampler keeping the engine alive on unwind.
    pub fn monitor(&self, session: u64, workload: impl Into<String>) -> PathMonitor {
        let core = self.suite.core.clone();
        let workload = workload.into();
        let (stop, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let start = Instant::now();
            let mut samples = Vec::new();
            loop {
                samples.push(crate::bench::PathSample {
                    workload: workload.clone(),
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    selected: core
                        .session_paths(session)
                        .ok()
                        .and_then(|paths| paths.into_iter().find(|p| p.selected)),
                });
                if !matches!(
                    receiver.recv_timeout(Duration::from_millis(250)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
            samples
        });
        PathMonitor {
            stop,
            worker: Some(worker),
        }
    }

    pub fn measured(&mut self, mut monitor: PathMonitor) {
        self.paths.extend(monitor.finish());
    }

    /// What the bench records of the agent and the path to it.
    pub fn bench_peer(&self) -> crate::bench::Peer {
        crate::bench::Peer {
            platform: self.host.platform().clone(),
            paths: self.paths.clone(),
            clock_error_us: None,
        }
    }

    /// As [`Self::bench_peer`], for a run that converted the agent's times
    /// to within `bound_us` ([`ClockOffset::bound_us`]): it records how far
    /// off they may be.
    pub fn bench_peer_timed(&self, bound_us: u64) -> crate::bench::Peer {
        crate::bench::Peer {
            clock_error_us: Some(bound_us),
            ..self.bench_peer()
        }
    }
}

/// Fails a suite that runs both engines on this computer when its run
/// names a peer ([`PEER`]): it has no scenario for one, and running alone
/// instead would pass off one computer's result as two's.
pub(crate) fn refuse_peer() {
    if std::env::var_os(PEER).is_some_and(|file| !file.is_empty()) {
        panic!("no peer scenario: this suite runs both engines on this computer; run it without --peer");
    }
}

/// The suite's handle on the agent's engine: paired, connected and
/// greeted, ready to run scenarios.
pub struct RemoteHost {
    channel: AgentChannel,
    endpoint: String,
    session: u64,
    platform: Platform,
    /// The last request's sequence number.
    sent: u64,
}

impl RemoteHost {
    /// The agent this run names ([`PEER`], [`PEER_CHECK`]), paired with
    /// `engine`; `None` when the run names none.
    pub fn from_env(engine: &Engine) -> Option<Result<Self, PeerError>> {
        let file = std::env::var_os(PEER).filter(|file| !file.is_empty())?;
        Some((|| {
            let bytes = std::fs::read(&file).map_err(PeerError::File)?;
            let check = std::env::var(PEER_CHECK).unwrap_or_default();
            Self::pair(engine, &bytes, check.trim())
        })())
    }

    /// Pairs `engine` with the agent that wrote `file`, whose screen shows
    /// `check`; connects once the agent's owner typed the digits this
    /// prints; opens the agent's channel and greets it.
    pub fn pair(engine: &Engine, file: &[u8], check: &str) -> Result<Self, PeerError> {
        Self::pair_announcing(engine, file, check, |digits| {
            println!("type {digits} on the agent's terminal to approve this computer");
        })
    }

    /// As [`Self::pair`], telling `announce` the digits the agent's owner
    /// must type rather than printing them.
    pub fn pair_announcing(
        engine: &Engine,
        file: &[u8],
        check: &str,
        announce: impl FnOnce(&str),
    ) -> Result<Self, PeerError> {
        let preview = engine.core.open_pairing_file(file)?;
        engine.core.confirm_pairing(&preview, check)?;
        let events = engine.core.subscribe()?;
        let pending = engine.core.begin_connect_services(&preview.endpoint_id)?;
        if let Some(digits) =
            crate::session::control_check_or_end(&engine.core, &events, pending.id, APPROVAL_WAIT)
        {
            announce(&digits);
        }
        let session = active(engine, pending.id, APPROVAL_WAIT)?;
        let channel = engine.core.dial_agent(&preview.endpoint_id)?;
        let mut host = Self {
            channel,
            endpoint: preview.endpoint_id,
            session,
            platform: Platform::this(),
            sent: 0,
        };
        match host.ask(
            &Request::Hello {
                revision: revision(),
                platform: Platform::this(),
            },
            ANSWER_WAIT,
        )? {
            Reply::Welcome { platform } => host.platform = platform,
            Reply::Refused { reason } => return Err(PeerError::Refused(reason)),
            _ => return Err(PeerError::Malformed),
        }
        Ok(host)
    }

    /// The agent's endpoint id.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// What the agent's computer runs.
    pub fn platform(&self) -> &Platform {
        &self.platform
    }

    /// The path the suite's connection to the agent sends on now, as the
    /// engine sees it; `None` while it has none.
    pub fn path(&self, engine: &Engine) -> Option<SessionPath> {
        engine
            .core
            .session_paths(self.session)
            .ok()?
            .into_iter()
            .find(|path| path.selected)
    }

    /// Sends `request` and returns its answer, waiting up to `within`. An
    /// answer to an earlier request that gave up waiting is set aside.
    pub fn ask(&mut self, request: &Request, within: Duration) -> Result<Reply, PeerError> {
        self.sent += 1;
        let id = self.sent;
        send(
            &self.channel,
            &Numbered {
                id,
                message: request,
            },
        )?;
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let reply: Numbered<Reply> = receive(&self.channel, left)?;
            match reply.id.cmp(&id) {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => return Ok(reply.message),
                std::cmp::Ordering::Greater => return Err(PeerError::Malformed),
            }
        }
    }

    /// Starts `scenario` on the agent; the facts its controller half needs.
    pub fn start(&mut self, scenario: &str, params: Value) -> Result<Value, PeerError> {
        let request = Request::Start {
            scenario: scenario.to_owned(),
            params,
        };
        match self.ask(&request, ANSWER_WAIT)? {
            Reply::Ready { facts } => Ok(facts),
            Reply::Refused { reason } => Err(PeerError::Refused(reason)),
            _ => Err(PeerError::Malformed),
        }
    }

    /// Waits up to `within` for the running scenario's `what`.
    pub fn wait(&mut self, what: &str, within: Duration) -> Result<Value, PeerError> {
        let within = within.min(AWAIT_MOST);
        let request = Request::Await {
            what: what.to_owned(),
            within_ms: u64::try_from(within.as_millis()).unwrap_or(u64::MAX),
        };
        // The agent answers once it waited; the channel waits a little longer.
        match self.ask(&request, within.saturating_add(ANSWER_WAIT))? {
            Reply::Done { facts } => Ok(facts),
            Reply::Refused { reason } => Err(PeerError::Refused(reason)),
            _ => Err(PeerError::Malformed),
        }
    }

    /// Ends the running scenario; what the agent recorded while it ran.
    pub fn stop(&mut self) -> Result<Vec<String>, PeerError> {
        match self.ask(&Request::Stop, STOP_WAIT)? {
            Reply::Report { records } => Ok(records),
            Reply::Refused { reason } => Err(PeerError::Refused(reason)),
            _ => Err(PeerError::Malformed),
        }
    }

    /// How far the agent's clock is from this process's, from `pings`
    /// questions of its time: the fastest answer's estimate.
    pub fn clock_offset(&mut self, pings: usize) -> Result<ClockOffset, PeerError> {
        let mut samples = Vec::with_capacity(pings);
        for _ in 0..pings.max(1) {
            let asked_us = clock::now_us();
            let Reply::Clock { us } = self.ask(&Request::Clock, ANSWER_WAIT)? else {
                return Err(PeerError::Malformed);
            };
            samples.push(ClockSample {
                asked_us,
                agent_us: us,
                answered_us: clock::now_us(),
            });
        }
        ClockOffset::estimate(&samples).ok_or(PeerError::Malformed)
    }
}

/// `engine`'s controller session `id`, once active within `within`; a
/// refusal when it closed first.
fn active(engine: &Engine, id: u64, within: Duration) -> Result<u64, PeerError> {
    let started = Instant::now();
    loop {
        let session = engine.core.controller_session(id)?;
        match session.phase {
            SessionPhase::Active => return Ok(id),
            SessionPhase::Failed(_) | SessionPhase::Closed => {
                return Err(skywalk::Error::Unauthorized.into())
            }
            _ if started.elapsed() > within => return Err(skywalk::Error::Timeout.into()),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::agent::{Agent, Allowance};
    use super::*;
    use crate::{traced, wait_for, TestResult, DEFAULT_WAIT};
    use serde_json::json;

    /// The agent and a suite in one process pair by the agent's file and
    /// both computers' digits, as two computers do, and greet each other;
    /// a suite that confirms other digits pairs with nothing.
    #[test]
    fn a_suite_pairs_with_the_agent_by_its_file_and_digits() -> TestResult {
        let _trace = traced();
        let agent = Agent::open(Reach::Loopback)?;
        let file = agent.export(Duration::from_secs(60))?;
        let suite = Engine::start("controller");
        let wrong = crate::session::other_check(&file.check);
        assert!(
            matches!(
                RemoteHost::pair(&suite, &file.bytes, &wrong),
                Err(PeerError::Engine(skywalk::Error::PairingCheckMismatch))
            ),
            "other digits pair with nothing"
        );
        let (digits_tx, digits_rx) = std::sync::mpsc::channel::<String>();
        let digits_rx = std::sync::Mutex::new(digits_rx);
        std::thread::scope(|scope| -> TestResult {
            let serving = scope.spawn(|| {
                // The agent's owner types what the suite printed once it
                // connected; the agent's engine compares them with its own.
                let controller = agent.admit(Instant::now() + APPROVAL_WAIT, |_| {
                    digits_rx.lock().ok()?.recv_timeout(APPROVAL_WAIT).ok()
                })?;
                agent.serve(&controller, Duration::from_secs(10))
            });
            let mut host =
                RemoteHost::pair_announcing(&suite, &file.bytes, &file.check, |digits| {
                    digits_tx
                        .send(digits.to_owned())
                        .expect("the agent's owner");
                })?;
            assert_eq!(
                host.endpoint(),
                agent.engine().endpoint(),
                "the suite reached the agent"
            );
            assert_eq!(
                host.platform(),
                &Platform::this(),
                "the agent says what it runs"
            );
            assert!(
                matches!(host.start("fax", Value::Null), Err(PeerError::Refused(_))),
                "an agent runs only the scenarios compiled into it"
            );
            drop(host);
            let ending = serving.join().expect("the agent's thread")?;
            assert_eq!(
                ending,
                agent::Ending::PeerGone,
                "the agent ends with its suite"
            );
            Ok(())
        })
    }

    /// Runs `test` against an agent in this process, paired as two
    /// computers pair, which serves until the test drops its handle.
    fn with_agent(test: impl FnOnce(&Engine, &mut RemoteHost) -> TestResult) -> TestResult {
        with_agent_allowing(&[], |_agent, suite, host| test(suite, host))
    }

    /// As [`with_agent`], for an agent whose owner allowed `allowed`; the
    /// test also sees the agent's engine.
    fn with_agent_allowing(
        allowed: &[Allowance],
        test: impl FnOnce(&Engine, &Engine, &mut RemoteHost) -> TestResult,
    ) -> TestResult {
        let mut agent = Agent::open(Reach::Loopback)?;
        for allowance in allowed {
            agent.allow(*allowance)?;
        }
        with_configured_agent(agent, test)
    }

    fn with_configured_agent(
        agent: Agent,
        test: impl FnOnce(&Engine, &Engine, &mut RemoteHost) -> TestResult,
    ) -> TestResult {
        let file = agent.export(Duration::from_secs(60))?;
        let suite = Engine::start("controller");
        let (digits_tx, digits_rx) = std::sync::mpsc::channel::<String>();
        let digits_rx = std::sync::Mutex::new(digits_rx);
        std::thread::scope(|scope| -> TestResult {
            let serving = scope.spawn(|| {
                let controller = agent.admit(Instant::now() + APPROVAL_WAIT, |_| {
                    digits_rx.lock().ok()?.recv_timeout(APPROVAL_WAIT).ok()
                })?;
                agent.serve(&controller, Duration::from_secs(30))
            });
            let mut host =
                RemoteHost::pair_announcing(&suite, &file.bytes, &file.check, |digits| {
                    digits_tx
                        .send(digits.to_owned())
                        .expect("the agent's owner");
                })?;
            test(agent.engine(), &suite, &mut host)?;
            drop(host);
            serving.join().expect("the agent's thread")?;
            Ok(())
        })
    }

    #[test]
    fn a_sustained_camera_measurement_requires_the_owners_selection() -> TestResult {
        let _trace = traced();
        let mut agent = Agent::open(Reach::Loopback)?;
        let cameras = std::sync::Arc::new(crate::camera::StandInCameras::default());
        agent.camera_run("local".into(), cameras.clone(), agent::CameraRun::Sustained);
        with_configured_agent(agent, |_, _, host| {
            let facts = host.start("camera-live", json!({}))?;
            assert_eq!(facts["seconds"], 90);
            assert_eq!(agent::CameraRun::Sustained.limit().as_secs(), 94);
            assert_eq!(agent::CameraRun::Short.limit().as_secs(), 12);
            host.stop()?;
            assert_eq!(cameras.opened(), 0, "selection alone cannot start capture");
            Ok(())
        })
    }

    #[test]
    fn a_camera_only_agent_serves_one_capture_and_stops_it_with_the_scenario() -> TestResult {
        let _trace = traced();
        let cameras = std::sync::Arc::new(crate::camera::StandInCameras::default());
        let mut agent = Agent::open(Reach::Loopback)?;
        agent.camera_only("local".into(), cameras.clone());
        with_configured_agent(agent, |_, suite, host| {
            assert!(
                matches!(host.start("audio", json!({})), Err(PeerError::Refused(_))),
                "no unrelated service"
            );
            let facts = host.start("camera-live", json!({"seconds": 90}))?;
            assert_eq!(
                facts["seconds"], 8,
                "the viewer cannot extend the local limit"
            );
            let connection = suite.connect_services_to(host.endpoint())?;
            assert!(
                suite.open_desktop(&connection).is_err(),
                "camera consent cannot enable desktop viewing"
            );
            assert!(
                suite
                    .open_camera(&connection, crate::camera::config())
                    .is_err(),
                "the peer cannot choose a different format"
            );
            assert_eq!(cameras.opened(), 0, "the device stays closed");
            let stream = suite.open_camera(&connection, camera_request())?;
            let source = cameras.latest();
            assert_eq!(
                stream.config(),
                camera_request(),
                "only a public alias crosses the link"
            );
            source.publish(skywalk::EncodedFrame::h264(true, 42, vec![4; 20])?)?;
            let frame = stream
                .recv_timeout(crate::DEFAULT_WAIT)
                .expect("camera picture");
            assert_eq!(frame.timestamp_us, 42);
            let trace = host.wait("trace", crate::DEFAULT_WAIT)?;
            assert_eq!(trace["counts"]["offered"], 1);
            assert!(source.is_cancelled(), "collecting the trace ends capture");
            stream.close();
            suite.core.disconnect_session(connection.id)?;
            host.stop()?;
            assert!(
                matches!(
                    host.start("camera-live", json!({})),
                    Err(PeerError::Refused(_))
                ),
                "no second use"
            );
            Ok(())
        })
    }

    /// The agent answers its clock, and the suite's estimate of how far it
    /// is holds the truth within the error it states: in one process both
    /// read one clock, so the truth is no offset at all.
    #[test]
    fn the_clock_estimate_holds_the_truth_within_its_stated_error() -> TestResult {
        let _trace = traced();
        with_agent(|_suite, host| {
            let offset = host.clock_offset(10)?;
            assert!(
                offset.offset_us.unsigned_abs() <= offset.error_us(),
                "one clock: {offset:?} is within {} µs of no offset",
                offset.error_us()
            );
            let before = clock::now_us();
            let Reply::Clock { us } = host.ask(&Request::Clock, ANSWER_WAIT)? else {
                panic!("the agent answers its clock");
            };
            let after = clock::now_us();
            let converted = offset.suite_us(us);
            assert!(
                converted + offset.error_us() >= before && converted <= after + offset.error_us(),
                "a converted time falls within its error of when it was read"
            );
            Ok(())
        })
    }

    /// The desktop scenario serves its scripted screen, seen only, and
    /// says when it started by the agent's clock: every change it sends
    /// arrives after that start on the suite's clock, and stopping it
    /// shares nothing again.
    #[test]
    fn the_desktop_scenario_serves_a_scripted_screen_timed_by_the_agent() -> TestResult {
        let _trace = traced();
        with_agent(|suite, host| {
            let offset = host.clock_offset(10)?;
            assert!(
                matches!(
                    host.start("desktop", json!({ "script": "drawn" })),
                    Err(PeerError::Refused(_))
                ),
                "a script the scenario does not know is refused"
            );
            let facts = host.start(
                "desktop",
                json!({ "script": "ticking", "every_ms": 50, "share_percent": 30 }),
            )?;
            let started = offset.suite_instant(facts["started_us"].as_u64().expect("its start"));
            suite
                .core
                .set_window_decoders(crate::desktop::window_decoders(false))?;
            let connection = suite.connect_services_to(host.endpoint())?;
            let service = suite.open_desktop(&connection)?;
            let pictures = service.subscribe_video()?;
            let changes: Vec<Instant> =
                crate::desktop::watch_pictures(&pictures, Duration::from_secs(2))
                    .into_iter()
                    .filter(|(_, frame)| frame.role == skywalk::FrameRole::Changed)
                    .map(|(at, _)| at)
                    .collect();
            assert!(
                changes.len() >= 5,
                "the screen's changes arrive: {}",
                changes.len()
            );
            let error = Duration::from_micros(offset.error_us());
            assert!(
                changes.iter().all(|at| *at + error >= started),
                "no change arrives before the screen started"
            );
            drop(pictures);
            service.close();
            suite.core.disconnect_session(connection.id)?;
            host.stop()?;
            Ok(())
        })
    }

    /// The camera scenario sends the pictures asked for once the suite
    /// opens the camera, each stamped with the agent's clock, which the
    /// offset turns into a time before the picture arrived.
    #[test]
    fn the_camera_scenario_sends_pictures_stamped_with_the_agent_clock() -> TestResult {
        let _trace = traced();
        with_agent(|suite, host| {
            assert!(
                matches!(
                    host.start("camera-live", json!({})),
                    Err(PeerError::Refused(_))
                ),
                "network parameters can never enable a real camera"
            );
            let offset = host.clock_offset(10)?;
            let asked = clock::now_us();
            host.start(
                "camera",
                json!({ "pictures": 12, "bytes": 1024, "fps": 60 }),
            )?;
            let connection = suite.connect_services_to(host.endpoint())?;
            let owner = suite.core.attach_controller_service(
                connection.id,
                connection.generation,
                skywalk::ServiceKind::Camera,
            )?;
            let camera = suite.core.open_camera_service(
                owner.id,
                owner.generation,
                crate::camera::config(),
            )?;
            // A live stream drops a late picture and what depends on it until
            // the next keyframe, which a burst this short need not reach: the
            // first arrives, and every one that arrives says when it was sent.
            let mut stamps = Vec::new();
            let mut wait = crate::DEFAULT_WAIT;
            while let Some(frame) = camera.recv_timeout(wait) {
                stamps.push((offset.suite_us(frame.timestamp_us), clock::now_us()));
                if stamps.len() == 12 {
                    break;
                }
                wait = Duration::from_secs(1);
            }
            assert_eq!(
                host.wait("sent", Duration::from_secs(10))?,
                json!({ "sent": 12 })
            );
            assert!(!stamps.is_empty(), "the stream's pictures arrive");
            assert!(
                stamps
                    .iter()
                    .all(|(sent, arrived)| *sent <= arrived + offset.error_us()),
                "each picture was sent before it arrived: {stamps:?}"
            );
            assert!(
                stamps
                    .iter()
                    .all(|(sent, _)| sent + offset.error_us() >= asked),
                "and after the scenario was asked to start: {stamps:?} from {asked}"
            );
            camera.close();
            suite.core.disconnect_session(connection.id)?;
            host.stop()?;
            Ok(())
        })
    }

    /// The terminal scenario gives the paired computer a real shell, so it
    /// runs only when the agent's owner allowed exactly that: allowing the
    /// disk is not enough.
    #[test]
    fn the_terminal_scenario_needs_the_owner_s_allowance() -> TestResult {
        let _trace = traced();
        with_agent_allowing(&[Allowance::Files], |agent, _suite, host| {
            assert!(
                matches!(
                    host.start("terminal", Value::Null),
                    Err(PeerError::Refused(reason)) if reason.contains("--allow terminal")
                ),
                "the terminal scenario needs --allow terminal"
            );
            assert_eq!(
                agent.core.sharing_policy()?,
                crate::NOTHING_SHARED,
                "a refused scenario shares nothing"
            );
            Ok(())
        })
    }

    /// The files scenario shares the agent's whole disk, so it runs only
    /// when the agent's owner allowed exactly that, and without the
    /// allowance the agent's disk is never readied to share. Allowed, the
    /// paired computer reaches the disk only while the scenario runs, at
    /// the inbox the agent names, and once it stops is refused again and
    /// the inbox is gone.
    #[test]
    fn the_files_scenario_shares_the_disk_only_while_its_owner_allows_it() -> TestResult {
        let _trace = traced();
        with_agent_allowing(&[Allowance::Terminal], |agent, _suite, host| {
            assert!(
                matches!(
                    host.start("files", Value::Null),
                    Err(PeerError::Refused(reason)) if reason.contains("--allow files")
                ),
                "the files scenario needs --allow files"
            );
            assert!(
                agent.core.file_roots()?.is_empty(),
                "an agent not allowed files never readies its disk"
            );
            Ok(())
        })?;
        with_agent_allowing(&[Allowance::Files], |agent, suite, host| {
            assert!(
                suite.files_at(host.endpoint()).is_err(),
                "before the scenario the paired computer cannot reach the disk"
            );
            let facts = host.start("files", Value::Null)?;
            let (Some(root), Some(inbox)) = (facts["root"].as_u64(), facts["inbox"].as_str())
            else {
                panic!("the files scenario says where uploads land: {facts}");
            };
            let files = suite.files_at(host.endpoint())?;
            let listed = files.pipe.list(root, inbox, 0, 10)?;
            assert_eq!(listed.total, 0, "the inbox starts empty");
            let folder = agent
                .core
                .file_roots()?
                .into_iter()
                .find_map(|(id, path)| {
                    (id == root).then(|| inbox.split('/').fold(path, |path, step| path.join(step)))
                })
                .ok_or("the inbox's root is shared")?;
            assert!(folder.is_dir(), "the inbox is a folder of the agent's");
            assert!(
                !folder.starts_with(agent.folder()),
                "the inbox is the scenario's own, not the engine's folder"
            );
            host.stop()?;
            let after = files.pipe.list(root, inbox, 0, 10);
            assert!(
                matches!(
                    after,
                    Err(skywalk::Error::NoSession | skywalk::Error::TransferDenied)
                ),
                "once the scenario stopped the disk is out of reach: {after:?}"
            );
            assert_eq!(
                agent.core.sharing_policy()?,
                crate::NOTHING_SHARED,
                "the agent shares nothing again"
            );
            assert!(!folder.exists(), "the inbox is removed");
            suite.core.disconnect_session(files.connection.id)?;
            Ok(())
        })
    }

    /// The engine ([`skywalk::Core::engine_key`]) whose serves the next test
    /// parks: set before its job starts, which may serve at once.
    static PARK_TARGET: std::sync::Mutex<Option<usize>> = std::sync::Mutex::new(None);
    /// Whether the parked serve arrived, and whether it may go on.
    static PARK_STATE: std::sync::Mutex<(bool, bool)> = std::sync::Mutex::new((false, false));
    static PARK_CHANGED: std::sync::Condvar = std::sync::Condvar::new();

    /// Parks the targeted serve with its source open until released; any
    /// other serve goes on at once.
    fn park_serve(engine: usize, _job: u64) {
        if *PARK_TARGET.lock().expect("the park target") != Some(engine) {
            return;
        }
        let mut state = PARK_STATE.lock().expect("the park state");
        state.0 = true;
        PARK_CHANGED.notify_all();
        while !state.1 {
            state = PARK_CHANGED.wait(state).expect("the park state");
        }
    }

    /// An upload to the agent still in flight when the files scenario stops
    /// does not complete: stopping withdraws Files sharing, the agent's job
    /// ends without the file, and nothing lands in the inbox, which is gone.
    #[test]
    fn an_upload_in_flight_when_the_files_scenario_stops_lands_nothing() -> TestResult {
        let _trace = traced();
        with_agent_allowing(&[Allowance::Files], |agent, suite, host| {
            let facts = host.start("files", Value::Null)?;
            let (Some(root), Some(inbox)) = (facts["root"].as_u64(), facts["inbox"].as_str())
            else {
                panic!("the files scenario says where uploads land: {facts}");
            };
            let inbox_folder = agent
                .core
                .file_roots()?
                .into_iter()
                .find_map(|(id, path)| {
                    (id == root).then(|| inbox.split('/').fold(path, |path, step| path.join(step)))
                })
                .ok_or("the inbox's root is shared")?;
            std::fs::write(
                suite.folder().join("in-flight.bin"),
                crate::files::payload(256 * 1024, 1901),
            )?;
            // The agent fetches what it receives, so the suite shares Files
            // with it for the upload.
            suite.core.set_desktop_sharing(skywalk::Grants {
                transfer: true,
                ..skywalk::Grants::default()
            })?;
            let files = suite.files_at(host.endpoint())?;
            let here = suite.location();
            let (folder, names) = crate::files::source(&here.path("in-flight.bin"));
            *PARK_STATE.lock().expect("the park state") = (false, false);
            *PARK_TARGET.lock().expect("the park target") = Some(suite.core.engine_key());
            skywalk::Core::set_serve_source_probe(Some(park_serve));
            suite.core.files_service_upload(
                files.service.id,
                files.service.generation,
                here.root,
                &folder,
                &names,
                root,
                inbox,
            )?;
            let parked = {
                let state = PARK_STATE.lock().expect("the park state");
                let (state, timeout) = PARK_CHANGED
                    .wait_timeout_while(state, DEFAULT_WAIT, |state| !state.0)
                    .expect("the park state");
                !timeout.timed_out() && state.0
            };
            let stopped = host.stop();
            {
                let mut state = PARK_STATE.lock().expect("the park state");
                state.1 = true;
                PARK_CHANGED.notify_all();
            }
            skywalk::Core::set_serve_source_probe(None);
            *PARK_TARGET.lock().expect("the park target") = None;
            assert!(parked, "the agent's fetch reached the suite's serve");
            stopped?;
            let ended = wait_for("the agent's job to end", DEFAULT_WAIT, || {
                let jobs = agent.core.job_list().ok()?;
                let job = jobs.into_iter().find(|job| !job.sender)?;
                (job.state != skywalk::JobState::Transferring).then_some(job)
            });
            assert_ne!(
                ended.state,
                skywalk::JobState::Complete,
                "an upload in flight at the stop does not complete: {ended:?}"
            );
            assert_eq!(ended.files_done, 0, "no file landed: {ended:?}");
            crate::holds("the inbox staying gone", Duration::from_millis(500), || {
                !inbox_folder.exists()
            });
            suite.core.disconnect_session(files.connection.id)?;
            Ok(())
        })
    }

    /// While the terminal scenario runs the agent shares its shell and
    /// nothing else, keeps none past its connection, and runs it in the
    /// scenario's own folder; stopping it ends the shell and everything it
    /// started, in the background or under `nohup` too, removes the folder
    /// and shares nothing again, and the shell cannot be resumed. Nothing
    /// typed or printed is recorded, on either side or in the agent's
    /// report.
    #[test]
    fn the_terminal_scenario_shares_a_shell_in_its_own_folder_until_stopped() -> TestResult {
        use crate::peer::processes::runs;
        use crate::terminal::{contains, read_until, start_lingering, ENTER, OUTPUT_FILE, SIZE};
        use skywalk::terminal::TerminalOptions;
        use skywalk::{ServicePermissions, SharingPolicy};

        let trace = traced();
        with_agent_allowing(&[Allowance::Terminal], |agent, suite, host| {
            let facts = host.start("terminal", json!({ "output_bytes": 4096 }))?;
            assert_eq!(
                facts,
                json!({ "output_file": OUTPUT_FILE }),
                "the agent wrote the file a shell types"
            );
            assert_eq!(
                agent.core.sharing_policy()?,
                SharingPolicy {
                    terminal: true,
                    unattended: true,
                    ..SharingPolicy::default()
                },
                "the agent shares the terminal, unattended, and nothing else"
            );
            assert_eq!(
                agent.core.service_permissions(&suite.endpoint())?,
                ServicePermissions {
                    terminal: true,
                    ..ServicePermissions::default()
                },
                "the suite may open the agent's terminal and nothing else"
            );
            let connection = suite.connect_services_to(host.endpoint())?;
            let options = |persistent| TerminalOptions {
                size: SIZE,
                persistent,
                resume_id: None,
            };
            // Asked to keep the shell, the agent opens an ordinary one.
            let terminal = suite.open_terminal(&connection, options(true))?;
            let shell = terminal.session();
            assert!(
                !shell.persistent,
                "no shell is kept past its connection: {shell:?}"
            );
            let mut processes = start_lingering(&terminal);
            processes.push(shell.process_id);
            assert!(
                processes.iter().all(|pid| runs(*pid)),
                "the shell and what it started run"
            );

            // The typed line holds a quote or caret the printed one lacks.
            #[cfg(unix)]
            let (typed, printed) = ("echo 'skywalk-pr''inted'; pwd", "skywalk-printed");
            #[cfg(windows)]
            let (typed, printed) = ("echo skywalk-pr^inted & cd", "skywalk-printed");
            terminal.input(format!("{typed}{ENTER}").as_bytes())?;
            let mut output = Vec::new();
            read_until(
                &terminal,
                &mut output,
                "the shell's answer",
                Duration::from_secs(20),
                |output| contains(output, printed) && contains(output, "skywalk-testkit-terminal-"),
            );
            let text = String::from_utf8_lossy(&output);
            // The folder as the shell printed it: a console wraps it in
            // control sequences and, on Windows, a `>` prompt.
            let folder = text
                .lines()
                .filter(|line| !line.contains(typed))
                .find_map(|line| {
                    let at = line.find("skywalk-testkit-terminal-")?;
                    let bounded = |c: char| c.is_whitespace() || c.is_control() || c == '>';
                    let start = line[..at].rfind(bounded).map_or(0, |at| at + 1);
                    let end = line[at..].find(bounded).map_or(line.len(), |end| at + end);
                    Some(std::path::PathBuf::from(&line[start..end]))
                })
                .expect("the shell names its folder");
            assert!(
                folder.join(OUTPUT_FILE).is_file(),
                "the shell works in the scenario's folder: {}",
                folder.display()
            );
            assert!(
                !folder.starts_with(agent.folder()),
                "never in the agent engine's own folder"
            );

            let records = host.stop()?;
            assert!(
                agent.core.hosted_terminal_sessions()?.is_empty(),
                "no shell outlives the stop"
            );
            assert!(
                processes.iter().all(|pid| !runs(*pid)),
                "neither the shell nor anything it started outlives the stop: {:?}",
                processes
                    .iter()
                    .filter(|pid| runs(**pid))
                    .collect::<Vec<_>>()
            );
            assert!(
                suite
                    .open_terminal(
                        &connection,
                        TerminalOptions {
                            resume_id: Some(shell.id.clone()),
                            ..options(true)
                        }
                    )
                    .is_err(),
                "a stopped shell cannot be resumed"
            );
            assert!(!folder.exists(), "the scenario's folder is removed");
            assert_eq!(
                agent.core.sharing_policy()?,
                crate::NOTHING_SHARED,
                "the agent shares nothing again"
            );
            assert!(
                agent.core.terminal_policy()?.allow_persistence,
                "the agent's own terminal policy is as it was"
            );
            for content in [typed, printed] {
                assert!(
                    records.iter().all(|record| !record.contains(content)),
                    "the agent's report holds no terminal content"
                );
            }
            trace.assert_unrecorded("terminal content", &[typed, printed]);
            suite.core.disconnect_session(connection.id)?;
            Ok(())
        })
    }

    /// A request that gave up waiting does not shift the answers: its late
    /// reply is set aside and the next request gets its own.
    #[test]
    fn a_late_answer_is_not_taken_for_the_next_one() -> TestResult {
        let _trace = traced();
        with_agent(|_suite, host| {
            host.start("camera", json!({ "pictures": 1 }))?;
            let waited = host.ask(
                &Request::Await {
                    what: "sent".to_owned(),
                    within_ms: 300,
                },
                Duration::from_millis(20),
            );
            assert!(
                matches!(waited, Err(PeerError::Engine(skywalk::Error::Timeout))),
                "the suite stops waiting before the agent answers: {waited:?}"
            );
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                matches!(host.ask(&Request::Clock, ANSWER_WAIT)?, Reply::Clock { .. }),
                "the clock request gets the clock, not the late refusal"
            );
            host.stop()?;
            Ok(())
        })
    }

    /// A suite built from other sources is refused at Hello, and the agent
    /// says so instead of serving it.
    #[test]
    fn an_agent_refuses_a_suite_of_another_revision() -> TestResult {
        let _trace = traced();
        let agent = Agent::open(Reach::Loopback)?;
        let file = agent.export(Duration::from_secs(60))?;
        let suite = Engine::start("controller");
        let preview = suite.core.open_pairing_file(&file.bytes)?;
        suite.core.confirm_pairing(&preview, &file.check)?;
        let (digits_tx, digits_rx) = std::sync::mpsc::channel::<String>();
        let digits_rx = std::sync::Mutex::new(digits_rx);
        let events = suite.core.subscribe()?;
        std::thread::scope(|scope| -> TestResult {
            let serving = scope.spawn(|| {
                let controller = agent.admit(Instant::now() + APPROVAL_WAIT, |_| {
                    digits_rx.lock().ok()?.recv_timeout(APPROVAL_WAIT).ok()
                })?;
                agent.serve(&controller, Duration::from_secs(10))
            });
            let pending = suite.core.begin_connect_services(&preview.endpoint_id)?;
            digits_tx
                .send(crate::session::wait_control_check(&events, APPROVAL_WAIT))
                .expect("the agent's owner");
            active(&suite, pending.id, APPROVAL_WAIT)?;
            let channel = suite.core.dial_agent(&preview.endpoint_id)?;
            send(
                &channel,
                &Numbered {
                    id: 1,
                    message: Request::Hello {
                        revision: "another".to_owned(),
                        platform: Platform::this(),
                    },
                },
            )?;
            let Numbered { id, message: reply } =
                receive::<Numbered<Reply>>(&channel, ANSWER_WAIT)?;
            assert_eq!(id, 1, "the refusal answers the Hello");
            assert!(
                matches!(&reply, Reply::Refused { reason } if reason.contains("revision")),
                "a suite of another revision is refused: {reply:?}"
            );
            assert!(
                matches!(
                    serving.join().expect("the agent's thread"),
                    Err(PeerError::Refused(_))
                ),
                "the agent ends rather than serve it"
            );
            Ok(())
        })
    }
}
