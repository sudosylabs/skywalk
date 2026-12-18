// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Typed operations for the Rust workbench. The facade owns access to the
//! engine, retained relay credentials, pairing transitions and host snapshots.
//! A view can hold a preview for retries without copying its token to a handle table.

use std::{collections::HashSet, time::Duration};

use crate::SkywalkCore;
use skywalk::{
    power::PowerPolicy, terminal::TerminalPolicy, CustomRelay, Quality, RelaySettings,
    ServicePhase, SharingPolicy, SharingPolicyUpdate, SystemPolicy, SystemSupport, VideoCodec,
};

/// What paired computers may use here, as the engine keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub sharing: SharingPolicy,
    /// The remote actions this computer allows.
    pub remote_actions: SystemPolicy,
    /// The remote actions this computer can carry out.
    pub supported: SystemSupport,
}

/// What the engine keeps of this computer's own settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The name chosen for this computer; `None` uses the system's.
    pub name: Option<String>,
    /// The system's name for this computer, which paired computers are told when none was
    /// chosen.
    pub system_name: Option<String>,
    pub power: PowerPolicy,
    pub terminal: TerminalPolicy,
    /// The relays saved for the next start; empty uses VniLink's public relays.
    pub relays: Vec<Relay>,
    /// Whether the relays in use differ from the saved ones until VniLink restarts.
    pub relays_wait_for_restart: bool,
}

/// A relay saved for this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relay {
    pub url: String,
    pub token: RelayToken,
}

/// The token a relay is reached with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayToken {
    None,
    /// The engine keeps one, and never shows it.
    Kept,
    /// Typed for a relay being added; given to the engine once, with it.
    New(Secret),
}

/// A secret typed into the window, never written to the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(…)")
    }
}

impl Kept {
    /// Writes what differs from `before`. Blocks: run it off the foreground.
    pub fn save_changes(
        &self,
        application: &SkywalkCore,
        before: &Self,
    ) -> Result<(), skywalk::Error> {
        let core = &application.inner;
        if self.name != before.name {
            core.set_computer_name(self.name.as_deref())?;
        }
        if self.power != before.power {
            core.set_power_policy(self.power)?;
        }
        if self.terminal != before.terminal {
            core.set_terminal_policy(self.terminal)?;
        }
        if self.relays != before.relays {
            core.set_relay(self.relay_settings(core)?)?;
        }
        Ok(())
    }

    /// The relays to save: each saved one with the token the engine keeps, and each new one
    /// with the token typed for it, if any.
    fn relay_settings(&self, core: &skywalk::Core) -> Result<RelaySettings, skywalk::Error> {
        if self.relays.is_empty() {
            return Ok(RelaySettings::public_n0());
        }
        let saved = match core.relay_configuration()? {
            RelaySettings::Custom(saved) => saved,
            RelaySettings::Public => Vec::new(),
        };
        let relays = self
            .relays
            .iter()
            .map(|relay| {
                match (
                    &relay.token,
                    saved.iter().find(|saved| saved.url() == relay.url),
                ) {
                    (RelayToken::New(Secret(token)), _) => {
                        CustomRelay::new(relay.url.clone())?.with_auth_token(token.clone())
                    }
                    (_, Some(saved)) => Ok(saved.clone()),
                    (_, None) => CustomRelay::new(relay.url.clone()),
                }
            })
            .collect::<Result<_, _>>()?;
        RelaySettings::custom(relays)
    }
}

/// Active host connections, admission questions and cancellable local notices.
#[derive(Default)]
pub struct Activity {
    pub requests: Vec<skywalk::AdmissionRequest>,
    pub notices: Vec<skywalk::ScheduledSystemAction>,
    pub peers: Vec<(u64, String)>,
    pub services: Vec<(u64, crate::FfiServiceKind)>,
    pub native_clipboard: bool,
    pub clipboard_targets: Vec<crate::ClipboardTarget>,
    pub control: Option<String>,
    pub checks: Vec<(String, String)>,
    pub waiting: HashSet<String>,
}

impl Activity {
    pub fn pending(&self) -> bool {
        self.control.is_some()
            || !self.checks.is_empty()
            || !self.notices.is_empty()
            || !self.requests.is_empty()
    }
}

/// What a refresh reads from the engine.
pub struct Reading {
    pub devices: Vec<skywalk::DeviceInfo>,
    pub hosting: bool,
    pub this_computer: Option<String>,
    /// The paired computers using a service here now.
    pub activity: Activity,
    pub access: Access,
    pub kept: Kept,
    /// Whether a terminal is open here, kept while its computer is away included.
    pub terminal_open: bool,
}

impl SkywalkCore {
    /// What the window shows of the engine now. Blocks: run it off the foreground.
    pub fn reading(&self) -> Result<Reading, skywalk::Error> {
        let core = &self.inner;
        let snapshot = core.snapshot()?;
        let name = core.computer_name()?;
        let kept = Kept {
            name: name.chosen.clone(),
            system_name: name.system.clone(),
            power: core.power_policy()?,
            terminal: core.terminal_policy()?,
            relays: match core.relay_configuration()? {
                RelaySettings::Public => Vec::new(),
                RelaySettings::Custom(relays) => relays
                    .iter()
                    .map(|relay| Relay {
                        url: relay.url().to_owned(),
                        token: if relay.has_auth_token() {
                            RelayToken::Kept
                        } else {
                            RelayToken::None
                        },
                    })
                    .collect(),
            },
            relays_wait_for_restart: core.relay_restart_required()?,
        };
        let access = Access {
            sharing: core.sharing_policy()?,
            remote_actions: core.system_policy()?,
            supported: core.system_support()?.0,
        };
        let hosted = core.hosted_services()?;
        let mut peers: Vec<_> = hosted
            .iter()
            .filter(|service| service.phase == ServicePhase::Active)
            .map(|service| (service.connection_id, service.peer_id.clone()))
            .collect();
        peers.sort();
        peers.dedup();
        let native_clipboard = snapshot.capabilities.clipboard;
        let clipboard_targets = if native_clipboard && access.sharing.clipboard {
            peers
                .iter()
                .filter_map(|(id, peer)| crate::ClipboardTarget::for_connection(&hosted, *id, peer))
                .collect()
        } else {
            Vec::new()
        };
        let activity = Activity {
            services: hosted
                .iter()
                .filter(|service| service.phase == ServicePhase::Active)
                .map(|service| (service.connection_id, service.kind.into()))
                .collect(),
            native_clipboard,
            clipboard_targets,
            requests: core.admission_requests()?,
            notices: core.scheduled_system_actions()?,
            peers,
            waiting: core.awaiting_approval()?.into_iter().collect(),
            control: core.control_request()?.map(|request| request.endpoint_id),
            checks: core.pending_control_checks()?,
        };
        Ok(Reading {
            devices: snapshot.devices,
            hosting: snapshot.hosting,
            this_computer: name.chosen.or(name.system),
            activity,
            access,
            kept,
            terminal_open: !core.hosted_terminal_sessions()?.is_empty(),
        })
    }

    pub fn workbench_events(&self) -> Result<skywalk::EventSubscription, skywalk::Error> {
        self.inner.subscribe()
    }

    pub fn notice_presented(&self, id: u64, painted_at: std::time::Instant) {
        self.inner.system_notice_presented_at(id, painted_at);
    }

    pub fn withdraw_local_notices(&self) {
        self.inner.withdraw_local_system_notices();
    }

    pub fn change_access(&self, update: SharingPolicyUpdate) -> Result<(), skywalk::Error> {
        self.inner.change_sharing_policy(update)
    }

    pub fn change_remote_action(
        &self,
        set: fn(&mut SystemPolicy, bool),
        on: bool,
    ) -> Result<(), skywalk::Error> {
        let mut policy = self.inner.system_policy()?;
        set(&mut policy, on);
        self.inner.set_system_policy(policy)
    }

    pub fn prefer_codec(&self, codec: Option<VideoCodec>) -> Result<(), skywalk::Error> {
        self.inner.set_desktop_codec_default(codec)
    }

    pub fn prefer_quality(&self, quality: Quality) -> Result<(), skywalk::Error> {
        self.inner.set_desktop_quality_defaults(quality)
    }

    pub fn invite_for_control(
        &self,
        lifetime: Duration,
    ) -> Result<skywalk::PairingFile, skywalk::Error> {
        self.inner.export_pairing_file(lifetime, true)
    }

    pub fn preview_invitation(
        &self,
        bytes: &[u8],
    ) -> Result<skywalk::PairingPreview, skywalk::Error> {
        self.inner.open_pairing_file(bytes)
    }

    pub fn accept_preview(
        &self,
        preview: &skywalk::PairingPreview,
        digits: &str,
    ) -> Result<String, skywalk::Error> {
        let device = self.inner.confirm_pairing(preview, digits)?;
        self.reach_paired_device(&device.endpoint_id)?;
        Ok(device.endpoint_id)
    }

    pub fn reach_paired_device(&self, endpoint: &str) -> Result<(), skywalk::Error> {
        self.inner.begin_connect_services(endpoint).map(drop)
    }

    pub fn approve_control(&self, digits: &str) -> Result<skywalk::DeviceInfo, skywalk::Error> {
        self.inner.confirm_control_request(digits)
    }
}
