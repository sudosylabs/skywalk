// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Media Foundation H.264 decode of Annex-B access units.
//!
//! A keyframe carries SPS, PPS, and an IDR. The picture size comes from the
//! SPS; those parameter sets open the decoder. Later predicted frames use the
//! same session. Output is NV12, converted to BGRA for the UI to paint in
//! the colour the SPS says, BT.709 limited range when it says none.
//! Bitstreams are screen content: do not log them.
//!
//! One picture in gives that picture out. In low-latency mode the decoder
//! keeps no picture for reordering; it may still be decoding the picture
//! when its output is asked for, and then it is asked again until the
//! picture is out. A viewer never shows the picture before the one it was
//! sent. Draining would also give the picture out, but measured on
//! Microsoft's decoder it loses the pictures after it until a keyframe.
// trace: records every ignored failure

use vnilink::EncodedFrame;
#[cfg(windows)]
use vnilink::YuvMatrix;
use vnilink_media::{
    h264_video_signal, parse_annex_b, Error, RawFrame, VideoDecoder, UNDECLARED_SIGNAL,
};
#[cfg(windows)]
use vnilink_media::{nv12_to_bgra, VideoSignal};

use crate::bitstream::picture_size;

#[cfg(windows)]
use windows::core::Interface;
#[cfg(windows)]
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFSample, IMFTransform,
    MFCreateMemoryBuffer, MFCreateSample, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_SUBTYPE,
};
#[cfg(windows)]
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
#[cfg(windows)]
use windows::Win32::System::Variant::{VARIANT, VT_UI4};

#[cfg(windows)]
use crate::encode::{video_type, with_sample_bytes};

struct OpenDecoder {
    #[cfg(windows)]
    transform: IMFTransform,
    #[cfg(windows)]
    width: u16,
    #[cfg(windows)]
    height: u16,
    #[cfg(windows)]
    parameter_sets: Vec<Vec<u8>>,
    #[cfg(windows)]
    signal: VideoSignal,
    #[cfg(windows)]
    presentation: Option<crate::gpu::Presentation>,
    /// Released after the transform above.
    #[cfg(windows)]
    _foundation: crate::foundation::MediaFoundation,
}

pub struct WindowsDecoder {
    software: vnilink_media::SoftwareDecoderSlot,
    open: Option<OpenDecoder>,
    #[cfg(windows)]
    device: Option<crate::GpuDevice>,
}

#[cfg(windows)]
// SAFETY: same contract as the encoder: the transform moves between threads but
// is only ever touched through `&mut self` on one thread at a time.
unsafe impl Send for WindowsDecoder {}

impl WindowsDecoder {
    /// Decode H.264 on the renderer device if it can export video surfaces.
    #[cfg(windows)]
    pub fn on_device(device: windows::Win32::Graphics::Direct3D11::ID3D11Device) -> Self {
        use windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_SINGLETHREADED;
        // SAFETY: this reads the flags of the live device before sharing it.
        if unsafe { device.GetCreationFlags() } & D3D11_CREATE_DEVICE_SINGLETHREADED.0 != 0 {
            return Self::new();
        }
        Self {
            device: Some(crate::GpuDevice::new(device)),
            ..Self::new()
        }
    }

    pub fn new() -> Self {
        Self {
            open: None,
            #[cfg(windows)]
            device: None,
            software: Default::default(),
        }
    }
}

impl Default for WindowsDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoDecoder for WindowsDecoder {
    fn hardware(&self, _codec: vnilink::VideoCodec) -> Option<bool> {
        #[cfg(windows)]
        if _codec == vnilink::VideoCodec::H264 && self.open.as_ref()?.presentation.is_some() {
            // A DXGI sample proves where the picture resides. The transform
            // may still have decoded it in software.
            return None;
        }
        Some(false)
    }

    fn decode(&mut self, frame: &EncodedFrame) -> Result<RawFrame, Error> {
        if let Some(result) = self.software.decode(frame) {
            return result;
        }
        let parsed = parse_annex_b(&frame.payload)?;
        let mut parameter_sets = Vec::new();
        for unit in parsed.units() {
            if unit.nal_type == 7 || unit.nal_type == 8 {
                parameter_sets.push(unit.bytes().to_vec());
            }
        }
        if frame.keyframe || parsed.has_idr() {
            if !parsed.has_sps() || !parsed.has_pps() || !parsed.has_idr() {
                return Err(Error::DecodeRejected(
                    "a keyframe needs SPS, PPS, and an IDR",
                ));
            }
            self.ensure_session(&parameter_sets)?;
        }
        let Some(open) = self.open.as_ref() else {
            return Err(Error::DecodeRejected("the decoder has not seen a keyframe"));
        };
        #[cfg(windows)]
        {
            if let Some(presentation) = &open.presentation {
                let native = feed(&open.transform, &frame.payload, frame.timestamp_us)
                    .and_then(|sample| presentation.convert(&sample).map_err(|error| {
                        tracing::debug!(target:vnilink::trace::DECODE, hresult=error.code().0, "could not import decoder surface");
                        Error::DecodeRejected("decoder surface unavailable")
                    }));
                match native {
                    Ok(picture) => {
                        return RawFrame::shared(
                            open.width,
                            open.height,
                            usize::from(open.width) * 4,
                            frame.timestamp_us,
                            vnilink_media::Pixels::native(Box::new(picture)),
                        )
                    }
                    Err(error) => {
                        // A delta needs the old references. Wait for the next
                        // IDR, but retry a failed IDR immediately in software.
                        self.open = None;
                        self.device = None;
                        if !frame.keyframe {
                            return Err(error);
                        }
                        self.ensure_session(&parameter_sets)?;
                    }
                }
            }
            let open = self
                .open
                .as_ref()
                .ok_or(Error::DecodeRejected("decoder closed"))?;
            decode_picture(&open.transform, frame, open.width, open.height, open.signal)
        }
        #[cfg(not(windows))]
        {
            let _ = open;
            Err(Error::Unsupported("Media Foundation H.264"))
        }
    }
}

impl WindowsDecoder {
    fn ensure_session(&mut self, parameter_sets: &[Vec<u8>]) -> Result<(), Error> {
        #[cfg(windows)]
        {
            if let Some(open) = &self.open {
                if open.parameter_sets == parameter_sets {
                    return Ok(());
                }
            }
        }
        let sps = parameter_sets
            .iter()
            .find(|set| !set.is_empty() && set[0] & 0x1F == 7)
            .ok_or(Error::DecodeRejected(
                "a keyframe needs SPS, PPS, and an IDR",
            ))?;
        let (width, height) = picture_size(sps)?;
        let signal = h264_video_signal(sps)?.unwrap_or(UNDECLARED_SIGNAL);
        #[cfg(windows)]
        {
            let native = self.device.as_ref().and_then(|device| {
                let matrix = match (signal.matrix, signal.full_range) {
                    (1, false) => YuvMatrix::Bt709,
                    (6, false) => YuvMatrix::Bt601,
                    _ => return None,
                };
                let processor =
                    crate::gpu::Presentation::new(device, (width, height), matrix).ok()?;
                let (transform, foundation) = open_transform(width, height, Some(device)).ok()?;
                Some((transform, foundation, Some(processor)))
            });
            let (transform, foundation, presentation) = match native {
                Some(active) => active,
                None => {
                    let (transform, foundation) = open_transform(width, height, None)
                        .map_err(|_| Error::Unsupported("Media Foundation H.264"))?;
                    (transform, foundation, None)
                }
            };
            self.open = Some(OpenDecoder {
                presentation,
                _foundation: foundation,
                transform,
                width,
                height,
                parameter_sets: parameter_sets.to_vec(),
                signal,
            });
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (width, height, signal);
            Err(Error::Unsupported("Media Foundation H.264"))
        }
    }
}

#[cfg(windows)]
fn open_transform(
    width: u16,
    height: u16,
    device: Option<&crate::GpuDevice>,
) -> windows::core::Result<(IMFTransform, crate::foundation::MediaFoundation)> {
    // SAFETY: COM and Media Foundation are started for this thread before the transform is
    // created. `on` is a local `VARIANT` whose `VT_UI4` arm is the one written and then read.
    unsafe {
        let foundation = crate::foundation::MediaFoundation::start()?;
        let transform: IMFTransform =
            CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
        if let Some(device) = device {
            use windows::Win32::Media::MediaFoundation::{
                MFT_MESSAGE_SET_D3D_MANAGER, MF_SA_D3D11_AWARE,
            };
            if transform.GetAttributes()?.GetUINT32(&MF_SA_D3D11_AWARE)? == 0 {
                return Err(windows::Win32::Foundation::E_NOINTERFACE.into());
            }
            let manager = device.manager()?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
        }
        // Remote frames must be presented immediately: without low latency
        // the decoder keeps pictures for playback reordering, and returned
        // the picture before the one it was given for most of an Intel
        // encoder's stream. The attribute alone did not stop that; the
        // codec setting did.
        transform.GetAttributes()?.SetUINT32(&MF_LOW_LATENCY, 1)?;
        let api: ICodecAPI = transform.cast()?;
        let mut on = VARIANT::default();
        (*on.Anonymous.Anonymous).vt = VT_UI4;
        (*on.Anonymous.Anonymous).Anonymous.ulVal = 1;
        ignored_hr!(
            vnilink::trace::DECODE,
            "a decoder without low latency mode still decodes",
            api.SetValue(&CODECAPI_AVLowLatencyMode, &on)
        );
        // The nominal rate only fills the media type. Decoding follows input.
        // The parameter sets travel in band on keyframes, so the input type
        // carries no sequence-header blob.
        let rate = 30u32;
        let input = video_type(MFVideoFormat_H264, width, height, rate, YuvMatrix::Bt709)?;
        transform.SetInputType(0, &input, 0)?;
        let output = video_type(MFVideoFormat_NV12, width, height, rate, YuvMatrix::Bt709)?;
        transform.SetOutputType(0, &output, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok((transform, foundation))
    }
}

/// Feeds one access unit and reads one NV12 picture.
#[cfg(windows)]
fn decode_picture(
    transform: &IMFTransform,
    frame: &EncodedFrame,
    width: u16,
    height: u16,
    signal: VideoSignal,
) -> Result<RawFrame, Error> {
    let sample = feed(transform, &frame.payload, frame.timestamp_us)?;
    // SAFETY: the decoder has finished writing this retained output sample.
    unsafe {
        with_sample_bytes(&sample, |bytes| {
            let (y, uv) = split_nv12(bytes, width, height)?;
            convert(width, height, frame.timestamp_us, y, uv, signal)
        })
    }
    .map_err(|_| Error::DecodeRejected("the decoder produced no frame"))?
}

#[cfg(windows)]
fn convert(
    width: u16,
    height: u16,
    stamp: u64,
    y: &[u8],
    uv: &[u8],
    signal: VideoSignal,
) -> Result<RawFrame, Error> {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU and OS support AVX2. Plane validation and
        // conversion are identical to the portable path.
        return unsafe { vnilink_media::nv12_to_bgra_avx2(width, height, stamp, y, uv, signal) };
    }
    nv12_to_bgra(width, height, stamp, y, uv, signal)
}

#[cfg(windows)]
fn feed(transform: &IMFTransform, annex_b: &[u8], timestamp_us: u64) -> Result<IMFSample, Error> {
    const REJECTED: &str = "Media Foundation rejected the frame";
    // SAFETY: `buffer` is created with room for `annex_b.len()` bytes, so `Lock` yields at
    // least that many writable bytes at `data`, copied once and unlocked before the buffer is
    // used again. The remaining calls pass live COM objects created here.
    unsafe {
        let buffer = MFCreateMemoryBuffer(annex_b.len() as u32)
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        let mut data = std::ptr::null_mut();
        let mut max_length = 0u32;
        let mut current = 0u32;
        buffer
            .Lock(&mut data, Some(&mut max_length), Some(&mut current))
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        std::ptr::copy_nonoverlapping(annex_b.as_ptr(), data, annex_b.len());
        buffer
            .Unlock()
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        buffer
            .SetCurrentLength(annex_b.len() as u32)
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        let sample = MFCreateSample().map_err(|_| Error::DecodeRejected(REJECTED))?;
        sample
            .AddBuffer(&buffer)
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        sample
            .SetSampleTime(i64::try_from(timestamp_us.saturating_mul(10)).unwrap_or(i64::MAX))
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        transform
            .ProcessInput(0, &sample, 0)
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        // Everything the decoder has, the newest last: a picture it once
        // kept back comes before this one and is not shown.
        let deadline = std::time::Instant::now() + DECODE_WAIT;
        loop {
            let mut newest = None;
            while let Some(bytes) = take_output(transform)? {
                newest = Some(bytes);
            }
            if let Some(bytes) = newest {
                return Ok(bytes);
            }
            // Still decoding: measured on Intel's and Microsoft's streams,
            // the picture was out within a few milliseconds ([`DECODE_WAIT`]).
            if std::time::Instant::now() >= deadline {
                return Err(Error::DecodeRejected("the decoder produced no frame"));
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// How long a picture may take to come out after its input: longer than
/// any measured decode, short enough that a decoder that keeps pictures
/// fails the frame instead of stalling the stream.
///
/// Measured on one hybrid Intel + NVIDIA laptop (2026-10-22): Microsoft's
/// decoder, which decodes on the CPU, with streams from Intel's and
/// Microsoft's encoders. Streams from NVIDIA's and AMD's encoders and
/// slower CPUs take the same bound unmeasured.
#[cfg(windows)]
pub(crate) const DECODE_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// One picture the decoder has ready, or `None` when it needs more input.
#[cfg(windows)]
unsafe fn take_output(transform: &IMFTransform) -> Result<Option<IMFSample>, Error> {
    const REJECTED: &str = "Media Foundation rejected the frame";
    // A keyframe whose SPS describes the stream differently, such as its
    // colour, changes the output format: take NV12 again and ask again.
    for _ in 0..2 {
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER::default()];
        let info = transform
            .GetOutputStreamInfo(0)
            .map_err(|_| Error::DecodeRejected(REJECTED))?;
        if info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) == 0 {
            let output = MFCreateMemoryBuffer(info.cbSize.max(1))
                .map_err(|_| Error::DecodeRejected(REJECTED))?;
            let output_sample = MFCreateSample().map_err(|_| Error::DecodeRejected(REJECTED))?;
            output_sample
                .AddBuffer(&output)
                .map_err(|_| Error::DecodeRejected(REJECTED))?;
            buffers[0].pSample = std::mem::ManuallyDrop::new(Some(output_sample));
        }
        let mut status = 0u32;
        let processed = transform.ProcessOutput(0, &mut buffers, &mut status);
        let sample = std::mem::ManuallyDrop::take(&mut buffers[0].pSample);
        let _events = std::mem::ManuallyDrop::take(&mut buffers[0].pEvents);
        match processed {
            Ok(()) => {
                let sample =
                    sample.ok_or(Error::DecodeRejected("the decoder produced no frame"))?;
                return Ok(Some(sample));
            }
            Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                choose_nv12(transform).map_err(|_| Error::DecodeRejected(REJECTED))?;
            }
            Err(_) => return Err(Error::DecodeRejected(REJECTED)),
        }
    }
    Err(Error::DecodeRejected(REJECTED))
}

/// Sets the first NV12 output type the decoder offers after a format change.
#[cfg(windows)]
unsafe fn choose_nv12(transform: &IMFTransform) -> windows::core::Result<()> {
    for index in 0.. {
        let offered = transform.GetOutputAvailableType(0, index)?;
        if offered.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
            return transform.SetOutputType(0, &offered, 0);
        }
    }
    unreachable!("GetOutputAvailableType ends with an error")
}

/// Splits one contiguous NV12 picture into its planes.
#[cfg(windows)]
///
/// The decoder returns the coded picture: 1080 rows are coded, and returned,
/// as 1088. Chroma starts after all of the coded luma rows; the rows past
/// `height` are cropped off.
fn split_nv12(bytes: &[u8], width: u16, height: u16) -> Result<(&[u8], &[u8]), Error> {
    let (w, h) = (usize::from(width), usize::from(height));
    let coded = (bytes.len() / (w * 3)) * 2;
    if coded < h || bytes.len() < w * coded * 3 / 2 {
        return Err(Error::DecodeRejected("the decoder produced no frame"));
    }
    Ok((&bytes[..w * h], &bytes[w * coded..w * coded + w * h / 2]))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn cpu_decode_matches_the_portable_conversion_across_row_tails() -> Result<(), Error> {
        // Start on an odd address and keep the two extra coded luma
        // rows out of both visible planes.
        for width in [2u16, 30, 32, 34, 128] {
            let size = usize::from(width) * 6;
            let bytes: Vec<_> = (0..=size).map(|i| (i * 37 + i / 7) as u8).collect();
            let (y, uv) = split_nv12(&bytes[1..], width, 2)?;
            assert_eq!(
                uv.as_ptr(),
                bytes[1 + usize::from(width) * 4..].as_ptr(),
                "skip padding"
            );
            for matrix in [YuvMatrix::Bt601, YuvMatrix::Bt709] {
                for full_range in [false, true] {
                    let signal = VideoSignal {
                        full_range,
                        ..VideoSignal::stream(matrix)
                    };
                    let actual = convert(width, 2, 42, y, uv, signal)?;
                    let expected = nv12_to_bgra(width, 2, 42, y, uv, signal)?;
                    assert_eq!(
                        actual.pixels(),
                        expected.pixels(),
                        "width {width}, {signal:?}"
                    );
                    assert_eq!(
                        actual.timestamp_us(),
                        42,
                        "preserve the presentation timestamp"
                    );
                }
            }
            assert!(
                convert(width, 2, 0, y, &uv[1..], UNDECLARED_SIGNAL).is_err(),
                "reject truncated chroma before reading any pixels"
            );
        }
        Ok(())
    }
}
