// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Local-only Windows measurements. Run the release example with the
//! native-probes feature and one explicit choice: camera <exact name>,
//! microphone or system. Requires local approval and OS access. Camera
//! pictures and audio stay in memory. All output to the speakers is silent.

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [kind, name] if kind == "camera" => probe::camera(name),
        [kind] if kind == "microphone" => probe::audio(vnilink_audio::DeviceDirection::Input),
        [kind] if kind == "system" => probe::audio(vnilink_audio::DeviceDirection::Loopback),
        _ => Err("choose camera <exact name>, microphone or system".into()),
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This example requires Windows.");
    std::process::exit(2);
}

#[cfg(windows)]
mod probe {
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use vnilink::camera::{CameraApproval, CameraConfig};
    use vnilink_audio::{
        default_device_id, AudioPlayback, DeviceDirection, Format, NativeCapture, NativeOutput,
    };
    use vnilink_media::VideoDecoder;
    use vnilink_windows::{WindowsCameraFactory, WindowsDecoder};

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

    pub(super) fn camera(name: &str) -> Result<()> {
        let devices = vnilink_windows::camera_devices()?;
        let mut selected = devices.iter().filter(|d| d.name == name);
        let id = selected.next().ok_or("no matching camera")?.id.clone();
        if selected.next().is_some() {
            return Err("ambiguous camera name".into());
        }
        let factory = WindowsCameraFactory::new(CameraApproval::Only(vec![id.clone()]))?;
        let (pair, connection) = vnilink_testkit::camera::connect(true, Arc::new(factory))?;
        let mut decoder = WindowsDecoder::new();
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
        let reading = Instant::now();
        while reading.elapsed() < RUN {
            let frame = stream
                .recv_timeout(Duration::from_secs(2))
                .ok_or("camera stalled or ended")?;
            let at = Instant::now();
            let picture = decoder.decode(&frame)?;
            decode.push(at.elapsed().as_micros() as u64);
            bytes += frame.payload.len();
            host.push(u64::from(frame.timing.host_us));
            queue.push(u64::from(frame.timing.queued_us));
            if let Some(last) = previous.replace(at) {
                gaps.push(at.duration_since(last).as_micros() as u64);
            } else {
                println!(
                    "first_decoded_ms={} keyframe={}",
                    started.elapsed().as_millis(),
                    frame.keyframe
                );
            }
            drop(picture);
        }
        stream.close();
        println!(
            "elapsed_ms={} bytes={bytes} lagged={}",
            reading.elapsed().as_millis(),
            stream.lagged()
        );
        report("callback_to_send_us", &mut host);
        report("receive_queue_us", &mut queue);
        report("decode_us", &mut decode);
        report("frame_gap_us", &mut gaps);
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
            if let Some(ms) = render.health().receiver_age_ms {
                age.push((ms * 1000.0) as u64);
            }
        }
        stream.close();
        let health = render.health();
        println!(
            "sent={} received={} overruns={} underruns={} expired_frames={} dropped={} device_estimate_ms={:?}",
            sent.len(), delivery.len(), capture.overruns(), health.underruns,
            health.expired_frames, health.dropped, health.device_estimate_ms
        );
        report("capture_gap_us", &mut gaps);
        report("publish_to_receive_us", &mut delivery);
        report("sampled_output_age_us", &mut age);
        if delivery.is_empty() {
            return Err("no audio reached the decoder".into());
        }
        Ok(())
    }
}
