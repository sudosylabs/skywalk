// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The first steps every computer's tab takes: connect to the computer, wait for the
//! connection to be ready, and ask to be let in to one of its services, which can wait for
//! someone there to accept. What the tab then opens (a desktop, its files) is its own.
//!
//! The tab hears of each step through [`Step`], so it can keep the connection to disconnect
//! however things end, and say when a person has to answer. A tab that is gone stops the
//! steps: [`admit`] returns [`Refused::Gone`].

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui_kit::{AppContext as _, AsyncApp};
use vnilink_app::{FfiError, FfiServiceKind, FfiSessionPhase, VnilinkCore};

/// How long a connection may take to become ready before the tab gives up on it.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// How long a quick admission is given before the tab says it is waiting for a person.
const WAITING_SHOWN_AFTER: Duration = Duration::from_millis(800);
const CONNECT_CHECK: Duration = Duration::from_millis(100);

/// Where the steps are, as the tab hears of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The connection was begun; the tab disconnects it however things end.
    Begun(u64),
    /// Someone at the other computer has to accept this one.
    Waiting,
    /// They answered, or no one had to.
    Answered,
}

/// The connection a service was admitted on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admitted {
    pub connection: u64,
    pub generation: u64,
}

/// Why the steps stopped.
#[derive(Debug)]
pub enum Refused {
    /// The engine refused or failed a step.
    Error(FfiError),
    /// The connection was never ready, or failed before it was.
    Unreachable,
    /// The tab went away.
    Gone,
}

/// Connects to `endpoint` and asks to be let in to its `kind` service. `told` hears each
/// step and returns `false` once the tab is gone.
pub async fn admit(
    core: Arc<VnilinkCore>,
    endpoint: String,
    kind: FfiServiceKind,
    cx: &mut AsyncApp,
    told: impl Fn(Step, &mut AsyncApp) -> bool + 'static,
) -> Result<Admitted, Refused> {
    let told = std::rc::Rc::new(told);
    let begun = {
        let core = core.clone();
        cx.background_spawn(async move { core.begin_connect_services(endpoint) })
            .await
            .map_err(Refused::Error)?
    };
    if !told(Step::Begun(begun.id), cx) {
        return Err(Refused::Gone);
    }

    let started = Instant::now();
    let generation = loop {
        let core = core.clone();
        let info = cx
            .background_spawn(async move { core.controller_session(begun.id) })
            .await
            .map_err(Refused::Error)?;
        match info.phase {
            FfiSessionPhase::Active => break info.generation,
            FfiSessionPhase::Failed { .. }
            | FfiSessionPhase::Stopping
            | FfiSessionPhase::Closed => {
                tracing::info!(?kind, "the connection for the service failed");
                return Err(Refused::Unreachable);
            }
            _ if started.elapsed() > CONNECT_LIMIT => return Err(Refused::Unreachable),
            _ => cx.background_executor().timer(CONNECT_CHECK).await,
        }
    };

    let (answered, answer) = oneshot::channel();
    core.admit(begun.id, generation, kind, move |result| {
        answered.send(result).ok();
    });
    let waiting = told.clone();
    let _waiting = cx.spawn(async move |cx| {
        cx.background_executor().timer(WAITING_SHOWN_AFTER).await;
        waiting(Step::Waiting, cx);
    });
    answer
        .await
        .unwrap_or(Err(FfiError::NoSession))
        .map_err(Refused::Error)?;
    if !told(Step::Answered, cx) {
        return Err(Refused::Gone);
    }
    Ok(Admitted {
        connection: begun.id,
        generation,
    })
}

/// Disconnects and forgets a connection a tab began. Blocks.
pub fn disconnect(core: &VnilinkCore, connection: u64) {
    if let Err(error) = core.disconnect_session(connection) {
        tracing::debug!(%error, "the tab's connection was already closed");
    }
    if let Err(error) = core.forget_controller_session(connection) {
        tracing::debug!(%error, "the tab's connection was already forgotten");
    }
}
