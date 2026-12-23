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
//! [`crate::engine::Kept`]), and what the system lets Skywalk do is its own
//! ([`crate::permissions`]). A change to them is shown at once and written by the engine; a
//! refusal shows under its section, as a settings refusal does.

mod media;
mod page;

use std::{fmt::Display, rc::Rc};

use gpui_kit::{App, Window};
use skywalk_app::OsPermission;
use skywalk_app::domain::{
    CustomRelay, SharingPolicy, SharingPolicyUpdate, SystemPolicy, SystemSupport,
    power::PowerPolicy, terminal::MAX_TERMINAL_SESSIONS,
};

pub use self::{
    media::MediaKind,
    page::{DismissRelaySheet, RELAY_SHEET_KEY_CONTEXT, SettingsPage},
};
use super::pages::PageId;
use crate::{
    engine::{Kept, Relay, RelayToken, Secret},
    language::{Label, Messages},
    platform::Platform,
    settings::{
        UserSettings,
        model::{
            Bandwidth, Bounded, Choice, Codec, Gibibytes, LogLevel, OutOfRange, PictureSize,
            SwapModifiers, Theme, Typing,
        },
    },
};

pub struct Page {
    /// What the whole page needs said first, such as whose computer it acts on; `None` when its
    /// title says it.
    pub description: Option<Label>,
    pub sections: Vec<Section>,
}

pub struct Section {
    pub title: Option<Label>,
    pub description: Option<Label>,
    pub rows: Vec<Row>,
}

type Get<T> = Rc<dyn Fn(&UserSettings) -> T>;
type Set<T> = Rc<dyn Fn(&mut UserSettings, T)>;
type Change = Box<dyn FnOnce(&mut UserSettings)>;
/// Parses a field before its update is queued against the latest committed settings.
type Parse = Rc<dyn Fn(&str) -> Result<Change, InputError>>;
type KeptGet<T> = Rc<dyn Fn(&Kept) -> T>;
type KeptSet<T> = Rc<dyn Fn(&mut Kept, T)>;
/// Reads what was typed into what the engine keeps, or says why it is refused.
type KeptParse = Rc<dyn Fn(&mut Kept, &str) -> Result<(), InputError>>;

pub struct Row {
    pub title: Label,
    pub help: Option<Label>,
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
        options: Vec<(Label, Option<Label>)>,
        get: Get<usize>,
        set: Set<usize>,
    },
    Number {
        unit: Option<Unit>,
        get: Get<String>,
        parse: Parse,
    },
    RecordingFolder,
    /// A setting someone else keeps, or this app cannot change yet; the help says why.
    Unavailable,
    /// A camera or sound source among those the engine lists; the choice is a setting the
    /// engine is asked for.
    Media(MediaKind),
    /// Whether Skywalk starts when the person signs in, as the system keeps it.
    SignIn,
    Hosting,
    /// Something paired computers may use here, as the engine keeps it.
    Sharing {
        get: fn(&SharingPolicy) -> bool,
        set: fn(bool) -> SharingPolicyUpdate,
        supported: fn(&crate::engine::Engine) -> bool,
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
        field: FieldKind,
        get: KeptGet<String>,
        /// Reads what was typed; refuses it with a message.
        set: KeptParse,
    },
    /// The shell paired computers get, among those this computer has. The choice is a
    /// setting the engine is asked for.
    Shell,
    /// Whether computers meet through Iroh's public relays or the person's own, as the engine
    /// keeps the relays.
    RelayMode,
    /// The person's own relays, with what adds and removes one; not shown while the public
    /// relays are used.
    Relays,
    /// How each computer connected now is reached.
    Routes,
    /// A button that does something now, such as exporting diagnostics.
    Command {
        label: Label,
        run: fn(&mut Window, &mut App),
    },
}

/// The unit written inside a numeric settings field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    KilobitsPerSecond,
    FramesPerSecond,
    Pixels,
    Gibibytes,
    Minutes,
}

impl Unit {
    pub fn label(self, words: &Messages) -> String {
        match self {
            Self::KilobitsPerSecond => words.settings_unit_kbit(),
            Self::FramesPerSecond => words.settings_unit_fps(),
            Self::Pixels => words.settings_unit_pixels(),
            Self::Gibibytes => words.settings_unit_gib(),
            Self::Minutes => words.settings_unit_minutes(),
        }
    }
}

/// What a settings field shows beside its editable text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// A number, in `unit` when it has one.
    Number(Option<Unit>),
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
                | Self::Media(_)
                | Self::RelayMode
                | Self::Relays
                | Self::Routes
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
    /// A list that opens below its button; the chosen option's line shows under the row's title.
    List,
}

/// A field refused the proposed value before a settings write.
#[derive(Debug)]
pub enum InputError {
    Range(OutOfRange),
    TerminalLimit(u16),
    WholeNumber,
    Number,
    ShorterName,
    NameCharacters,
    RelayLimit,
    RelayExists,
    RelayAddress,
    RelayToken,
}

impl InputError {
    fn message(self, words: &Messages) -> String {
        match self {
            Self::Range(range) => range.message(words),
            Self::TerminalLimit(count) => words.settings_error_terminal_limit(count.to_string()),
            Self::WholeNumber => words.settings_error_whole_number(),
            Self::Number => words.settings_error_number(),
            Self::ShorterName => words.settings_error_shorter_name(),
            Self::NameCharacters => words.settings_error_name_characters(),
            Self::RelayLimit => words.settings_error_relay_limit(),
            Self::RelayExists => words.settings_error_relay_exists(),
            Self::RelayAddress => words.settings_error_relay_address(),
            Self::RelayToken => words.settings_error_relay_token(),
        }
    }
}

/// A value typed into a field.
pub trait Typed: Sized + Display {
    fn parse(text: &str) -> Result<Self, InputError>;
}

impl<const MIN: u32, const MAX: u32> Typed for Bounded<MIN, MAX> {
    fn parse(text: &str) -> Result<Self, InputError> {
        let number: u32 = text.trim().parse().map_err(|_| InputError::WholeNumber)?;
        Self::try_from(number).map_err(InputError::Range)
    }
}

impl Typed for Gibibytes {
    fn parse(text: &str) -> Result<Self, InputError> {
        let number: f64 = text.trim().parse().map_err(|_| InputError::Number)?;
        Self::try_from(number).map_err(InputError::Range)
    }
}

impl Row {
    fn switch(
        title: Label,
        help: Option<Label>,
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
        title: Label,
        help: Option<Label>,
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
        title: Label,
        help: Option<Label>,
        unit: Option<Unit>,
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
                parse: Rc::new(move |text| {
                    let value = T::parse(text)?;
                    Ok(Box::new(move |settings| set(settings, value)))
                }),
            },
        }
    }

    fn unavailable(title: Label, help: Option<Label>) -> Self {
        Self {
            title,
            help,
            enabled: None,
            kind: RowKind::Unavailable,
        }
    }

    fn kept_switch(
        title: Label,
        help: Option<Label>,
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
        title: Label,
        help: Option<Label>,
        unit: Option<Unit>,
        get: impl Fn(&Kept) -> T + 'static,
        set: impl Fn(&mut Kept, T) -> Result<(), InputError> + 'static,
    ) -> Self {
        Self::other(
            title,
            help,
            RowKind::KeptField {
                field: FieldKind::Number(unit),
                get: Rc::new(move |kept| get(kept).to_string()),
                set: Rc::new(move |kept, text| set(kept, T::parse(text)?)),
            },
        )
    }

    fn other(title: Label, help: Option<Label>, kind: RowKind) -> Self {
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
    fn new(title: Option<Label>, description: Option<Label>, rows: Vec<Row>) -> Self {
        Self {
            title,
            description,
            rows,
        }
    }
}

/// The settings page `id` shows, if it is one.
pub fn page(id: PageId) -> Option<Page> {
    Some(match id {
        PageId::Devices => return None,
        PageId::General => general(),
        PageId::Connection => Page {
            description: None,
            sections: vec![
                Section::new(
                    Some(Messages::settings_relays),
                    Some(Messages::settings_relays_help),
                    vec![
                        Row::other(Messages::settings_connect_through, None, RowKind::RelayMode),
                        Row::other(Messages::settings_relay_list, None, RowKind::Relays),
                    ],
                ),
                Section::new(
                    Some(Messages::settings_connected_now),
                    Some(Messages::settings_connected_now_help),
                    vec![Row::other(
                        Messages::settings_connected_now,
                        None,
                        RowKind::Routes,
                    )],
                ),
            ],
        },
        PageId::Access => access(),
        PageId::RemoteDesktop => remote_desktop(),
        PageId::Keyboard => keyboard(),
        PageId::Terminal => Page {
            description: Some(Messages::settings_terminal_page_help),
            sections: vec![
                Section::new(
                    None,
                    None,
                    vec![Row::other(
                        Messages::settings_shell,
                        Some(Messages::settings_shell_help),
                        RowKind::Shell,
                    )],
                ),
                Section::new(
                    Some(Messages::settings_limits),
                    Some(Messages::settings_terminal_limits_help),
                    vec![
                        Row::kept_number(
                            Messages::settings_terminals_at_once,
                            Some(Messages::settings_terminals_at_once_help),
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
                            Messages::settings_per_computer,
                            None,
                            None,
                            |kept| Sessions::new(kept.terminal.max_sessions_per_peer),
                            |kept, per_computer: Sessions| {
                                if per_computer.count() > kept.terminal.max_sessions {
                                    return Err(InputError::TerminalLimit(
                                        kept.terminal.max_sessions,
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
            description: Some(Messages::settings_audio_page_help),
            sections: vec![Section::new(
                None,
                None,
                vec![
                    Row::other(
                        Messages::settings_camera,
                        Some(Messages::settings_camera_help),
                        RowKind::Media(MediaKind::Camera),
                    ),
                    Row::other(
                        Messages::settings_microphone,
                        None,
                        RowKind::Media(MediaKind::Microphone),
                    ),
                    Row::other(
                        Messages::settings_system_audio,
                        Some(Messages::settings_system_audio_help),
                        RowKind::Media(MediaKind::SystemAudio),
                    ),
                ],
            )],
        },
        PageId::Recording => recording(),
        PageId::Power => power(),
    })
}

fn general() -> Page {
    let keep_running = if crate::tray::reachable() {
        Row::switch(
            Messages::settings_keep_running_when_the_window_is_closed,
            Some(match Platform::CURRENT {
                Platform::MacOs => Messages::settings_background_macos_help,
                Platform::Windows | Platform::Linux => Messages::settings_background_tray_help,
            }),
            |settings| settings.general.run_in_background,
            |settings, on| settings.general.run_in_background = on,
        )
    } else {
        Row::unavailable(
            Messages::settings_keep_running_when_the_window_is_closed,
            Some(Messages::settings_background_unavailable_help),
        )
    };
    Page {
        description: None,
        sections: vec![
            Section::new(
                None,
                None,
                vec![Row::other(
                    Messages::settings_computer_name,
                    Some(Messages::settings_computer_name_help),
                    RowKind::KeptField {
                        field: FieldKind::ComputerName,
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
                    Row::other(
                        Messages::settings_accept_connections_from_paired_computers,
                        Some(Messages::settings_accept_connections_help),
                        RowKind::Hosting,
                    ),
                    Row::other(
                        Messages::settings_start_when_you_sign_in,
                        None,
                        RowKind::SignIn,
                    ),
                    keep_running,
                ],
            ),
            Section::new(
                Some(Messages::settings_appearance),
                None,
                vec![Row::choice::<Theme>(
                    Messages::settings_theme,
                    None,
                    ChoiceStyle::Segmented,
                    |settings| settings.appearance.theme,
                    |settings, theme| settings.appearance.theme = theme,
                )],
            ),
            Section::new(
                Some(Messages::settings_diagnostics),
                None,
                vec![
                    Row::choice::<LogLevel>(
                        Messages::settings_engine_log,
                        Some(Messages::settings_engine_log_help),
                        ChoiceStyle::List,
                        |settings| settings.diagnostics.engine_log,
                        |settings, level| settings.diagnostics.engine_log = level,
                    ),
                    Row::choice::<LogLevel>(
                        Messages::settings_application_log,
                        Some(Messages::settings_application_log_help),
                        ChoiceStyle::List,
                        |settings| settings.diagnostics.application_log,
                        |settings, level| settings.diagnostics.application_log = level,
                    ),
                    Row::other(
                        Messages::settings_diagnostics_report,
                        Some(Messages::settings_diagnostics_report_help),
                        RowKind::Command {
                            label: Messages::settings_export,
                            run: crate::diagnostics::export,
                        },
                    ),
                    Row::other(
                        Messages::settings_logs,
                        None,
                        RowKind::Command {
                            label: Messages::settings_open_folder,
                            run: crate::diagnostics::open_logs_folder,
                        },
                    ),
                ],
            ),
        ],
    }
}

fn access() -> Page {
    let sharing = |title, help, get, set| {
        Row::other(
            title,
            help,
            RowKind::Sharing {
                get,
                set,
                supported: |_| true,
            },
        )
    };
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
        Some(Messages::settings_sharing_with_paired_computers),
        Some(Messages::settings_sharing_help),
        vec![
            sharing(
                Messages::settings_screen_viewing_and_remote_control,
                None,
                |policy: &SharingPolicy| policy.view && policy.control,
                |on| SharingPolicyUpdate {
                    view: Some(on),
                    control: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                Messages::settings_files,
                None,
                |policy| policy.files,
                |on| SharingPolicyUpdate {
                    files: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                Messages::settings_terminal,
                None,
                |policy| policy.terminal,
                |on| SharingPolicyUpdate {
                    terminal: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                Messages::settings_camera,
                None,
                |policy| policy.camera,
                |on| SharingPolicyUpdate {
                    camera: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            Row::unavailable(
                Messages::settings_microphone,
                Some(Messages::settings_microphone_unavailable_help),
            ),
            sharing(
                Messages::settings_system_audio,
                Some(Messages::settings_audio_sharing_help),
                |policy| policy.system_audio,
                |on| SharingPolicyUpdate {
                    system_audio: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            Row::other(
                Messages::settings_clipboard,
                Some(Messages::settings_clipboard_help),
                RowKind::Sharing {
                    get: |policy| policy.clipboard,
                    set: |on| SharingPolicyUpdate {
                        clipboard: Some(on),
                        ..SharingPolicyUpdate::default()
                    },
                    supported: |engine| engine.activity.native_clipboard,
                },
            ),
            sharing(
                Messages::settings_allow_recording_of_shared_screens_and_cameras,
                None,
                |policy| policy.recording,
                |on| SharingPolicyUpdate {
                    recording: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                Messages::settings_system_actions,
                Some(Messages::settings_system_actions_help),
                |policy| policy.system_actions,
                |on| SharingPolicyUpdate {
                    system_actions: Some(on),
                    ..SharingPolicyUpdate::default()
                },
            ),
            sharing(
                Messages::settings_allow_access_without_asking,
                Some(Messages::settings_unattended_help),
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
            Some(Messages::settings_permissions_on_this_computer),
            Some(Messages::settings_permissions_help),
            permissions,
        ));
    }
    sections.push(Section::new(
        Some(Messages::settings_remote_actions),
        Some(Messages::settings_remote_actions_help),
        vec![
            action(
                Messages::settings_lock_this_computer,
                None,
                |policy: &SystemPolicy| policy.allow_lock,
                |policy: &mut SystemPolicy, on| policy.allow_lock = on,
                |support: &SystemSupport| support.lock,
            ),
            action(
                Messages::settings_restart,
                None,
                |policy| policy.allow_restart,
                |policy, on| policy.allow_restart = on,
                |support| support.restart,
            ),
            action(
                Messages::settings_shut_down,
                None,
                |policy| policy.allow_shutdown,
                |policy, on| policy.allow_shutdown = on,
                |support| support.shutdown,
            ),
            action(
                Messages::settings_privacy_mode,
                Some(Messages::settings_privacy_mode_help),
                |policy| policy.allow_privacy,
                |policy, on| policy.allow_privacy = on,
                |support| support.privacy,
            ),
        ],
    ));
    Page {
        description: None,
        sections,
    }
}

/// A permission's title and what it lets paired computers do, as the system's settings name it.
fn permission_row(permission: OsPermission) -> (Label, Label) {
    match permission {
        OsPermission::ScreenRecording => (
            Messages::settings_screen_recording,
            Messages::settings_screen_recording_help,
        ),
        OsPermission::Accessibility => (
            Messages::settings_accessibility,
            Messages::settings_accessibility_help,
        ),
        OsPermission::Camera => (
            Messages::settings_camera,
            Messages::settings_camera_permission_help,
        ),
        OsPermission::Microphone => (
            Messages::settings_microphone,
            Messages::settings_microphone_permission_help,
        ),
    }
}

fn remote_desktop() -> Page {
    Page {
        description: Some(Messages::settings_desktop_page_help),
        sections: vec![
            Section::new(
                Some(Messages::settings_picture),
                None,
                vec![Row::choice::<PictureSize>(
                    Messages::settings_picture_size,
                    None,
                    ChoiceStyle::List,
                    |settings| settings.remote_desktop.picture_size,
                    |settings, size| settings.remote_desktop.picture_size = size,
                )],
            ),
            Section::new(
                Some(Messages::settings_stream_limits),
                Some(Messages::settings_stream_limits_help),
                vec![
                    Row::choice::<Bandwidth>(
                        Messages::settings_bandwidth,
                        None,
                        ChoiceStyle::List,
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
                        Messages::settings_most_bandwidth,
                        None,
                        Some(Unit::KilobitsPerSecond),
                        |settings| settings.remote_desktop.limits.bandwidth_kbps,
                        |settings, kbps| settings.remote_desktop.limits.bandwidth_kbps = kbps,
                    )
                    .enabled_when(|settings| {
                        settings.remote_desktop.limits.bandwidth() == Bandwidth::Maximum
                    }),
                    Row::number(
                        Messages::settings_frame_rate,
                        None,
                        Some(Unit::FramesPerSecond),
                        |settings| settings.remote_desktop.limits.frame_rate,
                        |settings, rate| settings.remote_desktop.limits.frame_rate = rate,
                    ),
                    Row::number(
                        Messages::settings_width,
                        None,
                        Some(Unit::Pixels),
                        |settings| settings.remote_desktop.limits.width,
                        |settings, width| settings.remote_desktop.limits.width = width,
                    ),
                    Row::number(
                        Messages::settings_height,
                        None,
                        Some(Unit::Pixels),
                        |settings| settings.remote_desktop.limits.height,
                        |settings, height| settings.remote_desktop.limits.height = height,
                    ),
                ],
            ),
            Section::new(
                Some(Messages::settings_video_codec),
                None,
                vec![Row::choice::<Codec>(
                    Messages::settings_codec,
                    Some(Messages::settings_codec_help),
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
        description: Some(Messages::settings_keyboard_page_help),
        sections: vec![
            Section::new(
                Some(Messages::settings_keyboard),
                None,
                vec![
                    Row::choice::<Typing>(
                        Messages::settings_typing,
                        None,
                        ChoiceStyle::List,
                        |settings| settings.input.typing,
                        |settings, typing| settings.input.typing = typing,
                    ),
                    Row::choice::<SwapModifiers>(
                        Messages::settings_swap_control_and_command,
                        Some(Messages::settings_swap_modifiers_help),
                        ChoiceStyle::List,
                        |settings| settings.input.swap_modifiers,
                        |settings, swap| settings.input.swap_modifiers = swap,
                    ),
                ],
            ),
            Section::new(
                Some(Messages::settings_mouse),
                None,
                vec![
                    Row::switch(
                        Messages::settings_reverse_scrolling,
                        None,
                        |settings| settings.input.reverse_scrolling,
                        |settings, on| settings.input.reverse_scrolling = on,
                    ),
                    Row::switch(
                        Messages::settings_swap_left_and_right_buttons,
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
        description: None,
        sections: vec![
            Section::new(
                None,
                None,
                vec![Row::other(
                    Messages::settings_folder,
                    None,
                    RowKind::RecordingFolder,
                )],
            ),
            Section::new(
                Some(Messages::settings_files),
                Some(Messages::settings_recording_files_help),
                vec![
                    Row::number(
                        Messages::settings_file_size,
                        None,
                        Some(Unit::Gibibytes),
                        |settings| settings.recording.file_size,
                        |settings, size| settings.recording.file_size = size,
                    ),
                    Row::number(
                        Messages::settings_file_length,
                        None,
                        Some(Unit::Minutes),
                        |settings| settings.recording.file_minutes,
                        |settings, minutes| settings.recording.file_minutes = minutes,
                    ),
                ],
            ),
            Section::new(
                Some(Messages::settings_cleanup),
                Some(Messages::settings_recording_cleanup_help),
                vec![
                    Row::number(
                        Messages::settings_files_per_recording,
                        None,
                        None,
                        |settings| settings.recording.files_per_recording,
                        |settings, files| settings.recording.files_per_recording = files,
                    ),
                    Row::number(
                        Messages::settings_size_per_recording,
                        None,
                        Some(Unit::Gibibytes),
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
                    Messages::settings_keep_this_computer_awake,
                    None,
                    move |kept| policy(kept).0,
                    move |kept, on| *scope_mut(&mut kept.power, incoming).0 = on,
                ),
                Row::kept_switch(
                    Messages::settings_keep_the_display_on,
                    None,
                    move |kept| policy(kept).1,
                    move |kept, on| *scope_mut(&mut kept.power, incoming).1 = on,
                ),
                Row::kept_number(
                    Messages::settings_end_idle_sessions_after,
                    Some(Messages::settings_idle_time_help),
                    Some(Unit::Minutes),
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
        description: None,
        sections: vec![
            scope(Messages::settings_while_sharing_this_computer, true),
            scope(Messages::settings_while_controlling_another_computer, false),
            Section::new(
                Some(Messages::settings_when_remote_control_ends),
                None,
                vec![Row::kept_switch(
                    Messages::settings_lock_this_computer,
                    Some(Messages::settings_lock_after_control_help),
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
    fn parse(text: &str) -> Result<Self, InputError> {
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
    fn parse(text: &str) -> Result<Self, InputError> {
        Typed::parse(text).map(Self)
    }
}

/// The name typed for this computer: `None` when empty, to use the system's.
fn computer_name(text: &str) -> Result<Option<String>, InputError> {
    let name = text.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.len() > COMPUTER_NAME_BYTES {
        return Err(InputError::ShorterName);
    }
    if name.chars().any(char::is_control) {
        return Err(InputError::NameCharacters);
    }
    Ok(Some(name.to_owned()))
}

/// The longest name the engine keeps for this computer, in bytes.
const COMPUTER_NAME_BYTES: usize = 128;

/// The relay at the address `text`, reached with `token` when one is typed, to add to `relays`;
/// or why it can't be added.
pub fn relay_to_add(text: &str, token: &str, relays: &[Relay]) -> Result<Relay, InputError> {
    let url = text.trim();
    let token = token.trim();
    if relays.len() >= RELAYS {
        return Err(InputError::RelayLimit);
    }
    if relays.iter().any(|relay| relay.url == url) {
        return Err(InputError::RelayExists);
    }
    let relay = CustomRelay::new(url).map_err(|_| InputError::RelayAddress)?;
    if token.is_empty() {
        return Ok(Relay {
            url: url.to_owned(),
            token: RelayToken::None,
        });
    }
    relay
        .with_auth_token(token)
        .map_err(|_| InputError::RelayToken)?;
    Ok(Relay {
        url: url.to_owned(),
        token: RelayToken::New(Secret::new(token)),
    })
}

/// The most relays the engine keeps.
const RELAYS: usize = 8;
