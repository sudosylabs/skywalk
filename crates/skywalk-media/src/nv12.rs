// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! BGRA to limited-range NV12 in the session's matrix
//! ([`crate::VideoSignal::stream`]), and back from NV12 in the colour a stream
//! says. Media Foundation and VA-API take this layout. The software codecs
//! take and return planar I420 through the same conversions.
//! The planes are screen content: do not log them.

use std::fmt;

use crate::colour::{ToRgb, ToYuv, VideoSignal, YuvMatrix};
use crate::error::Error;
use crate::frame::RawFrame;

/// Even-sized NV12. `y` is full resolution. `uv` is interleaved 4:2:0.
pub struct Nv12 {
    width: u16,
    height: u16,
    y: Vec<u8>,
    uv: Vec<u8>,
}

impl Nv12 {
    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    pub fn y_plane(&self) -> &[u8] {
        &self.y
    }

    pub fn uv_plane(&self) -> &[u8] {
        &self.uv
    }

    /// Move the planes out without a second copy. Host encoders should use
    /// this instead of `y_plane().to_vec()` + `uv_plane().to_vec()`.
    pub fn into_planes(self) -> (Vec<u8>, Vec<u8>) {
        (self.y, self.uv)
    }
}

impl fmt::Debug for Nv12 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Nv12")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("y_len", &self.y.len())
            .field("uv_len", &self.uv.len())
            .finish()
    }
}

/// Convert NV12 in the colour `signal` names to tightly packed BGRA.
///
/// With [`crate::VideoSignal::stream`] this is the inverse of [`bgra_to_nv12`]
/// within integer rounding: each channel lands within 2 of the original.
/// Width and height must be even.
pub fn nv12_to_bgra(
    width: u16,
    height: u16,
    timestamp_us: u64,
    y: &[u8],
    uv: &[u8],
    signal: VideoSignal,
) -> Result<RawFrame, Error> {
    convert_nv12(width, height, timestamp_us, y, uv, signal)
}

/// The same checked conversion as [`nv12_to_bgra`] with AVX2 enabled.
///
/// # Safety
/// The caller must ensure AVX2 is available, for example with
/// `is_x86_feature_detected!("avx2")`, before calling this function.
#[cfg(all(windows, target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
pub fn nv12_to_bgra_avx2(
    width: u16,
    height: u16,
    timestamp_us: u64,
    y: &[u8],
    uv: &[u8],
    signal: VideoSignal,
) -> Result<RawFrame, Error> {
    convert_nv12(width, height, timestamp_us, y, uv, signal)
}

// Keep both specializations in this crate. The row loop must inline
// into the caller with the selected CPU features to vectorize.
#[cfg_attr(all(windows, target_arch = "x86_64"), inline(always))]
fn convert_nv12(
    width: u16,
    height: u16,
    timestamp_us: u64,
    y: &[u8],
    uv: &[u8],
    signal: VideoSignal,
) -> Result<RawFrame, Error> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(Error::InvalidFrame("NV12 width and height must be even"));
    }
    let (width_usize, height_usize) = (usize::from(width), usize::from(height));
    if y.len() < width_usize * height_usize || uv.len() < width_usize * height_usize / 2 {
        return Err(Error::InvalidFrame("frame is missing pixels"));
    }
    let bgra = yuv420_to_bgra(
        width_usize,
        height_usize,
        |row| &y[row * width_usize..(row + 1) * width_usize],
        |row| {
            uv[row * width_usize..(row + 1) * width_usize]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| (pair[0], pair[1]))
        },
        signal,
    );
    RawFrame::bgra(width, height, timestamp_us, bgra)
}

/// Convert planar I420 in the colour `signal` names to tightly packed BGRA.
/// Each plane is read through its own stride, as decoders return them.
///
/// The caller checks that width and height are even and that every plane
/// holds its rows at its stride.
pub(crate) fn i420_to_bgra(
    width: u16,
    height: u16,
    timestamp_us: u64,
    [y, u, v]: [&[u8]; 3],
    [y_stride, u_stride, v_stride]: [usize; 3],
    signal: VideoSignal,
) -> Result<RawFrame, Error> {
    let (width_usize, height_usize) = (usize::from(width), usize::from(height));
    let half = width_usize / 2;
    let bgra = yuv420_to_bgra(
        width_usize,
        height_usize,
        |row| &y[row * y_stride..row * y_stride + width_usize],
        |row| {
            u[row * u_stride..row * u_stride + half]
                .iter()
                .copied()
                .zip(v[row * v_stride..row * v_stride + half].iter().copied())
        },
        signal,
    );
    RawFrame::bgra(width, height, timestamp_us, bgra)
}

/// Tightly packed BGRA from 4:2:0 rows: `luma(row)` is one row of Y,
/// `chroma(row)` the Cb, Cr pairs of one half-height row.
#[cfg_attr(all(windows, target_arch = "x86_64"), inline(always))]
fn yuv420_to_bgra<'a, C>(
    width: usize,
    height: usize,
    luma: impl Fn(usize) -> &'a [u8],
    chroma: impl Fn(usize) -> C,
    signal: VideoSignal,
) -> Vec<u8>
where
    C: Iterator<Item = (u8, u8)>,
{
    let to_rgb = ToRgb::of(signal);
    let mut bgra = vec![0u8; width * height * 4];
    // Each chroma row supplies two luma rows. Walking one output row at
    // a time lets the compiler vectorize adjacent pixel pairs.
    for (row, output) in bgra.chunks_exact_mut(width * 4).enumerate() {
        let pairs = luma(row)
            .as_chunks::<2>()
            .0
            .iter()
            .zip(output.as_chunks_mut::<8>().0);
        for ((ys, pixels), (cb, cr)) in pairs.zip(chroma(row / 2)) {
            let d = i32::from(cb) - 128;
            let e = i32::from(cr) - 128;
            let red = to_rgb.cr_red * e + 128;
            let green = to_rgb.cb_green * d + to_rgb.cr_green * e + 128;
            let blue = to_rgb.cb_blue * d + 128;
            let rgb = |luma: u8| {
                let c = to_rgb.luma * (i32::from(luma) - to_rgb.luma_offset);
                [
                    clamp((c + blue) >> 8),
                    clamp((c + green) >> 8),
                    clamp((c + red) >> 8),
                    255,
                ]
            };
            pixels[..4].copy_from_slice(&rgb(ys[0]));
            pixels[4..].copy_from_slice(&rgb(ys[1]));
        }
    }
    bgra
}

/// Convert BGRA to limited-range NV12 in the session's `matrix`.
///
/// Width and height must be even. Chroma is the average of each 2 by 2 block.
pub fn bgra_to_nv12(frame: &RawFrame, matrix: YuvMatrix) -> Result<Nv12, Error> {
    if !frame.width().is_multiple_of(2) || !frame.height().is_multiple_of(2) {
        return Err(Error::InvalidFrame("NV12 width and height must be even"));
    }
    let width = usize::from(frame.width());
    let mut y = vec![0u8; width * usize::from(frame.height())];
    let mut uv = vec![0u8; y.len() / 2];
    bgra_to_yuv420(frame, ToYuv::of(matrix), &mut y, |row, column, cb, cr| {
        uv[row * width + column * 2..][..2].copy_from_slice(&[cb, cr]);
    });
    Ok(Nv12 {
        width: frame.width(),
        height: frame.height(),
        y,
        uv,
    })
}

/// Y, Cb and Cr planes of one frame.
pub(crate) type I420 = (Vec<u8>, Vec<u8>, Vec<u8>);

/// Convert BGRA to limited-range planar I420 (Y, Cb, Cr) in `signal`'s
/// matrix, as the software encoders take it.
///
/// Width and height must be even. Chroma is the average of each 2 by 2 block.
pub(crate) fn bgra_to_i420(frame: &RawFrame, signal: VideoSignal) -> Result<I420, Error> {
    if !frame.width().is_multiple_of(2) || !frame.height().is_multiple_of(2) {
        return Err(Error::InvalidFrame("software YUV dimensions must be even"));
    }
    let half = usize::from(frame.width()) / 2;
    let mut y = vec![0u8; usize::from(frame.width()) * usize::from(frame.height())];
    let mut u = vec![0u8; y.len() / 4];
    let mut v = vec![0u8; y.len() / 4];
    bgra_to_yuv420(
        frame,
        ToYuv::of(signal.yuv_matrix()),
        &mut y,
        |row, column, cb, cr| {
            u[row * half + column] = cb;
            v[row * half + column] = cr;
        },
    );
    Ok((y, u, v))
}

/// Writes `frame`'s luma into `y` and hands each 2x2 block's averaged
/// chroma to `chroma(half_row, half_column, cb, cr)`. The caller checks that
/// width and height are even.
fn bgra_to_yuv420(
    frame: &RawFrame,
    to_yuv: ToYuv,
    y: &mut [u8],
    mut chroma: impl FnMut(usize, usize, u8, u8),
) {
    let width = usize::from(frame.width());
    // Convert consecutive pixels together, then average the rounded chroma
    // of each 2x2 block. Only two rows of each channel need scratch space.
    let mut cb = vec![0; width * 2];
    let mut cr = vec![0; width * 2];
    for (pair, luma) in y.chunks_exact_mut(width * 2).enumerate() {
        let rows = luma
            .chunks_exact_mut(width)
            .zip(cb.chunks_exact_mut(width))
            .zip(cr.chunks_exact_mut(width));
        for (i, ((out, blue), red)) in rows.enumerate() {
            let pixels = frame.row((pair * 2 + i) as u16).as_chunks::<4>().0;
            for (((pixel, y), u), v) in pixels.iter().zip(out).zip(blue).zip(red) {
                (*y, *u, *v) = to_yuv.convert(pixel[2], pixel[1], pixel[0]);
            }
        }
        let blocks = downsample(&cb).zip(downsample(&cr));
        for (column, (u, v)) in blocks.enumerate() {
            chroma(pair, column, u, v);
        }
    }
}

fn downsample(rows: &[u8]) -> impl Iterator<Item = u8> + '_ {
    let (top, bottom) = rows.split_at(rows.len() / 2);
    top.as_chunks::<2>()
        .0
        .iter()
        .zip(bottom.as_chunks::<2>().0)
        .map(|(a, b)| {
            ((u16::from(a[0]) + u16::from(a[1]) + u16::from(b[0]) + u16::from(b[1])) / 4) as u8
        })
}

/// Limited-range Y'CbCr of one pixel in `matrix`.
pub(crate) fn yuv(matrix: YuvMatrix, red: u8, green: u8, blue: u8) -> (u8, u8, u8) {
    ToYuv::of(matrix).convert(red, green, blue)
}

fn clamp(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}
