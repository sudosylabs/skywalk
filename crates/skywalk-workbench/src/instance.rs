// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! One running Skywalk per person on Windows and Linux, where it stays running without a
//! window: opening it again asks the running one to show itself, passing on the invitation
//! named, and ends. macOS does this itself.

use std::{
    io::{self, BufRead as _, BufReader, Write as _},
    thread,
};

use futures::channel::mpsc::UnboundedSender;
use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};

/// Whether another Skywalk is already running; if it is, it has been handed `invitation`.
/// Otherwise this one listens from now on, sending what later launches pass on to `opened`:
/// the invitation each names, or nothing to only show the window.
pub fn hand_over(invitation: Option<&str>, opened: UnboundedSender<Vec<String>>) -> bool {
    name().is_some_and(|name| hand_over_to(name, invitation, opened))
}

fn hand_over_to(
    name: Name<'static>,
    invitation: Option<&str>,
    opened: UnboundedSender<Vec<String>>,
) -> bool {
    if let Ok(mut running) = Stream::connect(name.clone()) {
        // A relative path means something else in the other process's folder.
        let invitation = invitation.map(|path| {
            std::path::absolute(path)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|_| path.to_owned())
        });
        return writeln!(running, "{}", invitation.unwrap_or_default()).is_ok();
    }
    if let Err(error) = listen(name, opened) {
        tracing::warn!(target: "skywalk::workbench", %error, "later launches cannot be handed over");
    }
    false
}

fn listen(name: Name<'static>, opened: UnboundedSender<Vec<String>>) -> io::Result<()> {
    // A socket left by a Skywalk that ended abruptly is replaced.
    let listener = ListenerOptions::new()
        .name(name)
        .try_overwrite(true)
        .create_sync()?;
    thread::Builder::new()
        .name("skywalk-instance".into())
        .spawn(move || {
            for stream in listener.incoming().filter_map(Result::ok) {
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok() {
                    let line = line.trim_end_matches(['\r', '\n']);
                    let urls = (!line.is_empty()).then(|| line.to_owned());
                    if opened.unbounded_send(urls.into_iter().collect()).is_err() {
                        break;
                    }
                }
            }
        })?;
    Ok(())
}

/// A named pipe, which only this person can write to.
#[cfg(windows)]
fn name() -> Option<Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;

    let person = std::env::var("USERNAME").ok()?;
    format!("{}.{person}", env!("SKYWALK_APP_ID"))
        .to_ns_name::<GenericNamespaced>()
        .ok()
}

/// A socket in the session's own folder; without one there is no private place for it.
#[cfg(not(windows))]
fn name() -> Option<Name<'static>> {
    use interprocess::local_socket::GenericFilePath;

    dirs::runtime_dir()?
        .join(concat!(env!("SKYWALK_APP_ID"), ".sock"))
        .to_fs_name::<GenericFilePath>()
        .ok()
}

#[cfg(all(test, not(windows)))]
mod tests {
    use futures::{StreamExt as _, channel::mpsc, executor::block_on};
    use interprocess::local_socket::GenericFilePath;

    use super::*;

    #[test]
    fn a_second_launch_hands_over_to_the_first_and_says_so() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let name = folder
            .path()
            .join("instance.sock")
            .to_fs_name::<GenericFilePath>()
            .expect("a socket name");
        let (send, mut opened) = mpsc::unbounded();
        assert!(!hand_over_to(name.clone(), None, send.clone()));
        assert!(hand_over_to(name.clone(), None, send.clone()));
        assert_eq!(block_on(opened.next()), Some(Vec::new()));
        assert!(hand_over_to(name, Some("/tmp/a.skywalk"), send));
        assert_eq!(
            block_on(opened.next()),
            Some(vec!["/tmp/a.skywalk".to_owned()])
        );
    }
}
