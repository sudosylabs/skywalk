// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The product's identity, read from `product.json` at the workspace root: the names, the
//! application identifier, the invitation file type and what each platform ships.
//!
//! The shared channel type supplies the identity used by both the executable and its bundle.

use std::path::Path;

use serde::Deserialize;

use crate::Error;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    pub app_id: String,
    pub name_long: String,
    pub description: String,
    pub publisher_name: String,
    pub repository_url: String,
    pub support_email: String,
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
    pub win32: Desktop,
    pub linux: Desktop,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Desktop {
    pub minimum_system_version: Option<String>,
    pub targets: Vec<Target>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Darwin {
    pub minimum_system_version: String,
    pub icon_directory: String,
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
        assert_eq!(product.app_id, skywalk_product::Channel::Stable.id());
        for channel in skywalk_product::Channel::ALL {
            let folder = root
                .join(&product.platforms.darwin.icon_directory)
                .join(channel.stem());
            assert!(folder.join("AppIcon.icon/icon.json").is_file());
            assert!(folder.join("fallback.png").is_file());
        }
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
