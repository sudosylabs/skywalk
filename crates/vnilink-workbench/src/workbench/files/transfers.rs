// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The transfers with the other computer, under the panes: each one's progress in words and as
//! a bar, the decision one waits on (Skip, Keep Both or Replace), and Resume for one that
//! stopped. The heading says how many need the person; Clear Finished takes the ended ones
//! away.

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative,
};
use vnilink_app::FfiConflictChoice;

use super::FilesTab;
use crate::{
    files::{Job, JobState, Phase, Side, size},
    language::Messages,
    theme::{Theme, inset_ring, space, text},
    ui::{ButtonKind, TextButton},
};

/// How a transfer is doing, short enough for its row.
pub fn status(job: &Job, words: &Messages) -> String {
    let done = size(job.done_bytes, words);
    let total = size(job.transfer_bytes().unwrap_or(job.total_bytes), words);
    let reason = job.error.as_deref();
    match job.state {
        JobState::Preparing => words.files_preparing(),
        JobState::Moving { .. } if reason.is_some() => {
            words.files_trying_again(reason.unwrap_or_default())
        }
        JobState::Moving { started: false } => words.files_waiting_start(),
        JobState::Moving { started: true } => match (job.rate, left(job, words)) {
            (Some(rate), Some(left)) => {
                words.files_amount_rate(&done, &total, size(rate as u64, words), &left)
            }
            _ => words.files_amount(&done, &total),
        },
        JobState::Deciding => words.files_decide(),
        JobState::Stopped => {
            let delivered = job
                .accounting
                .map_or(job.done_bytes, |counts| counts.verified().bytes);
            let amount = size(delivered, words);
            match (delivered > 0, reason) {
                (true, Some(reason)) => words.files_stopped_at_because(&amount, &total, reason),
                (false, Some(reason)) => words.files_stopped_because(reason),
                (true, None) => words.files_stopped_at(&amount, &total),
                (false, None) => words.files_stopped(),
            }
        }
        JobState::Cancelled => words.files_cancelled(),
        JobState::Failed | JobState::Done => outcome(job, words),
    }
}

/// Separate newly copied bytes, verified reuse, and items left behind.
/// For an older journal the file counts survive but the byte split is unknown.
fn outcome(job: &Job, words: &Messages) -> String {
    let mut parts = Vec::new();
    if job.state == JobState::Failed {
        parts.push(
            job.error
                .as_deref()
                .map_or_else(|| words.files_failed(), str::to_owned),
        );
    }
    if let Some(counts) = job.accounting {
        let verified = counts.verified();
        if verified.files > 0 {
            parts.push(words.files_checked(verified.files as usize, size(verified.bytes, words)));
            parts.push(words.files_copied_bytes(size(counts.copied.bytes, words)));
            if counts.reused.files > 0 {
                parts.push(words.files_reused_bytes(size(counts.reused.bytes, words)));
            }
        }
        if counts.skipped.files > 0 {
            parts.push(words.files_skipped_amount(
                counts.skipped.files as usize,
                size(counts.skipped.bytes, words),
            ));
        }
        if counts.failed.files > 0 {
            parts.push(words.files_failed_amount(
                counts.failed.files as usize,
                size(counts.failed.bytes, words),
            ));
        }
    } else {
        if job.state == JobState::Done && job.files_done > 0 {
            parts.push(words.files_earlier_result(job.files_done as usize));
        }
        if job.skipped_files > 0 {
            parts.push(words.files_skipped_count(job.skipped_files as usize));
        }
    }
    if job.skipped_symlinks > 0 {
        parts.push(words.files_skipped_links(job.skipped_symlinks as usize));
    }
    if job.state == JobState::Done && job.files_done == 0 {
        parts.push(if job.skipped_files > 0 || job.skipped_symlinks > 0 {
            words.files_none_copied()
        } else {
            words.files_folders_complete()
        });
    }
    parts.join(" · ")
}

/// A transfer in the few words a row it brings has room for: "45%", "2 of 5 files".
pub fn arrival(job: &Job, words: &Messages) -> String {
    match job.state {
        JobState::Moving { started: true } if job.error.is_none() => match job.files_total {
            0 | 1 => format!("{}%", (job.progress() * 100.).floor()),
            total => words.files_of_files(processed(job), total as usize),
        },
        _ => status(job, words),
    }
}

/// "36 s left", "2 min left"; nothing without a rate.
fn left(job: &Job, words: &Messages) -> Option<String> {
    let rate = job.rate.filter(|rate| *rate > 0.)?;
    let remaining = job
        .transfer_bytes()?
        .checked_sub(job.done_bytes)
        .filter(|left| *left > 0)?;
    let seconds = (remaining as f64 / rate).ceil() as usize;
    Some(match seconds < 60 {
        true => words.files_seconds_left(seconds),
        false => words.files_minutes_left(seconds.div_ceil(60)),
    })
}

fn processed(job: &Job) -> usize {
    job.files_done.saturating_add(job.skipped_files) as usize
}

fn transfer_title(job: &Job, device: &str, words: &Messages) -> String {
    let direction = match (job.state.is_active(), job.to) {
        (true, Side::There) => words.files_copying_to(device),
        (true, Side::Here) => words.files_copying_from(device),
        (false, Side::There) => words.files_transfer_to(device),
        (false, Side::Here) => words.files_transfer_from(device),
    };
    let item = job
        .destination
        .as_ref()
        .and_then(|(_, names)| names.first())
        .or(job.waiting_file.as_ref())
        .or(job.current_file.as_ref());
    let mut title = match item {
        Some(name) => format!("{name} · {direction}"),
        None => direction,
    };
    if job.files_total > 1 && job.state.is_active() {
        let count = words.files_of_files(processed(job), job.files_total as usize);
        title = format!("{title} · {count}");
    }
    title
}

fn retry_label(job: &Job, words: &Messages) -> Option<String> {
    match job.state {
        JobState::Stopped if job.error.is_none() => Some(words.files_resume()),
        JobState::Stopped | JobState::Failed => Some(words.files_try_again()),
        _ => None,
    }
}

impl FilesTab {
    pub(super) fn render_transfers(&self, jobs: &[Job], cx: &mut Context<Self>) -> AnyElement {
        let live = matches!(self.session.read(cx).phase(), Phase::Live);
        let rows: Vec<_> = jobs
            .iter()
            .map(|job| self.transfer(job, live, cx))
            .collect();
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let words = crate::language::messages(cx);
        let deciding = jobs
            .iter()
            .filter(|job| job.state == JobState::Deciding)
            .count();
        let stopped = jobs
            .iter()
            .filter(|job| matches!(job.state, JobState::Stopped | JobState::Failed))
            .count();
        let summary = match (deciding, stopped) {
            (0, 0) => None,
            (0, stopped) => Some(words.files_stopped_count(stopped)),
            (deciding, _) => Some(words.files_decisions(deciding)),
        };
        let finished = jobs.iter().any(|job| job.state.is_finished());
        div()
            .id("transfers")
            .role(gpui_kit::Role::Region)
            .aria_label(SharedString::from(words.files_transfers()))
            .flex()
            .flex_none()
            .flex_col()
            .gap(space::S2H)
            .px(space::S4)
            .py(space::S3)
            .rounded(theme.radius.lg)
            .bg(colors.panel)
            .shadow(vec![inset_ring(colors.line, px(1.))])
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2H)
                    .child(
                        div()
                            .text_size(text::BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(words.files_transfers()),
                    )
                    .when_some(summary, |head, summary| {
                        head.child(
                            div()
                                .text_size(text::SMALL)
                                .text_color(colors.waiting)
                                .child(summary),
                        )
                    })
                    .child(div().flex_1())
                    .when(finished, |head| {
                        head.child(
                            TextButton::new(
                                "clear-finished",
                                words.files_clear_finished(),
                                ButtonKind::Ghost,
                            )
                            .disabled(!live)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.session
                                    .update(cx, |session, cx| session.clear_finished(cx))
                            })),
                        )
                    }),
            )
            .child(
                div()
                    .id("transfer-rows")
                    .flex()
                    .flex_col()
                    .gap(space::S2H)
                    .max_h(px(156.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    fn transfer(&self, job: &Job, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let words = crate::language::messages(cx);
        let title = transfer_title(job, self.device.name.as_ref(), words);
        let summary = status(job, words);
        let label = SharedString::from(format!("{title} · {summary}"));
        let id = job.id;
        let stopped = matches!(job.state, JobState::Stopped | JobState::Failed);
        let bar = match job.state {
            JobState::Stopped | JobState::Failed | JobState::Cancelled => colors.text_muted,
            _ => colors.ink,
        };
        let progress = div()
            .flex()
            .flex_col()
            .gap(space::S1H)
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(space::S3)
                    .when(stopped || job.state == JobState::Done, |row| {
                        row.flex_col().gap(space::S1)
                    })
                    .text_size(text::SMALL)
                    .child(div().truncate().child(title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(match stopped {
                                true => colors.waiting,
                                false => colors.text_muted,
                            })
                            .child(summary),
                    ),
            )
            .child(
                div()
                    .id(("progress", id as usize))
                    .role(gpui_kit::Role::ProgressIndicator)
                    .h(px(4.))
                    .rounded(theme.radius.xs)
                    .bg(colors.hover)
                    .child(
                        div()
                            .h_full()
                            .w(relative(job.progress()))
                            .rounded(theme.radius.xs)
                            .bg(bar),
                    ),
            );
        let decision = (job.state == JobState::Deciding).then(|| {
            let computer = self.computer(job.to, cx);
            let file = job.waiting_file.clone().unwrap_or_default();
            let conflict = job.conflict;
            let choice = |label: String, kind, choice: FfiConflictChoice, key: &str| {
                let spoken = format!("{label} · {file}");
                TextButton::new(SharedString::from(format!("{key}-{id}")), label, kind)
                    .accessibility_label(spoken)
                    .disabled(!live || conflict.is_none())
                    .on_click(
                        cx.listener(move |this, click: &gpui_kit::ClickEvent, _, cx| {
                            // A fast receiver can show the next question before
                            // the second click of a double click lands.
                            if click.click_count() > 1 {
                                return;
                            }
                            if let Some(conflict) = conflict {
                                this.session.update(cx, |session, cx| {
                                    session.resolve(id, conflict, choice, cx)
                                });
                            }
                        }),
                    )
            };
            div()
                .id(("decision", id as usize))
                .role(gpui_kit::Role::Alert)
                .flex()
                .items_center()
                .gap(space::S2)
                .flex_1()
                .min_w_0()
                .py(space::S1H)
                .pl(space::S3)
                .pr(space::S1H)
                .rounded(theme.radius.lg)
                .bg(colors.waiting.opacity(0.08))
                .shadow(vec![inset_ring(colors.waiting.opacity(0.3), px(1.))])
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::SMALL)
                        .child(words.files_exists(computer.as_ref(), file.as_ref())),
                )
                .child(choice(
                    words.files_skip(),
                    ButtonKind::Ghost,
                    FfiConflictChoice::Skip,
                    "skip",
                ))
                .child(choice(
                    words.files_keep_both(),
                    ButtonKind::Secondary,
                    FfiConflictChoice::KeepBoth,
                    "keep",
                ))
                .child(choice(
                    words.files_replace(),
                    ButtonKind::Primary,
                    FfiConflictChoice::Replace,
                    "replace",
                ))
        });
        let button = |key: &str, action: String, kind| {
            let spoken = format!("{action} · {title}");
            TextButton::new(SharedString::from(format!("{key}-{id}")), action, kind)
                .accessibility_label(spoken)
                .disabled(!live)
        };
        let action = match retry_label(job, words) {
            Some(label) => Some(button("resume", label, ButtonKind::Primary).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.session
                        .update(cx, |session, cx| session.resume(id, cx))
                }),
            )),
            None if matches!(job.state, JobState::Preparing | JobState::Moving { .. }) => Some(
                button("cancel", words.files_cancel_transfer(), ButtonKind::Ghost).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.session
                            .update(cx, |session, cx| session.cancel(id, cx))
                    }),
                ),
            ),
            _ => None,
        };
        div()
            .id(("transfer", id as usize))
            .role(gpui_kit::Role::Group)
            .aria_label(label)
            .when(!job.state.is_active(), |row| {
                row.a11y_synthetic_children(|tree| {
                    tree.parent_node()
                        .set_live(gpui_kit::accesskit::Live::Polite)
                })
            })
            .flex()
            .items_center()
            .gap(space::S4)
            .child(progress)
            .children(decision)
            .children(action)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(state: JobState) -> Job {
        Job {
            id: 1,
            to: Side::There,
            state,
            total_bytes: 3_100_000_000,
            done_bytes: 1_400_000_000,
            accounting: None,
            files_total: 5,
            files_done: 2,
            skipped_files: 0,
            skipped_symlinks: 0,
            waiting_file: None,
            conflict: None,
            current_file: None,
            error: None,
            destination: None,
            rate: Some(48_000_000.),
        }
    }

    fn plain(text: String) -> String {
        text.replace(['\u{2068}', '\u{2069}'], "")
    }

    #[test]
    fn skipped_items_are_never_reported_as_checked() {
        use vnilink_app::{FfiJobAccounting, FfiJobAmount};
        let words = crate::language::english_catalog();
        let mut done = job(JobState::Done);
        done.skipped_files = 3;
        done.skipped_symlinks = 1;
        assert_eq!(
            plain(status(&done, &words)),
            "2 files copied · 3 skipped · 1 link skipped",
            "legacy records do not imply a verified byte breakdown"
        );
        done.accounting = Some(FfiJobAccounting {
            copied: FfiJobAmount {
                files: 1,
                bytes: 1_000_000_000,
            },
            reused: FfiJobAmount {
                files: 1,
                bytes: 400_000_000,
            },
            skipped: FfiJobAmount {
                files: 3,
                bytes: 1_700_000_000,
            },
            failed: FfiJobAmount::default(),
        });
        assert_eq!(
            plain(status(&done, &words)),
            "2 files checked, 1.4 GB · 1 GB copied · 400 MB reused · 3 skipped (1.7 GB) · 1 link skipped"
        );
        done.skipped_files = 5;
        done.files_done = 0;
        done.done_bytes = 0;
        done.accounting = Some(FfiJobAccounting {
            skipped: FfiJobAmount {
                files: 5,
                bytes: done.total_bytes,
            },
            ..Default::default()
        });
        assert_eq!(
            plain(status(&done, &words)),
            "5 skipped (3.1 GB) · 1 link skipped · No files copied"
        );
    }

    #[test]
    fn a_failed_file_is_separate_from_staged_bytes_and_unattempted_siblings() {
        let words = crate::language::english_catalog();
        let failed = Job {
            files_done: 0,
            accounting: Some(vnilink_app::FfiJobAccounting {
                failed: vnilink_app::FfiJobAmount {
                    files: 1,
                    bytes: 2_000_000_000,
                },
                ..Default::default()
            }),
            ..job(JobState::Failed)
        };
        assert_eq!(
            plain(status(&failed, &words)),
            "Couldn’t copy · 1 failed (2 GB)"
        );
        let invalidated = Job {
            error: Some("the destination could not be verified".into()),
            ..job(JobState::Failed)
        };
        assert_eq!(
            plain(status(&invalidated, &words)),
            "the destination could not be verified"
        );
    }

    #[test]
    fn a_recovery_failure_names_the_item_and_offers_another_attempt() {
        let words = crate::language::english_catalog();
        for state in [JobState::Stopped, JobState::Failed] {
            let job = Job {
                destination: Some((crate::files::Location::root(1), vec!["report".into()])),
                error: Some("the other computer is busy".into()),
                ..job(state)
            };
            assert_eq!(
                plain(transfer_title(&job, "Studio", &words)),
                "report · To Studio"
            );
            assert!(plain(status(&job, &words)).contains("the other computer is busy"));
            assert_eq!(retry_label(&job, &words).as_deref(), Some("Try again"));
        }
        assert!(retry_label(&job(JobState::Done), &words).is_none());
    }

    #[test]
    fn skipped_files_count_as_processed_without_inflating_the_estimate() {
        let words = crate::language::english_catalog();
        let moving = Job {
            skipped_files: 1,
            skipped_symlinks: 2,
            ..job(JobState::Moving { started: true })
        };
        assert_eq!(plain(arrival(&moving, &words)), "3 of 5 files");
        assert!(left(&moving, &words).is_none());
        let known = Job {
            accounting: Some(vnilink_app::FfiJobAccounting {
                skipped: vnilink_app::FfiJobAmount {
                    files: 1,
                    bytes: 500_000_000,
                },
                ..Default::default()
            }),
            ..moving
        };
        assert_eq!(plain(left(&known, &words).unwrap()), "25 s left");
        assert_eq!(
            plain(status(&known, &words)),
            "1.4 GB of 2.6 GB · 48 MB/s · 25 s left"
        );
        let folders = Job {
            files_total: 0,
            files_done: 0,
            total_bytes: 0,
            done_bytes: 0,
            ..job(JobState::Done)
        };
        assert_eq!(plain(status(&folders, &words)), "Folders copied");
    }

    #[test]
    fn a_transfer_says_how_far_it_is_in_the_canvas_words() {
        let words = crate::language::english_catalog();
        let say = |job: &Job| plain(status(job, &words));
        assert_eq!(
            say(&job(JobState::Moving { started: true })),
            "1.4 GB of 3.1 GB · 48 MB/s · 36 s left"
        );
        assert_eq!(say(&job(JobState::Stopped)), "Stopped at 1.4 GB of 3.1 GB");
        let lost = Job {
            error: Some("the connection was lost".into()),
            ..job(JobState::Stopped)
        };
        assert_eq!(
            say(&lost),
            "Stopped at 1.4 GB of 3.1 GB: the connection was lost"
        );
        assert_eq!(
            plain(arrival(&job(JobState::Moving { started: true }), &words)),
            "2 of 5 files"
        );
        let one = Job {
            files_total: 1,
            ..job(JobState::Moving { started: true })
        };
        assert_eq!(plain(arrival(&one, &words)), "45%");
    }
}
