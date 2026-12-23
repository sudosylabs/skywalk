// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Opens this computer's installation and the Skywalk window. A debug build opens the
//! development installation and settings, kept apart from the release's.
//!
//! These options choose what is shown, for reviewing each state:
//!
//! - `--devices list|cards|loading|empty|unavailable`: the design canvas's sample computers
//!   instead of this computer's installation, which is then not opened.
//! - `--pairing choose|invite|approve|enter|confirm|paired|expired`: the pairing sheet at
//!   that step of the design canvas, which nothing in it sends to the engine; give a
//!   `--devices` sample with it so no installation is opened.
//!
//! With a `--devices` sample, this computer's permissions are the canvas's too, and its display
//! is not hosted.
//! - `--remote <state>`: a tab on the first sample computer in that state, without connecting:
//!   `connecting`, `waiting`, `live`, `reconnecting`, or an ending such as `declined`,
//!   `host-ended`, `host-permission` or `lost` (see `desktop::Phase::sample`). Give a
//!   `--devices` sample with it. A live tab can show a part that waits for a person after a
//!   colon: `live:details`, `live:more`, `live:confirm` or `live:notice`.
//! - `--files <state>`: a Files tab on the first sample computer, without connecting: `still`,
//!   `to-there` and `to-here` (a drag over the other pane), `from-system` (files dragged in
//!   from the system's file manager), `naming` (a new folder being named), `menu` (a file's
//!   menu), or why the other computer's files aren't shown, such as
//!   `not-shared`, `declined` or `lost`. Give a `--devices` sample with it.
//! - `--terminal <state>`: a Terminal tab on the first sample computer, without connecting:
//!   `live`, `exited`, `reconnecting`, `find`, or why there is no shell, such as `declined`,
//!   `not-shared` or `lost`. Give a `--devices` sample with it.
//! - `--camera <state>`: a Camera tab on the first sample computer, without connecting:
//!   `live`, `recording`, `saved` (just after a picture), `reconnecting`, `no-camera`,
//!   `stopped`, or why there is no camera, such as `declined` or `not-shared`.
//!   Give a `--devices` sample with it.
//! - `--page <name>`: the Home page shown first, such as `general` (default `devices`).
//! - `--scheme dark|light|contrast`: the palette, instead of the Theme setting.
//! - `--user-data <folder>`: redirect settings.json only. Identity, pairings and transfer
//!   storage remain in the channel installation. Use `--devices` for an installation-free sample.
//! - `--quit-after <seconds>`: quit on its own, for automated checks.
//!
//! A `.skywalk` invitation named without an option is opened for pairing, as the system does when
//! one is opened from a file manager.

// A release is a windowed program on Windows, without a console beside it; a debug build keeps
// its console for the log.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::PathBuf, time::Duration};

use futures::{StreamExt as _, channel::mpsc};

use gpui_kit::{App, AppContext as _, Entity, Window};
use skywalk_app::Channel;
use skywalk_workbench::{
    app,
    computers::{Device, Devices, Sample},
    desktop::Phase,
    diagnostics,
    engine::Engine,
    home::pages::PageId,
    icons::Assets,
    language::{self, Messages},
    pairing::{self, Pairing},
    permissions::Permissions,
    platform::Platform,
    settings::Settings,
    theme::{Scheme, Theme},
    workbench::{Workbench, camera, files, remote::RemoteTab, tabs, terminal},
};

struct Options {
    sample: Option<Sample>,
    pairing: Option<pairing::Sample>,
    remote: Option<(Phase, Option<String>)>,
    files: Option<files::Sample>,
    terminal: Option<terminal::Sample>,
    camera: Option<camera::Sample>,
    /// An invitation named on the command line, as a file association does.
    invitation: Option<String>,
    page: PageId,
    scheme: Option<Scheme>,
    user_data: Option<PathBuf>,
    quit_after: Option<u64>,
}

impl Options {
    fn parse(words: &Messages) -> Result<Self, String> {
        let mut options = Self {
            sample: None,
            pairing: None,
            invitation: None,
            remote: None,
            files: None,
            terminal: None,
            camera: None,
            page: PageId::Devices,
            scheme: None,
            user_data: None,
            quit_after: None,
        };
        let mut arguments = std::env::args().skip(1);
        while let Some(argument) = arguments.next() {
            let mut value = || {
                arguments
                    .next()
                    .ok_or_else(|| words.startup_missing_value(&argument))
            };
            match argument.as_str() {
                "--devices" => {
                    let name = value()?;
                    options.sample = Some(
                        Sample::parse(&name).ok_or_else(|| words.startup_unknown_sample(&name))?,
                    );
                }
                "--pairing" => {
                    let name = value()?;
                    options.pairing = Some(
                        pairing::Sample::parse(&name)
                            .ok_or_else(|| words.startup_unknown_pairing_step(&name))?,
                    );
                }
                "--remote" => {
                    let value = value()?;
                    let (name, part) = match value.split_once(':') {
                        Some((name, part)) => (name, Some(part.to_owned())),
                        None => (value.as_str(), None),
                    };
                    let phase =
                        Phase::sample(name).ok_or_else(|| words.startup_unknown_state(name))?;
                    options.remote = Some((phase, part));
                }
                "--files" => {
                    let name = value()?;
                    options.files = Some(
                        files::Sample::parse(&name)
                            .ok_or_else(|| words.startup_unknown_state(&name))?,
                    );
                }
                "--terminal" => {
                    let name = value()?;
                    options.terminal = Some(
                        terminal::Sample::parse(&name)
                            .ok_or_else(|| words.startup_unknown_state(&name))?,
                    );
                }
                "--camera" => {
                    let name = value()?;
                    options.camera = Some(
                        camera::Sample::parse(&name)
                            .ok_or_else(|| words.startup_unknown_state(&name))?,
                    );
                }
                "--page" => {
                    let name = value()?;
                    options.page =
                        PageId::parse(&name).ok_or_else(|| words.startup_unknown_page(&name))?;
                }
                "--scheme" => {
                    options.scheme = Some(match value()?.as_str() {
                        "dark" => Scheme::Dark,
                        "light" => Scheme::Light,
                        "contrast" => Scheme::HighContrast,
                        other => return Err(words.startup_unknown_scheme(other)),
                    });
                }
                // Added to the sign-in entry on Windows and Linux; macOS marks the launch itself.
                skywalk_workbench::sign_in::SIGNED_IN => {}
                "--user-data" => options.user_data = Some(PathBuf::from(value()?)),
                "--quit-after" => {
                    let seconds = value()?;
                    options.quit_after = Some(
                        seconds
                            .parse()
                            .map_err(|_| words.startup_invalid_seconds(&seconds))?,
                    );
                }
                other if !other.starts_with('-') && app::invitation_path(other).is_some() => {
                    options.invitation = Some(other.to_owned());
                }
                other => return Err(words.startup_unknown_option(other)),
            }
        }
        Ok(options)
    }

    fn settings_path(&self, channel: Channel, words: &Messages) -> Result<PathBuf, String> {
        match &self.user_data {
            Some(folder) => Ok(folder.join("settings.json")),
            None => Settings::default_path(channel).ok_or_else(|| words.startup_settings_folder()),
        }
    }
}

/// Opens the first sample computer's tab in `phase`.
fn open_remote_sample(
    workbench: &Entity<Workbench>,
    phase: Phase,
    part: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let device = match Engine::global(cx).read(cx).devices() {
        Devices::Ready(list) => list.first().cloned(),
        _ => None,
    };
    let Some(device) = device else {
        eprintln!("{}", language::messages(cx).startup_remote_sample());
        return;
    };
    let tabs = workbench.read(cx).tabs().clone();
    let tab = tabs::open_new(&tabs, window, cx, |window, cx| {
        RemoteTab::sample(device, phase, window, cx)
    });
    if let Some(part) = part {
        // After the first frame, so a menu opens under its laid-out button.
        window.defer(cx, move |window, cx| {
            tab.update(cx, |tab, cx| tab.sample_show(&part, window, cx))
        });
    }
}

/// Opens a Files tab on the first sample computer, in `sample`'s state.
fn open_files_sample(
    workbench: &Entity<Workbench>,
    sample: files::Sample,
    window: &mut Window,
    cx: &mut App,
) {
    let device = match Engine::global(cx).read(cx).devices() {
        Devices::Ready(list) => list.first().cloned(),
        _ => None,
    };
    let Some(device) = device else {
        eprintln!("{}", language::messages(cx).startup_remote_sample());
        return;
    };
    let tabs = workbench.read(cx).tabs().clone();
    tabs::open_new(&tabs, window, cx, |window, cx| {
        files::FilesTab::sample(device, sample, window, cx)
    });
}

/// Opens a tab `make` makes for the first sample computer, as a `--terminal` or `--camera`
/// sample asks.
fn open_tab_sample<T: tabs::TabItem>(
    workbench: &Entity<Workbench>,
    window: &mut Window,
    cx: &mut App,
    make: impl FnOnce(Device, &mut Window, &mut gpui_kit::Context<T>) -> T + 'static,
) {
    let device = match Engine::global(cx).read(cx).devices() {
        Devices::Ready(list) => list.first().cloned(),
        _ => None,
    };
    let Some(device) = device else {
        eprintln!("{}", language::messages(cx).startup_remote_sample());
        return;
    };
    let tabs = workbench.read(cx).tabs().clone();
    tabs::open_new(&tabs, window, cx, |window, cx| make(device, window, cx));
}

fn main() {
    skywalk_log::install();
    #[cfg(windows)]
    skywalk_app::set_renderer_device(gpui_d3d11::fast::presentation_device);
    let channel = Channel::ALL
        .into_iter()
        .find(|c| c.slug() == env!("SKYWALK_CHANNEL"))
        .expect("the workbench build selected a product channel");
    let words = language::system_language();
    let (options, settings_path) = match Options::parse(&words).and_then(|options| {
        options
            .settings_path(channel, &words)
            .map(|path| (options, path))
    }) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    // The system hands Skywalk the invitations it opens, at launch or later; they are opened
    // once the application is.
    let (send_invitations, opened_invitations) = mpsc::unbounded::<Vec<String>>();
    let mut opened_invitations = Some(opened_invitations);
    // A sample or a redirected profile runs beside the person's own Skywalk.
    #[cfg(not(target_os = "macos"))]
    if options.sample.is_none()
        && options.user_data.is_none()
        && skywalk_workbench::instance::hand_over(
            options.invitation.as_deref(),
            send_invitations.clone(),
        )
    {
        return;
    }
    let application = gpui_kit::application().with_assets(Assets);
    application
        .on_open_urls(move |urls| {
            send_invitations.unbounded_send(urls).ok();
        })
        .on_reopen(app::reopen);
    application.run(move |cx: &mut App| {
        cx.set_app_identity(env!("SKYWALK_APP_ID"), env!("SKYWALK_APP_NAME"));
        gpui_kit::init(cx);
        skywalk_workbench::telemetry::init(cx);
        cx.set_global(words);
        let platform = Platform::CURRENT;
        let settings = cx.new(|_| Settings::load(settings_path));
        diagnostics::follow_log_settings(&settings, cx).detach();
        Settings::set_global(settings.clone(), cx);
        let engine = match options.sample {
            Some(sample) => cx.new(|_| Engine::sample(sample)),
            None => cx.new(|cx| Engine::open(channel, cx)),
        };
        Engine::set_global(engine, cx);
        let permissions = match options.sample {
            Some(_) => cx.new(|_| Permissions::sample()),
            None => cx.new(Permissions::watch),
        };
        Permissions::set_global(permissions, cx);
        if options.sample.is_none() {
            skywalk_workbench::hosting::Hosting::start(cx);
            skywalk_workbench::screenshots::Screenshots::start(cx);
        }
        let pairing = cx.new(Pairing::new);
        if let Some(sample) = options.pairing {
            pairing.update(cx, |pairing, cx| pairing.show_sample(sample, cx));
        }
        Pairing::set_global(pairing, cx);
        skywalk_workbench::tray::Tray::start(cx);
        let scheme = options.scheme.unwrap_or_else(|| {
            let theme = settings.read(cx).get().appearance.theme;
            Scheme::for_setting(theme, cx.window_appearance())
        });
        cx.set_global(Theme::new(scheme, platform).with_material(platform.material()));
        app::init(options.scheme.is_none(), cx);
        let (remote, files_sample, terminal_sample, camera_sample) = (
            options.remote.clone(),
            options.files,
            options.terminal,
            options.camera,
        );
        // A launch made by signing in stays quiet, without a window or the keyboard, until
        // the person asks for Skywalk.
        let quiet = skywalk_workbench::tray::reachable()
            && skywalk_workbench::sign_in::launched_at_sign_in();
        if !quiet {
            app::open_window(
                options.page,
                move |workbench, window, cx| {
                    if let Some((phase, part)) = remote {
                        open_remote_sample(workbench, phase, part, window, cx);
                    }
                    if let Some(sample) = files_sample {
                        open_files_sample(workbench, sample, window, cx);
                    }
                    if let Some(sample) = terminal_sample {
                        open_tab_sample(workbench, window, cx, move |device, window, cx| {
                            terminal::TerminalTab::sample(device, sample, window, cx)
                        });
                    }
                    if let Some(sample) = camera_sample {
                        open_tab_sample(workbench, window, cx, move |device, window, cx| {
                            camera::CameraTab::sample(device, sample, window, cx)
                        });
                    }
                },
                cx,
            );
        }
        if let Some(invitation) = options.invitation.clone() {
            app::open_invitations(vec![invitation], cx);
        }
        let opened_invitations = opened_invitations.take();
        cx.spawn(async move |cx| {
            let Some(mut opened) = opened_invitations else {
                return;
            };
            while let Some(urls) = opened.next().await {
                cx.update(|cx| {
                    // A launch that names nothing only asks to see Skywalk.
                    if urls.is_empty() {
                        skywalk_workbench::tray::open(cx);
                    } else {
                        app::open_invitations(urls, cx);
                    }
                });
            }
        })
        .detach();
        if let Some(seconds) = options.quit_after {
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(seconds))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        if !quiet {
            cx.activate(true);
        }
    });
}
