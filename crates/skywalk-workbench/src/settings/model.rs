// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The settings this app keeps in its own file, as types: a value that deserializes is a value
//! the app can use, so nothing downstream re-checks it.
//!
//! What the engine keeps (sharing, remote actions, power, terminal limits, relays and this
//! computer's name) is not here: the engine owns those values and their rules.

use std::{fmt, path::PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct UserSettings {
    pub general: General,
    pub appearance: Appearance,
    pub remote_desktop: RemoteDesktop,
    pub input: Input,
    pub media: Media,
    pub terminal: Terminal,
    pub recording: Recording,
    pub diagnostics: Diagnostics,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct General {
    /// Whether paired computers may connect; off disconnects the connected ones.
    pub accept_connections: bool,
    /// Whether the app keeps running in the tray when its window is closed.
    pub run_in_background: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            accept_connections: true,
            run_in_background: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Appearance {
    pub theme: Theme,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct RemoteDesktop {
    pub picture_size: PictureSize,
    pub limits: StreamLimits,
    pub codec: Codec,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Input {
    pub typing: Typing,
    pub swap_modifiers: SwapModifiers,
    /// Retained for older settings files. The desktop uses absolute display coordinates.
    pub pointer_speed: PointerSpeed,
    pub reverse_scrolling: bool,
    pub swap_mouse_buttons: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Media {
    pub camera: Camera,
    pub microphone: AudioSource,
    pub system_audio: AudioSource,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Terminal {
    /// The shell paired computers get; `None` is the system's own.
    pub shell: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Recording {
    /// Where recordings go; `None` is the engine's default folder.
    pub folder: Option<PathBuf>,
    pub file_size: Gibibytes,
    pub file_minutes: Bounded<1, 1440>,
    pub files_per_recording: Bounded<1, 65535>,
    pub size_per_recording: Gibibytes,
}

impl Recording {
    /// Where recordings go: the chosen folder, else Skywalk in the system's Pictures folder.
    pub fn destination(&self) -> Option<PathBuf> {
        self.folder
            .clone()
            .or_else(|| dirs::picture_dir().map(|pictures| pictures.join(env!("SKYWALK_APP_NAME"))))
    }
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            folder: None,
            file_size: Gibibytes(10),
            file_minutes: Bounded(60),
            files_per_recording: Bounded(10),
            size_per_recording: Gibibytes(100),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Diagnostics {
    pub engine_log: LogLevel,
    pub application_log: LogLevel,
    /// Levels per area, such as `skywalk::files=debug`; replaces `engine_log` when set.
    pub engine_log_filter: Option<String>,
}

/// The most bandwidth, frame rate and picture size a stream may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct StreamLimits {
    pub bandwidth_kbps: Bounded<1, 50000>,
    pub frame_rate: Bounded<1, 60>,
    pub width: Bounded<1, 7680>,
    pub height: Bounded<1, 7680>,
}

impl Default for StreamLimits {
    fn default() -> Self {
        Self {
            bandwidth_kbps: Bandwidth::Automatic.kbps().unwrap_or(Bounded(50000)),
            frame_rate: Bounded(30),
            width: Bounded(1920),
            height: Bounded(1080),
        }
    }
}

impl StreamLimits {
    /// The bandwidth choice these limits show: a preset's own limit, else Maximum.
    pub fn bandwidth(&self) -> Bandwidth {
        Bandwidth::ALL
            .iter()
            .copied()
            .find(|choice| choice.kbps() == Some(self.bandwidth_kbps))
            .unwrap_or(Bandwidth::Maximum)
    }
}

/// A whole number from `MIN` to `MAX`; anything else is refused when it is read or typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct Bounded<const MIN: u32, const MAX: u32>(u32);

impl<const MIN: u32, const MAX: u32> Bounded<MIN, MAX> {
    pub const MIN: u32 = MIN;
    pub const MAX: u32 = MAX;

    pub fn get(self) -> u32 {
        self.0
    }
}

impl<const MIN: u32, const MAX: u32> TryFrom<u32> for Bounded<MIN, MAX> {
    type Error = OutOfRange;

    fn try_from(value: u32) -> Result<Self, OutOfRange> {
        if (MIN..=MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(OutOfRange {
                min: MIN.to_string(),
                max: MAX.to_string(),
                tenths: false,
            })
        }
    }
}

impl<const MIN: u32, const MAX: u32> From<Bounded<MIN, MAX>> for u32 {
    fn from(value: Bounded<MIN, MAX>) -> u32 {
        value.0
    }
}

impl<const MIN: u32, const MAX: u32> fmt::Display for Bounded<MIN, MAX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A value outside what a setting accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutOfRange {
    min: String,
    max: String,
    /// The value is kept to one decimal place.
    tenths: bool,
}

impl OutOfRange {
    pub(crate) fn message(&self, words: &crate::language::Messages) -> String {
        if self.tenths {
            words.settings_error_range_tenths(&self.min, &self.max)
        } else {
            words.settings_error_range(&self.min, &self.max)
        }
    }
}

impl fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Enter a value from {} to {}", self.min, self.max)?;
        f.write_str(if self.tenths {
            ", with at most one decimal place."
        } else {
            "."
        })
    }
}

/// Pointer speed in percent of the system's.
pub type PointerSpeed = Bounded<1, 400>;

impl Default for Bounded<1, 400> {
    fn default() -> Self {
        Self(100)
    }
}

/// A size from 0.1 to 1024 GiB, kept in tenths so it is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Gibibytes(u32);

impl Gibibytes {
    const MAX_TENTHS: u32 = 10240;

    pub fn bytes(self) -> u64 {
        u64::from(self.0) * (1 << 30) / 10
    }
}

impl TryFrom<f64> for Gibibytes {
    type Error = OutOfRange;

    fn try_from(value: f64) -> Result<Self, OutOfRange> {
        let tenths = (value * 10.0).round();
        if (value * 10.0 - tenths).abs() < 1e-9
            && (1.0..=f64::from(Self::MAX_TENTHS)).contains(&tenths)
        {
            Ok(Self(tenths as u32))
        } else {
            Err(OutOfRange {
                min: "0.1".into(),
                max: "1024".into(),
                tenths: true,
            })
        }
    }
}

impl From<Gibibytes> for f64 {
    fn from(value: Gibibytes) -> f64 {
        f64::from(value.0) / 10.0
    }
}

impl fmt::Display for Gibibytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 % 10 {
            0 => write!(f, "{}", self.0 / 10),
            tenth => write!(f, "{}.{tenth}", self.0 / 10),
        }
    }
}

/// A closed set of choices a page offers, in the order it shows them.
pub trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [Self];

    fn label(self) -> crate::language::Label;

    /// A line explaining the choice, when the page shows one.
    fn description(self) -> Option<crate::language::Label> {
        None
    }
}

macro_rules! choices {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident => $label:ident $(, $description:ident)?;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $name {
            $($(#[$variant_meta])* $variant,)*
        }

        impl Choice for $name {
            const ALL: &'static [Self] = &[$(Self::$variant),*];

            fn label(self) -> crate::language::Label {
                match self {
                    $(Self::$variant => crate::language::Messages::$label,)*
                }
            }

            fn description(self) -> Option<crate::language::Label> {
                match self {
                    $(Self::$variant => None$(.or(Some(crate::language::Messages::$description as crate::language::Label)))?,)*
                }
            }
        }
    };
}

choices! {
    Theme {
        #[default]
        System => settings_system;
        Light => settings_light;
        Dark => settings_dark;
        HighContrast => settings_high_contrast;
    }
}

choices! {
    PictureSize {
        #[default]
        Fit => settings_fit, settings_fit_description;
        Stretch => settings_stretch, settings_stretch_description;
        Original => settings_original_size, settings_original_size_description;
    }
}

choices! {
    /// How a stream's bandwidth limit is chosen.
    Bandwidth {
        #[default]
        Automatic => settings_automatic, settings_automatic_description;
        DataSaver => settings_data_saver, settings_data_saver_description;
        Maximum => settings_maximum, settings_maximum_description;
    }
}

impl Bandwidth {
    /// The limit a preset sets; Maximum's is typed.
    pub fn kbps(self) -> Option<Bounded<1, 50000>> {
        match self {
            Self::Automatic => Some(Bounded(50000)),
            Self::DataSaver => Some(Bounded(2000)),
            Self::Maximum => None,
        }
    }

    /// The limit Maximum starts from when it is chosen.
    pub const MAXIMUM_START: Bounded<1, 50000> = Bounded(20000);
}

choices! {
    Codec {
        #[default]
        Automatic => settings_automatic;
        H264 => settings_h_264;
        H265 => settings_h_265;
        Vp8 => settings_vp8;
        Vp9 => settings_vp9;
        Av1 => settings_av1;
    }
}

choices! {
    Typing {
        #[default]
        Characters => settings_characters, settings_characters_description;
        PhysicalKeys => settings_physical_keys, settings_physical_keys_description;
        TranslateShortcuts => settings_translate_shortcuts, settings_translate_shortcuts_description;
    }
}

choices! {
    SwapModifiers {
        #[default]
        BetweenMacAndPc => settings_between_a_mac_and_a_pc, settings_between_a_mac_and_a_pc_description;
        Always => settings_always, settings_always_description;
        Never => settings_never, settings_never_description;
    }
}

choices! {
    LogLevel {
        Off => settings_off;
        Error => settings_errors;
        Warn => settings_warnings;
        #[default]
        Info => settings_information;
        Debug => settings_debug;
        Trace => settings_everything;
    }
}

/// The cameras paired computers can view.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Camera {
    #[default]
    All,
    Off,
    /// One camera, by the id the engine lists it with.
    Only(String),
}

/// A sound source this computer shares.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudioSource {
    #[default]
    SystemDefault,
    Off,
    /// One device, by the id the engine lists it with.
    Device(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_holds_only_what_it_names_and_refuses_what_is_out_of_range() {
        let settings: UserSettings = serde_json::from_str(
            r#"{ "input": { "pointer-speed": 250 }, "recording": { "file-size": 1.5 } }"#,
        )
        .unwrap();
        assert_eq!(settings.input.pointer_speed.get(), 250);
        assert_eq!(settings.recording.file_size.to_string(), "1.5");
        assert_eq!(settings.appearance.theme, Theme::System);
        for refused in [
            r#"{ "input": { "pointer-speed": 0 } }"#,
            r#"{ "recording": { "file-size": 1.25 } }"#,
            r#"{ "appearance": { "theme": "purple" } }"#,
            r#"{ "appearance": { "colour": "dark" } }"#,
        ] {
            assert!(
                serde_json::from_str::<UserSettings>(refused).is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn the_bandwidth_choice_follows_the_limit() {
        let mut limits = StreamLimits::default();
        assert_eq!(limits.bandwidth(), Bandwidth::Automatic);
        limits.bandwidth_kbps = Bounded(2000);
        assert_eq!(limits.bandwidth(), Bandwidth::DataSaver);
        limits.bandwidth_kbps = Bounded(12000);
        assert_eq!(limits.bandwidth(), Bandwidth::Maximum);
    }
}
