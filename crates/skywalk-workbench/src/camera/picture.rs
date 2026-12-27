// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A camera's picture saved as a PNG file.

use std::{fs::File, io::BufWriter, path::Path};

use crate::desktop::Frame;

/// Why a picture was not saved.
#[derive(Debug)]
pub enum SaveError {
    Folder(std::io::Error),
    File(std::io::Error),
    Encoding(png::EncodingError),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Folder(error) => write!(f, "the folder could not be made: {error}"),
            Self::File(error) => write!(f, "the file could not be made: {error}"),
            Self::Encoding(error) => write!(f, "the picture could not be written: {error}"),
        }
    }
}

impl std::error::Error for SaveError {}

/// Writes `frame` to `path`, a file that must not exist yet, making its folder if needed.
pub fn save(frame: &Frame, path: &Path) -> Result<(), SaveError> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(SaveError::Folder)?;
    }
    let size = frame.size();
    let rgba = rgba(frame.pixels(), frame.stride(), size.width, size.height);
    let file = File::create_new(path).map_err(SaveError::File)?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), size.width, size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(SaveError::Encoding)?;
    writer
        .write_image_data(&rgba)
        .map_err(SaveError::Encoding)?;
    writer.finish().map_err(SaveError::Encoding)
}

/// BGRA rows `stride` bytes apart, as opaque RGBA rows with no gap between them. A camera's
/// picture has no transparency, so whatever its alpha says it is drawn opaque.
fn rgba(bgra: &[u8], stride: usize, width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 4;
    let mut out = Vec::with_capacity(row * height as usize);
    for line in bgra.chunks(stride).take(height as usize) {
        for [blue, green, red, _] in line[..row.min(line.len())].as_chunks::<4>().0 {
            out.extend_from_slice(&[*red, *green, *blue, 0xff]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_lose_their_padding_and_become_opaque_rgba() {
        // Two pixels a row, one padding pixel, two rows.
        let bgra = [
            1, 2, 3, 0, 4, 5, 6, 0, 9, 9, 9, 9, //
            7, 8, 9, 0, 10, 11, 12, 0, 9, 9, 9, 9,
        ];
        assert_eq!(
            rgba(&bgra, 12, 2, 2),
            [
                3, 2, 1, 255, 6, 5, 4, 255, //
                9, 8, 7, 255, 12, 11, 10, 255
            ]
        );
    }
}
