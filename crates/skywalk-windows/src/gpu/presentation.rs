// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Turn a decoder-owned NV12 array slice into a shader-readable picture on
//! the window device. No CPU mapping, staging buffer or cross-adapter share.

use super::*;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_TEX2D_VPIV, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
};
use windows::Win32::Media::MediaFoundation::{IMFDXGIBuffer, IMFSample};

pub(crate) struct Presentation {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoContext1,
    engine: ID3D11VideoDevice,
    formats: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    size: (u16, u16),
}

impl Presentation {
    pub(crate) fn new(
        device: &GpuDevice,
        size: (u16, u16),
        matrix: YuvMatrix,
    ) -> windows::core::Result<Self> {
        let device = device.device().clone();
        let width = u32::from(size.0);
        let height = u32::from(size.1);
        let hz = DXGI_RATIONAL {
            Numerator: 30,
            Denominator: 1,
        };
        // SAFETY: the application supplies the renderer device, with no
        // single-thread flag. Serialize access before sharing its context.
        unsafe {
            protect(&device)?;
            let context = device.GetImmediateContext()?;
            let engine: ID3D11VideoDevice = device.cast()?;
            let video: ID3D11VideoContext1 = context.cast()?;
            let formats =
                engine.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: hz,
                    InputWidth: width,
                    InputHeight: height,
                    OutputFrameRate: hz,
                    OutputWidth: width,
                    OutputHeight: height,
                    Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                })?;
            let processor = engine.CreateVideoProcessor(&formats, 0)?;
            let visible = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            video.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&visible));
            video.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&visible));
            video.VideoProcessorSetOutputTargetRect(&processor, true, Some(&visible));
            video.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                match matrix {
                    YuvMatrix::Bt709 => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    YuvMatrix::Bt601 => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
                },
            );
            video.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            Ok(Self {
                device,
                context,
                video,
                engine,
                formats,
                processor,
                size,
            })
        }
    }

    pub(crate) fn convert(&self, sample: &IMFSample) -> windows::core::Result<WindowsPicture> {
        let (width, height) = (u32::from(self.size.0), u32::from(self.size.1));
        // SAFETY: the sample retains its decoder slice until the blit is
        // queued on the same protected device. Each output owns its texture,
        // so neither the decoder nor a later frame can overwrite it.
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut raw = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            if raw.is_null() {
                return Err(E_FAIL.into());
            }
            let source = ID3D11Texture2D::from_raw(raw);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut desc);
            let slice = buffer.GetSubresourceIndex()?;
            if desc.Format != DXGI_FORMAT_NV12
                || desc.Width < width
                || desc.Height < height
                || desc.MipLevels != 1
                || slice >= desc.ArraySize
                || source.GetDevice()? != self.device
            {
                return Err(E_FAIL.into());
            }
            let mut input = None;
            self.engine.CreateVideoProcessorInputView(
                &source,
                &self.formats,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV {
                            MipSlice: 0,
                            ArraySlice: slice,
                        },
                    },
                    ..Default::default()
                },
                Some(&mut input),
            )?;
            let texture =
                texture_bound(&self.device, (width, height), DXGI_FORMAT_B8G8R8A8_UNORM, 0)?;
            let mut view = None;
            self.engine.CreateVideoProcessorOutputView(
                &texture,
                &self.formats,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )?;
            let view = view.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(input),
                ..Default::default()
            }];
            let result = self
                .video
                .VideoProcessorBlt(&self.processor, &view, 0, &streams);
            std::mem::ManuallyDrop::drop(&mut streams[0].pInputSurface);
            result?;
            Ok(WindowsPicture {
                pooled: Arc::new(Pooled { texture }),
                device: self.device.clone(),
                context: self.context.clone(),
                size: self.size,
            })
        }
    }
}
