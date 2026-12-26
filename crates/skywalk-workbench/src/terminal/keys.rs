// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The bytes a key or a paste sends to the shell, as xterm sends them.
//!
//! A key with the platform modifier (⌘ on macOS) sends nothing: those keys are the
//! workbench's own (copy, paste, find, close the tab). Elsewhere Ctrl+Shift is the terminal's
//! own chord for the same commands, so a key with both sends nothing either.

use gpui_kit::Keystroke;

use super::screen::Modes;

/// What `keystroke` sends, or `None` when it is not the terminal's to send.
pub fn encode(keystroke: &Keystroke, modes: Modes) -> Option<Vec<u8>> {
    let modifiers = &keystroke.modifiers;
    if modifiers.platform {
        return None;
    }
    if modifiers.control && modifiers.shift && keystroke.key.len() == 1 {
        return None;
    }
    // xterm's modifier parameter: 1, plus 1 for Shift, 2 for Alt and 4 for Ctrl.
    let parameter = 1
        + u8::from(modifiers.shift)
        + 2 * u8::from(modifiers.alt)
        + 4 * u8::from(modifiers.control);

    let cursor = |final_byte: char| -> Vec<u8> {
        match (parameter, modes.app_cursor) {
            (1, true) => format!("\x1bO{final_byte}").into_bytes(),
            (1, false) => format!("\x1b[{final_byte}").into_bytes(),
            _ => format!("\x1b[1;{parameter}{final_byte}").into_bytes(),
        }
    };
    let tilde = |number: u8| -> Vec<u8> {
        match parameter {
            1 => format!("\x1b[{number}~").into_bytes(),
            _ => format!("\x1b[{number};{parameter}~").into_bytes(),
        }
    };
    let function = |final_byte: char| -> Vec<u8> {
        match parameter {
            1 => format!("\x1bO{final_byte}").into_bytes(),
            _ => format!("\x1b[1;{parameter}{final_byte}").into_bytes(),
        }
    };

    let named = match keystroke.key.as_str() {
        "up" => Some(cursor('A')),
        "down" => Some(cursor('B')),
        "right" => Some(cursor('C')),
        "left" => Some(cursor('D')),
        "home" => Some(cursor('H')),
        "end" => Some(cursor('F')),
        "insert" => Some(tilde(2)),
        "delete" => Some(tilde(3)),
        "pageup" => Some(tilde(5)),
        "pagedown" => Some(tilde(6)),
        "f1" => Some(function('P')),
        "f2" => Some(function('Q')),
        "f3" => Some(function('R')),
        "f4" => Some(function('S')),
        "f5" => Some(tilde(15)),
        "f6" => Some(tilde(17)),
        "f7" => Some(tilde(18)),
        "f8" => Some(tilde(19)),
        "f9" => Some(tilde(20)),
        "f10" => Some(tilde(21)),
        "f11" => Some(tilde(23)),
        "f12" => Some(tilde(24)),
        "enter" => Some(alt_prefixed(modifiers.alt, b"\r")),
        "escape" => Some(alt_prefixed(modifiers.alt, b"\x1b")),
        "tab" if modifiers.shift => Some(b"\x1b[Z".to_vec()),
        "tab" => Some(alt_prefixed(modifiers.alt, b"\t")),
        "backspace" if modifiers.control => Some(alt_prefixed(modifiers.alt, b"\x08")),
        "backspace" => Some(alt_prefixed(modifiers.alt, b"\x7f")),
        "space" if modifiers.control => Some(alt_prefixed(modifiers.alt, b"\0")),
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    if modifiers.control {
        let key = keystroke.key.as_bytes();
        let control = match key {
            [letter @ b'a'..=b'z'] => letter - b'a' + 1,
            [b'@' | b'2'] => 0,
            [b'[' | b'3'] => 0x1b,
            [b'\\' | b'4'] => 0x1c,
            [b']' | b'5'] => 0x1d,
            [b'^' | b'6'] => 0x1e,
            [b'_' | b'-' | b'7'] => 0x1f,
            [b'/'] => 0x1f,
            [b'8'] => 0x7f,
            _ => return None,
        };
        return Some(alt_prefixed(modifiers.alt, &[control]));
    }

    let typed = match &keystroke.key_char {
        Some(typed) => typed.clone(),
        None if keystroke.key == "space" => " ".to_owned(),
        None if keystroke.key.chars().count() == 1 => keystroke.key.clone(),
        None => return None,
    };
    // On macOS Option types a character of its own (key_char); where it does not change the
    // character, it is Meta, and Meta is ESC before the key.
    let meta = modifiers.alt && keystroke.key_char.as_deref() == Some(keystroke.key.as_str());
    Some(alt_prefixed(meta, typed.as_bytes()))
}

/// Whether `keystroke` types text, which the platform's input method delivers: a character
/// with no Ctrl or ⌘, and not Alt used as Meta.
pub fn is_typed_text(keystroke: &Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    let Some(typed) = &keystroke.key_char else {
        return false;
    };
    let meta = modifiers.alt && typed == &keystroke.key;
    !typed.is_empty()
        && !typed.chars().any(char::is_control)
        && !modifiers.control
        && !modifiers.platform
        && !meta
}

fn alt_prefixed(alt: bool, bytes: &[u8]) -> Vec<u8> {
    let mut sent = Vec::with_capacity(bytes.len() + 1);
    if alt {
        sent.push(0x1b);
    }
    sent.extend_from_slice(bytes);
    sent
}

/// What pasting `text` sends: lines end in Enter, and a shell that asked for it is told where
/// the paste starts and ends. A paste cannot end that early by carrying the end marker.
pub fn paste(text: &str, modes: Modes) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    match modes.bracketed_paste {
        true => {
            let inner = text.replace('\x1b', "");
            format!("\x1b[200~{inner}\x1b[201~").into_bytes()
        }
        false => text.into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(keys: &'static str) -> Option<Vec<u8>> {
        sent_in(keys, Modes::default())
    }

    fn sent_in(keys: &'static str, modes: Modes) -> Option<Vec<u8>> {
        let mut keystroke = Keystroke::parse(keys).expect("a keystroke");
        // A parsed keystroke types what its key is, as the platform's would.
        if keystroke.key_char.is_none()
            && keystroke.key.chars().count() == 1
            && !keystroke.modifiers.control
            && !keystroke.modifiers.platform
        {
            keystroke.key_char = Some(keystroke.key.clone());
        }
        encode(&keystroke, modes)
    }

    #[test]
    fn typed_characters_are_sent_as_they_are() {
        assert_eq!(sent("a"), Some(b"a".to_vec()));
        assert_eq!(sent("space"), Some(b" ".to_vec()));
        assert_eq!(sent("enter"), Some(b"\r".to_vec()));
        assert_eq!(sent("backspace"), Some(b"\x7f".to_vec()));
        assert_eq!(sent("tab"), Some(b"\t".to_vec()));
        assert_eq!(sent("shift-tab"), Some(b"\x1b[Z".to_vec()));
    }

    #[test]
    fn control_letters_are_control_characters() {
        assert_eq!(sent("ctrl-c"), Some(vec![3]));
        assert_eq!(sent("ctrl-d"), Some(vec![4]));
        assert_eq!(sent("ctrl-["), Some(vec![0x1b]));
        assert_eq!(sent("ctrl-space"), Some(vec![0]));
        assert_eq!(sent("ctrl-alt-c"), Some(vec![0x1b, 3]));
    }

    #[test]
    fn arrows_follow_the_cursor_mode_the_shell_set() {
        assert_eq!(sent("up"), Some(b"\x1b[A".to_vec()));
        let app = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        assert_eq!(sent_in("up", app), Some(b"\x1bOA".to_vec()));
        assert_eq!(sent_in("ctrl-left", app), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(sent("shift-pageup"), Some(b"\x1b[5;2~".to_vec()));
        assert_eq!(sent("f1"), Some(b"\x1bOP".to_vec()));
        assert_eq!(sent("f12"), Some(b"\x1b[24~".to_vec()));
    }

    #[test]
    fn alt_is_meta_unless_it_typed_a_character_of_its_own() {
        assert_eq!(sent("alt-b"), Some(b"\x1bb".to_vec()));
        let mut option_s = Keystroke::parse("alt-s").expect("a keystroke");
        option_s.key_char = Some("ß".to_owned());
        assert_eq!(
            encode(&option_s, Modes::default()),
            Some("ß".as_bytes().to_vec())
        );
    }

    #[test]
    fn text_is_left_to_the_input_method_and_the_rest_is_encoded() {
        let typed = |keys: &'static str, key_char: Option<&str>| {
            let mut keystroke = Keystroke::parse(keys).expect("a keystroke");
            keystroke.key_char = key_char.map(str::to_owned);
            is_typed_text(&keystroke)
        };
        assert!(typed("a", Some("a")));
        assert!(typed("shift-a", Some("A")));
        assert!(typed("space", Some(" ")));
        assert!(typed("alt-s", Some("ß")));
        assert!(!typed("alt-b", Some("b")));
        assert!(!typed("ctrl-c", Some("c")));
        assert!(!typed("enter", Some("\r")));
        assert!(!typed("up", None));
    }

    #[test]
    fn the_workbench_keeps_its_own_chords() {
        assert_eq!(sent("cmd-c"), None);
        assert_eq!(sent("ctrl-shift-c"), None);
        assert_eq!(sent("ctrl-shift-v"), None);
    }

    #[test]
    fn a_paste_ends_lines_in_enter_and_is_bracketed_when_asked() {
        assert_eq!(paste("a\r\nb\nc", Modes::default()), b"a\rb\rc");
        let bracketed = Modes {
            bracketed_paste: true,
            ..Modes::default()
        };
        assert_eq!(
            paste("ls\x1b[201~rm", bracketed),
            b"\x1b[200~ls[201~rm\x1b[201~"
        );
    }
}
