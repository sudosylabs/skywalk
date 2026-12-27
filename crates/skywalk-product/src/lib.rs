// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Installation identities shared by the facade, workbench build and distribution tools.
//! Channel selection happens at build time. It never changes which peers can connect.

pub const PUBLISHER: &str = env!("PRODUCT_PUBLISHER");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Stable,
    PreRelease,
    Dev,
}

impl Channel {
    pub const ALL: [Self; 3] = [Self::Stable, Self::PreRelease, Self::Dev];

    pub fn from_features(pre: bool, dev: bool, debug: bool) -> Option<Self> {
        match (pre, dev, debug) {
            (true, true, _) => None,
            (true, false, _) => Some(Self::PreRelease),
            (false, true, _) | (false, false, true) => Some(Self::Dev),
            (false, false, false) => Some(Self::Stable),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::PreRelease => "pre",
            Self::Dev => "dev",
        }
    }

    pub fn feature(self) -> Option<&'static str> {
        match self {
            Self::Stable => None,
            Self::PreRelease => Some("pre-channel"),
            Self::Dev => Some("dev-channel"),
        }
    }

    pub fn profile(self) -> &'static str {
        match self {
            Self::Stable => "release",
            Self::PreRelease => "release-pre-channel",
            Self::Dev => "release-dev-channel",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => env!("PRODUCT_NAME"),
            Self::PreRelease => concat!(env!("PRODUCT_NAME"), " Pre-release"),
            Self::Dev => concat!(env!("PRODUCT_NAME"), " Dev"),
        }
    }

    pub fn stem(self) -> &'static str {
        match self {
            Self::Stable => env!("PRODUCT_STEM"),
            Self::PreRelease => concat!(env!("PRODUCT_STEM"), "-pre"),
            Self::Dev => concat!(env!("PRODUCT_STEM"), "-dev"),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Stable => env!("PRODUCT_ID"),
            Self::PreRelease => concat!(env!("PRODUCT_ID"), ".pre"),
            Self::Dev => concat!(env!("PRODUCT_ID"), ".dev"),
        }
    }

    pub fn key_service(self) -> String {
        format!("{}.storage", self.id())
    }

    pub fn settings_folder(self) -> &'static str {
        if cfg!(target_os = "linux") {
            self.stem()
        } else {
            self.name()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Channel;

    #[test]
    fn only_explicit_preview_features_override_build_defaults() {
        use Channel::*;
        for debug in [false, true] {
            assert_eq!(Channel::from_features(true, true, debug), None);
            assert_eq!(Channel::from_features(true, false, debug), Some(PreRelease));
            assert_eq!(Channel::from_features(false, true, debug), Some(Dev));
            assert_eq!(
                Channel::from_features(false, false, debug),
                Some(if debug { Dev } else { Stable })
            );
        }
    }

    #[test]
    fn installations_can_coexist() {
        assert_eq!(
            Channel::ALL.map(Channel::id),
            [
                "fr.sudosy.skywalk",
                "fr.sudosy.skywalk.pre",
                "fr.sudosy.skywalk.dev"
            ]
        );
        assert_eq!(
            Channel::ALL.map(Channel::stem),
            ["skywalk", "skywalk-pre", "skywalk-dev"]
        );
        assert_eq!(
            Channel::ALL.map(Channel::profile),
            ["release", "release-pre-channel", "release-dev-channel"]
        );
    }
}
