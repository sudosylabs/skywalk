// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Native picture import and pixel upload shared by desktop and camera tabs.

use gpui_kit::{Bounds, DevicePixels, DynamicTexture, Point, Size, Window};
#[cfg(windows)]
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Upload {
    Replaced,
    Updated,
    Failed,
}

/// A paint operation keeps the frame's native storage alive even if the
/// next poll replaces the prepared picture before the scene is retired.
#[derive(Clone)]
pub enum Image {
    Uploaded(DynamicTexture),
    #[cfg(windows)]
    Direct(Rc<gpui_d3d11::fast::ImportedTexture>),
    #[cfg(target_os = "macos")]
    Surface(skywalk_app::VideoSurface),
}

impl Image {
    pub fn paint(&self, at: Bounds<gpui_kit::Pixels>, window: &mut Window) -> Result<(), String> {
        match self {
            #[cfg(windows)]
            Self::Direct(texture) => {
                if !texture.available() {
                    return Err("the display device changed".into());
                }
                window
                    .paint_dynamic_texture(at, texture.handle())
                    .map_err(|error| error.to_string())
            }
            Self::Uploaded(texture) => window
                .paint_dynamic_texture(at, *texture)
                .map_err(|error| error.to_string()),
            #[cfg(target_os = "macos")]
            Self::Surface(buffer) => {
                window.paint_surface(at, buffer.clone());
                Ok(())
            }
        }
    }
}

pub struct Texture {
    pub texture: Image,
    pub size: Size<u32>,
}

impl Texture {
    /// Holds `pixels`, a BGRA picture `size` big with `stride` bytes from one row to the next;
    /// `None`, logged, when the GPU won't take it.
    pub fn new(size: Size<u32>, pixels: &[u8], stride: u32, window: &mut Window) -> Option<Self> {
        match window.create_dynamic_texture(device_size(size), pixels, stride) {
            Ok(texture) => Some(Self {
                texture: Image::Uploaded(texture),
                size,
            }),
            Err(error) => {
                tracing::warn!(%error, "the picture could not be drawn");
                None
            }
        }
    }

    /// Puts a picture into `shown`: over the one there when they are the same size, else in
    /// a new texture. Says whether the texture is new, which needs the view drawn again.
    pub fn show(
        shown: &mut Option<Self>,
        frame: &crate::desktop::Frame,
        window: &mut Window,
    ) -> Upload {
        let size = frame.size();
        #[cfg(target_os = "macos")]
        if let Some(buffer) = frame.video_surface() {
            *shown = Some(Self {
                texture: Image::Surface(buffer),
                size,
            });
            return Upload::Replaced;
        }
        #[cfg(windows)]
        if let Some(texture) = frame.video_surface() {
            match gpui_d3d11::fast::import_bgra(&texture) {
                Ok(import) => {
                    *shown = Some(Self {
                        texture: Image::Direct(Rc::new(import)),
                        size,
                    });
                    return Upload::Replaced;
                }
                Err(error) => {
                    tracing::debug!(%error, "using a pixel upload after D3D11 import failed")
                }
            }
        }
        let pixels = frame.pixels();
        let stride = frame.stride() as u32;
        if let Some(Self {
            texture: Image::Uploaded(texture),
            ..
        }) = shown.as_ref().filter(|texture| texture.size == size)
        {
            let whole = Bounds::new(Point::default(), device_size(size));
            if let Err(error) = window.update_dynamic_texture(*texture, whole, pixels, stride) {
                tracing::debug!(%error, "a picture was skipped");
                return Upload::Failed;
            }
            return Upload::Updated;
        }
        let Some(next) = Self::new(size, pixels, stride, window) else {
            return Upload::Failed;
        };
        *shown = Some(next);
        Upload::Replaced
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        match &self.texture {
            Image::Uploaded(texture) => texture.remove(),
            #[cfg(target_os = "macos")]
            Image::Surface(_) => {}
            #[cfg(windows)]
            Image::Direct(_) => {}
        }
    }
}

fn device_size(size: Size<u32>) -> Size<DevicePixels> {
    Size {
        width: DevicePixels(size.width as i32),
        height: DevicePixels(size.height as i32),
    }
}

/// Run on a Metal-capable Mac. Verify the actual GPUI shader, channel order,
/// clipping and retention after the issuing caller has released the buffer.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a Metal device"]
fn metal_paints_the_retained_bgra_surface() -> Result<(), Box<dyn std::error::Error>> {
    use gpui_kit::{ContentMask, PaintSurface, ScaledPixels, Scene, size};
    use objc2_core_foundation::{CFDictionary, CFRetained, CFType};
    use objc2_core_video::*;
    use std::ptr::NonNull;
    let properties = CFDictionary::<CFType, CFType>::empty();
    // SAFETY: this is a process-lifetime CoreVideo key.
    let key = unsafe { kCVPixelBufferIOSurfacePropertiesKey };
    let attributes = CFDictionary::from_slices(&[key], &[&*properties]);
    let mut buffer = std::ptr::null_mut();
    // SAFETY: the live attributes request an IOSurface and buffer is writable.
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            64,
            32,
            kCVPixelFormatType_32BGRA,
            Some(attributes.as_opaque()),
            NonNull::from(&mut buffer),
        )
    };
    assert_eq!(status, kCVReturnSuccess, "create a BGRA surface");
    // SAFETY: creation transferred one retained reference.
    let buffer = unsafe { CFRetained::from_raw(NonNull::new(buffer).unwrap()) };
    // SAFETY: this test is the sole writer until it unlocks the 64 by 32
    // buffer. Fill only its visible pixels, respecting the native row pitch.
    unsafe {
        assert_eq!(
            CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::empty()),
            kCVReturnSuccess
        );
        let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
        let pitch = CVPixelBufferGetBytesPerRow(&buffer);
        assert!(!base.is_null() && pitch >= 256);
        for row in 0..32 {
            for x in 0..64 {
                base.add(row * pitch + x * 4)
                    .cast::<[u8; 4]>()
                    .write([19, 53, 201, 255]);
            }
        }
        assert_eq!(
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::empty()),
            kCVReturnSuccess
        );
    }
    let area = |w| Bounds::new(Point::default(), size(ScaledPixels(w), ScaledPixels(32.)));
    let mut scene = Scene::default();
    scene.insert_primitive(PaintSurface {
        order: 0,
        bounds: area(64.),
        content_mask: ContentMask { bounds: area(40.) },
        image_buffer: buffer.clone(),
    });
    drop(buffer);
    scene.finish();
    let mut renderer = gpui_apple::metal_renderer::MetalRenderer::new_headless(Default::default())?;
    let image = renderer.render_scene_to_image(&scene, size(DevicePixels(64), DevicePixels(32)))?;
    assert_eq!(
        image.get_pixel(10, 10).0,
        [201, 53, 19, 255],
        "retain exact channels"
    );
    assert_ne!(
        image.get_pixel(60, 10).0,
        [201, 53, 19, 255],
        "clip to the tab"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires an isolated process and a D3D11 video device"]
fn renderer_owns_the_decoded_texture_until_device_replacement() {
    use gpui_d3d11::{D3D11Session, fast};

    skywalk_app::set_renderer_device(fast::presentation_device);
    let first = D3D11Session::new(true).unwrap();
    fast::install_test_device(&first);
    let picture = skywalk_app::Picture::test_video_picture();
    let surface = picture.video_surface().expect("native H.264 picture");
    let registered = fast::import_bgra(&surface).unwrap();
    assert!(picture.pixels()[2].abs_diff(180) < 12);
    drop(picture);
    assert!(registered.available());
    fast::release_dynamic_texture_device();
    assert!(!registered.available());
    let second = D3D11Session::new(true).unwrap();
    fast::install_test_device(&second);
    assert!(fast::import_bgra(&surface).is_err());
    let fresh = skywalk_app::Picture::test_video_picture()
        .video_surface()
        .unwrap();
    let imported = fast::import_bgra(&fresh).unwrap();
    drop(fresh);
    drop(registered);
    assert!(imported.available());
    drop(imported);
    fast::release_dynamic_texture_device();
}
