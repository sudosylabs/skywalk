// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The host's clipboard adapter: native pasteboard writes, acknowledged
//! through the platform callback, for each Desktop's clipboard pipe.
use crate::{error::map_error, FfiError, SkywalkCore};
use skywalk::{Capability, RemoteStatus, ServiceInfo, ServiceKind, ServicePhase};

pub trait ClipboardWriter: Send + Sync {
    /// Called on a core worker, never the UI thread. Do not call back into Core.
    fn set_text(&self, text: String) -> Result<(), FfiError>;
}

struct NativeClipboard(Box<dyn ClipboardWriter>);
impl skywalk::HostClipboard for NativeClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), skywalk::Error> {
        self.0.set_text(text.to_owned()).map_err(|_| {
            skywalk::Error::Unsupported("the operating system could not update the clipboard")
        })
    }
}

/// One viewer, bound to the exact Desktop shown when the user chose Send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardTarget {
    peer: String,
    connection: u64,
    service: u64,
    generation: u64,
}

impl ClipboardTarget {
    pub(crate) fn for_connection(
        services: &[ServiceInfo],
        connection: u64,
        peer: &str,
    ) -> Option<Self> {
        let mut desktops = services.iter().filter(|service| {
            service.connection_id == connection
                && service.kind == ServiceKind::Desktop
                && service.phase == ServicePhase::Active
        });
        let desktop = desktops.next()?;
        if desktop.peer_id != peer || desktops.next().is_some() {
            return None;
        }
        Some(Self {
            peer: peer.to_owned(),
            connection,
            service: desktop.id,
            generation: desktop.generation,
        })
    }

    pub fn connection_id(&self) -> u64 {
        self.connection
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipboardStatus {
    #[default]
    Unavailable,
    Shared,
    Received,
}

impl crate::DesktopService {
    /// The latest host report controls presentation. The host checks the
    /// grant again before every write, including during report propagation.
    pub fn clipboard_status(&self) -> ClipboardStatus {
        let shared = self
            .core
            .upgrade()
            .and_then(|core| {
                core.peer_availability(&self.inner.info().peer_id)
                    .ok()
                    .flatten()
            })
            .is_some_and(|report| {
                report.contains(&(Capability::Clipboard, RemoteStatus::Available))
            });
        if !shared || self.inner.is_cancelled() {
            ClipboardStatus::Unavailable
        } else if self.inner.has_clipboard_text() {
            ClipboardStatus::Received
        } else {
            ClipboardStatus::Shared
        }
    }
}

impl SkywalkCore {
    pub fn install_clipboard(&self, writer: Box<dyn ClipboardWriter>) -> Result<(), FfiError> {
        self.inner
            .set_clipboard(Box::new(NativeClipboard(writer)))
            .map_err(map_error)
    }

    pub fn send_clipboard_to(
        &self,
        target: &ClipboardTarget,
        text: String,
    ) -> Result<(), FfiError> {
        let services = self.inner.hosted_services().map_err(map_error)?;
        let current = ClipboardTarget::for_connection(&services, target.connection, &target.peer);
        if current.as_ref() != Some(target) {
            return Err(FfiError::StaleSession);
        }
        if !self
            .inner
            .capability_availability(Some(&target.peer), Capability::Clipboard)
            .map_err(map_error)?
            .available
        {
            return Err(FfiError::ClipboardDenied);
        }
        self.publish_desktop_clipboard(target.service, target.generation, text)
    }
}
