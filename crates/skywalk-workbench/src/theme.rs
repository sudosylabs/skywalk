// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The design tokens: colour roles for dark, light and high contrast, and the one table of
//! space, radius, size and motion every view draws with.
//!
//! Views never write a colour or a length of their own; they read [`Theme`] from the app's
//! globals. Colour carries meaning only (presence, warnings, errors); everything else is a
//! grey step or a 1 px hairline. High contrast follows the system's forced colours (Canvas,
//! CanvasText, Highlight, HighlightText, GrayText) and drops every shadow.

use gpui_kit::{
    App, BoxShadow, Global, Hsla, Pixels, WindowAppearance, WindowBackgroundAppearance, hsla,
    point, px, rgb,
};

use crate::{platform::Platform, settings};

/// Which palette the window draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Dark,
    Light,
    HighContrast,
}

impl Scheme {
    /// GPUI's light or dark appearance, including its vibrant variants.
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
        }
    }

    /// The scheme the Theme setting chooses, following the system's for System.
    pub fn for_setting(theme: settings::model::Theme, appearance: WindowAppearance) -> Self {
        let system_contrast =
            theme == settings::model::Theme::System && crate::platform::high_contrast();
        Self::resolve(theme, appearance, system_contrast)
    }

    /// Whether the window's own parts must be held to this scheme. Under System they follow
    /// the system by themselves, and holding them would stop the system's later changes from
    /// reaching the window. High contrast is always held: it is dark whatever the system is.
    pub fn pins_window(self, theme: settings::model::Theme) -> bool {
        theme != settings::model::Theme::System || self == Self::HighContrast
    }

    fn resolve(
        theme: settings::model::Theme,
        appearance: WindowAppearance,
        high_contrast: bool,
    ) -> Self {
        match theme {
            settings::model::Theme::Light => Self::Light,
            settings::model::Theme::Dark => Self::Dark,
            settings::model::Theme::HighContrast => Self::HighContrast,
            settings::model::Theme::System if high_contrast => Self::HighContrast,
            settings::model::Theme::System => Self::for_appearance(appearance),
        }
    }
}

/// The system material the window's chrome shows: the titlebar, and the sidebar on Home.
/// Everything else (the panel, the Files panes, a remote desktop) is drawn opaque over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Material {
    /// The chrome is the window's own opaque colour: Linux, Windows before 11 22H2, and
    /// wherever the system is set to reduce transparency.
    #[default]
    None,
    /// macOS: the sidebar material, which blurs and tints the desktop behind the window.
    Vibrancy,
    /// Windows 11: the Mica backdrop, which the system tints itself.
    Mica,
}

impl Material {
    /// What the window asks the system to draw behind its content.
    pub fn background(self) -> WindowBackgroundAppearance {
        match self {
            Self::None => WindowBackgroundAppearance::Opaque,
            // The material itself is the platform's view behind the window's content
            // ([`crate::platform::show_material`]); GPUI's blur strips its tint.
            Self::Vibrancy => WindowBackgroundAppearance::Transparent,
            Self::Mica => WindowBackgroundAppearance::MicaBackdrop,
        }
    }
}

/// Every colour role a view may draw with. The names are the roles on the design canvas's
/// Spec page; a role is chosen by what an element means, never by the colour wanted.
#[derive(Clone, Debug)]
pub struct Colors {
    /// Titlebar, tab strip and sidebar.
    pub window: Hsla,
    /// The page beside the sidebar, and groups inside it.
    pub panel: Hsla,
    /// Menus, popovers, sheets and tooltips.
    pub overlay: Hsla,
    /// Over the window behind a sheet.
    pub scrim: Hsla,
    /// Behind a remote desktop, camera or terminal, in every scheme.
    pub stage: Hsla,
    pub text: Hsla,
    /// Device and file names in lists.
    pub text_secondary: Hsla,
    /// Help text, status and unselected rows.
    pub text_muted: Hsla,
    /// Counts, headings and placeholders.
    pub text_faint: Hsla,
    pub disabled: Hsla,
    /// Hairlines: the panel's edge, groups and dividers.
    pub line: Hsla,
    /// A secondary button's or a field's outline.
    pub line_strong: Hsla,
    pub field: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    /// The active tab, sidebar row, segment or file row.
    pub selected: Hsla,
    /// The 1 px ring of the selected device card (2 px in high contrast).
    pub selected_ring: Hsla,
    /// The primary button, a switch that is on, a slider's fill.
    pub ink: Hsla,
    /// Text and knobs drawn on `ink`.
    pub on_ink: Hsla,
    pub focus_ring: Hsla,
    /// Connected, allowed, done.
    pub ok: Hsla,
    /// Reconnecting, waiting, needs a decision.
    pub waiting: Hsla,
    /// Errors and actions that cannot be undone.
    pub danger: Hsla,
    /// Not connected, offline.
    pub idle: Hsla,
}

impl Colors {
    fn dark() -> Self {
        Self {
            window: rgb(0x0d0d0f).into(),
            panel: rgb(0x141416).into(),
            // A step above the panel, so a menu or sheet stands off the page it opens over;
            // a dark shadow is lost against a near-black page.
            overlay: rgb(0x202024).into(),
            scrim: black(0.5),
            stage: rgb(0x1c1c1e).into(),
            text: rgb(0xe6e6e9).into(),
            text_secondary: rgb(0xb4b4bb).into(),
            // Readable at 4.5:1 on the tinted material over bright wallpaper.
            text_muted: rgb(0xa4a4ad).into(),
            text_faint: rgb(0x5b5b64).into(),
            disabled: white(0.4),
            line: white(0.07),
            line_strong: white(0.14),
            field: black(0.2),
            hover: white(0.04),
            pressed: white(0.08),
            selected: white(0.06),
            selected_ring: white(0.22),
            ink: rgb(0xe6e6e9).into(),
            on_ink: rgb(0x0d0d0f).into(),
            focus_ring: white(0.6),
            ok: rgb(0x4cc38a).into(),
            waiting: rgb(0xe5a93a).into(),
            danger: rgb(0xef6b6b).into(),
            idle: rgb(0x5b5b64).into(),
        }
    }

    fn light(platform: Platform) -> Self {
        let window = match platform {
            Platform::Windows => rgb(0xf1f1f0),
            Platform::MacOs | Platform::Linux => rgb(0xf3f3f2),
        };
        Self {
            window: window.into(),
            panel: rgb(0xffffff).into(),
            overlay: rgb(0xffffff).into(),
            scrim: black(0.2),
            stage: rgb(0x1c1c1e).into(),
            text: rgb(0x1a1a1c).into(),
            text_secondary: rgb(0x3f3f46).into(),
            // Readable at 4.5:1 on the tinted material as on the panel.
            text_muted: rgb(0x636369).into(),
            text_faint: rgb(0xa3a3aa).into(),
            disabled: black(0.35),
            line: black(0.08),
            line_strong: black(0.14),
            field: rgb(0xffffff).into(),
            hover: black(0.03),
            pressed: black(0.06),
            selected: black(0.045),
            selected_ring: black(0.28),
            ink: rgb(0x1a1a1c).into(),
            on_ink: rgb(0xffffff).into(),
            focus_ring: black(0.55),
            ok: rgb(0x1f9d5c).into(),
            waiting: rgb(0xb7791f).into(),
            danger: rgb(0xc22f2f).into(),
            idle: rgb(0xa3a3aa).into(),
        }
    }

    /// Windows' black high-contrast theme. Meaning is carried by words and shapes (a hollow
    /// presence dot for waiting), never by colour alone.
    fn high_contrast() -> Self {
        let canvas: Hsla = rgb(0x000000).into();
        let canvas_text: Hsla = rgb(0xffffff).into();
        let highlight: Hsla = rgb(0x1aebff).into();
        let gray_text: Hsla = rgb(0xa6a6a6).into();
        Self {
            window: canvas,
            panel: canvas,
            overlay: canvas,
            // Forced colours draw nothing translucent: the sheet's own line sets it apart.
            scrim: hsla(0., 0., 0., 0.),
            stage: canvas,
            text: canvas_text,
            text_secondary: canvas_text,
            text_muted: canvas_text,
            text_faint: gray_text,
            disabled: gray_text,
            line: canvas_text,
            line_strong: canvas_text,
            field: canvas,
            hover: transparent(),
            pressed: transparent(),
            selected: highlight,
            selected_ring: highlight,
            ink: highlight,
            on_ink: canvas,
            focus_ring: canvas_text,
            ok: canvas_text,
            waiting: canvas_text,
            danger: canvas_text,
            idle: gray_text,
        }
    }
}

/// Space steps, in pixels. A view picks the step by its use, as the Spec page lists it.
pub mod space {
    use gpui_kit::{Pixels, px};

    /// A dot to its label.
    pub const S0: Pixels = px(2.);
    /// Segments in a group.
    pub const S1: Pixels = px(4.);
    /// An icon to its label in a tab.
    pub const S1H: Pixels = px(6.);
    /// The panel's inset; the gap between tabs.
    pub const S2: Pixels = px(8.);
    /// A sidebar row's padding.
    pub const S2H: Pixels = px(10.);
    /// A button's padding.
    pub const S3: Pixels = px(12.);
    /// The gap in the device grid.
    pub const S4: Pixels = px(14.);
    /// The panel's padding.
    pub const S5: Pixels = px(18.);
    /// Between sections.
    pub const S6: Pixels = px(24.);
    /// Around an empty state's parts.
    pub const S10: Pixels = px(40.);
}

/// Fixed sizes of the window's parts and controls.
pub mod size {
    use gpui_kit::{Pixels, px};

    /// Tall enough for a tab and the 8 px above it, which centres the tab's content 26 px
    /// down, where macOS centres its traffic lights in a window with a toolbar.
    pub const TITLEBAR: Pixels = px(44.);
    pub const SIDEBAR: Pixels = px(224.);
    pub const PANEL_HEADER: Pixels = px(52.);
    pub const SEARCH: Pixels = px(240.);
    pub const TAB_WIDTH: Pixels = px(168.);
    /// A tab that writes what it shows after a name another tab shares.
    pub const TAB_WIDTH_WITH_DETAIL: Pixels = px(224.);
    /// A tab, from its top to the titlebar's line; its content is centred in it.
    pub const TAB: Pixels = px(36.);
    pub const CONTROL: Pixels = px(28.);
    pub const ICON_BUTTON: Pixels = px(26.);
    pub const SIDEBAR_ROW: Pixels = px(30.);
    pub const SEGMENT: Pixels = px(26.);
    pub const SCREENSHOT: Pixels = px(160.);
    pub const DOT: Pixels = px(6.);
    pub const ICON_TAB: Pixels = px(13.);
    pub const ICON_SIDEBAR: Pixels = px(15.);
    pub const ICON_BUTTON_GLYPH: Pixels = px(16.);
    pub const ICON_EMPTY: Pixels = px(40.);
    pub const SWITCH_WIDTH: Pixels = px(28.);
    pub const SWITCH_HEIGHT: Pixels = px(16.);
}

/// Type sizes. Line height is 1.45 for body and help text and 1.2 for titles.
pub mod text {
    use gpui_kit::{Pixels, px};

    pub const DISPLAY: Pixels = px(28.);
    pub const PAGE: Pixels = px(14.);
    pub const SECTION: Pixels = px(13.);
    pub const BODY: Pixels = px(13.);
    pub const CONTROL: Pixels = px(12.);
    pub const SMALL: Pixels = px(12.);
    pub const LABEL: Pixels = px(11.);
    /// The line height, as a multiple of the type size, of truncated text inside a button. A
    /// button's line is only as tall as its type, so truncating there cuts letters' tails.
    pub const TRUNCATED_LINE: f32 = 1.3;
}

/// Motion, in milliseconds. Transitions ease out; every duration is zero, and every loop
/// stands still, when the system asks for reduced motion.
pub mod motion {
    /// Hover, press, a tab's close button.
    pub const FAST: u64 = 100;
    /// Tooltips, menus, selection.
    pub const BASE: u64 = 160;
    /// Sheets, the sidebar collapsing.
    pub const SLOW: u64 = 240;
    /// One breath of an asleep computer's logo.
    pub const BREATH: u64 = 2600;
    /// One z rising beside an asleep computer's logo.
    pub const Z_RISE: u64 = 3000;
    /// One pass of the line under a screen whose picture is on its way.
    pub const SWEEP: u64 = 1400;
}

/// Corner radii. Windows uses its own two radii so controls match the system's.
#[derive(Clone, Copy, Debug)]
pub struct Radii {
    /// Presence dots, bar ends.
    pub xs: Pixels,
    /// A tab's close button, a slider's track.
    pub sm: Pixels,
    /// A device screenshot.
    pub shot: Pixels,
    /// Buttons, tabs, rows, fields.
    pub md: Pixels,
    /// The panel, groups, cards, menus.
    pub lg: Pixels,
}

impl Radii {
    fn for_platform(platform: Platform) -> Self {
        let (md, lg) = match platform {
            Platform::Windows => (px(5.), px(8.)),
            Platform::MacOs | Platform::Linux => (px(7.), px(10.)),
        };
        Self {
            xs: px(3.),
            sm: px(4.),
            shot: px(6.),
            md,
            lg,
        }
    }
}

/// The window's tokens: the scheme's colours and the platform's radii and font.
#[derive(Clone, Debug)]
pub struct Theme {
    pub scheme: Scheme,
    pub platform: Platform,
    /// The material the system offers; [`Theme::material`] is the one drawn.
    available: Material,
    pub colors: Colors,
    pub radius: Radii,
    pub font_family: &'static str,
}

impl Global for Theme {}

impl Theme {
    pub fn new(scheme: Scheme, platform: Platform) -> Self {
        let colors = match scheme {
            Scheme::Dark => Colors::dark(),
            Scheme::Light => Colors::light(platform),
            Scheme::HighContrast => Colors::high_contrast(),
        };
        Self {
            scheme,
            platform,
            available: Material::None,
            colors,
            radius: Radii::for_platform(platform),
            font_family: platform.ui_font(),
        }
    }

    /// The theme drawn over `material` where the scheme allows one.
    pub fn with_material(mut self, material: Material) -> Self {
        self.available = material;
        self
    }

    /// The material the system offers, whatever the scheme.
    pub fn available(&self) -> Material {
        self.available
    }

    /// The material the chrome shows. High contrast draws only forced colours, so none.
    pub fn material(&self) -> Material {
        match self.scheme {
            Scheme::HighContrast => Material::None,
            Scheme::Dark | Scheme::Light => self.available,
        }
    }

    /// The chrome's fill: the titlebar and Home's sidebar, painted once under the whole
    /// window. Over macOS's material it is a partial tint of the window colour, light enough
    /// for the wallpaper to show: the material alone is too bright in the dark scheme for
    /// muted text. Over a bright wallpaper the dark chrome can read lighter than the panel.
    /// Mica is dark and quiet enough on its own, so over it the chrome is clear and Windows
    /// tints it.
    pub fn chrome(&self) -> Hsla {
        match (self.material(), self.scheme) {
            (Material::None, _) => self.colors.window,
            (Material::Vibrancy, Scheme::Dark) => self.colors.window.opacity(0.55),
            (Material::Vibrancy, Scheme::Light | Scheme::HighContrast) => {
                self.colors.window.opacity(0.3)
            }
            (Material::Mica, _) => transparent(),
        }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn is_high_contrast(&self) -> bool {
        self.scheme == Scheme::HighContrast
    }

    /// Keyboard focus: 2 px of ring, then a 1 px gap in the surface colour. Drawn for keyboard
    /// focus only, by every focusable control through this one helper.
    ///
    /// The ring sits just inside the control's edge. GPUI has no outline, and a shadow outside
    /// a transparent control would fill it.
    pub fn focus_ring(&self, surface: Hsla) -> Vec<BoxShadow> {
        vec![
            inset_ring(surface, px(3.)),
            inset_ring(self.colors.focus_ring, px(2.)),
        ]
    }

    /// The border of a field and its ring when the field has focus.
    pub fn field_outline(&self, surface: Hsla, focused: bool) -> Vec<BoxShadow> {
        let mut outline = vec![inset_ring(self.colors.line_strong, px(1.))];
        if focused {
            outline.extend(self.focus_ring(surface));
        }
        outline
    }

    /// The 1 px hairline around a panel, a group or a card, drawn inside its bounds.
    pub fn hairline(&self) -> Vec<BoxShadow> {
        vec![inset_ring(self.colors.line, px(1.))]
    }

    /// The shadow of something floating above the page: menus, popovers, sheets. High contrast
    /// keeps only the solid line.
    pub fn float(&self) -> Vec<BoxShadow> {
        let edge = match self.scheme {
            Scheme::Dark => self.colors.line_strong,
            Scheme::Light | Scheme::HighContrast => self.colors.line,
        };
        let mut shadows = vec![ring(edge, px(1.))];
        let depth = match self.scheme {
            Scheme::Dark => Some(0.5),
            Scheme::Light => Some(0.14),
            Scheme::HighContrast => None,
        };
        if let Some(alpha) = depth {
            shadows.push(BoxShadow {
                color: black(alpha),
                offset: point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(0.),
                inset: false,
            });
        }
        shadows
    }
}

/// An outline of `width` around an element, outside its bounds.
pub fn ring(color: Hsla, width: Pixels) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: width,
        inset: false,
    }
}

/// An outline of `width` inside an element's bounds.
pub fn inset_ring(color: Hsla, width: Pixels) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: width,
        inset: true,
    }
}

fn white(alpha: f32) -> Hsla {
    hsla(0., 0., 1., alpha)
}

fn black(alpha: f32) -> Hsla {
    hsla(0., 0., 0., alpha)
}

fn transparent() -> Hsla {
    hsla(0., 0., 0., 0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_left_to_the_system_only_under_the_system_theme() {
        use settings::model::Theme as Setting;
        for scheme in [Scheme::Light, Scheme::Dark] {
            assert!(!scheme.pins_window(Setting::System));
        }
        assert!(Scheme::HighContrast.pins_window(Setting::System));
        assert!(Scheme::Light.pins_window(Setting::Light));
        assert!(Scheme::Dark.pins_window(Setting::Dark));
        assert!(Scheme::HighContrast.pins_window(Setting::HighContrast));
    }

    #[test]
    fn high_contrast_is_selectable_and_system_follows_the_desktop() -> Result<(), serde_json::Error>
    {
        use settings::model::{Theme as Choice, UserSettings};

        let settings: UserSettings =
            serde_json::from_str(r#"{"appearance":{"theme":"high-contrast"}}"#)?;
        assert_eq!(settings.appearance.theme, Choice::HighContrast);
        assert_eq!(
            serde_json::to_value(&settings)?["appearance"]["theme"],
            "high-contrast"
        );
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            assert_eq!(
                Scheme::resolve(Choice::HighContrast, appearance, false),
                Scheme::HighContrast
            );
            assert_eq!(
                Scheme::resolve(Choice::System, appearance, true),
                Scheme::HighContrast
            );
            assert_eq!(
                Scheme::resolve(Choice::System, appearance, false),
                Scheme::for_appearance(appearance)
            );
            assert_eq!(
                Scheme::resolve(Choice::Light, appearance, true),
                Scheme::Light
            );
        }
        Ok(())
    }

    #[test]
    fn high_contrast_uses_only_forced_colours() {
        let colors = Theme::new(Scheme::HighContrast, Platform::Windows).colors;
        let forced: [Hsla; 5] = [
            rgb(0x000000).into(),
            rgb(0xffffff).into(),
            rgb(0x1aebff).into(),
            rgb(0xa6a6a6).into(),
            transparent(),
        ];
        for color in [
            colors.window,
            colors.panel,
            colors.text,
            colors.text_muted,
            colors.text_faint,
            colors.line,
            colors.selected,
            colors.ink,
            colors.on_ink,
            colors.focus_ring,
            colors.ok,
            colors.waiting,
            colors.danger,
            colors.hover,
        ] {
            assert!(forced.contains(&color), "{color:?} is not a forced colour");
        }
    }

    #[test]
    fn the_chrome_tints_vibrancy_clears_mica_and_is_solid_otherwise() {
        // The material shows through a tint of the window's own colour.
        let vibrancy = Theme::new(Scheme::Dark, Platform::MacOs).with_material(Material::Vibrancy);
        let tint = vibrancy.chrome();
        let window = vibrancy.colors.window;
        assert_eq!((tint.h, tint.s, tint.l), (window.h, window.s, window.l));
        assert!(tint.a > 0.5 && tint.a < 1.);
        let mica = Theme::new(Scheme::Dark, Platform::Windows).with_material(Material::Mica);
        assert_eq!(mica.chrome(), transparent());
        let plain = Theme::new(Scheme::Light, Platform::Linux);
        assert_eq!(plain.chrome(), plain.colors.window);
        let contrast =
            Theme::new(Scheme::HighContrast, Platform::Windows).with_material(Material::Mica);
        assert_eq!(contrast.material(), Material::None);
        assert_eq!(contrast.chrome(), contrast.colors.window);
    }

    #[test]
    fn windows_has_its_own_radii() {
        assert_eq!(Radii::for_platform(Platform::Windows).md, px(5.));
        assert_eq!(Radii::for_platform(Platform::MacOs).lg, px(10.));
    }
}
