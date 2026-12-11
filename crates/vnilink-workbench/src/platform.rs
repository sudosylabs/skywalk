// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What differs between macOS, Windows and Linux, in one place: the window's chrome, its
//! font and the key that holds shortcuts. Views ask [`Platform`] and never test `target_os`
//! themselves, so a design can also be drawn for another platform than the one it runs on.

use gpui_kit::{Pixels, Point, TitlebarOptions, WindowDecorations, point, px};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    /// The platform this build runs on.
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Linux
    };

    /// The system's interface font. The design names Inter for macOS and Linux; until it is
    /// bundled, the system font stands in.
    pub fn ui_font(self) -> &'static str {
        match self {
            Self::MacOs => ".SystemUIFont",
            Self::Windows => "Segoe UI Variable Text",
            Self::Linux => "Cantarell",
        }
    }

    /// How much of the titlebar's leading edge the system's own controls take. On macOS the
    /// traffic lights sit there; elsewhere the window's controls are drawn at the trailing
    /// edge by [`crate::workbench::titlebar`].
    pub fn leading_inset(self) -> Pixels {
        match self {
            Self::MacOs => px(88.),
            Self::Windows | Self::Linux => px(8.),
        }
    }

    /// The command that shows a saved file in the system's file manager.
    pub(crate) fn reveal_label(self, words: &crate::language::Messages) -> String {
        match self {
            Self::MacOs => words.pair_reveal_mac(),
            Self::Windows => words.pair_reveal_windows(),
            Self::Linux => words.pair_reveal_linux(),
        }
    }

    /// Whether the app draws minimise, maximise and close itself.
    pub fn draws_window_controls(self) -> bool {
        !matches!(self, Self::MacOs)
    }

    /// The titlebar the window asks the system for: none drawn by the system, so the tabs can
    /// sit in it, with the traffic lights centred on the tabs' content on macOS.
    pub fn titlebar(self) -> TitlebarOptions {
        TitlebarOptions {
            title: Some("VniLink".into()),
            appears_transparent: true,
            traffic_light_position: matches!(self, Self::MacOs).then(traffic_lights),
        }
    }

    /// Linux draws its own decorations, so the window can be shaped like on the other systems.
    pub fn decorations(self) -> Option<WindowDecorations> {
        matches!(self, Self::Linux).then_some(WindowDecorations::Client)
    }
}

fn traffic_lights() -> Point<Pixels> {
    // A tab runs from 12 px down to the titlebar's 48 px line, so its content is centred
    // 30 px down; the lights are 14 px tall.
    point(px(16.), px(23.))
}
