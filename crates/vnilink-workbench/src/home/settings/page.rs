// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A settings page drawn from its [`Page`]: a header, then each section's rows in a group.
//!
//! Switches and choices save at once. What is typed is saved after a pause, on Enter or when
//! the field loses focus; a value the setting refuses is not saved, and its section says why.
//! The page follows [`Settings`], so a change made elsewhere shows here too. A page with rows
//! the engine or the system keeps follows [`Engine`] or [`Permissions`] as well; their switches
//! change the engine at once, and a permission's button asks the system.

use std::time::Duration;

use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window,
    base::{
        Radio, RadioGroup,
        slider::{Slider, SliderEvent, SliderIndicator, SliderState, SliderThumb, SliderTrack},
    },
    div,
    prelude::FluentBuilder as _,
    px, relative,
};

use vnilink_app::{OsPermission, OsPermissionStatus};

use super::{ChoiceStyle, KeptFieldKind, MediaKind, Page, Row, RowKind, Section};
use crate::{
    engine::{Engine, Kept, RelayToken, Shells},
    permissions::Permissions,
    settings::{Settings, UserSettings, model::PointerSpeed},
    sign_in::{self, SignIn},
    theme::{Theme, inset_ring, size, space, text},
    ui::{
        ButtonKind, Dropdown, DropdownChanged, FieldEvent, Segmented, TextButton, TextField,
        Toggle, Tone, presence_dot,
    },
};

/// How long typing pauses before what was typed is saved.
const TYPING_PAUSE: Duration = Duration::from_millis(500);

/// A row's control that keeps state between renders.
enum Control {
    None,
    List(Entity<Dropdown>),
    Field {
        field: Entity<TextField>,
        /// Saves after typing pauses; replaced by each edit.
        pending: Option<Task<()>>,
    },
    Slider {
        state: Entity<SliderState>,
        focus: FocusHandle,
    },
    /// A relay's address, and the token it may need.
    Relay {
        address: Entity<TextField>,
        token: Entity<TextField>,
    },
}

pub struct SettingsPage {
    title: &'static str,
    page: Page,
    controls: Vec<Vec<Control>>,
    /// Why a section's last change was not saved.
    refusals: Vec<Option<SharedString>>,
    /// Whether VniLink starts at sign-in, read when a row shows it and when the window comes
    /// back to the front, since it is changed in System Settings too.
    sign_in: Option<SignIn>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for SettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsPage {
    pub fn new(
        page: Page,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions =
            vec![
                cx.observe_in(&Settings::global(cx), window, |this, _, window, cx| {
                    this.show_settings(window, cx)
                }),
            ];
        let rows = || page.sections.iter().flat_map(|section| &section.rows);
        if rows().any(|row| row.kind.reads_engine()) {
            subscriptions.push(cx.observe_in(
                &Engine::global(cx),
                window,
                |this, _, window, cx| this.show_settings(window, cx),
            ));
        }
        // Devices come and go, so the page lists them each time it opens.
        if rows().any(|row| matches!(row.kind, RowKind::Media(_))) {
            Engine::global(cx).update(cx, |engine, cx| engine.list_media(cx));
        }
        let sign_in = rows()
            .any(|row| matches!(row.kind, RowKind::SignIn))
            .then(sign_in::read);
        if sign_in.is_some() {
            subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.sign_in = Some(sign_in::read());
                    cx.notify();
                }
            }));
        }
        if rows().any(|row| matches!(row.kind, RowKind::Permission(_))) {
            subscriptions.push(cx.observe(&Permissions::global(cx), |_, _, cx| cx.notify()));
        }
        let controls = page
            .sections
            .iter()
            .enumerate()
            .map(|(section, rows)| {
                rows.rows
                    .iter()
                    .enumerate()
                    .map(|(row, definition)| {
                        let (control, subscription) =
                            Self::control(section, row, definition, window, cx);
                        subscriptions.extend(subscription);
                        control
                    })
                    .collect()
            })
            .collect();
        let refusals = vec![None; page.sections.len()];
        let mut this = Self {
            title,
            page,
            controls,
            refusals,
            sign_in,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.show_settings(window, cx);
        this
    }

    fn control(
        section: usize,
        row: usize,
        definition: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Control, Vec<Subscription>) {
        match &definition.kind {
            RowKind::Choice {
                style: ChoiceStyle::List,
                options,
                ..
            } => {
                let list = cx.new(|cx| {
                    Dropdown::new(
                        format!("list-{section}-{row}"),
                        definition.title,
                        options.iter().map(|(label, _)| *label),
                        cx,
                    )
                });
                let subscription =
                    cx.subscribe(&list, move |this, _, DropdownChanged(index), cx| {
                        this.choose(section, row, *index, cx);
                    });
                (Control::List(list), vec![subscription])
            }
            RowKind::Number { unit, .. } => {
                let field =
                    cx.new(|cx| TextField::new(definition.title, window, cx).with_unit(*unit));
                let subscription = cx.subscribe_in(
                    &field,
                    window,
                    move |this, _, event: &FieldEvent, window, cx| match event {
                        FieldEvent::Edited => this.save_after_pause(section, row, window, cx),
                        FieldEvent::Committed => this.save_typed(section, row, true, cx),
                        FieldEvent::Submitted => {}
                    },
                );
                (
                    Control::Field {
                        field,
                        pending: None,
                    },
                    vec![subscription],
                )
            }
            RowKind::Media(kind) => {
                let kind = *kind;
                let list = cx.new(|cx| {
                    Dropdown::new(
                        format!("list-{section}-{row}"),
                        definition.title,
                        std::iter::empty::<SharedString>(),
                        cx,
                    )
                });
                let subscription =
                    cx.subscribe(&list, move |this, _, DropdownChanged(index), cx| {
                        this.choose_media(section, kind, *index, cx);
                    });
                (Control::List(list), vec![subscription])
            }
            RowKind::Shell => {
                let list = cx.new(|cx| {
                    Dropdown::new(
                        format!("list-{section}-{row}"),
                        definition.title,
                        std::iter::empty::<SharedString>(),
                        cx,
                    )
                });
                let subscription =
                    cx.subscribe(&list, move |this, _, DropdownChanged(index), cx| {
                        this.choose_shell(section, *index, cx);
                    });
                (Control::List(list), vec![subscription])
            }
            RowKind::KeptField { field: kind, .. } => {
                let field = cx.new(|cx| {
                    let field = TextField::new(definition.title, window, cx);
                    match kind {
                        KeptFieldKind::Number(unit) => field.with_unit(*unit),
                        KeptFieldKind::ComputerName => field.with_width(px(240.)),
                    }
                });
                let subscription = cx.subscribe_in(
                    &field,
                    window,
                    move |this, _, event: &FieldEvent, window, cx| match event {
                        FieldEvent::Edited => this.save_after_pause(section, row, window, cx),
                        FieldEvent::Committed => this.save_typed(section, row, true, cx),
                        FieldEvent::Submitted => {}
                    },
                );
                (
                    Control::Field {
                        field,
                        pending: None,
                    },
                    vec![subscription],
                )
            }
            RowKind::AddRelay => {
                let address = cx.new(|cx| {
                    let mut field =
                        TextField::new(definition.title, window, cx).with_width(px(260.));
                    field.set_placeholder("https://relay.example.com", window, cx);
                    field
                });
                let token = cx.new(|cx| {
                    let mut field = TextField::new("Relay token", window, cx)
                        .with_width(px(160.))
                        .masked(window, cx);
                    field.set_placeholder("Token (optional)", window, cx);
                    field
                });
                // Leaving the address for the token must not add the relay yet: only Return
                // or Add does.
                let submitted =
                    |field: &Entity<TextField>, window: &mut Window, cx: &mut Context<Self>| {
                        cx.subscribe_in(
                            field,
                            window,
                            move |this, _, event: &FieldEvent, window, cx| {
                                if let FieldEvent::Submitted = event {
                                    this.add_relay(section, row, window, cx);
                                }
                            },
                        )
                    };
                let subscriptions = [
                    submitted(&address, window, cx),
                    submitted(&token, window, cx),
                ];
                (Control::Relay { address, token }, subscriptions.into())
            }
            RowKind::PointerSpeed => {
                let slider = cx.new(|_| {
                    SliderState::new()
                        .min(PointerSpeed::MIN as f32)
                        .max(PointerSpeed::MAX as f32)
                        .step(5.)
                });
                let subscription =
                    cx.subscribe(&slider, move |this, _, event: &SliderEvent, cx| {
                        if let SliderEvent::Release(value) = event {
                            let Ok(speed) = PointerSpeed::try_from(value.end().round() as u32)
                            else {
                                return;
                            };
                            this.save(
                                section,
                                move |settings| settings.input.pointer_speed = speed,
                                cx,
                            );
                        }
                    });
                (
                    Control::Slider {
                        state: slider,
                        focus: cx.focus_handle(),
                    },
                    vec![subscription],
                )
            }
            _ => (Control::None, Vec::new()),
        }
    }

    /// Shows the saved settings in the controls that keep their own state.
    fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = Settings::global(cx);
        let settings = store.read(cx).get().clone();
        let locked = store.read(cx).error().is_some();
        let reads_engine = self
            .page
            .sections
            .iter()
            .flat_map(|section| &section.rows)
            .any(|row| row.kind.reads_engine());
        let (kept, shells, media) = if reads_engine {
            let engine = Engine::global(cx).read(cx);
            (
                engine.kept().cloned(),
                engine.shells().cloned(),
                engine.media().cloned(),
            )
        } else {
            (None, None, None)
        };
        for (section, controls) in self.page.sections.iter().zip(&self.controls) {
            for (row, control) in section.rows.iter().zip(controls) {
                let disabled = locked || !is_enabled(row, &settings);
                match (control, &row.kind) {
                    (Control::List(list), RowKind::Choice { get, .. }) => {
                        let selected = get(&settings);
                        list.update(cx, |list, cx| {
                            list.set_selected(Some(selected), cx);
                            list.set_disabled(disabled, cx);
                        });
                    }
                    (Control::Field { field, .. }, RowKind::Number { get, .. }) => {
                        let value = get(&settings);
                        field.update(cx, |field, cx| {
                            field.show(value, window, cx);
                            field.set_disabled(disabled, cx);
                        });
                    }
                    (Control::List(list), RowKind::Media(kind)) => {
                        let shown = media.as_ref().map(|media| kind.list(media, &settings));
                        list.update(cx, |list, cx| {
                            match shown {
                                Some(shown) => {
                                    list.set_options(shown.options, cx);
                                    list.set_selected(shown.selected, cx);
                                }
                                None => list.set_options(Vec::<SharedString>::new(), cx),
                            }
                            list.set_disabled(locked || media.is_none(), cx);
                        });
                    }
                    (Control::List(list), RowKind::Shell) => {
                        let options = shell_options(shells.as_ref());
                        let selected = match &settings.terminal.shell {
                            None => Some(0),
                            Some(id) => shells.as_ref().and_then(|shells| {
                                shells
                                    .shells
                                    .iter()
                                    .position(|shell| &shell.id == id)
                                    .map(|index| index + 1)
                            }),
                        };
                        list.update(cx, |list, cx| {
                            list.set_options(options, cx);
                            list.set_selected(selected, cx);
                            list.set_disabled(locked || shells.is_none(), cx);
                        });
                    }
                    (
                        Control::Field { field, .. },
                        RowKind::KeptField {
                            field: kind, get, ..
                        },
                    ) => {
                        let value = kept.as_ref().map(|kept| get(kept)).unwrap_or_default();
                        let placeholder = match kind {
                            KeptFieldKind::ComputerName => kept
                                .as_ref()
                                .and_then(|kept| kept.system_name.clone())
                                .unwrap_or_default(),
                            KeptFieldKind::Number(_) => String::new(),
                        };
                        field.update(cx, |field, cx| {
                            field.show(value, window, cx);
                            field.set_placeholder(placeholder, window, cx);
                            field.set_disabled(kept.is_none(), cx);
                        });
                    }
                    (Control::Slider { state: slider, .. }, RowKind::PointerSpeed) => {
                        let speed = settings.input.pointer_speed.get() as f32;
                        if slider.read(cx).value().end() != speed {
                            slider.update(cx, |slider, cx| slider.set_value(speed, window, cx));
                        }
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    /// Saves `change`, and shows in `section` why it was not saved, if it was not.
    fn save(
        &mut self,
        section: usize,
        change: impl FnOnce(&mut UserSettings) + 'static,
        cx: &mut Context<Self>,
    ) {
        let saved = Settings::global(cx).update(cx, |settings, cx| settings.update(change, cx));
        self.refusals[section] = None;
        cx.spawn(async move |this, cx| {
            let refusal = saved
                .await
                .err()
                .map(|error| SharedString::from(error.message()));
            this.update(cx, |this, cx| {
                this.refusals[section] = refusal;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Asks the engine for `change` to what it keeps, and shows in `section` why it was not
    /// made, if it was not.
    fn save_kept(
        &mut self,
        section: usize,
        change: impl FnOnce(&mut Kept) + 'static,
        cx: &mut Context<Self>,
    ) {
        let written = Engine::global(cx).update(cx, |engine, cx| engine.change_kept(change, cx));
        self.refusals[section] = None;
        cx.spawn(async move |this, cx| {
            let refusal = written.await.err().map(kept_refusal);
            this.update(cx, |this, cx| {
                this.refusals[section] = refusal;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Adds the relay typed in the row, with its token if one is typed. What was typed stays
    /// until the engine keeps the relay, so a refusal can be corrected.
    fn add_relay(
        &mut self,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Control::Relay { address, token } = &self.controls[section][row] else {
            return;
        };
        let (address, token) = (address.clone(), token.clone());
        let text = address.read(cx).text(cx).to_string();
        if text.trim().is_empty() {
            self.refusals[section] = None;
            cx.notify();
            return;
        }
        let Some(kept) = Engine::global(cx).read(cx).kept() else {
            return;
        };
        let relay = match super::relay_to_add(&text, &token.read(cx).text(cx), &kept.relays) {
            Ok(relay) => relay,
            Err(refusal) => {
                self.refusals[section] = Some(refusal.into());
                cx.notify();
                return;
            }
        };
        let written = Engine::global(cx).update(cx, |engine, cx| {
            engine.change_kept(|kept| kept.relays.push(relay), cx)
        });
        self.refusals[section] = None;
        cx.spawn_in(window, async move |this, cx| {
            let refusal = written.await.err().map(kept_refusal);
            this.update_in(cx, |this, window, cx| {
                if refusal.is_none() {
                    for field in [&address, &token] {
                        field.update(cx, |field, cx| field.replace("", window, cx));
                    }
                }
                this.refusals[section] = refusal;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Removes the relay at `url`.
    fn remove_relay(&mut self, section: usize, url: String, cx: &mut Context<Self>) {
        self.save_kept(
            section,
            move |kept| kept.relays.retain(|relay| relay.url != url),
            cx,
        );
    }

    /// Turns starting at sign-in on or off off the foreground, since the system can take a
    /// moment, and shows what it says it is now.
    fn set_sign_in(&mut self, section: usize, on: bool, cx: &mut Context<Self>) {
        self.refusals[section] = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let result = sign_in::set(on);
                    (result.is_ok(), sign_in::read())
                })
                .await;
            this.update(cx, |this, cx| {
                let (changed, now) = result;
                this.sign_in = Some(now);
                this.refusals[section] = (!changed)
                    .then(|| "This computer did not let VniLink change when it starts.".into());
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Chooses the camera or sound source at `index` of its list.
    fn choose_media(
        &mut self,
        section: usize,
        kind: MediaKind,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(media) = Engine::global(cx).read(cx).media().cloned() else {
            return;
        };
        self.save(
            section,
            move |settings| kind.choose(&media, index, settings),
            cx,
        );
    }

    /// Chooses the shell at `index` of the list: Automatic first, then this computer's.
    fn choose_shell(&mut self, section: usize, index: usize, cx: &mut Context<Self>) {
        let shell = match index.checked_sub(1) {
            None => None,
            Some(index) => {
                let engine = Engine::global(cx).read(cx);
                let Some(shell) = engine.shells().and_then(|shells| shells.shells.get(index))
                else {
                    return;
                };
                Some(shell.id.clone())
            }
        };
        self.save(section, move |settings| settings.terminal.shell = shell, cx);
    }

    fn choose(&mut self, section: usize, row: usize, index: usize, cx: &mut Context<Self>) {
        let RowKind::Choice { set, .. } = &self.page.sections[section].rows[row].kind else {
            return;
        };
        let set = set.clone();
        self.save(section, move |settings| set(settings, index), cx);
    }

    fn switch(&mut self, section: usize, row: usize, on: bool, cx: &mut Context<Self>) {
        let RowKind::Switch { set, .. } = &self.page.sections[section].rows[row].kind else {
            return;
        };
        let set = set.clone();
        self.save(section, move |settings| set(settings, on), cx);
    }

    fn save_after_pause(
        &mut self,
        section: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Control::Field { pending, .. } = &mut self.controls[section][row] else {
            return;
        };
        *pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            this.update(cx, |this, cx| this.save_typed(section, row, false, cx))
                .ok();
        }));
    }

    /// Saves what is typed in a field. `finished` says the person is done typing, so a value the
    /// setting refuses is explained; after a pause it is left until they are.
    fn save_typed(&mut self, section: usize, row: usize, finished: bool, cx: &mut Context<Self>) {
        let Control::Field { field, pending } = &mut self.controls[section][row] else {
            return;
        };
        *pending = None;
        let text = field.read(cx).text(cx).to_string();
        let refused = match &self.page.sections[section].rows[row].kind {
            RowKind::Number { get, set, .. } => {
                let mut next = Settings::global(cx).read(cx).get().clone();
                if get(&next) == text.trim() {
                    None
                } else {
                    match set(&mut next, &text) {
                        Ok(()) => {
                            let set = set.clone();
                            self.save(section, move |settings| _ = set(settings, &text), cx);
                            return;
                        }
                        Err(refusal) => Some(refusal),
                    }
                }
            }
            RowKind::KeptField { get, set, .. } => {
                let Some(mut next) = Engine::global(cx).read(cx).kept().cloned() else {
                    return;
                };
                if get(&next) == text.trim() {
                    None
                } else {
                    match set(&mut next, &text) {
                        Ok(()) => {
                            let set = set.clone();
                            self.save_kept(section, move |kept| _ = set(kept, &text), cx);
                            return;
                        }
                        Err(refusal) => Some(refusal),
                    }
                }
            }
            _ => return,
        };
        match refused {
            None => {
                self.refusals[section] = None;
                cx.notify();
            }
            Some(refusal) if finished => {
                self.refusals[section] = Some(refusal.into());
                cx.notify();
            }
            Some(_) => {}
        }
    }

    fn choose_folder(&mut self, section: usize, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = chosen.await else {
                return;
            };
            let Some(folder) = paths.pop() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.save(
                    section,
                    move |settings| settings.recording.folder = Some(folder),
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }
}

fn is_enabled(row: &Row, settings: &UserSettings) -> bool {
    row.enabled.is_none_or(|enabled| enabled(settings))
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let radius = theme.radius.lg;
        let store = Settings::global(cx);
        let unreadable = store.read(cx).error().map(|error| error.message());
        let settings = store.read(cx).get().clone();
        let page = cx.entity().downgrade();
        let sections: Vec<AnyElement> = (0..self.page.sections.len())
            .map(|section| {
                self.render_section(section, &settings, unreadable.is_some(), &page, window, cx)
            })
            .collect();
        div()
            .id("settings-page")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .justify_center()
                    .h(size::PANEL_HEADER)
                    .px(space::S5)
                    .border_b_1()
                    .border_color(colors.line)
                    .child(
                        div()
                            .text_size(text::PAGE)
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.title),
                    )
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(colors.text_faint)
                            .truncate()
                            .child(self.page.description),
                    ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S6)
                            .max_w(px(800.))
                            .pt(px(20.))
                            .px(space::S5)
                            .pb(space::S6)
                            .when_some(unreadable, |content, message| {
                                content.child(
                                    div()
                                        .p(space::S3)
                                        .rounded(radius)
                                        .shadow(vec![inset_ring(colors.danger, px(1.))])
                                        .text_size(text::BODY)
                                        .text_color(colors.text)
                                        .child(message),
                                )
                            })
                            .children(sections),
                    ),
            )
    }
}

impl SettingsPage {
    fn render_section(
        &self,
        index: usize,
        settings: &UserSettings,
        locked: bool,
        page: &WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let section = &self.page.sections[index];
        let status = self.refusals[index]
            .clone()
            .map(|refusal| (refusal, colors.danger))
            .or_else(|| {
                engine_unread(section, cx)
                    .or_else(|| relays_wait(section, cx))
                    .or_else(|| self.sign_in_note(section))
                    .map(|status| (status.into(), colors.text_faint))
            });
        let rows: Vec<AnyElement> = section
            .rows
            .iter()
            .enumerate()
            .map(|(row, definition)| {
                let disabled = locked || !is_enabled(definition, settings);
                self.render_row(index, row, definition, settings, disabled, page, window, cx)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(space::S2)
            .when_some(section.title, |section, title| {
                section.child(
                    div()
                        .text_size(text::SECTION)
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
            })
            .when_some(section.description, |section, description| {
                section.child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_secondary)
                        .child(description),
                )
            })
            .when(!rows.is_empty(), |section| {
                section.child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(theme.radius.lg)
                        .bg(colors.panel)
                        .shadow(theme.hairline())
                        .children(rows.into_iter().enumerate().map(|(row, element)| {
                            div()
                                .when(row > 0, |row| row.border_t_1().border_color(colors.line))
                                .child(element)
                        })),
                )
            })
            .when_some(status, |section, (status, color)| {
                section.child(div().text_size(text::SMALL).text_color(color).child(status))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &self,
        section: usize,
        row: usize,
        definition: &Row,
        settings: &UserSettings,
        disabled: bool,
        page: &WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let colors = &Theme::get(cx).colors;
        let label = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .max_w(px(440.))
            .gap(px(2.))
            .child(
                div()
                    .text_size(text::BODY)
                    .text_color(if disabled {
                        colors.text_muted
                    } else {
                        colors.text
                    })
                    .child(definition.title),
            )
            .when_some(definition.help, |label, help| {
                label.child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_secondary)
                        .child(help),
                )
            });
        let id = format!("row-{section}-{row}");
        let control: Option<AnyElement> = match (&definition.kind, &self.controls[section][row]) {
            (RowKind::Switch { get, .. }, _) => {
                let page = page.clone();
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        definition.title,
                        get(settings),
                    )
                    .disabled(disabled)
                    .on_change(move |on, _, cx| {
                        page.update(cx, |page, cx| page.switch(section, row, on, cx))
                            .ok();
                    })
                    .into_any_element(),
                )
            }
            (
                RowKind::Choice {
                    style: ChoiceStyle::Segmented,
                    options,
                    get,
                    ..
                },
                _,
            ) => {
                let page = page.clone();
                Some(
                    Segmented::new(
                        id.clone(),
                        definition.title,
                        options.iter().map(|(label, _)| *label),
                        get(settings),
                    )
                    .on_change(move |index, _, cx| {
                        page.update(cx, |page, cx| page.choose(section, row, index, cx))
                            .ok();
                    })
                    .into_any_element(),
                )
            }
            (
                RowKind::Choice {
                    style: ChoiceStyle::Radios,
                    options,
                    get,
                    ..
                },
                _,
            ) => {
                // Radios sit under their title, across the row.
                return div()
                    .flex()
                    .flex_col()
                    .gap(space::S2)
                    .px(px(16.))
                    .py(space::S3)
                    .child(label)
                    .child(radios(
                        &id,
                        definition.title,
                        options,
                        get(settings),
                        disabled,
                        page.clone(),
                        section,
                        row,
                        cx,
                    ))
                    .into_any_element();
            }
            (RowKind::Choice { .. }, Control::List(list)) => Some(list.clone().into_any_element()),
            (RowKind::Number { .. }, Control::Field { field, .. }) => {
                Some(field.clone().into_any_element())
            }
            (RowKind::PointerSpeed, Control::Slider { state, focus }) => Some(pointer_speed(
                state,
                focus,
                focus.is_focused(window),
                settings,
                cx,
            )),
            (RowKind::RecordingFolder, _) => Some(folder(section, settings, disabled, page, cx)),
            (RowKind::Sharing { get, set }, _) => {
                let access = Engine::global(cx).read(cx).access().copied();
                let set = *set;
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        definition.title,
                        access.is_some_and(|access| get(&access.sharing)),
                    )
                    .disabled(access.is_none())
                    .on_change(move |on, _, cx| {
                        Engine::global(cx)
                            .update(cx, |engine, cx| engine.change_sharing(set(on), cx));
                    })
                    .into_any_element(),
                )
            }
            (
                RowKind::RemoteAction {
                    get,
                    set,
                    supported,
                },
                _,
            ) => {
                let access = Engine::global(cx).read(cx).access().copied();
                match access {
                    Some(access) if !supported(&access.supported) => Some(
                        div()
                            .text_size(text::SMALL)
                            .text_color(colors.text_muted)
                            .child("Not available on this computer")
                            .into_any_element(),
                    ),
                    _ => {
                        let set = *set;
                        Some(
                            Toggle::new(
                                SharedString::from(id.clone()),
                                definition.title,
                                access.is_some_and(|access| get(&access.remote_actions)),
                            )
                            .disabled(access.is_none())
                            .on_change(move |on, _, cx| {
                                Engine::global(cx).update(cx, |engine, cx| {
                                    let Some(access) = engine.access() else {
                                        return;
                                    };
                                    let mut policy = access.remote_actions;
                                    set(&mut policy, on);
                                    engine.set_remote_actions(policy, cx);
                                });
                            })
                            .into_any_element(),
                        )
                    }
                }
            }
            (RowKind::Permission(permission), _) => permission_status(&id, *permission, cx),
            (RowKind::SignIn, _) => {
                let state = self.sign_in.unwrap_or(SignIn::Unsupported);
                let page = page.clone();
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        definition.title,
                        state.is_on(),
                    )
                    .disabled(disabled || state == SignIn::Unsupported)
                    .on_change(move |on, _, cx| {
                        page.update(cx, |page, cx| page.set_sign_in(section, on, cx))
                            .ok();
                    })
                    .into_any_element(),
                )
            }
            (RowKind::KeptSwitch { get, set }, _) => {
                let kept = Engine::global(cx).read(cx).kept().cloned();
                let set = set.clone();
                let page = page.clone();
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        definition.title,
                        kept.as_ref().is_some_and(|kept| get(kept)),
                    )
                    .disabled(kept.is_none())
                    .on_change(move |on, _, cx| {
                        let set = set.clone();
                        page.update(cx, |page, cx| {
                            page.save_kept(section, move |kept| set(kept, on), cx)
                        })
                        .ok();
                    })
                    .into_any_element(),
                )
            }
            (RowKind::KeptField { .. }, Control::Field { field, .. }) => {
                Some(field.clone().into_any_element())
            }
            (RowKind::Shell | RowKind::Media(_), Control::List(list)) => {
                Some(list.clone().into_any_element())
            }
            (RowKind::AddRelay, Control::Relay { address, token }) => {
                let page = page.clone();
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .child(address.clone())
                        .child(token.clone())
                        .child(
                            TextButton::new(
                                SharedString::from(format!("{id}-add")),
                                "Add",
                                ButtonKind::Secondary,
                            )
                            .disabled(Engine::global(cx).read(cx).kept().is_none())
                            .on_click(move |_, window, cx| {
                                page.update(cx, |page, cx| {
                                    page.add_relay(section, row, window, cx)
                                })
                                .ok();
                            }),
                        )
                        .into_any_element(),
                )
            }
            (RowKind::Relays, _) => {
                // The relays sit one under another, across the row.
                return relays(&id, section, page.clone(), cx);
            }
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::S4)
            .px(px(16.))
            .py(space::S3)
            .child(label)
            .children(control)
            .into_any_element()
    }
}

/// Why a section of what the engine keeps shows nothing yet; `None` once it does, and for
/// other sections.
fn engine_unread(section: &Section, cx: &App) -> Option<&'static str> {
    if !section.rows.iter().any(|row| row.kind.reads_engine()) {
        return None;
    }
    let engine = Engine::global(cx).read(cx);
    let shares = section.rows.iter().any(|row| row.kind.reads_access());
    if engine.access().is_some() && engine.kept().is_some() {
        None
    } else if engine.has_failed() {
        Some(if shares {
            "This computer’s installation could not be opened, so what it shares can’t be shown."
        } else {
            "This computer’s installation could not be opened, so these settings can’t be shown."
        })
    } else if shares {
        Some("Reading what this computer shares…")
    } else {
        Some("Reading this computer’s settings…")
    }
}

impl SettingsPage {
    /// What keeps the sign-in switch from doing what it shows, under its section.
    fn sign_in_note(&self, section: &Section) -> Option<&'static str> {
        if !section
            .rows
            .iter()
            .any(|row| matches!(row.kind, RowKind::SignIn))
        {
            return None;
        }
        match self.sign_in? {
            SignIn::AwaitingApproval => Some(
                "VniLink starts at sign-in once you allow it in System Settings, under General › Login Items.",
            ),
            SignIn::Unsupported => {
                Some("Only VniLink installed as an application can start when you sign in.")
            }
            SignIn::On | SignIn::Off => None,
        }
    }
}

/// That changed relays are used once VniLink restarts, under the section that lists them.
fn relays_wait(section: &Section, cx: &App) -> Option<&'static str> {
    let lists = section
        .rows
        .iter()
        .any(|row| matches!(row.kind, RowKind::Relays));
    if !lists {
        return None;
    }
    let waits = Engine::global(cx)
        .read(cx)
        .kept()
        .is_some_and(|kept| kept.relays_wait_for_restart);
    waits.then_some("Restart VniLink to use the changed relays.")
}

/// The options of the shell list: Automatic, naming its shell, then each shell.
fn shell_options(shells: Option<&Shells>) -> Vec<SharedString> {
    let Some(shells) = shells else {
        return Vec::new();
    };
    let automatic = match shells.automatic() {
        Some(shell) => format!("Automatic ({})", shell.label).into(),
        None => "Automatic".into(),
    };
    std::iter::once(automatic)
        .chain(shells.shells.iter().map(|shell| shell.label.clone()))
        .collect()
}

/// The relays the engine keeps, each with a button that removes it; VniLink's public relays
/// when none is.
fn relays(id: &str, section: usize, page: WeakEntity<SettingsPage>, cx: &App) -> AnyElement {
    let colors = &Theme::get(cx).colors;
    let relays = Engine::global(cx)
        .read(cx)
        .kept()
        .map(|kept| kept.relays.clone())
        .unwrap_or_default();
    let line = || {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::S4)
            .px(px(16.))
            .py(space::S2)
            .min_h(px(44.))
    };
    if relays.is_empty() {
        return line()
            .child(
                div()
                    .text_size(text::BODY)
                    .text_color(colors.text_secondary)
                    .child("VniLink’s public relays"),
            )
            .into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .py(space::S1)
        .children(relays.into_iter().enumerate().map(|(index, relay)| {
            let page = page.clone();
            let url = relay.url.clone();
            line()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(text::BODY)
                                .text_color(colors.text)
                                .truncate()
                                .child(relay.url),
                        )
                        .when(relay.token != RelayToken::None, |label| {
                            label.child(
                                div()
                                    .text_size(text::SMALL)
                                    .text_color(colors.text_secondary)
                                    .child("Uses a token"),
                            )
                        }),
                )
                .child(
                    TextButton::new(
                        SharedString::from(format!("{id}-remove-{index}")),
                        "Remove",
                        ButtonKind::Ghost,
                    )
                    .on_click(move |_, _, cx| {
                        let url = url.clone();
                        page.update(cx, |page, cx| page.remove_relay(section, url, cx))
                            .ok();
                    }),
                )
        }))
        .into_any_element()
}

/// Why the engine did not keep a change, as the settings page says it.
fn kept_refusal(error: vnilink::Error) -> SharedString {
    match error {
        vnilink::Error::Busy => {
            "Terminals are open on this computer. Change this once they close.".into()
        }
        // The page checks a relay's address before it is added, so the engine refuses only one
        // that is listed already under another spelling.
        vnilink::Error::InvalidRelayUrl { .. } => "This relay is already listed.".into(),
        _ => "VniLink couldn’t save this change. The engine log says why.".into(),
    }
}

/// What the system says of `permission`, and the button that asks for it.
fn permission_status(id: &str, permission: OsPermission, cx: &App) -> Option<AnyElement> {
    let colors = &Theme::get(cx).colors;
    let status = Permissions::global(cx).read(cx).status(permission)?;
    let (tone, label, action) = match status {
        OsPermissionStatus::Allowed => (Tone::Ok, "Allowed", None),
        OsPermissionStatus::NotAllowed => {
            (Tone::Waiting, "Not allowed", Some("Open System Settings"))
        }
        OsPermissionStatus::NotRequested => (Tone::Idle, "Not requested", Some("Request access")),
    };
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S3)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(presence_dot(tone, cx))
                    .child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(colors.text_secondary)
                            .child(label),
                    ),
            )
            .when_some(action, |row, action| {
                row.child(
                    TextButton::new(
                        SharedString::from(id.to_owned()),
                        action,
                        ButtonKind::Secondary,
                    )
                    .on_click(move |_, _, cx| {
                        Permissions::global(cx)
                            .update(cx, |permissions, cx| permissions.ask(permission, cx));
                    }),
                )
            })
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn radios(
    id: &str,
    title: &'static str,
    options: &[(&'static str, Option<&'static str>)],
    selected: usize,
    disabled: bool,
    page: WeakEntity<SettingsPage>,
    section: usize,
    row: usize,
    cx: &App,
) -> AnyElement {
    let theme = Theme::get(cx);
    let colors = theme.colors.clone();
    let high_contrast = theme.is_high_contrast();
    let radius = theme.radius.md;
    let focused = theme.focus_ring(colors.panel);
    let count = options.len();
    let group = SharedString::from(id.to_owned());
    RadioGroup::new(group.clone())
        .axis(Axis::Vertical)
        .aria_label(title)
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(
            options
                .iter()
                .enumerate()
                .map(|(index, (label, description))| {
                    let checked = index == selected;
                    let page = page.clone();
                    let ring = match (checked, high_contrast) {
                        (true, true) => vec![inset_ring(colors.focus_ring, px(2.))],
                        (true, false) => vec![inset_ring(colors.line_strong, px(1.))],
                        (false, _) => Vec::new(),
                    };
                    let mut focus_ring = ring.clone();
                    focus_ring.extend(focused.clone());
                    Radio::new((group.clone(), index))
                        .checked(checked)
                        .disabled(disabled)
                        .accessibility_label(*label)
                        .set_position(index + 1, count)
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .px(space::S3)
                        .py(px(10.))
                        .rounded(radius)
                        .when(checked, |radio| radio.bg(colors.selected))
                        .shadow(ring)
                        .when(!checked && !disabled, |radio| {
                            radio.hover(|style| style.bg(colors.hover))
                        })
                        .when(disabled && !high_contrast, |radio| radio.opacity(0.45))
                        .focus_visible(move |style| style.shadow(focus_ring))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .mt(px(1.))
                                .size(px(16.))
                                .rounded_full()
                                .shadow(vec![inset_ring(
                                    if checked {
                                        colors.ink
                                    } else {
                                        colors.line_strong
                                    },
                                    px(1.),
                                )])
                                .when(checked, |dot| dot.bg(colors.ink))
                                .when(checked, |dot| {
                                    dot.child(div().size(px(8.)).rounded_full().bg(colors.on_ink))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(text::BODY)
                                        .text_color(colors.text)
                                        .child(*label),
                                )
                                .when_some(*description, |text_column, description| {
                                    text_column.child(
                                        div()
                                            .text_size(text::SMALL)
                                            .text_color(colors.text_secondary)
                                            .child(description),
                                    )
                                }),
                        )
                        .on_change(move |checked, _, _, cx| {
                            if checked {
                                page.update(cx, |page, cx| page.choose(section, row, index, cx))
                                    .ok();
                            }
                        })
                }),
        )
        .into_any_element()
}

fn pointer_speed(
    slider: &Entity<SliderState>,
    focus: &FocusHandle,
    focused: bool,
    settings: &UserSettings,
    cx: &App,
) -> AnyElement {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let state = slider.read(cx);
    let (min, max) = (state.min_value(), state.max_value());
    let shown = state.value().end();
    let fraction = ((shown - min) / (max - min)).clamp(0., 1.);
    let thumb = px(14.);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::S3)
        .child(
            Slider::new(slider)
                .track_focus(focus)
                .accessibility_label("Pointer speed")
                .flex()
                .items_center()
                .w(px(200.))
                .h(px(20.))
                .rounded(theme.radius.sm)
                .when(focused, |slider| {
                    slider.shadow(theme.focus_ring(colors.panel))
                })
                .child(
                    SliderTrack::new(slider)
                        .relative()
                        .w_full()
                        .h(px(4.))
                        .rounded(theme.radius.sm)
                        .bg(colors.line_strong)
                        .child(
                            SliderIndicator::new(slider).absolute().size_full().child(
                                div()
                                    .h_full()
                                    .w(relative(fraction))
                                    .rounded(theme.radius.sm)
                                    .bg(colors.ink),
                            ),
                        )
                        .child(
                            SliderThumb::new(slider)
                                .absolute()
                                .top(px(-5.))
                                .left(relative(fraction))
                                .ml(-thumb / 2.)
                                .size(thumb)
                                .rounded_full()
                                .bg(colors.ink)
                                .shadow(vec![inset_ring(colors.panel, px(2.))]),
                        ),
                ),
        )
        .child(
            div()
                .w(px(40.))
                .text_size(text::SMALL)
                .text_color(colors.text_muted)
                .child(format!("{}%", settings.input.pointer_speed)),
        )
        .into_any_element()
}

fn folder(
    section: usize,
    settings: &UserSettings,
    disabled: bool,
    page: &WeakEntity<SettingsPage>,
    cx: &App,
) -> AnyElement {
    let colors = &Theme::get(cx).colors;
    let shown = settings
        .recording
        .destination()
        .map(|folder| folder.display().to_string())
        .unwrap_or_else(|| "No folder".to_owned());
    let choose = page.clone();
    let reset = page.clone();
    div()
        .flex()
        .items_center()
        .gap(space::S2)
        .min_w_0()
        .child(
            div()
                .min_w_0()
                .max_w(px(260.))
                .truncate()
                .text_size(text::SMALL)
                .text_color(colors.text_muted)
                .child(shown),
        )
        .when(settings.recording.folder.is_some(), |row| {
            row.child(
                TextButton::new("folder-default", "Use default", ButtonKind::Ghost)
                    .disabled(disabled)
                    .on_click(move |_, _, cx| {
                        reset
                            .update(cx, |page, cx| {
                                page.save(section, |settings| settings.recording.folder = None, cx)
                            })
                            .ok();
                    }),
            )
        })
        .child(
            TextButton::new("folder-choose", "Choose…", ButtonKind::Secondary)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    choose
                        .update(cx, |page, cx| page.choose_folder(section, cx))
                        .ok();
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        computers::Sample,
        home::{pages::PageId, settings},
        platform::Platform,
        theme::Scheme,
    };

    /// Types `text` in the row titled `title` and leaves the field.
    fn type_in(page: &Entity<SettingsPage>, title: &str, text: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                let (section, row) = page
                    .page
                    .sections
                    .iter()
                    .enumerate()
                    .find_map(|(section, rows)| {
                        rows.rows
                            .iter()
                            .position(|row| row.title == title)
                            .map(|row| (section, row))
                    })
                    .expect("a row with that title");
                let Control::Field { field, .. } = &page.controls[section][row] else {
                    panic!("{title} is not typed");
                };
                field.update(cx, |field, cx| field.show(text.to_owned(), window, cx));
                page.save_typed(section, row, true, cx);
            })
        });
        cx.run_until_parked();
    }

    /// Turns the Access & Security row titled `title` to `on`, as its switch does.
    fn share(page: &Entity<SettingsPage>, title: &str, on: bool, cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            let set = page.read_with(cx, |page, _| {
                page.page
                    .sections
                    .iter()
                    .flat_map(|section| &section.rows)
                    .find_map(|row| match row.kind {
                        RowKind::Sharing { set, .. } if row.title == title => Some(set),
                        _ => None,
                    })
                    .expect("a sharing row with that title")
            });
            Engine::global(cx).update(cx, |engine, cx| engine.change_sharing(set(on), cx));
        });
    }

    #[gpui::test]
    fn a_sharing_switch_changes_only_what_it_names(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
            let permissions = cx.new(|_| Permissions::sample());
            Permissions::set_global(permissions, cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Access).expect("a settings page");
            SettingsPage::new(definition, "Access & Security", window, cx)
        });
        let sharing = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let policy = Engine::global(cx).read(cx).access().expect("read").sharing;
                (policy.view, policy.control, policy.files, policy.terminal)
            })
        };
        assert_eq!(sharing(cx), (true, true, true, true));

        share(&page, "Files", false, cx);
        assert_eq!(sharing(cx), (true, true, false, true));

        share(&page, "Screen viewing and remote control", false, cx);
        assert_eq!(
            sharing(cx),
            (false, false, false, true),
            "viewing and control are one switch"
        );
    }

    #[gpui::test]
    fn access_lists_the_permissions_this_system_asks_for_except_the_microphone(
        cx: &mut TestAppContext,
    ) {
        let definition = settings::page(PageId::Access).expect("a settings page");
        let permissions: Vec<OsPermission> = definition
            .sections
            .iter()
            .flat_map(|section| &section.rows)
            .filter_map(|row| match row.kind {
                RowKind::Permission(permission) => Some(permission),
                _ => None,
            })
            .collect();
        let expected: Vec<OsPermission> = OsPermission::asked_here()
            .iter()
            .copied()
            .filter(|&permission| permission != OsPermission::Microphone)
            .collect();
        assert_eq!(permissions, expected);
        let titles: Vec<_> = definition
            .sections
            .iter()
            .filter_map(|section| section.title)
            .collect();
        assert_eq!(
            titles.contains(&"Permissions on this computer"),
            !expected.is_empty(),
            "a system that asks for nothing has no permissions section"
        );
        cx.run_until_parked();
    }

    #[gpui::test]
    fn terminal_limits_keep_each_computer_within_the_terminals_at_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Terminal).expect("a settings page");
            SettingsPage::new(definition, "Terminal", window, cx)
        });
        let limits = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let terminal = Engine::global(cx).read(cx).kept().expect("read").terminal;
                (terminal.max_sessions, terminal.max_sessions_per_peer)
            })
        };
        let refusal =
            |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.refusals[1].clone());
        assert_eq!(limits(cx), (16, 16));

        type_in(&page, "Per computer", "20", cx);
        assert_eq!(limits(cx), (16, 16));
        assert_eq!(refusal(cx).as_deref(), Some("Enter a value from 1 to 16."));

        type_in(&page, "Terminals at once", "4", cx);
        assert_eq!(
            limits(cx),
            (4, 4),
            "each computer is lowered with the total"
        );
        assert_eq!(refusal(cx), None);

        type_in(&page, "Per computer", "8", cx);
        assert_eq!(limits(cx), (4, 4));
        assert_eq!(
            refusal(cx).as_deref(),
            Some("Enter at most 4, the terminals at once.")
        );
    }

    #[gpui::test]
    fn a_relay_is_added_once_and_removed(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
            let engine = cx.new(|_| Engine::sample(Sample::List));
            Engine::set_global(engine, cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Connection).expect("a settings page");
            SettingsPage::new(definition, "Connection", window, cx)
        });
        // Each relay as the list shows it, with whether it has a token.
        let relays = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let kept = Engine::global(cx).read(cx).kept().cloned().expect("read");
                kept.relays
                    .into_iter()
                    .map(|relay| match relay.token {
                        RelayToken::None => relay.url,
                        RelayToken::Kept | RelayToken::New(_) => format!("{} (token)", relay.url),
                    })
                    .collect::<Vec<_>>()
            })
        };
        let refusal =
            |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.refusals[0].clone());
        let fields = |cx: &mut VisualTestContext| {
            page.read_with(cx, |page, _| {
                let Control::Relay { address, token } = &page.controls[0][1] else {
                    panic!("Add a relay has its address and token");
                };
                (address.clone(), token.clone())
            })
        };
        let typed = |cx: &mut VisualTestContext| {
            let (address, token) = fields(cx);
            cx.update(|_, cx| {
                (
                    address.read(cx).text(cx).to_string(),
                    token.read(cx).text(cx).to_string(),
                )
            })
        };
        let add = |address: &str, token: &str, cx: &mut VisualTestContext| {
            let (address_field, token_field) = fields(cx);
            cx.update(|window, cx| {
                for (field, text) in [(&address_field, address), (&token_field, token)] {
                    field.update(cx, |field, cx| field.replace(text.to_owned(), window, cx));
                }
                page.update(cx, |page, cx| page.add_relay(0, 1, window, cx));
            });
            cx.run_until_parked();
        };
        assert_eq!(relays(cx), ["https://relay.example.net (token)"]);

        add("ftp://relay.example.org", "", cx);
        assert_eq!(
            refusal(cx).as_deref(),
            Some("Enter an HTTPS address, or HTTP for a loopback address.")
        );
        assert_eq!(
            typed(cx).0,
            "ftp://relay.example.org",
            "a refusal keeps what was typed"
        );

        add("https://relay.example.org", "two words", cx);
        assert_eq!(
            refusal(cx).as_deref(),
            Some("Enter the token without spaces.")
        );

        add(" https://relay.example.org ", "s3cret", cx);
        assert_eq!(
            relays(cx),
            [
                "https://relay.example.net (token)",
                "https://relay.example.org (token)"
            ]
        );
        assert_eq!(refusal(cx), None);
        assert_eq!(typed(cx), (String::new(), String::new()));

        add("https://relay.example.org", "", cx);
        assert_eq!(
            refusal(cx).as_deref(),
            Some("This relay is already listed.")
        );

        page.update(cx, |page, cx| {
            page.remove_relay(0, "https://relay.example.net".to_owned(), cx)
        });
        assert_eq!(relays(cx), ["https://relay.example.org (token)"]);
    }

    #[gpui::test]
    fn a_typed_value_is_saved_when_the_setting_takes_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Recording).expect("a settings page");
            SettingsPage::new(definition, "Recording", window, cx)
        });
        let refusals =
            |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.refusals.clone());
        let minutes = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                Settings::global(cx)
                    .read(cx)
                    .get()
                    .recording
                    .file_minutes
                    .get()
            })
        };

        type_in(&page, "File length", "0", cx);
        assert_eq!(minutes(cx), 60);
        assert_eq!(
            refusals(cx)[1].as_deref(),
            Some("Enter a value from 1 to 1440.")
        );

        type_in(&page, "File length", " 90 ", cx);
        assert_eq!(minutes(cx), 90);
        assert_eq!(refusals(cx)[1], None);

        type_in(&page, "File size", "1.25", cx);
        assert_eq!(
            refusals(cx)[1].as_deref(),
            Some("Enter a value from 0.1 to 1024, with at most one decimal place.")
        );
    }
}
