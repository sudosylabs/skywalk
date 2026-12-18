// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Passes the product's identity from `product.json` to the program as `SKYWALK_APP_ID`, and
//! embeds the Windows manifest gpui-fast expects its host to provide: common controls 6,
//! per-monitor DPI awareness and the segment heap. Without it the program cannot start,
//! because `TaskDialogIndirect` is missing from the default common controls.

fn main() {
    build_messages();
    let channel = skywalk_product::Channel::from_features(
        std::env::var_os("CARGO_FEATURE_PRE_CHANNEL").is_some(),
        std::env::var_os("CARGO_FEATURE_DEV_CHANNEL").is_some(),
        std::env::var("PROFILE").as_deref() == Ok("debug"),
    )
    .expect("pre-channel and dev-channel are mutually exclusive");
    println!("cargo:rustc-env=SKYWALK_APP_ID={}", channel.id());
    println!("cargo:rustc-env=SKYWALK_APP_NAME={}", channel.name());
    println!("cargo:rustc-env=SKYWALK_CHANNEL={}", channel.slug());

    // The engine's macOS capture backend links the system Swift runtime through
    // `@rpath`; another crate's linker flags do not reach this crate's program and tests.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }

    println!("cargo:rerun-if-changed=windows/app.manifest.xml");
    println!("cargo:rerun-if-changed=windows/app.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_manifest();
    }
}

/// Generates typed accessors and embeds the catalogs in the workbench executable.
fn build_messages() {
    println!("cargo:rerun-if-changed=locales");
    use fluent_typed::{BuildOptions, FtlOutputOptions, LintLevel};

    let out = std::env::var("OUT_DIR").expect("Cargo provides the build output directory");
    let options = BuildOptions::default()
        .with_output_file_path(&format!("{out}/messages.rs"))
        .with_ftl_output(FtlOutputOptions::single_file(&format!(
            "{out}/messages.ftl"
        )))
        .with_prefix("")
        .with_langneg()
        .with_lint_level(LintLevel::Deny)
        .without_format();
    fluent_typed::try_build_from_locales_folder(options).expect("workbench catalogs are valid");
}

/// Links the manifest into the program with the target's own tools: MSVC's linker embeds it
/// itself, and the GNU toolchain links it as a resource compiled by `windres`. The choice
/// follows the target, not the host the build script runs on, since CI builds the GNU
/// target from an MSVC host.
fn embed_manifest() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("windows");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = directory.join("app.manifest.xml");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
        return;
    }
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("app.res.o");
    let status = std::process::Command::new("windres")
        .arg("--input-format=rc")
        .arg("--output-format=coff")
        .arg("--include-dir")
        .arg(&directory)
        .arg(directory.join("app.rc"))
        .arg(&output)
        .status()
        .expect("windres, from MinGW, is on PATH");
    assert!(status.success(), "windres compiles windows/app.rc");
    println!("cargo:rustc-link-arg-bins={}", output.display());
}
