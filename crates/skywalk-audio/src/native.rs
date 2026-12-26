// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Explicit-device native PCM I/O. Enumeration does not open a device. No
//! fallback to the default microphone after unplug or failed authorization.
use crate::pace::{Pace, PaceStep};
use crate::playout::{Frame, PlaybackGate, Playout, MAX_AGE};
use crate::{AudioEncoder, AudioPacket, AudioResampler, Error, Format, FRAME_SAMPLES, SAMPLE_RATE};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceDirection {
    Input,
    Output,
    Loopback,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub direction: DeviceDirection,
}

fn host() -> Result<cpal::Host, Error> {
    #[cfg(target_os = "linux")]
    {
        cpal::host_from_id(cpal::HostId::PulseAudio)
            .map_err(|_| Error::DeviceStage("connect PulseAudio"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(cpal::default_host())
    }
}
/// Resolve the OS-selected endpoint without activating it. Linux system audio
/// follows the monitor of the default sink; Windows uses that render endpoint.
pub fn default_device_id(direction: DeviceDirection) -> Result<Option<String>, Error> {
    let host = host()?;
    let selected = match direction {
        DeviceDirection::Input => host.default_input_device(),
        DeviceDirection::Output => host.default_output_device(),
        DeviceDirection::Loopback => {
            #[cfg(target_os = "linux")]
            {
                let cpal::platform::HostInner::PulseAudio(pulse) = host.as_inner() else {
                    return Ok(None);
                };
                pulse.default_loopback_device().map(Into::into)
            }
            #[cfg(target_os = "windows")]
            {
                host.default_output_device()
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            {
                None
            }
        }
    };
    selected
        .map(|device| {
            device
                .id()
                .map(|id| id.to_string())
                .map_err(|_| Error::Device)
        })
        .transpose()
}

pub fn audio_devices() -> Result<Vec<AudioDevice>, Error> {
    let host = host()?;
    let mut result = Vec::new();
    for device in host.devices().map_err(|_| Error::Device)?.take(128) {
        let Ok(id) = device.id() else { continue };
        let Ok(description) = device.description() else {
            continue;
        };
        let id = id.to_string();
        if id.is_empty() || id.len() > 512 {
            continue;
        }
        let name: String = description.name().chars().take(256).collect();
        if device.supports_input() && description.direction() != cpal::DeviceDirection::Output {
            result.push(AudioDevice {
                id: id.clone(),
                name: name.clone(),
                direction: if device.is_loopback_source() {
                    DeviceDirection::Loopback
                } else {
                    DeviceDirection::Input
                },
            });
        }
        if device.supports_output() {
            result.push(AudioDevice {
                id: id.clone(),
                name: name.clone(),
                direction: DeviceDirection::Output,
            });
            #[cfg(target_os = "windows")]
            result.push(AudioDevice {
                id,
                name,
                direction: DeviceDirection::Loopback,
            });
        }
    }
    Ok(result)
}
fn device(id: &str) -> Result<cpal::Device, Error> {
    if id.is_empty() || id.len() > 512 {
        return Err(Error::Device);
    }
    let parsed = id
        .parse()
        .map_err(|_| Error::DeviceStage("parse selected ID"))?;
    host()?
        .device_by_id(&parsed)
        .ok_or(Error::DeviceStage("find selected ID"))
}
/// The format a device of `channels` exchanges: mono for one channel, and
/// stereo for two or more, which are mixed down or written to front left and
/// right. WASAPI orders wider layouts front left, front right, centre, LFE,
/// then left/right pairs of surround channels.
fn format(channels: u16) -> Result<Format, Error> {
    match channels {
        0 => Err(Error::InvalidFormat),
        1 => Ok(Format::Mono),
        _ => Ok(Format::Stereo),
    }
}
const SURROUND_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// Left and right of one frame of `channels` samples, read through `sample`.
/// Centre and surround channels join at -3 dB, LFE is left out, and the sum
/// is scaled so a full-scale frame stays within full scale.
fn downmix(channels: usize, sample: impl Fn(usize) -> f32) -> (f32, f32) {
    match channels {
        1 => (sample(0), sample(0)),
        2 => (sample(0), sample(1)),
        _ => {
            let mut left = sample(0);
            let mut right = sample(1);
            let mut gain = 1.0;
            let centre = sample(2) * SURROUND_GAIN;
            left += centre;
            right += centre;
            gain += SURROUND_GAIN;
            // Index 3 is LFE; pairs follow from index 4.
            let mut pair = 4;
            while pair < channels {
                left += sample(pair) * SURROUND_GAIN;
                if pair + 1 < channels {
                    right += sample(pair + 1) * SURROUND_GAIN;
                }
                gain += SURROUND_GAIN;
                pair += 2;
            }
            (left / gain, right / gain)
        }
    }
}
/// Single capture worker. Only the worker registers itself. The audio
/// callback never locks a mutex, allocates a token or waits for the worker.
#[derive(Default)]
struct InputWake {
    thread: std::sync::OnceLock<std::thread::Thread>,
    waiting: AtomicBool,
}

impl InputWake {
    fn signal(&self) {
        if self.waiting.swap(false, Ordering::AcqRel) {
            if let Some(thread) = self.thread.get() {
                thread.unpark();
            }
        }
    }

    fn wait(&self, limit: Duration, ready: impl FnOnce() -> bool) {
        let worker = self.thread.get_or_init(std::thread::current);
        if worker.id() != std::thread::current().id() {
            // A capture moved to another thread can still poll it.
            if !ready() {
                std::thread::sleep(limit);
            }
            return;
        }
        // Announce before checking the ring. A callback before this exchange
        // is visible to the check. A later one leaves a token even if the
        // thread has not reached park yet.
        self.waiting.swap(true, Ordering::AcqRel);
        if !ready() {
            std::thread::park_timeout(limit);
        }
        self.waiting.store(false, Ordering::Release);
    }
}

struct Buffer {
    input: InputWake,
    failed: AtomicBool,
    failure_reason: AtomicU64,
    underruns: AtomicU64,
    /// Callbacks a capture dropped because the ring had no room for them.
    overruns: AtomicU64,
    /// Input discontinuities reported by the audio backend itself.
    device_overruns: AtomicU64,
    /// Samples an output waits for before it plays, at the start and after
    /// running dry, so resumed sound does not stutter.
    prime: AtomicUsize,
}
impl Buffer {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            input: InputWake::default(),
            failed: AtomicBool::new(false),
            failure_reason: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            device_overruns: AtomicU64::new(0),
            prime: AtomicUsize::new(0),
        })
    }

    fn capture_error(&self, kind: cpal::ErrorKind) {
        // WASAPI can flag a gap and deliver the next buffer in the same
        // callback. Keep consuming that stream without reopening any device.
        if kind == cpal::ErrorKind::Xrun {
            self.device_overruns.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.failure_reason.store(1, Ordering::Relaxed);
        self.failed.store(true, Ordering::Release);
        self.input.signal();
    }
}

fn capture_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    output: Format,
    mut producer: rtrb::Producer<f32>,
    buffer: Arc<Buffer>,
) -> Result<cpal::Stream, Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let native_channels = config.channels as usize;
    let mut config = config;
    config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate / 100);
    let failure = buffer.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                if buffer.failed.load(Ordering::Acquire) {
                    return;
                }
                let needed = data.len() / native_channels * output.channels();
                if !data.len().is_multiple_of(native_channels) {
                    buffer.failure_reason.store(3, Ordering::Relaxed);
                    buffer.failed.store(true, Ordering::Release);
                    return;
                }
                if needed > producer.slots() {
                    // The consumer stalled for longer than the ring holds. A
                    // scheduling hiccup loses these samples; it does not end
                    // the capture.
                    buffer.overruns.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                for frame in data.chunks_exact(native_channels) {
                    let (left, right) =
                        downmix(native_channels, |channel| frame[channel].to_sample::<f32>());
                    if !left.is_finite() || !right.is_finite() {
                        buffer.failed.store(true, Ordering::Release);
                        return;
                    }
                    // The ring was checked for room for the whole callback above;
                    // this real-time thread neither locks nor records.
                    if output == Format::Mono {
                        let pushed = producer.push(((left + right) * 0.5).clamp(-1.0, 1.0));
                        debug_assert!(pushed.is_ok(), "the ring had room for the callback");
                    } else {
                        let left = producer.push(left.clamp(-1.0, 1.0));
                        let right = producer.push(right.clamp(-1.0, 1.0));
                        debug_assert!(
                            left.is_ok() && right.is_ok(),
                            "the ring had room for the callback"
                        );
                    }
                }
                buffer.input.signal();
            },
            move |error| failure.capture_error(error.kind()),
            Some(Duration::from_secs(5)),
        )
        .map_err(|_| Error::DeviceStage("build native stream"))
}

pub struct NativeCapture {
    // Drop stream before callback queue and codec; CPAL stops native callbacks.
    _stream: cpal::Stream,
    buffer: Arc<Buffer>,
    consumer: rtrb::Consumer<f32>,
    resampler: AudioResampler,
    remainder: VecDeque<f32>,
    encoder: AudioEncoder,
    format: Format,
}
impl NativeCapture {
    /// Callbacks dropped because the consumer left the ring full.
    pub fn overruns(&self) -> u64 {
        self.buffer.overruns.load(Ordering::Relaxed)
    }

    /// Capture gaps reported by the device before samples reach the ring.
    pub fn device_overruns(&self) -> u64 {
        self.buffer.device_overruns.load(Ordering::Relaxed)
    }

    /// Caller must check local source approval and OS microphone authorization
    /// before calling. Loopback uses the selected PulseAudio sink monitor on
    /// Linux or the WASAPI render endpoint on Windows.
    pub fn open(
        id: &str,
        direction: DeviceDirection,
        output: Format,
        voice: bool,
    ) -> Result<Self, Error> {
        if direction == DeviceDirection::Output {
            return Err(Error::Device);
        }
        #[cfg(target_os = "macos")]
        if direction == DeviceDirection::Loopback {
            return Err(Error::Device);
        }
        let device = device(id)?;
        #[cfg(target_os = "linux")]
        if (direction == DeviceDirection::Loopback) != device.is_loopback_source() {
            return Err(Error::Device);
        }
        let config = if cfg!(target_os = "windows") && direction == DeviceDirection::Loopback {
            device.default_output_config()
        } else {
            device.default_input_config()
        }
        .map_err(|_| Error::DeviceStage("input configuration"))?;
        format(config.channels())?;
        let rate = config.sample_rate();
        let resampler = AudioResampler::new(rate, SAMPLE_RATE, output, (rate / 100) as usize)?;
        let encoder = AudioEncoder::new(output, voice)?;
        // At most 100 ms of PCM at the actual native rate.
        let buffer = Buffer::new();
        let (producer, consumer) = rtrb::RingBuffer::new((rate / 10) as usize * output.channels());
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => {
                capture_stream::<f32>(&device, config.config(), output, producer, buffer.clone())?
            }
            cpal::SampleFormat::I16 => {
                capture_stream::<i16>(&device, config.config(), output, producer, buffer.clone())?
            }
            cpal::SampleFormat::I32 => {
                capture_stream::<i32>(&device, config.config(), output, producer, buffer.clone())?
            }
            cpal::SampleFormat::U16 => {
                capture_stream::<u16>(&device, config.config(), output, producer, buffer.clone())?
            }
            _ => return Err(Error::InvalidFormat),
        };
        stream
            .play()
            .map_err(|_| Error::DeviceStage("start capture"))?;
        Ok(Self {
            _stream: stream,
            buffer,
            consumer,
            resampler,
            remainder: VecDeque::with_capacity(4 * FRAME_SAMPLES * output.channels()),
            encoder,
            format: output,
        })
    }
    /// After an empty poll, wait on the dedicated capture worker for
    /// another native callback. Wakeups can be spurious. The timeout keeps
    /// cancellation and device failure observable even on a silent stream.
    pub fn wait_for_input(&self, limit: Duration) {
        self.buffer.input.wait(limit, || {
            self.buffer.failed.load(Ordering::Acquire)
                || self.consumer.slots() >= self.resampler.input_samples()
        });
    }

    pub fn next_packet(&mut self) -> Result<Option<AudioPacket>, Error> {
        if self.buffer.failed.load(Ordering::Acquire) {
            return Err(Error::DeviceStage(
                match self.buffer.failure_reason.load(Ordering::Relaxed) {
                    2 => "capture callback contention",
                    3 => "capture PCM overrun",
                    _ => "native stream callback",
                },
            ));
        }
        let count = FRAME_SAMPLES * self.format.channels();
        while self.remainder.len() < count {
            let needed = self.resampler.input_samples();
            if self.consumer.slots() < needed {
                return Ok(None);
            }
            let input: Vec<_> = (0..needed).map(|_| self.consumer.pop().unwrap()).collect();
            self.remainder.extend(self.resampler.process(&input)?);
        }
        let pcm: Vec<_> = self.remainder.drain(..count).collect();
        Ok(Some(self.encoder.encode(&pcm)?))
    }
}

#[derive(Default)]
struct OutputTiming {
    gate: Arc<PlaybackGate>,
    expired: AtomicU64,
    age_us: AtomicU64,
    device_us: AtomicU64,
}

/// Plays the ring's mono or stereo samples. A device with more channels
/// gets them on front left and right, and silence on the others.
fn output_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    played: Format,
    consumer: rtrb::Consumer<Frame>,
    timing: Arc<OutputTiming>,
    buffer: Arc<Buffer>,
) -> Result<cpal::Stream, Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let failure = buffer.clone();
    let device_channels = usize::from(config.channels);
    let played = played.channels();
    let mut config = config;
    config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate / 100);
    let mut playout = Playout::new(consumer);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                data.fill(T::EQUILIBRIUM);
                if data.is_empty() {
                    return;
                }
                let stamp = info.timestamp();
                let estimate = stamp.playback.checked_duration_since(stamp.callback);
                timing.device_us.store(
                    estimate.map_or(0, |v| v.as_micros() as u64 + 1),
                    Ordering::Relaxed,
                );
                let result = playout.render(
                    Instant::now(),
                    timing.gate.boundary(),
                    buffer.prime.load(Ordering::Relaxed),
                    data.len() / device_channels,
                    |index, frame| {
                        for channel in 0..played {
                            data[index * device_channels + channel] =
                                T::from_sample(frame[channel]);
                        }
                    },
                );
                timing.age_us.store(
                    result.age.map_or(0, |v| v.as_micros() as u64 + 1),
                    Ordering::Relaxed,
                );
                if result.expired != 0 {
                    timing.expired.fetch_add(result.expired, Ordering::Relaxed);
                }
                if result.underrun {
                    buffer.underruns.fetch_add(1, Ordering::Relaxed);
                }
            },
            move |_| {
                failure.failure_reason.store(1, Ordering::Relaxed);
                failure.failed.store(true, Ordering::Release);
            },
            Some(Duration::from_secs(5)),
        )
        .map_err(|_| Error::DeviceStage("build native stream"))
}
/// How an output is keeping up, for the engine's log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputHealth {
    /// Sound queued ahead of the device.
    pub queued_ms: f64,
    /// What the output aims to keep queued.
    pub target_ms: f64,
    /// The speed change now applied, in parts per million.
    pub ppm: f64,
    /// Times the device ran dry.
    pub underruns: u64,
    /// Blocks dropped to catch up.
    pub dropped: u64,
    pub expired_frames: u64,
    /// Age of the first frame rendered by the latest callback, from local receipt.
    pub receiver_age_ms: Option<f64>,
    /// Backend estimate, not a physical speaker measurement.
    pub device_estimate_ms: Option<f64>,
}

/// Plays decoded blocks as they come, paced by the device's clock: one
/// queue, kept near a small target by [`Pace`].
pub struct NativeOutput {
    _stream: cpal::Stream,
    buffer: Arc<Buffer>,
    resampler: AudioResampler,
    producer: rtrb::Producer<Frame>,
    staging: Vec<Frame>,
    timing: Arc<OutputTiming>,
    boundary: Option<Instant>,
    capacity: usize,
    input_format: Format,
    output_format: Format,
    pace: Pace,
    ppm: f64,
    dropped: u64,
    per_ms: f64,
}
impl NativeOutput {
    pub fn open(id: &str, input: Format) -> Result<Self, Error> {
        Self::open_with_gate(id, input, Arc::default())
    }
    pub fn open_with_gate(id: &str, input: Format, gate: Arc<PlaybackGate>) -> Result<Self, Error> {
        let timing = Arc::new(OutputTiming {
            gate,
            ..Default::default()
        });
        let device = device(id)?;
        let config = device.default_output_config().map_err(|_| Error::Device)?;
        let output = format(config.channels())?;
        let rate = config.sample_rate();
        let resampler = AudioResampler::new(SAMPLE_RATE, rate, output, FRAME_SAMPLES)?;
        // Room for the largest target and the margin above it.
        let capacity = (rate / 5) as usize;
        let (producer, consumer) = rtrb::RingBuffer::new(capacity);
        let buffer = Buffer::new();
        let pace = Pace::new(rate, 1);
        buffer.prime.store(pace.target(), Ordering::Relaxed);
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => output_stream::<f32>(
                &device,
                config.config(),
                output,
                consumer,
                timing.clone(),
                buffer.clone(),
            )?,
            cpal::SampleFormat::I16 => output_stream::<i16>(
                &device,
                config.config(),
                output,
                consumer,
                timing.clone(),
                buffer.clone(),
            )?,
            cpal::SampleFormat::I32 => output_stream::<i32>(
                &device,
                config.config(),
                output,
                consumer,
                timing.clone(),
                buffer.clone(),
            )?,
            cpal::SampleFormat::U16 => output_stream::<u16>(
                &device,
                config.config(),
                output,
                consumer,
                timing.clone(),
                buffer.clone(),
            )?,
            _ => return Err(Error::InvalidFormat),
        };
        // The device plays silence until the first target is queued.
        stream
            .play()
            .map_err(|_| Error::DeviceStage("start playback"))?;
        Ok(Self {
            _stream: stream,
            buffer,
            resampler,
            producer,
            staging: Vec::new(),
            timing,
            boundary: None,
            capacity,
            input_format: input,
            output_format: output,
            pace,
            ppm: 0.0,
            dropped: 0,
            per_ms: f64::from(rate) / 1000.0,
        })
    }
    /// One decoded 20 ms block, as soon as it is decoded. Muted blocks are
    /// zero samples supplied by the playback engine. A block that would
    /// leave the output too far behind is dropped instead.
    pub fn push(&mut self, samples: &[f32]) -> Result<(), Error> {
        self.push_received(samples, Instant::now())
    }
    pub fn push_received(&mut self, samples: &[f32], received: Instant) -> Result<(), Error> {
        if self.buffer.failed.load(Ordering::Acquire) {
            return Err(Error::DeviceFailed);
        }
        if samples.len() != FRAME_SAMPLES * self.input_format.channels()
            || samples.iter().any(|v| !v.is_finite())
        {
            return Err(Error::InvalidFormat);
        }
        let boundary = self.timing.gate.boundary();
        if self.boundary != boundary {
            self.resampler.reset();
            self.boundary = boundary;
        }
        if boundary.is_none_or(|since| received < since) || received.elapsed() >= MAX_AGE {
            self.dropped += 1;
            return Ok(());
        }
        let queued = self.capacity - self.producer.slots();
        let underruns = self.buffer.underruns.load(Ordering::Relaxed);
        let ppm = match self.pace.step(queued, underruns) {
            PaceStep::Drop => {
                self.dropped += 1;
                return Ok(());
            }
            PaceStep::Play { ppm } => ppm,
        };
        self.buffer
            .prime
            .store(self.pace.target(), Ordering::Relaxed);
        let mut converted = Vec::with_capacity(FRAME_SAMPLES * self.output_format.channels());
        for frame in samples.chunks_exact(self.input_format.channels()) {
            let left = frame[0];
            let right = if frame.len() == 2 { frame[1] } else { left };
            if self.output_format == Format::Mono {
                converted.push((left + right) * 0.5);
            } else {
                converted.push(left);
                converted.push(right);
            }
        }
        self.ppm = ppm;
        self.resampler.set_drift_ppm(ppm)?;
        let out = self.resampler.process(&converted)?;
        self.staging.clear();
        self.staging.extend(
            out.chunks_exact(self.output_format.channels())
                .map(|samples| Frame {
                    received,
                    channels: [samples[0], *samples.get(1).unwrap_or(&samples[0])],
                }),
        );
        if self.producer.push_entire_slice(&self.staging).is_err() {
            self.dropped += 1;
        }
        Ok(())
    }
    pub fn queued_samples(&self) -> Result<usize, Error> {
        Ok((self.capacity - self.producer.slots()) * self.output_format.channels())
    }
    pub fn underruns(&self) -> u64 {
        self.buffer.underruns.load(Ordering::Relaxed)
    }
    pub fn health(&self) -> OutputHealth {
        let milliseconds = |value: &AtomicU64| {
            value
                .load(Ordering::Relaxed)
                .checked_sub(1)
                .map(|us| us as f64 / 1000.)
        };
        OutputHealth {
            expired_frames: self.timing.expired.load(Ordering::Relaxed),
            receiver_age_ms: milliseconds(&self.timing.age_us),
            device_estimate_ms: milliseconds(&self.timing.device_us),
            queued_ms: (self.capacity - self.producer.slots()) as f64 / self.per_ms,
            target_ms: self.pace.target_ms(),
            ppm: self.ppm,
            underruns: self.underruns(),
            dropped: self.dropped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_gaps_are_counted_without_masking_device_failure() {
        use cpal::ErrorKind;

        for fatal in [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::DeviceChanged,
            ErrorKind::PermissionDenied,
            ErrorKind::StreamInvalidated,
            ErrorKind::BackendError,
        ] {
            let buffer = Buffer::new();
            buffer.capture_error(ErrorKind::Xrun);
            buffer.capture_error(ErrorKind::Xrun);
            assert!(!buffer.failed.load(Ordering::Acquire));
            assert_eq!(buffer.device_overruns.load(Ordering::Relaxed), 2);
            assert_eq!(buffer.overruns.load(Ordering::Relaxed), 0);

            buffer.capture_error(fatal);
            assert!(buffer.failed.load(Ordering::Acquire), "{fatal:?}");
            buffer.capture_error(ErrorKind::Xrun);
            assert!(buffer.failed.load(Ordering::Acquire));
        }
    }

    #[test]
    fn input_wakes_cover_arrival_between_the_ring_check_and_parking() {
        let wake = InputWake::default();
        wake.wait(Duration::ZERO, || true);
        assert!(!wake.waiting.load(Ordering::Acquire));
        let start = Instant::now();
        wake.wait(Duration::from_secs(5), || {
            assert!(wake.waiting.load(Ordering::Acquire));
            wake.signal();
            false
        });
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(!wake.waiting.load(Ordering::Acquire));
    }

    #[test]
    fn any_channel_count_is_exchanged_as_mono_or_stereo() {
        assert!(format(0).is_err());
        assert_eq!(format(1).unwrap(), Format::Mono);
        for channels in [2, 4, 6, 8] {
            assert_eq!(
                format(channels).unwrap(),
                Format::Stereo,
                "a {channels}-channel device plays and records stereo"
            );
        }
    }

    #[test]
    fn surround_folds_to_stereo_without_lfe_and_within_full_scale() {
        let frame = |values: &'static [f32]| move |channel: usize| values[channel];
        assert_eq!(downmix(1, frame(&[0.5])), (0.5, 0.5));
        assert_eq!(downmix(2, frame(&[0.25, -0.5])), (0.25, -0.5));
        // 5.1: FL FR C LFE SL SR. LFE alone is not heard in stereo.
        assert_eq!(
            downmix(6, frame(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0])),
            (0.0, 0.0)
        );
        let (left, right) = downmix(6, frame(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0]));
        assert!(
            left > 0.0 && (left - right).abs() < f32::EPSILON,
            "centre is in both"
        );
        let (left, right) = downmix(6, frame(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0]));
        assert!(left > 0.0 && right == 0.0, "a left surround stays left");
        for channels in [6, 8] {
            let (left, right) = downmix(channels, |_| 1.0);
            assert!(
                left <= 1.0 && right <= 1.0,
                "{channels} channels at full scale mix within full scale"
            );
        }
    }
}
