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
    println!("cargo:rustc-env=SKYWALK_STEM={}", channel.stem());

    // The engine's macOS capture backend links the system Swift runtime through
    // `@rpath`; another crate's linker flags do not reach this crate's program and tests.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }

    println!("cargo:rerun-if-changed=windows/app.manifest.xml");
    println!("cargo:rerun-if-changed=windows/app.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resources(channel);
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

/// Keep the manifest and icon in the same resource on GNU. The MSVC linker
/// merges its own manifest, so rc.exe only supplies the icon and version.
fn embed_resources(channel: skywalk_product::Channel) {
    use std::{env, fs, path::PathBuf, process::Command};

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR"));
    let icon = format!("../../assets/windows/{}.ico", channel.stem());
    println!("cargo:rerun-if-changed={icon}");
    fs::copy(icon, out.join("app.ico")).expect("copy channel icon");
    fs::copy("windows/app.manifest.xml", out.join("app.manifest.xml"))
        .expect("copy Windows manifest");
    let script = include_str!("windows/app.rc")
        .replace("{major}", env!("CARGO_PKG_VERSION_MAJOR"))
        .replace("{minor}", env!("CARGO_PKG_VERSION_MINOR"))
        .replace("{patch}", env!("CARGO_PKG_VERSION_PATCH"))
        .replace("{version}", env!("CARGO_PKG_VERSION"))
        .replace("{publisher}", skywalk_product::PUBLISHER)
        .replace("{stem}", channel.stem())
        .replace("{name}", channel.name());
    fs::write(out.join("app.rc"), script).expect("write channel resources");
    let (mut compiler, file) = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            out.join("app.manifest.xml").display()
        );
        let mut rc = Command::new("rc.exe");
        rc.args(["/nologo", "/dSKYWALK_MSVC", "/fo", "app.res", "app.rc"]);
        (rc, "app.res")
    } else {
        println!("cargo:rerun-if-env-changed=WINDRES");
        let mut windres = Command::new(env::var_os("WINDRES").unwrap_or_else(|| "windres".into()));
        windres.args([
            "--input-format=rc",
            "--output-format=coff",
            "app.rc",
            "app.res.o",
        ]);
        (windres, "app.res.o")
    };
    let status = compiler
        .current_dir(&out)
        .status()
        .expect("run the target Windows resource compiler");
    assert!(
        status.success(),
        "Windows resources failed to compile: {status}"
    );
    println!("cargo:rustc-link-arg-bins={}", out.join(file).display());
}
