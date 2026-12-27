// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Sizes, dates and counts as a file manager writes them: 412 MB, Today 11:40, 3 items.

use jiff::{Timestamp, ZonedDateTime as Zoned, tz::TimeZone};

use super::Entry;
use crate::language::Messages;

const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];

/// A size with three significant digits at most: 4 KB, 38.2 MB, 412 MB, 1.7 GB.
pub fn size(bytes: u64, words: &Messages) -> String {
    if bytes < 1000 {
        return words.files_bytes(bytes as usize);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000. && unit < UNITS.len() - 1 {
        value /= 1000.;
        unit += 1;
    }
    let shown = match value >= 100. {
        true => format!("{}", value.round()),
        false => {
            let tenths = format!("{value:.1}");
            tenths
                .strip_suffix(".0")
                .map_or(tenths.clone(), str::to_owned)
        }
    };
    format!("{shown} {}", UNITS[unit])
}

/// A file's size; a folder has none of its own.
pub fn entry_size(entry: &Entry, words: &Messages) -> String {
    match entry.kind {
        super::EntryKind::Folder => "—".to_owned(),
        _ => size(entry.size, words),
    }
}

/// When an item changed: today's time, a day this year, or a full date. Empty when the
/// system didn't say.
pub fn modified(modified_ms: u64, now: &Zoned, words: &Messages) -> String {
    let Some(when) = i64::try_from(modified_ms)
        .ok()
        .filter(|ms| *ms > 0)
        .and_then(|ms| Timestamp::from_millisecond(ms).ok())
    else {
        return String::new();
    };
    let when = when.to_zoned_datetime(now.time_zone().clone());
    let time = format!("{:02}:{:02}", when.hour(), when.minute());
    if when.date() == now.date() {
        return words.files_today(&time);
    }
    let month = words.files_month(when.month() as usize);
    let day = when.day().to_string();
    match when.year() == now.year() {
        true => words.files_this_year(&day, &month, &time),
        false => words.files_date(&day, &month, when.year().to_string()),
    }
}

/// The time now, where this computer is.
pub fn now() -> Zoned {
    Timestamp::now().to_zoned_datetime(TimeZone::system())
}

/// "1 item", "9 items".
pub fn item_count(count: usize, words: &Messages) -> String {
    words.files_items(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Messages {
        crate::language::english_catalog()
    }

    /// The text without the marks Fluent puts around each value to keep its direction.
    fn plain(text: String) -> String {
        text.replace(['\u{2068}', '\u{2069}'], "")
    }

    #[test]
    fn sizes_keep_three_digits_at_most() {
        let words = words();
        let shown: Vec<String> = [0, 999, 1000, 4_096, 38_240_000, 412_000_000, 1_700_000_000]
            .into_iter()
            .map(|bytes| plain(size(bytes, &words)))
            .collect();
        assert_eq!(
            shown,
            [
                "0 bytes",
                "999 bytes",
                "1 KB",
                "4.1 KB",
                "38.2 MB",
                "412 MB",
                "1.7 GB"
            ]
        );
    }

    #[test]
    fn a_date_says_as_little_as_it_needs() {
        let words = words();
        let utc = TimeZone::UTC;
        let now = "2026-12-10T15:00:00Z"
            .parse::<Timestamp>()
            .expect("a time")
            .to_zoned_datetime(utc);
        let at = |text: &str| {
            let ms = text.parse::<Timestamp>().expect("a time").as_millisecond() as u64;
            plain(modified(ms, &now, &words))
        };
        assert_eq!(at("2026-12-10T11:40:00Z"), "Today 11:40");
        assert_eq!(at("2026-12-04T09:05:00Z"), "4 Dec 09:05");
        assert_eq!(at("2025-11-28T09:05:00Z"), "28 Nov 2025");
        assert_eq!(modified(0, &now, &words), "");
    }
}
