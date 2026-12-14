// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Native runtime registration. This installs factories, never starts capture or a shell.
use crate::{error::map_error, FfiError, VnilinkCore};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct FfiNativeBackend {
    pub name: String,
    pub ready: bool,
    pub error: Option<String>,
}
/// The registrations that need a platform adapter. Filesystem access is
/// provided directly by the engine on every platform.
pub(super) enum Adapter {
    System,
    Terminal,
    Power,
    Clipboard,
    Video,
    Snapshot(Option<std::path::PathBuf>),
}

impl VnilinkCore {
    /// `screenshot_grant` is where screenshots keep the system's grant to
    /// read the screen, where one is kept (the desktop portal's, on Linux).
    pub fn initialize_native_backends(
        &self,
        screenshot_grant: Option<std::path::PathBuf>,
    ) -> Vec<FfiNativeBackend> {
        self.register_backends(screenshot_grant, Self::install_adapter)
    }

    pub(super) fn install_adapter(&self, adapter: Adapter) -> Result<(), FfiError> {
        match adapter {
            Adapter::System => self.enable_native_system_actions(),
            Adapter::Terminal => self.enable_default_native_terminal(),
            Adapter::Power => self.enable_native_power(true),
            Adapter::Clipboard => self.enable_native_clipboard(),
            Adapter::Video => self.prepare_native_video(),
            Adapter::Snapshot(grant) => self.enable_native_snapshot(grant),
        }
    }

    pub(super) fn register_backends(
        &self,
        screenshot_grant: Option<std::path::PathBuf>,
        mut install: impl FnMut(&Self, Adapter) -> Result<(), FfiError>,
    ) -> Vec<FfiNativeBackend> {
        let operations = [
            ("system", install(self, Adapter::System)),
            ("terminal", install(self, Adapter::Terminal)),
            ("power", install(self, Adapter::Power)),
            ("clipboard", install(self, Adapter::Clipboard)),
            ("video", install(self, Adapter::Video)),
            ("filesystem", self.enable_filesystem_access()),
            (
                "snapshot",
                install(self, Adapter::Snapshot(screenshot_grant)),
            ),
        ];
        operations
            .into_iter()
            .map(|(name, result)| FfiNativeBackend {
                name: name.into(),
                ready: result.is_ok(),
                // Backend diagnostics never contain source paths, device payloads or secrets.
                error: result
                    .err()
                    .map(|_| format!("The native {name} backend could not be initialized")),
            })
            .collect()
    }
    pub fn enable_native_clipboard(&self) -> Result<(), FfiError> {
        self.install_clipboard(Box::new(crate::native_clipboard::NativeClipboard::open()?))
    }
    pub(crate) fn prepare_window_decoders(&self) -> Result<(), FfiError> {
        // The window draws the other computer's pointer itself, so a host
        // that can report it leaves it out of the picture.
        self.inner.set_cursor_receiver(true).map_err(map_error)?;
        // The native probes still decide which live codecs work. Do not
        // infer hardware decoding from a codec's encoder probe.
        let stills = vnilink_media::supports_stills();
        self.inner
            .set_window_decoders(
                vnilink::VideoCodec::ALL
                    .iter()
                    .copied()
                    .map(|codec| vnilink::WindowDecoder {
                        codec,
                        hardware: false,
                        bt601: false,
                        chroma444: stills && codec == vnilink::VideoCodec::Av1,
                    })
                    .collect(),
            )
            .map_err(map_error)
    }

    pub fn prepare_native_video(&self) -> Result<(), FfiError> {
        self.prepare_window_decoders()?;
        #[cfg(target_os = "macos")]
        {
            self.prepare_mac_video()
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            #[cfg(target_os = "linux")]
            let mut caps = vnilink_linux::video_codec_caps();
            #[cfg(windows)]
            let mut caps = vnilink_windows::probe_video_codecs();
            merge_codecs(&mut caps, vnilink_media::probe_software_codecs());
            if caps.can_encode() && (caps.max_width == 0 || caps.max_height == 0) {
                caps.max_width = caps.max_width.max(4096);
                caps.max_height = caps.max_height.max(4096);
            }
            let supported = caps.can_encode() || caps.can_decode();
            self.inner.set_video_codecs(caps).map_err(map_error)?;
            if supported {
                Ok(())
            } else {
                Err(map_error(vnilink::Error::Unsupported(
                    "no native video codec is available",
                )))
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            Err(map_error(vnilink::Error::Unsupported(
                "native video backend",
            )))
        }
    }
    /// Installs the one-shot screenshot capture. Registration does not prompt or capture.
    pub fn enable_native_snapshot(
        &self,
        screenshot_grant: Option<std::path::PathBuf>,
    ) -> Result<(), FfiError> {
        #[cfg(target_os = "macos")]
        let factory = Arc::new(vnilink_macos::MacSnapshot);
        #[cfg(target_os = "linux")]
        let factory = Arc::new(vnilink_linux::LinuxSnapshot::new(screenshot_grant));
        #[cfg(windows)]
        let factory = Arc::new(vnilink_windows::WindowsSnapshot);
        // macOS and Windows keep their own consent; they need no file.
        #[cfg(not(target_os = "linux"))]
        let _ = screenshot_grant;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            self.inner
                .set_snapshot_factory(Some(factory))
                .map_err(map_error)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = self;
            Err(map_error(vnilink::Error::Unsupported("screen snapshot")))
        }
    }
    /// The application asks for OS consent itself; this path never opens an OS prompt.
    pub fn enable_native_input_without_prompt(&self) -> Result<(), FfiError> {
        self.inner
            .enable_os_input_without_prompt()
            .map_err(map_error)
    }
}

/// A hardware encoder and its software decoder are two halves of one offer.
#[cfg(any(test, target_os = "linux", windows))]
fn merge_codecs(caps: &mut vnilink::VideoCodecCaps, software: Vec<vnilink::CodecSupport>) {
    for native in std::mem::replace(&mut caps.additional, software) {
        if let Some(entry) = caps.additional.iter_mut().find(|c| c.codec == native.codec) {
            entry.encode |= native.encode;
            entry.decode |= native.decode;
            entry.hardware |= native.hardware;
        } else {
            caps.additional.push(native);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vnilink::{CodecSupport, VideoCodec, VideoCodecCaps};

    #[test]
    fn native_and_software_probes_share_one_offer_per_codec() {
        let hevc = CodecSupport {
            codec: VideoCodec::H265,
            encode: true,
            decode: false,
            hardware: true,
        };
        let av1 = CodecSupport {
            codec: VideoCodec::Av1,
            ..hevc
        };
        let vp9 = CodecSupport {
            codec: VideoCodec::Vp9,
            encode: false,
            decode: true,
            hardware: false,
        };
        let mut caps = VideoCodecCaps {
            additional: vec![hevc.clone(), av1.clone()],
            ..VideoCodecCaps::h264_full(1920, 1080, "test")
        };
        merge_codecs(
            &mut caps,
            vec![
                CodecSupport {
                    codec: VideoCodec::H265,
                    ..vp9
                },
                vp9.clone(),
            ],
        );
        caps.validate().unwrap();
        assert_eq!(
            caps.additional,
            [
                CodecSupport {
                    decode: true,
                    ..hevc
                },
                vp9,
                av1
            ]
        );
        assert!(caps.supports_decode(VideoCodec::H264));
        assert_eq!((caps.max_width, caps.max_height), (1920, 1080));
    }
}
