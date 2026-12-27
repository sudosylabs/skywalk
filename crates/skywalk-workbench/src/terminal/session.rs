// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! One tab's shell on another computer.
//!
//! [`TerminalSession`] connects and asks to be let in to the computer's Terminal service
//! ([`crate::connection`]), opens a shell there at the tab's size, and reads its output into
//! the tab's [`Screen`] as it arrives. Keys go to the shell as they are typed.
//!
//! When the shell exits, the screen keeps what it showed and the connection stays: Enter
//! opens a new shell on it. A dropped connection holds the keys typed until it is back; the
//! shell there ends with the link, so the tab then says so and Enter starts a new one. Like
//! the other tabs, nothing redials once the connection is gone: the tab says why
//! ([`Ending`]) and offers to try again. Closing the tab closes the shell in
//! the background.

use std::{sync::Arc, time::Duration};

use gpui_kit::{App, AppContext, Context, Subscription, Task, WeakEntity};
use skywalk_app::{
    FfiError, FfiServiceInfo, FfiServiceKind, FfiSessionPhase, FfiTerminalEvent, FfiTerminalSize,
    SkywalkCore, TerminalService,
};

use super::screen::{Screen, Size};
use crate::{
    computers::Device,
    connection::{self, Admitted, Ending, Refused, Step},
    engine::Engine,
};

/// How often the connection under a live shell is looked at.
const LIVE_CHECK: Duration = Duration::from_millis(300);
/// The most bytes typed while the connection is back held for it.
const MOST_HELD: usize = 64 * 1024;
/// The most events read before the screen is drawn again.
const EVENTS_PER_DRAW: usize = 256;

/// Where the shell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    /// Someone at the other computer has to accept this one.
    Waiting,
    Live,
    /// The connection dropped and the engine is bringing it back.
    Reconnecting,
    /// The shell exited, with its code when it gave one; Enter opens a new one.
    Exited(Option<u32>),
    Ended(Ending),
}

/// The open shell.
struct Open {
    core: Arc<SkywalkCore>,
    owner: FfiServiceInfo,
    closed: std::sync::Once,
    service: Arc<TerminalService>,
    /// The shell's name, such as `zsh`.
    shell: String,
}

// A successful background open may outlive the tab awaiting it. Normal
// closure already ran on the executor by the time the last reference drops.
impl Drop for Open {
    fn drop(&mut self) {
        self.close();
    }
}

impl Open {
    /// Attaches to the Terminal service of a connection the other computer let this one in
    /// to, and opens a shell `size` big. Blocks.
    fn attach(core: Arc<SkywalkCore>, admitted: Admitted, size: Size) -> Result<Self, FfiError> {
        let owner = core.attach_controller_service(
            admitted.connection,
            admitted.generation,
            FfiServiceKind::Terminal,
        )?;
        let service = match core.open_terminal_service(owner.id, owner.generation, ffi(size)) {
            Ok(service) => service,
            Err(error) => {
                core.retire_controller_service(&owner);
                return Err(error);
            }
        };
        let shell = service.session().shell;
        let shell = shell
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&shell)
            .trim_end_matches(".exe")
            .to_owned();
        Ok(Self {
            core,
            owner,
            closed: std::sync::Once::new(),
            service,
            shell,
        })
    }

    fn close(&self) {
        self.closed.call_once(|| {
            self.service.close();
            self.core.retire_controller_service(&self.owner);
        });
    }
}

fn ffi(size: Size) -> FfiTerminalSize {
    FfiTerminalSize {
        rows: size.rows,
        columns: size.columns,
    }
}

/// One tab's shell on a computer.
pub struct TerminalSession {
    device: Device,
    phase: Phase,
    screen: Screen,
    core: Option<Arc<SkywalkCore>>,
    connection: Option<u64>,
    admitted: Option<Admitted>,
    open: Option<Arc<Open>>,
    /// The last shell's name, kept after it exits.
    shell: Option<String>,
    /// Keys typed while the connection was coming back.
    held: Vec<u8>,
    /// Whether the engine skipped output the tab read too slowly.
    skipped: bool,
    refused_input: bool,
    resize_pending: bool,
    connecting: Option<Task<()>>,
    redraw: Option<Task<()>>,
    reading: Option<Task<()>>,
    checking: Option<Task<()>>,
    _release: Option<Subscription>,
}

impl TerminalSession {
    pub fn new(device: Device, size: Size, cx: &mut Context<Self>) -> Self {
        let release = cx.on_release(|this: &mut Self, cx: &mut App| this.close(cx));
        let mut this = Self::empty(device, Phase::Connecting, size);
        this._release = Some(release);
        this.connect(cx);
        this
    }

    /// A session shown as `phase` after the shell wrote `output`, without connecting, for a
    /// sample.
    pub fn sample(device: Device, phase: Phase, size: Size, shell: &str, output: &[u8]) -> Self {
        let mut this = Self::empty(device, phase, size);
        this.screen.feed(output);
        this.screen.replies();
        this.shell = Some(shell.to_owned());
        this
    }

    fn empty(device: Device, phase: Phase, size: Size) -> Self {
        Self {
            device,
            phase,
            screen: Screen::new(size),
            core: None,
            connection: None,
            admitted: None,
            open: None,
            shell: None,
            held: Vec::new(),
            skipped: false,
            refused_input: false,
            resize_pending: false,
            connecting: None,
            redraw: None,
            reading: None,
            checking: None,
            _release: None,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// The screen, for what the person does to it: scrolling, selecting, finding.
    pub fn screen_mut(&mut self) -> &mut Screen {
        &mut self.screen
    }

    pub fn shell(&self) -> Option<&str> {
        self.shell.as_deref()
    }

    pub fn refused_input(&self) -> bool {
        self.refused_input
    }

    pub fn skipped(&self) -> bool {
        self.skipped
    }

    /// Sends what the person typed or pasted. After the shell exited, Enter opens a new one;
    /// while the connection is coming back, keys wait for it.
    pub fn input(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        match self.phase {
            Phase::Live => {
                self.screen.scroll_to_bottom();
                self.send(bytes);
                cx.notify();
            }
            Phase::Reconnecting => {
                let room = MOST_HELD.saturating_sub(self.held.len());
                if bytes.len() <= room {
                    self.held.extend_from_slice(bytes);
                } else {
                    self.refused_input = true;
                    cx.notify();
                }
            }
            Phase::Exited(_) if bytes.contains(&b'\r') => self.new_shell(cx),
            _ => {}
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let Some(open) = &self.open else {
            return;
        };
        if bytes.is_empty() {
            return;
        }
        if let Err(error) = open.service.input_batch(bytes) {
            tracing::info!(%error,"the shell did not take what was typed");
            self.refused_input = true;
        }
    }

    fn send_size(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        self.resize_pending = match open.service.resize(ffi(self.screen.size())) {
            Ok(()) => false,
            Err(FfiError::Busy) => true,
            Err(error) => {
                tracing::debug!(%error,"the shell was not resized");
                false
            }
        };
    }

    /// Gives the shell room for `size` cells.
    pub fn resize(&mut self, size: Size, cx: &mut Context<Self>) {
        if !self.screen.resize(size) {
            return;
        }
        self.send_size();
        cx.notify();
    }

    /// Connects again after an ending.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Ended(_)) {
            self.connect(cx);
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Connecting;
        self.admitted = None;
        cx.notify();
        let Some(core) = Engine::global(cx).read(cx).core() else {
            self.end(Ending::EngineClosed, cx);
            return;
        };
        self.core = Some(core.clone());
        let endpoint = self.device.id.to_string();
        let size = self.screen.size();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let opened = open(core, endpoint, size, this.clone(), cx).await;
            this.update(cx, |this, cx| match opened {
                Ok(open) => this.go_live(open, cx),
                Err(ending) => this.end(ending, cx),
            })
            .ok();
        }));
    }

    /// Opens a new shell on the connection the last one ran on, or connects again when that
    /// connection is gone.
    fn new_shell(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(admitted)) = (self.core.clone(), self.admitted) else {
            self.connect(cx);
            return;
        };
        self.phase = Phase::Connecting;
        cx.notify();
        let size = self.screen.size();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let opened = cx
                .background_spawn(async move { Open::attach(core, admitted, size) })
                .await;
            this.update(cx, |this, cx| match opened {
                Ok(open) => this.go_live(open, cx),
                Err(error) => {
                    tracing::info!(%error, "a new shell was not opened on the connection");
                    this.close(cx);
                    this.connect(cx);
                }
            })
            .ok();
        }));
    }

    fn go_live(&mut self, open: Open, cx: &mut Context<Self>) {
        let open = Arc::new(open);
        self.shell = Some(open.shell.clone());
        self.open = Some(open.clone());
        self.phase = Phase::Live;
        self.skipped = false;
        self.held.clear();
        self.connecting = None;
        // The shell may have started at an older size than the tab has now.
        self.refused_input = false;
        self.send_size();
        self.reading = Some(cx.spawn({
            let open = open.clone();
            async move |this, cx| {
                loop {
                    let mut events = Vec::new();
                    if let Some(first) = open.service.next_event().await {
                        events.push(first);
                    }
                    while events.len() < EVENTS_PER_DRAW
                        && let Some(event) = open.service.poll()
                    {
                        events.push(event);
                    }
                    // A terminal stream may end before a shell exit. Prefer
                    // the owner's recorded reason to a generic broken pipe.
                    let ending = if events.is_empty()
                        || matches!(events.last(), Some(FfiTerminalEvent::Failed { .. }))
                    {
                        let open = open.clone();
                        cx.background_spawn(async move {
                            connection::service_ending(&open.core, &open.owner)
                        })
                        .await
                    } else {
                        None
                    };
                    let going = this.update(cx, |this, cx| {
                        if !this
                            .open
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &open))
                        {
                            return false;
                        }
                        if events.is_empty() {
                            this.end(ending.unwrap_or(Ending::Lost), cx);
                            return false;
                        }
                        this.take(events, ending, cx)
                    });
                    if !matches!(going, Ok(true)) {
                        return;
                    }
                }
            }
        }));
        self.checking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LIVE_CHECK).await;
                let Ok(Some((core, connection))) =
                    this.read_with(cx, |this, _| this.core.clone().zip(this.connection))
                else {
                    return;
                };
                let phase = cx
                    .background_spawn(async move { core.controller_session(connection) })
                    .await
                    .map(|info| info.phase);
                if !matches!(
                    this.update(cx, |this, cx| this.checked(phase, cx)),
                    Ok(true)
                ) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Takes in what the shell sent; `false` once it has ended.
    fn take(
        &mut self,
        events: Vec<FfiTerminalEvent>,
        ending: Option<Ending>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut going = true;
        for event in events {
            match event {
                FfiTerminalEvent::Output { bytes } => self.screen.feed_part(&bytes),
                FfiTerminalEvent::OutputGap { lost_bytes } => {
                    tracing::info!(
                        lost_bytes,
                        "the shell's output came faster than it was read"
                    );
                    self.screen.interrupt();
                    self.skipped = true;
                }
                FfiTerminalEvent::Exited { code } => {
                    self.exited(Some(code), cx);
                    going = false;
                }
                FfiTerminalEvent::Failed { message } => {
                    tracing::warn!(%message, "the shell failed on the other computer");
                    if let Some(ending) = ending {
                        self.end(ending, cx);
                    } else {
                        self.exited(None, cx);
                    }
                    going = false;
                }
            }
        }
        self.screen.refresh_find();
        if going {
            self.arm_redraw(cx);
        }
        let replies = self.screen.replies();
        if going && !replies.is_empty() {
            self.send(&replies);
        }
        cx.notify();
        going
    }

    /// One cancellable deadline per open shell, renewed by the parser.
    fn arm_redraw(&mut self, cx: &mut Context<Self>) {
        self.redraw = None;
        let (Some(deadline), Some(open)) = (self.screen.deadline(), self.open.clone()) else {
            return;
        };
        self.redraw = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(deadline.saturating_duration_since(std::time::Instant::now()))
                .await;
            this.update(cx, |this, cx| {
                if !this
                    .open
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &open))
                    || this.screen.deadline() != Some(deadline)
                {
                    return;
                }
                if std::time::Instant::now() < deadline {
                    this.arm_redraw(cx);
                    return;
                }
                this.screen.finish_update();
                let replies = this.screen.replies();
                if !replies.is_empty() {
                    this.send(&replies);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Takes in how the connection is; `false` once it has ended.
    fn checked(
        &mut self,
        phase: Result<FfiSessionPhase, FfiError>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.phase, Phase::Live | Phase::Reconnecting) {
            return false;
        }
        match phase {
            Ok(FfiSessionPhase::Reconnecting) => {
                if self.phase != Phase::Reconnecting {
                    self.phase = Phase::Reconnecting;
                    cx.notify();
                }
                true
            }
            Ok(FfiSessionPhase::Failed { .. } | FfiSessionPhase::Closed) | Err(_) => {
                self.end(Ending::Lost, cx);
                false
            }
            Ok(_) => {
                if self.resize_pending {
                    self.send_size();
                }
                if self.phase == Phase::Reconnecting {
                    self.phase = Phase::Live;
                    let held = std::mem::take(&mut self.held);
                    self.send(&held);
                    cx.notify();
                }
                true
            }
        }
    }

    /// The shell ended; the connection stays for the next one.
    fn exited(&mut self, code: Option<u32>, cx: &mut Context<Self>) {
        self.phase = Phase::Exited(code);
        self.redraw = None;
        self.screen.interrupt();
        self.screen.replies();
        self.reading = None;
        self.checking = None;
        self.held.clear();
        if let Some(open) = self.open.take() {
            cx.background_spawn(async move { open.close() }).detach();
        }
        cx.notify();
    }

    fn end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        if ending == Ending::Failed {
            tracing::warn!("the terminal ended for an unexpected reason");
        }
        self.phase = Phase::Ended(ending);
        self.connecting = None;
        self.redraw = None;
        self.screen.interrupt();
        self.screen.replies();
        self.reading = None;
        self.checking = None;
        self.held.clear();
        self.close(cx);
        cx.notify();
    }

    /// Closes the shell in the background.
    fn close(&mut self, cx: &mut App) {
        self.connection = None;
        self.admitted = None;
        if let Some(open) = self.open.take() {
            cx.background_spawn(async move { open.close() }).detach();
        }
    }
}

/// Connects to `endpoint`, waits to be let in to its Terminal service, and opens a shell
/// `size` big.
async fn open(
    core: Arc<SkywalkCore>,
    endpoint: String,
    size: Size,
    this: WeakEntity<TerminalSession>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<Open, Ending> {
    let failed = |error: FfiError| {
        tracing::warn!(%error, "the terminal could not be opened");
        Ending::from_error(&error)
    };
    let told = {
        let this = this.clone();
        move |step: Step, cx: &mut gpui_kit::AsyncApp| {
            this.update(cx, |this, cx| match step {
                Step::Begun(connection) => this.connection = Some(connection),
                Step::Waiting if this.phase == Phase::Connecting => {
                    this.phase = Phase::Waiting;
                    cx.notify();
                }
                Step::Answered if this.phase == Phase::Waiting => {
                    this.phase = Phase::Connecting;
                    cx.notify();
                }
                Step::Waiting | Step::Answered => {}
            })
            .is_ok()
        }
    };
    let admitted = connection::admit(core.clone(), endpoint, FfiServiceKind::Terminal, cx, told)
        .await
        .map_err(|refused| match refused {
            Refused::Error(error) => failed(error),
            Refused::Unreachable | Refused::Gone => Ending::Lost,
        })?;
    this.update(cx, |this, _| this.admitted = Some(admitted))
        .map_err(|_| Ending::Lost)?;
    cx.background_spawn(async move { Open::attach(core, admitted, size) })
        .await
        .map_err(failed)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::time::Instant;

    use gpui_kit::{Entity, TestAppContext};

    use super::*;
    use crate::computers::{Presence, Screen as Display};

    const SIZE: Size = Size {
        rows: 24,
        columns: 80,
    };

    /// Runs the app until `done` holds of the session, and panics naming `what` if that takes
    /// longer than eight seconds. The shell runs on real threads the test cannot step, so
    /// between runs it lets the clock and the threads move.
    fn wait(
        cx: &mut TestAppContext,
        session: &Entity<TerminalSession>,
        what: &str,
        done: impl Fn(&TerminalSession) -> bool,
    ) {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            if cx.read(|cx| done(session.read(cx))) {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "waited for {what}, which did not happen"
            );
            cx.executor().advance_clock(LIVE_CHECK);
            std::thread::park_timeout(Duration::from_millis(2));
        }
    }

    fn shown(session: &TerminalSession) -> String {
        session
            .screen()
            .lines()
            .iter()
            .map(|line| line.text().trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[gpui::test]
    fn a_shell_exits_and_enter_opens_another_on_the_same_connection(cx: &mut TestAppContext) {
        story(cx).expect("the loopback terminal fixture completes");
    }

    fn story(cx: &mut TestAppContext) -> Result<(), FfiError> {
        cx.executor().allow_parking();
        let host = SkywalkCore::create_loopback_for_test()?;
        let controller = Arc::new(SkywalkCore::create_loopback_for_test()?);
        host.start_hosting()?;
        controller.accept_invitation(host.create_invitation(60)?)?;
        host.accept_invitation(controller.create_invitation(60)?)?;
        host.enable_native_terminal(
            "/bin/sh".into(),
            std::env::temp_dir().to_string_lossy().into_owned(),
        )?;
        host.set_service_sharing(FfiServiceKind::Terminal, true)?;
        let device = Device {
            id: host.endpoint_id().into(),
            name: "Test computer".into(),
            system: None,
            route: None,
            presence: Presence::Connected,
            screen: Display::None,
        };
        let session = cx.update(|cx| {
            let engine = cx.new(|_| Engine::loopback(controller.clone()));
            Engine::set_global(engine, cx);
            cx.new(|cx| TerminalSession::new(device, SIZE, cx))
        });
        wait(cx, &session, "the shell to open", |session| {
            session.phase() == Phase::Live
        });
        assert_eq!(
            cx.read(|cx| session.read(cx).shell().map(str::to_owned)),
            Some("sh".into())
        );

        let type_in = |cx: &mut TestAppContext, text: &str| {
            session.update(cx, |session, cx| session.input(text.as_bytes(), cx));
        };
        type_in(cx, "stty size; echo made-$((6*7)); exit 3\r");
        wait(cx, &session, "the shell to exit", |session| {
            session.phase() == Phase::Exited(Some(3))
        });
        let shown_after_exit = cx.read(|cx| shown(session.read(cx)));
        assert!(shown_after_exit.contains("24 80"), "{shown_after_exit}");
        assert!(shown_after_exit.contains("made-42"), "{shown_after_exit}");
        let connection = cx.read(|cx| session.read(cx).connection);
        assert!(
            controller.controller_services()?.is_empty(),
            "the exited shell's service closed"
        );

        // Keys other than Enter do nothing; Enter opens a new shell on the same connection.
        type_in(cx, "x");
        assert_eq!(
            cx.read(|cx| session.read(cx).phase()),
            Phase::Exited(Some(3))
        );
        type_in(cx, "\r");
        wait(cx, &session, "a new shell to open", |session| {
            session.phase() == Phase::Live
        });
        assert_eq!(cx.read(|cx| session.read(cx).connection), connection);
        assert!(
            cx.read(|cx| shown(session.read(cx))).contains("made-42"),
            "the screen keeps what the last shell showed"
        );

        // A resize reaches the new shell.
        session.update(cx, |session, cx| {
            session.resize(
                Size {
                    rows: 30,
                    columns: 100,
                },
                cx,
            )
        });
        type_in(cx, "stty size\r");
        wait(cx, &session, "the new size to be shown", |session| {
            shown(session).contains("30 100")
        });

        drop(session);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(
            controller.controller_services()?.is_empty(),
            "closing the tab closes the shell"
        );
        controller.shutdown();
        host.shutdown();
        Ok(())
    }
}
