// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The System service a desktop opens on its connection. The first request asks the host
//! for admission and opens the pipe. The desktop keeps that service until it is cancelled
//! or the desktop closes. These calls can wait for the other computer.

use std::sync::{mpsc, Arc, Mutex, MutexGuard};

use crate::{
    FfiError, FfiPrivacyState, FfiServiceInfo, FfiServiceKind, FfiSystemAction, FfiSystemOperation,
    SystemServiceHandle, VnilinkCore,
};

/// A request for the other computer's system service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemRequest {
    Privacy(bool),
    Action(FfiSystemAction),
}

/// What the system service answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemAnswer {
    /// What the host actually restricted for this service.
    Privacy(FfiPrivacyState),
    Operation(FfiSystemOperation),
}

/// The remote System service owned by one desktop.
pub struct DesktopSystem {
    core: Arc<VnilinkCore>,
    connection: u64,
    state: Mutex<State>,
}

enum State {
    Idle,
    Opening,
    Waiting { _request: crate::PendingAdmission },
    Open(Arc<System>),
    Closed,
}

impl DesktopSystem {
    pub fn new(core: Arc<VnilinkCore>, connection: u64) -> Self {
        Self {
            core,
            connection,
            state: Mutex::new(State::Idle),
        }
    }

    /// Asks the other computer for an action, opening the service if necessary.
    pub fn ask(&self, request: SystemRequest) -> Result<SystemAnswer, FfiError> {
        self.service()?.ask(request)
    }

    /// Reads the existing lease without requesting admission or opening a new service.
    /// Older hosts can report another viewer's privacy, so compare the host's own
    /// connection number with the receipt it sent this service.
    pub fn privacy(&self) -> Result<FfiPrivacyState, FfiError> {
        let system = match &*self.lock() {
            State::Open(system) if !system.handle.is_cancelled() => system.clone(),
            _ => return Err(FfiError::NoSession),
        };
        let observed = system.handle.privacy()?;
        if !matches!(&*self.lock(), State::Open(current) if Arc::ptr_eq(current, &system))
            || system.handle.is_cancelled()
        {
            return Err(FfiError::NoSession);
        }
        let holder = *system
            .privacy_holder
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if observed.holder_connection.is_some() && observed.holder_connection != holder {
            return Err(FfiError::Busy);
        }
        Ok(observed)
    }

    fn service(&self) -> Result<Arc<System>, FfiError> {
        let previous = {
            let mut state = self.lock();
            match &*state {
                State::Closed => return Err(FfiError::NoSession),
                State::Opening | State::Waiting { .. } => return Err(FfiError::Busy),
                State::Open(system) if !system.handle.is_cancelled() => return Ok(system.clone()),
                State::Idle | State::Open(_) => {}
            }
            std::mem::replace(&mut *state, State::Opening)
        };
        if let State::Open(previous) = previous {
            previous.close(&self.core);
        }
        let opened = self.open().map(Arc::new);
        let mut state = self.lock();
        if matches!(*state, State::Closed) {
            drop(state);
            if let Ok(system) = opened {
                system.close(&self.core);
            }
            return Err(FfiError::NoSession);
        }
        *state = match &opened {
            Ok(system) => State::Open(system.clone()),
            Err(_) => State::Idle,
        };
        opened
    }

    fn open(&self) -> Result<System, FfiError> {
        let generation = self.core.controller_session(self.connection)?.generation;
        let (answered, answer) = mpsc::channel();
        {
            let mut state = self.lock();
            if !matches!(*state, State::Opening) {
                return Err(FfiError::NoSession);
            }
            let request = self.core.begin_admission(
                self.connection,
                generation,
                FfiServiceKind::System,
                move |result| {
                    answered.send(result).ok();
                },
            );
            *state = State::Waiting { _request: request };
        }
        // Closing the desktop drops the request and its sender. Hold no
        // state lock while the host is deciding or the pipe is opening.
        answer.recv().unwrap_or(Err(FfiError::NoSession))?;
        {
            let mut state = self.lock();
            if !matches!(*state, State::Waiting { .. }) {
                return Err(FfiError::NoSession);
            }
            *state = State::Opening;
        }
        System::open(&self.core, self.connection, generation)
    }

    /// Releases the service, including any privacy lease it holds. A request still queued on
    /// this desktop cannot open another service once it is closed.
    pub fn close(&self) {
        let previous = std::mem::replace(&mut *self.lock(), State::Closed);
        if let State::Open(system) = previous {
            system.close(&self.core);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for DesktopSystem {
    fn drop(&mut self) {
        self.close();
    }
}

struct System {
    owner: FfiServiceInfo,
    handle: Arc<SystemServiceHandle>,
    privacy_holder: Mutex<Option<u64>>,
}

impl System {
    fn open(core: &VnilinkCore, connection: u64, generation: u64) -> Result<Self, FfiError> {
        let owner =
            core.attach_controller_service(connection, generation, FfiServiceKind::System)?;
        match core.open_system_service(owner.id, owner.generation) {
            Ok(handle) => Ok(Self {
                owner,
                handle,
                privacy_holder: Mutex::new(None),
            }),
            Err(error) => {
                core.retire_controller_service(&owner);
                Err(error)
            }
        }
    }

    fn ask(&self, request: SystemRequest) -> Result<SystemAnswer, FfiError> {
        match request {
            SystemRequest::Privacy(on) => {
                let block_input = on && self.handle.support()?.support.input_block;
                let state = self.handle.set_privacy(on, block_input)?;
                *self
                    .privacy_holder
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = state.holder_connection;
                Ok(SystemAnswer::Privacy(state))
            }
            SystemRequest::Action(action) => {
                self.handle.execute(action).map(SystemAnswer::Operation)
            }
        }
    }

    fn close(&self, core: &VnilinkCore) {
        self.handle.close();
        core.retire_controller_service(&self.owner);
    }
}
