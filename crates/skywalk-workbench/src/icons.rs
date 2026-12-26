// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The icons the workbench draws and the asset source that serves them.
//!
//! Icons are Phosphor's regular line icons, the same set the Electron workbench draws
//! (`src/base/common/icons.ts`), compiled into the binary from `assets/icons/phosphor`. They
//! are drawn in a text colour: line icons only, never filled and never on a coloured tile.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Hsla, IntoElement, Pixels, Result, SharedString, Styled, Svg, svg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Home,
    Computers,
    Devices,
    Settings,
    Connection,
    Security,
    RemoteDesktop,
    Keyboard,
    Terminal,
    Audio,
    Recording,
    Power,
    Close,
    Minimize,
    Maximize,
    Restore,
    Files,
    Camera,
    ChevronDown,
    ChevronUp,
    Warning,
    Error,
    Check,
    More,
    OpenInvitation,
    SoundOff,
    Privacy,
    FullScreen,
    WholePicture,
    ExitFullScreen,
    Display,
    AppleLogo,
    WindowsLogo,
    LinuxLogo,
    Add,
    Back,
    File,
    Search,
    Download,
    NewFolder,
}

macro_rules! icon_files {
    ($($icon:ident => $file:literal),* $(,)?) => {
        impl Icon {
            fn file(self) -> &'static str {
                match self {
                    $(Self::$icon => $file,)*
                }
            }
        }

        fn bytes(file: &str) -> Option<&'static [u8]> {
            match file {
                $($file => Some(include_bytes!(concat!("../../../assets/icons/phosphor/", $file))),)*
                _ => None,
            }
        }
    };
}

icon_files! {
    Home => "house.svg",
    Computers => "desktop.svg",
    Devices => "devices.svg",
    Settings => "gear.svg",
    Connection => "plugs.svg",
    Security => "shield-check.svg",
    RemoteDesktop => "computer-tower.svg",
    Keyboard => "keyboard.svg",
    Terminal => "terminal-window.svg",
    Audio => "speaker-high.svg",
    Recording => "record.svg",
    Power => "power.svg",
    Close => "x.svg",
    Minimize => "minus.svg",
    Maximize => "square.svg",
    Restore => "copy.svg",
    Files => "folder.svg",
    Camera => "camera.svg",
    ChevronDown => "caret-down.svg",
    ChevronUp => "caret-up.svg",
    Warning => "warning.svg",
    Error => "warning-octagon.svg",
    Check => "check.svg",
    More => "dots-three.svg",
    OpenInvitation => "file-arrow-down.svg",
    SoundOff => "speaker-slash.svg",
    Privacy => "eye-slash.svg",
    FullScreen => "corners-out.svg",
    WholePicture => "frame-corners.svg",
    ExitFullScreen => "corners-in.svg",
    Display => "monitor.svg",
    AppleLogo => "apple-logo.svg",
    WindowsLogo => "windows-logo.svg",
    LinuxLogo => "linux-logo.svg",
    Add => "plus.svg",
    Back => "caret-left.svg",
    File => "file.svg",
    Search => "magnifying-glass.svg",
    Download => "arrow-down.svg",
    NewFolder => "folder-plus.svg",
}

const PREFIX: &str = "icons/";

impl Icon {
    pub fn path(self) -> SharedString {
        SharedString::from(format!("{PREFIX}{}", self.file()))
    }

    /// The icon at `size`, drawn in `color`.
    pub fn render(self, size: Pixels, color: Hsla) -> Svg {
        svg()
            .path(self.path())
            .size(size)
            .flex_none()
            .text_color(color)
    }
}

impl IntoElement for Icon {
    type Element = Svg;

    fn into_element(self) -> Self::Element {
        svg().path(self.path())
    }
}

/// Serves the icons to GPUI's renderer.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(path.strip_prefix(PREFIX).and_then(bytes).map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_served() {
        for icon in [
            Icon::Home,
            Icon::Computers,
            Icon::OpenInvitation,
            Icon::Error,
        ] {
            let bytes = Assets.load(&icon.path()).unwrap();
            assert!(
                bytes.is_some_and(|bytes| bytes.starts_with(b"<svg")),
                "{icon:?}"
            );
        }
    }
}
