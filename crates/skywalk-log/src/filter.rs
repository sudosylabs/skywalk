// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Which events the log takes: one directive string, from the environment,
//! the application's setting or the default, and the recorder's filter that
//! follows from it.

use tracing::{level_filters::LevelFilter, Subscriber};
use tracing_subscriber::{
    filter::{filter_fn, FilterExt},
    layer::Filter,
    registry::LookupSpan,
    EnvFilter,
};

/// VniLink's information and libraries' warnings.
pub const DEFAULT_FILTER: &str = "warn,skywalk=info";

/// The longest filter accepted.
pub const MAX_FILTER_BYTES: usize = 1024;

/// The engine's span (`skywalk::trace::ENGINE`).
const ENGINE: &str = "skywalk::engine";

/// What the flight recorder keeps whatever the filter, unless it is `off`.
const RECORDED: &str = "skywalk=debug";

/// Where the filter in force came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterSource {
    Environment,
    Setting,
    Default,
}

impl FilterSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::Setting => "setting",
            Self::Default => "default",
        }
    }
}

/// The filter in force.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterState {
    pub directives: String,
    pub source: FilterSource,
}

/// A filter that is too long or that `tracing` cannot read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidFilter;

impl std::fmt::Display for InvalidFilter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The log filter is not valid")
    }
}

impl std::error::Error for InvalidFilter {}

pub(crate) struct Filters {
    environment: Option<String>,
    rejected_environment: bool,
    setting: Option<String>,
    application: Option<LevelFilter>,
}

fn parse(directives: &str) -> Result<EnvFilter, InvalidFilter> {
    if directives.len() > MAX_FILTER_BYTES {
        return Err(InvalidFilter);
    }
    EnvFilter::try_new(directives).map_err(|_| InvalidFilter)
}

fn given(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

impl Filters {
    /// The environment's filter when it is set and valid.
    pub(crate) fn from_environment(value: Option<&str>) -> Self {
        let value = given(value);
        let environment = value.filter(|value| parse(value).is_ok());
        Self {
            environment: environment.map(str::to_owned),
            rejected_environment: value.is_some() && environment.is_none(),
            setting: None,
            application: None,
        }
    }

    pub(crate) fn rejected_environment(&self) -> bool {
        self.rejected_environment
    }

    pub(crate) fn set(
        &mut self,
        setting: Option<&str>,
        application: Option<LevelFilter>,
    ) -> Result<(), InvalidFilter> {
        let setting = given(setting);
        if let Some(setting) = setting {
            parse(setting)?;
        }
        self.setting = setting.map(str::to_owned);
        self.application = application;
        Ok(())
    }

    pub(crate) fn state(&self) -> FilterState {
        let (directives, source) = match (&self.environment, &self.setting) {
            (Some(environment), _) => (environment.clone(), FilterSource::Environment),
            (None, Some(setting)) => (setting.clone(), FilterSource::Setting),
            (None, None) => (DEFAULT_FILTER.to_owned(), FilterSource::Default),
        };
        FilterState { directives, source }
    }

    /// The log file's and standard error's filter. Unless it is `off`, it
    /// always lets the engine's span through, so every line says which
    /// engine recorded it whichever areas the filter chooses.
    fn engine_output(&self) -> EnvFilter {
        let directives = self.state().directives;
        if directives.eq_ignore_ascii_case("off") {
            return EnvFilter::new("off");
        }
        EnvFilter::new(format!("{directives},{ENGINE}=error"))
    }

    pub(crate) fn output<S>(&self) -> impl Filter<S>
    where
        S: Subscriber + for<'a> LookupSpan<'a>,
    {
        self.with_application(self.engine_output())
    }

    /// The recorder also keeps engine debug events while engine logging is on.
    pub(crate) fn recorded<S>(&self) -> impl Filter<S>
    where
        S: Subscriber + for<'a> LookupSpan<'a>,
    {
        let extra = if self.state().directives.eq_ignore_ascii_case("off") {
            EnvFilter::new("off")
        } else {
            EnvFilter::new(RECORDED)
        };
        self.with_application(extra.or(self.engine_output()))
    }

    /// The desktop chooses its verbosity independently. A process-wide environment
    /// filter or a standalone engine keeps the original target-by-target behavior.
    fn with_application<S>(&self, engine: impl Filter<S>) -> impl Filter<S> {
        let level = self.application.filter(|_| self.environment.is_none());
        engine
            .and(filter_fn(move |meta| {
                level.is_none() || !workbench(meta.target())
            }))
            .or(filter_fn(move |meta| {
                level.is_some_and(|level| workbench(meta.target()) && *meta.level() <= level)
            }))
    }
}

/// Explicit workbench targets and Rust's default target for a workbench module.
fn workbench(target: &str) -> bool {
    let root = target
        .strip_prefix("skywalk::workbench")
        .or_else(|| target.strip_prefix("skywalk_workbench"));
    root.is_some_and(|suffix| suffix.is_empty() || suffix.starts_with("::"))
}
