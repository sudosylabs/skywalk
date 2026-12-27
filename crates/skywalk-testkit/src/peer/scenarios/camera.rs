// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! `camera`: the agent shares a stand-in camera (`crate::camera`) and,
//! once the suite opens it, sends the pictures `params` ask for at a steady
//! rate, each stamped with the agent's clock when sent
//! (`EncodedFrame::timestamp_us`), so the suite times each picture's way
//! across on its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use skywalk::camera::{CameraEvent, CameraSource, HostCameraFactory};
use skywalk::{EncodedFrame, Grants, ServiceKind};

use super::{released, whole, Scenario, NOTHING};
use crate::camera::StandInCameras;
use crate::peer::clock;
use crate::Engine;

/// How long the last scenario's viewer may take to go.
const RELEASE_WAIT: Duration = Duration::from_secs(10);
/// How long the suite may take to open the camera.
const OPEN_WAIT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct CameraHost {
    stop: Arc<AtomicBool>,
    /// Sends the pictures; its result is how many it sent.
    sender: Option<JoinHandle<Result<u64, String>>>,
    trace: Arc<std::sync::Mutex<Option<Trace>>>,
}

impl Scenario for CameraHost {
    fn start(&mut self, host: &Engine, params: &Value) -> Result<Value, String> {
        let pictures = whole(params, "pictures", 1..=10_000, 150)?;
        let bytes = usize::try_from(whole(params, "bytes", 1..=4 * 1024 * 1024, 30 * 1024)?)
            .map_err(|error| error.to_string())?;
        let every = Duration::from_secs(1)
            / u32::try_from(whole(params, "fps", 1..=120, 30)?).unwrap_or(30);
        released(host, RELEASE_WAIT)?;
        let cameras = Arc::new(StandInCameras::default());
        host.core
            .set_camera_factory(Some(Arc::clone(&cameras) as Arc<dyn HostCameraFactory>))
            .map_err(|error| error.to_string())?;
        host.core
            .set_service_sharing(ServiceKind::Camera, true)
            .map_err(|error| error.to_string())?;
        host.core
            .set_desktop_sharing(Grants {
                view: true,
                ..NOTHING
            })
            .map_err(|error| error.to_string())?;
        self.stop = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&self.stop);
        let trace = self.trace.clone();
        self.sender = Some(std::thread::spawn(move || {
            let opened = Instant::now();
            let source = loop {
                if let Some(source) = crate::lock(&cameras.sources).last().cloned() {
                    break source;
                }
                if stop.load(Ordering::Acquire) || opened.elapsed() > OPEN_WAIT {
                    return Err("the suite never opened the camera".to_owned());
                }
                std::thread::sleep(Duration::from_millis(5));
            };
            *crate::lock(&trace) = Some(Trace::attach(&source)?);
            let started = Instant::now();
            for index in 0..pictures {
                if stop.load(Ordering::Acquire) {
                    return Ok(index);
                }
                // A keyframe every second, and whenever the host asks for
                // one, as the cameras' own encoders do.
                let keyframe = source.take_keyframe_request() || index % 30 == 0;
                let captured = Instant::now();
                let frame = EncodedFrame::h264(keyframe, clock::us_at(captured), vec![7; bytes])
                    .map_err(|error| error.to_string())?
                    .with_captured_at(captured);
                source.publish(frame).map_err(|error| error.to_string())?;
                let next = started + every * u32::try_from(index + 1).unwrap_or(u32::MAX);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
            Ok(pictures)
        }));
        Ok(json!({ "pictures": pictures }))
    }

    fn wait(&mut self, _host: &Engine, what: &str, within: Duration) -> Result<Value, String> {
        if what == "trace" {
            return crate::lock(&self.trace)
                .take()
                .ok_or("no camera trace")?
                .finish();
        }
        if what != "sent" {
            return Err(format!("the camera scenario cannot wait for {what:?}"));
        }
        let started = Instant::now();
        while self
            .sender
            .as_ref()
            .is_some_and(|sender| !sender.is_finished())
        {
            if started.elapsed() > within {
                return Err(format!(
                    "the pictures were not all sent within {} s",
                    within.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let sender = self.sender.take().ok_or("the camera scenario sends once")?;
        let sent = sender
            .join()
            .map_err(|_| "the camera's sender panicked".to_owned())??;
        Ok(json!({ "sent": sent }))
    }

    fn stop(&mut self, host: &Engine) {
        self.stop.store(true, Ordering::Release);
        if let Some(sender) = self.sender.take() {
            let _ = sender.join();
        }
        for result in [
            host.core.set_desktop_sharing(NOTHING),
            host.core.set_service_sharing(ServiceKind::Camera, false),
            host.core.set_camera_factory(None),
        ] {
            if let Err(error) = result {
                eprintln!("the agent could not stop sharing: {error}");
            }
        }
    }
}

/// Export after the measurement, so collecting telemetry cannot keep a
/// sleeping path awake. Times are on the agent's monotonic clock.
pub(super) struct Trace {
    source: Arc<CameraSource>,
    events: std::sync::mpsc::Receiver<(Instant, CameraEvent)>,
}

impl Trace {
    pub(super) fn attach(source: &Arc<CameraSource>) -> Result<Self, String> {
        Ok(Self {
            source: source.clone(),
            events: source.trace_camera().ok_or("camera already traced")?,
        })
    }

    pub(super) fn finish(self) -> Result<Value, String> {
        let events: Vec<_> = self.events.try_iter().take(CameraSource::TRACE_CAPACITY).map(|(at,event)| {
            let at = clock::us_at(at);
            match event {
                CameraEvent::Published { stamp, captured, bytes, keyframe, waiting } =>
                    json!({"publish_us":at,"stamp":stamp,"capture_us":captured.map(clock::us_at),"bytes":bytes,"key":keyframe,"waiting":waiting}),
                CameraEvent::Refresh => json!({"refresh_us":at}),
                CameraEvent::Writing {stamp,sequence,queue_us,outstanding} =>
                    json!({"writing_us":at,"stamp":stamp,"seq":sequence,"queue_us":queue_us,"outstanding":outstanding}),
                CameraEvent::Written {sequence} => json!({"written_us":at,"seq":sequence}),
                CameraEvent::Feedback {sequence,outstanding} =>
                    json!({"ack_us":at,"seq":sequence,"outstanding":outstanding}),
            }
        }).collect();
        let counts = self.source.camera_counts();
        if counts.missed_events != 0 {
            return Err("camera trace exceeded its event capacity".into());
        }
        Ok(json!({"counts":counts,"events":events}))
    }
}
