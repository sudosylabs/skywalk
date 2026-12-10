// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The paired computers as the window shows them: each one's name, system, presence and
//! picture, and what stands in before there is a list. The [`crate::engine`] makes them from
//! the engine's snapshot; [`Sample`] makes the design canvas's, for reviewing each state.

use gpui_kit::SharedString;
use vnilink::{DevicePresence, OperatingSystem};

use crate::ui::Tone;

/// How a paired computer can be reached now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Connected,
    Connecting,
    Reconnecting,
    /// Connected, and waiting for its person to allow this computer.
    AwaitingApproval,
    /// Reachable, but its person stopped accepting connections.
    NotAccepting,
    Offline,
}

impl Presence {
    /// The presence the engine reports, and whether this computer waits there to be allowed.
    pub fn of(presence: DevicePresence, awaiting_approval: bool) -> Self {
        match presence {
            DevicePresence::Connected if awaiting_approval => Self::AwaitingApproval,
            DevicePresence::Connected => Self::Connected,
            DevicePresence::Connecting => Self::Connecting,
            DevicePresence::Reconnecting => Self::Reconnecting,
            DevicePresence::NotAccepting => Self::NotAccepting,
            DevicePresence::Disconnected => Self::Offline,
        }
    }

    /// Whether the Online filter shows it: it is reachable now, or about to be again.
    pub fn is_online(self) -> bool {
        matches!(
            self,
            Self::Connected | Self::Reconnecting | Self::AwaitingApproval
        )
    }

    pub fn tone(self) -> Tone {
        match self {
            Self::Connected => Tone::Ok,
            Self::Connecting | Self::Reconnecting | Self::AwaitingApproval => Tone::Waiting,
            Self::NotAccepting | Self::Offline => Tone::Idle,
        }
    }

    pub fn status(self, words: &crate::language::Messages) -> String {
        match self {
            Self::Connected => words.devices_presence_connected(),
            Self::Connecting => words.devices_presence_connecting(),
            Self::Reconnecting => words.devices_presence_reconnecting(),
            Self::AwaitingApproval => words.devices_presence_waiting_to_be_allowed(),
            Self::NotAccepting => words.devices_presence_not_accepting_connections(),
            Self::Offline => words.devices_presence_offline(),
        }
    }

    /// What a card says where its screen would be, when the presence explains why there is
    /// no picture.
    pub fn screen_note(self, words: &crate::language::Messages) -> Option<String> {
        match self {
            Self::Connected | Self::Connecting | Self::Reconnecting => None,
            Self::AwaitingApproval => Some(words.devices_presence_pending_help()),
            Self::NotAccepting => Some(words.devices_presence_disabled_help()),
            Self::Offline => Some(words.devices_presence_offline_help()),
        }
    }
}

/// The last picture of a computer's screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    /// A sample's picture, drawn as its wallpaper and two windows.
    Picture {
        wallpaper: u32,
        front: u32,
        back: u32,
    },
    Loading,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// The engine's id of the computer: unique, unlike its name.
    pub id: SharedString,
    pub name: SharedString,
    /// Its operating system's name, or empty when it has not said.
    pub os: SharedString,
    pub presence: Presence,
    pub screen: Screen,
}

/// The name a person reads for an operating system.
pub fn system_name(os: Option<OperatingSystem>) -> &'static str {
    match os {
        Some(OperatingSystem::Macos) => "macOS",
        Some(OperatingSystem::Windows) => "Windows",
        Some(OperatingSystem::Linux) => "Linux",
        Some(OperatingSystem::Other) | None => "",
    }
}

/// Why the engine cannot list the computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// The key to this computer's installation is in a locked keychain.
    Locked,
    /// This computer's installation was found but cannot be read.
    Unreadable,
    /// The engine did not start, for another reason.
    Failed,
}

/// What the Devices page can show.
#[derive(Clone, Debug, PartialEq)]
pub enum Devices {
    Loading,
    Unavailable(Unavailable),
    Ready(Vec<Device>),
}

/// The design canvas's sample computers, one per state, for reviewing the window without
/// paired computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    /// Four computers, one of them selected.
    List,
    /// Six computers, one in each card state.
    Cards,
    Loading,
    Empty,
    Unavailable,
}

impl Sample {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "list" => Self::List,
            "cards" => Self::Cards,
            "loading" => Self::Loading,
            "empty" => Self::Empty,
            "unavailable" => Self::Unavailable,
            _ => return None,
        })
    }

    pub fn devices(self) -> Devices {
        let device = |name: &str, os: &str, presence, screen| Device {
            id: name.to_lowercase().replace(' ', "-").into(),
            name: name.to_owned().into(),
            os: os.to_owned().into(),
            presence,
            screen,
        };
        let picture = |wallpaper, front, back| Screen::Picture {
            wallpaper,
            front,
            back,
        };
        let studio = device(
            "Studio Mac",
            "macOS",
            Presence::Connected,
            picture(0x2b3f63, 0xe9ecf3, 0x25262b),
        );
        let travel = device(
            "Travel laptop",
            "Windows",
            Presence::Reconnecting,
            picture(0x1d4769, 0xf2f4f7, 0xd9e3ee),
        );
        match self {
            Self::List => Devices::Ready(vec![
                studio,
                device(
                    "Build box",
                    "Linux",
                    Presence::Connected,
                    picture(0x33263a, 0x26262b, 0xe6e2e6),
                ),
                travel,
                device(
                    "Living-room PC",
                    "Windows",
                    Presence::NotAccepting,
                    Screen::None,
                ),
            ]),
            Self::Cards => Devices::Ready(vec![
                studio,
                device("Build box", "Linux", Presence::Connected, Screen::Loading),
                travel,
                device("Living-room PC", "Windows", Presence::Offline, Screen::None),
                device(
                    "Office iMac",
                    "macOS",
                    Presence::AwaitingApproval,
                    Screen::None,
                ),
                device("Old ThinkPad", "Linux", Presence::Connecting, Screen::None),
            ]),
            Self::Loading => Devices::Loading,
            Self::Empty => Devices::Ready(Vec::new()),
            Self::Unavailable => Devices::Unavailable(Unavailable::Failed),
        }
    }

    pub fn this_computer(self) -> SharedString {
        "Atelier MacBook".into()
    }

    pub fn in_use_by(self) -> Option<SharedString> {
        matches!(self, Self::List | Self::Cards).then(|| "Living-room PC".into())
    }
}
