// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

use crate::tests::filesystem_location::FilesystemLocation;
use crate::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
enum Applied {
    Input(vnilink::InputEvent),
    Text(String),
}
struct Desktop(Arc<Mutex<Vec<Applied>>>);
impl vnilink::HostDesktop for Desktop {
    fn apply(&mut self, event: vnilink::InputEvent) -> Result<(), vnilink::Error> {
        self.0.lock().unwrap().push(Applied::Input(event));
        Ok(())
    }
    fn type_text(&mut self, text: &str) -> Result<(), vnilink::Error> {
        self.0.lock().unwrap().push(Applied::Text(text.into()));
        Ok(())
    }
    fn monitor(&self) -> (u16, u16) {
        (1920, 1080)
    }
}
struct Capture;
impl vnilink::HostCapture for Capture {
    fn monitor(&self) -> (u16, u16) {
        (1920, 1080)
    }
}
struct Pasteboard(Arc<Mutex<Option<String>>>);
impl ClipboardWriter for Pasteboard {
    fn set_text(&self, text: String) -> Result<(), FfiError> {
        *self.0.lock().unwrap() = Some(text);
        Ok(())
    }
}
fn core() -> VnilinkCore {
    let core = VnilinkCore {
        inner: Arc::new(
            Core::start(CoreConfig {
                listen: Listen::Loopback,
                relay: RelaySettings::custom(vec![CustomRelay::new("http://127.0.0.1:9").unwrap()])
                    .unwrap(),
                ..CoreConfig::default()
            })
            .unwrap(),
        ),
        previews: Mutex::new(HashMap::new()),
        next_preview: AtomicU64::new(1),
        audio_coordinator: Arc::new(audio_native::AudioCoordinator::default()),
    };
    crate::unattended(&core);
    core
}

fn full_codecs() -> FfiVideoCodecCaps {
    vnilink::VideoCodecCaps::h264_full(4096, 4096, "test").into()
}

fn empty_codecs() -> FfiVideoCodecCaps {
    vnilink::VideoCodecCaps::default().into()
}
fn pair(host: &VnilinkCore, controller: &VnilinkCore, clipboard: bool, transfer: bool) {
    host.set_video_codecs(full_codecs()).unwrap();
    controller.set_video_codecs(full_codecs()).unwrap();
    host.inner.set_capture(Box::new(Capture)).unwrap();
    pair_registered(host, controller, clipboard, transfer);
}

fn pair_registered(host: &VnilinkCore, controller: &VnilinkCore, clipboard: bool, transfer: bool) {
    controller
        .accept_invitation(host.create_invitation(60).unwrap())
        .unwrap();
    host.accept_invitation(controller.create_invitation(60).unwrap())
        .unwrap();
    host.set_desktop_sharing(true, true, clipboard, transfer)
        .unwrap();
    host.start_hosting().unwrap();
}

/// `controller`'s services connection to `host`, once active.
fn services_connection(host: &VnilinkCore, controller: &VnilinkCore) -> crate::FfiSessionInfo {
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(controller, pending.id);
    controller.controller_session(pending.id).unwrap()
}

#[test]
fn service_admission_separates_identity_sharing_decline_and_silence() -> Result<(), FfiError> {
    let host = core();
    let controller = core();
    assert!(matches!(
        controller.begin_connect_services(host.endpoint_id()),
        Err(FfiError::NotPaired)
    ));
    pair(&host, &controller, false, false);
    host.set_sharing_policy(FfiSharingPolicyUpdate {
        camera: Some(false),
        unattended: Some(false),
        ..Default::default()
    })?;
    let parent = services_connection(&host, &controller);
    let ask = || {
        let (send, received) = std::sync::mpsc::channel();
        controller.admit(
            parent.id,
            parent.generation,
            FfiServiceKind::Camera,
            move |answer| {
                send.send(answer).expect("the tab still awaits admission");
            },
        );
        received
    };
    let receive = |answer: std::sync::mpsc::Receiver<_>| {
        answer
            .recv_timeout(Duration::from_secs(8))
            .expect("an admission answer")
    };
    assert_eq!(receive(ask()), Err(FfiError::Unauthorized));
    host.set_service_sharing(FfiServiceKind::Camera, true)?;
    let events = host.inner.subscribe()?;
    let answer = ask();
    let request = crate::wait::event(&events, "the owner to be asked", |event| match event {
        vnilink::CoreEvent::AdmissionRequested { request_id, .. } => Some(request_id),
        _ => None,
    });
    host.answer_admission_request(request, false)?;
    assert_eq!(receive(answer), Err(FfiError::Declined));
    host.inner
        .set_admission_timing(Duration::from_millis(100), Duration::ZERO);
    assert_eq!(receive(ask()), Err(FfiError::Unanswered));
    Ok(())
}

/// `controller`'s services connection to `host`, once active, and a
/// Desktop service on it: where a viewer's input goes.
fn neutral_desktop(
    host: &VnilinkCore,
    controller: &VnilinkCore,
) -> (crate::FfiSessionInfo, Arc<crate::services::DesktopService>) {
    let parent = services_connection(host, controller);
    let owner = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Desktop)
        .unwrap();
    let desktop = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    (parent, desktop)
}

#[test]
fn service_handles_and_cancellation_cross_the_ffi_boundary() {
    let host = core();
    let controller = core();
    pair(&host, &controller, false, true);
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let scratch = Scratch(std::env::temp_dir().join(format!(
            "vnilink-app-service-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    std::fs::create_dir(&scratch.0).unwrap();
    host.inner.enable_filesystem_access().unwrap();
    let host_files = FilesystemLocation::on(&host.inner, &scratch.0);
    let session = services_connection(&host, &controller);
    let events = controller.subscribe_events().unwrap();
    let desktop = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Desktop)
        .unwrap();
    let files = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Files)
        .unwrap();
    let old = controller
        .service_lease(desktop.id, desktop.generation)
        .unwrap();
    let kept = controller
        .service_lease(files.id, files.generation)
        .unwrap();
    assert!(
        controller
            .remote_service_support(session.id, session.generation)
            .unwrap()
            .files
    );
    let pipe = controller
        .open_files_service(files.id, files.generation)
        .unwrap();
    pipe.mkdir(host_files.root, host_files.path(""), "folder".into())
        .unwrap();
    let page = pipe
        .list(host_files.root, host_files.path(""), 0, 20)
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    pipe.rename(
        host_files.root,
        host_files.path(""),
        "folder".into(),
        Some(page.entries[0].token),
        "renamed".into(),
    )
    .unwrap();
    assert!(scratch.0.join("renamed").is_dir());
    assert_eq!(host.hosted_services().unwrap().len(), 1);
    assert_eq!(old.info(), desktop);
    assert_eq!(
        controller
            .service_connection(files.id, files.generation)
            .unwrap(),
        session
    );
    controller
        .close_controller_service(desktop.id, desktop.generation)
        .unwrap();
    assert!(old.is_cancelled());
    assert!(!kept.is_cancelled());
    assert_eq!(
        controller.controller_service(desktop.id).unwrap().phase,
        FfiServicePhase::Closed {
            cause: FfiCloseCause::OwnerClose,
        }
    );
    assert_eq!(controller.controller_session(session.id).unwrap(), session);
    let changed: Vec<_> = events
        .poll(64)
        .into_iter()
        .filter_map(|event| {
            if let FfiEvent::ServiceChanged { service } = event {
                Some(service)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(changed.len(), 3);
    assert_eq!(changed[0], desktop);
    assert_eq!(changed[1], files);
    assert_eq!(
        changed[2].phase,
        FfiServicePhase::Closed {
            cause: FfiCloseCause::OwnerClose,
        }
    );
    pipe.close();
    crate::wait::wait_until("the closed service to settle on both sides", || {
        pipe.is_cancelled() && host.hosted_services().unwrap().is_empty()
    });
    controller.forget_controller_service(desktop.id).unwrap();
    controller.shutdown();
    assert!(kept.is_cancelled());
}

#[test]
fn native_desktop_contract_covers_shortcuts_clipboard_and_bidirectional_files() {
    use crate::{composition::fixture::Installation, native::Adapter};
    let hosting = Installation::new(Channel::Stable);
    let controlling = Installation::new(Channel::Dev);
    let input = Arc::new(Mutex::new(Vec::new()));
    let pasteboard = Arc::new(Mutex::new(None));
    let host = hosting
        .open(|core, adapter| match adapter {
            Adapter::Video => {
                core.inner
                    .set_desktop(Box::new(Desktop(input.clone())))
                    .map_err(map_error)?;
                core.inner
                    .set_capture(Box::new(Capture))
                    .map_err(map_error)?;
                core.set_video_codecs(full_codecs())
            }
            Adapter::Clipboard => core.install_clipboard(Box::new(Pasteboard(pasteboard.clone()))),
            _ => Err(FfiError::Unsupported {
                message: "no adapter in this fixture".into(),
            }),
        })
        .unwrap()
        .core;
    let controller = controlling
        .open(|core, adapter| match adapter {
            Adapter::Video => core.set_video_codecs(full_codecs()),
            _ => Err(FfiError::Unsupported {
                message: "no adapter in this fixture".into(),
            }),
        })
        .unwrap()
        .core;
    crate::unattended(&host);
    let host_dir = hosting.files();
    let controller_dir = controlling.files();
    let host_files = FilesystemLocation::on(&host.inner, &host_dir);
    let controller_files = FilesystemLocation::on(&controller.inner, &controller_dir);
    pair_registered(&host, &controller, true, true);
    crate::wait::presence_link(&controller, &host);
    controller
        .set_desktop_sharing(false, false, false, true)
        .unwrap();
    // Keys and the clipboard go on a Desktop service, by the same path as
    // the Mac native adapters'; files on a Files service beside it.
    let (keys, desktop) = neutral_desktop(&host, &controller);
    for (usage, down, text) in [
        (227, true, ""),
        (6, true, "c"),
        (6, false, ""),
        (227, false, ""),
        (4, true, "é"),
        (4, false, ""),
    ] {
        desktop
            .submit_local_key(usage, down, text.into(), false)
            .unwrap();
    }
    let expected = vec![
        Applied::Input(vnilink::InputEvent::key_down(227)),
        Applied::Input(vnilink::InputEvent::key_down(6)),
        Applied::Input(vnilink::InputEvent::key_up(6)),
        Applied::Input(vnilink::InputEvent::key_up(227)),
        Applied::Text("é".into()),
    ];
    crate::wait::wait_until(
        "the native shortcut and text sequence to be applied",
        || *input.lock().unwrap() == expected,
    );
    desktop
        .submit_clipboard("clipboard fixture 📝".into())
        .unwrap();
    assert_eq!(
        *pasteboard.lock().unwrap(),
        Some("clipboard fixture 📝".into())
    );
    drop(desktop);
    let files = controller
        .attach_controller_service(keys.id, keys.generation, FfiServiceKind::Files)
        .unwrap();
    let pipe = controller
        .open_files_service(files.id, files.generation)
        .unwrap();
    std::fs::write(controller_dir.join("sent.bin"), [0, 255, 10]).unwrap();
    std::fs::write(host_dir.join("returned.bin"), [4, 2]).unwrap();
    let up = pipe
        .upload(
            controller_files.root,
            controller_files.path(""),
            vec!["sent.bin".to_owned()],
            host_files.root,
            host_files.path(""),
        )
        .unwrap();
    let down = pipe
        .download(
            host_files.root,
            host_files.path(""),
            vec!["returned.bin".to_owned()],
            controller_files.root,
            controller_files.path(""),
        )
        .unwrap();
    // Reading snapshots must suffice. Polling a job here would drive it by
    // hand and hide an installation that forgot to start its worker.
    crate::wait::wait_until("both installed drivers to finish the copies", || {
        let complete = |jobs: Vec<FfiJobSnapshot>| {
            jobs.len() == 2 && jobs.iter().all(|job| job.state == FfiJobState::Complete)
        };
        complete(pipe.jobs().unwrap()) && complete(host.job_list().unwrap())
    });
    assert_eq!(
        std::fs::read(host_dir.join("sent.bin")).unwrap(),
        [0, 255, 10]
    );
    assert_eq!(
        std::fs::read(controller_dir.join("returned.bin")).unwrap(),
        [4, 2]
    );
    let identity = controller.endpoint_id();
    pipe.close();
    drop(pipe);
    controller.disconnect().unwrap();
    controller.shutdown();
    drop(controller);

    // Reopen the encrypted installation without video. The identity,
    // pairing and both job journals must survive the loss of that backend.
    let reopened =
        crate::wait::wait_for(
            "the installation lease to be released",
            || match controlling.open(|_, _| {
                Err(FfiError::Unsupported {
                    message: "adapter unavailable".into(),
                })
            }) {
                Err(FfiError::StoreUnavailable) => None,
                result => Some(result.unwrap()),
            },
        );
    let restored = &reopened.core;
    assert_eq!(restored.endpoint_id(), identity);
    assert_eq!(
        restored.snapshot().unwrap().devices[0].endpoint_id,
        host.endpoint_id()
    );
    assert!(!restored.capabilities().h264_decode);
    assert!(restored.capabilities().file_transfer);
    for id in [up, down] {
        assert_eq!(
            restored.job_snapshot(id).unwrap().state,
            FfiJobState::Complete
        );
    }
    restored.shutdown();
    host.shutdown();
}

#[test]
fn native_clipboard_and_file_delivery_still_require_their_own_grants() {
    let host = core();
    let controller = core();
    let pasteboard = Arc::new(Mutex::new(None));
    host.inner
        .set_desktop(Box::new(Desktop(Arc::new(Mutex::new(Vec::new())))))
        .unwrap();
    host.install_clipboard(Box::new(Pasteboard(pasteboard.clone())))
        .unwrap();
    pair(&host, &controller, false, false);
    let (connection, desktop) = neutral_desktop(&host, &controller);
    // Files opens on the Transfer grant alone.
    let files = controller
        .attach_controller_service(connection.id, connection.generation, FfiServiceKind::Files)
        .unwrap();
    assert!(matches!(
        controller.open_files_service(files.id, files.generation),
        Err(FfiError::TransferDenied)
    ));
    host.set_desktop_sharing(true, true, false, true).unwrap();
    controller
        .open_files_service(files.id, files.generation)
        .unwrap();
    // Files sharing grants no clipboard.
    assert_eq!(
        desktop.submit_clipboard("denied".into()),
        Err(FfiError::ClipboardDenied)
    );
    assert_eq!(*pasteboard.lock().unwrap(), None);
    controller.disconnect().unwrap();
    controller.shutdown();
    host.shutdown();
}

#[test]
fn service_jobs_cross_the_ffi_boundary() {
    let host = core();
    let controller = core();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let scratch = Scratch(std::env::temp_dir().join(format!(
            "vnilink-app-owned-jobs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    let host_root = scratch.0.join("host-root");
    let controller_root = scratch.0.join("controller-root");
    std::fs::create_dir_all(&host_root).unwrap();
    std::fs::create_dir_all(&controller_root).unwrap();
    host.prepare_file_jobs(&scratch.0.join("host-blobs"))
        .unwrap();
    controller
        .prepare_file_jobs(&scratch.0.join("controller-blobs"))
        .unwrap();
    host.inner.enable_filesystem_access().unwrap();
    let host_files = FilesystemLocation::on(&host.inner, &host_root);
    controller.inner.enable_filesystem_access().unwrap();
    let controller_files = FilesystemLocation::on(&controller.inner, &controller_root);
    pair(&host, &controller, false, true);
    controller
        .set_desktop_sharing(false, false, false, true)
        .unwrap();
    let session = services_connection(&host, &controller);
    let owner = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Files)
        .unwrap();
    let pipe = controller
        .open_files_service(owner.id, owner.generation)
        .unwrap();
    std::fs::write(controller_root.join("up.txt"), b"ffi upload").unwrap();
    std::fs::write(host_root.join("down.txt"), b"ffi download").unwrap();
    let up = controller
        .files_service_upload(
            owner.id,
            owner.generation,
            controller_files.root,
            controller_files.path(""),
            vec!["up.txt".to_owned()],
            host_files.root,
            host_files.path("uploaded"),
        )
        .unwrap();
    crate::wait::wait_until("the upload to finish", || {
        pipe.job_snapshot(up).unwrap().state == FfiJobState::Complete
    });
    assert_eq!(
        std::fs::read(host_root.join("uploaded/up.txt")).unwrap(),
        b"ffi upload"
    );
    // An installed driver can start a download immediately, including
    // creating destination folders. A conflict holds it before publication
    // until we close the owner, regardless of how quickly either side runs.
    let destination = controller_root.join("cancelled");
    std::fs::create_dir(&destination).unwrap();
    let existing = destination.join("down.txt");
    std::fs::write(&existing, b"local copy").unwrap();
    let down = controller
        .files_service_download(
            owner.id,
            owner.generation,
            host_files.root,
            host_files.path(""),
            vec!["down.txt".to_owned()],
            controller_files.root,
            controller_files.path("cancelled"),
        )
        .unwrap();
    assert_eq!(
        controller
            .files_service_jobs(owner.id, owner.generation)
            .unwrap()
            .len(),
        2
    );
    let conflict = crate::wait::wait_for("the download to ask before replacing", || {
        let job = pipe.job_snapshot(down).unwrap();
        (job.state == FfiJobState::WaitingDecision).then(|| job.conflict.unwrap())
    });
    pipe.close();
    let interrupted = crate::wait::wait_for("the owned job to be interrupted", || {
        let job = controller.job_snapshot(down).unwrap();
        (job.state == FfiJobState::Interrupted).then_some(job)
    });
    assert!(interrupted.conflict.is_none());
    assert_eq!(interrupted.files_done, 0);
    assert!(pipe
        .job_resolve(down, conflict, FfiConflictChoice::Replace, false)
        .is_err());
    assert_eq!(std::fs::read(existing).unwrap(), b"local copy");
    assert!(controller
        .files_service_download(
            owner.id,
            owner.generation,
            host_files.root,
            host_files.path(""),
            vec!["down.txt".to_owned()],
            controller_files.root,
            controller_files.path("later")
        )
        .is_err());
    assert_eq!(
        controller.controller_session(session.id).unwrap().phase,
        FfiSessionPhase::Active
    );
    controller.shutdown();
    host.shutdown();
}

#[test]
fn service_permissions_cross_ffi_without_enabling_missing_backends() {
    let host = core();
    let controller = core();
    pair(&host, &controller, false, true);
    let id = controller.endpoint_id();
    assert_eq!(
        host.service_permissions(id.clone()).unwrap(),
        FfiServicePermissions {
            desktop: true,
            files: true,
            terminal: false,
            camera: false,
            system_audio: false,
            microphone: false,
            recording: false,
            system_actions: false
        }
    );
    host.set_service_sharing(FfiServiceKind::Terminal, true)
        .unwrap();
    host.set_service_sharing(FfiServiceKind::Camera, true)
        .unwrap();
    host.set_service_sharing(FfiServiceKind::Files, false)
        .unwrap();
    assert_eq!(
        host.service_permissions(id.clone()).unwrap(),
        FfiServicePermissions {
            desktop: true,
            files: false,
            terminal: true,
            camera: true,
            system_audio: false,
            microphone: false,
            recording: false,
            system_actions: false
        }
    );
    // Legacy native authorization only changes its three legacy fields.
    host.set_desktop_sharing(true, true, false, true).unwrap();
    assert!(host.service_permissions(id.clone()).unwrap().terminal);
    // The host offers no terminal or camera it has no backend for.
    let session = services_connection(&host, &controller);
    let support = controller
        .remote_service_support(session.id, session.generation)
        .unwrap();
    assert!(!support.terminal && !support.camera);
    host.unpair(id.clone()).unwrap();
    assert!(matches!(
        host.service_permissions(id),
        Err(FfiError::NotPaired)
    ));
    assert!(host.sharing_policy().unwrap().terminal);
}

#[test]
fn neutral_connections_cross_ffi_without_desktop_or_transfer_grants() {
    let host = core();
    let controller = core();
    pair(&host, &controller, false, false);
    host.set_desktop_sharing(false, false, false, false)
        .unwrap();
    host.set_video_codecs(empty_codecs()).unwrap();
    controller.set_video_codecs(empty_codecs()).unwrap();
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, pending.id);
    let session = controller.controller_session(pending.id).unwrap();
    assert!(
        controller
            .remote_service_support(session.id, session.generation)
            .unwrap()
            .files
    );
    let owner = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Files)
        .unwrap();
    assert!(matches!(
        controller.open_files_service(owner.id, owner.generation),
        Err(FfiError::TransferDenied)
    ));
    host.set_service_sharing(FfiServiceKind::Files, true)
        .unwrap();
    let pipe = controller
        .open_files_service(owner.id, owner.generation)
        .unwrap();
    pipe.close();
    assert_eq!(
        controller.controller_session(session.id).unwrap().phase,
        FfiSessionPhase::Active
    );
}

#[test]
fn desktop_lifetime_crosses_ffi_without_closing_connection() {
    let host = core();
    let controller = core();
    pair(&host, &controller, false, true);
    let session = services_connection(&host, &controller);
    let owner = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Desktop)
        .unwrap();
    let handle = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    assert_eq!(handle.info(), owner);
    let files = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Files)
        .unwrap();
    let pipe = controller
        .open_files_service(files.id, files.generation)
        .unwrap();
    handle.close();
    assert!(handle.is_cancelled());
    assert_eq!(
        controller.controller_service(owner.id).unwrap().phase,
        FfiServicePhase::Closed {
            cause: FfiCloseCause::OwnerClose,
        }
    );
    assert!(!pipe.is_cancelled());
    assert_eq!(
        controller.controller_session(session.id).unwrap().phase,
        FfiSessionPhase::Active
    );
    assert!(matches!(
        controller.open_desktop_service(files.id, files.generation),
        Err(FfiError::InvalidSetting { .. })
    ));
}

#[test]
fn recording_ffi_checks_installation_and_consent_before_creating_files() {
    let host = core();
    let controller = core();
    pair(&host, &controller, false, false);
    let session = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, session.id);
    let session = controller.controller_session(session.id).unwrap();
    let owner = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Desktop)
        .unwrap();
    let desktop = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    let folder = std::env::temp_dir().join(format!(
        "vnilink-app-recording-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("test.mkv").to_string_lossy().into_owned();
    let limits = FfiRecordingLimits {
        max_bytes: 8 * 1024 * 1024,
        max_duration_ms: 10_000,
    };
    let denied = controller.start_desktop_recording(desktop.clone(), path.clone(), limits, None);
    assert_eq!(denied.err(), Some(FfiError::Unauthorized));
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    host.set_recording_sharing(true).unwrap();
    crate::wait::wait_until("the host's recording grant to reach the viewer", || {
        desktop.inner.recording_allowed().unwrap()
    });
    assert!(matches!(
        host.start_desktop_recording(desktop.clone(), path.clone(), limits, None),
        Err(FfiError::Unauthorized)
    ));
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    assert!(matches!(
        controller.start_desktop_recording(
            desktop.clone(),
            path.clone(),
            limits,
            Some(FfiRecordingRetention {
                max_segments: 0,
                max_total_bytes: 1024 * 1024,
            }),
        ),
        Err(FfiError::InvalidSetting { .. })
    ));
    let recording = controller
        .start_desktop_recording(desktop.clone(), path, limits, None)
        .unwrap();
    assert_eq!(recording.status().phase, FfiRecordingPhase::Starting);
    host.set_recording_sharing(false).unwrap();
    crate::wait::wait_until("the recording to fail once sharing is withdrawn", || {
        recording.status().phase == FfiRecordingPhase::Failed
    });
    assert_eq!(
        recording.status().failure,
        Some(FfiRecordingFailure::Startup)
    );
    assert!(!desktop.is_cancelled());
    assert_eq!(
        controller.controller_session(session.id).unwrap().phase,
        FfiSessionPhase::Active
    );
    desktop.close();
    controller.shutdown();
    host.shutdown();
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn neutral_desktop_input_video_and_reopen_cross_ffi() {
    let host = core();
    let controller = core();
    let applied = Arc::new(Mutex::new(Vec::new()));
    host.inner
        .set_desktop(Box::new(Desktop(applied.clone())))
        .unwrap();
    pair(&host, &controller, false, false);
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, pending.id);
    let parent = controller.controller_session(pending.id).unwrap();
    let owner = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Desktop)
        .unwrap();
    let first = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    assert_eq!(first.desktop_info().unwrap().monitor_width, 1920);
    let remote = host
        .hosted_services()
        .unwrap()
        .into_iter()
        .find(|s| s.kind == FfiServiceKind::Desktop)
        .unwrap();
    let video = first.subscribe_video().unwrap();
    host.publish_desktop_video(remote.id, remote.generation, true, 10, vec![7, 8])
        .unwrap();
    assert_eq!(
        video.recv_timeout(5000).unwrap().unwrap().payload,
        vec![7, 8]
    );
    first.submit_key(4, true).unwrap();
    first.submit_text("hello".into()).unwrap();
    crate::wait::wait_until("the host to apply two inputs", || {
        applied.lock().unwrap().len() == 2
    });
    assert_eq!(
        *applied.lock().unwrap(),
        vec![
            Applied::Input(vnilink::InputEvent::key_down(4)),
            Applied::Text("hello".into())
        ]
    );
    assert_eq!(
        first.control_state().unwrap(),
        FfiDesktopControlState::Controlling
    );
    first.yield_control().unwrap();
    crate::wait::wait_until("the viewer to yield control", || {
        first.control_state().unwrap() == FfiDesktopControlState::Viewing
    });
    assert_eq!(
        applied.lock().unwrap().last(),
        Some(&Applied::Input(vnilink::InputEvent::key_up(4)))
    );
    assert!(!first.is_cancelled());
    first.acquire_control().unwrap();
    crate::wait::wait_until("the viewer to take control back", || {
        first.control_state().unwrap() == FfiDesktopControlState::Controlling
    });
    first.close();
    let next = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Desktop)
        .unwrap();
    let second = controller
        .open_desktop_service(next.id, next.generation)
        .unwrap();
    first.close();
    assert!(!second.is_cancelled());
    assert!(first.submit_pointer(20, 30, 1, 1).is_err());
    // Local close is immediate; the host observes its stream retirement
    // asynchronously. Reopening another stream does not order that delivery.
    crate::wait::wait_until("the closed Desktop owner to retire on the host", || {
        !host
            .hosted_services()
            .unwrap()
            .iter()
            .any(|service| service.id == remote.id && service.phase == FfiServicePhase::Active)
    });
    assert!(host
        .publish_desktop_video(remote.id, remote.generation, true, 11, vec![9])
        .is_err());
    assert_eq!(
        controller.controller_session(parent.id).unwrap().phase,
        FfiSessionPhase::Active
    );
}

#[test]
fn desktop_keyboard_settings_and_character_planning_cross_ffi() {
    let host = core();
    let controller = core();
    let applied = Arc::new(Mutex::new(Vec::new()));
    host.inner
        .set_desktop(Box::new(Desktop(applied.clone())))
        .unwrap();
    pair(&host, &controller, false, false);
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, pending.id);
    let parent = controller.controller_session(pending.id).unwrap();
    let owner = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Desktop)
        .unwrap();
    let desktop = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    assert_eq!(desktop.keyboard_mode().unwrap(), FfiKeyboardMode::Character);
    desktop
        .submit_local_key(vnilink::usage::GRAVE, true, "@".into(), false)
        .unwrap();
    assert!(desktop.set_keyboard_mode(FfiKeyboardMode::Map).is_err());
    crate::wait::wait_until("the host to apply one input", || {
        applied.lock().unwrap().len() == 1
    });
    desktop
        .submit_local_key(vnilink::usage::GRAVE, false, "".into(), false)
        .unwrap();
    desktop.set_keyboard_mode(FfiKeyboardMode::Map).unwrap();
    desktop.set_swap_control_and_command(true).unwrap();
    assert!(desktop.swap_control_and_command().unwrap());
    desktop.submit_key(vnilink::usage::LEFT_META, true).unwrap();
    assert!(desktop.set_swap_control_and_command(false).is_err());
    crate::wait::wait_until("the host to apply two inputs", || {
        applied.lock().unwrap().len() == 2
    });
    desktop.release_input().unwrap();
    desktop.set_swap_control_and_command(false).unwrap();
    crate::wait::wait_until("the host to apply three inputs", || {
        applied.lock().unwrap().len() == 3
    });
    assert_eq!(
        *applied.lock().unwrap(),
        vec![
            Applied::Text("@".into()),
            Applied::Input(vnilink::InputEvent::key_down(vnilink::usage::LEFT_CONTROL)),
            Applied::Input(vnilink::InputEvent::key_up(vnilink::usage::LEFT_CONTROL))
        ]
    );
    desktop.close();
    assert!(desktop.keyboard_mode().is_err());
    assert!(desktop
        .submit_local_key(4, true, "a".into(), false)
        .is_err());
}

#[test]
fn desktop_clipboard_ack_and_owner_event_cross_ffi() {
    let host = core();
    let controller = core();
    let board = Arc::new(Mutex::new(None));
    host.install_clipboard(Box::new(Pasteboard(board.clone())))
        .unwrap();
    pair(&host, &controller, false, false);
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, pending.id);
    let parent = controller.controller_session(pending.id).unwrap();
    let owner = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Desktop)
        .unwrap();
    let desktop = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    assert!(matches!(
        desktop.submit_clipboard("screen only".into()),
        Err(FfiError::ClipboardDenied)
    ));
    assert!(board.lock().unwrap().is_none());
    assert_eq!(
        desktop.clipboard_status(),
        crate::ClipboardStatus::Unavailable
    );
    assert!(host
        .reading()
        .unwrap()
        .activity
        .clipboard_targets
        .is_empty());
    host.inner
        .change_sharing_policy(vnilink::SharingPolicyUpdate {
            clipboard: Some(true),
            ..Default::default()
        })
        .unwrap();
    crate::wait::wait_until("the viewer to see the clipboard grant", || {
        desktop.clipboard_status() == crate::ClipboardStatus::Shared
    });
    desktop.submit_clipboard("from controller".into()).unwrap();
    assert_eq!(board.lock().unwrap().as_deref(), Some("from controller"));
    let events = controller.subscribe_events().unwrap();
    let remote = host
        .hosted_services()
        .unwrap()
        .into_iter()
        .find(|s| s.kind == FfiServiceKind::Desktop)
        .unwrap();
    let targets = host.reading().unwrap().activity.clipboard_targets;
    assert_eq!(targets.len(), 1);
    let target = &targets[0];
    assert_eq!(target.connection_id(), remote.connection_id);
    let services = host.inner.hosted_services().unwrap();
    assert!(crate::ClipboardTarget::for_connection(
        &services,
        remote.connection_id,
        &host.endpoint_id()
    )
    .is_none());
    let mut stale_services = services.clone();
    stale_services
        .iter_mut()
        .find(|s| s.id == remote.id)
        .unwrap()
        .generation += 1;
    let stale = crate::ClipboardTarget::for_connection(
        &stale_services,
        remote.connection_id,
        &controller.endpoint_id(),
    )
    .unwrap();
    assert!(matches!(
        host.send_clipboard_to(&stale, "stale".into()),
        Err(FfiError::StaleSession)
    ));
    let mut ambiguous = services.clone();
    ambiguous.extend(services);
    assert!(crate::ClipboardTarget::for_connection(
        &ambiguous,
        remote.connection_id,
        &controller.endpoint_id()
    )
    .is_none());
    host.send_clipboard_to(target, "from host".into()).unwrap();
    assert!(desktop.inner.has_clipboard_text());
    assert_eq!(desktop.clipboard_status(), crate::ClipboardStatus::Received);
    assert_eq!(
        desktop.clipboard_text().unwrap().as_deref(),
        Some("from host")
    );
    assert!(events.poll(32).into_iter().any(
        |event| matches!(event, FfiEvent::DesktopClipboardReceived { service } if service == owner)
    ));
    host.set_desktop_sharing(true, true, false, false).unwrap();
    assert!(matches!(
        host.send_clipboard_to(target, "denied".into()),
        Err(FfiError::ClipboardDenied)
    ));
    assert!(matches!(
        desktop.submit_clipboard("denied".into()),
        Err(FfiError::ClipboardDenied)
    ));
    crate::wait::wait_until("the viewer to hide the revoked actions", || {
        desktop.clipboard_status() == crate::ClipboardStatus::Unavailable
    });
    assert!(!desktop.is_cancelled());
    desktop.close();
    assert!(desktop.clipboard_text().is_err());
    assert!(host
        .publish_desktop_clipboard(remote.id, remote.generation, "late".into())
        .is_err());
    assert_eq!(
        controller.controller_session(parent.id).unwrap().phase,
        FfiSessionPhase::Active
    );
}

#[test]
fn files_handle_owns_submission_queue_and_cleanup() {
    let host = core();
    let controller = core();
    pair(&host, &controller, false, true);
    controller
        .set_desktop_sharing(false, false, false, true)
        .unwrap();
    let directory = std::env::temp_dir().join(format!(
        "vnilink-app-owned-jobs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    for (core, name) in [(&host, "host"), (&controller, "controller")] {
        std::fs::create_dir_all(directory.join(name).join("root")).unwrap();
        core.inner.enable_filesystem_access().unwrap();
        core.prepare_file_jobs(&directory.join(name).join("blobs"))
            .unwrap();
    }
    let host_files = FilesystemLocation::on(&host.inner, &directory.join("host").join("root"));
    let controller_files = FilesystemLocation::on(
        &controller.inner,
        &directory.join("controller").join("root"),
    );
    std::fs::write(
        directory.join("controller/root/source.txt"),
        b"scoped contents",
    )
    .unwrap();
    let parent = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, parent.id);
    let parent = controller.controller_session(parent.id).unwrap();
    let info = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Files)
        .unwrap();
    let files = controller
        .open_files_service(info.id, info.generation)
        .unwrap();
    let job = files
        .upload(
            controller_files.root,
            controller_files.path(""),
            vec!["source.txt".to_owned()],
            host_files.root,
            host_files.path("upload"),
        )
        .unwrap();
    assert_eq!(
        files
            .jobs()
            .unwrap()
            .iter()
            .map(|j| j.id)
            .collect::<Vec<_>>(),
        vec![job]
    );
    assert_eq!(files.job_snapshot(job).unwrap().state, FfiJobState::Serving);
    assert_eq!(files.job_poll(job).unwrap().id, job);
    files.close();
    crate::wait::wait_until("the job to be interrupted by closing Files", || {
        files.job_snapshot(job).unwrap().state == FfiJobState::Interrupted
    });
    assert!(files
        .upload(
            controller_files.root,
            controller_files.path(""),
            vec!["source.txt".to_owned()],
            host_files.root,
            host_files.path("refused")
        )
        .is_err());
    assert!(files.job_resume(job).is_err());
    assert_eq!(files.job_cancel(job).unwrap().state, FfiJobState::Cancelled);
    let replacement = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Files)
        .unwrap();
    let replacement = controller
        .open_files_service(replacement.id, replacement.generation)
        .unwrap();
    assert!(replacement.jobs().unwrap().is_empty());
    assert!(replacement.job_snapshot(job).is_err());
    assert!(replacement.job_cancel(job).is_err());
    assert!(replacement.job_forget(job).is_err());
    files.job_forget(job).unwrap();
    assert!(files.jobs().unwrap().is_empty());
    std::fs::write(directory.join("host/root/return.txt"), b"return contents").unwrap();
    let download = replacement
        .download(
            host_files.root,
            host_files.path(""),
            vec!["return.txt".to_owned()],
            controller_files.root,
            controller_files.path("download"),
        )
        .unwrap();
    crate::wait::wait_until("the download to complete", || {
        host.inner.drive_jobs().unwrap();
        replacement.job_poll(download).unwrap();
        replacement.job_snapshot(download).unwrap().state == FfiJobState::Complete
    });
    assert_eq!(
        std::fs::read(directory.join("controller/root/download/return.txt")).unwrap(),
        b"return contents"
    );
    replacement.job_forget(download).unwrap();
    assert_eq!(
        controller.controller_session(parent.id).unwrap().phase,
        FfiSessionPhase::Active
    );
    controller.inner.shutdown();
    host.inner.shutdown();
}

#[test]
fn terminal_ffi_round_trip_resize_exit_and_close() {
    // A shell that prints the terminal's size as "rows columns", then exits with 9.
    #[cfg(unix)]
    let (shell, command) = ("/bin/sh".to_owned(), "stty size; exit 9\n");
    #[cfg(windows)]
    let (shell, command) = (
        format!(
            r"{}\System32\WindowsPowerShell\v1.0\powershell.exe",
            std::env::var("SystemRoot").unwrap()
        ),
        "$s = $Host.UI.RawUI.WindowSize; \"$($s.Height) $($s.Width)\"; exit 9\r\n",
    );
    use crate::composition::fixture::Installation;
    let hosting = Installation::new(Channel::Stable);
    let controlling = Installation::new(Channel::Dev);
    let host = hosting.open_without_devices();
    let controller = controlling.open_without_devices();
    pair(&host, &controller, false, false);
    host.enable_native_terminal(shell, std::env::temp_dir().to_string_lossy().into_owned())
        .unwrap();
    host.set_service_sharing(FfiServiceKind::Terminal, true)
        .unwrap();
    crate::wait::presence_link(&controller, &host);
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    let session = crate::wait::session_active(&controller, pending.id);
    let owner = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::Terminal)
        .unwrap();
    let terminal = controller
        .open_terminal_service(
            owner.id,
            owner.generation,
            FfiTerminalSize {
                rows: 24,
                columns: 80,
            },
        )
        .unwrap();
    terminal
        .resize(FfiTerminalSize {
            rows: 31,
            columns: 95,
        })
        .unwrap();
    terminal.input(command.as_bytes().to_vec()).unwrap();
    // Read as a view does: awaiting each event, not polling.
    let mut output = Vec::new();
    let code = crate::wait::block_on("the terminal to exit", async {
        loop {
            match terminal.next_event().await {
                Some(FfiTerminalEvent::Output { bytes }) => output.extend(bytes),
                Some(FfiTerminalEvent::Exited { code }) => break Some(code),
                Some(FfiTerminalEvent::Failed { message }) => panic!("{message}"),
                Some(FfiTerminalEvent::OutputGap { lost_bytes }) => {
                    panic!("unexpected output gap {lost_bytes}")
                }
                None => break None,
            }
        }
    });
    assert_eq!(code, Some(9));
    assert!(String::from_utf8(output).unwrap().contains("31 95"));
    terminal.close();
    host.disable_terminal().unwrap();
    assert_eq!(
        controller.controller_session(session.id).unwrap().phase,
        FfiSessionPhase::Active
    );
}

#[test]
fn native_camera_callback_and_frame_queue_cross_ffi() {
    struct Provider(Arc<Mutex<Option<Arc<CameraSource>>>>);
    impl CameraProvider for Provider {
        fn devices(&self) -> Result<Vec<FfiCameraDevice>, FfiError> {
            Ok(vec![FfiCameraDevice {
                id: "test-camera".into(),
                name: "Test camera".into(),
            }])
        }
        fn start_capture(
            &self,
            requested: FfiCameraConfig,
            startup: Arc<BackendStartup>,
        ) -> Result<Arc<CameraSource>, FfiError> {
            startup.check()?;
            let source = CameraSource::new(requested)?;
            *self.0.lock().unwrap() = Some(source.clone());
            Ok(source)
        }
    }
    use crate::composition::fixture::Installation;
    let hosting = Installation::new(Channel::Stable);
    let controlling = Installation::new(Channel::Dev);
    let host = hosting.open_without_devices();
    let controller = controlling.open_without_devices();
    pair(&host, &controller, false, true);
    let produced = Arc::new(Mutex::new(None));
    host.install_camera_provider(Box::new(Provider(produced.clone())))
        .unwrap();
    host.set_service_sharing(FfiServiceKind::Camera, true)
        .unwrap();
    crate::wait::presence_link(&controller, &host);
    let connection = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, connection.id);
    let connection = controller.controller_session(connection.id).unwrap();
    assert_eq!(
        controller
            .remote_camera_devices(connection.id, connection.generation)
            .unwrap()[0]
            .id,
        "test-camera"
    );
    let owner = controller
        .attach_controller_service(connection.id, connection.generation, FfiServiceKind::Camera)
        .unwrap();
    let camera = controller
        .open_camera_service(
            owner.id,
            owner.generation,
            FfiCameraConfig {
                device_id: "test-camera".into(),
                width: 640,
                height: 480,
                fps: 30,
            },
        )
        .unwrap();
    let source = produced.lock().unwrap().clone().unwrap();
    assert!(source.take_keyframe_request());
    let expected = FfiEncodedFrame {
        codec: crate::FfiVideoCodec::H264,
        keyframe: true,
        timestamp_us: 42,
        payload: vec![9; 300_000],
        display_id: 0,
        revision: 0,
        role: Default::default(),
        regions: None,
        timing: Default::default(),
    };
    source.publish(expected.clone()).unwrap();
    let frame = crate::wait::wait_for("the camera frame", || camera.poll());
    assert_eq!(frame, expected);
    host.disable_camera().unwrap();
    crate::wait::wait_until("both camera ends to be cancelled", || {
        source.is_cancelled() && camera.is_cancelled()
    });
    assert_eq!(
        controller.controller_session(connection.id).unwrap().phase,
        FfiSessionPhase::Active
    );
}

/// A desktop's pictures reach this computer and its viewer decodes them, on every platform:
/// a software codec takes the same path through each platform's decoder as H.264 does
/// through the native one.
#[test]
fn a_desktop_viewer_decodes_what_the_other_computer_sends() {
    use vnilink_media::VideoEncoder as _;
    let host = core();
    let controller = core();
    pair(&host, &controller, false, false);
    // Both offer VP9 alone, so the desktop is sent in it.
    let vp9 = || {
        vnilink::VideoCodecCaps {
            additional: vec![vnilink::CodecSupport {
                codec: vnilink::VideoCodec::Vp9,
                encode: true,
                decode: true,
                hardware: false,
            }],
            max_width: 4096,
            max_height: 4096,
            ..Default::default()
        }
        .into()
    };
    host.set_video_codecs(vp9()).unwrap();
    controller.set_video_codecs(vp9()).unwrap();
    let (_, desktop) = neutral_desktop(&host, &controller);
    let remote = host
        .hosted_services()
        .unwrap()
        .into_iter()
        .find(|s| s.kind == FfiServiceKind::Desktop)
        .unwrap();
    let viewer = controller.desktop_viewer(desktop.clone()).unwrap();
    let mut encoder = vnilink_media::SoftwareEncoder::open(
        vnilink::VideoCodec::Vp9,
        vnilink::YuvMatrix::Bt709,
        64,
        64,
        30,
        500_000,
    )
    .unwrap();
    // A red picture.
    let raw = vnilink_media::RawFrame::bgra(64, 64, 0, [40, 40, 220, 255].repeat(64 * 64)).unwrap();
    let sample = encoder
        .encode(
            &raw,
            &vnilink_media::EncodeParams {
                force_keyframe: true,
                recovery: false,
                bitrate_bps: 500_000,
                frame_rate: 30,
            },
        )
        .unwrap();
    host.publish_desktop_frame(
        remote.id,
        remote.generation,
        FfiEncodedFrame {
            codec: crate::FfiVideoCodec::Vp9,
            keyframe: sample.keyframe(),
            timestamp_us: 1,
            payload: sample.bytes().to_vec(),
            display_id: 0,
            revision: 0,
            role: Default::default(),
            regions: None,
            timing: Default::default(),
        },
    )
    .unwrap();
    let picture = crate::wait::wait_for("the desktop picture", || viewer.poll());
    assert_eq!(picture.size(), (64, 64));
    let pixel = &picture.pixels()[32 * picture.stride() + 32 * 4..][..4];
    assert!(
        pixel[2] > 160 && pixel[0] < 90 && pixel[1] < 90,
        "the picture is still red: {pixel:?}"
    );
    assert_eq!(viewer.error(), None);
    viewer.stop();
    assert!(viewer.poll().is_none());
    controller.inner.shutdown();
    host.inner.shutdown();
}

/// A camera's H.264 reaches this computer and is decoded into pictures of its size.
#[cfg(target_os = "macos")]
#[test]
fn a_camera_stream_is_decoded_into_pictures() {
    struct Provider(Arc<Mutex<Option<Arc<CameraSource>>>>);
    impl CameraProvider for Provider {
        fn devices(&self) -> Result<Vec<FfiCameraDevice>, FfiError> {
            Ok(vec![FfiCameraDevice {
                id: "test-camera".into(),
                name: "Test camera".into(),
            }])
        }
        fn start_capture(
            &self,
            requested: FfiCameraConfig,
            startup: Arc<BackendStartup>,
        ) -> Result<Arc<CameraSource>, FfiError> {
            startup.check()?;
            let source = CameraSource::new(requested)?;
            *self.0.lock().unwrap() = Some(source.clone());
            Ok(source)
        }
    }
    let host = core();
    let controller = core();
    let produced = Arc::new(Mutex::new(None));
    host.install_camera_provider(Box::new(Provider(produced.clone())))
        .unwrap();
    pair(&host, &controller, false, false);
    host.set_service_sharing(FfiServiceKind::Camera, true)
        .unwrap();
    let connection = services_connection(&host, &controller);
    let owner = controller
        .attach_controller_service(connection.id, connection.generation, FfiServiceKind::Camera)
        .unwrap();
    let camera = controller
        .open_camera_service(
            owner.id,
            owner.generation,
            FfiCameraConfig {
                device_id: "test-camera".into(),
                width: 64,
                height: 64,
                fps: 30,
            },
        )
        .unwrap();
    let viewer = controller.camera_viewer(camera.clone()).unwrap();
    let source = produced.lock().unwrap().clone().unwrap();
    let mut encoder =
        vnilink_macos::MacEncoder::open(64, 64, 30, 500_000, false, vnilink::YuvMatrix::Bt709)
            .unwrap();
    use vnilink_media::VideoEncoder as _;
    let raw = vnilink_media::RawFrame::bgra(64, 64, 0, vec![200; 64 * 64 * 4]).unwrap();
    let sample = encoder
        .encode(
            &raw,
            &vnilink_media::EncodeParams {
                force_keyframe: true,
                recovery: false,
                bitrate_bps: 500_000,
                frame_rate: 30,
            },
        )
        .unwrap();
    source
        .publish(FfiEncodedFrame {
            codec: crate::FfiVideoCodec::H264,
            keyframe: sample.keyframe(),
            timestamp_us: 1,
            payload: sample.bytes().to_vec(),
            display_id: 0,
            revision: 0,
            role: Default::default(),
            regions: None,
            timing: Default::default(),
        })
        .unwrap();
    let picture = crate::wait::wait_for("the camera picture", || viewer.poll());
    assert_eq!(picture.size(), (64, 64));
    assert_eq!(viewer.error(), None);
    camera.close();
    viewer.stop();
    controller.inner.shutdown();
    host.inner.shutdown();
}

#[test]
fn ffi_pointer_policy_preserves_fractional_motion_and_swapped_button_cleanup() {
    let host = core();
    let controller = core();
    let seen = Arc::new(Mutex::new(Vec::new()));
    host.inner
        .set_desktop(Box::new(Desktop(seen.clone())))
        .unwrap();
    pair(&host, &controller, false, false);
    let (_, desktop) = neutral_desktop(&host, &controller);
    let settings = FfiPointerSettings {
        sensitivity_percent: 50,
        reverse_wheel: true,
        swap_buttons: true,
    };
    desktop.set_pointer_settings(settings).unwrap();
    assert_eq!(desktop.pointer_settings().unwrap(), settings);
    assert!(desktop.submit_precise_wheel(9000, 0).is_err());
    desktop.submit_motion(1, 0).unwrap();
    desktop.submit_button(FfiPointerButton::Left, true).unwrap();
    desktop.submit_motion(1, 0).unwrap();
    desktop.submit_precise_wheel(15, -30).unwrap();
    desktop
        .submit_button(FfiPointerButton::Forward, true)
        .unwrap();
    desktop
        .submit_button(FfiPointerButton::Forward, false)
        .unwrap();
    // Releasing drops what is still queued: release once the host applied it.
    crate::wait::wait_until("the host to apply the pointer input", || {
        seen.lock().unwrap().len() >= 5
    });
    desktop.release_input().unwrap();
    let expected = vec![
        Applied::Input(vnilink::InputEvent::button_down(
            vnilink::PointerButton::Right,
        )),
        Applied::Input(vnilink::InputEvent::motion(1, 0)),
        Applied::Input(vnilink::InputEvent::button_down(
            vnilink::PointerButton::Forward,
        )),
        Applied::Input(vnilink::InputEvent::button_up(
            vnilink::PointerButton::Forward,
        )),
        Applied::Input(vnilink::InputEvent::button_up(
            vnilink::PointerButton::Right,
        )),
    ];
    // The wheel rides a datagram, so it lands anywhere among the reliable
    // events, which keep their order.
    let wheel = Applied::Input(vnilink::InputEvent::precise_wheel(-15, 30));
    crate::wait::wait_until("the host to apply the pointer sequence", || {
        let seen = seen.lock().unwrap().clone();
        let ordered: Vec<_> = seen
            .iter()
            .filter(|event| **event != wheel)
            .cloned()
            .collect();
        ordered == expected && seen.len() == expected.len() + 1
    });
    controller.shutdown();
    host.shutdown();
}

#[test]
fn camera_provider_sees_startup_cancellation_through_ffi() {
    struct Provider {
        entered: std::sync::mpsc::SyncSender<()>,
        finished: std::sync::mpsc::SyncSender<()>,
    }
    impl CameraProvider for Provider {
        fn devices(&self) -> Result<Vec<FfiCameraDevice>, FfiError> {
            Ok(vec![FfiCameraDevice {
                id: "camera".into(),
                name: "Test".into(),
            }])
        }
        fn start_capture(
            &self,
            _: FfiCameraConfig,
            startup: Arc<BackendStartup>,
        ) -> Result<Arc<CameraSource>, FfiError> {
            self.entered.send(()).unwrap();
            crate::wait::wait_until("the startup to be cancelled", || startup.is_cancelled());
            assert!(startup.check().is_err());
            self.finished.send(()).unwrap();
            startup.check()?;
            unreachable!()
        }
    }
    let host = core();
    let controller = core();
    pair(&host, &controller, false, false);
    host.set_service_sharing(FfiServiceKind::Camera, true)
        .unwrap();
    let (entered, ready) = std::sync::mpsc::sync_channel(1);
    let (finished, done) = std::sync::mpsc::sync_channel(1);
    host.install_camera_provider(Box::new(Provider { entered, finished }))
        .unwrap();
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, pending.id);
    let parent = controller.controller_session(pending.id).unwrap();
    let owner = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Camera)
        .unwrap();
    std::thread::scope(|scope| {
        let open = scope.spawn(|| {
            controller.open_camera_service(
                owner.id,
                owner.generation,
                FfiCameraConfig {
                    device_id: "camera".into(),
                    width: 640,
                    height: 480,
                    fps: 30,
                },
            )
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        host.set_service_sharing(FfiServiceKind::Camera, false)
            .unwrap();
        done.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(open.join().unwrap().is_err());
    });
    assert_eq!(
        controller.controller_session(parent.id).unwrap().phase,
        FfiSessionPhase::Active
    );
}

#[test]
fn terminal_policy_crosses_ffi_and_rejects_invalid_limits() {
    let core = core();
    let policy = FfiTerminalPolicy {
        allow_persistence: false,
        max_sessions: 2,
        max_sessions_per_peer: 1,
        history_bytes: 16384,
        replay_bytes: 2048,
        detached_timeout_secs: 15,
    };
    core.set_terminal_policy(policy).unwrap();
    assert_eq!(core.terminal_policy().unwrap(), policy);
    let mut invalid = policy;
    invalid.max_sessions_per_peer = 3;
    assert!(core.set_terminal_policy(invalid).is_err());
    assert_eq!(core.terminal_policy().unwrap(), policy);
}

#[test]
fn file_retention_policy_crosses_ffi_with_exact_values() {
    let core = core();
    let policy = FfiFileRetentionPolicy {
        resume_cache_bytes: 0,
        resume_cache_age_secs: 0,
        recent_fetch_bytes: 12345,
        recent_fetch_age_secs: 18,
    };
    core.set_file_retention_policy(policy).unwrap();
    assert_eq!(core.file_retention_policy().unwrap(), policy);
    let mut invalid = policy;
    invalid.recent_fetch_age_secs = u64::MAX;
    assert!(core.set_file_retention_policy(invalid).is_err());
    assert_eq!(core.file_retention_policy().unwrap(), policy);
}

#[test]
fn file_resource_admission_policy_crosses_ffi_with_exact_values_and_bounds() {
    let core = core();
    let policy = FfiFileResourcePolicy {
        max_concurrent_receivers: 3,
        max_reserved_bytes: 123456789,
        minimum_free_bytes: 987654,
    };
    core.set_file_resource_policy(policy).unwrap();
    assert_eq!(core.file_resource_policy().unwrap(), policy);
    let mut invalid = policy;
    invalid.max_concurrent_receivers = 0;
    assert!(core.set_file_resource_policy(invalid).is_err());
    assert_eq!(core.file_resource_policy().unwrap(), policy);
}

#[test]
fn measured_media_status_crosses_ffi_without_losing_counters_or_reason() {
    let status = vnilink::DesktopMediaStatus {
        decoder_hardware: Some(false),
        reason: vnilink::AdaptationReason::NetworkPressure,
        received_kbps: 12345,
        received_fps: 57,
        receiver_queue_ms: 123,
        host_queue_ms: 456,
        send_loss_per_mille: 17,
        rtt_ms: 789,
        decode_us: 1234,
        encode_us: 5678,
        capture_us: 9012,
        limit: vnilink::RateLimit::Relay,
        conditions: [vnilink::Condition::RelayPath, vnilink::Condition::LinkLoss]
            .into_iter()
            .collect(),
    };
    let ffi: FfiDesktopMediaStatus = status.into();
    assert_eq!(ffi.decoder_hardware, Some(false));
    // From the most severe, whatever order they were held in.
    assert_eq!(
        ffi.conditions,
        [FfiCondition::LinkLoss, FfiCondition::RelayPath]
    );
    assert_eq!(ffi.reason, FfiAdaptationReason::NetworkPressure);
    assert_eq!(ffi.limit, crate::FfiRateLimit::Relay);
    assert_eq!((ffi.received_kbps, ffi.received_fps), (12345, 57));
    assert_eq!(
        (ffi.receiver_queue_ms, ffi.host_queue_ms, ffi.rtt_ms),
        (123, 456, 789)
    );
    assert_eq!(ffi.send_loss_per_mille, 17);
    assert_eq!(ffi.decode_us, 1234);
    assert_eq!((ffi.encode_us, ffi.capture_us), (5678, 9012));
}

#[test]
fn system_actions_cross_ffi_with_policy_refusal_and_no_side_effects() {
    use crate::composition::fixture::Installation;
    let hosting = Installation::new(Channel::Stable);
    let controlling = Installation::new(Channel::Dev);
    let host = hosting.open_without_devices();
    let controller = controlling.open_without_devices();
    pair(&host, &controller, false, false);
    host.set_desktop_sharing(false, false, false, false)
        .unwrap();
    host.set_service_sharing(FfiServiceKind::System, true)
        .unwrap();
    // Default policy refuses shutdown without touching any native backend.
    crate::wait::presence_link(&controller, &host);
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    let session = crate::wait::session_active(&controller, pending.id);
    let owner = controller
        .attach_controller_service(session.id, session.generation, FfiServiceKind::System)
        .unwrap();
    let system = controller
        .open_system_service(owner.id, owner.generation)
        .unwrap();
    let report = system.support().unwrap();
    assert!(!report.support.lock);
    assert_eq!(report.session.locked, None);
    let refused = system.execute(FfiSystemAction::Shutdown).unwrap();
    assert_eq!(refused.state, FfiOperationState::Refused);
    assert_eq!(system.operation(refused.id).unwrap(), refused);
    // Policy round-trips through FFI records; the machine is untouched.
    let policy = host.system_policy().unwrap();
    assert!(policy.allow_lock && !policy.allow_shutdown && !policy.allow_privacy);
    host.set_system_policy(FfiSystemPolicy {
        allow_shutdown: true,
        ..policy
    })
    .unwrap();
    assert!(host.system_policy().unwrap().allow_shutdown);
    let privacy = host.system_privacy().unwrap();
    assert!(!privacy.display_private && !privacy.input_blocked);
    assert_eq!(privacy.holder_connection, None);
}

#[test]
fn closing_desktop_system_during_admission_withdraws_its_request() -> Result<(), crate::FfiError> {
    use crate::{DesktopSystem, FfiSharingPolicyUpdate, SystemAnswer, SystemRequest};
    use std::{sync::mpsc, time::Duration};

    let host = core();
    let controller = Arc::new(core());
    pair(&host, &controller, false, false);
    host.set_sharing_policy(FfiSharingPolicyUpdate {
        system_actions: Some(true),
        unattended: Some(false),
        ..Default::default()
    })?;
    let parent = services_connection(&host, &controller);
    let events = host.inner.subscribe().expect("host events");
    let system = Arc::new(DesktopSystem::new(controller.clone(), parent.id));
    let request = SystemRequest::Action(FfiSystemAction::Lock);
    let pending = {
        let system = system.clone();
        std::thread::spawn(move || system.ask(request))
    };
    let admission = crate::wait::event(
        &events,
        "the system admission prompt",
        |event| match event {
            vnilink::CoreEvent::AdmissionRequested { request_id, .. } => Some(request_id),
            _ => None,
        },
    );
    let (closed, close) = mpsc::channel();
    let closing = system.clone();
    std::thread::spawn(move || {
        closing.close();
        closed.send(()).expect("close still awaited");
    });
    close
        .recv_timeout(Duration::from_secs(8))
        .expect("close completes while the admission prompt is still open");
    crate::wait::event(
        &events,
        "withdraw the closed desktop's prompt",
        |event| match event {
            vnilink::CoreEvent::AdmissionRequestEnded { request_id } if request_id == admission => {
                Some(())
            }
            _ => None,
        },
    );
    assert!(host.answer_admission_request(admission, true).is_err());
    assert_eq!(
        pending.join().expect("the request finishes"),
        Err(crate::FfiError::NoSession),
        "the closed desktop drops the late acceptance without dispatching the action"
    );
    assert!(
        controller.controller_services()?.is_empty(),
        "a late System service is retired"
    );
    assert_eq!(
        system.ask(request),
        Err(crate::FfiError::NoSession),
        "queued work cannot reopen the closed service"
    );
    assert_eq!(
        controller.controller_session(parent.id)?.phase,
        FfiSessionPhase::Active,
        "closing System leaves the parent connection available"
    );

    let reopened = Arc::new(DesktopSystem::new(controller.clone(), parent.id));
    let asking = reopened.clone();
    let pending = std::thread::spawn(move || asking.ask(request));
    let next = crate::wait::event(&events, "a fresh system prompt", |event| match event {
        vnilink::CoreEvent::AdmissionRequested { request_id, .. } => Some(request_id),
        _ => None,
    });
    assert_ne!(next, admission);
    host.answer_admission_request(next, true)?;
    let answer = pending.join().expect("the new request finishes")?;
    assert!(
        matches!(answer, SystemAnswer::Operation(operation) if operation.state == FfiOperationState::Refused),
        "a new desktop can use System and receives the fake host's refusal"
    );
    reopened.close();
    assert!(
        controller.controller_services()?.is_empty(),
        "closing an open desktop forgets its System service"
    );
    Ok(())
}

#[test]
fn producer_duration_report_crosses_the_ffi_boundary_into_diagnostics() {
    let host = core();
    let controller = core();
    host.inner
        .set_desktop(Box::new(Desktop(Arc::new(Mutex::new(Vec::new())))))
        .unwrap();
    pair(&host, &controller, false, false);
    let pending = controller
        .begin_connect_services(host.endpoint_id())
        .unwrap();
    crate::wait::session_active(&controller, pending.id);
    let parent = controller.controller_session(pending.id).unwrap();
    let owner = controller
        .attach_controller_service(parent.id, parent.generation, FfiServiceKind::Desktop)
        .unwrap();
    let _first = controller
        .open_desktop_service(owner.id, owner.generation)
        .unwrap();
    let remote = host
        .hosted_services()
        .unwrap()
        .into_iter()
        .find(|s| s.kind == FfiServiceKind::Desktop)
        .unwrap();
    host.report_desktop_producer_duration(remote.id, remote.generation, 100, 200)
        .unwrap();
    let snapshot = host.inner.diagnostic_snapshot().unwrap();
    let pipeline = snapshot
        .pipelines
        .iter()
        .find(|p| p.service_id == remote.id)
        .unwrap();
    assert_eq!(
        (pipeline.capture_us, pipeline.encode_us),
        (Some(100), Some(200))
    );
    assert!(host
        .report_desktop_producer_duration(remote.id, remote.generation, 6_000_001, 0)
        .is_err());
    assert!(host
        .report_desktop_producer_duration(9999, 0, 1, 1)
        .is_err());
}
