// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The product's identity, read from `product.json` at the workspace root: the names, the
//! application identifier, the invitation file type and what each platform ships.
//!
//! Only the fields a bundle needs are read; the workbench's build script reads `appId` from the
//! same file, so the two never disagree.

use std::path::Path;

use serde::Deserialize;

use crate::Error;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    pub name_long: String,
    pub app_id: String,
    pub publisher_name: String,
    pub invitation: Invitation,
    pub platforms: Platforms,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    pub extension: String,
    pub name: String,
    pub mime_type: String,
}

#[derive(Debug, Deserialize)]
pub struct Platforms {
    pub darwin: Darwin,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Darwin {
    pub executable_name: String,
    pub minimum_system_version: String,
    pub icon: String,
    /// The flat icon an Xcode older than Icon Composer documents builds from.
    pub fallback_icon_source: String,
    pub targets: Vec<Target>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub rust_target: String,
}

impl Product {
    pub fn read(root: &Path) -> Result<Self, Error> {
        let path = root.join("product.json");
        let text = std::fs::read_to_string(&path).map_err(|source| Error::io(&path, source))?;
        serde_json::from_str(&text).map_err(|error| Error::Product(error.to_string()))
    }

    /// The identifier the application runs under: the workbench's, as its build script derives
    /// it, so the bundle, the window's application id and macOS's privacy records agree.
    pub fn bundle_identifier(&self) -> String {
        format!("{}.workbench", self.app_id)
    }

    /// The type identifier macOS knows invitation files by.
    pub fn invitation_type(&self) -> String {
        format!("{}.invitation", self.app_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workspace_product_names_a_mac_application() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let product = Product::read(&root).unwrap();
        assert_eq!(product.bundle_identifier(), "fr.sudosy.vnilink.workbench");
        assert_eq!(product.platforms.darwin.executable_name, "VniLink");
        assert!(
            product
                .platforms
                .darwin
                .targets
                .iter()
                .any(|target| target.rust_target == "aarch64-apple-darwin")
        );
    }
}
