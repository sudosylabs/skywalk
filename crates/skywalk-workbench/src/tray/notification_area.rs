// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The icon in Windows' notification area and in Linux's StatusNotifierItem hosts. Clicking it
//! opens Skywalk and its secondary button shows the menu; a desktop that sends no click shows
//! the menu instead. Events are only sent down a channel.

use std::sync::Arc;

use futures::channel::mpsc::UnboundedSender;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use super::{Command, Entry, State};

#[cfg(windows)]
pub(super) fn reachable() -> bool {
    true
}

/// Whether the session has a StatusNotifier host to show the icon.
#[cfg(not(windows))]
pub(super) fn reachable() -> bool {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let asked = || -> zbus::Result<bool> {
        let session = zbus::blocking::Connection::session()?;
        let watcher =
            zbus::blocking::Proxy::new(&session, WATCHER, "/StatusNotifierWatcher", WATCHER)?;
        watcher.get_property("IsStatusNotifierHostRegistered")
    };
    asked().unwrap_or(false)
}

/// A menu item's id names its command, so a click on a menu since replaced still means what
/// that item said.
fn id(command: Command) -> String {
    match command {
        Command::Disconnect(connection) => format!("disconnect:{connection}"),
        Command::SetAccepting(true) => "accept".to_owned(),
        Command::SetAccepting(false) => "stop".to_owned(),
        Command::Open => "open".to_owned(),
        Command::Quit => "quit".to_owned(),
    }
}

fn command(id: &str) -> Option<Command> {
    Some(match id {
        "accept" => Command::SetAccepting(true),
        "stop" => Command::SetAccepting(false),
        "open" => Command::Open,
        "quit" => Command::Quit,
        other => Command::Disconnect(other.strip_prefix("disconnect:")?.parse().ok()?),
    })
}

pub(super) struct StatusItem {
    icon: TrayIcon,
    state: State,
    light_panel: bool,
}

impl StatusItem {
    pub(super) fn new(chosen: UnboundedSender<Command>) -> Option<Self> {
        let clicked = chosen.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                clicked.unbounded_send(Command::Open).ok();
            }
        }));
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(command) = command(&event.id.0) {
                chosen.unbounded_send(command).ok();
            }
        })));
        let (state, light_panel) = (State::Paused, light_panel());
        let icon = TrayIconBuilder::new()
            .with_id(env!("SKYWALK_APP_ID"))
            .with_menu_on_left_click(false)
            .with_icon(image(state, light_panel)?)
            .build()
            .inspect_err(|error| {
                tracing::warn!(target: "skywalk::workbench", %error, "the tray refused the icon");
            })
            .ok()?;
        Some(Self {
            icon,
            state,
            light_panel,
        })
    }

    pub(super) fn show(&mut self, state: State, tip: &str, entries: &[Entry]) {
        self.state = state;
        self.redraw();
        let menu = Menu::new();
        for entry in entries {
            let added = match entry {
                Entry::Separator => menu.append(&PredefinedMenuItem::separator()),
                Entry::Row { label, command } => menu.append(&MenuItem::with_id(
                    command.map(id).unwrap_or_else(|| "status".to_owned()),
                    label.as_ref(),
                    command.is_some(),
                    None,
                )),
            };
            if let Err(error) = added {
                tracing::warn!(target: "skywalk::workbench", %error, "a tray menu item was refused");
            }
        }
        self.icon.set_menu(Some(Box::new(menu)));
        if let Err(error) = self.icon.set_tooltip(Some(tip)) {
            tracing::debug!(target: "skywalk::workbench", %error, "the tray tooltip could not be set");
        }
    }

    /// Redraws the icon if the panel it sits on changed theme.
    #[cfg(windows)]
    pub(super) fn follow_theme(&mut self) {
        let light = light_panel();
        if light != self.light_panel {
            self.light_panel = light;
            self.redraw();
        }
    }

    fn redraw(&self) {
        if let Err(error) = self.icon.set_icon(image(self.state, self.light_panel)) {
            tracing::warn!(target: "skywalk::workbench", %error, "the tray icon could not be drawn");
        }
    }
}

/// Whether the panel is light. Windows says its taskbar's theme; Linux panels are usually dark
/// and none says its colour.
fn light_panel() -> bool {
    #[cfg(windows)]
    {
        windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_u32("SystemUsesLightTheme"))
            .is_ok_and(|light| light != 0)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The artwork of `state`, rendered from the product mark in `assets/desktop/skywalk.svg`.
/// `dark` is drawn for a dark panel.
fn image(state: State, light_panel: bool) -> Option<Icon> {
    macro_rules! art {
        ($name:literal) => {
            include_bytes!(concat!("../../../../assets/desktop/tray/", $name, ".png")).as_slice()
        };
    }
    let png = match (state, light_panel) {
        (State::Idle, false) => art!("idle-dark"),
        (State::Idle, true) => art!("idle-light"),
        (State::Active, false) => art!("active-dark"),
        (State::Active, true) => art!("active-light"),
        (State::Paused, false) => art!("paused-dark"),
        (State::Paused, true) => art!("paused-light"),
    };
    let pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let (width, height) = pixels.dimensions();
    Icon::from_rgba(pixels.into_raw(), width, height).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_id_reads_back_as_its_command() {
        for chosen in [
            Command::Disconnect(42),
            Command::SetAccepting(true),
            Command::SetAccepting(false),
            Command::Open,
            Command::Quit,
        ] {
            assert_eq!(command(&id(chosen)), Some(chosen));
        }
        assert_eq!(command("status"), None);
    }
}
