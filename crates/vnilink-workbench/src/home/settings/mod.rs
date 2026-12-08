// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Home's settings pages: what each page shows, as sections of rows. A row reads and writes one
//! field of [`UserSettings`] through the accessors it is built with, so a page cannot name a
//! setting that does not exist or give it a value of the wrong type.
//!
//! Some rows show what others keep, the same way: what paired computers may use and this
//! computer's name, power and terminal limits are the engine's ([`crate::engine::Access`],
//! [`crate::engine::Kept`]), and what the system lets VniLink do is its own
//! ([`crate::permissions`]). A change to them is shown at once and written by the engine; a
//! refusal shows under its section, as a settings refusal does.

mod page;

use std::{fmt::Display, rc::Rc};

use vnilink::{
    CustomRelay, SharingPolicy, SharingPolicyUpdate, SystemPolicy, SystemSupport,
    power::PowerPolicy, terminal::MAX_TERMINAL_SESSIONS,
};
use vnilink_app::OsPermission;

pub use self::page::SettingsPage;
use super::pages::PageId;
use crate::{
    engine::{Kept, Relay},
    platform::Platform,
    settings::{
        UserSettings,
        model::{
            AudioSource, Bandwidth, Bounded, Camera, Choice, Codec, Gibibytes, LogLevel,
            OutOfRange, PictureSize, SwapModifiers, Theme, Typing,
        },
    },
};

pub struct Page {
    pub description: &'static str,
    pub sections: Vec<Section>,
}

pub struct Section {
    pub title: Option<&'static str>,
    pub description: Option<&'static str>,
    pub rows: Vec<Row>,
    /// Who keeps the section's settings, when it is not this app.
    pub keeper: Option<Keeper>,
}

/// Where settings this app does not keep live, when it cannot show them yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keeper {
    /// The connection engine, which owns power, terminal limits, relays and this computer's
    /// name.
    Engine,
}

impl Keeper {
    /// Why the section's values are not shown.
    pub fn unavailable(self) -> &'static str {
        match self {
            Self::Engine => "Kept by the connection engine. The GPUI workbench can’t show it yet.",
        }
    }
}

type Get<T> = Rc<dyn Fn(&UserSettings) -> T>;
type Set<T> = Rc<dyn Fn(&mut UserSettings, T)>;
/// Reads what was typed into the settings, or says why it is refused.
type Parse = Rc<dyn Fn(&mut UserSettings, &str) -> Result<(), String>>;
type KeptGet<T> = Rc<dyn Fn(&Kept) -> T>;
type KeptSet<T> = Rc<dyn Fn(&mut Kept, T)>;
/// Reads what was typed into what the engine keeps, or says why it is refused.
type KeptParse = Rc<dyn Fn(&mut Kept, &str) -> Result<(), String>>;

pub struct Row {
    pub title: &'static str,
    pub help: Option<&'static str>,
    pub kind: RowKind,
    /// Whether the row can be changed with the settings as they are; always, when `None`.
    pub enabled: Option<fn(&UserSettings) -> bool>,
}

pub enum RowKind {
    Switch {
        get: Get<bool>,
        set: Set<bool>,
    },
    Choice {
        style: ChoiceStyle,
        /// Each choice's label and the line explaining it.
        options: Vec<(&'static str, Option<&'static str>)>,
        get: Get<usize>,
        set: Set<usize>,
    },
    Number {
        unit: Option<&'static str>,
        get: Get<String>,
        /// Reads what was typed; refuses it with a message.
        set: Parse,
    },
    PointerSpeed,
    RecordingFolder,
    /// A setting someone else keeps, or this app cannot change yet; the help says why.
    Unavailable,
    /// A choice among sources the engine lists, shown as saved.
    EngineChoice {
        get: Get<&'static str>,
    },
    /// Something paired computers may use here, as the engine keeps it.
    Sharing {
        get: fn(&SharingPolicy) -> bool,
        set: fn(bool) -> SharingPolicyUpdate,
    },
    /// A remote action paired computers may take here, which this computer may not support.
    RemoteAction {
        get: fn(&SystemPolicy) -> bool,
        set: fn(&mut SystemPolicy, bool),
        supported: fn(&SystemSupport) -> bool,
    },
    /// A permission the system keeps.
    Permission(OsPermission),
    /// A switch over what the engine keeps of this computer's settings.
    KeptSwitch {
        get: KeptGet<bool>,
        set: KeptSet<bool>,
    },
    /// Text typed into what the engine keeps of this computer's settings.
    KeptField {
        field: KeptFieldKind,
        get: KeptGet<String>,
        /// Reads what was typed; refuses it with a message.
        set: KeptParse,
    },
    /// The shell paired computers get, among those this computer has. The choice is a
    /// setting the engine is asked for.
    Shell,
    /// The relays the engine keeps, each with a button that removes it.
    Relays,
    /// A field that adds a relay to [`RowKind::Relays`].
    AddRelay,
}

/// What a field over what the engine keeps holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptFieldKind {
    /// A number, in `unit` when it has one.
    Number(Option<&'static str>),
    /// This computer's name; empty shows the system's.
    ComputerName,
}

impl RowKind {
    /// Whether the row shows what the engine keeps, so it waits for the engine's reading.
    pub fn reads_engine(&self) -> bool {
        matches!(
            self,
            Self::Sharing { .. }
                | Self::RemoteAction { .. }
                | Self::KeptSwitch { .. }
                | Self::KeptField { .. }
                | Self::Shell
                | Self::Relays
                | Self::AddRelay
        )
    }

    /// Whether the row shows what paired computers may use here.
    pub fn reads_access(&self) -> bool {
        matches!(self, Self::Sharing { .. } | Self::RemoteAction { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceStyle {
    /// Side by side; for a few short choices.
    Segmented,
    /// One under another, each with its line.
    Radios,
    /// A list that opens below its button.
    List,
}

/// A value typed into a field.
pub trait Typed: Sized + Display {
    fn parse(text: &str) -> Result<Self, String>;
}

impl<const MIN: u32, const MAX: u32> Typed for Bounded<MIN, MAX> {
    fn parse(text: &str) -> Result<Self, String> {
        let number: u32 = text
            .trim()
            .parse()
            .map_err(|_| "Enter a whole number.".to_owned())?;
        Self::try_from(number).map_err(|error: OutOfRange| error.to_string())
    }
}

impl Typed for Gibibytes {
    fn parse(text: &str) -> Result<Self, String> {
        let number: f64 = text
            .trim()
            .parse()
            .map_err(|_| "Enter a number.".to_owned())?;
        Self::try_from(number).map_err(|error| error.to_string())
    }
}

impl Row {
    fn switch(
        title: &'static str,
        help: Option<&'static str>,
        get: fn(&UserSettings) -> bool,
        set: fn(&mut UserSettings, bool),
    ) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind: RowKind::Switch {
                get: Rc::new(get),
                set: Rc::new(set),
            },
        }
    }

    fn choice<T: Choice>(
        title: &'static str,
        help: Option<&'static str>,
        style: ChoiceStyle,
        get: fn(&UserSettings) -> T,
        set: fn(&mut UserSettings, T),
    ) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind: RowKind::Choice {
                style,
                options: T::ALL
                    .iter()
                    .map(|choice| (choice.label(), choice.description()))
                    .collect(),
                get: Rc::new(move |settings| {
                    let value = get(settings);
                    T::ALL
                        .iter()
                        .position(|choice| *choice == value)
                        .unwrap_or_default()
                }),
                set: Rc::new(move |settings, index| set(settings, T::ALL[index])),
            },
        }
    }

    fn number<T: Typed + 'static>(
        title: &'static str,
        help: Option<&'static str>,
        unit: Option<&'static str>,
        get: fn(&UserSettings) -> T,
        set: fn(&mut UserSettings, T),
    ) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind: RowKind::Number {
                unit,
                get: Rc::new(move |settings| get(settings).to_string()),
                set: Rc::new(move |settings, text| {
                    set(settings, T::parse(text)?);
                    Ok(())
                }),
            },
        }
    }

    fn unavailable(title: &'static str, help: Option<&'static str>) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind: RowKind::Unavailable,
        }
    }

    fn engine_choice(
        title: &'static str,
        help: Option<&'static str>,
        get: fn(&UserSettings) -> &'static str,
    ) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind: RowKind::EngineChoice { get: Rc::new(get) },
        }
    }

    fn kept_switch(
        title: &'static str,
        help: Option<&'static str>,
        get: impl Fn(&Kept) -> bool + 'static,
        set: impl Fn(&mut Kept, bool) + 'static,
    ) -> Self {
        Self::other(
            title,
            help,
            RowKind::KeptSwitch {
                get: Rc::new(get),
                set: Rc::new(set),
            },
        )
    }

    /// A number the engine keeps, read as `T` and refused by `set` when it does not fit the
    /// rest of what the engine keeps.
    fn kept_number<T: Typed + 'static>(
        title: &'static str,
        help: Option<&'static str>,
        unit: Option<&'static str>,
        get: impl Fn(&Kept) -> T + 'static,
        set: impl Fn(&mut Kept, T) -> Result<(), String> + 'static,
    ) -> Self {
        Self::other(
            title,
            help,
            RowKind::KeptField {
                field: KeptFieldKind::Number(unit),
                get: Rc::new(move |kept| get(kept).to_string()),
                set: Rc::new(move |kept, text| set(kept, T::parse(text)?)),
            },
        )
    }

    fn other(title: &'static str, help: Option<&'static str>, kind: RowKind) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind,
        }
    }

    fn enabled_when(mut self, enabled: fn(&UserSettings) -> bool) -> Self {
        self.enabled = Some(enabled);
        self
    }
}

impl Section {
    fn new(title: Option<&'static str>, description: Option<&'static str>, rows: Vec<Row>) -> Self {
        Self {
            title,
            description,
            rows,
            keeper: None,
        }
    }

    fn kept_by(mut self, keeper: Keeper) -> Self {
        self.keeper = Some(keeper);
        self
    }
}

/// The settings page `id` shows, if it is one.
pub fn page(id: PageId) -> Option<Page> {
    Some(match id {
        PageId::Devices => return None,
        PageId::General => general(),
        PageId::Connection => Page {
            description: "Relays and how your computers connect.",
            sections: vec![Section::new(
                Some("Relay servers"),
                Some(
                    "Your computers meet through a relay when they can’t reach each other directly. With none listed, VniLink’s public relays are used.",
                ),
                vec![
                    Row::other("Relays", None, RowKind::Relays),
                    Row::other(
                        "Add a relay",
                        Some("Up to eight. Use HTTPS, or HTTP for a loopback address."),
                        RowKind::AddRelay,
                    ),
                ],
            )],
        },
        PageId::Access => access(),
        PageId::RemoteDesktop => remote_desktop(),
        PageId::Keyboard => keyboard(),
        PageId::Terminal => Page {
            description: "What paired computers get when they open a terminal on this computer.",
            sections: vec![
                Section::new(
                    None,
                    None,
                    vec![Row::other(
                        "Shell",
                        Some(
                            "Paired computers can’t choose another. A change waits until no terminal is open here.",
                        ),
                        RowKind::Shell,
                    )],
                ),
                Section::new(
                    Some("Limits"),
                    Some("Can’t change while a terminal is open here."),
                    vec![
                        Row::kept_number(
                            "Terminals at once",
                            Some("Across all paired computers."),
                            None,
                            |kept| Sessions::new(kept.terminal.max_sessions),
                            |kept, at_once: Sessions| {
                                let terminal = &mut kept.terminal;
                                terminal.max_sessions = at_once.count();
                                terminal.max_sessions_per_peer =
                                    terminal.max_sessions_per_peer.min(at_once.count());
                                Ok(())
                            },
                        ),
                        Row::kept_number(
                            "Per computer",
                            None,
                            None,
                            |kept| Sessions::new(kept.terminal.max_sessions_per_peer),
                            |kept, per_computer: Sessions| {
                                if per_computer.count() > kept.terminal.max_sessions {
                                    return Err(format!(
                                        "Enter at most {}, the terminals at once.",
                                        kept.terminal.max_sessions
                                    ));
                                }
                                kept.terminal.max_sessions_per_peer = per_computer.count();
                                Ok(())
                            },
                        ),
                    ],
                ),
            ],
        },
        PageId::Audio => Page {
            description: "The camera and sound this computer shares. Paired computers also need them turned on in Access & Security.",
            sections: vec![
                Section::new(
                    None,
                    None,
                    vec![
                        Row::engine_choice(
                            "Camera",
                            Some("The cameras paired computers can view."),
                            |settings| match settings.media.camera {
                                Camera::All => "All cameras",
                                Camera::Off => "Off",
                                Camera::Only(_) => "One camera",
                            },
                        ),
                        Row::engine_choice("Microphone", None, |settings| {
                            audio(&settings.media.microphone)
                        }),
                        Row::engine_choice(
                            "System audio",
                            Some("Your own speakers keep playing."),
                            |settings| audio(&settings.media.system_audio),
                        ),
                    ],
                )
                .kept_by(Keeper::Engine),
            ],
        },
        PageId::Recording => recording(),
        PageId::Power => power(),
    })
}

fn audio(source: &AudioSource) -> &'static str {
    match source {
        AudioSource::SystemDefault => "System default",
        AudioSource::Off => "Off",
        AudioSource::Device(_) => "Chosen device",
    }
}

fn general() -> Page {
    let keep_running = match Platform::CURRENT {
        Platform::MacOs => Row::switch(
            "Keep running when the window is closed",
            Some(
                "VniLink stays in the Dock, so paired computers can still connect. Click its icon to open the window again.",
            ),
            |settings| settings.general.run_in_background,
            |settings, on| settings.general.run_in_background = on,
        ),
        Platform::Windows | Platform::Linux => Row::unavailable(
            "Keep running when the window is closed",
            Some("The GPUI workbench has no tray icon yet, so closing its window quits it."),
        ),
    };
    Page {
        description: "How VniLink starts, looks and stays reachable.",
        sections: vec![
            Section::new(
                None,
                None,
                vec![Row::other(
                    "Computer name",
                    Some(
                        "What your paired computers call this one. Leave it empty to use the name from your system settings.",
                    ),
                    RowKind::KeptField {
                        field: KeptFieldKind::ComputerName,
                        get: Rc::new(|kept| kept.name.clone().unwrap_or_default()),
                        set: Rc::new(|kept, text| {
                            kept.name = computer_name(text)?;
                            Ok(())
                        }),
                    },
                )],
            ),
            Section::new(
                None,
                None,
                vec![
                    Row::switch(
                        "Accept connections from paired computers",
                        Some("When off, connected computers are disconnected."),
                        |settings| settings.general.accept_connections,
                        |settings, on| settings.general.accept_connections = on,
                    ),
                    Row::unavailable(
                        "Start when you sign in",
                        Some("The GPUI workbench cannot start at sign-in yet."),
                    ),
                    keep_running,
                ],
            ),
            Section::new(
                Some("Appearance"),
                None,
                vec![Row::choice::<Theme>(
                    "Theme",
                    None,
                    ChoiceStyle::Segmented,
                    |settings| settings.appearance.theme,
                    |settings, theme| settings.appearance.theme = theme,
                )],
            ),
            Section::new(
                Some("Diagnostics"),
                None,
                vec![
                    Row::choice::<LogLevel>(
                        "Engine log",
                        Some(
                            "What VniLink records in its engine log. Higher levels help explain a problem and take more space.",
                        ),
                        ChoiceStyle::List,
                        |settings| settings.diagnostics.engine_log,
                        |settings, level| settings.diagnostics.engine_log = level,
                    ),
                    Row::choice::<LogLevel>(
                        "Application log",
                        Some("What VniLink records about its windows and settings."),
                        ChoiceStyle::List,
                        |settings| settings.diagnostics.application_log,
                        |settings, level| settings.diagnostics.application_log = level,
                    ),
                ],
            ),
        ],
    }
}

fn access() -> Page {
    let sharing = |title, help, get, set| Row::other(title, help, RowKind::Sharing { get, set });
    let action = |title, help, get, set, supported| {
        Row::other(
            title,
            help,
            RowKind::RemoteAction {
                get,
                set,
                supported,
            },
        )
    };
    let mut sections = vec![Section::new(
        Some("Sharing with paired computers"),
        Some("Applies to every paired computer. Turning something off ends its use right away."),
        vec![
            sharing(
                "Screen viewing and remote control",
                None,
                |policy: &SharingPolicy| policy.view && policy.control,
                |on| SharingPolicyUpdate {
                    view: Some(on),
                    control: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                "Files",
                None,
                |policy| policy.files,
                |on| SharingPolicyUpdate {
                    files: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                "Terminal",
                None,
                |policy| policy.terminal,
                |on| SharingPolicyUpdate {
                    terminal: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                "Camera",
                None,
                |policy| policy.camera,
                |on| SharingPolicyUpdate {
                    camera: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            Row::unavailable(
                "Microphone",
                Some("Remote microphone listening is unavailable in this version."),
            ),
            sharing(
                "System audio",
                Some(
                    "Turns on with screen viewing. Turn it off to share the picture without sound.",
                ),
                |policy| policy.system_audio,
                |on| SharingPolicyUpdate {
                    system_audio: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            Row::unavailable(
                "Clipboard",
                Some("Desktop clipboard sync is unavailable in this version."),
            ),
            sharing(
                "Allow recording of shared screens and cameras",
                None,
                |policy| policy.recording,
                |on| SharingPolicyUpdate {
                    recording: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                "System actions",
                Some("Only the actions turned on under Remote actions."),
                |policy| policy.system_actions,
                |on| SharingPolicyUpdate {
                    system_actions: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                "Allow access without asking",
                Some(
                    "Paired computers use what’s shared without anyone here accepting them. When off, this computer asks each time one starts.",
                ),
                |policy| policy.unattended,
                |on| SharingPolicyUpdate {
                    unattended: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
        ],
    )];
    // The microphone is not shared in this version, so its permission is not asked for here.
    let permissions: Vec<Row> = OsPermission::asked_here()
        .iter()
        .filter(|&&permission| permission != OsPermission::Microphone)
        .map(|&permission| {
            let (title, help) = permission_row(permission);
            Row::other(title, Some(help), RowKind::Permission(permission))
        })
        .collect();
    if !permissions.is_empty() {
        sections.push(Section::new(
            Some("Permissions on this computer"),
            Some("What your system lets VniLink do. Allowing something here doesn’t share it."),
            permissions,
        ));
    }
    sections.push(Section::new(
        Some("Remote actions"),
        Some("Used when System actions is on."),
        vec![
            action(
                "Lock this computer",
                None,
                |policy: &SystemPolicy| policy.allow_lock,
                |policy: &mut SystemPolicy, on| policy.allow_lock = on,
                |support: &SystemSupport| support.lock,
            ),
            action(
                "Restart",
                None,
                |policy| policy.allow_restart,
                |policy, on| policy.allow_restart = on,
                |support| support.restart,
            ),
            action(
                "Shut down",
                None,
                |policy| policy.allow_shutdown,
                |policy, on| policy.allow_shutdown = on,
                |support| support.shutdown,
            ),
            action(
                "Privacy mode",
                Some("Blanks this display for people nearby during a remote session."),
                |policy| policy.allow_privacy,
                |policy, on| policy.allow_privacy = on,
                |support| support.privacy,
            ),
        ],
    ));
    Page {
        description: "What paired computers may use here, and what your system lets VniLink do.",
        sections,
    }
}

/// A permission's title and what it lets paired computers do, as the system's settings name it.
fn permission_row(permission: OsPermission) -> (&'static str, &'static str) {
    match permission {
        OsPermission::ScreenRecording => (
            "Screen Recording",
            "Lets paired computers see this screen and hear its sound. macOS may ask you to reopen VniLink after you allow it.",
        ),
        OsPermission::Accessibility => (
            "Accessibility",
            "Lets paired computers move the pointer and type here.",
        ),
        OsPermission::Camera => (
            "Camera",
            "Lets paired computers view the cameras you share.",
        ),
        OsPermission::Microphone => (
            "Microphone",
            "Lets paired computers hear the microphone you share.",
        ),
    }
}

fn remote_desktop() -> Page {
    Page {
        description: "Defaults for the remote desktop sessions you start. The other computer may lower them.",
        sections: vec![
            Section::new(
                Some("Picture"),
                None,
                vec![Row::choice::<PictureSize>(
                    "Picture size",
                    None,
                    ChoiceStyle::Radios,
                    |settings| settings.remote_desktop.picture_size,
                    |settings, size| settings.remote_desktop.picture_size = size,
                )],
            ),
            Section::new(
                Some("Stream limits"),
                Some(
                    "The most bandwidth, frame rate and picture size a stream may use. A stream uses what its picture and the connection allow, up to these limits.",
                ),
                vec![
                    Row::choice::<Bandwidth>(
                        "Bandwidth",
                        None,
                        ChoiceStyle::Radios,
                        |settings| settings.remote_desktop.limits.bandwidth(),
                        |settings, choice| {
                            let limits = &mut settings.remote_desktop.limits;
                            limits.bandwidth_kbps = match choice.kbps() {
                                Some(kbps) => kbps,
                                None if limits.bandwidth() == Bandwidth::Maximum => {
                                    limits.bandwidth_kbps
                                }
                                None => Bandwidth::MAXIMUM_START,
                            };
                        },
                    ),
                    Row::number(
                        "Most bandwidth",
                        None,
                        Some("kbit/s"),
                        |settings| settings.remote_desktop.limits.bandwidth_kbps,
                        |settings, kbps| settings.remote_desktop.limits.bandwidth_kbps = kbps,
                    )
                    .enabled_when(|settings| {
                        settings.remote_desktop.limits.bandwidth() == Bandwidth::Maximum
                    }),
                    Row::number(
                        "Frame rate",
                        None,
                        Some("fps"),
                        |settings| settings.remote_desktop.limits.frame_rate,
                        |settings, rate| settings.remote_desktop.limits.frame_rate = rate,
                    ),
                    Row::number(
                        "Width",
                        None,
                        Some("px"),
                        |settings| settings.remote_desktop.limits.width,
                        |settings, width| settings.remote_desktop.limits.width = width,
                    ),
                    Row::number(
                        "Height",
                        None,
                        Some("px"),
                        |settings| settings.remote_desktop.limits.height,
                        |settings, height| settings.remote_desktop.limits.height = height,
                    ),
                ],
            ),
            Section::new(
                Some("Video codec"),
                None,
                vec![Row::choice::<Codec>(
                    "Codec",
                    Some(
                        "Automatic picks one both computers support. Another choice connects only to computers that can send it.",
                    ),
                    ChoiceStyle::List,
                    |settings| settings.remote_desktop.codec,
                    |settings, codec| settings.remote_desktop.codec = codec,
                )],
            ),
        ],
    }
}

fn keyboard() -> Page {
    Page {
        description: "How your keyboard and mouse work on the computers you control.",
        sections: vec![
            Section::new(
                Some("Keyboard"),
                None,
                vec![
                    Row::choice::<Typing>(
                        "Typing",
                        None,
                        ChoiceStyle::Radios,
                        |settings| settings.input.typing,
                        |settings, typing| settings.input.typing = typing,
                    ),
                    Row::choice::<SwapModifiers>(
                        "Swap Control and Command",
                        Some("A remote desktop’s menu changes it for one computer."),
                        ChoiceStyle::List,
                        |settings| settings.input.swap_modifiers,
                        |settings, swap| settings.input.swap_modifiers = swap,
                    ),
                ],
            ),
            Section::new(
                Some("Mouse"),
                None,
                vec![
                    Row::other("Pointer speed", None, RowKind::PointerSpeed),
                    Row::switch(
                        "Reverse scrolling",
                        None,
                        |settings| settings.input.reverse_scrolling,
                        |settings, on| settings.input.reverse_scrolling = on,
                    ),
                    Row::switch(
                        "Swap left and right buttons",
                        None,
                        |settings| settings.input.swap_mouse_buttons,
                        |settings, on| settings.input.swap_mouse_buttons = on,
                    ),
                ],
            ),
        ],
    }
}

fn recording() -> Page {
    Page {
        description: "Where recordings of remote desktop sessions go, and how large they grow.",
        sections: vec![
            Section::new(
                None,
                None,
                vec![Row::other("Folder", None, RowKind::RecordingFolder)],
            ),
            Section::new(
                Some("Files"),
                Some("A recording is split into files when one reaches either limit."),
                vec![
                    Row::number(
                        "File size",
                        None,
                        Some("GiB"),
                        |settings| settings.recording.file_size,
                        |settings, size| settings.recording.file_size = size,
                    ),
                    Row::number(
                        "File length",
                        None,
                        Some("min"),
                        |settings| settings.recording.file_minutes,
                        |settings, minutes| settings.recording.file_minutes = minutes,
                    ),
                ],
            ),
            Section::new(
                Some("Cleanup"),
                Some(
                    "The oldest files of a recording are deleted past either limit. Nothing else in the folder is touched.",
                ),
                vec![
                    Row::number(
                        "Files per recording",
                        None,
                        None,
                        |settings| settings.recording.files_per_recording,
                        |settings, files| settings.recording.files_per_recording = files,
                    ),
                    Row::number(
                        "Size per recording",
                        None,
                        Some("GiB"),
                        |settings| settings.recording.size_per_recording,
                        |settings, size| settings.recording.size_per_recording = size,
                    ),
                ],
            ),
        ],
    }
}

fn power() -> Page {
    let scope = |title, incoming: bool| {
        let policy = move |kept: &Kept| {
            let power = &kept.power;
            if incoming {
                (
                    power.incoming_system,
                    power.incoming_display,
                    power.incoming_idle_secs,
                )
            } else {
                (
                    power.outgoing_system,
                    power.outgoing_display,
                    power.outgoing_idle_secs,
                )
            }
        };
        Section::new(
            Some(title),
            None,
            vec![
                Row::kept_switch(
                    "Keep this computer awake",
                    None,
                    move |kept| policy(kept).0,
                    move |kept, on| *scope_mut(&mut kept.power, incoming).0 = on,
                ),
                Row::kept_switch(
                    "Keep the display on",
                    None,
                    move |kept| policy(kept).1,
                    move |kept, on| *scope_mut(&mut kept.power, incoming).1 = on,
                ),
                Row::kept_number(
                    "End idle sessions after",
                    Some("0 never ends them."),
                    Some("min"),
                    move |kept| IdleMinutes::from_secs(policy(kept).2),
                    move |kept, minutes: IdleMinutes| {
                        *scope_mut(&mut kept.power, incoming).2 = minutes.secs();
                        Ok(())
                    },
                ),
            ],
        )
    };
    Page {
        description: "Keep computers awake during remote sessions.",
        sections: vec![
            scope("While sharing this computer", true),
            scope("While controlling another computer", false),
            Section::new(
                Some("When remote control ends"),
                None,
                vec![Row::kept_switch(
                    "Lock this computer",
                    Some("Only after the other computer used control, not after viewing."),
                    |kept| kept.power.lock_after_control,
                    |kept, on| kept.power.lock_after_control = on,
                )],
            ),
        ],
    }
}

/// The awake, display and idle settings of one direction: sharing this computer when
/// `incoming`, else controlling another.
fn scope_mut(power: &mut PowerPolicy, incoming: bool) -> (&mut bool, &mut bool, &mut u32) {
    if incoming {
        (
            &mut power.incoming_system,
            &mut power.incoming_display,
            &mut power.incoming_idle_secs,
        )
    } else {
        (
            &mut power.outgoing_system,
            &mut power.outgoing_display,
            &mut power.outgoing_idle_secs,
        )
    }
}

/// How many terminals may be open, as typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sessions(Bounded<1, { MAX_TERMINAL_SESSIONS as u32 }>);

impl Sessions {
    /// The engine's count, shown as it is even when out of range.
    fn new(count: u16) -> Self {
        Self(
            Bounded::try_from(u32::from(count))
                .unwrap_or(Bounded::try_from(1).expect("1 is in range")),
        )
    }

    fn count(self) -> u16 {
        u16::try_from(self.0.get()).unwrap_or(u16::MAX)
    }
}

impl Display for Sessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Typed for Sessions {
    fn parse(text: &str) -> Result<Self, String> {
        Typed::parse(text).map(Self)
    }
}

/// How long an idle session lasts before it ends, in whole minutes; 0 never ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IdleMinutes(Bounded<0, 1440>);

impl IdleMinutes {
    fn from_secs(secs: u32) -> Self {
        Self(Bounded::try_from((secs / 60).min(1440)).expect("clamped to the range"))
    }

    fn secs(self) -> u32 {
        self.0.get() * 60
    }
}

impl Display for IdleMinutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Typed for IdleMinutes {
    fn parse(text: &str) -> Result<Self, String> {
        Typed::parse(text).map(Self)
    }
}

/// The name typed for this computer: `None` when empty, to use the system's.
fn computer_name(text: &str) -> Result<Option<String>, String> {
    let name = text.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.len() > COMPUTER_NAME_BYTES {
        return Err("Use a shorter name.".to_owned());
    }
    if name.chars().any(char::is_control) {
        return Err("Use letters, numbers, spaces and punctuation.".to_owned());
    }
    Ok(Some(name.to_owned()))
}

/// The longest name the engine keeps for this computer, in bytes.
const COMPUTER_NAME_BYTES: usize = 128;

/// The relay typed to add to `relays`, or why it is refused.
pub fn relay_to_add(text: &str, relays: &[Relay]) -> Result<Relay, String> {
    let url = text.trim();
    if relays.len() >= RELAYS {
        return Err("Remove a relay first: up to eight can be listed.".to_owned());
    }
    if relays.iter().any(|relay| relay.url == url) {
        return Err("This relay is already listed.".to_owned());
    }
    CustomRelay::new(url)
        .map_err(|_| "Enter an HTTPS address, or HTTP for a loopback address.".to_owned())?;
    Ok(Relay {
        url: url.to_owned(),
        authenticated: false,
    })
}

/// The most relays the engine keeps.
const RELAYS: usize = 8;
