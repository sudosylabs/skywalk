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

use crate::theme::{Material, Scheme};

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

    /// The system's fixed-width font, for a terminal: one every install of the system has.
    pub fn mono_font(self) -> &'static str {
        match self {
            Self::MacOs => "Menlo",
            Self::Windows => "Consolas",
            Self::Linux => "DejaVu Sans Mono",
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

    /// The material this system offers the window's chrome, read when the window opens: none
    /// where the person asked the system to reduce transparency.
    pub fn material(self) -> Material {
        match self {
            Self::MacOs if !reduces_transparency() => Material::Vibrancy,
            Self::Windows if !reduces_transparency() && has_mica() => Material::Mica,
            Self::MacOs | Self::Windows | Self::Linux => Material::None,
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

/// Whether the desktop asks apps to increase contrast. GPUI's appearance only carries
/// the light or dark preference.
#[cfg(target_os = "macos")]
pub fn high_contrast() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
}

#[cfg(windows)]
pub fn high_contrast() -> bool {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
        },
    };

    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: the aligned output structure stays live for this synchronous query.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&raw mut contrast).cast(),
            0,
        )
    };
    if read == 0 {
        return false;
    }
    if !contrast.lpszDefaultScheme.is_null() {
        // SAFETY: SPI_GETHIGHCONTRAST transfers the allocated scheme name to the caller.
        unsafe { LocalFree(contrast.lpszDefaultScheme.cast()) };
    }
    contrast.dwFlags & HCF_HIGHCONTRASTON != 0
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn high_contrast() -> bool {
    // A GTK theme override names the requested theme before its optional variant.
    std::env::var("GTK_THEME").is_ok_and(|theme| {
        matches!(
            theme.split(':').next(),
            Some("HighContrast" | "HighContrastInverse")
        )
    })
}

/// Whether macOS's Reduce Transparency is on.
#[cfg(target_os = "macos")]
fn reduces_transparency() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

/// Whether Windows' Transparency effects are off.
#[cfg(windows)]
fn reduces_transparency() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("EnableTransparency"))
        .is_ok_and(|enabled| enabled == 0)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn reduces_transparency() -> bool {
    true
}

/// Whether Windows draws Mica as a system backdrop: Windows 11 22H2 (build 22621) and later.
#[cfg(windows)]
fn has_mica() -> bool {
    windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .and_then(|key| key.get_string("CurrentBuildNumber"))
        .ok()
        .and_then(|build| build.parse::<u32>().ok())
        .is_some_and(|build| build >= 22621)
}

#[cfg(not(windows))]
fn has_mica() -> bool {
    false
}

/// Puts the system's sidebar material behind the window's content. GPUI's
/// own blur strips the material's tint and saturation, leaving a grey blur; this view keeps
/// them, follows the window's active state and honours Reduce Transparency, as Finder's
/// sidebar does. The window's background must be transparent for it to show.
#[cfg(target_os = "macos")]
pub fn show_material(window: &gpui_kit::Window) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
        NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: an AppKit window handle points at the window's live NSView, used on the main
    // thread while the window is borrowed.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let Some(ns_window) = view.window() else {
        return;
    };
    let Some(content) = ns_window.contentView() else {
        return;
    };
    let material = NSVisualEffectView::initWithFrame(mtm.alloc(), content.bounds());
    material.setMaterial(NSVisualEffectMaterial::Sidebar);
    material.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    material.setState(NSVisualEffectState::FollowsWindowActiveState);
    material.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview_positioned_relativeTo(&material, NSWindowOrderingMode::Below, None);
}

/// Draws the window's own parts (the material, the traffic lights on macOS, Mica and the
/// window's border on Windows) light or dark as `scheme` is, which the Theme setting may
/// choose against the system's appearance.
#[cfg(target_os = "macos")]
pub fn follow_scheme(window: &gpui_kit::Window, scheme: Scheme) {
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: as in `show_material`.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    if let Some(ns_window) = view.window() {
        set_appearance(&ns_window, scheme);
    }
}

#[cfg(target_os = "macos")]
fn set_appearance(ns_window: &objc2_app_kit::NSWindow, scheme: Scheme) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    };

    // SAFETY: the appearance names are AppKit's constants.
    let name = unsafe {
        match scheme {
            Scheme::Light => NSAppearanceNameAqua,
            Scheme::Dark | Scheme::HighContrast => NSAppearanceNameDarkAqua,
        }
    };
    ns_window.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
}

#[cfg(windows)]
pub fn follow_scheme(window: &gpui_kit::Window, scheme: Scheme) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            window: isize,
            attribute: u32,
            value: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    /// `DWMWA_USE_IMMERSIVE_DARK_MODE`: Windows 10 20H1 and later.
    const IMMERSIVE_DARK_MODE: u32 = 20;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let dark = i32::from(matches!(scheme, Scheme::Dark | Scheme::HighContrast));
    // SAFETY: the handle is the window's live HWND, and the attribute's value is a BOOL, read
    // for its size. A Windows without the attribute refuses it, which leaves the system's own.
    unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get(),
            IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<i32>() as u32,
        );
    }
}

#[cfg(not(target_os = "macos"))]
pub fn show_material(_: &gpui_kit::Window) {}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn follow_scheme(_: &gpui_kit::Window, _: Scheme) {}
