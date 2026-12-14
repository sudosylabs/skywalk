// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Local-only Linux and Windows measurements. Run the release example with the
//! native-probes feature and one explicit choice: camera <exact name>,
//! camera-gpu <exact name> for Windows D3D11 output,
//! camera-limited <exact name> <kbit/s> for a rate-limited local relay
//! with 10 ms of added delay in each of four legs per round trip,
//! microphone or system. Requires local approval and OS access. Camera
//! pictures and audio stay in memory. All output to the speakers is silent.

#[cfg(any(windows, target_os = "linux"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    vnilink_log::install();
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [kind, name] if kind == "camera" => probe::camera(name, false, None),
        [kind, name, rate] if kind == "camera-limited" => {
            let rate = rate.parse::<u32>()?;
            if !(250..=100_000).contains(&rate) {
                return Err("choose a link rate from 250 to 100000 kbit/s".into());
            }
            probe::camera(name, false, Some(rate))
        }
        #[cfg(windows)]
        [kind, name] if kind == "camera-gpu" => probe::camera(name, true, None),
        [kind] if kind == "microphone" => probe::audio(vnilink_audio::DeviceDirection::Input),
        [kind] if kind == "system" => probe::audio(vnilink_audio::DeviceDirection::Loopback),
        _ => Err("choose camera with an exact name, microphone or system".into()),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    eprintln!("This example requires Linux or Windows.");
    std::process::exit(2);
}

#[cfg(any(windows, target_os = "linux"))]
mod probe {
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};
    use vnilink::camera::{
        CameraApproval, CameraBackend, CameraConfig, CameraDevice, CameraEvent, CameraSource,
        HostCameraFactory,
    };
    use vnilink::{BackendStartup, Error, ServiceKind};
    use vnilink_audio::{
        default_device_id, AudioPlayback, DeviceDirection, Format, NativeCapture, NativeOutput,
    };
    #[cfg(target_os = "linux")]
    use vnilink_linux::{
        camera_devices, LinuxCameraFactory as CameraFactory, LinuxDecoder as Decoder,
    };
    use vnilink_media::VideoDecoder;
    use vnilink_testkit::{relay::LocalRelay, Pair};
    #[cfg(windows)]
    use vnilink_windows::{
        camera_devices, WindowsCameraFactory as CameraFactory, WindowsDecoder as Decoder,
    };

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
    const RUN: Duration = Duration::from_secs(10);

    fn report(name: &str, values: &mut [u64]) {
        if values.is_empty() {
            println!("{name} unavailable");
            return;
        }
        values.sort_unstable();
        let n = values.len();
        println!(
            "{name} count={n} p50={} p95={} max={}",
            values[n.div_ceil(2) - 1],
            values[(95 * n).div_ceil(100) - 1],
            values[n - 1]
        );
    }

    #[cfg(windows)]
    fn gpu_decoder() -> Result<Decoder> {
        use windows::core::Interface;
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
        };
        let mut device = None;
        // SAFETY: the hardware driver chooses the adapter. The output lives
        // through the call and its context is protected before decoder use.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let device = device.ok_or("no D3D11 device")?;
            let protected: ID3D11Multithread = device.cast()?;
            let _previous = protected.SetMultithreadProtected(true);
            Ok(Decoder::on_device(device))
        }
    }

    struct Observed {
        factory: CameraFactory,
        source: OnceLock<Arc<CameraSource>>,
    }

    impl HostCameraFactory for Observed {
        fn wait_for_idle(&self, limit: Duration) -> std::result::Result<(), Error> {
            self.factory.wait_for_idle(limit)
        }

        fn devices(&self) -> std::result::Result<Vec<CameraDevice>, Error> {
            self.factory.devices()
        }

        fn open(
            &self,
            config: CameraConfig,
            startup: BackendStartup,
        ) -> std::result::Result<CameraBackend, Error> {
            self.open_for_stream(config, startup, vnilink::camera::CameraStart::Standard)
        }
        fn open_for_stream(
            &self,
            config: CameraConfig,
            startup: BackendStartup,
            start: vnilink::camera::CameraStart,
        ) -> std::result::Result<CameraBackend, Error> {
            let backend = self.factory.open_for_stream(config, startup, start)?;
            self.source
                .set(backend.source.clone())
                .map_err(|_| Error::Busy)?;
            Ok(backend)
        }
    }

    pub(super) fn camera(name: &str, gpu: bool, kbit: Option<u32>) -> Result<()> {
        let devices = camera_devices()?;
        let mut selected = devices.iter().filter(|d| d.name == name);
        let id = selected.next().ok_or("no matching camera")?.id.clone();
        if selected.next().is_some() {
            return Err("ambiguous camera name".into());
        }
        let camera = Arc::new(Observed {
            factory: CameraFactory::new(CameraApproval::Only(vec![id.clone()]))?,
            source: OnceLock::new(),
        });
        let relay = kbit.map(|_| LocalRelay::start());
        let link = relay.as_ref().zip(kbit).map(|(relay, rate)| {
            relay.limited(Duration::from_millis(10), Some(u64::from(rate) * 125))
        });
        let pair = match &link {
            Some(link) => Pair::relayed(link.url(), Default::default(), Default::default()),
            None => Pair::new(Default::default(), Default::default()),
        };
        pair.host.core.set_camera_factory(Some(camera.clone()))?;
        pair.host
            .core
            .set_service_sharing(ServiceKind::Camera, true)?;
        let connection = pair.controller.connect_services(&pair.host)?;
        #[cfg(target_os = "linux")]
        let mut decoder = Decoder::new();
        #[cfg(windows)]
        let mut decoder = if gpu { gpu_decoder()? } else { Decoder::new() };
        let mut native = 0;
        let mut source_gaps = Vec::new();
        let mut previous_stamp = None;
        let started = Instant::now();
        let stream = pair.controller.open_camera(
            &connection,
            CameraConfig {
                device_id: id,
                width: 1280,
                height: 720,
                fps: 30,
            },
        )?;
        let config = stream.config();
        let source = camera.source.get().ok_or("camera did not open")?;
        let events = source.trace_camera().ok_or("already tracing camera")?;
        let mut decoded = std::collections::BTreeMap::new();
        println!(
            "size={}x{} fps={} open_ms={}",
            config.width,
            config.height,
            config.fps,
            started.elapsed().as_millis()
        );
        let mut host = Vec::new();
        let mut queue = Vec::new();
        let mut decode = Vec::new();
        let mut gaps = Vec::new();
        let mut previous = None;
        let mut bytes = 0usize;
        let mut filler_bytes = 0usize;
        let mut startup_frames = 0;
        let reading = Instant::now();
        while reading.elapsed() < RUN {
            let frame = stream
                .recv_timeout(Duration::from_secs(2))
                .ok_or("camera stalled or ended")?;
            let at = Instant::now();
            if at.duration_since(reading) < Duration::from_secs(1) {
                startup_frames += 1;
            }
            let picture = decoder.decode(&frame)?;
            decode.push(at.elapsed().as_micros() as u64);
            decoded.insert(frame.timestamp_us, Instant::now());
            // Count only explicit H.264 filler NALs, excluding start codes.
            for unit in vnilink_media::parse_annex_b(&frame.payload)?.units() {
                if unit.nal_type == 12 {
                    filler_bytes += unit.bytes().len();
                }
            }
            native += usize::from(picture.native_picture().is_some());
            if let Some(last) = previous_stamp.replace(frame.timestamp_us) {
                source_gaps.push(frame.timestamp_us.saturating_sub(last));
            }
            bytes += frame.payload.len();
            host.push(u64::from(frame.timing.host_us));
            queue.push(u64::from(frame.timing.queued_us));
            if let Some(last) = previous.replace(at) {
                gaps.push(at.duration_since(last).as_micros() as u64);
            } else {
                println!(
                    "first_decoded_ms={} keyframe={} first_decode_us={}",
                    started.elapsed().as_millis(),
                    frame.keyframe,
                    decode[0]
                );
            }
            drop(picture);
        }
        let counts = source.camera_counts();
        stream.close();
        source.close();
        camera.wait_for_idle(Duration::from_secs(1))?;
        if counts.missed_events != 0 {
            return Err("camera trace overflowed".into());
        }
        let mut latency = Vec::new();
        let mut warm = Vec::new();
        let mut encoded = [0usize; RUN.as_secs() as usize];
        for (at, event) in events.try_iter().take(CameraSource::TRACE_CAPACITY) {
            if let CameraEvent::Published {
                stamp,
                captured,
                bytes,
                ..
            } = event
            {
                if let Some(bucket) =
                    encoded.get_mut(at.saturating_duration_since(reading).as_secs() as usize)
                {
                    *bucket += bytes;
                }
                if let (Some(start), Some(end)) = (captured, decoded.get(&stamp)) {
                    let elapsed = end.duration_since(start).as_micros() as u64;
                    latency.push(elapsed);
                    if start.saturating_duration_since(reading) >= Duration::from_secs(2) {
                        warm.push(elapsed);
                    }
                }
            }
        }
        println!("sender={counts:?} encoded_bytes_per_second={encoded:?}");
        report("capture_to_decode_us", &mut latency);
        report("after_two_seconds_capture_to_decode_us", &mut warm);
        if let Some(relay) = &relay {
            println!("relay_bytes={}", relay.carried());
        }
        println!(
            "elapsed_ms={} bytes={bytes} filler_bytes={filler_bytes} lagged={} native={native}",
            reading.elapsed().as_millis(),
            stream.lagged()
        );
        // Preserve the full distribution as well as a steady-state view.
        // Skip the interval crossing the first second in both gap series.
        let origin = if cfg!(windows) { "callback" } else { "dequeue" };
        let host_metric = format!("{origin}_to_send_us");
        for (name, samples) in [
            (format!("warm_{host_metric}").as_str(), &host),
            ("warm_receive_queue_us", &queue),
            ("warm_decode_us", &decode),
            ("warm_source_gap_us", &source_gaps),
            ("warm_frame_gap_us", &gaps),
        ] {
            let mut warm = samples
                .iter()
                .skip(startup_frames)
                .copied()
                .collect::<Vec<_>>();
            report(name, &mut warm);
        }
        report(&host_metric, &mut host);
        report("receive_queue_us", &mut queue);
        report("decode_us", &mut decode);
        report("source_gap_us", &mut source_gaps);
        report("frame_gap_us", &mut gaps);
        if gpu && native == 0 {
            return Err("decoder returned no native surfaces".into());
        }
        Ok(())
    }

    pub(super) fn audio(direction: DeviceDirection) -> Result<()> {
        use vnilink::audio::AudioKind;
        let input = default_device_id(direction)?.ok_or("no input device")?;
        let output = default_device_id(DeviceDirection::Output)?.ok_or("no output device")?;
        let fixture =
            vnilink_testkit::audio::AudioHost::start(&[vnilink::ServiceKind::SystemAudio])?;
        // Use the fixture's initially empty pipe for either input. It has no
        // seed packet, so the real encoder owns the sequence from zero.
        let stream = fixture.open(AudioKind::System)?;
        let source = fixture.audio.latest(AudioKind::System);
        let mut player = AudioPlayback::new(Format::Stereo)?;
        player.set_muted(true);
        let mut render = NativeOutput::open(&output, Format::Stereo)?;
        let mut capture = NativeCapture::open(&input, direction, Format::Stereo, false)?;
        let started = Instant::now();
        let mut sent = Vec::new();
        let mut gaps = Vec::new();
        let mut delivery = Vec::new();
        let mut age = Vec::new();
        let mut previous = None;
        let mut underruns = 0;
        let mut discontinuities = Vec::new();

        while started.elapsed() < RUN {
            if let Some(packet) = capture.next_packet()? {
                let at = Instant::now();
                if let Some(last) = previous.replace(at) {
                    gaps.push(at.duration_since(last).as_micros() as u64);
                } else {
                    println!("first_packet_ms={}", started.elapsed().as_millis());
                }
                sent.push(at);
                source.publish(packet)?;
                stream.wait(Duration::from_millis(5));
            } else {
                capture.wait_for_input(Duration::from_millis(20));
            }
            while let Some((at, packet)) = stream.try_recv_timed() {
                let origin = sent
                    .get(packet.sequence as usize)
                    .ok_or("unexpected sequence")?;
                delivery.push(at.saturating_duration_since(*origin).as_micros() as u64);
                player.push_received(at, packet)?;
                if let Some(block) = player.poll()? {
                    // Even a regression in the mute control must not route
                    // the microphone or loopback signal to the speakers.
                    if block.samples.iter().any(|sample| *sample != 0.0) {
                        return Err("muted playback was not silent".into());
                    }
                    render.push_received(&block.samples, block.received)?;
                }
            }
            let health = render.health();
            if health.underruns != underruns {
                underruns = health.underruns;
                discontinuities.push((started.elapsed(), sent.len()));
            }
            if let Some(ms) = health.receiver_age_ms {
                age.push((ms * 1000.0) as u64);
            }
        }
        stream.close();
        let health = render.health();
        println!(
            "sent={} received={} overruns={} device_overruns={} underruns={} expired_frames={} dropped={} device_estimate_ms={:?}",
            sent.len(), delivery.len(), capture.overruns(), capture.device_overruns(), health.underruns,
            health.expired_frames, health.dropped, health.device_estimate_ms
        );
        for (elapsed, count) in discontinuities {
            println!("output_underrun_ms={} sent={count}", elapsed.as_millis());
        }
        // Keep the cadence around a stall, without retaining any samples.
        for (i, gap) in gaps.iter().enumerate().filter(|(_, us)| **us >= 30_000) {
            println!(
                "capture_gap_end_ms={} gap_us={gap} packet={}",
                sent[i + 1].duration_since(started).as_millis(),
                i + 1
            );
        }
        report("capture_gap_us", &mut gaps);
        report("publish_to_receive_us", &mut delivery);
        report("sampled_output_age_us", &mut age);
        if delivery.is_empty() {
            return Err("no audio reached the decoder".into());
        }
        Ok(())
    }
}
