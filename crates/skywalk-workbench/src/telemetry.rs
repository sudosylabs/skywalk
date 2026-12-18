// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Distribution policy for optional product metrics. Streaming measurements and local
//! diagnostic reports have their own owners. This release has no approved product events.

use gpui_kit::{App, Global};
use serde::Deserialize;

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Distribution {
    RequiresConsent,
    #[default]
    #[serde(other)]
    Disabled,
}

/// An event can only be added here after its fields and purpose have been reviewed.
pub enum ProductEvent {}

struct ProductMetrics<E>(Option<fn(E)>);

impl Global for ProductMetrics<ProductEvent> {}

impl<E> ProductMetrics<E> {
    fn configure(
        distribution: Distribution,
        consent: bool,
        open: impl FnOnce() -> Option<fn(E)>,
    ) -> Self {
        Self(
            if distribution == Distribution::RequiresConsent && consent {
                open()
            } else {
                None
            },
        )
    }

    fn record(&self, event: impl FnOnce() -> E) {
        if let Some(send) = self.0 {
            send(event());
        }
    }
}

fn distribution(product: &str) -> Distribution {
    #[derive(Deserialize)]
    struct Policy {
        #[serde(default, rename = "productMetrics")]
        product_metrics: Distribution,
    }
    serde_json::from_str::<Policy>(product)
        .map(|policy| policy.product_metrics)
        .unwrap_or_default()
}

/// Installs the product policy once. No shipping UI grants consent or installs a sink.
pub fn init(cx: &mut App) {
    let policy = distribution(include_str!("../../../product.json"));
    cx.set_global(ProductMetrics::<ProductEvent>::configure(
        policy,
        false,
        || None,
    ));
}

/// Builds the typed event only when its collection is authorized and a sink is installed.
pub fn record(cx: &App, event: impl FnOnce() -> ProductEvent) {
    cx.global::<ProductMetrics<ProductEvent>>().record(event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Settings, model::Theme};
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn existing_profiles_start_without_a_metrics_file_or_a_settings_rewrite(
        cx: &mut TestAppContext,
    ) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        let old = r#"{"appearance":{"theme":"dark"},"diagnostics":{"application-log":"warn"}}"#;
        std::fs::write(&path, old).unwrap();
        cx.update(|cx| {
            init(cx);
            cx.set_global(crate::language::system_language());
            let settings = Settings::load(path.clone());
            assert_eq!(settings.get().appearance.theme, Theme::Dark);
            assert!(settings.error().is_none());
            record(cx, || panic!("startup permitted a product event"));
        });
        assert_eq!(std::fs::read_to_string(path).unwrap(), old);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn disabled_or_unrecognized_distribution_never_opens_a_sink_or_builds_an_event() {
        for product in [
            include_str!("../../../product.json"),
            "{}",
            r#"{"productMetrics":"unknown"}"#,
            r#"{"productMetrics":true}"#,
            "invalid",
        ] {
            let metrics = ProductMetrics::<()>::configure(distribution(product), true, || {
                panic!("disabled distribution initialized a collector")
            });
            metrics.record(|| panic!("disabled distribution evaluated an event"));
        }
    }

    #[test]
    fn even_an_opt_in_distribution_requires_consent_and_an_installed_sink() {
        let policy = distribution(r#"{"productMetrics":"requires-consent"}"#);
        let refused = ProductMetrics::<()>::configure(policy, false, || panic!("missing consent"));
        refused.record(|| panic!("event evaluated without consent"));

        let mut requested = false;
        let unavailable = ProductMetrics::<()>::configure(policy, true, || {
            requested = true;
            None
        });
        assert!(
            requested,
            "only an authorized distribution can ask for a collector"
        );
        unavailable.record(|| panic!("event evaluated without a collector"));
    }
}
