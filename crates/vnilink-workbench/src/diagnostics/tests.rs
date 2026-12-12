// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

use std::{fs, process::Command, time::Duration};

use super::*;
use crate::settings::SaveError;
use gpui_kit::TestAppContext;

#[gpui::test]
async fn saved_levels_control_the_log_and_diagnostic_export(cx: &mut TestAppContext) {
    // The subscriber and its environment belong to a process. Isolate both from
    // parallel GPUI tests and run the same profile with an environment override.
    const CHILD: &str = "VNILINK_TEST_LOG_SETTINGS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let custom = tempfile::tempdir().unwrap();
        for environment_off in [false, true] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "diagnostics::tests::saved_levels_control_the_log_and_diagnostic_export",
                ])
                .env(CHILD, "1")
                .env_remove(vnilink_log::LOG_ENV)
                .env_remove(vnilink_log::LOG_DIR_ENV);
            if environment_off {
                child
                    .env(vnilink_log::LOG_ENV, "off")
                    .env(vnilink_log::LOG_DIR_ENV, custom.path().join("private-name"));
            }
            let result = child.output().unwrap();
            assert!(
                result.status.success(),
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
        }
        return;
    }

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.json");
    fs::write(&path, r#"{"diagnostics":{"engine-log":"off","application-log":"debug","engine-log-filter":"vnilink=invalid"}}"#).unwrap();
    vnilink_log::install();
    vnilink_log::write_to(&folder.path().join("logs")).unwrap();
    let settings = cx.new(|_| Settings::load(path.clone()));
    let _subscription = cx.update(|cx| follow_log_settings(&settings, cx));
    let environment_off = std::env::var_os(vnilink_log::LOG_ENV).is_some();
    let report = collect("{}");
    let log = &report["engineLog"];
    let root = if environment_off {
        "custom"
    } else {
        "application"
    };
    assert_eq!(log["root"], root);
    assert_eq!(log["filename"], "engine.log");
    assert!(log.get("path").is_none());
    assert!(!report.to_string().contains("private-name"));
    let expected = |markers: &[&str]| {
        if environment_off {
            vec![]
        } else {
            markers.iter().map(ToString::to_string).collect()
        }
    };

    // Invalid advanced directives fall back to the chosen levels.
    assert_eq!(
        exported_probes(1),
        [expected(&["app", "module"]), expected(&["app", "module"])]
    );
    let save = settings.update(cx, |settings, cx| {
        settings.update(
            |values| {
                values.diagnostics.application_log = LogLevel::Off;
                values.diagnostics.engine_log_filter =
                    Some("warn,vnilink::files=trace,vnilink_workbench=trace".into());
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(save.await, Ok(()));
    assert_eq!(
        Settings::load(path.clone())
            .get()
            .diagnostics
            .application_log,
        LogLevel::Off
    );
    assert_eq!(
        exported_probes(2),
        [expected(&["files"]), expected(&["files", "camera"])]
    );
    // Transport warnings can carry addresses. They help on the local machine,
    // while the report a person can share keeps only VniLink's own events.
    tracing::warn!(target: "iroh::socket", "connection to 192.0.2.47 failed");
    assert_eq!(
        vnilink_log::tail(LOG_TAIL).unwrap().contains("192.0.2.47"),
        !environment_off
    );
    assert!(!collect("{}").to_string().contains("192.0.2.47"));

    let save = settings.update(cx, |settings, cx| {
        settings.update(
            |values| {
                values.diagnostics.engine_log_filter = None;
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(save.await, Ok(()));
    // A directory in place of the settings file makes the next rename fail.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let refused = settings.update(cx, |settings, cx| {
        settings.update(
            |values| {
                values.diagnostics.application_log = LogLevel::Debug;
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(refused.await, Err(SaveError::Write));
    assert_eq!(exported_probes(3), [Vec::<String>::new(), vec![]]);
}

/// Only this round's events from each part of the actual export.
fn exported_probes(round: u64) -> [Vec<String>; 2] {
    tracing::debug!(target: "vnilink::workbench", round, probe = "app");
    tracing::debug!(round, probe = "module");
    tracing::trace!(target: "vnilink::files", round, probe = "files");
    tracing::debug!(target: "vnilink::camera", round, probe = "camera");
    let report = collect("{}");
    [&report["engineLog"]["events"], &report["recorder"]].map(|events| {
        events
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["round"] == round)
            .map(|event| event["probe"].as_str().unwrap().to_owned())
            .collect()
    })
}

#[test]
fn exports_use_utc_and_omit_private_paths_and_unstructured_fragments() {
    for path in [
        "/home/person/logs/engine.log",
        "/Volumes/Private/logs/engine.log",
        r"C:\Users\person\logs\engine.log",
        r"\\server\private\logs\engine.log",
    ] {
        let lines = format!("{path}\n{}\n", json!(path));
        assert!(json_lines(&lines).is_empty());
    }
    let moment = UNIX_EPOCH + Duration::from_secs(1_796_725_805);
    assert_eq!(
        (
            file_time(moment),
            file_time(UNIX_EPOCH + Duration::from_secs(951_825_600)),
            json_lines("{\"a\":1}\n\nnot json\n"),
        ),
        (
            "2026-12-08T10-30-05Z".to_owned(),
            "2000-02-29T12-00-00Z".to_owned(),
            vec![json!({ "a": 1 })],
        )
    );
}
