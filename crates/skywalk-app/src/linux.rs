// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Linux screen hosting: one monitor through the desktop portal, served to
//! every viewer.
// trace: records every ignored failure
//!
//! Only an open portal session establishes what can be seen and controlled.
//! The portal may give the host a restore token. If it is safely kept, the
//! host releases the idle screen and offers that token once for the next
//! viewer. A refusal or a compositor ending the session stops the host.
//! Turning sharing on again makes another request possible.
use crate::{FfiError, SkywalkCore};
use skywalk::Core;
use skywalk_linux::WaylandCapture;
use skywalk_media::FrameSource;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long the portal dialog may wait for an answer. The host may start
/// while no one is at this computer, so this is generous.
const CONSENT_TIMEOUT: Duration = Duration::from_secs(600);

/// The one display this host captures: the monitor chosen in the dialog.
/// Never 0, which names no display, so a viewer can select it and place its
/// pointer on it.
const DISPLAY: u64 = 1;

/// The screen size admission and input mapping use; frames come from the worker.
struct LinuxCaptureDescriptor {
    width: u16,
    height: u16,
    cursor: bool,
}
impl skywalk::HostCapture for LinuxCaptureDescriptor {
    fn monitor(&self) -> (u16, u16) {
        (self.width, self.height)
    }
    /// The portal reports the pointer apart from the picture when the
    /// compositor offers cursor metadata; otherwise it is drawn in.
    fn separate_cursor(&self) -> bool {
        self.cursor
    }
    /// The shared capture makes them ([`skywalk_media::StillEncoder`]).
    fn stills(&self) -> bool {
        true
    }
}

#[derive(Default)]
struct Status {
    granted: bool,
    error: Option<String>,
}

/// A running Linux screen host. Dropping it stops the worker and closes the
/// portal session.
pub struct LinuxHost {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl LinuxHost {
    /// Whether the portal granted the screen and the host serves it.
    pub fn is_started(&self) -> bool {
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.granted && !self.stop.load(Ordering::Acquire)
    }

    /// Why sharing is not working: declined, ended on this computer, or the
    /// last capture failure, cleared when a viewer is served again.
    pub fn error(&self) -> Option<String> {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .clone()
    }

    /// Whether the grant is gone for good: declined, unanswered or ended.
    /// Only a new host asks again.
    pub fn has_ended(&self) -> bool {
        self.worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_none_or(|worker| worker.is_finished())
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if worker.join().is_err() {
                tracing::warn!(target: skywalk::trace::CAPTURE, "the screen hosting worker panicked");
            }
        }
    }
}

impl Drop for LinuxHost {
    fn drop(&mut self) {
        self.stop();
    }
}

impl SkywalkCore {
    /// Start after the local owner turned screen sharing off and on.
    /// Loading an enabled preference at launch uses `linux_host` instead.
    pub fn enable_linux_host(
        &self,
        grant: Option<std::path::PathBuf>,
    ) -> Result<LinuxHost, FfiError> {
        if let Some(path) = grant.as_ref() {
            skywalk_linux::ScreenGrant::at(path)
                .allow_prompt()
                .map_err(|error| FfiError::Unsupported {
                    message: refusal(&error),
                })?;
        }
        self.linux_host(grant)
    }

    /// Hosts the monitor chosen in the portal dialog for remote desktop
    /// viewers, with the keyboard and pointer of the same grant when it
    /// allows them. Sharing policy and peer grants still decide who may view.
    /// `grant` is where the portal's consent is kept between hosts
    /// ([`skywalk_linux::ScreenGrant`]); without it every host asks.
    pub fn linux_host(&self, grant: Option<std::path::PathBuf>) -> Result<LinuxHost, FfiError> {
        let core = Arc::clone(&self.inner);
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(Status::default()));
        let worker = {
            let stop = Arc::clone(&stop);
            let status = Arc::clone(&status);
            std::thread::Builder::new()
                .name("skywalk-linux-host".into())
                .spawn(move || serve(&core, &stop, &status, grant))
                .map_err(|_| FfiError::Unsupported {
                    message: "Screen sharing could not start".into(),
                })?
        };
        Ok(LinuxHost {
            stop,
            status,
            worker: Mutex::new(Some(worker)),
        })
    }
}

static TOPOLOGY_REVISION: AtomicU64 = AtomicU64::new(0);

/// Tells viewers where the captured display is, so their pointer lands on
/// it and the host accepts it. The portal places its one stream at the
/// origin, and input maps the stream's pixels.
fn publish_topology(core: &Core, (width, height): (u16, u16)) {
    let revision = TOPOLOGY_REVISION.fetch_add(1, Ordering::Relaxed) + 1;
    let display = skywalk::DisplayInfo {
        id: DISPLAY,
        origin_x: 0,
        origin_y: 0,
        width,
        height,
        rotation_deg: 0,
        scale_percent: 100,
        revision,
    };
    if let Err(error) = core.set_topology(revision, &[display]) {
        tracing::warn!(
            target: skywalk::trace::TOPOLOGY,
            failure = error.name(),
            reason = error.reason(),
            "the screen's size was not published: viewers keep the last one"
        );
    }
}

/// Peers learn why the screen cannot be viewed or controlled.
fn report_consent(core: &Core, view: bool, control: bool) {
    tracing::info!(target: skywalk::trace::CAPTURE, view, control, "the desktop's consent");
    skywalk::ignored!(
        skywalk::trace::CAPTURE,
        "a permission report to a shut-down engine is moot",
        core.report_os_permission(skywalk::Capability::DesktopView, !view)
    );
    skywalk::ignored!(
        skywalk::trace::INPUT,
        "a permission report to a shut-down engine is moot",
        core.report_os_permission(skywalk::Capability::DesktopControl, !control)
    );
}

/// What the person who started sharing is told when the portal gives no
/// grant, or the granted screen cannot be read: no portal, no screen chosen
/// or no PipeWire stream each say so.
fn refusal(error: &skywalk_media::Error) -> String {
    match error {
        skywalk_media::Error::CaptureDenied(_) => {
            "Screen sharing was declined on this computer.".into()
        }
        _ => format!("Screen sharing could not start: {error}."),
    }
}

/// How long the screen stays shared after its last viewer leaves, with a
/// kept grant: a viewer reconnecting at once finds it still open.
const IDLE_RELEASE: Duration = Duration::from_secs(3);

/// Input for whichever portal session is open now. The core takes one
/// input adapter, and refuses another while a viewer is connected; the
/// session behind it closes when no one watches and opens again for the
/// next viewer.
struct SessionInput {
    current: Arc<Mutex<Option<skywalk_linux::WaylandInput>>>,
    size: (u16, u16),
}
impl SessionInput {
    fn with<T>(
        &self,
        apply: impl FnOnce(&mut skywalk_linux::WaylandInput) -> Result<T, skywalk::Error>,
    ) -> Result<T, skywalk::Error> {
        match self
            .current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            Some(input) => apply(input),
            None => Err(skywalk::Error::InputFailed(
                "the screen is not being shared right now",
            )),
        }
    }
}
impl skywalk::HostDesktop for SessionInput {
    fn apply(&mut self, event: skywalk::InputEvent) -> Result<(), skywalk::Error> {
        self.with(|input| skywalk::HostDesktop::apply(input, event))
    }
    fn type_text(&mut self, text: &str) -> Result<(), skywalk::Error> {
        self.with(|input| skywalk::HostDesktop::type_text(input, text))
    }
    fn monitor(&self) -> (u16, u16) {
        self.size
    }
}

/// What an open portal session shares, as a kept grant remembers it.
fn described(capture: &WaylandCapture) -> skywalk_linux::GrantedScreen {
    let (width, height) = capture.size();
    skywalk_linux::GrantedScreen {
        width,
        height,
        separate_cursor: capture.separate_cursor(),
        control: capture.desktop().is_some(),
    }
}

/// A descriptor is fixed for the lifetime of an admitted stream. A new
/// grant may make it safe to reuse, or require fresh Desktop owners.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Restoration {
    Resume,
    Replace,
}

fn restoration(
    previous: skywalk_linux::GrantedScreen,
    now: skywalk_linux::GrantedScreen,
    same_monitor: bool,
) -> Restoration {
    if previous == now && same_monitor {
        Restoration::Resume
    } else {
        Restoration::Replace
    }
}

/// Install input before advertising capture. If the preceding desktop is
/// releasing keys, wait for that teardown, keeping the already-open grant.
fn install(
    core: &Core,
    stop: &AtomicBool,
    screen: skywalk_linux::GrantedScreen,
    input: &Arc<Mutex<Option<skywalk_linux::WaylandInput>>>,
) -> Result<Arc<skywalk::CaptureRegistration>, skywalk::Error> {
    let size = (screen.width, screen.height);
    let began = std::time::Instant::now();
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(skywalk::Error::NoSession);
        }
        match core.set_desktop(Box::new(SessionInput {
            current: input.clone(),
            size,
        })) {
            Ok(()) => break,
            Err(skywalk::Error::Busy) if began.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
    publish_topology(core, size);
    report_consent(core, true, screen.control);
    let registration = core.register_capture(
        Box::new(LinuxCaptureDescriptor {
            width: size.0,
            height: size.1,
            cursor: screen.separate_cursor,
        }),
        skywalk::CaptureSharing::Exclusive,
    )?;
    registration.set_input_active(screen.control);
    Ok(registration)
}

fn serve(
    core: &Arc<Core>,
    stop: &Arc<AtomicBool>,
    status: &Mutex<Status>,
    grant: Option<std::path::PathBuf>,
) {
    let set = |granted: bool, error: Option<String>| {
        *status.lock().unwrap_or_else(|e| e.into_inner()) = Status { granted, error };
    };
    let kept = || grant.as_ref().map(skywalk_linux::ScreenGrant::at);
    let restorable = || kept().is_some_and(|grant| grant.token().is_some());
    let declined = || {
        report_consent(core, false, false);
        if let Some(grant) = kept() {
            skywalk::ignored!(
                skywalk::trace::CAPTURE,
                "the screen sharing refusal could not be kept for the next start",
                grant.mark_declined()
            );
        }
    };
    let refused = |error: &skywalk_media::Error| {
        if stop.load(Ordering::Acquire) {
            return;
        }
        if matches!(error, skywalk_media::Error::CaptureDenied(_)) {
            declined();
        }
        set(false, Some(refusal(error)));
    };
    if let Some(grant) = kept() {
        match grant.declined() {
            Ok(true) => {
                report_consent(core, false, false);
                set(
                    false,
                    Some("Screen sharing was declined on this computer.".into()),
                );
                return;
            }
            Err(error) => {
                refused(&error);
                return;
            }
            Ok(false) => {}
        }
    }
    let startup = skywalk::BackendStartup::with_stop(Arc::clone(stop), CONSENT_TIMEOUT);
    // Previous geometry and permissions describe a past session only.
    let first = match WaylandCapture::open(startup, kept()) {
        Ok(opened) => opened,
        Err(error) => {
            refused(&error);
            return;
        }
    };
    let mut screen = described(&first);
    let mut monitor = first.monitor().clone();
    let mut input = Arc::new(Mutex::new(first.desktop()));
    let mut capture = Some(first);
    // When the compositor supplies no stable identity, keep the same
    // session as for an ephemeral grant. Two monitors can have equal size.
    let mut releases = monitor.identifiable() && restorable();
    let mut registration = match install(core, stop, screen, &input) {
        Ok(registration) => registration,
        Err(error) => {
            set(false, Some(error.to_string()));
            return;
        }
    };
    set(true, None);
    let mut idle_since = std::time::Instant::now();
    let mut backoff = crate::backoff::Backoff::default();
    while !stop.load(Ordering::Acquire) {
        if capture.as_ref().is_some_and(WaylandCapture::revoked) {
            // The compositor gives no reliable distinction between a grant
            // closed by its user and a lock that closes the whole session.
            // Neither is permission to open another dialog.
            declined();
            set(
                false,
                Some("Screen sharing was ended on this computer.".into()),
            );
            return;
        }
        if core.video_targets().unwrap_or_default().is_empty() {
            if releases && capture.is_some() && idle_since.elapsed() >= IDLE_RELEASE {
                registration.set_input_active(false);
                *input.lock().unwrap_or_else(|e| e.into_inner()) = None;
                capture = None;
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        if capture.is_none() {
            let Some(grant) = kept() else { return };
            let startup = match core.desktop_capture_startup(
                DISPLAY,
                stop.clone(),
                Duration::from_secs(20),
            ) {
                Ok(startup) => startup,
                Err(skywalk::Error::NoSession) => continue,
                Err(error) => {
                    set(false, Some(error.to_string()));
                    return;
                }
            };
            let opened = match WaylandCapture::open(startup.clone(), Some(grant.restore_only())) {
                Ok(opened) => opened,
                Err(error) => {
                    if matches!(startup.check(), Err(skywalk::Error::NoSession))
                        && restorable()
                        && !matches!(error, skywalk_media::Error::CaptureDenied(_))
                    {
                        continue;
                    }
                    refused(&error);
                    return;
                }
            };
            let now = described(&opened);
            releases = opened.monitor().identifiable() && restorable();
            match restoration(screen, now, opened.monitor() == &monitor) {
                Restoration::Resume => {
                    *input.lock().unwrap_or_else(|e| e.into_inner()) = opened.desktop();
                    registration.set_input_active(now.control);
                }
                Restoration::Replace => {
                    // Retire the old geometry and input lease before any
                    // frame or input can cross into the new grant.
                    drop(registration);
                    monitor = opened.monitor().clone();
                    screen = now;
                    input = Arc::new(Mutex::new(opened.desktop()));
                    registration = match install(core, stop, screen, &input) {
                        Ok(registration) => registration,
                        Err(error) => {
                            set(false, Some(error.to_string()));
                            return;
                        }
                    };
                }
            }
            capture = Some(opened);
            idle_since = std::time::Instant::now();
            set(true, None);
        }
        let Some(open_capture) = capture.as_ref() else {
            continue;
        };
        let served_from = std::time::Instant::now();
        let result = skywalk_media::serve_shared_capture(
            open_capture,
            core,
            stop,
            true,
            DISPLAY,
            // The cursor mode is fixed by the grant.
            |_| {},
            |target, width, height, fps, bps| {
                skywalk_linux::LinuxEncoder::open_codec(
                    width,
                    height,
                    fps,
                    bps,
                    target.codec,
                    target.matrix,
                )
            },
        );
        idle_since = std::time::Instant::now();
        // A run that served is not a failing source: only runs that end at
        // once lengthen the wait.
        if result.is_ok() || served_from.elapsed() >= Duration::from_secs(1) {
            backoff.reset();
        }
        match result {
            Ok(()) => set(true, None),
            Err(skywalk_media::PublishError::Media(
                error @ skywalk_media::Error::CaptureDenied(_),
            )) => {
                refused(&error);
                return;
            }
            Err(_) if !stop.load(Ordering::Acquire) && !open_capture.revoked() => {
                // Retry a transient read failure only within the still-open
                // session. Retrying never calls the portal again.
                set(
                    true,
                    Some("Screen sharing stopped. Try connecting again.".into()),
                );
                backoff.wait(stop);
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_declined_dialog_reads_as_declined_and_any_other_failure_names_its_cause() {
        use skywalk_media::Error;
        assert_eq!(
            refusal(&Error::CaptureDenied("declined")),
            "Screen sharing was declined on this computer."
        );
        assert_eq!(
            refusal(&Error::Unsupported("the RemoteDesktop portal")),
            "Screen sharing could not start: the RemoteDesktop portal is not available on this system."
        );
        assert_eq!(
            refusal(&Error::CaptureRejected(
                "choose one screen in the RemoteDesktop permission dialog"
            )),
            "Screen sharing could not start: choose one screen in the RemoteDesktop permission dialog."
        );
    }

    #[test]
    fn only_a_matching_portal_session_can_resume_an_admitted_desktop() {
        let first = skywalk_linux::GrantedScreen {
            width: 1920,
            height: 1080,
            separate_cursor: true,
            control: true,
        };
        assert_eq!(restoration(first, first, true), Restoration::Resume);
        assert_eq!(restoration(first, first, false), Restoration::Replace);
        for changed in [
            skywalk_linux::GrantedScreen {
                control: false,
                ..first
            },
            skywalk_linux::GrantedScreen {
                width: 1280,
                ..first
            },
            skywalk_linux::GrantedScreen {
                separate_cursor: false,
                ..first
            },
        ] {
            assert_eq!(restoration(first, changed, true), Restoration::Replace);
        }
    }

    #[test]
    fn a_view_only_grant_advertises_video_without_input() {
        let host = core();
        let screen = skywalk_linux::GrantedScreen {
            width: 1920,
            height: 1080,
            separate_cursor: false,
            control: false,
        };
        let registration = install(
            &host.inner,
            &AtomicBool::new(false),
            screen,
            &Arc::new(Mutex::new(None)),
        )
        .unwrap();
        let caps = host.inner.capabilities();
        assert!(caps.desktop_capture);
        assert!(!caps.keyboard && !caps.pointer);
        drop(registration);
        assert!(!host.inner.capabilities().desktop_capture);
    }

    fn core() -> SkywalkCore {
        let core = SkywalkCore {
            inner: Arc::new(
                Core::start(skywalk::CoreConfig {
                    listen: skywalk::Listen::Loopback,
                    relay: skywalk::RelaySettings::custom(vec![skywalk::CustomRelay::new(
                        "http://127.0.0.1:9",
                    )
                    .unwrap()])
                    .unwrap(),
                    ..skywalk::CoreConfig::default()
                })
                .unwrap(),
            ),
            previews: Mutex::new(std::collections::HashMap::new()),
            next_preview: std::sync::atomic::AtomicU64::new(1),
            audio_coordinator: Arc::new(crate::audio_native::AudioCoordinator::default()),
        };
        crate::unattended(&core);
        core
    }

    /// Stopping while the dialog waits closes the request and leaves
    /// nothing installed. Needs a desktop session bus; the dialog that
    /// appears closes by itself.
    #[test]
    #[ignore = "needs a desktop session with xdg-desktop-portal"]
    fn stopping_while_the_dialog_waits_ends_the_host_without_a_grant() {
        let host = core();
        let hosting = host.linux_host(None).unwrap();
        // A real timer: the dialog is left open for a second before the stop.
        std::thread::sleep(Duration::from_secs(1));
        assert!(!hosting.is_started());
        let stopped = Instant::now();
        hosting.stop();
        assert!(stopped.elapsed() < Duration::from_secs(5));
        assert!(hosting.has_ended());
        assert_eq!(hosting.error(), None);
        assert!(
            !host
                .capability_availability(None, crate::FfiCapability::DesktopView)
                .unwrap()
                .available
        );
    }

    /// The portal dialog needs someone at this computer to allow sharing,
    /// so this is run explicitly in the desktop session:
    /// `cargo test -p skywalk-app linux -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a desktop session and someone to allow the portal dialog"]
    fn a_viewer_receives_frames_from_the_linux_host() {
        let host = core();
        let viewer = core();
        host.prepare_native_video().unwrap();
        viewer.prepare_native_video().unwrap();
        let hosting = host.linux_host(None).unwrap();
        // Waits on a person answering the portal dialog, which no event reports.
        let until = Instant::now() + Duration::from_secs(120);
        while !hosting.is_started() {
            assert!(hosting.error().is_none(), "{:?}", hosting.error());
            assert!(Instant::now() < until, "the dialog was not answered");
            std::thread::sleep(Duration::from_millis(50));
        }
        host.start_hosting().unwrap();
        viewer
            .accept_invitation(host.create_invitation(60).unwrap())
            .unwrap();
        host.accept_invitation(viewer.create_invitation(60).unwrap())
            .unwrap();
        host.set_desktop_sharing(true, false, false, false).unwrap();
        let parent = viewer.begin_connect_services(host.endpoint_id()).unwrap();
        crate::wait::session_active(&viewer, parent.id);
        let parent = viewer.controller_session(parent.id).unwrap();
        let owner = viewer
            .attach_controller_service(parent.id, parent.generation, crate::FfiServiceKind::Desktop)
            .unwrap();
        let desktop = viewer
            .open_desktop_service(owner.id, owner.generation)
            .unwrap();
        let video = desktop.subscribe_video().unwrap();
        // A keyframe proves the grant, capture, encode and transport.
        let until = Instant::now() + Duration::from_secs(20);
        let frame = loop {
            if let Some(frame) = video.recv_timeout(500).unwrap() {
                if frame.keyframe {
                    break frame;
                }
            }
            assert!(
                Instant::now() < until,
                "no frame arrived; host error: {:?}",
                hosting.error()
            );
        };
        assert!(!frame.payload.is_empty());
        drop(desktop);
        hosting.stop();
    }
}
