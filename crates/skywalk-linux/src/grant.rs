// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The desktop portal's grant to share this computer's screen, kept between
//! starts.
//!
//! Asked to keep a grant until it is revoked, the RemoteDesktop and
//! ScreenCast portals may answer a start with a restore token. Offered on
//! the next start, it lets the portal restore consent or ask again. Each
//! token is valid for one attempt and the portal can decline to replace it.
//!
//! The token stands for that consent. For an application that is not
//! sandboxed the portal cannot tell which program offers it, so it is kept
//! in a file only this user can read, beside the engine's other private
//! state, and never logged.
// trace: records every ignored failure

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use skywalk_media::Error;

// Portal tokens are single-line. Store a refusal in the same private
// installation file so reset retires either decision and never both.
const DECLINED: &str = "skywalk:screen-sharing\ndeclined";

enum Decision {
    Ask,
    Declined,
    Restore(String),
}

/// Where one restore token is kept.
pub struct ScreenGrant {
    path: PathBuf,
    restore_only: bool,
}

/// What a portal session shares. A previous description alone grants no
/// access. The current session determines the geometry and input permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantedScreen {
    pub width: u16,
    pub height: u16,
    /// The compositor reports the pointer apart from the picture.
    pub separate_cursor: bool,
    /// Remote interaction was allowed with the screen.
    pub control: bool,
}

impl ScreenGrant {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            restore_only: false,
        }
    }

    /// Reopening for a viewer requires a kept token. A missing file must
    /// never silently turn that attempt into a new request for consent.
    pub fn restore_only(mut self) -> Self {
        self.restore_only = true;
        self
    }

    fn decision(&self) -> Result<Decision, Error> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Decision::Ask),
            Err(_) => {
                return Err(Error::InvalidSetting(
                    "the previous screen sharing decision could not be read",
                ))
            }
        };
        let token = text.trim();
        if token == DECLINED {
            return Ok(Decision::Declined);
        }
        if token.is_empty() || token.contains(['\n', '\r']) {
            return Err(Error::InvalidSetting(
                "the previous screen sharing decision is malformed",
            ));
        }
        Ok(Decision::Restore(token.to_owned()))
    }

    /// Remember a refusal across starts. If replacement fails, retire the
    /// old token anyway so a later start cannot offer the withdrawn grant.
    pub fn mark_declined(&self) -> Result<(), Error> {
        if let Err(error) = replace_private(&self.path, DECLINED) {
            if !matches!(self.decision(), Ok(Decision::Declined)) {
                self.forget()?;
            }
            return Err(error);
        }
        Ok(())
    }

    /// Only turning sharing back on locally permits another dialog.
    /// Preserve a valid restore token when there was no refusal.
    pub fn allow_prompt(&self) -> Result<(), Error> {
        if matches!(self.decision()?, Decision::Declined) {
            self.forget()?;
        }
        Ok(())
    }

    pub fn declined(&self) -> Result<bool, Error> {
        Ok(matches!(self.decision()?, Decision::Declined))
    }

    /// The portal spends a token on one attempt. A later start can rely
    /// only on a fresh token the portal returned and we actually kept.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn take_token(&self) -> Result<Option<String>, Error> {
        match self.decision()? {
            Decision::Declined => Err(Error::CaptureDenied(
                "screen sharing was declined on this computer",
            )),
            Decision::Restore(token) => {
                self.forget()?;
                Ok(Some(token))
            }
            Decision::Ask if self.restore_only => Err(Error::CaptureRejected(
                "the previous screen sharing grant is unavailable",
            )),
            Decision::Ask => Ok(None),
        }
    }

    /// Retire the restore token after a local revocation. A remembered
    /// screen without its token cannot reopen a portal session.
    pub(crate) fn forget(&self) -> Result<(), Error> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(Error::InvalidSetting(
                "the previous screen sharing grant could not be retired",
            )),
        }
    }

    /// The token from the last start, if any. Absence of a token alone
    /// does not authorize another dialog.
    pub fn token(&self) -> Option<String> {
        match self.decision() {
            Ok(Decision::Restore(token)) => Some(token),
            _ => None,
        }
    }

    /// Keeps the token the portal answered a start with, replacing the last
    /// whole: readers see the old token or the new one, never part of one.
    pub fn keep(&self, token: &str) -> Result<(), Error> {
        if token.trim().is_empty() || token.contains(['\n', '\r']) {
            return Err(Error::InvalidSetting(
                "the portal's restore token is malformed",
            ));
        }
        if self.declined()? {
            return Err(Error::CaptureDenied(
                "screen sharing was declined on this computer",
            ));
        }
        replace_private(&self.path, token)
    }

    /// The screen this grant shared when last opened, if kept.
    pub fn screen(&self) -> Option<GrantedScreen> {
        let text = std::fs::read_to_string(self.screen_path()).ok()?;
        let mut fields = text.split_whitespace();
        let mut next = || fields.next()?.parse::<u16>().ok();
        let (width, height, cursor, control) = (next()?, next()?, next()?, next()?);
        (width > 0 && height > 0 && cursor <= 1 && control <= 1).then_some(GrantedScreen {
            width,
            height,
            separate_cursor: cursor == 1,
            control: control == 1,
        })
    }

    /// Keeps what the grant shares, beside its token.
    pub fn keep_screen(&self, screen: GrantedScreen) -> Result<(), Error> {
        replace_private(
            &self.screen_path(),
            &format!(
                "{} {} {} {}",
                screen.width,
                screen.height,
                u8::from(screen.separate_cursor),
                u8::from(screen.control)
            ),
        )
    }

    fn screen_path(&self) -> PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_os_string();
        name.push(".screen");
        self.path.with_file_name(name)
    }
}

/// Replaces `path` whole with `contents`, readable by this user only:
/// readers see the old contents or the new, never part of either.
fn replace_private(path: &Path, contents: &str) -> Result<(), Error> {
    let failed = |_| Error::InvalidSetting("the screen sharing grant could not be kept");
    let directory = path.parent().unwrap_or(Path::new("."));
    let temporary = directory.join(format!(
        ".{}.{}",
        path.file_name()
            .map_or("screen-grant".into(), |name| name.to_string_lossy()),
        std::process::id()
    ));
    let mut file = private_file(&temporary).map_err(failed)?;
    let written = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        skywalk::ignored!(
            skywalk::trace::CAPTURE,
            "a temporary grant file left behind is replaced next time",
            std::fs::remove_file(&temporary)
        );
    }
    written.map_err(failed)
}

/// A new file that only this user can read or write.
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

impl fmt::Debug for ScreenGrant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScreenGrant")
            .field("path", &self.path)
            .finish()
    }
}
