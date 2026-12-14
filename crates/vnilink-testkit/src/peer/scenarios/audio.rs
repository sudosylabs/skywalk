// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Synthetic system sound. Only packet sequence numbers and times cross
//! the measurement channel. No OS audio devices are enumerated or opened.

use super::{released, Scenario, NOTHING};
use crate::{
    audio::{encoder, packet, StandInAudio},
    peer::clock,
    Engine,
};
use serde_json::{json, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vnilink::{audio::AudioKind, Grants, ServiceKind};

#[derive(Default)]
pub(super) struct AudioHost {
    audio: Option<Arc<StandInAudio>>,
    motion: Option<super::desktop::DesktopHost>,
    camera: Option<super::camera::CameraHost>,
}

impl Scenario for AudioHost {
    fn start(&mut self, host: &Engine, params: &Value) -> Result<Value, String> {
        released(host, Duration::from_secs(10))?;
        let audio = Arc::new(StandInAudio::default());
        host.core
            .set_audio_factory(Some(audio.clone()))
            .map_err(|e| e.to_string())?;
        host.core
            .set_service_sharing(ServiceKind::SystemAudio, true)
            .map_err(|e| e.to_string())?;
        host.core
            .set_desktop_sharing(Grants {
                view: true,
                ..NOTHING
            })
            .map_err(|e| e.to_string())?;
        if params["motion"] == true {
            let desktop = self.motion.insert(Default::default());
            desktop.start(
                host,
                &json!({"script":"ticking","every_ms":33,"share_percent":80}),
            )?;
        }
        if params["camera"] == true {
            self.camera
                .insert(Default::default())
                .start(host, &json!({}))?;
        }
        self.audio = Some(audio);
        Ok(json!({}))
    }

    fn wait(&mut self, host: &Engine, what: &str, within: Duration) -> Result<Value, String> {
        if let Some(camera) = self.camera.as_mut() {
            if matches!(what, "sent" | "trace") {
                return camera.wait(host, what, within);
            }
        }
        if what != "packets" {
            return Err("unknown audio measurement".into());
        }
        let audio = self.audio.take().ok_or("already sent")?;
        let source = crate::lock(&audio.sources)
            .iter()
            .find(|(kind, _)| *kind == AudioKind::System)
            .map(|(_, source)| source.clone())
            .ok_or("open system audio first")?;
        let mut codec = encoder();
        let mut sent = Vec::new();
        let start = Instant::now();
        for index in 0..250 {
            if source.is_cancelled() || start.elapsed() >= within {
                return Err("audio measurement interrupted".into());
            }
            let encoded = packet(&mut codec);
            sent.push((encoded.sequence, clock::now_us()));
            source.publish(encoded).map_err(|e| e.to_string())?;
            std::thread::sleep(
                (start + Duration::from_millis((index + 1) * 20))
                    .saturating_duration_since(Instant::now()),
            );
        }
        Ok(json!(sent))
    }

    fn stop(&mut self, host: &Engine) {
        if let Some(mut camera) = self.camera.take() {
            camera.stop(host);
        }
        if let Some(mut desktop) = self.motion.take() {
            desktop.stop(host);
        }
        self.audio = None;
        for result in [
            host.core.set_desktop_sharing(NOTHING),
            host.core
                .set_service_sharing(ServiceKind::SystemAudio, false),
            host.core.set_audio_factory(None),
        ] {
            if let Err(error) = result {
                eprintln!("audio teardown failed: {error}");
            }
        }
    }
}
