// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Starting the application around an encrypted installation. The platform
//! chooses storage, networking and device adapters. File recovery, service
//! registration, consent and presence have one startup sequence.

use crate::{
    installation::{self, EncryptedInstallationStore},
    native::Adapter,
    Channel, CredentialStore, FfiError, Opened, SkywalkCore,
};

pub(super) fn open(channel: Channel, start_fresh: bool) -> Result<Opened, FfiError> {
    #[cfg(target_os = "macos")]
    {
        std::thread::scope(|scope| {
            open_native(channel, start_fresh, crate::macos::startup_adapters(scope))
        })
    }
    #[cfg(not(target_os = "macos"))]
    open_native(channel, start_fresh, SkywalkCore::install_adapter)
}

fn open_native(
    channel: Channel,
    start_fresh: bool,
    install: impl FnMut(&SkywalkCore, Adapter) -> Result<(), FfiError>,
) -> Result<Opened, FfiError> {
    open_with(
        start_fresh,
        || {
            let store = EncryptedInstallationStore::open_production(channel)?;
            // An engine that cannot write its log file still has its recorder.
            if skywalk_log::write_to(&store.log_folder()).is_err() {
                tracing::warn!(target: skywalk::trace::STORAGE, "the engine log file could not be opened");
            }
            Ok(store)
        },
        || installation::start_fresh(channel),
        SkywalkCore::open_persistent,
        install,
    )
}

fn open_with(
    start_fresh: bool,
    store: impl Fn() -> Result<EncryptedInstallationStore, FfiError>,
    reset: impl FnOnce() -> Result<(), FfiError>,
    connect: impl Fn(Box<dyn CredentialStore>) -> Result<SkywalkCore, FfiError>,
    install: impl FnMut(&SkywalkCore, Adapter) -> Result<(), FfiError>,
) -> Result<Opened, FfiError> {
    let open = || {
        let store = store()?;
        let screenshot_grant = store.screenshot_grant();
        let screen_grant = store.screen_grant();
        let transfers = store.transfers();
        let core = connect(Box::new(store))?;
        Ok((core, screenshot_grant, screen_grant, transfers))
    };
    let (core, screenshot_grant, screen_grant, transfers) =
        installation::open_or_start_fresh(start_fresh, open, reset)?;
    core.inner.require_local_system_notice();
    core.prepare_file_jobs(&transfers)?;
    let backends = core.register_backends(Some(screenshot_grant), install);
    core.set_presence_links(true)?;
    Ok(Opened {
        core,
        backends,
        screen_grant,
    })
}

#[cfg(test)]
pub(super) mod fixture {
    use super::*;
    use std::{path::PathBuf, sync::Arc};

    /// One installation per channel in an isolated application directory.
    /// Only the key vault is in memory. Reopening must read the real store.
    pub(crate) struct Installation {
        root: PathBuf,
        channel: Channel,
        vault: Arc<installation::MemoryVault>,
    }

    impl Installation {
        pub(crate) fn new(channel: Channel) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let root = std::env::temp_dir()
                .join(format!("skywalk-composition-{}-{id}", std::process::id()));
            std::fs::create_dir(&root).expect("a fresh application folder");
            Self {
                root,
                channel,
                vault: Arc::new(installation::MemoryVault::new()),
            }
        }

        pub(crate) fn engine(&self) -> PathBuf {
            #[cfg(target_os = "linux")]
            let folder = self.channel.linux_folder();
            #[cfg(not(target_os = "linux"))]
            let folder = self.channel.folder();
            self.root.join(folder).join("engine")
        }

        pub(crate) fn files(&self) -> PathBuf {
            let dir = self.root.join("files");
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        pub(super) fn prepare(&self) -> Result<PathBuf, FfiError> {
            EncryptedInstallationStore::prepare_channel_fixture(&self.root, self.channel)
        }

        /// Open the real installation, leaving device registration to the
        /// service fixture. Tests can install their own media and input
        /// providers without prompting the person using this computer.
        pub(crate) fn open_without_devices(&self) -> SkywalkCore {
            let opened = self
                .open(|_, _| {
                    Err(FfiError::Unsupported {
                        message: "no adapter in this fixture".into(),
                    })
                })
                .unwrap();
            crate::unattended(&opened.core);
            opened.core
        }

        pub(crate) fn open(
            &self,
            install: impl FnMut(&SkywalkCore, Adapter) -> Result<(), FfiError>,
        ) -> Result<Opened, FfiError> {
            open_with(
                false,
                || EncryptedInstallationStore::open_fixture(&self.prepare()?, self.vault.clone()),
                || panic!("a normal open never resets the installation"),
                SkywalkCore::open_persistent_direct,
                install,
            )
        }
    }

    impl Drop for Installation {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fixture::Installation, *};
    use crate::{FfiAvailabilityReason, FfiCapability};

    struct Terminal;

    impl skywalk::terminal::HostTerminalFactory for Terminal {
        fn open(
            &self,
            _: skywalk::terminal::TerminalSize,
            _: skywalk::BackendStartup,
        ) -> Result<skywalk::terminal::TerminalBackend, skywalk::Error> {
            panic!("registration must never open a shell");
        }
    }

    struct Display;
    impl skywalk::HostCapture for Display {
        fn monitor(&self) -> (u16, u16) {
            (640, 480)
        }
    }

    #[test]
    fn registration_uses_channel_paths_and_losing_adapters_keeps_files_available() {
        for channel in [Channel::Stable, Channel::PreRelease, Channel::Dev] {
            let installation = Installation::new(channel);
            let engine = installation.engine();
            let mut capture = None;
            let mut grant = None;
            let opened = installation
                .open(|core, adapter| match adapter {
                    Adapter::Terminal => core
                        .inner
                        .set_terminal_factory(Some(std::sync::Arc::new(Terminal)))
                        .map_err(crate::map_error),
                    Adapter::Video => {
                        capture = Some(
                            core.inner
                                .register_capture(
                                    Box::new(Display),
                                    skywalk::CaptureSharing::Exclusive,
                                )
                                .map_err(crate::map_error)?,
                        );
                        core.set_video_codecs(
                            skywalk::VideoCodecCaps::h264_full(640, 480, "synthetic").into(),
                        )
                    }
                    Adapter::Snapshot(path) => {
                        grant = path;
                        Err(FfiError::SystemRefused {
                            message: "private diagnostic".into(),
                        })
                    }
                    _ => Err(FfiError::Unsupported {
                        message: "private diagnostic".into(),
                    }),
                })
                .unwrap();
            assert_eq!(opened.screen_grant, engine.join("screen-grant"));
            assert_eq!(grant, Some(engine.join("screenshot-grant")));
            assert!(engine.join("transfers").is_dir());
            assert!(engine.join("installation.sqlite3").is_file());
            let mut names = Vec::new();
            for backend in &opened.backends {
                names.push(backend.name.as_str());
                assert_eq!(
                    backend.ready,
                    matches!(backend.name.as_str(), "terminal" | "video" | "filesystem")
                );
                assert_eq!(backend.error.is_none(), backend.ready);
                if let Some(message) = &backend.error {
                    assert!(!message.contains("private diagnostic"));
                }
            }
            assert_eq!(
                names,
                [
                    "system",
                    "terminal",
                    "power",
                    "clipboard",
                    "video",
                    "filesystem",
                    "snapshot"
                ]
            );
            let core = &opened.core;
            let available = |capability| core.capability_availability(None, capability).unwrap();
            assert!(available(FfiCapability::DesktopView).available);
            assert!(!available(FfiCapability::Clipboard).available);
            assert!(available(FfiCapability::Terminal).available);
            core.disable_terminal().unwrap();
            assert!(available(FfiCapability::Terminal)
                .reasons
                .contains(&FfiAvailabilityReason::MissingImplementation));
            assert!(core.capabilities().h264_encode);
            drop(capture.take());
            assert!(!core.capabilities().h264_encode);
            assert!(available(FfiCapability::DesktopView)
                .reasons
                .contains(&FfiAvailabilityReason::MissingImplementation));
            assert!(core.capabilities().file_transfer);
            core.shutdown();
        }
    }

    #[test]
    fn an_unusable_transfer_path_refuses_startup_before_registering_an_adapter() {
        let installation = Installation::new(Channel::Dev);
        let path = installation.prepare().unwrap().join("transfers");
        std::fs::write(&path, b"preserve").unwrap();
        let result = installation.open(|_, _| panic!("registration must not run"));
        assert_eq!(result.err(), Some(FfiError::StoreUnavailable));
        assert_eq!(std::fs::read(path).unwrap(), b"preserve");
    }
}
