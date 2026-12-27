// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The test agent as a person runs it (`skywalk-testkit agent`): it writes
//! a pairing file and its digits, approves one computer by the digits typed
//! on its terminal, serves that computer's suite, refuses every other
//! computer that opens the same file, and stops on its own when nothing is
//! asked of it.

#[path = "agent/channel.rs"]
mod channel;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use skywalk_testkit::peer::processes::runs;
use skywalk_testkit::peer::{PeerError, RemoteHost};
use skywalk_testkit::{terminal, traced, wait_for, Engine, Scratch, TestResult};

/// How long the agent waits for a request before it stops, in seconds.
const IDLE: u64 = 10;
/// How long a line the agent prints may take.
const LINE_WAIT: Duration = Duration::from_secs(60);

/// The agent's process, killed if a test fails before it exits.
struct AgentProcess {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl AgentProcess {
    /// The agent writing its pairing file to `file`, with `args` added to
    /// its command line and `env` to its environment.
    fn start_with(file: &std::path::Path, args: &[&str], env: &[(&str, &std::path::Path)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_skywalk-testkit"))
            .args(["agent", "--loopback", "--ttl", "60", "--idle"])
            .arg(IDLE.to_string())
            .arg("--out")
            .arg(file)
            .args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the agent starts");
        let stdin = child.stdin.take().expect("the agent's input");
        let stdout = child.stdout.take().expect("the agent's output");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
        }
    }

    /// The next line the agent prints that starts with `prefix`.
    fn line(&self, prefix: &str) -> String {
        let deadline = Instant::now() + LINE_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("the agent did not print {prefix:?}"));
            if line.starts_with(prefix) {
                return line;
            }
        }
    }

    /// Types `text` and Return on the agent's terminal.
    fn type_line(&mut self, text: &str) {
        writeln!(self.stdin, "{text}").expect("the agent reads its terminal");
    }

    /// The agent's exit status, once it exited within `within`.
    fn exited(&mut self, within: Duration) -> std::process::ExitStatus {
        wait_for("the agent to stop", within, || {
            self.child.try_wait().expect("the agent's status")
        })
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The agent writes its file and digits; a suite that confirms them and
/// whose digits the agent's owner types is served; a second computer
/// opening the same file is refused; and the agent stops once nothing is
/// asked of it for its idle limit. Its owner allowed the files scenario,
/// and the agent says when that scenario shares this computer's disk and
/// when it no longer does.
#[test]
fn the_agent_serves_the_one_computer_its_owner_approved_and_stops_when_idle() -> TestResult {
    let _trace = traced();
    let scratch = Scratch::new("agent");
    let file = scratch.join("agent.skywalk");
    let mut agent = AgentProcess::start_with(&file, &["--allow", "files"], &[]);
    let check = agent.line("check digits: ")["check digits: ".len()..][..6].to_owned();
    let bytes = std::fs::read(&file)?;

    let suite = Engine::start("controller");
    let mut host = std::thread::scope(|scope| {
        let (digits_tx, digits_rx) = std::sync::mpsc::channel::<String>();
        let pairing = scope.spawn(|| {
            RemoteHost::pair_announcing(&suite, &bytes, &check, move |digits| {
                digits_tx
                    .send(digits.to_owned())
                    .expect("the digits' reader");
            })
        });
        agent.line("a computer asks to be approved");
        agent.type_line(&digits_rx.recv().expect("the controller's digits"));
        pairing.join().expect("the pairing thread")
    })?;
    agent.line("approved");
    let facts = host.start("files", Value::Null)?;
    assert!(
        facts["root"].is_u64() && facts["inbox"].is_string(),
        "the files scenario says where uploads land: {facts}"
    );
    agent.line("the paired computer may now read and change this computer's whole disk");
    let intruder = Engine::start("intruder");
    assert!(
        matches!(
            RemoteHost::pair(&intruder, &bytes, &check),
            Err(PeerError::Engine(skywalk::Error::Unauthorized))
        ),
        "the file admits no second computer"
    );

    let records = host.stop()?;
    agent.line("the paired computer no longer has this computer's disk");
    assert!(
        records.iter().all(|record| {
            serde_json::from_str::<Value>(record).is_ok_and(|event| event["engine"] == "agent")
        }),
        "every record the agent reports is its engine's: {records:?}"
    );

    agent.line(&format!("nothing was asked for {IDLE} s"));
    assert!(
        agent.exited(Duration::from_secs(10)).success(),
        "an idle agent stops cleanly"
    );
    drop(host);
    Ok(())
}

/// An agent started with `args`, and a suite in this process paired with
/// it as a person pairs them.
fn paired(
    scratch: &Scratch,
    args: &[&str],
) -> Result<(AgentProcess, Engine, RemoteHost), PeerError> {
    let file = scratch.join("agent.skywalk");
    let mut agent = AgentProcess::start_with(&file, args, &[]);
    let check = agent.line("check digits: ")["check digits: ".len()..][..6].to_owned();
    let bytes = std::fs::read(&file).map_err(PeerError::File)?;
    let suite = Engine::start("controller");
    let host = std::thread::scope(|scope| {
        let (digits_tx, digits_rx) = std::sync::mpsc::channel::<String>();
        let pairing = scope.spawn(|| {
            RemoteHost::pair_announcing(&suite, &bytes, &check, move |digits| {
                digits_tx
                    .send(digits.to_owned())
                    .expect("the digits' reader");
            })
        });
        agent.line("a computer asks to be approved");
        agent.type_line(&digits_rx.recv().expect("the controller's digits"));
        pairing.join().expect("the pairing thread")
    })?;
    agent.line("approved");
    Ok((agent, suite, host))
}

/// A shell the terminal scenario shares, opened from the suite: the folder
/// the agent named for it, and the ids of the shell and of what it started
/// that a terminal's own ending leaves running.
struct SharedShell {
    folder: std::path::PathBuf,
    processes: Vec<u32>,
    _terminal: skywalk::RemoteTerminalService,
}

impl SharedShell {
    fn open(
        agent: &AgentProcess,
        suite: &Engine,
        host: &mut RemoteHost,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        host.start("terminal", Value::Null)?;
        let opened = agent.line("the paired computer now has a shell on this computer");
        let folder = std::path::PathBuf::from(
            opened
                .split_once("working in ")
                .ok_or("the agent names the shell's folder")?
                .1,
        );
        assert!(folder.is_dir(), "the shell's folder exists while it runs");
        let connection = suite.connect_services_to(host.endpoint())?;
        let terminal = suite.open_terminal(
            &connection,
            skywalk::terminal::TerminalOptions {
                size: terminal::SIZE,
                persistent: false,
                resume_id: None,
            },
        )?;
        let mut processes = terminal::start_lingering(&terminal);
        processes.push(terminal.session().process_id);
        assert!(
            processes.iter().all(|pid| runs(*pid)),
            "the shell and what it started run"
        );
        Ok(Self {
            folder,
            processes,
            _terminal: terminal,
        })
    }

    /// Asserts the agent said the shell ended and its folder went, and
    /// that nothing of it is left.
    fn assert_ended(&self, agent: &AgentProcess) {
        let ended = agent.line("the paired computer's shell here");
        assert!(
            ended.contains("has ended") && ended.contains(&self.folder.display().to_string()),
            "the agent says the shell ended and which folder went: {ended}"
        );
        assert!(!self.folder.exists(), "the shell's folder is removed");
        let running: Vec<_> = self.processes.iter().filter(|pid| runs(**pid)).collect();
        assert!(
            running.is_empty(),
            "neither the shell nor anything it started is left: {running:?}"
        );
    }
}

/// The terminal scenario runs only when the agent's owner allowed it
/// apart from the disk; the agent then tells its owner the paired
/// computer has a shell here and in which folder, and once the scenario
/// stops, that the shell and everything it started ended and the folder
/// is gone.
#[test]
fn the_agent_shares_a_shell_only_when_its_owner_allowed_it_and_says_so() -> TestResult {
    let _trace = traced();
    let scratch = Scratch::new("terminal-refused");
    let (_agent, _suite, mut host) = paired(&scratch, &["--allow", "files"])?;
    assert!(
        matches!(
            host.start("terminal", Value::Null),
            Err(PeerError::Refused(reason)) if reason.contains("--allow terminal")
        ),
        "the refusal names the flag that allows a shell"
    );
    drop(host);

    let scratch = Scratch::new("terminal-allowed");
    let (mut agent, suite, mut host) =
        paired(&scratch, &["--allow", "files", "--allow", "terminal"])?;
    let shell = SharedShell::open(&agent, &suite, &mut host)?;
    host.stop()?;
    shell.assert_ended(&agent);
    drop(host);
    agent.line("the suite went away");
    assert!(
        agent.exited(Duration::from_secs(10)).success(),
        "the agent stops cleanly"
    );
    Ok(())
}

/// A shared shell ends with the scenario however the agent's service ends
/// without a stop: nothing asked for its idle limit, or the suite gone.
#[test]
fn a_shared_shell_ends_when_the_agent_idles_or_its_suite_goes() -> TestResult {
    let _trace = traced();
    for (tag, ending) in [
        ("idle", "nothing was asked for"),
        ("gone", "the suite went away"),
    ] {
        let scratch = Scratch::new(tag);
        let (mut agent, suite, mut host) = paired(&scratch, &["--allow", "terminal"])?;
        let shell = SharedShell::open(&agent, &suite, &mut host)?;
        // Gone: the suite closes its channel. Idle: it stays, asking nothing.
        let kept = (tag == "idle").then_some(host);
        shell.assert_ended(&agent);
        agent.line(ending);
        assert!(
            agent.exited(Duration::from_secs(10)).success(),
            "the agent stops cleanly after {tag}"
        );
        drop(kept);
    }
    Ok(())
}

/// Interrupting the agent (Ctrl-C), or its terminal closing (SIGHUP),
/// while it shares a shell ends the shell and everything it started, and
/// removes its folder, before the agent exits.
///
/// Unix only: the test sends the signals a terminal sends there; Windows
/// delivers Ctrl-C and a closed console as console events, which the suite
/// has no way yet to send to the agent's console.
#[cfg(unix)]
#[test]
fn a_shared_shell_ends_when_the_agent_is_interrupted_or_its_terminal_closes() -> TestResult {
    let _trace = traced();
    for (name, signal) in [("INT", libc::SIGINT), ("HUP", libc::SIGHUP)] {
        let scratch = Scratch::new(&format!("terminal-{name}"));
        let (mut agent, suite, mut host) = paired(&scratch, &["--allow", "terminal"])?;
        let shell = SharedShell::open(&agent, &suite, &mut host)?;
        send(&agent.child, signal)?;
        shell.assert_ended(&agent);
        agent.line("asked to stop");
        assert_eq!(
            agent.exited(Duration::from_secs(60)).code(),
            Some(130),
            "the agent exits as interrupted by SIG{signal}"
        );
        drop(host);
    }
    Ok(())
}

/// Sends `signal` to the agent, as a person's terminal does.
#[cfg(unix)]
fn send(agent: &Child, signal: libc::c_int) -> std::io::Result<()> {
    let pid = libc::pid_t::try_from(agent.id()).map_err(std::io::Error::other)?;
    // SAFETY: signals a child this test started and has not reaped.
    if unsafe { libc::kill(pid, signal) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
