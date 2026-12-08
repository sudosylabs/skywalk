// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The app's settings: read from `settings.json` in the profile at start, changed through
//! [`Settings::update`], and written back one change at a time. A change is published only
//! once it is on disk, so what the window shows is what the next start reads.
//!
//! The file holds only what differs from the defaults, so a default changed in a later version
//! reaches everyone who never chose otherwise. A file that cannot be read is kept as it is for
//! the person to correct: the app runs on the defaults and saves nothing until it restarts.

pub mod model;

use std::{
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

use futures::{
    FutureExt as _,
    future::{LocalBoxFuture, Shared},
};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use serde_json::Value;

pub use self::model::UserSettings;

/// The settings changed.
pub struct SettingsChanged;

/// Why a change was not saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// settings.json could not be read at start, so it is not overwritten.
    Unreadable,
    /// The file could not be written.
    Write,
}

impl SaveError {
    /// What the person who made the change is told.
    pub fn message(&self) -> &'static str {
        match self {
            Self::Unreadable => {
                "Settings could not be loaded. Correct settings.json and restart VniLink before changing them."
            }
            Self::Write => "The change could not be saved.",
        }
    }
}

/// The largest settings file read; anything larger was not written by this app.
const MAX_FILE_BYTES: u64 = 64 * 1024;

pub struct Settings {
    path: PathBuf,
    current: UserSettings,
    unreadable: bool,
    /// The change being saved; the next one waits for it.
    saving: Shared<LocalBoxFuture<'static, ()>>,
}

impl EventEmitter<SettingsChanged> for Settings {}

struct GlobalSettings(Entity<Settings>);

impl Global for GlobalSettings {}

impl Settings {
    /// Reads `path`. A missing file is the defaults.
    pub fn load(path: PathBuf) -> Self {
        let (current, unreadable) = match read(&path) {
            Some(settings) => (settings, false),
            None => (UserSettings::default(), true),
        };
        Self {
            path,
            current,
            unreadable,
            saving: futures::future::ready(()).boxed_local().shared(),
        }
    }

    /// settings.json in the application folder of `channel`, beside its installation on
    /// macOS, so a development build never reads the release's settings.
    pub fn default_path(channel: vnilink_app::Channel) -> Option<PathBuf> {
        dirs::config_dir().map(|folder| folder.join(channel.folder()).join("settings.json"))
    }

    pub fn set_global(settings: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalSettings(settings));
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalSettings>().0.clone()
    }

    /// Sets defaults from a fresh folder as the app's settings, for a test.
    #[cfg(test)]
    pub fn set_for_test(cx: &mut App) {
        let folder = tempfile::tempdir().expect("a temporary folder").keep();
        let settings = cx.new(|_| Self::load(folder.join("settings.json")));
        Self::set_global(settings, cx);
    }

    pub fn get(&self) -> &UserSettings {
        &self.current
    }

    /// Why nothing can be changed, when the file could not be read.
    pub fn error(&self) -> Option<SaveError> {
        self.unreadable.then_some(SaveError::Unreadable)
    }

    /// Applies `change` once the changes before it are saved, and publishes the result once it
    /// is on disk. A change that changes nothing is not written.
    pub fn update(
        &mut self,
        change: impl FnOnce(&mut UserSettings) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), SaveError>> {
        if self.unreadable {
            return Task::ready(Err(SaveError::Unreadable));
        }
        let previous = self.saving.clone();
        let saving = cx
            .spawn(async move |this, cx| {
                previous.await;
                let Ok((path, next)) = this.read_with(cx, |this, _| {
                    let mut next = this.current.clone();
                    change(&mut next);
                    (this.path.clone(), (next != this.current).then_some(next))
                }) else {
                    return Err(SaveError::Write);
                };
                let Some(next) = next else {
                    return Ok(());
                };
                let text = to_text(&next);
                cx.background_spawn(async move { write(&path, &text) })
                    .await
                    .map_err(|_| SaveError::Write)?;
                this.update(cx, |this, cx| {
                    this.current = next;
                    cx.emit(SettingsChanged);
                    cx.notify();
                })
                .map_err(|_| SaveError::Write)
            })
            .shared();
        self.saving = saving.clone().map(drop).boxed_local().shared();
        cx.spawn(async move |_, _| saving.await)
    }
}

/// The settings in `path`: the defaults when it does not exist, `None` when it cannot be read.
fn read(path: &Path) -> Option<UserSettings> {
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(UserSettings::default()),
        Err(_) => None,
        Ok(metadata) if metadata.len() > MAX_FILE_BYTES => None,
        Ok(_) => serde_json::from_slice(&fs::read(path).ok()?).ok(),
    }
}

/// The file's text: the settings that differ from their defaults.
fn to_text(settings: &UserSettings) -> String {
    let defaults = serde_json::to_value(UserSettings::default()).expect("settings serialize");
    let mut value = serde_json::to_value(settings).expect("settings serialize");
    strip_defaults(&mut value, &defaults);
    let mut text = serde_json::to_string_pretty(&value).expect("settings serialize");
    text.push('\n');
    text
}

/// Removes from `value` every entry equal to its default, and every object left empty.
fn strip_defaults(value: &mut Value, defaults: &Value) {
    let (Value::Object(entries), Value::Object(defaults)) = (value, defaults) else {
        return;
    };
    entries.retain(|key, entry| match defaults.get(key) {
        Some(default) if entry == default => false,
        Some(default @ Value::Object(_)) => {
            strip_defaults(entry, default);
            entry.as_object().is_none_or(|entry| !entry.is_empty())
        }
        _ => true,
    });
}

/// Replaces the file: written beside it, flushed, then renamed over it, so a crash leaves the
/// old file or the new one and never part of either.
fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let written = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::TestAppContext;

    use super::{model::Theme, *};

    #[gpui::test]
    async fn changes_are_saved_in_order_and_published_once_on_disk(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        let settings = cx.new(|_| Settings::load(path.clone()));
        let published = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let published = published.clone();
            cx.subscribe(&settings, move |settings, _: &SettingsChanged, cx| {
                published
                    .borrow_mut()
                    .push(settings.read(cx).get().appearance.theme);
            })
            .detach();
        });
        let saves = settings.update(cx, |settings, cx| {
            [Theme::Dark, Theme::Light, Theme::Light]
                .map(|theme| settings.update(move |settings| settings.appearance.theme = theme, cx))
        });
        assert_eq!(
            settings.read_with(cx, |settings, _| settings.get().appearance.theme),
            Theme::System
        );
        cx.run_until_parked();
        for save in saves {
            assert_eq!(save.await, Ok(()));
        }
        assert_eq!(*published.borrow(), [Theme::Dark, Theme::Light]);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"appearance\": {\n    \"theme\": \"light\"\n  }\n}\n"
        );
        let reset = settings.update(cx, |settings, cx| {
            settings.update(|settings| settings.appearance.theme = Theme::System, cx)
        });
        cx.run_until_parked();
        assert_eq!(reset.await, Ok(()));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}\n");
    }

    #[gpui::test]
    async fn an_unreadable_file_is_kept_and_nothing_is_saved(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        fs::write(&path, "{ \"appearance\": ").unwrap();
        let settings = cx.new(|_| Settings::load(path.clone()));
        let refused = settings.update(cx, |settings, cx| {
            settings.update(|settings| settings.appearance.theme = Theme::Dark, cx)
        });
        assert_eq!(refused.await, Err(SaveError::Unreadable));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"appearance\": ");
    }
}
