// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Workbench messages from the bundled catalog that best matches the system languages.
//! Each language has a directory under `locales/`, with one Fluent file per feature.
//! The English catalog defines the message names and arguments checked at build time.

use gpui_kit::{App, Global};

// fluent-typed generates an explicit Default implementation for the fallback language.
#[allow(clippy::derivable_impls)]
mod catalog {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

pub use catalog::L10nLanguage as Messages;

/// A catalog entry used by a static page or settings definition.
pub type Label = fn(&Messages) -> String;

impl Global for Messages {}

/// Selects the display language once, before the menus and first window are built.
pub fn system_language() -> Messages {
    let preferred = sys_locale::get_locales().collect::<Vec<_>>().join(",");
    catalog::L10n::langneg(&preferred).load()
}

pub fn messages(cx: &App) -> &Messages {
    cx.global::<Messages>()
}

#[cfg(test)]
pub(crate) fn english(cx: &mut App) {
    cx.set_global(english_catalog());
}

#[cfg(test)]
pub(crate) fn english_catalog() -> Messages {
    catalog::L10n::En.load()
}

#[cfg(test)]
pub(crate) fn polish_fixture() -> Messages {
    // Exercise a translated feature alongside the rest of the English workbench.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut catalog = String::new();
    for file in std::fs::read_dir(root.join("locales/en")).unwrap() {
        let file = file.unwrap();
        let translated = root.join("tests/fixtures/pl").join(file.file_name());
        let path = if translated.exists() {
            translated
        } else {
            file.path()
        };
        catalog.push_str(&std::fs::read_to_string(path).unwrap());
        catalog.push('\n');
    }
    Messages::new_external("pl", catalog)
        .expect("the test language satisfies the workbench catalog")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_english_and_polish_use_their_own_plural_rules() {
        let fallback = catalog::L10n::langneg("zz-ZZ").load();
        assert_eq!(
            fallback.pair_tries(1),
            "1 try left, then the invitation closes"
        );
        assert_eq!(
            fallback.pair_tries(2),
            "\u{2068}2\u{2069} tries left, then the invitation closes"
        );

        let polish = polish_fixture();
        assert_eq!(polish.pair_tries(1), "Pozostała jedna próba");
        assert_eq!(polish.pair_tries(2), "Pozostały \u{2068}2\u{2069} próby");
        assert_eq!(polish.pair_tries(5), "Pozostało \u{2068}5\u{2069} prób");
        assert_eq!(
            polish.pair_enter_help("004281.skywalk"),
            "\u{2068}004281.skywalk\u{2069} — poproś autora zaproszenia o sześć cyfr z ekranu."
        );
    }
}
