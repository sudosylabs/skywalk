// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Packaging inputs shared by native bundles and unpacked desktop distributions.
//! Use Cargo's reported executable even with a custom target directory.

use crate::Error;
use skywalk_product::Channel;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn binary(target: &str) -> &'static str {
    if target.contains("windows") {
        "skywalk-workbench.exe"
    } else {
        "skywalk-workbench"
    }
}

pub(super) fn program(root: &Path, target: &str, channel: Channel) -> Result<PathBuf, Error> {
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo.current_dir(root).args([
        "build",
        "--locked",
        "--message-format=json-render-diagnostics",
        "--target",
        target,
        "--profile",
        channel.profile(),
        "-p",
        "skywalk-workbench",
        "--bin",
        "skywalk-workbench",
    ]);
    if let Some(feature) = channel.feature() {
        cargo.args(["--features", feature]);
    }
    executable(root, &crate::run_output(&mut cargo)?, channel, target)
}

pub(super) fn executable(
    root: &Path,
    messages: &str,
    channel: Channel,
    target: &str,
) -> Result<PathBuf, Error> {
    #[derive(serde::Deserialize)]
    struct Artifact {
        reason: String,
        manifest_path: PathBuf,
        executable: Option<PathBuf>,
        target: Target,
        features: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct Target {
        name: String,
        kind: Vec<String>,
    }
    let manifest = root.join("crates/skywalk-workbench/Cargo.toml");
    let mut matches = messages.lines().filter_map(|line| {
        let artifact: Artifact = serde_json::from_str(line).ok()?;
        if artifact.reason == "compiler-artifact"
            && artifact.manifest_path == manifest
            && artifact.target.name == "skywalk-workbench"
            && artifact.target.kind.iter().any(|kind| kind == "bin")
            && Channel::from_features(
                artifact.features.iter().any(|f| f == "pre-channel"),
                artifact.features.iter().any(|f| f == "dev-channel"),
                false,
            ) == Some(channel)
        {
            artifact.executable
        } else {
            None
        }
    });
    let missing = Error::Unsupported("Cargo did not report the expected workbench executable.");
    let path = matches.next().ok_or(missing)?;
    if matches.next().is_some()
        || !path.is_absolute()
        || !path.ends_with(
            Path::new(target)
                .join(channel.profile())
                .join(binary(target)),
        )
    {
        return Err(Error::Unsupported(
            "Cargo reported ambiguous workbench executables.",
        ));
    }
    Ok(path)
}

/// Notices under `assets/licenses` that concern only the Windows build's toolchain runtime.
const WINDOWS_ONLY_NOTICES: [&str; 3] = [
    "gcc-gpl.txt",
    "gcc-runtime-exception.txt",
    "mingw-runtime.txt",
];

/// The project's license and the notices of what the program is built with.
pub(super) fn copy_notices(
    root: &Path,
    licenses: &Path,
    channel: Channel,
    target: &str,
) -> Result<(), Error> {
    create(&licenses.join("native-codecs"))?;
    copy(&root.join("LICENSE"), &licenses.join("skywalk.txt"))?;
    copy(
        &root.join("assets/icons/phosphor/LICENSE"),
        &licenses.join("phosphor-icons.txt"),
    )?;
    let notices = root.join("assets/licenses");
    let entries = std::fs::read_dir(&notices).map_err(|source| Error::io(&notices, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::io(&notices, source))?;
        let name = entry.file_name();
        if !target.contains("windows")
            && WINDOWS_ONLY_NOTICES.iter().any(|skipped| name == *skipped)
        {
            continue;
        }
        let destination = licenses.join("native-codecs").join(&name);
        if name == "native-codecs.txt" {
            let text = std::fs::read_to_string(entry.path())
                .map_err(|source| Error::io(&entry.path(), source))?;
            std::fs::write(&destination, relink_instructions(&text, channel, target)?)
                .map_err(|source| Error::io(&destination, source))?;
        } else {
            copy(&entry.path(), &destination)?;
        }
    }
    Ok(())
}

pub(super) fn relink_instructions(
    text: &str,
    channel: Channel,
    target: &str,
) -> Result<String, Error> {
    let invalid = Error::Unsupported("The native codec notice is missing relink instructions.");
    let (preamble, instructions) = text
        .split_once("2. From relink/source, run:")
        .ok_or(invalid)?;
    let (_, prerequisites) =
        instructions
            .split_once("Build prerequisites:")
            .ok_or(Error::Unsupported(
                "The native codec notice is missing its prerequisites.",
            ))?;
    let name = channel.name();
    let stem = channel.stem();
    let installed = if target.contains("apple") {
        format!("Contents/MacOS/{stem}")
    } else if target.contains("windows") {
        format!("{stem}.exe")
    } else {
        format!("bin/{stem}")
    };
    let filename = binary(target);
    let profile = channel.profile();
    let feature = channel
        .feature()
        .map(|name| format!(" --features {name}"))
        .unwrap_or_default();
    Ok(format!(
        "{preamble}2. From relink/source, run:\n   \
        cargo build --locked --profile {profile} --target {target}{feature} \
        --target-dir target/relink -p skywalk-workbench --bin skywalk-workbench\n\
        3. Close {name} and replace {installed} with:\n   \
        target/relink/{target}/{profile}/{filename}\n\n\
        Build prerequisites:{prerequisites}"
    ))
}

pub(super) fn create(path: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(path).map_err(|source| Error::io(path, source))
}

pub(super) fn copy(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::copy(from, to)
        .map(drop)
        .map_err(|source| Error::io(from, source))
}

pub(super) fn write(path: &Path, text: &str) -> Result<(), Error> {
    std::fs::write(path, text).map_err(|source| Error::io(path, source))
}

/// Removes an earlier output, which only this task makes.
pub(super) fn remove(path: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::io(path, error)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_artifacts_must_match_the_distribution_target_and_build() {
        let root = crate::workspace_root();
        for (target, binary) in [
            ("x86_64-pc-windows-gnu", "skywalk-workbench.exe"),
            ("x86_64-unknown-linux-gnu", "skywalk-workbench"),
            ("aarch64-apple-darwin", "skywalk-workbench"),
        ] {
            for (channel, profile, features) in [
                (Channel::Stable, "release", vec![]),
                (Channel::Dev, "release-dev-channel", vec!["dev-channel"]),
                (
                    Channel::PreRelease,
                    "release-pre-channel",
                    vec!["pre-channel"],
                ),
            ] {
                let program = root.join("target").join(target).join(profile).join(binary);
                let mut artifact = serde_json::json!({
                    "reason":"compiler-artifact",
                    "manifest_path":root.join("crates/skywalk-workbench/Cargo.toml"),
                    "target":{"name":"skywalk-workbench","kind":["bin"]},
                    "executable":program,
                    "features":features
                });
                assert_eq!(
                    executable(&root, &artifact.to_string(), channel, target).unwrap(),
                    program
                );
                artifact["features"] = serde_json::json!(["dev-channel", "pre-channel"]);
                assert!(executable(&root, &artifact.to_string(), channel, target).is_err());
            }
        }
    }
}
