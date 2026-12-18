// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Native capture callbacks and independently owned encoded camera streams.
use crate::{error::map_error, FfiEncodedFrame, FfiError, FfiServiceInfo, SkywalkCore};
use std::sync::Arc;

/// The camera setting value that offers every camera.
pub const ALL_CAMERAS: &str = "skywalk:all-cameras";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiCameraDevice {
    pub id: String,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiCameraConfig {
    pub device_id: String,
    pub width: u16,
    pub height: u16,
    pub fps: u16,
}
impl From<FfiCameraConfig> for skywalk::camera::CameraConfig {
    fn from(c: FfiCameraConfig) -> Self {
        Self {
            device_id: c.device_id,
            width: c.width,
            height: c.height,
            fps: c.fps,
        }
    }
}
impl From<skywalk::camera::CameraConfig> for FfiCameraConfig {
    fn from(c: skywalk::camera::CameraConfig) -> Self {
        Self {
            device_id: c.device_id,
            width: c.width,
            height: c.height,
            fps: c.fps,
        }
    }
}
/// Called on background workers. Capture/OS consent belongs to the native
/// provider; do not call Core inside these callbacks. Open returns a fresh source.
pub trait CameraProvider: Send + Sync {
    fn devices(&self) -> Result<Vec<FfiCameraDevice>, FfiError>;
    fn start_capture(
        &self,
        requested: FfiCameraConfig,
        startup: Arc<BackendStartup>,
    ) -> Result<Arc<CameraSource>, FfiError>;
}
/// Poll while acquiring the native camera. Cancellation/deadline applies only
/// to startup; use CameraSource.is_cancelled after Open succeeds.
pub struct BackendStartup {
    pub(crate) inner: skywalk::BackendStartup,
}

impl BackendStartup {
    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    pub fn check(&self) -> Result<(), FfiError> {
        self.inner.check().map_err(map_error)
    }
}
pub struct CameraSource {
    config: skywalk::camera::CameraConfig,
    inner: Arc<skywalk::camera::CameraSource>,
}

impl CameraSource {
    pub fn new(config: FfiCameraConfig) -> Result<Arc<Self>, FfiError> {
        let config: skywalk::camera::CameraConfig = config.into();
        config.validate().map_err(map_error)?;
        Ok(Arc::new(Self {
            config,
            inner: skywalk::camera::CameraSource::new(),
        }))
    }
    pub fn publish(&self, frame: FfiEncodedFrame) -> Result<(), FfiError> {
        let frame = skywalk::EncodedFrame::h264(frame.keyframe, frame.timestamp_us, frame.payload)
            .map_err(map_error)?;
        self.inner.publish(frame).map_err(map_error)
    }
    pub fn take_keyframe_request(&self) -> bool {
        self.inner.take_keyframe_request()
    }
    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    pub fn fail(&self) {
        self.inner.fail();
    }
    pub fn close(&self) {
        self.inner.close();
    }
}
struct NativeCamera(Box<dyn CameraProvider>);

/// Keep system permission failures distinct without forwarding a provider's
/// private device names or native messages across the connection.
fn camera_error(error: FfiError, operation: &'static str) -> skywalk::Error {
    match error {
        FfiError::SystemRefused { .. } => skywalk::Error::SystemRefused(operation),
        FfiError::Busy => skywalk::Error::Busy,
        _ => skywalk::Error::Unsupported(operation),
    }
}

impl skywalk::camera::HostCameraFactory for NativeCamera {
    fn devices(&self) -> Result<Vec<skywalk::camera::CameraDevice>, skywalk::Error> {
        self.0
            .devices()
            .map(|devices| {
                devices
                    .into_iter()
                    .map(|d| skywalk::camera::CameraDevice {
                        id: d.id,
                        name: d.name,
                    })
                    .collect()
            })
            .map_err(|error| camera_error(error, "native camera enumeration"))
    }
    fn open(
        &self,
        requested: skywalk::camera::CameraConfig,
        startup: skywalk::BackendStartup,
    ) -> Result<skywalk::camera::CameraBackend, skywalk::Error> {
        startup.check()?;
        let source = self
            .0
            .start_capture(
                requested.into(),
                Arc::new(BackendStartup {
                    inner: startup.clone(),
                }),
            )
            .map_err(|error| camera_error(error, "native camera capture"))?;
        if let Err(error) = startup.check() {
            source.inner.close();
            return Err(error);
        }
        if source.inner.is_cancelled() {
            return Err(skywalk::Error::NoSession);
        }
        skywalk::camera::CameraBackend::new(source.config.clone(), source.inner.clone())
    }
}
pub struct CameraService {
    inner: skywalk::RemoteCameraService,
}

impl CameraService {
    pub fn info(&self) -> FfiServiceInfo {
        self.inner.info().clone().into()
    }
    pub fn config(&self) -> FfiCameraConfig {
        self.inner.config().into()
    }
    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    pub fn poll(&self) -> Option<FfiEncodedFrame> {
        self.inner.try_recv().map(Into::into)
    }
    pub fn lagged(&self) -> u64 {
        self.inner.lagged()
    }
    /// Whether the other computer lets this one record its camera now.
    pub fn recording_allowed(&self) -> bool {
        self.inner.recording_allowed()
    }
    pub(crate) fn remote(&self) -> &skywalk::RemoteCameraService {
        &self.inner
    }
    /// Why the stream ended, once, after the frames sent before the end.
    pub fn take_end(&self) -> Option<FfiCameraEnd> {
        self.inner.take_end().map(Into::into)
    }
    pub fn close(&self) {
        self.inner.close();
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfiCameraEnd {
    Stopped,
    Unavailable,
    Withdrawn,
    Lost,
}
impl From<skywalk::camera::CameraEnd> for FfiCameraEnd {
    fn from(end: skywalk::camera::CameraEnd) -> Self {
        match end {
            skywalk::camera::CameraEnd::Stopped => Self::Stopped,
            skywalk::camera::CameraEnd::Unavailable => Self::Unavailable,
            skywalk::camera::CameraEnd::Withdrawn => Self::Withdrawn,
            skywalk::camera::CameraEnd::Lost => Self::Lost,
        }
    }
}

impl SkywalkCore {
    pub fn install_camera_provider(
        &self,
        provider: Box<dyn CameraProvider>,
    ) -> Result<(), FfiError> {
        self.inner
            .set_camera_factory(Some(Arc::new(NativeCamera(provider))))
            .map_err(map_error)
    }
    /// Offers no camera. Where this computer has a camera backend, paired
    /// computers read Camera as turned off rather than missing.
    pub fn disable_camera(&self) -> Result<(), FfiError> {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let result = self.inner.turn_off_camera();
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let result = self.inner.set_camera_factory(None);
        result.map_err(map_error)
    }
    pub fn remote_camera_devices(
        &self,
        connection_id: u64,
        generation: u64,
    ) -> Result<Vec<FfiCameraDevice>, FfiError> {
        self.inner
            .remote_camera_devices(connection_id, generation)
            .map(|ds| {
                ds.into_iter()
                    .map(|d| FfiCameraDevice {
                        id: d.id,
                        name: d.name,
                    })
                    .collect()
            })
            .map_err(map_error)
    }
    pub fn open_camera_service(
        &self,
        id: u64,
        generation: u64,
        config: FfiCameraConfig,
    ) -> Result<Arc<CameraService>, FfiError> {
        self.inner
            .open_camera_service(id, generation, config.into())
            .map(|inner| Arc::new(CameraService { inner }))
            .map_err(map_error)
    }
}

impl SkywalkCore {
    /// Local device metadata. Does not request consent or start capture.
    pub fn native_camera_devices(&self) -> Result<Vec<FfiCameraDevice>, FfiError> {
        #[cfg(target_os = "macos")]
        let result = skywalk_macos::camera_devices();
        #[cfg(target_os = "linux")]
        let result = skywalk_linux::camera_devices();
        #[cfg(windows)]
        let result = skywalk_windows::camera_devices();
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let result: Result<Vec<skywalk::camera::CameraDevice>, skywalk::Error> =
            Err(skywalk::Error::Unsupported("native camera backend"));
        result
            .map(|devices| {
                devices
                    .into_iter()
                    .map(|d| FfiCameraDevice {
                        id: d.id,
                        name: d.name,
                    })
                    .collect()
            })
            .map_err(map_error)
    }
    /// Opt-in selection made locally, never camera selection by an unapproved
    /// remote ID. `skywalk:all-cameras` offers every camera, including one
    /// connected later. macOS OS consent must already have been granted.
    pub fn enable_native_camera(&self, approved_device_ids: Vec<String>) -> Result<(), FfiError> {
        match Self::native_camera_factory(approved_device_ids) {
            Ok(factory) => self
                .inner
                .set_camera_factory(Some(factory))
                .map_err(map_error),
            Err(error) => {
                // A failed change must not leave the previous camera exposed.
                self.disable_camera()?;
                Err(error)
            }
        }
    }

    fn native_camera_factory(
        approved_device_ids: Vec<String>,
    ) -> Result<Arc<dyn skywalk::camera::HostCameraFactory>, FfiError> {
        let all = approved_device_ids.iter().any(|id| id == ALL_CAMERAS);
        if all && approved_device_ids.len() != 1 {
            return Err(map_error(skywalk::Error::InvalidSetting(
                "all cameras cannot be combined with explicit cameras",
            )));
        }
        let approved_device_ids = if all {
            skywalk::camera::CameraApproval::All
        } else {
            skywalk::camera::CameraApproval::Only(approved_device_ids)
        };
        #[cfg(target_os = "macos")]
        let factory =
            skywalk_macos::MacCameraFactory::new(approved_device_ids).map_err(map_error)?;
        #[cfg(target_os = "linux")]
        let factory =
            skywalk_linux::LinuxCameraFactory::new(approved_device_ids).map_err(map_error)?;
        #[cfg(windows)]
        let factory =
            skywalk_windows::WindowsCameraFactory::new(approved_device_ids).map_err(map_error)?;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            Ok(Arc::new(factory))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = approved_device_ids;
            Err(map_error(skywalk::Error::Unsupported(
                "native camera backend",
            )))
        }
    }
}
