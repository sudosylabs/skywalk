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
    files::{Job, JobState, Side, size},
    language::Messages,
    theme::{Theme, inset_ring, space, text},
    ui::{ButtonKind, TextButton},
};

/// How a transfer is doing, short enough for its row.
pub fn status(job: &Job, words: &Messages) -> String {
    let done = size(job.done_bytes, words);
    let total = size(job.total_bytes, words);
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
        JobState::Stopped => match (job.done_bytes > 0, reason) {
            (true, Some(reason)) => words.files_stopped_at_because(&done, &total, reason),
            (false, Some(reason)) => words.files_stopped_because(reason),
            (true, None) => words.files_stopped_at(&done, &total),
            (false, None) => words.files_stopped(),
        },
        JobState::Cancelled => words.files_cancelled(),
        JobState::Failed => reason.map_or_else(|| words.files_failed(), str::to_owned),
        JobState::Done if job.skipped_files > 0 || job.skipped_symlinks > 0 => {
            let count = job.skipped_files.saturating_add(job.skipped_symlinks) as usize;
            if job.files_done == 0 {
                words.files_all_skipped(count)
            } else {
                words.files_some_skipped(job.files_done as usize, &done, count)
            }
        }
        JobState::Done => words.files_complete(job.files_done as usize, &done),
    }
}

/// A transfer in the few words a row it brings has room for: "45%", "2 of 5 files".
pub fn arrival(job: &Job, words: &Messages) -> String {
    match job.state {
        JobState::Moving { started: true } if job.error.is_none() => match job.files_total {
            0 | 1 => format!("{}%", (job.progress() * 100.).floor()),
            total => words.files_of_files(job.files_done as usize, total as usize),
        },
        _ => status(job, words),
    }
}

/// "36 s left", "2 min left"; nothing without a rate.
fn left(job: &Job, words: &Messages) -> Option<String> {
    let rate = job.rate.filter(|rate| *rate > 0.)?;
    let remaining = job
        .total_bytes
        .checked_sub(job.done_bytes)
        .filter(|left| *left > 0)?;
    let seconds = (remaining as f64 / rate).ceil() as usize;
    Some(match seconds < 60 {
        true => words.files_seconds_left(seconds),
        false => words.files_minutes_left(seconds.div_ceil(60)),
    })
}

impl FilesTab {
    pub(super) fn render_transfers(&self, jobs: &[Job], cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = jobs.iter().map(|job| self.transfer(job, cx)).collect();
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let words = crate::language::messages(cx);
        let deciding = jobs
            .iter()
            .filter(|job| job.state == JobState::Deciding)
            .count();
        let stopped = jobs
            .iter()
            .filter(|job| job.state == JobState::Stopped)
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

    fn transfer(&self, job: &Job, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let words = crate::language::messages(cx);
        let name = self.device.name.as_ref();
        let mut title = match job.to {
            Side::There => words.files_copying_to(name),
            Side::Here => words.files_copying_from(name),
        };
        if job.files_total > 1 {
            title = format!(
                "{title} · {}",
                words.files_of_files(job.files_done as usize, job.files_total as usize)
            );
        }
        let id = job.id;
        let stopped = job.state == JobState::Stopped;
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
                    .text_size(text::SMALL)
                    .child(div().truncate().child(title))
                    .child(
                        div()
                            .flex_none()
                            .text_color(match stopped {
                                true => colors.waiting,
                                false => colors.text_muted,
                            })
                            .child(status(job, words)),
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
                TextButton::new(SharedString::from(format!("{key}-{id}")), label, kind).on_click(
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
        let action = match job.state {
            JobState::Stopped => Some(
                TextButton::new(
                    SharedString::from(format!("resume-{id}")),
                    words.files_resume(),
                    ButtonKind::Primary,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.session
                        .update(cx, |session, cx| session.resume(id, cx))
                })),
            ),
            JobState::Preparing | JobState::Moving { .. } => Some(
                TextButton::new(
                    SharedString::from(format!("cancel-{id}")),
                    words.files_cancel_transfer(),
                    ButtonKind::Ghost,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.session
                        .update(cx, |session, cx| session.cancel(id, cx))
                })),
            ),
            _ => None,
        };
        div()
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
        let words = crate::language::english_catalog();
        let mut done = job(JobState::Done);
        done.skipped_files = 3;
        done.skipped_symlinks = 1;
        assert_eq!(
            plain(status(&done, &words)),
            "2 files copied, 1.4 GB · 4 skipped"
        );
        done.skipped_files = 5;
        done.files_done = 0;
        done.done_bytes = 0;
        assert_eq!(plain(status(&done, &words)), "6 skipped · No files copied");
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
