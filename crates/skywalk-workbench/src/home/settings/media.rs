// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The lists of the Audio & Camera page: the settings' own choices (every camera, System
//! default, Off) and then each device the engine lists, with a saved device that is not
//! connected kept at the end so the list still shows what was chosen.

use gpui_kit::SharedString;

use crate::engine::{MediaDevice, MediaDevices};
use crate::settings::{
    UserSettings,
    model::{AudioSource, Camera},
};

/// What a list on the page chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Camera,
    Microphone,
    SystemAudio,
}

/// A list's options and which one the settings choose.
#[derive(Debug, PartialEq, Eq)]
pub struct MediaList {
    pub options: Vec<SharedString>,
    pub selected: Option<usize>,
}

impl MediaKind {
    fn devices(self, media: &MediaDevices) -> &[MediaDevice] {
        match self {
            Self::Camera => &media.cameras,
            Self::Microphone => &media.microphones,
            Self::SystemAudio => &media.system_audio,
        }
    }

    /// The settings' own choices, before the devices.
    fn fixed(self, media: &MediaDevices, words: &crate::language::Messages) -> [SharedString; 2] {
        let default = |named: &Option<SharedString>| {
            named
                .clone()
                .unwrap_or_else(|| words.settings_media_system_default().into())
        };
        match self {
            Self::Camera => [
                words.settings_media_all_cameras().into(),
                words.settings_off().into(),
            ],
            Self::Microphone => [
                default(&media.default_microphone),
                words.settings_off().into(),
            ],
            Self::SystemAudio => [
                default(&media.default_system_audio),
                words.settings_off().into(),
            ],
        }
    }

    /// The device the settings name, when they name one.
    fn chosen_device(self, settings: &UserSettings) -> Option<&str> {
        match self {
            Self::Camera => match &settings.media.camera {
                Camera::Only(id) => Some(id),
                Camera::All | Camera::Off => None,
            },
            Self::Microphone => device(&settings.media.microphone),
            Self::SystemAudio => device(&settings.media.system_audio),
        }
    }

    /// Which of the fixed choices the settings make, when they name no device.
    fn fixed_selected(self, settings: &UserSettings) -> Option<usize> {
        let audio = |source: &AudioSource| match source {
            AudioSource::SystemDefault => Some(0),
            AudioSource::Off => Some(1),
            AudioSource::Device(_) => None,
        };
        match self {
            Self::Camera => match settings.media.camera {
                Camera::All => Some(0),
                Camera::Off => Some(1),
                Camera::Only(_) => None,
            },
            Self::Microphone => audio(&settings.media.microphone),
            Self::SystemAudio => audio(&settings.media.system_audio),
        }
    }

    fn not_connected(self, words: &crate::language::Messages) -> SharedString {
        match self {
            Self::Camera => words.settings_media_missing_camera().into(),
            Self::Microphone | Self::SystemAudio => words.settings_media_missing_source().into(),
        }
    }

    /// The list as the settings and the devices make it now.
    pub fn list(
        self,
        media: &MediaDevices,
        settings: &UserSettings,
        words: &crate::language::Messages,
    ) -> MediaList {
        let devices = self.devices(media);
        let mut options: Vec<SharedString> = self.fixed(media, words).into();
        options.extend(devices.iter().map(|device| device.label.clone()));
        let selected = match self.chosen_device(settings) {
            None => self.fixed_selected(settings),
            Some(id) => match devices.iter().position(|device| device.id == id) {
                Some(index) => Some(index + 2),
                None => {
                    options.push(self.not_connected(words));
                    Some(options.len() - 1)
                }
            },
        };
        MediaList { options, selected }
    }

    /// Writes the option at `index` of [`MediaKind::list`] into the settings. Choosing the
    /// device that is not connected changes nothing.
    pub fn choose(self, media: &MediaDevices, index: usize, settings: &mut UserSettings) {
        let choice = match index {
            0 => Choice::Every,
            1 => Choice::Off,
            index => match self.devices(media).get(index - 2) {
                Some(device) => Choice::Device(device.id.clone()),
                None => return,
            },
        };
        match self {
            Self::Camera => {
                settings.media.camera = match choice {
                    Choice::Every => Camera::All,
                    Choice::Off => Camera::Off,
                    Choice::Device(id) => Camera::Only(id),
                }
            }
            Self::Microphone => settings.media.microphone = choice.audio(),
            Self::SystemAudio => settings.media.system_audio = choice.audio(),
        }
    }
}

/// An option of a list: its first fixed choice (every camera, or System default), Off, or a
/// device.
enum Choice {
    Every,
    Off,
    Device(String),
}

impl Choice {
    fn audio(self) -> AudioSource {
        match self {
            Self::Every => AudioSource::SystemDefault,
            Self::Off => AudioSource::Off,
            Self::Device(id) => AudioSource::Device(id),
        }
    }
}

fn device(source: &AudioSource) -> Option<&str> {
    match source {
        AudioSource::Device(id) => Some(id),
        AudioSource::SystemDefault | AudioSource::Off => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media() -> MediaDevices {
        let device = |id: &str, label: &str| MediaDevice {
            id: id.into(),
            label: label.to_owned().into(),
        };
        MediaDevices {
            cameras: vec![device("cam-1", "FaceTime HD Camera")],
            microphones: vec![
                device("mic-1", "MacBook Pro Microphone"),
                device("mic-2", "USB Microphone"),
            ],
            system_audio: Vec::new(),
            default_microphone: Some("System default (MacBook Pro Microphone)".into()),
            default_system_audio: None,
        }
    }

    fn shown(list: &MediaList) -> Vec<String> {
        list.options
            .iter()
            .enumerate()
            .map(|(index, option)| {
                let mark = if list.selected == Some(index) {
                    "> "
                } else {
                    "  "
                };
                format!("{mark}{option}")
            })
            .collect()
    }

    #[test]
    fn a_chosen_microphone_is_selected_among_the_devices() {
        let media = media();
        let mut settings = UserSettings::default();
        assert_eq!(
            shown(&MediaKind::Microphone.list(
                &media,
                &settings,
                &crate::language::english_catalog()
            )),
            [
                "> System default (MacBook Pro Microphone)",
                "  Off",
                "  MacBook Pro Microphone",
                "  USB Microphone",
            ]
        );

        MediaKind::Microphone.choose(&media, 3, &mut settings);
        assert_eq!(
            settings.media.microphone,
            AudioSource::Device("mic-2".into())
        );
        assert_eq!(
            MediaKind::Microphone
                .list(&media, &settings, &crate::language::english_catalog())
                .selected,
            Some(3)
        );

        MediaKind::Camera.choose(&media, 1, &mut settings);
        assert_eq!(settings.media.camera, Camera::Off);
    }

    #[test]
    fn a_device_that_is_not_connected_stays_chosen_at_the_end() {
        let media = media();
        let mut settings = UserSettings::default();
        settings.media.camera = Camera::Only("cam-unplugged".into());
        assert_eq!(
            shown(&MediaKind::Camera.list(&media, &settings, &crate::language::english_catalog())),
            [
                "  All cameras",
                "  Off",
                "  FaceTime HD Camera",
                "> Chosen camera (not connected)",
            ]
        );

        MediaKind::Camera.choose(&media, 3, &mut settings);
        assert_eq!(
            settings.media.camera,
            Camera::Only("cam-unplugged".into()),
            "choosing it again changes nothing"
        );
        assert_eq!(
            shown(&MediaKind::SystemAudio.list(
                &media,
                &settings,
                &crate::language::english_catalog()
            ))[0],
            "> System default"
        );
    }
}
