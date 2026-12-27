// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Read the base identity once for both the application and its packaging tools.

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Product {
    name_long: String,
    publisher_name: String,
    application_name: String,
    app_id: String,
}

fn main() {
    println!("cargo:rerun-if-changed=../../product.json");
    let product: Product = serde_json::from_str(include_str!("../../product.json"))
        .expect("product.json must define the application identity");
    println!(
        "cargo:rustc-env=PRODUCT_PUBLISHER={}",
        product.publisher_name
    );
    println!("cargo:rustc-env=PRODUCT_NAME={}", product.name_long);
    println!("cargo:rustc-env=PRODUCT_STEM={}", product.application_name);
    println!("cargo:rustc-env=PRODUCT_ID={}", product.app_id);
}
