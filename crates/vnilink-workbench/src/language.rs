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

pub(crate) use catalog::L10nLanguage as Messages;

impl Global for Messages {}

/// Selects the display language once, before the menus and first window are built.
pub fn init(cx: &mut App) {
    let preferred = sys_locale::get_locales().collect::<Vec<_>>().join(",");
    cx.set_global(catalog::L10n::langneg(&preferred).load());
}

pub(crate) fn messages(cx: &App) -> &Messages {
    cx.global::<Messages>()
}

#[cfg(test)]
pub(crate) fn english(cx: &mut App) {
    cx.set_global(catalog::L10n::En.load());
}

#[cfg(test)]
pub(crate) fn polish_fixture() -> Messages {
    // This fixture exercises pairing. Other features can add English messages independently.
    Messages::new("pl", include_str!("../tests/fixtures/pairing-pl.ftl"))
        .expect("the Polish pairing catalog is valid Fluent")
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
            polish.pair_enter_help("004281.vnl"),
            "\u{2068}004281.vnl\u{2069} — poproś autora zaproszenia o sześć cyfr z ekranu."
        );
    }
}
