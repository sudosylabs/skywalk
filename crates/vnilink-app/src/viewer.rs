// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Pictures from another computer, decoded for a window to draw.
//!
//! A [`DesktopViewer`] decodes a desktop service's stream and a [`CameraViewer`] a camera's,
//! each on a worker of its own, with this computer's decoder: VideoToolbox on macOS, VA-API
//! on Linux and Media Foundation on Windows for H.264, and the software decoders for the
//! other codecs the computers agreed on. The window takes the newest [`Picture`] when it
//! draws; older ones never pile up behind it. A stream that cannot be decoded stops its
//! viewer with a message. Stopping a viewer leaves its service open; closing the service, or
//! its connection ending, stops the viewer.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use vnilink::{Core, EncodedFrame, SessionPhase};
use vnilink_media::{ControllerOutput, ControllerVideo, RawFrame};

use crate::{FfiError, VnilinkCore};

#[cfg(target_os = "macos")]
type Decoder = vnilink_macos::MacDecoder;
#[cfg(target_os = "linux")]
type Decoder = vnilink_linux::LinuxDecoder;
#[cfg(windows)]
type Decoder = vnilink_windows::WindowsDecoder;

/// One decoded picture: BGRA rows, and the display it shows.
pub struct Picture {
    picture: RawFrame,
    display_id: u64,
    revision: u64,
    role: vnilink::FrameRole,
    timing: vnilink::FrameTiming,
    decoded: std::time::Instant,
    decode_us: u64,
    hardware: Option<bool>,
    recoveries: u64,
}

/// Immutable decoder storage, retained independently by each submitted scene.
#[cfg(target_os = "macos")]
pub type VideoSurface = objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>;

#[cfg(windows)]
pub type VideoSurface = windows_render::Win32::Graphics::Direct3D11::ID3D11Texture2D;

#[cfg(windows)]
type RendererDevice = windows_render::Win32::Graphics::Direct3D11::ID3D11Device;

/// The renderer replaces its device on recovery. Retain the lookup only,
/// never a process-wide reference to a particular device.
#[cfg(windows)]
static DEVICE: std::sync::OnceLock<fn() -> Option<RendererDevice>> = std::sync::OnceLock::new();

#[cfg(windows)]
pub fn set_renderer_device(lookup: fn() -> Option<RendererDevice>) {
    DEVICE.get_or_init(|| lookup);
}

#[cfg(windows)]
fn viewer_decoder() -> Decoder {
    use windows::core::Interface as _;
    use windows_render::core::Interface as _;
    let Some(device) = DEVICE.get().and_then(|lookup| lookup()) else {
        return Decoder::new();
    };
    // SAFETY: GPUI and the platform adapter bind the same ID3D11Device IID
    // with different windows-rs versions. Transfer one owned COM reference.
    let device =
        unsafe { windows::Win32::Graphics::Direct3D11::ID3D11Device::from_raw(device.into_raw()) };
    Decoder::on_device(device)
}

impl Picture {
    /// Decode a known H.264 picture on the workbench's current device.
    #[cfg(all(windows, feature = "test-probes"))]
    pub fn test_video_picture() -> Self {
        use vnilink_media::{EncodeParams, VideoDecoder, VideoEncoder};
        let raw = RawFrame::bgra(640, 480, 0, [14, 30, 180, 255].repeat(640 * 480)).unwrap();
        let mut encoder = vnilink_windows::WindowsEncoder::open(
            640,
            480,
            30,
            4_000_000,
            vnilink::YuvMatrix::Bt709,
        )
        .unwrap();
        let sample = encoder
            .encode(
                &raw,
                &EncodeParams {
                    force_keyframe: true,
                    recovery: false,
                    bitrate_bps: 4_000_000,
                    frame_rate: 30,
                },
            )
            .unwrap();
        let key = EncodedFrame::h264(true, 0, sample.bytes().to_vec()).unwrap();
        Self {
            picture: viewer_decoder().decode(&key).unwrap(),
            display_id: 0,
            revision: 0,
            role: vnilink::FrameRole::Changed,
            timing: Default::default(),
            decoded: std::time::Instant::now(),
            decode_us: 0,
            hardware: None,
            recoveries: 0,
        }
    }

    #[cfg(windows)]
    pub fn video_surface(&self) -> Option<VideoSurface> {
        use windows::core::Interface as _;
        use windows_render::core::Interface as _;
        let picture = self
            .picture
            .native_picture()?
            .as_any()
            .downcast_ref::<vnilink_windows::WindowsPicture>()?;
        // SAFETY: both bindings have the ID3D11Texture2D IID. The renderer
        // takes exactly the extra reference obtained by cloning.
        Some(unsafe { VideoSurface::from_raw(picture.texture().clone().into_raw()) })
    }

    #[cfg(target_os = "macos")]
    pub fn video_surface(&self) -> Option<VideoSurface> {
        let picture = self
            .picture
            .native_picture()?
            .as_any()
            .downcast_ref::<vnilink_macos::MacPicture>()?;
        let buffer = picture.pixel_buffer();
        if !buffer.is_backed_by_io_surface() {
            return None;
        }
        let ptr = std::ptr::NonNull::new(buffer.as_ptr().cast())?;
        // SAFETY: both bindings represent the same CoreVideo CVPixelBuffer.
        // The picture owns it throughout retain and no writer can reuse it.
        Some(unsafe { VideoSurface::retain(ptr) })
    }

    /// Diagnostic boundary only. GPU upload is earlier than physical scanout.
    pub fn record_upload(&self) {
        tracing::trace!(target:vnilink::trace::DECODE,
            role=?self.role, host_us=self.timing.host_us, queue_us=self.timing.queued_us,
            decode_us=self.decode_us, decode_to_upload_us=self.decoded.elapsed().as_micros() as u64,
            "picture uploaded");
    }

    /// The compositor accepted the draw. This timestamp is receiver-local.
    pub fn record_submission(&self, at: std::time::Instant) {
        let after_decode = at.saturating_duration_since(self.decoded).as_micros() as u64;
        tracing::trace!(target: vnilink::trace::DECODE, role = ?self.role,
            decode_to_submit_us = after_decode,
            queue_to_submit_us = u64::from(self.timing.queued_us) + self.decode_us + after_decode,
            "picture submitted");
    }

    /// The picture's size in pixels.
    pub fn size(&self) -> (u16, u16) {
        (self.picture.width(), self.picture.height())
    }
    /// Bytes from one row of the picture to the next; at least four per pixel.
    pub fn stride(&self) -> usize {
        self.picture.stride()
    }
    /// The picture's BGRA pixels, row after row.
    pub fn pixels(&self) -> &[u8] {
        self.picture.pixels()
    }
    /// Topology display id attested by the encoded frame. Zero means
    /// unstamped: the viewer must fence pointer input, never guess.
    pub fn display_id(&self) -> u64 {
        self.display_id
    }
    /// Topology revision the frame was captured under.
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// The other computer's cursor shape: premultiplied BGRA rows with no padding.
pub struct CursorImage {
    pub width: u16,
    pub height: u16,
    pub hotspot_x: u16,
    pub hotspot_y: u16,
    pub bgra: Vec<u8>,
}

/// Where the other computer's cursor is, when it comes apart from the picture.
pub struct CursorUpdate {
    pub x: i32,
    pub y: i32,
    pub visible: bool,
    /// A new shape, when it changed.
    pub image: Option<CursorImage>,
}

struct ViewerState {
    picture: Option<Arc<Picture>>,
    error: Option<String>,
}

/// The decoding worker a viewer owns.
struct Worker {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<ViewerState>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Worker {
    /// Decodes the frames `next` gives, while `alive` holds, keeping the newest picture;
    /// `report` hears how long each decode took, in microseconds.
    fn spawn(
        mut next: impl FnMut(Duration) -> Option<EncodedFrame> + Send + 'static,
        alive: impl Fn() -> bool + Send + 'static,
        report: impl Fn(u64) + Send + 'static,
    ) -> Result<Self, FfiError> {
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = (next, alive, report);
            Err(FfiError::Unsupported {
                message: "this computer has no video decoder".into(),
            })
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let state = Arc::new(Mutex::new(ViewerState {
                picture: None,
                error: None,
            }));
            let (worker_stop, worker_state) = (stop.clone(), state.clone());
            let decode = move || {
                #[cfg(windows)]
                let decoder = viewer_decoder();
                #[cfg(not(windows))]
                let decoder = Decoder::new();
                let mut decoder = ControllerVideo::new(decoder);
                while !worker_stop.load(Ordering::Acquire) && alive() {
                    let Some(frame) = next(Duration::from_millis(100)) else {
                        continue;
                    };
                    let began = std::time::Instant::now();
                    let result = decoder.push(&frame);
                    let finished = std::time::Instant::now();
                    let decode_us =
                        finished.duration_since(began).as_micros().min(5_000_000) as u64;
                    if frame.role != vnilink::FrameRole::Still
                        && matches!(&result, Ok(ControllerOutput::Decoded(_)))
                    {
                        report(decode_us);
                    }
                    match result {
                        Ok(ControllerOutput::Decoded(decoded)) => {
                            if !alive() {
                                break;
                            }
                            lock(&worker_state).picture = Some(Arc::new(Picture {
                                picture: decoded.frame,
                                display_id: decoded.display_id,
                                revision: decoded.revision,
                                role: decoded.role,
                                timing: decoded.timing,
                                decode_us,
                                decoded: finished,
                                hardware: decoded.hardware,
                                recoveries: decoded.recoveries,
                            }));
                        }
                        Ok(ControllerOutput::Skipped) => {}
                        Err(error) => {
                            tracing::warn!(
                                target: vnilink::trace::DECODE,
                                %error,
                                "the other computer's pictures could not be decoded"
                            );
                            lock(&worker_state).error = Some(
                                "The remote video could not be decoded. Reconnect to try again."
                                    .into(),
                            );
                            break;
                        }
                    }
                }
            };
            let thread = std::thread::Builder::new()
                .name("vnilink-viewer-decode".into())
                .spawn(decode)
                .map_err(|_| FfiError::Unsupported {
                    message: "the decoder's thread could not be started".into(),
                })?;
            Ok(Self {
                stop,
                state,
                thread: Mutex::new(Some(thread)),
            })
        }
    }

    fn take(&self) -> Option<Arc<Picture>> {
        lock(&self.state).picture.take()
    }

    fn clear(&self) {
        lock(&self.state).picture = None;
    }

    fn error(&self) -> Option<String> {
        lock(&self.state).error.clone()
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Stops decoding and waits for the worker, so not on a window's thread.
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = lock(&self.thread).take() {
            if thread.join().is_err() {
                tracing::warn!(target: vnilink::trace::DECODE, "a viewer's decoder panicked");
            }
        }
        self.clear();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Decodes one desktop service's pictures, and follows the cursor it sends apart from them.
pub struct DesktopViewer {
    presentation: Mutex<(Option<bool>, u64, u64)>,
    worker: Worker,
    desktop: Arc<vnilink::RemoteDesktopService>,
    cursor: Mutex<Option<Arc<vnilink::CursorState>>>,
}

impl DesktopViewer {
    pub fn submitted(&self, picture: &Picture, at: std::time::Instant) {
        picture.record_submission(at);
        let mut last = lock(&self.presentation);
        let sample = (
            picture.hardware,
            picture.recoveries,
            last.2 + u64::from(picture.role == vnilink::FrameRole::Still),
        );
        if *last != sample {
            if let Err(error) = self.desktop.report_presentation(
                sample.0.map(|hardware| !hardware),
                sample.1,
                sample.2,
            ) {
                tracing::debug!(target:vnilink::trace::DECODE,%error,"viewer feedback unavailable");
            } else {
                *last = sample;
            }
        }
    }

    pub fn separate_cursor(&self) -> bool {
        self.desktop
            .desktop_info()
            .is_ok_and(|info| info.separate_cursor)
    }

    /// The cursor, when it moved or changed since it was last asked for.
    pub fn poll_cursor(&self) -> Option<CursorUpdate> {
        if self.worker.stopped() {
            return None;
        }
        let current = self.desktop.cursor().ok()??;
        let mut previous = lock(&self.cursor);
        if previous
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &current))
        {
            return None;
        }
        let image = current
            .image
            .as_ref()
            .filter(|image| previous.as_ref().and_then(|old| old.image.as_ref()) != Some(image));
        let update = CursorUpdate {
            x: current.position.0,
            y: current.position.1,
            visible: current.visible,
            image: image.map(|image| CursorImage {
                width: image.width(),
                height: image.height(),
                hotspot_x: image.hotspot().0,
                hotspot_y: image.hotspot().1,
                bgra: image.pixels().to_vec(),
            }),
        };
        *previous = Some(current);
        Some(update)
    }

    /// Takes the newest picture, once.
    pub fn poll(&self) -> Option<Arc<Picture>> {
        if self.desktop.is_cancelled() {
            self.worker.clear();
            return None;
        }
        self.worker.take()
    }

    pub fn error(&self) -> Option<String> {
        self.worker.error()
    }

    /// Stops decoding; waits for the decoder's thread, so not on a window's thread.
    pub fn stop(&self) {
        self.worker.stop();
    }
}

/// Decodes a paired computer's camera, as [`DesktopViewer`] does its desktop.
pub struct CameraViewer {
    worker: Worker,
    camera: Arc<crate::CameraService>,
}

impl CameraViewer {
    /// Takes the newest picture, once.
    pub fn poll(&self) -> Option<Arc<Picture>> {
        if self.camera.is_cancelled() {
            self.worker.clear();
            return None;
        }
        self.worker.take()
    }

    pub fn error(&self) -> Option<String> {
        self.worker.error()
    }

    /// Stops decoding; waits for the decoder's thread, so not on a window's thread.
    pub fn stop(&self) {
        self.worker.stop();
    }
}

impl VnilinkCore {
    /// Decodes one service-owned desktop. Closing the service ends the viewer; stopping the
    /// viewer alone does not disconnect its owner or parent.
    pub fn desktop_viewer(
        &self,
        desktop: Arc<crate::services::DesktopService>,
    ) -> Result<DesktopViewer, FfiError> {
        if !desktop
            .core
            .upgrade()
            .is_some_and(|core| Arc::ptr_eq(&core, &self.inner))
        {
            return Err(FfiError::InvalidSetting {
                message: "Desktop belongs to another core".into(),
            });
        }
        let info = desktop
            .inner
            .desktop_info()
            .map_err(crate::error::map_error)?;
        let (connection, generation) = (info.service.connection_id, info.service.generation);
        if !current(&self.inner, connection, generation) {
            return Err(FfiError::InvalidSetting {
                message: "The desktop session is no longer active".into(),
            });
        }
        let desktop = desktop.inner.clone();
        let subscription = desktop.subscribe_video().map_err(crate::error::map_error)?;
        let core = Arc::clone(&self.inner);
        let (alive, reported) = (desktop.clone(), desktop.clone());
        let worker = Worker::spawn(
            move |wait| subscription.recv_timeout(wait),
            move || current(&core, connection, generation) && !alive.is_cancelled(),
            move |took| {
                // Adaptation runs owner-side in Core (`Adaptive::step`); the worker only
                // decodes and reports decode durations.
                vnilink::ignored!(
                    vnilink::trace::DECODE,
                    "a decode time for a closed service is not needed",
                    reported.report_decode_duration(took)
                );
            },
        )?;
        Ok(DesktopViewer {
            presentation: Mutex::default(),
            worker,
            desktop,
            cursor: Mutex::new(None),
        })
    }

    /// Decodes `camera`, a camera service this core opened, while its connection is active.
    pub fn camera_viewer(
        &self,
        camera: Arc<crate::CameraService>,
    ) -> Result<CameraViewer, FfiError> {
        let info = camera.info();
        let (connection, generation) = (info.connection_id, info.generation);
        if !current(&self.inner, connection, generation) {
            return Err(FfiError::InvalidSetting {
                message: "The camera's connection is no longer active".into(),
            });
        }
        let core = Arc::clone(&self.inner);
        let (frames, alive) = (camera.clone(), camera.clone());
        let worker = Worker::spawn(
            move |wait| frames.remote().recv_timeout(wait),
            move || current(&core, connection, generation) && !alive.is_cancelled(),
            |_| {},
        )?;
        Ok(CameraViewer { worker, camera })
    }
}

/// Whether connection `id` of `generation` is still the active one.
fn current(core: &Core, id: u64, generation: u64) -> bool {
    core.controller_session(id).ok().is_some_and(|s| {
        s.id == id && s.generation == generation && s.phase == SessionPhase::Active
    })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
