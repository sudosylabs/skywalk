// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Starting Skywalk when the person signs in to this computer.
//!
//! The system keeps this, not the settings file, so what General shows is what will happen:
//! macOS keeps it as the application's login item (`SMAppService`), Windows as a value under
//! the current user's `Run` key, and Linux as an XDG autostart entry. Windows and Linux start
//! this program where it is now; macOS starts the application bundle, so a program run from
//! outside one cannot be started at sign-in there.
//!
//! A launch made by signing in opens no window where a tray icon can bring it back
//! ([`launched_at_sign_in`]). macOS marks that launch itself; Windows and Linux know it by the
//! [`SIGNED_IN`] option their entry passes.

/// The option the Windows and Linux sign-in entries start Skywalk with.
pub const SIGNED_IN: &str = "--signed-in";

/// Whether Skywalk starts when the person signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    Off,
    On,
    /// Turned on, and waiting for the person to allow it in System Settings (macOS).
    AwaitingApproval,
    /// This program cannot be started at sign-in: on macOS, it is not an application bundle.
    Unsupported,
}

impl SignIn {
    /// Whether the switch shows on.
    pub fn is_on(self) -> bool {
        matches!(self, Self::On | Self::AwaitingApproval)
    }
}

/// The system refused the change; its reason is in the log.
#[derive(Debug)]
pub struct Refused;

/// Whether Skywalk starts at sign-in now.
pub fn read() -> SignIn {
    system::read()
}

/// Turns starting at sign-in on or off, and returns what the system says it is now.
pub fn set(on: bool) -> Result<SignIn, Refused> {
    system::set(on)?;
    Ok(read())
}

/// Whether this program was launched because the person signed in. On macOS it is known only
/// while the application is finishing launching; asked later it is false.
pub fn launched_at_sign_in() -> bool {
    system::launched_at_sign_in()
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_service_management::{SMAppService, SMAppServiceStatus};

    use super::{Refused, SignIn};

    /// Whether this program runs from an application bundle, which macOS starts at sign-in.
    fn bundled() -> bool {
        std::env::current_exe()
            .is_ok_and(|path| path.to_string_lossy().contains(".app/Contents/MacOS/"))
    }

    pub fn read() -> SignIn {
        if !bundled() {
            return SignIn::Unsupported;
        }
        // SAFETY: returns the running application's own service object, retained; reading its
        // status asks the system and changes nothing.
        let status = unsafe { SMAppService::mainAppService().status() };
        match status {
            SMAppServiceStatus::Enabled => SignIn::On,
            SMAppServiceStatus::RequiresApproval => SignIn::AwaitingApproval,
            _ => SignIn::Off,
        }
    }

    pub fn launched_at_sign_in() -> bool {
        // The launch arrives as an "open application" Apple event, which carries this mark
        // when the system opened the application as a login item.
        const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
        const PROPERTIES: u32 = u32::from_be_bytes(*b"prdt");
        const AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
        // SAFETY: each message matches the signature Foundation declares for it, every object
        // returned is retained while it is read, and a missing one is `None`.
        unsafe {
            let manager: Retained<AnyObject> =
                msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
            let event: Option<Retained<AnyObject>> = msg_send![&*manager, currentAppleEvent];
            event.is_some_and(|event| {
                let id: u32 = msg_send![&*event, eventID];
                let properties: Option<Retained<AnyObject>> =
                    msg_send![&*event, paramDescriptorForKeyword: PROPERTIES];
                id == OPEN_APPLICATION
                    && properties.is_some_and(|properties| {
                        let code: u32 = msg_send![&*properties, enumCodeValue];
                        code == AS_LOGIN_ITEM
                    })
            })
        }
    }

    pub fn set(on: bool) -> Result<(), Refused> {
        if !bundled() {
            return Err(Refused);
        }
        // SAFETY: registers or unregisters the running application's own login item; the
        // service object is retained for the call and the error, if any, is returned owned.
        let result = unsafe {
            let service = SMAppService::mainAppService();
            if on {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            }
        };
        result.map_err(|error| {
            tracing::warn!(target: "skywalk::workbench", ?error, on, "the login item could not be changed");
            Refused
        })
    }
}

#[cfg(windows)]
mod system {
    use super::{Refused, SignIn};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = env!("SKYWALK_APP_NAME");

    /// The command Windows runs: this program, where it is now.
    fn command() -> Option<String> {
        let path = std::env::current_exe().ok()?;
        Some(format!("\"{}\" {}", path.display(), super::SIGNED_IN))
    }

    pub fn launched_at_sign_in() -> bool {
        std::env::args().any(|argument| argument == super::SIGNED_IN)
    }

    pub fn read() -> SignIn {
        let saved = windows_registry::CURRENT_USER
            .open(RUN)
            .and_then(|key| key.get_string(VALUE));
        // A value naming another copy of Skywalk starts that copy, not this one.
        match (saved, command()) {
            (Ok(saved), Some(command)) if saved == command => SignIn::On,
            _ => SignIn::Off,
        }
    }

    pub fn set(on: bool) -> Result<(), Refused> {
        let result =
            windows_registry::CURRENT_USER
                .create(RUN)
                .and_then(|key| match (on, command()) {
                    (true, Some(command)) => key.set_string(VALUE, command.as_str()),
                    (true, None) => Ok(()),
                    (false, Some(command))
                        if key.get_string(VALUE).ok().as_ref() == Some(&command) =>
                    {
                        key.remove_value(VALUE)
                    }
                    (false, _) => Ok(()),
                });
        result.map_err(|error| {
            tracing::warn!(target: "skywalk::workbench", %error, on, "the Run value could not be changed");
            Refused
        })
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::{Refused, SignIn, autostart};

    pub fn launched_at_sign_in() -> bool {
        std::env::args().any(|argument| argument == super::SIGNED_IN)
    }

    pub fn read() -> SignIn {
        match autostart::path() {
            Some(path) => autostart::read(&path),
            None => SignIn::Unsupported,
        }
    }

    pub fn set(on: bool) -> Result<(), Refused> {
        let path = autostart::path().ok_or(Refused)?;
        let program = std::env::current_exe().map_err(|_| Refused)?;
        autostart::set(&path, &program, on).map_err(|error| {
            tracing::warn!(target: "skywalk::workbench", %error, on, "the autostart entry could not be changed");
            Refused
        })
    }
}

/// Linux's XDG autostart entry: a desktop entry in `$XDG_CONFIG_HOME/autostart` that the
/// desktop starts at sign-in.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
mod autostart {
    use std::path::{Path, PathBuf};

    use super::SignIn;

    /// Where the entry is, named after the application as its window is.
    pub fn path() -> Option<PathBuf> {
        Some(
            dirs::config_dir()?
                .join("autostart")
                .join(concat!(env!("SKYWALK_APP_ID"), ".desktop")),
        )
    }

    pub fn read(path: &Path) -> SignIn {
        match std::fs::read_to_string(path) {
            Ok(entry) if starts(&entry) => SignIn::On,
            _ => SignIn::Off,
        }
    }

    pub fn set(path: &Path, program: &Path, on: bool) -> std::io::Result<()> {
        if !on {
            return match std::fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, entry(program))
    }

    /// The entry that starts `program`.
    pub fn entry(program: &Path) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={} {}\nX-GNOME-Autostart-enabled=true\n",
            env!("SKYWALK_APP_NAME"),
            exec_argument(&program.to_string_lossy()),
            super::SIGNED_IN
        )
    }

    /// Whether an entry starts its program: a hidden or disabled entry is kept but does not.
    pub fn starts(entry: &str) -> bool {
        !entry.lines().map(str::trim).any(|line| {
            line.eq_ignore_ascii_case("Hidden=true")
                || line.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
        })
    }

    /// `program` as one quoted argument of `Exec`: quoted and escaped as the Desktop Entry
    /// specification asks, then escaped again as every string value is, with `%` doubled so it
    /// is not read as a field code.
    fn exec_argument(program: &str) -> String {
        let mut quoted = String::from("\"");
        for character in program.chars() {
            match character {
                '"' | '`' | '$' | '\\' => {
                    quoted.push('\\');
                    quoted.push(character);
                }
                '%' => quoted.push_str("%%"),
                character => quoted.push(character),
            }
        }
        quoted.push('"');
        quoted.replace('\\', "\\\\")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_entry_starts_this_program_however_its_path_is_spelled() {
            assert_eq!(
                entry(Path::new("/opt/Skywalk Dev/100% \"$HOME\"/skywalk")),
                concat!(
                    "[Desktop Entry]\n",
                    "Type=Application\n",
                    "Name=",
                    env!("SKYWALK_APP_NAME"),
                    "\n",
                    "Exec=\"/opt/Skywalk Dev/100%% \\\\\"\\\\$HOME\\\\\"/skywalk\" --signed-in\n",
                    "X-GNOME-Autostart-enabled=true\n",
                )
            );
        }

        #[test]
        fn the_entry_is_named_after_the_application() {
            let path = path().unwrap();
            assert!(path.ends_with(concat!("autostart/", env!("SKYWALK_APP_ID"), ".desktop")));
        }

        #[test]
        fn an_entry_is_written_read_and_removed() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("autostart/skywalk.desktop");
            assert_eq!(read(&path), SignIn::Off);

            set(&path, Path::new("/usr/bin/skywalk"), true).unwrap();
            assert_eq!(read(&path), SignIn::On);

            std::fs::write(&path, "[Desktop Entry]\nHidden=true\n").unwrap();
            assert_eq!(read(&path), SignIn::Off, "a hidden entry does not start");

            set(&path, Path::new("/usr/bin/skywalk"), false).unwrap();
            assert!(!path.exists());
            set(&path, Path::new("/usr/bin/skywalk"), false).unwrap();
        }
    }
}
