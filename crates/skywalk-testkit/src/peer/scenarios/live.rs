// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A single owner-selected camera for one paired measurement. The peer
//! sees an alias and cannot choose a different device, size or frame rate.

use serde_json::{json, Value};
use skywalk::{
    camera::{CameraBackend, CameraConfig, CameraDevice, HostCameraFactory},
    BackendStartup, Error, ServiceKind,
};
use std::{
    sync::{mpsc, Arc, Mutex},
    thread::JoinHandle,
    time::Duration,
};

use super::{camera::Trace, released, Scenario};
use crate::{
    camera::{config, CAMERA_NAME},
    lock, Engine,
};

use crate::peer::agent::CameraRun;

#[derive(Clone)]
pub(crate) struct LiveCamera {
    camera: Arc<Selected>,
}

struct Selected {
    run: CameraRun,
    // Consumed by the first attempt, including a failed startup.
    device: Mutex<Option<(String, Arc<dyn HostCameraFactory>)>>,
    capture: Mutex<Option<Capture>>,
}

struct Capture {
    trace: Option<Trace>,
    stop: mpsc::Sender<()>,
    timer: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.timer.take() {
            let _ = worker.join();
        }
    }
}

impl LiveCamera {
    pub(crate) fn new(id: String, factory: Arc<dyn HostCameraFactory>, run: CameraRun) -> Self {
        Self {
            camera: Arc::new(Selected {
                run,
                device: Mutex::new(Some((id, factory))),
                capture: Mutex::new(None),
            }),
        }
    }
}

pub fn request() -> CameraConfig {
    CameraConfig {
        width: 1280,
        height: 720,
        ..config()
    }
}

impl HostCameraFactory for Selected {
    fn devices(&self) -> Result<Vec<CameraDevice>, Error> {
        Ok(vec![CameraDevice {
            id: request().device_id,
            name: CAMERA_NAME.into(),
        }])
    }

    fn open(
        &self,
        requested: CameraConfig,
        startup: BackendStartup,
    ) -> Result<CameraBackend, Error> {
        self.open_for_stream(requested, startup, skywalk::camera::CameraStart::Standard)
    }
    fn open_for_stream(
        &self,
        requested: CameraConfig,
        startup: BackendStartup,
        start: skywalk::camera::CameraStart,
    ) -> Result<CameraBackend, Error> {
        if requested != request() {
            return Err(Error::Unsupported("camera probe configuration"));
        }
        let (id, factory) = lock(&self.device).take().ok_or(Error::Busy)?;
        let mut backend = factory.open_for_stream(
            CameraConfig {
                device_id: id,
                ..requested.clone()
            },
            startup,
            start,
        )?;
        backend.config.device_id = requested.device_id;
        let source = backend.source.clone();
        let trace = Trace::attach(&source).map_err(|_| Error::Busy)?;
        let (stop, closed) = mpsc::channel();
        // Bound actual capture independently of the peer and agent idle limit.
        let limit = self.run.limit();
        let timer = std::thread::Builder::new()
            .name("camera-probe-limit".into())
            .spawn(move || {
                let _ = closed.recv_timeout(limit);
                source.close();
            })
            .map_err(|_| Error::Unsupported("camera probe timer"))?;
        *lock(&self.capture) = Some(Capture {
            trace: Some(trace),
            stop,
            timer: Some(timer),
        });
        Ok(backend)
    }
}

impl Scenario for LiveCamera {
    fn start(&mut self, host: &Engine, _: &Value) -> Result<Value, String> {
        released(host, Duration::from_secs(10))?;
        host.core
            .set_camera_factory(Some(self.camera.clone()))
            .map_err(|e| e.to_string())?;
        host.core
            .set_service_sharing(ServiceKind::Camera, true)
            .map_err(|e| e.to_string())?;
        Ok(json!({"seconds": self.camera.run.duration().as_secs()}))
    }

    fn wait(&mut self, _: &Engine, what: &str, _: Duration) -> Result<Value, String> {
        if what != "trace" {
            return Err("only a camera trace is available".into());
        }
        let mut capture = lock(&self.camera.capture)
            .take()
            .ok_or("no camera capture")?;
        let trace = capture.trace.take().ok_or("no camera trace")?;
        drop(capture);
        trace.finish()
    }

    fn stop(&mut self, host: &Engine) {
        drop(lock(&self.camera.device).take());
        drop(lock(&self.camera.capture).take());
        for result in [
            host.core.set_service_sharing(ServiceKind::Camera, false),
            host.core.set_camera_factory(None),
        ] {
            if let Err(error) = result {
                eprintln!("camera teardown failed: {error}");
            }
        }
    }
}
