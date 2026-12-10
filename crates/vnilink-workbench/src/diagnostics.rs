// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Applies the local log preferences and handles Export Diagnostics… and Open Logs Folder.
//!
//! An export is one JSON file. It holds the engine's diagnostic snapshot (stages, phases,
//! counts, conditions and the last end), its flight recorder's recent events, and the end
//! of this run's log file. The engine bounds what it exports. The log's path names the home
//! folder `~`, so the file doesn't carry the account's name.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::{App, AppContext, Entity, PromptLevel, Subscription, Window};
use serde_json::{Value, json};
use tracing::level_filters::LevelFilter;

use crate::engine::Engine;
use crate::settings::{
    Settings, SettingsChanged,
    model::{Diagnostics, LogLevel},
};

/// The most of this run's log file an export carries.
const LOG_TAIL: usize = 256 * 1024;

/// Applies the saved levels before the engine starts and follows successful changes
/// for the lifetime of the application, including when its last window is closed.
pub fn follow_log_settings(settings: &Entity<Settings>, cx: &mut App) -> Subscription {
    let mut previous = settings.read(cx).get().diagnostics.clone();
    apply_log_settings(&previous);
    cx.subscribe(settings, move |settings, _: &SettingsChanged, cx| {
        let current = &settings.read(cx).get().diagnostics;
        if *current != previous {
            apply_log_settings(current);
            previous.clone_from(current);
        }
    })
}

fn apply_log_settings(settings: &Diagnostics) {
    let application = level(settings.application_log);
    let advanced = settings
        .engine_log_filter
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(filter) = advanced
        && vnilink_log::set_desktop_filter(Some(filter), application).is_ok()
    {
        return;
    }
    let engine = match settings.engine_log {
        LogLevel::Info => None,
        LogLevel::Off => Some("off".to_owned()),
        other => Some(format!("warn,vnilink={}", level(other))),
    };
    vnilink_log::set_desktop_filter(engine.as_deref(), application)
        .expect("the built-in log levels are valid");
    if advanced.is_some() {
        tracing::warn!(target: "vnilink::workbench", "the engine log filter is invalid, using the selected level");
    }
}

fn level(choice: LogLevel) -> LevelFilter {
    match choice {
        LogLevel::Off => LevelFilter::OFF,
        LogLevel::Error => LevelFilter::ERROR,
        LogLevel::Warn => LevelFilter::WARN,
        LogLevel::Info => LevelFilter::INFO,
        LogLevel::Debug => LevelFilter::DEBUG,
        LogLevel::Trace => LevelFilter::TRACE,
    }
}

/// Asks where to save the diagnostics, then writes them there.
pub fn export(window: &mut Window, cx: &mut App) {
    let Some(core) = Engine::global(cx).read(cx).core() else {
        not_collected(window, cx);
        return;
    };
    let name = format!("VniLink-diagnostics-{}.json", file_time(SystemTime::now()));
    let folder = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = cx
                .background_spawn(async move {
                    let snapshot = core.diagnostic_snapshot_json().map_err(Failure::Engine)?;
                    let exported = collect(&snapshot);
                    let text = serde_json::to_string_pretty(&exported)
                        .expect("a JSON value always serializes");
                    std::fs::write(&path, text).map_err(Failure::Write)
                })
                .await;
            let Err(failure) = written else {
                return;
            };
            cx.update(|window, cx| match failure {
                Failure::Engine(error) => {
                    tracing::warn!(%error, "the engine's diagnostics could not be collected");
                    not_collected(window, cx);
                }
                Failure::Write(error) => {
                    tracing::info!(%error, "the diagnostics could not be saved");
                    // Nothing waits for the answer: the prompt only tells.
                    drop(window.prompt(
                        PromptLevel::Critical,
                        &crate::language::messages(cx).diagnostics_save_failed(),
                        Some(&error.to_string()),
                        &[crate::language::messages(cx).diagnostics_ok().as_str()],
                        cx,
                    ));
                }
            })
            .ok();
        })
        .detach();
}

/// Shows this run's logs folder in the file manager.
pub fn open_logs_folder(window: &mut Window, cx: &mut App) {
    match vnilink_log::log_file() {
        Some(file) => cx.reveal_path(&file),
        None => {
            // Nothing waits for the answer: the prompt only tells.
            drop(window.prompt(
                PromptLevel::Info,
                &crate::language::messages(cx).diagnostics_no_log(),
                Some(&crate::language::messages(cx).diagnostics_no_log_help()),
                &[crate::language::messages(cx).diagnostics_ok().as_str()],
                cx,
            ));
        }
    }
}

enum Failure {
    Engine(vnilink_app::FfiError),
    Write(std::io::Error),
}

fn not_collected(window: &mut Window, cx: &mut App) {
    // Nothing waits for the answer: the prompt only tells.
    drop(window.prompt(
        PromptLevel::Critical,
        &crate::language::messages(cx).diagnostics_collect_failed(),
        Some(&crate::language::messages(cx).diagnostics_collect_help()),
        &[crate::language::messages(cx).diagnostics_ok().as_str()],
        cx,
    ));
}

/// The export: the snapshot as the engine wrote it, and the recorder and the log as events.
fn collect(snapshot: &str) -> Value {
    // The log is a help, not a requirement: an export without it still explains the engine.
    let log = vnilink_log::log_file().map(|file| {
        let events = vnilink_log::export_tail(LOG_TAIL).unwrap_or_default();
        json!({
            "path": home_as_tilde(&file, dirs::home_dir().as_deref()),
            "events": events,
        })
    });
    json!({
        "snapshot": serde_json::from_str::<Value>(snapshot).unwrap_or(Value::Null),
        "recorder": json_lines(&vnilink_log::export()),
        "engineLog": log,
    })
}

/// Each line that is JSON, as a value; a line that isn't, as its text.
fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| Value::String(line.to_owned())))
        .collect()
}

fn home_as_tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(inside) => PathBuf::from("~").join(inside).display().to_string(),
        None => path.display().to_string(),
    }
}

/// `time` in UTC as a file name can hold it: `2026-12-08T09-30-05Z`.
fn file_time(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, of_day) = (seconds / 86_400, seconds % 86_400);
    // Days to a civil date, after Howard Hinnant's `civil_from_days`.
    let days = days as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}-{:02}-{:02}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

#[cfg(test)]
mod tests;
