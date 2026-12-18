// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The source a shipped application carries so its libde265 can be modified and the program
//! relinked, as the LGPL asks and `assets/licenses/native-codecs.txt` promises: every tracked
//! file the workbench is built from, and nothing generated.

use std::path::Path;
use std::process::Command;

use crate::{Error, run_output};

/// What `cargo build -p skywalk-workbench` reads, from the workspace root.
const INPUTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    ".cargo/config.toml",
    "rust-toolchain.toml",
    "product.json",
    "LICENSE",
    "crates",
    "build/packages",
    "assets/licenses",
    "vendor",
    "assets/icons/phosphor",
    "assets/windows",
    "assets/linux",
    "assets/desktop",
];

/// Copies the relink source into `destination`, returning how many files it holds.
pub fn copy_sources(root: &Path, destination: &Path) -> Result<usize, Error> {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args(["ls-files", "-z", "--"])
        .args(INPUTS);
    let listed = run_output(&mut command)?;
    let mut copied = 0;
    for path in listed.split('\0').filter(|path| is_relink_input(path)) {
        let target = destination.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|source| Error::io(parent, source))?;
        }
        let from = root.join(path);
        std::fs::copy(&from, &target).map_err(|source| Error::io(&from, source))?;
        copied += 1;
    }
    Ok(copied)
}

/// Whether a tracked file is a build input: the fuzz targets live outside the workspace, and
/// contributor instructions and prebuilt objects are not source.
fn is_relink_input(path: &str) -> bool {
    const GENERATED: &[&str] = &["o", "obj", "a", "so", "dylib", "dll", "exe"];
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    !path.is_empty()
        && !path.split('/').any(|part| part == "fuzz")
        && name != "AGENTS.md"
        && !extension.is_some_and(|extension| GENERATED.contains(&extension))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_build_inputs_are_relink_source() {
        assert!(is_relink_input("crates/skywalk-hevc/build.rs"));
        assert!(is_relink_input(
            "vendor/hevc/libde265-1.1.3/libde265/decctx.cc"
        ));
        assert!(!is_relink_input("crates/skywalk/fuzz/Cargo.toml"));
        assert!(!is_relink_input("crates/AGENTS.md"));
        assert!(!is_relink_input("vendor/libva/prebuilt/libva.so"));
        assert!(!is_relink_input(""));
    }
}
