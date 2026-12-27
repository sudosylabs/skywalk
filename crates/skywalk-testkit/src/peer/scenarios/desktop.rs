// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! `desktop`: the agent serves a scripted screen through its real picture
//! pipeline with the stand-in encoder (`crate::desktop`), shared to be seen
//! only, and says on its clock when the screen started, so the suite can
//! time each change's arrival on its own.

use std::time::Duration;

use serde_json::{json, Value};
use skywalk::Grants;

use super::{released, whole, Scenario, NOTHING};
use crate::desktop::{install_screen, ScreenPipeline, Script, ScriptedScreen, DISPLAY};
use crate::peer::clock;
use crate::Engine;

/// How long the last scenario's viewer may take to go.
const RELEASE_WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct DesktopHost {
    pipeline: Option<ScreenPipeline>,
    input: Option<crate::desktop::AppliedInput>,
}

/// The screen `params` ask for: `{"script": "still"}`, or
/// `{"script": "ticking", "every_ms": 1..=10000, "share_percent": 1..=100}`.
fn script(params: &Value) -> Result<Script, String> {
    match params.get("script").and_then(Value::as_str) {
        Some("still") => Ok(Script::Still),
        Some("ticking") => Ok(Script::Ticking {
            every: Duration::from_millis(whole(params, "every_ms", 1..=10_000, 100)?),
            share: whole(params, "share_percent", 1..=100, 30)? as f32 / 100.0,
            regions: None,
        }),
        _ => Err("the desktop scenario's script is still or ticking".to_owned()),
    }
}

impl Scenario for DesktopHost {
    fn start(&mut self, host: &Engine, params: &Value) -> Result<Value, String> {
        let script = script(params)?;
        released(host, RELEASE_WAIT)?;
        let log = install_screen(&host.core).map_err(|error| error.to_string())?;
        // install_screen installs a recording fake, never the platform adapter.
        self.input = (params["synthetic_input"] == true).then_some(log);
        host.core
            .set_desktop_sharing(Grants {
                view: true,
                control: self.input.is_some(),
                ..NOTHING
            })
            .map_err(|error| error.to_string())?;
        let pipeline = ScreenPipeline::start(&host.core, ScriptedScreen::new(script));
        let started_us = clock::us_at(pipeline.screen_started);
        self.pipeline = Some(pipeline);
        Ok(json!({ "started_us": started_us, "display": DISPLAY }))
    }

    fn wait(&mut self, _host: &Engine, what: &str, _within: Duration) -> Result<Value, String> {
        use skywalk::{usage, InputEvent};
        if what != "input" {
            return Err(format!("the desktop scenario cannot wait for {what:?}"));
        }
        let log = self.input.as_ref().ok_or("no input log")?;
        let started = std::time::Instant::now();
        loop {
            let events = crate::lock(log);
            if events.len() > 2048 {
                return Err("too many test events".into());
            }
            if events
                .iter()
                .filter(|(_, event)| *event == InputEvent::key_up(usage::A))
                .count()
                >= 32
            {
                let mut pointers = Vec::new();
                let mut presses = Vec::new();
                for (at, event) in events.iter() {
                    if let InputEvent::Pointer { x, y, .. } = event {
                        pointers.push((*x, *y, clock::us_at(*at)));
                    } else if *event == InputEvent::key_down(usage::A) {
                        presses.push(clock::us_at(*at));
                    }
                }
                return Ok(json!({"pointers":pointers,"presses":presses}));
            }
            drop(events);
            if started.elapsed() >= _within {
                return Err("test input timed out".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stop(&mut self, host: &Engine) {
        self.input = None;
        if let Err(error) = host.core.set_desktop_sharing(NOTHING) {
            eprintln!("the agent could not stop sharing: {error}");
        }
        if let Some(Err(error)) = self.pipeline.take().map(ScreenPipeline::finish) {
            eprintln!("{error}");
        }
    }
}
