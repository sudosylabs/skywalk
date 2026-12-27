// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The application around its window: the commands it offers, their shortcuts and the menu
//! bar that lists them, opening the window and opening it again, and invitations the system
//! hands to Skywalk.
//!
//! Commands that act on the window ([`OpenSettings`], [`PairComputer`], [`Minimize`] and the
//! like) are handled by the [`Workbench`] they reach; those of the whole application
//! ([`Quit`], [`Hide`]) here. The menu bar names each command once and shows the shortcut
//! bound to it.
//!
//! Closing the window leaves Skywalk running when the General setting says so and there is a
//! way back to it: paired computers can still connect, and the tray icon ([`crate::tray`]),
//! the Dock icon on macOS or opening Skywalk again shows the window ([`reopen`]). A launch made
//! by signing in starts that way, with no window ([`crate::sign_in::launched_at_sign_in`]).
//! A Linux desktop without tray icons has no such way, so closing the window there quits.
//!
//! An invitation file opened from the system (a `.skywalk` double-clicked in Finder, dropped on
//! the Dock icon, or named on the command line) opens the window if it is closed and starts
//! pairing with it ([`open_invitations`]).

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext as _, Bounds, Entity, Global, KeyBinding, Menu, MenuItem, NoAction, OsAction,
    QuitMode, SystemMenuType, Window, WindowBounds, WindowOptions, actions,
    base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo},
    px, size,
};

use crate::{
    home::{
        devices::{CARD_KEY_CONTEXT, OpenCardMenu},
        pages::PageId,
    },
    pairing::{
        Pairing,
        sheet::{self, Dismiss, Submit},
    },
    platform::Platform,
    settings::Settings,
    theme::{Material, Scheme, Theme},
    workbench::{
        CloseTab, FocusNextPart, FocusPreviousPart, KEY_CONTEXT, Workbench,
        remote::{self, DismissConfirmation, ReleaseKeyboard, ReturnToPicture},
    },
};

actions!(
    skywalk,
    [
        /// Quits Skywalk.
        Quit,
        /// Hides Skywalk's window (macOS).
        Hide,
        /// Hides every other application's windows (macOS).
        HideOthers,
        /// Shows every application's windows again (macOS).
        ShowAll,
        /// Shows the General settings page.
        OpenSettings,
        /// Starts pairing with another computer.
        PairComputer,
        /// Chooses an invitation file to pair with.
        OpenInvitation,
        Minimize,
        Zoom,
        ToggleFullScreen,
        /// Saves what explains a problem, to send with a report.
        ExportDiagnostics,
        OpenLogsFolder,
    ]
);

/// How the window is opened, the same each time it is.
#[derive(Clone, Copy)]
struct WindowSetup {
    /// Whether the window follows the Theme setting and the system's appearance; a scheme
    /// chosen on the command line stays.
    follows_theme: bool,
}

impl Global for WindowSetup {}

/// Binds the shortcuts, sets the menu bar and handles the application's own commands.
/// `follows_theme` is kept for each window opened.
pub fn init(follows_theme: bool, cx: &mut App) {
    cx.set_global(WindowSetup { follows_theme });
    // Whether closing the last window quits is the setting's to say, not the platform's.
    cx.set_quit_mode(QuitMode::Explicit);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() && !keeps_running(cx) {
            cx.quit();
        }
    })
    .detach();
    cx.bind_keys(key_bindings(Platform::CURRENT));
    cx.set_menus(menus(crate::language::messages(cx)));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
}

pub(crate) fn key_bindings(platform: Platform) -> Vec<KeyBinding> {
    let mac = platform == Platform::MacOs;
    let [quit, close_tab, open_invitation, settings] = match mac {
        true => ["cmd-q", "cmd-w", "cmd-o", "cmd-,"],
        false => ["ctrl-q", "ctrl-w", "ctrl-o", "ctrl-,"],
    };
    let mut bindings = vec![
        KeyBinding::new(quit, Quit, None),
        KeyBinding::new(close_tab, CloseTab, Some(KEY_CONTEXT)),
        KeyBinding::new(open_invitation, OpenInvitation, Some(KEY_CONTEXT)),
        KeyBinding::new(settings, OpenSettings, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(sheet::KEY_CONTEXT)),
        KeyBinding::new(
            remote::release_keys(platform),
            ReleaseKeyboard,
            Some(remote::KEY_CONTEXT),
        ),
        KeyBinding::new("escape", ReturnToPicture, Some(remote::BAR_KEY_CONTEXT)),
        KeyBinding::new(
            "escape",
            DismissConfirmation,
            Some(remote::CONFIRM_KEY_CONTEXT),
        ),
        KeyBinding::new("f6", FocusNextPart, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-f6", FocusPreviousPart, Some(KEY_CONTEXT)),
        // The other computer's programs have F6 too: the picture sends it there, and the
        // session bar, which is the window's again, moves on.
        KeyBinding::new("f6", NoAction, Some(remote::KEY_CONTEXT)),
        KeyBinding::new("shift-f6", NoAction, Some(remote::KEY_CONTEXT)),
        KeyBinding::new("f6", FocusNextPart, Some(remote::BAR_KEY_CONTEXT)),
        KeyBinding::new("shift-f6", FocusPreviousPart, Some(remote::BAR_KEY_CONTEXT)),
        // A computer card's menu, from the keys every system's menus answer to.
        KeyBinding::new("shift-f10", OpenCardMenu, Some(CARD_KEY_CONTEXT)),
        KeyBinding::new("menu", OpenCardMenu, Some(CARD_KEY_CONTEXT)),
        KeyBinding::new("enter", Submit, Some(sheet::KEY_CONTEXT)),
        KeyBinding::new(
            "escape",
            crate::home::settings::DismissRelaySheet,
            Some(crate::home::settings::RELAY_SHEET_KEY_CONTEXT),
        ),
    ];
    bindings.extend(crate::workbench::terminal::key_bindings(platform));
    if mac {
        bindings.extend([
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, Some(KEY_CONTEXT)),
            KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, Some(KEY_CONTEXT)),
        ]);
    } else {
        bindings.push(KeyBinding::new("f11", ToggleFullScreen, Some(KEY_CONTEXT)));
    }
    bindings
}

/// The menu bar. macOS shows it; elsewhere the window's own controls stand in.
fn menus(words: &crate::language::Messages) -> Vec<Menu> {
    vec![
        Menu {
            name: env!("SKYWALK_APP_NAME").into(),
            items: vec![
                MenuItem::action(words.menu_settings(), OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu(words.menu_services(), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(words.menu_hide_skywalk(env!("SKYWALK_APP_NAME")), Hide),
                MenuItem::action(words.menu_hide_others(), HideOthers),
                MenuItem::action(words.menu_show_all(), ShowAll),
                MenuItem::separator(),
                MenuItem::action(words.menu_quit_skywalk(env!("SKYWALK_APP_NAME")), Quit),
            ],
            disabled: false,
        },
        Menu {
            name: words.menu_file().into(),
            items: vec![
                MenuItem::action(words.pair_menu_start(), PairComputer),
                MenuItem::action(words.pair_menu_open(), OpenInvitation),
                MenuItem::separator(),
                MenuItem::action(words.menu_close_tab(), CloseTab),
            ],
            disabled: false,
        },
        Menu {
            name: words.menu_edit().into(),
            items: vec![
                MenuItem::os_action(words.menu_undo(), Undo, OsAction::Undo),
                MenuItem::os_action(words.menu_redo(), Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action(words.menu_cut(), Cut, OsAction::Cut),
                MenuItem::os_action(words.menu_copy(), Copy, OsAction::Copy),
                MenuItem::os_action(words.menu_paste(), Paste, OsAction::Paste),
                MenuItem::os_action(words.menu_select_all(), SelectAll, OsAction::SelectAll),
            ],
            disabled: false,
        },
        Menu {
            name: words.menu_view().into(),
            items: vec![MenuItem::action(
                words.menu_toggle_full_screen(),
                ToggleFullScreen,
            )],
            disabled: false,
        },
        Menu {
            name: words.menu_window().into(),
            items: vec![
                MenuItem::action(words.menu_minimize(), Minimize),
                MenuItem::action(words.menu_zoom(), Zoom),
            ],
            disabled: false,
        },
        Menu {
            name: words.menu_help().into(),
            items: vec![
                MenuItem::action(words.menu_export_diagnostics(), ExportDiagnostics),
                MenuItem::action(words.menu_open_logs_folder(), OpenLogsFolder),
            ],
            disabled: false,
        },
    ]
}

/// Opens the window on Home's `page`; `opened` runs with its workbench once it is.
pub fn open_window(
    page: PageId,
    opened: impl FnOnce(&Entity<Workbench>, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    let platform = Platform::CURRENT;
    let follows_theme = cx.global::<WindowSetup>().follows_theme;
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let window = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.), px(480.))),
            titlebar: Some(platform.titlebar()),
            window_decorations: platform.decorations(),
            window_background: Theme::get(cx).material().background(),
            app_id: Some(env!("SKYWALK_APP_ID").into()),
            ..platform.window_defaults()
        },
        cx,
        move |window, cx| {
            let theme = Theme::get(cx);
            if theme.available() == Material::Vibrancy {
                crate::platform::show_material(window);
            }
            let scheme = theme.scheme;
            let chosen = Settings::global(cx).read(cx).get().appearance.theme;
            let pinned = !follows_theme || scheme.pins_window(chosen);
            crate::platform::follow_scheme(window, scheme, pinned);
            if follows_theme {
                window
                    .observe_window_appearance(follow_theme_setting)
                    .detach();
                window
                    .observe(&Settings::global(cx), cx, |_, window, cx| {
                        follow_theme_setting(window, cx)
                    })
                    .detach();
            }
            let workbench = cx.new(|cx| Workbench::new(page, window, cx));
            if follows_theme {
                workbench.update(cx, |_, cx| {
                    cx.observe_window_activation(window, |_, window, cx| {
                        if window.is_window_active() {
                            follow_theme_setting(window, cx);
                        }
                    })
                    .detach();
                });
            }
            opened(&workbench, window, cx);
            workbench
        },
    );
    cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            tracing::error!(target: "skywalk::workbench", %error, "the window could not open");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// Whether Skywalk keeps running once its window is closed.
fn keeps_running(cx: &App) -> bool {
    crate::tray::reachable()
        && Settings::global(cx)
            .read(cx)
            .get()
            .general
            .run_in_background
}

/// Opens the window again when Skywalk is opened while it runs without one, as clicking its
/// Dock icon does.
pub fn reopen(cx: &mut App) {
    if cx.windows().is_empty() {
        open_window(PageId::Devices, |_, _, _| {}, cx);
    }
}

/// Pairs with the invitation files `urls` name, opening the window first if it is closed.
/// Anything else, such as a web address, is left. Only one invitation is open at a time, so
/// the last wins.
pub fn open_invitations(urls: Vec<String>, cx: &mut App) {
    let Some(path) = urls.iter().rev().find_map(|url| invitation_path(url)) else {
        return;
    };
    if cx.windows().is_empty() {
        open_window(PageId::Devices, |_, _, _| {}, cx);
    }
    Pairing::global(cx).update(cx, |pairing, cx| pairing.open_invitation(path, cx));
    cx.activate(true);
}

/// The invitation file `url` names: a `file:` URL or a path, ending in `.skywalk`.
pub fn invitation_path(url: &str) -> Option<PathBuf> {
    let path = match url.strip_prefix("file://") {
        // A file URL names this computer by an empty host or `localhost`.
        Some(path) => PathBuf::from(percent_decoded(
            path.strip_prefix("localhost").unwrap_or(path),
        )?),
        // Another scheme names something that is not a file here.
        None if url.contains("://") => return None,
        None => PathBuf::from(url),
    };
    let invitation = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case(skywalk_app::domain::PAIRING_FILE_EXTENSION)
    });
    invitation.then_some(path)
}

/// `text` with each `%XX` escape replaced by its byte; `None` when that is not UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}

/// Draws with the scheme the Theme setting chooses for the system's appearance.
fn follow_theme_setting(window: &mut Window, cx: &mut App) {
    let theme = Settings::global(cx).read(cx).get().appearance.theme;
    // The app's appearance is the system's. The window's own may still be the scheme an
    // earlier choice held it to.
    let scheme = Scheme::for_setting(theme, cx.window_appearance());
    // Also when the scheme stays: choosing System has to release the window.
    crate::platform::follow_scheme(window, scheme, scheme.pins_window(theme));
    let current = Theme::get(cx);
    if current.scheme != scheme {
        let theme = Theme::new(scheme, Platform::CURRENT).with_material(current.available());
        window.set_background_appearance(theme.material().background());
        cx.set_global(theme);
        window.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_is_a_skywalk_file_named_by_url_or_path() {
        assert_eq!(
            invitation_path("file:///Users/Shared/Studio%20Mac.skywalk"),
            Some(PathBuf::from("/Users/Shared/Studio Mac.skywalk"))
        );
        assert_eq!(
            invitation_path("/tmp/Build box.SKYWALK"),
            Some(PathBuf::from("/tmp/Build box.SKYWALK"))
        );
        assert_eq!(
            invitation_path("file://localhost/tmp/a.skywalk"),
            Some(PathBuf::from("/tmp/a.skywalk"))
        );
        assert_eq!(invitation_path("https://example.com/a.skywalk"), None);
        assert_eq!(invitation_path("https://example.com/a.skywalk.txt"), None);
        assert_eq!(invitation_path("file:///Users/Shared/notes.txt"), None);
    }

    #[test]
    fn the_translated_file_menu_invokes_the_pairing_actions() {
        let menus = menus(&crate::language::polish_fixture());
        let file = menus.iter().find(|menu| menu.name == "File").unwrap();
        for (label, expected) in [
            ("Sparuj komputer…", &PairComputer as &dyn gpui_kit::Action),
            ("Otwórz zaproszenie…", &OpenInvitation),
        ] {
            assert!(file.items.iter().any(|item| matches!(item,
                MenuItem::Action { name, action, .. } if name.as_ref() == label && action.partial_eq(expected)
            )));
        }
    }

    #[test]
    fn each_command_has_one_shortcut_on_each_system() {
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            let bindings = key_bindings(platform);
            let mut keys: Vec<String> = bindings
                .iter()
                .map(|binding| {
                    format!(
                        "{:?} {:?}",
                        binding.keystrokes(),
                        binding.predicate().map(|predicate| predicate.to_string())
                    )
                })
                .collect();
            let count = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), count, "{platform:?} binds a key twice");
        }
    }
}
