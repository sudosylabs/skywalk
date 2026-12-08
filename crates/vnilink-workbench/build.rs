// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Passes the product's identity from `product.json` to the program as `VNILINK_APP_ID`, and
//! embeds the Windows manifest gpui-fast expects its host to provide: common controls 6,
//! per-monitor DPI awareness and the segment heap. Without it the program cannot start,
//! because `TaskDialogIndirect` is missing from the default common controls.

fn main() {
    let product = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product.json");
    println!("cargo:rerun-if-changed={product}");
    let product: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(product).expect("product.json is readable"))
            .expect("product.json is JSON");
    let app_id = product["appId"]
        .as_str()
        .expect("product.json names an appId");
    println!("cargo:rustc-env=VNILINK_APP_ID={app_id}.workbench");

    // The engine's macOS capture backend links the system Swift runtime through
    // `@rpath`; another crate's linker flags do not reach this crate's program and tests.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }

    println!("cargo:rerun-if-changed=windows/app.manifest.xml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let directory = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{directory}\\windows\\app.manifest.xml");
    }
}
