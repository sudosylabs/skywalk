// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Which key of the keyboard an event is, as a USB HID usage the other computer understands.
//!
//! On macOS the platform says which physical key it was ([`skywalk_app::pressed_key_usage`]).
//! Elsewhere GPUI names only the key's character, so a name is looked up as the key that
//! types it on a US layout. Modifiers arrive as a state, not as keys, and [`HeldModifiers`]
//! turns each change of that state into the keys that went down or up.

use gpui_kit::Modifiers;
use skywalk_app::domain::usage;

/// The usage of the key GPUI calls `key`, on a US layout.
pub fn usage_for_key_name(key: &str) -> Option<u16> {
    let letter = |c: char| usage::A + (c as u16 - 'a' as u16);
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let found = match c {
            'a'..='z' => letter(c),
            'A'..='Z' => letter(c.to_ascii_lowercase()),
            '1'..='9' => usage::DIGIT_1 + (c as u16 - '1' as u16),
            '0' => usage::DIGIT_0,
            '-' | '_' => usage::MINUS,
            '=' | '+' => usage::EQUAL,
            '[' | '{' => usage::LEFT_BRACKET,
            ']' | '}' => usage::RIGHT_BRACKET,
            '\\' | '|' => usage::BACKSLASH,
            ';' | ':' => usage::SEMICOLON,
            '\'' | '"' => usage::APOSTROPHE,
            '`' | '~' => usage::GRAVE,
            ',' | '<' => usage::COMMA,
            '.' | '>' => usage::PERIOD,
            '/' | '?' => usage::SLASH,
            ' ' => usage::SPACE,
            _ => return None,
        };
        return Some(found);
    }
    if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=12).contains(&number).then(|| usage::F1 + number - 1);
    }
    Some(match key {
        "enter" => usage::ENTER,
        "escape" => usage::ESCAPE,
        "backspace" => usage::BACKSPACE,
        "tab" => usage::TAB,
        "space" => usage::SPACE,
        "home" => usage::HOME,
        "end" => usage::END,
        "pageup" => usage::PAGE_UP,
        "pagedown" => usage::PAGE_DOWN,
        "delete" => usage::DELETE,
        "left" => usage::LEFT,
        "right" => usage::RIGHT,
        "up" => usage::UP,
        "down" => usage::DOWN,
        _ => return None,
    })
}

/// The modifier keys held down here, as the other computer was told.
#[derive(Debug, Default)]
pub struct HeldModifiers {
    held: Vec<u16>,
}

/// A key the other computer is told went down (`true`) or up.
pub type KeyChange = (u16, bool);

impl HeldModifiers {
    /// The keys that went down or up when the modifiers became `now`. `key` is the modifier
    /// key the platform said changed, when it says; without it each modifier that appeared
    /// is taken as its left key.
    pub fn change(&mut self, key: Option<u16>, now: Modifiers) -> Vec<KeyChange> {
        let mut changes = Vec::new();
        if let Some(key) = key.filter(|key| kind(*key).is_some()) {
            if let Some(index) = self.held.iter().position(|held| *held == key) {
                self.held.remove(index);
                changes.push((key, false));
            } else if kind(key).is_some_and(|kind| kind.held(now)) {
                self.held.push(key);
                changes.push((key, true));
            }
        }
        let mut index = 0;
        while index < self.held.len() {
            let key = self.held[index];
            if kind(key).is_some_and(|kind| !kind.held(now)) {
                self.held.remove(index);
                changes.push((key, false));
            } else {
                index += 1;
            }
        }
        for kind in Kind::ALL {
            let shown = self.held.iter().any(|held| kind.keys().contains(held));
            if kind.held(now) && !shown {
                let key = kind.keys()[0];
                self.held.push(key);
                changes.push((key, true));
            }
        }
        changes
    }

    /// Lets go of every modifier, as when the picture loses the keyboard.
    pub fn release(&mut self) -> Vec<KeyChange> {
        self.held.drain(..).map(|key| (key, false)).collect()
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Control,
    Shift,
    Alt,
    Platform,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Control, Self::Shift, Self::Alt, Self::Platform];

    /// Its left key first.
    fn keys(self) -> [u16; 2] {
        match self {
            Self::Control => [usage::LEFT_CONTROL, usage::RIGHT_CONTROL],
            Self::Shift => [usage::LEFT_SHIFT, usage::RIGHT_SHIFT],
            Self::Alt => [usage::LEFT_ALT, usage::RIGHT_ALT],
            Self::Platform => [usage::LEFT_META, usage::RIGHT_META],
        }
    }

    fn held(self, modifiers: Modifiers) -> bool {
        match self {
            Self::Control => modifiers.control,
            Self::Shift => modifiers.shift,
            Self::Alt => modifiers.alt,
            Self::Platform => modifiers.platform,
        }
    }
}

fn kind(key: u16) -> Option<Kind> {
    Kind::ALL
        .into_iter()
        .find(|kind| kind.keys().contains(&key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_are_the_keys_that_type_them_on_a_us_layout() {
        let names = [
            "a", "Z", "1", "0", "?", "enter", "f12", "f13", "pagedown", "é",
        ];
        assert_eq!(
            names.map(usage_for_key_name),
            [
                Some(usage::A),
                Some(usage::Z),
                Some(usage::DIGIT_1),
                Some(usage::DIGIT_0),
                Some(usage::SLASH),
                Some(usage::ENTER),
                Some(usage::F12),
                None,
                Some(usage::PAGE_DOWN),
                None,
            ]
        );
    }

    #[test]
    fn modifiers_go_down_and_up_as_the_keys_the_platform_names_or_as_left_keys() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let shift_command = Modifiers {
            platform: true,
            ..shift
        };
        let mut held = HeldModifiers::default();
        let story = [
            held.change(Some(usage::RIGHT_SHIFT), shift),
            held.change(None, shift_command),
            held.change(
                Some(usage::RIGHT_SHIFT),
                Modifiers {
                    platform: true,
                    ..Modifiers::default()
                },
            ),
            held.release(),
        ];
        assert_eq!(
            story,
            [
                vec![(usage::RIGHT_SHIFT, true)],
                vec![(usage::LEFT_META, true)],
                vec![(usage::RIGHT_SHIFT, false)],
                vec![(usage::LEFT_META, false)],
            ]
        );
    }
}
