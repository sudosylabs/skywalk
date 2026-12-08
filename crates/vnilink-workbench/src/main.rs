// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Opens this computer's installation and the VniLink window. A debug build opens the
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
//! - `--search <text>`: the titlebar's search open with `text` typed in it.
//! - `--page <name>`: the Home page shown first, such as `general` (default `devices`).
//! - `--scheme dark|light|contrast`: the palette, instead of the Theme setting.
//! - `--user-data <folder>`: the profile whose settings.json is read and written, instead of
//!   the product's own; give an empty folder to start from the defaults.
//! - `--quit-after <seconds>`: quit on its own, for automated checks.

use std::{path::PathBuf, time::Duration};

use gpui_kit::{
    App, AppContext as _, Bounds, Entity, KeyBinding, Window, WindowBounds, WindowOptions, px, size,
};
use vnilink_app::Channel;
use vnilink_workbench::{
    computers::{Devices, Sample},
    desktop::Phase,
    engine::Engine,
    home::pages::PageId,
    icons::Assets,
    pairing::{
        self, Pairing,
        sheet::{self, Dismiss, Submit},
    },
    permissions::Permissions,
    platform::Platform,
    settings::Settings,
    theme::{Scheme, Theme},
    workbench::{CloseTab, KEY_CONTEXT, Quit, Search, Workbench, remote::RemoteTab, tabs},
};

struct Options {
    sample: Option<Sample>,
    pairing: Option<pairing::Sample>,
    remote: Option<(Phase, Option<String>)>,
    search: Option<String>,
    page: PageId,
    scheme: Option<Scheme>,
    user_data: Option<PathBuf>,
    quit_after: Option<u64>,
}

impl Options {
    fn parse() -> Result<Self, String> {
        let mut options = Self {
            sample: None,
            pairing: None,
            search: None,
            remote: None,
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
                    .ok_or_else(|| format!("{argument} needs a value"))
            };
            match argument.as_str() {
                "--devices" => {
                    let name = value()?;
                    options.sample = Some(
                        Sample::parse(&name)
                            .ok_or_else(|| format!("No sample is called {name}"))?,
                    );
                }
                "--pairing" => {
                    let name = value()?;
                    options.pairing = Some(
                        pairing::Sample::parse(&name)
                            .ok_or_else(|| format!("No pairing step is called {name}"))?,
                    );
                }
                "--remote" => {
                    let value = value()?;
                    let (name, part) = match value.split_once(':') {
                        Some((name, part)) => (name, Some(part.to_owned())),
                        None => (value.as_str(), None),
                    };
                    let phase = Phase::sample(name)
                        .ok_or_else(|| format!("No remote state is called {name}"))?;
                    options.remote = Some((phase, part));
                }
                "--search" => options.search = Some(value()?),
                "--page" => {
                    let name = value()?;
                    options.page =
                        PageId::parse(&name).ok_or_else(|| format!("No page is called {name}"))?;
                }
                "--scheme" => {
                    options.scheme = Some(match value()?.as_str() {
                        "dark" => Scheme::Dark,
                        "light" => Scheme::Light,
                        "contrast" => Scheme::HighContrast,
                        other => return Err(format!("No scheme is called {other}")),
                    });
                }
                "--user-data" => options.user_data = Some(PathBuf::from(value()?)),
                "--quit-after" => {
                    let seconds = value()?;
                    options.quit_after = Some(
                        seconds
                            .parse()
                            .map_err(|_| format!("{seconds} is not a number of seconds"))?,
                    );
                }
                other => return Err(format!("Unknown option {other}")),
            }
        }
        Ok(options)
    }

    fn settings_path(&self, channel: Channel) -> Result<PathBuf, String> {
        match &self.user_data {
            Some(folder) => Ok(folder.join("settings.json")),
            None => Settings::default_path(channel)
                .ok_or_else(|| "This system has no folder for VniLink's settings".to_owned()),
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
        eprintln!("--remote needs a --devices sample that lists computers");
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

/// Draws with the scheme the Theme setting chooses for the window's appearance.
fn follow_theme_setting(window: &mut Window, cx: &mut App) {
    let theme = Settings::global(cx).read(cx).get().appearance.theme;
    let scheme = Scheme::for_setting(theme, window.appearance());
    if Theme::get(cx).scheme != scheme {
        cx.set_global(Theme::new(scheme, Platform::CURRENT));
        window.refresh();
    }
}

fn main() {
    vnilink_log::install();
    let channel = Channel::of_this_build();
    let (options, settings_path) = match Options::parse()
        .and_then(|options| options.settings_path(channel).map(|path| (options, path)))
    {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    gpui_kit::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let platform = Platform::CURRENT;
            let settings = cx.new(|_| Settings::load(settings_path));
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
            #[cfg(target_os = "macos")]
            if options.sample.is_none() {
                vnilink_workbench::hosting::Hosting::start(cx);
            }
            let pairing = cx.new(Pairing::new);
            if let Some(sample) = options.pairing {
                pairing.update(cx, |pairing, cx| pairing.show_sample(sample, cx));
            }
            Pairing::set_global(pairing, cx);
            let scheme = options.scheme.unwrap_or_else(|| {
                let theme = settings.read(cx).get().appearance.theme;
                Scheme::for_setting(theme, cx.window_appearance())
            });
            cx.set_global(Theme::new(scheme, platform));
            let (close_tab, quit, search) = match platform {
                Platform::MacOs => ("cmd-w", "cmd-q", "cmd-k"),
                Platform::Windows | Platform::Linux => ("ctrl-w", "ctrl-q", "ctrl-k"),
            };
            cx.bind_keys([
                KeyBinding::new(close_tab, CloseTab, Some(KEY_CONTEXT)),
                KeyBinding::new(search, Search, Some(KEY_CONTEXT)),
                KeyBinding::new(quit, Quit, None),
                KeyBinding::new("escape", Dismiss, Some(sheet::KEY_CONTEXT)),
                KeyBinding::new("enter", Submit, Some(sheet::KEY_CONTEXT)),
            ]);
            cx.on_action(|_: &Quit, cx| cx.quit());
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let page = options.page;
            let remote = options.remote.clone();
            let search = options.search.clone();
            let follow_system = options.scheme.is_none();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(760.), px(480.))),
                    titlebar: Some(platform.titlebar()),
                    window_decorations: platform.decorations(),
                    app_id: Some(env!("VNILINK_APP_ID").into()),
                    ..Default::default()
                },
                move |window, cx| {
                    if follow_system {
                        window
                            .observe_window_appearance(follow_theme_setting)
                            .detach();
                        window
                            .observe(&settings, cx, |_, window, cx| {
                                follow_theme_setting(window, cx)
                            })
                            .detach();
                    }
                    window.on_window_should_close(cx, |_, cx| {
                        cx.quit();
                        true
                    });
                    let workbench = cx.new(|cx| Workbench::new(page, window, cx));
                    if let Some((phase, part)) = remote {
                        open_remote_sample(&workbench, phase, part, window, cx);
                    }
                    if let Some(query) = search {
                        let workbench = workbench.clone();
                        window.defer(cx, move |window, cx| {
                            workbench
                                .update(cx, |workbench, cx| workbench.search(&query, window, cx))
                        });
                    }
                    workbench
                },
            );
            cx.spawn(async move |cx| {
                if let Err(error) = opened.await {
                    eprintln!("The VniLink window could not open: {error:#}");
                    cx.update(|cx| cx.quit());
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
            cx.activate(true);
        });
}
