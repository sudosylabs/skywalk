// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The test kit's command: `skywalk-testkit agent` runs the host half of
//! suites and measurements on this computer for a suite on another
//! (`cargo run -p skywalk-testkit --release -- agent`). See `skywalk_testkit::peer`.

use std::io::BufRead;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use skywalk_testkit::peer::agent::{Agent, Allowance, Ending};
use skywalk_testkit::Reach;

const USAGE: &str = "usage: skywalk-testkit agent [--out <file.skywalk>] [--ttl <seconds>] [--idle <seconds>] [--loopback] [--allow terminal|files[,...]]";

/// How long the pairing file admits a computer when `--ttl` does not say.
const DEFAULT_TTL: Duration = Duration::from_secs(10 * 60);
/// How long the agent waits for a request before it exits.
const DEFAULT_IDLE: Duration = Duration::from_secs(30 * 60);

struct Options {
    out: PathBuf,
    ttl: Duration,
    idle: Duration,
    reach: Reach,
    /// What scenarios may do here beyond the agent's engine.
    allowed: Vec<Allowance>,
    #[cfg(all(feature = "native-probes", any(target_os = "linux", windows)))]
    camera: Option<(String, skywalk_testkit::peer::agent::CameraRun)>,
}

/// Whether the agent serves a suite, whose running scenario a stop request
/// must end before the agent exits.
static SERVING: AtomicBool = AtomicBool::new(false);
/// Set when the agent is asked to stop while it serves.
static STOP: AtomicBool = AtomicBool::new(false);

/// Set once serving ended and the running scenario stopped, which a
/// Windows console closing waits for before the process is ended.
#[cfg(windows)]
static SERVED: (std::sync::Mutex<bool>, std::sync::Condvar) =
    (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// Says serving ended and the running scenario stopped.
fn served() {
    #[cfg(windows)]
    {
        let (done, ended) = &SERVED;
        *done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        ended.notify_all();
    }
}

/// Ctrl-C, a termination request, its terminal closing (SIGHUP) or
/// Ctrl-\ (SIGQUIT): before a suite is served there is nothing to undo
/// and the agent exits at once; while one is, the running scenario is
/// stopped, removing what it made, and then the agent exits.
#[cfg(unix)]
extern "C" fn interrupted(_signal: libc::c_int) {
    if SERVING.load(Ordering::Acquire) {
        STOP.store(true, Ordering::Release);
    } else {
        // SAFETY: `_exit` is async-signal-safe and ends the process at once.
        unsafe { libc::_exit(130) };
    }
}

#[cfg(unix)]
fn on_interrupt() {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
        // SAFETY: `interrupted` only touches atomics or calls `_exit`, both
        // allowed in a signal handler.
        unsafe { libc::signal(signal, interrupted as *const () as libc::sighandler_t) };
    }
}

/// How long a closing console waits for the scenario to stop: Windows
/// ends the process about 5 s after a close, logoff or shutdown.
#[cfg(windows)]
const CLOSE_WAIT: Duration = Duration::from_millis(4_500);

#[cfg(windows)]
unsafe extern "system" fn interrupted(event: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::System::Console::{
        CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    };
    if !SERVING.load(Ordering::Acquire) {
        // Not handled: Windows ends the process as it would.
        return 0;
    }
    STOP.store(true, Ordering::Release);
    if matches!(
        event,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        // Windows ends the process once this returns: the scenario stops first.
        let (done, ended) = &SERVED;
        let done = done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = ended.wait_timeout_while(done, CLOSE_WAIT, |done| !*done);
    }
    1
}

#[cfg(windows)]
fn on_interrupt() {
    // SAFETY: `interrupted` only touches atomics and waits on a condition
    // variable, from the thread Windows runs console handlers on.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(interrupted), 1) };
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("agent") => {}
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    on_interrupt();
    // Before any shell starts: what its processes leave behind stays the
    // agent's to end (Linux).
    skywalk_testkit::peer::processes::adopt_orphans();
    match agent(&options) {
        Ok(Ending::Interrupted) => ExitCode::from(130),
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        out: PathBuf::from("agent.skywalk"),
        ttl: DEFAULT_TTL,
        idle: DEFAULT_IDLE,
        reach: Reach::Network,
        allowed: Vec::new(),
        #[cfg(all(feature = "native-probes", any(target_os = "linux", windows)))]
        camera: None,
    };
    let seconds = |flag: &str, value: Option<String>| -> Result<Duration, String> {
        value
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs)
            .ok_or_else(|| format!("{flag} takes a number of seconds"))
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => options.out = args.next().ok_or("--out takes a file")?.into(),
            "--ttl" => options.ttl = seconds("--ttl", args.next())?,
            "--idle" => options.idle = seconds("--idle", args.next())?,
            #[cfg(all(feature = "native-probes", any(target_os = "linux", windows)))]
            "--camera" | "--camera-90s" => {
                if options.camera.is_some() {
                    return Err("select only one camera".into());
                }
                use skywalk_testkit::peer::agent::CameraRun;
                let run = if arg == "--camera-90s" {
                    CameraRun::Sustained
                } else {
                    CameraRun::Short
                };
                options.camera = Some((args.next().ok_or("select an exact camera name")?, run));
            }
            "--loopback" => options.reach = Reach::Loopback,
            "--allow" => {
                let value = args.next().unwrap_or_default();
                for allowance in Allowance::parse(&value)? {
                    if !options.allowed.contains(&allowance) {
                        options.allowed.push(allowance);
                    }
                }
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    #[cfg(all(feature = "native-probes", any(target_os = "linux", windows)))]
    if options.camera.is_some() && !options.allowed.is_empty() {
        return Err("a camera-only session cannot have additional allowances".into());
    }
    Ok(options)
}

fn agent(options: &Options) -> Result<Ending, String> {
    // What the agent records goes back to its suite with each scenario.
    skywalk_log::install();
    if skywalk_log::filter().source != skywalk_log::FilterSource::Environment {
        let _ = skywalk_log::set_filter(Some("warn,skywalk=info"));
    }
    let mut agent = Agent::open(options.reach).map_err(|error| error.to_string())?;
    #[cfg(all(feature = "native-probes", any(target_os = "linux", windows)))]
    let camera = if let Some((name, run)) = &options.camera {
        use skywalk::camera::CameraApproval;
        #[cfg(target_os = "linux")]
        use skywalk_linux::{camera_devices, LinuxCameraFactory as CameraFactory};
        #[cfg(windows)]
        use skywalk_windows::{camera_devices, WindowsCameraFactory as CameraFactory};
        let devices = camera_devices().map_err(|e| e.to_string())?;
        let mut selected = devices.iter().filter(|d| d.name == *name);
        let id = selected.next().ok_or("no matching camera")?.id.clone();
        if selected.next().is_some() {
            return Err("ambiguous camera name".into());
        }
        let factory = CameraFactory::new(CameraApproval::Only(vec![id.clone()]))
            .map_err(|e| e.to_string())?;
        let factory = std::sync::Arc::new(factory);
        agent.camera_run(id, factory.clone(), *run);
        println!("The approved computer can receive live video from the selected camera once for up to {} seconds.", run.limit().as_secs());
        Some(factory)
    } else {
        None
    };
    for allowance in &options.allowed {
        agent.allow(*allowance).map_err(|error| error.to_string())?;
        println!(
            "a scenario that {} may run (--allow {})",
            allowance.effect(),
            allowance.name()
        );
    }
    let file = agent
        .export(options.ttl)
        .map_err(|error| error.to_string())?;
    if let Some(folder) = options
        .out
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        std::fs::create_dir_all(folder)
            .map_err(|error| format!("the pairing file's folder could not be made: {error}"))?;
    }
    std::fs::write(&options.out, &file.bytes)
        .map_err(|error| format!("the pairing file could not be written: {error}"))?;
    println!("pairing file: {}", options.out.display());
    println!(
        "check digits: {} (the file admits one computer for {} s)",
        file.check,
        options.ttl.as_secs()
    );
    println!(
        "on the other computer: --peer <this file> --peer-check {}",
        file.check
    );
    let mut lines = std::io::stdin().lock().lines();
    let controller = agent
        .admit(Instant::now() + options.ttl, |_request| {
            println!("a computer asks to be approved: type the digits its suite printed");
            lines.next()?.ok()
        })
        .map_err(|error| format!("no computer was approved: {error}"))?;
    println!("approved; serving its suite");
    SERVING.store(true, Ordering::Release);
    let ending = agent.serve_until(&controller, options.idle, &STOP);
    #[cfg(all(feature = "native-probes", any(target_os = "linux", windows)))]
    if let Some(camera) = camera {
        use skywalk::camera::HostCameraFactory;
        camera
            .wait_for_idle(Duration::from_secs(1))
            .map_err(|e| e.to_string())?;
    }
    served();
    let ending = ending.map_err(|error| error.to_string())?;
    match ending {
        Ending::PeerGone => println!("the suite went away; the agent stops"),
        Ending::Idle => println!(
            "nothing was asked for {} s; the agent stops",
            options.idle.as_secs()
        ),
        Ending::Interrupted => {
            println!("asked to stop; the scenario was stopped and the agent stops")
        }
    }
    Ok(ending)
}

#[cfg(all(test, feature = "native-probes", any(target_os = "linux", windows)))]
mod tests {
    use super::*;
    use skywalk_testkit::peer::agent::CameraRun;

    #[test]
    fn a_camera_run_requires_one_local_selection_and_no_other_grants() -> Result<(), String> {
        let options = |args: &[&str]| parse(args.iter().map(|s| s.to_string()));
        assert!(options(&[])?.camera.is_none(), "no device by default");
        for (flag, run) in [
            ("--camera", CameraRun::Short),
            ("--camera-90s", CameraRun::Sustained),
        ] {
            assert_eq!(
                options(&[flag, "Camera A"])?.camera,
                Some(("Camera A".into(), run))
            );
            assert!(options(&[flag]).is_err(), "missing device");
            assert!(
                options(&[flag, "A", "--camera", "B"]).is_err(),
                "two devices"
            );
            assert!(
                options(&[flag, "A", "--allow", "files"]).is_err(),
                "extra file access"
            );
            assert!(
                options(&["--allow", "terminal", flag, "A"]).is_err(),
                "extra terminal access"
            );
        }
        Ok(())
    }
}
