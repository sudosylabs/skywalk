// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What a person sends with a report: Export Diagnostics… and Open Logs Folder.
//!
//! An export is one JSON file. It holds the engine's diagnostic snapshot (stages, phases,
//! counts, conditions and the last end), its flight recorder's recent events, and the end
//! of this run's log file. The engine bounds what it exports. The log's path names the home
//! folder `~`, so the file doesn't carry the account's name.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::{App, AppContext, PromptLevel, Window};
use serde_json::{Value, json};

use crate::engine::Engine;

/// The most of this run's log file an export carries.
const LOG_TAIL: usize = 256 * 1024;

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
                        "VniLink couldn’t save its diagnostics.",
                        Some(&error.to_string()),
                        &["OK"],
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
                "VniLink isn’t writing a log file.",
                Some("Its recent events are still in an export of its diagnostics."),
                &["OK"],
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
        "VniLink couldn’t collect its diagnostics.",
        Some("The connection engine isn’t answering. Try again after it restarts."),
        &["OK"],
        cx,
    ));
}

/// The export: the snapshot as the engine wrote it, and the recorder and the log as events.
fn collect(snapshot: &str) -> Value {
    // The log is a help, not a requirement: an export without it still explains the engine.
    let log = vnilink_log::log_file().map(|file| {
        let events = vnilink_log::tail(LOG_TAIL).unwrap_or_default();
        json!({
            "path": home_as_tilde(&file, dirs::home_dir().as_deref()),
            "events": json_lines(&events),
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
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_file_is_named_for_the_moment_in_utc_and_the_log_path_hides_home() {
        let moment = UNIX_EPOCH + Duration::from_secs(1_796_725_805);
        assert_eq!(
            (
                file_time(moment),
                file_time(UNIX_EPOCH + Duration::from_secs(951_825_600)),
                home_as_tilde(
                    Path::new("/home/someone/.local/state/VniLink/logs/run.log"),
                    Some(Path::new("/home/someone"))
                ),
                home_as_tilde(
                    Path::new("/var/log/run.log"),
                    Some(Path::new("/home/someone"))
                ),
                json_lines("{\"a\":1}\n\nnot json\n"),
            ),
            (
                "2026-12-08T10-30-05Z".to_owned(),
                "2000-02-29T12-00-00Z".to_owned(),
                // `~` is joined with the platform's separator, `\` on Windows.
                format!(
                    "~{}.local/state/VniLink/logs/run.log",
                    std::path::MAIN_SEPARATOR
                ),
                "/var/log/run.log".to_owned(),
                vec![json!({ "a": 1 }), Value::String("not json".to_owned())],
            )
        );
    }
}
