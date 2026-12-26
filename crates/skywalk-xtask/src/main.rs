// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The project's build tasks, run as `cargo xtask <task>` (an alias in `.cargo/config.toml`).
//!
//! `bundle` builds the workbench in release and makes the application this computer's system
//! installs: on macOS, `target/bundle/macos/Skywalk.app`, signed, and optionally a disk image;
//! on Windows and Linux, an unpacked build, and optionally its installer or packages.
//! Every input comes from `product.json` and the workspace; the output is generated and lives
//! under `target/`.

mod desktop;
mod distribution;
mod macos;
mod packages;
mod plist;
mod product;
mod relink;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

const USAGE: &str = "\
Usage: cargo xtask bundle [options]

Builds the native Skywalk distribution under target/bundle.

Options:
  --sign <identity>      Sign with this codesign identity, such as \"Developer ID Application: …\".
                         Without it the application has an ad-hoc signature, which runs on
                         this computer only.
  --dmg                  Also make a disk image beside the application. macOS only, as are
                         --sign and --notarize.
  --installer            Also make what people download: a setup program on Windows (needs
                         makensis), or DEB and RPM packages on Linux (needs dpkg-dev and
                         rpmbuild).
  --notarize <profile>   Send the disk image to Apple's notary service with this notarytool
                         keychain profile and staple the ticket. Needs --sign and --dmg.
  --pre                  Make Skywalk Pre-release with a separate installation.
  --dev                  Make \"Skywalk Dev\", which keeps a development build's installation,
                         keychain item and permissions, to try a bundle without the release's.";

#[derive(Debug)]
pub enum Error {
    Usage(String),
    Product(String),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Command {
        program: String,
        status: ExitStatus,
    },
    Unsupported(&'static str),
}

impl Error {
    pub fn io(path: &Path, source: std::io::Error) -> Self {
        Error::Io {
            path: path.to_owned(),
            source,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(message) => write!(formatter, "{message}\n\n{USAGE}"),
            Error::Product(message) => write!(formatter, "product.json is not readable: {message}"),
            Error::Io { path, source } => write!(formatter, "{}: {source}", path.display()),
            Error::Command { program, status } => write!(formatter, "{program} failed: {status}"),
            Error::Unsupported(message) => formatter.write_str(message),
        }
    }
}

fn main() -> ExitCode {
    match run_task(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_task(arguments: Vec<String>) -> Result<(), Error> {
    let mut arguments = arguments.into_iter();
    match arguments.next().as_deref() {
        Some("bundle") => {
            let root = workspace_root();
            let product = product::Product::read(&root)?;
            let output = if cfg!(any(target_os = "windows", target_os = "linux")) {
                desktop::bundle(&root, &product, arguments)?
            } else {
                macos::bundle(&root, &product, &macos::Options::parse(arguments)?)?
            };
            for path in output {
                println!("{}", path.display());
            }
            Ok(())
        }
        Some("help" | "--help" | "-h") | None => {
            println!("{USAGE}");
            Ok(())
        }
        Some(task) => Err(Error::Usage(format!("There is no task named {task}."))),
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate is two folders under the workspace root")
        .to_owned()
}

/// Runs `command`, its output going to this terminal, and fails unless it succeeds.
pub fn run(command: &mut Command) -> Result<(), Error> {
    let status = command
        .status()
        .map_err(|source| Error::io(Path::new(command.get_program()), source))?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Command {
            program: command.get_program().to_string_lossy().into_owned(),
            status,
        })
    }
}

/// Runs `command` and returns what it printed, failing unless it succeeds.
pub fn run_output(command: &mut Command) -> Result<String, Error> {
    let output = command
        .output()
        .map_err(|source| Error::io(Path::new(command.get_program()), source))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        Err(Error::Command {
            program: command.get_program().to_string_lossy().into_owned(),
            status: output.status,
        })
    }
}
