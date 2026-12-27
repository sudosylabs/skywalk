// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The tray icon (the menu bar icon on macOS): whether paired computers can reach this one,
//! who is using it, and the way back to Skywalk when it has no window.
//!
//! The artwork says the state ([`State`]) and the menu says it in words, then offers to
//! disconnect each computer, to stop or resume accepting connections, to open the window and
//! to quit. What the menu lists is decided here ([`menu`]). macOS shows it with its own
//! `NSStatusItem`; Windows' notification area and Linux's StatusNotifierItem show it through
//! `tray-icon` ([`reachable`] says whether the desktop has somewhere to put it).

#[cfg_attr(target_os = "macos", path = "tray/macos.rs")]
#[cfg_attr(not(target_os = "macos"), path = "tray/notification_area.rs")]
mod backend;

use std::sync::OnceLock;

use futures::{StreamExt as _, channel::mpsc};
use gpui_kit::{App, AppContext as _, Context, Entity, Global, SharedString, Subscription, Task};

use crate::{engine::Engine, language::Messages, settings::Settings};

/// What the icon shows at a glance. Someone connected outranks everything; anything that
/// stops paired computers reaching this one shows as paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Active,
    Paused,
}

/// What choosing a menu item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Disconnect(u64),
    SetAccepting(bool),
    Open,
    Quit,
}

/// One row of the menu; a row without a command only says something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Separator,
    Row {
        label: SharedString,
        command: Option<Command>,
    },
}

/// What the menu is drawn from.
#[derive(Clone, Debug, Default)]
struct Status {
    opening: bool,
    failed: bool,
    /// Whether the settings ask to accept connections, and whether the engine does.
    wanted: bool,
    hosting: bool,
    /// The connections to this computer, each with the name of who made it.
    users: Vec<(u64, SharedString)>,
}

impl Status {
    fn state(&self) -> State {
        if !self.users.is_empty() {
            State::Active
        } else if !self.opening && !self.failed && self.wanted && self.hosting {
            State::Idle
        } else {
            State::Paused
        }
    }

    fn line(&self, words: &Messages) -> String {
        if self.opening {
            words.home_starting().to_string()
        } else if self.failed {
            words.home_unavailable().to_string()
        } else if !self.users.is_empty() {
            words.tray_connected(self.users.len()).to_string()
        } else {
            match (self.hosting, self.wanted) {
                (true, true) => words.tray_ready().to_string(),
                (false, true) => words.home_starting_to_accept_connections().to_string(),
                (true, false) => words.home_stopping().to_string(),
                (false, false) => words.home_not_accepting_connections().to_string(),
            }
        }
    }
}

/// `text` without the direction marks Fluent puts around each value it fills in. The text
/// drawn in the window hides them, but a Windows menu shows each one as a box.
fn plain(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

/// The menu for `status`.
fn menu(status: &Status, words: &Messages) -> Vec<Entry> {
    let row = |label: String, command| Entry::Row {
        label: plain(&label).into(),
        command,
    };
    let mut entries = vec![row(status.line(words), None)];
    if !status.users.is_empty() {
        entries.push(Entry::Separator);
        entries.extend(status.users.iter().map(|(connection, name)| {
            row(
                words.host_disconnect_peer(name.as_ref()).to_string(),
                Some(Command::Disconnect(*connection)),
            )
        }));
    }
    if !status.opening && !status.failed {
        let label = if status.wanted {
            words.tray_stop_accepting()
        } else {
            words.tray_accept()
        };
        entries.push(Entry::Separator);
        entries.push(row(
            label.to_string(),
            Some(Command::SetAccepting(!status.wanted)),
        ));
    }
    let name = env!("SKYWALK_APP_NAME");
    entries.extend([
        Entry::Separator,
        row(words.tray_open(name).to_string(), Some(Command::Open)),
        row(
            words.menu_quit_skywalk(name).to_string(),
            Some(Command::Quit),
        ),
    ]);
    entries
}

/// Whether this desktop shows tray icons, so that Skywalk can be reached without a window.
/// macOS and Windows always do; on Linux it takes a StatusNotifier host, which GNOME has only
/// with an extension. Asked once.
pub fn reachable() -> bool {
    static REACHABLE: OnceLock<bool> = OnceLock::new();
    *REACHABLE.get_or_init(backend::reachable)
}

/// Opens the window, or brings the open one forward.
pub fn open(cx: &mut App) {
    crate::app::reopen(cx);
    cx.activate(true);
    // A window already open may be minimised or behind another.
    if let Some(window) = cx.windows().first() {
        window
            .update(cx, |_, window, _| window.activate_window())
            .ok();
    }
}

/// Keeps the tray icon in step with the engine and the settings.
pub struct Tray {
    icon: backend::StatusItem,
    shown: (State, Vec<Entry>),
    _commands: Task<()>,
    _subscriptions: [Subscription; 2],
    /// Windows' taskbar changes theme without telling a program that has no window.
    #[cfg(windows)]
    _theme: Task<()>,
}

/// Keeps the one [`Tray`] for the application's life.
struct GlobalTray {
    _tray: Entity<Tray>,
}

impl Global for GlobalTray {}

impl Tray {
    /// Adds the icon, where the desktop has a place for one. The [`Engine`] and [`Settings`]
    /// globals must be set.
    pub fn start(cx: &mut App) {
        if !reachable() {
            return;
        }
        let (send, mut chosen) = mpsc::unbounded();
        let Some(icon) = backend::StatusItem::new(send) else {
            tracing::warn!(target: "skywalk::workbench", "the tray icon could not be added");
            return;
        };
        let tray = cx.new(|cx| {
            let commands = cx.spawn(async move |_, cx| {
                while let Some(command) = chosen.next().await {
                    cx.update(|cx| run(command, cx));
                }
            });
            let mut tray = Tray {
                icon,
                shown: (State::Paused, Vec::new()),
                #[cfg(windows)]
                _theme: cx.spawn(async move |tray, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(5))
                            .await;
                        let redrawn =
                            tray.update(cx, |tray: &mut Tray, _| tray.icon.follow_theme());
                        if redrawn.is_err() {
                            break;
                        }
                    }
                }),
                _commands: commands,
                _subscriptions: [
                    cx.observe(&Engine::global(cx), |tray: &mut Tray, _, cx| tray.show(cx)),
                    cx.observe(&Settings::global(cx), |tray: &mut Tray, _, cx| {
                        tray.show(cx)
                    }),
                ],
            };
            tray.show(cx);
            tray
        });
        cx.set_global(GlobalTray { _tray: tray });
    }

    /// Redraws the icon and menu if what they say has changed.
    fn show(&mut self, cx: &mut Context<Self>) {
        let engine = Engine::global(cx).read(cx);
        let mut users: Vec<_> = engine
            .activity
            .peers
            .iter()
            .map(|(connection, peer)| (*connection, engine.name_of(peer, cx)))
            .collect();
        users.sort_by_key(|(connection, _)| *connection);
        let status = Status {
            opening: engine.is_opening(),
            failed: engine.has_failed() || engine.hosting_failed(),
            wanted: Settings::global(cx).read(cx).wants_hosting(),
            hosting: engine.is_hosting(),
            users,
        };
        let words = crate::language::messages(cx);
        let shown = (status.state(), menu(&status, words));
        if shown != self.shown {
            let tip = plain(&format!(
                "{} – {}",
                env!("SKYWALK_APP_NAME"),
                status.line(words)
            ));
            self.icon.show(shown.0, &tip, &shown.1);
            self.shown = shown;
        }
    }
}

fn run(command: Command, cx: &mut App) {
    match command {
        Command::Disconnect(connection) => Engine::global(cx).update(cx, |engine, cx| {
            engine.host_action(cx, move |core| core.stop_hosted_peer(connection).is_ok())
        }),
        Command::SetAccepting(accept) => {
            Settings::global(cx).update(cx, |settings, cx| settings.set_hosting(accept, cx))
        }
        Command::Open => open(cx),
        Command::Quit => cx.quit(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[Entry]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Separator => "-",
                Entry::Row { label, .. } => label.as_ref(),
            })
            .collect()
    }

    fn ready() -> Status {
        Status {
            wanted: true,
            hosting: true,
            ..Status::default()
        }
    }

    #[test]
    fn a_connected_computer_can_be_disconnected_from_the_menu() {
        let words = crate::language::system_language();
        let status = Status {
            users: vec![(7, "Studio".into())],
            ..ready()
        };
        assert_eq!(status.state(), State::Active);
        let entries = menu(&status, &words);
        assert!(entries.iter().any(|entry| matches!(
            entry,
            Entry::Row { command: Some(Command::Disconnect(7)), label } if label.contains("Studio")
        )));
    }

    #[test]
    fn no_label_carries_the_marks_a_native_menu_draws_as_boxes() {
        let words = crate::language::system_language();
        let status = Status {
            users: vec![(7, "Studio".into())],
            ..ready()
        };
        let entries = menu(&status, &words);
        assert!(
            labels(&entries)
                .iter()
                .all(|label| !label.contains(['\u{2068}', '\u{2069}'])),
            "{:?}",
            labels(&entries)
        );
    }

    #[test]
    fn the_icon_is_paused_whenever_nobody_can_connect() {
        assert_eq!(ready().state(), State::Idle);
        for status in [
            Status {
                wanted: false,
                ..ready()
            },
            Status {
                hosting: false,
                ..ready()
            },
            Status {
                failed: true,
                ..ready()
            },
            Status {
                opening: true,
                ..ready()
            },
        ] {
            assert_eq!(status.state(), State::Paused, "{status:?}");
        }
    }

    #[test]
    fn a_failed_engine_still_offers_the_window_and_quitting() {
        let words = crate::language::system_language();
        let failed = Status {
            failed: true,
            ..ready()
        };
        let entries = menu(&failed, &words);
        let commands: Vec<_> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Row { command, .. } => *command,
                Entry::Separator => None,
            })
            .collect();
        assert_eq!(
            commands,
            [Command::Open, Command::Quit],
            "{:?}",
            labels(&entries)
        );
    }
}
