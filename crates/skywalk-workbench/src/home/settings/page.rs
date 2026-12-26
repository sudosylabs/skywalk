// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! A settings page drawn from its [`Page`]: a header, then a centred column of sections whose rows
//! are split by hairlines, with no box around them.
//!
//! Switches and choices save at once. What is typed is saved after a pause, on Enter or when
//! the field loses focus; a value the setting refuses is not saved, and its section says why.
//! The page follows [`Settings`], so a change made elsewhere shows here too. A page with rows
//! the engine or the system keeps follows [`Engine`] or [`Permissions`] as well; their switches
//! change the engine at once, and a permission's button asks the system.

mod edit;
mod relays;

pub use self::relays::{Dismiss as DismissRelaySheet, KEY_CONTEXT as RELAY_SHEET_KEY_CONTEXT};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};

use skywalk_app::{OsPermission, OsPermissionStatus};

use self::edit::FieldEdit;
use super::{ChoiceStyle, FieldKind, MediaKind, Page, Row, RowKind, Section};
use crate::{
    engine::{Engine, Shells},
    home::PanelHeader,
    language::messages,
    permissions::Permissions,
    settings::{Settings, UserSettings},
    sign_in::{self, SignIn},
    theme::{Theme, inset_ring, space, text},
    ui::{
        ButtonKind, Dropdown, DropdownChanged, Segmented, TextButton, Toggle, Tone, presence_dot,
    },
};

/// The widest the settings column grows; wider windows centre it.
const COLUMN: gpui_kit::Pixels = px(680.);

/// A row in the page definition. Sections and rows stay in order for the page's lifetime.
#[derive(Clone, Copy)]
struct RowId {
    section: usize,
    row: usize,
}

/// A row's control that keeps state between renders.
enum Control {
    None,
    List(Entity<Dropdown>),
    Field(FieldEdit),
}

pub struct SettingsPage {
    title: SharedString,
    page: Page,
    controls: Vec<Vec<Control>>,
    /// Why a section's last change was not saved.
    refusals: Vec<Option<SharedString>>,
    /// Whether Skywalk starts at sign-in, read when a row shows it and when the window comes
    /// back to the front, since it is changed in System Settings too.
    sign_in: Option<SignIn>,
    /// The relay selected in the Connection page's list, by its address.
    selected_relay: Option<String>,
    /// The sheet adding a relay, while it is open, and what had focus before it.
    relay_sheet: Option<Entity<relays::RelaySheet>>,
    relay_return_focus: Option<FocusHandle>,
    _relay_sheet: Option<Subscription>,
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
        title: SharedString,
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
        if rows().any(|row| matches!(row.kind, RowKind::Sharing { .. }))
            && let Some(hosting) = crate::hosting::Hosting::global(cx)
        {
            subscriptions.push(cx.observe(&hosting, |_, _, cx| cx.notify()));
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
                            Self::control(RowId { section, row }, definition, window, cx);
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
            selected_relay: None,
            relay_sheet: None,
            relay_return_focus: None,
            _relay_sheet: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.show_settings(window, cx);
        this
    }

    fn control(
        position: RowId,
        definition: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Control, Vec<Subscription>) {
        let RowId { section, row } = position;
        match &definition.kind {
            RowKind::Choice {
                style: ChoiceStyle::List,
                options,
                ..
            } => {
                let list = cx.new(|cx| {
                    Dropdown::new(
                        format!("list-{section}-{row}"),
                        (definition.title)(messages(cx)),
                        options
                            .iter()
                            .map(|(label, _)| label(messages(cx)))
                            .collect::<Vec<_>>(),
                        cx,
                    )
                });
                let subscription =
                    cx.subscribe(&list, move |this, _, DropdownChanged(index), cx| {
                        this.choose(section, row, *index, cx);
                    });
                (Control::List(list), vec![subscription])
            }
            RowKind::Media(kind) => {
                let kind = *kind;
                let list = cx.new(|cx| {
                    Dropdown::new(
                        format!("list-{section}-{row}"),
                        (definition.title)(messages(cx)),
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
                        (definition.title)(messages(cx)),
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
            RowKind::Number { unit, .. } => FieldEdit::control(
                position,
                (definition.title)(messages(cx)),
                FieldKind::Number(*unit),
                window,
                cx,
            ),
            RowKind::KeptField { field, .. } => FieldEdit::control(
                position,
                (definition.title)(messages(cx)),
                *field,
                window,
                cx,
            ),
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
                    (Control::Field(FieldEdit { field, .. }), RowKind::Number { get, .. }) => {
                        let value = get(&settings);
                        field.update(cx, |field, cx| {
                            field.show(value, window, cx);
                            field.set_disabled(disabled, cx);
                        });
                    }
                    (Control::List(list), RowKind::Media(kind)) => {
                        let shown = media
                            .as_ref()
                            .map(|media| kind.list(media, &settings, messages(cx)));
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
                        let options = shell_options(shells.as_ref(), cx);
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
                        Control::Field(FieldEdit { field, .. }),
                        RowKind::KeptField {
                            field: kind, get, ..
                        },
                    ) => {
                        let value = kept.as_ref().map(|kept| get(kept)).unwrap_or_default();
                        let placeholder = match kind {
                            FieldKind::ComputerName => kept
                                .as_ref()
                                .and_then(|kept| kept.system_name.clone())
                                .unwrap_or_default(),
                            FieldKind::Number(_) => String::new(),
                        };
                        field.update(cx, |field, cx| {
                            field.show(value, window, cx);
                            field.set_placeholder(placeholder, window, cx);
                            field.set_disabled(kept.is_none(), cx);
                        });
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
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
                this.refusals[section] = (!changed).then(|| {
                    messages(cx)
                        .settings_control_start_at_sign_in_failed()
                        .into()
                });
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

    fn choose_folder(&mut self, section: usize, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(messages(cx).settings_control_choose_folder().into()),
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

/// Whether a row shows: the list of the person's own relays only while there are some.
fn is_shown(row: &Row, cx: &App) -> bool {
    match row.kind {
        RowKind::Relays => Engine::global(cx)
            .read(cx)
            .kept()
            .is_some_and(|kept| !kept.relays.is_empty()),
        _ => true,
    }
}

fn is_enabled(row: &Row, settings: &UserSettings) -> bool {
    row.enabled.is_none_or(|enabled| enabled(settings))
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let radius = theme.radius.lg;
        let store = Settings::global(cx);
        let unreadable = store
            .read(cx)
            .error()
            .map(|error| error.message(messages(cx)));
        let settings = store.read(cx).get().clone();
        let page = cx.entity().downgrade();
        let sections: Vec<AnyElement> = (0..self.page.sections.len())
            .map(|section| self.render_section(section, &settings, unreadable.is_some(), &page, cx))
            .collect();
        let sheet = self.relay_sheet.clone();
        let content = div()
            .id("settings-content")
            .flex()
            .flex_col()
            .size_full()
            // Under a sheet, the page is hidden from assistive technology as it is from the pointer.
            .when(sheet.is_some(), |content| {
                content
                    .role(gpui_kit::Role::Group)
                    .a11y_synthetic_children(|tree| tree.parent_node().set_hidden())
            })
            .child(PanelHeader::new(self.title.clone()))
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
                            .w_full()
                            .max_w(COLUMN)
                            .mx_auto()
                            .pt(space::S5)
                            .px(space::S5)
                            .pb(space::S6)
                            .when_some(self.page.description, |content, description| {
                                content.child(
                                    div()
                                        .text_size(text::BODY)
                                        .text_color(colors.text_muted)
                                        .child(description(messages(cx))),
                                )
                            })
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
            );
        div()
            .id("settings-page")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .child(content)
            .children(sheet)
    }
}

impl SettingsPage {
    fn render_section(
        &self,
        index: usize,
        settings: &UserSettings,
        locked: bool,
        page: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let colors = &Theme::get(cx).colors;
        let section = &self.page.sections[index];
        let status = self.refusals[index]
            .clone()
            .map(|refusal| (refusal, colors.danger))
            .or_else(|| {
                engine_unread(section, cx)
                    .or_else(|| relays_wait(section, cx))
                    .or_else(|| hosting_note(section, cx))
                    .map(|status| (status.into(), colors.text_faint))
            });
        // Each row, and whether a hairline sets it apart from the one before: the relay list
        // belongs to the choice above it.
        let rows: Vec<(bool, AnyElement)> = section
            .rows
            .iter()
            .enumerate()
            .filter(|(_, definition)| is_shown(definition, cx))
            .map(|(row, definition)| {
                let disabled = locked || !is_enabled(definition, settings);
                let position = RowId {
                    section: index,
                    row,
                };
                let apart = !matches!(definition.kind, RowKind::Relays);
                let element = self.render_row(position, definition, settings, disabled, page, cx);
                (apart, element)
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
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title(messages(cx))),
                )
            })
            .when_some(section.description, |section, description| {
                section.child(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_muted)
                        .child(description(messages(cx))),
                )
            })
            .when(!rows.is_empty(), |section| {
                section.child(
                    div()
                        .flex()
                        .flex_col()
                        .children(rows.into_iter().enumerate().map(|(row, (apart, element))| {
                            div()
                                .when(row > 0 && apart, |row| {
                                    row.border_t_1().border_color(colors.line)
                                })
                                .child(element)
                        })),
                )
            })
            .when_some(status, |section, (status, color)| {
                section.child(
                    div()
                        .id(SharedString::from(format!("section-status-{index}")))
                        .role(gpui_kit::Role::Status)
                        .text_size(text::SMALL)
                        .text_color(color)
                        .child(status),
                )
            })
            .into_any_element()
    }

    fn render_row(
        &self,
        position: RowId,
        definition: &Row,
        settings: &UserSettings,
        disabled: bool,
        page: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let colors = &Theme::get(cx).colors;
        let RowId { section, row } = position;
        // A list says what its chosen option does under the row's title.
        let chosen = match &definition.kind {
            RowKind::Choice {
                style: ChoiceStyle::List,
                options,
                get,
                ..
            } => options.get(get(settings)).and_then(|(_, line)| *line),
            _ => None,
        };
        let label = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .max_w(px(420.))
            .gap(px(3.))
            .child(
                div()
                    .text_size(text::BODY)
                    .text_color(if disabled {
                        colors.text_muted
                    } else {
                        colors.text
                    })
                    .child((definition.title)(messages(cx))),
            )
            .children(definition.help.into_iter().chain(chosen).map(|line| {
                div()
                    .text_size(text::SMALL)
                    .text_color(colors.text_muted)
                    .child(line(messages(cx)))
            }))
            // Why the sign-in switch can't do what it shows, beside the switch it is about.
            .when_some(
                matches!(definition.kind, RowKind::SignIn)
                    .then(|| self.sign_in_note(cx))
                    .flatten(),
                |label, note| {
                    label.child(
                        div()
                            .id("sign-in-note")
                            .role(gpui_kit::Role::Status)
                            .text_size(text::SMALL)
                            .text_color(colors.text_muted)
                            .child(note),
                    )
                },
            );
        let id = format!("row-{section}-{row}");
        let control: Option<AnyElement> = match (&definition.kind, &self.controls[section][row]) {
            (RowKind::Switch { get, .. }, _) => {
                let page = page.clone();
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        (definition.title)(messages(cx)),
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
                        (definition.title)(messages(cx)),
                        options.iter().map(|(label, _)| label(messages(cx))),
                        get(settings),
                    )
                    .on_change(move |index, _, cx| {
                        page.update(cx, |page, cx| page.choose(section, row, index, cx))
                            .ok();
                    })
                    .into_any_element(),
                )
            }
            (RowKind::Choice { .. }, Control::List(list)) => Some(list.clone().into_any_element()),
            (RowKind::Number { .. }, Control::Field(FieldEdit { field, .. })) => {
                Some(field.clone().into_any_element())
            }
            (RowKind::RecordingFolder, _) => Some(folder(section, settings, disabled, page, cx)),
            // Even if the native adapter failed during this launch, keep an
            // existing grant revocable.
            (RowKind::Sharing { get, supported, .. }, _)
                if !supported(Engine::global(cx).read(cx))
                    && Engine::global(cx)
                        .read(cx)
                        .access()
                        .is_some_and(|access| !get(&access.sharing)) =>
            {
                Some(
                    div()
                        .text_size(text::SMALL)
                        .text_color(colors.text_muted)
                        .child(messages(cx).settings_control_unsupported())
                        .into_any_element(),
                )
            }
            (RowKind::Sharing { get, set, .. }, _) => {
                let access = Engine::global(cx).read(cx).access().copied();
                let set = *set;
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        (definition.title)(messages(cx)),
                        access.is_some_and(|access| get(&access.sharing)),
                    )
                    .disabled(access.is_none() || Engine::global(cx).read(cx).access_pending())
                    .on_change(move |on, _, cx| {
                        let update = set(on);
                        // A paired computer never makes this computer's system ask; turning
                        // the sharing on here is when it does.
                        Permissions::global(cx).update(cx, |permissions, _| {
                            for permission in crate::permissions::needed_for(&update) {
                                permissions.ask_if_unasked(permission);
                            }
                        });
                        Engine::global(cx)
                            .update(cx, |engine, cx| engine.change_sharing(update, cx));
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
                            .child(messages(cx).settings_control_unsupported())
                            .into_any_element(),
                    ),
                    _ => {
                        let set = *set;
                        Some(
                            Toggle::new(
                                SharedString::from(id.clone()),
                                (definition.title)(messages(cx)),
                                access.is_some_and(|access| get(&access.remote_actions)),
                            )
                            .disabled(
                                access.is_none() || Engine::global(cx).read(cx).access_pending(),
                            )
                            .on_change(move |on, _, cx| {
                                Engine::global(cx).update(cx, |engine, cx| {
                                    engine.set_remote_action(set, on, cx);
                                });
                            })
                            .into_any_element(),
                        )
                    }
                }
            }
            (RowKind::Permission(permission), _) => permission_status(&id, *permission, cx),
            (RowKind::Command { label, run }, _) => {
                let run = *run;
                Some(
                    TextButton::new(
                        SharedString::from(id.clone()),
                        label(messages(cx)),
                        ButtonKind::Secondary,
                    )
                    .disabled(disabled)
                    .on_click(move |_, window, cx| run(window, cx))
                    .into_any_element(),
                )
            }
            (RowKind::Hosting, _) => Some(
                Toggle::new(
                    SharedString::from(id.clone()),
                    (definition.title)(messages(cx)),
                    Settings::global(cx).read(cx).wants_hosting(),
                )
                .disabled(disabled)
                .on_change(|on, _, cx| {
                    Settings::global(cx).update(cx, |settings, cx| settings.set_hosting(on, cx));
                })
                .into_any_element(),
            ),
            (RowKind::SignIn, _) => {
                let state = self.sign_in.unwrap_or(SignIn::Unsupported);
                let page = page.clone();
                Some(
                    Toggle::new(
                        SharedString::from(id.clone()),
                        (definition.title)(messages(cx)),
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
                        (definition.title)(messages(cx)),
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
            (RowKind::KeptField { .. }, Control::Field(FieldEdit { field, .. })) => {
                Some(field.clone().into_any_element())
            }
            (RowKind::Shell | RowKind::Media(_), Control::List(list)) => {
                Some(list.clone().into_any_element())
            }
            (RowKind::RelayMode, _) => {
                return relays::mode(&id, section, page.clone(), cx);
            }
            (RowKind::Relays, _) => {
                return relays::list(
                    &id,
                    section,
                    self.selected_relay.as_deref(),
                    page.clone(),
                    cx,
                );
            }
            (RowKind::Routes, _) => return relays::routes(cx),
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::S5)
            .py(space::S3)
            .child(label)
            .children(control)
            .into_any_element()
    }
}

/// Why a section of what the engine keeps shows nothing yet; `None` once it does, and for
/// other sections.
fn engine_unread(section: &Section, cx: &App) -> Option<String> {
    if !section.rows.iter().any(|row| row.kind.reads_engine()) {
        return None;
    }
    let engine = Engine::global(cx).read(cx);
    let shares = section.rows.iter().any(|row| row.kind.reads_access());
    if engine.access().is_some() && engine.kept().is_some() {
        shares
            .then(|| engine.access_notice(cx))
            .flatten()
            .or_else(|| {
                (section
                    .rows
                    .iter()
                    .any(|row| matches!(row.kind, RowKind::Sharing { .. }))
                    && crate::hosting::Hosting::global(cx)
                        .is_some_and(|hosting| hosting.read(cx).needs_restart()))
                .then(|| messages(cx).settings_control_screen_ended())
            })
    } else if engine.has_failed() {
        Some(if shares {
            messages(cx).settings_control_sharing_unavailable()
        } else {
            messages(cx).settings_control_settings_unavailable()
        })
    } else if shares {
        Some(messages(cx).settings_control_reading_sharing())
    } else {
        Some(messages(cx).settings_control_reading_settings())
    }
}

impl SettingsPage {
    /// What keeps the sign-in switch from doing what it shows, written under it.
    fn sign_in_note(&self, cx: &App) -> Option<String> {
        match self.sign_in? {
            SignIn::AwaitingApproval => Some(messages(cx).settings_control_allow_login_item()),
            SignIn::Unsupported => Some(messages(cx).settings_control_install_to_start()),
            SignIn::On | SignIn::Off => None,
        }
    }
}

/// Why this computer could not start accepting connections, under the section that turns
/// them on.
fn hosting_note(section: &Section, cx: &App) -> Option<String> {
    let hosts = section
        .rows
        .iter()
        .any(|row| matches!(row.kind, RowKind::Hosting));
    if !hosts {
        return None;
    }
    let error = Settings::global(cx).read(cx).hosting_error()?;
    Some(error.message(messages(cx)))
}

/// That changed relays are used once Skywalk restarts, under the section that lists them.
fn relays_wait(section: &Section, cx: &App) -> Option<String> {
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
    waits.then_some(messages(cx).settings_control_restart_relays())
}

/// The options of the shell list: Automatic, naming its shell, then each shell.
fn shell_options(shells: Option<&Shells>, cx: &App) -> Vec<SharedString> {
    let Some(shells) = shells else {
        return Vec::new();
    };
    let automatic = match shells.automatic() {
        Some(shell) => messages(cx)
            .settings_automatic_shell(shell.label.as_ref())
            .into(),
        None => messages(cx).settings_automatic().into(),
    };
    std::iter::once(automatic)
        .chain(shells.shells.iter().map(|shell| shell.label.clone()))
        .collect()
}

/// What the system says of `permission`, and the button that asks for it.
fn permission_status(id: &str, permission: OsPermission, cx: &App) -> Option<AnyElement> {
    let colors = &Theme::get(cx).colors;
    let status = Permissions::global(cx).read(cx).status(permission)?;
    let (tone, label, action) = match status {
        OsPermissionStatus::Allowed => (Tone::Ok, messages(cx).settings_control_allowed(), None),
        OsPermissionStatus::NotAllowed => (
            Tone::Waiting,
            messages(cx).settings_control_not_allowed(),
            Some(messages(cx).settings_control_open_system_settings()),
        ),
        OsPermissionStatus::NotRequested => (
            Tone::Idle,
            messages(cx).settings_control_not_requested(),
            Some(messages(cx).settings_control_request_access()),
        ),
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
        .unwrap_or_else(|| messages(cx).settings_control_no_folder());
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
                TextButton::new(
                    "folder-default",
                    messages(cx).settings_control_use_default(),
                    ButtonKind::Ghost,
                )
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
            TextButton::new(
                "folder-choose",
                messages(cx).settings_control_choose(),
                ButtonKind::Secondary,
            )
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
    use std::time::Duration;

    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        computers::Sample,
        home::{pages::PageId, settings},
        platform::Platform,
        theme::Scheme,
    };

    fn field_position(page: &SettingsPage, title: &str, cx: &App) -> RowId {
        page.page
            .sections
            .iter()
            .enumerate()
            .find_map(|(section, rows)| {
                rows.rows
                    .iter()
                    .position(|row| (row.title)(messages(cx)) == title)
                    .map(|row| RowId { section, row })
            })
            .expect("a row with that title")
    }

    /// Types `text` in the row titled `title` and leaves the field.
    fn type_in(page: &Entity<SettingsPage>, title: &str, text: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                let position = field_position(page, title, cx);
                let RowId { section, row } = position;
                let Control::Field(FieldEdit { field, .. }) = &page.controls[section][row] else {
                    panic!("{title} is not typed");
                };
                field.update(cx, |field, cx| field.show(text.to_owned(), window, cx));
                page.save_typed(position, true, cx);
            })
        });
        cx.run_until_parked();
    }

    /// Turns the Access & Security row titled `title` to `on`, as its switch does.
    fn share(page: &Entity<SettingsPage>, title: &str, on: bool, cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            let set = page.read_with(cx, |page, cx| {
                page.page
                    .sections
                    .iter()
                    .flat_map(|section| &section.rows)
                    .find_map(|row| match row.kind {
                        RowKind::Sharing { set, .. } if (row.title)(messages(cx)) == title => {
                            Some(set)
                        }
                        _ => None,
                    })
                    .expect("a sharing row with that title")
            });
            Engine::global(cx).update(cx, |engine, cx| engine.change_sharing(set(on), cx));
        });
    }

    #[gpui::test]
    fn mouse_settings_only_offer_changes_that_reach_the_remote_desktop(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Keyboard).expect("a settings page");
            SettingsPage::new(definition, "Keyboard & Mouse".into(), window, cx)
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let controls = gpui_kit::base::test_support::snapshots(window);
            assert!(
                !controls
                    .iter()
                    .any(|control| control.label() == Some("Pointer speed"))
            );
            assert!(controls.iter().any(|control| control.label()
                == Some(messages(cx).settings_reverse_scrolling().as_str())));
        });
    }

    #[gpui::test]
    fn choosing_high_contrast_saves_it_from_appearance(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::General).expect("a settings page");
            let appearance = definition
                .sections
                .into_iter()
                .find(|section| {
                    section
                        .rows
                        .iter()
                        .any(|row| (row.title)(messages(cx)) == "Theme")
                })
                .expect("General includes the appearance section");
            SettingsPage::new(
                Page {
                    description: None,
                    sections: vec![appearance],
                },
                "Appearance".into(),
                window,
                cx,
            )
        });
        cx.update(|_, cx| {
            page.update(cx, |page, cx| {
                let RowId { section, row } = field_position(page, "Theme", cx);
                let RowKind::Choice { options, .. } = &page.page.sections[section].rows[row].kind
                else {
                    panic!("theme choices");
                };
                let choice = options
                    .iter()
                    .position(|(label, _)| label(messages(cx)) == "High contrast")
                    .expect("visible high contrast option");
                page.choose(section, row, choice, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                Settings::global(cx).read(cx).get().appearance.theme,
                crate::settings::model::Theme::HighContrast
            );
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
            SettingsPage::new(definition, "Access & Security".into(), window, cx)
        });
        let sharing = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let policy = Engine::global(cx).read(cx).access().expect("read").sharing;
                (policy.view, policy.control, policy.files, policy.terminal)
            })
        };
        assert_eq!(sharing(cx), (true, true, true, true));

        let clipboard = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                Engine::global(cx)
                    .read(cx)
                    .access()
                    .expect("read")
                    .sharing
                    .clipboard
            })
        };
        assert!(!clipboard(cx));
        share(&page, "Clipboard", true, cx);
        assert!(clipboard(cx));
        assert_eq!(sharing(cx), (true, true, true, true));
        share(&page, "Clipboard", false, cx);
        assert!(!clipboard(cx));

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
        cx.update(crate::language::english);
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
            .filter_map(|section| {
                section
                    .title
                    .map(|label| cx.update(|cx| label(messages(cx))))
            })
            .collect();
        assert_eq!(
            titles
                .iter()
                .any(|title| title == "Permissions on this computer"),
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
            SettingsPage::new(definition, "Terminal".into(), window, cx)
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
        assert_eq!(
            refusal(cx).as_deref(),
            Some("Enter a value from \u{2068}1\u{2069} to \u{2068}16\u{2069}.")
        );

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
            Some("Enter at most \u{2068}4\u{2069}, the terminals at once.")
        );
    }

    #[gpui::test]
    fn a_typed_value_is_saved_when_the_setting_takes_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            Settings::set_for_test(cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Recording).expect("a settings page");
            SettingsPage::new(definition, "Recording".into(), window, cx)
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
            Some("Enter a value from \u{2068}1\u{2069} to \u{2068}1440\u{2069}.")
        );

        type_in(&page, "File length", " 90 ", cx);
        assert_eq!(minutes(cx), 90);
        assert_eq!(refusals(cx)[1], None);

        type_in(&page, "File size", "1.25", cx);
        assert_eq!(
            refusals(cx)[1].as_deref(),
            Some(
                "Enter a value from \u{2068}0.1\u{2069} to \u{2068}1024\u{2069}, with at most one decimal place."
            )
        );
    }

    #[gpui::test]
    fn pressing_enter_saves_the_latest_draft_before_its_timer(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().expect("a temporary settings profile");
        let path = folder.path().join("settings.json");
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            let store = cx.new(|_| Settings::load(path.clone()));
            Settings::set_global(store, cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            let definition = settings::page(PageId::Recording).expect("a settings page");
            SettingsPage::new(definition, "Recording".into(), window, cx)
        });
        let field = cx.update(|window, cx| {
            let RowId { section, row } = field_position(page.read(cx), "File length", cx);
            let Control::Field(edit) = &page.read(cx).controls[section][row] else {
                panic!("file length takes typed input");
            };
            let field = edit.field.clone();
            field.update(cx, |field, cx| {
                field.replace("", window, cx);
                field.focus(window, cx);
            });
            field
        });
        cx.simulate_input("9");
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.simulate_input("0");
        let draft = cx.update(|_, cx| field.read(cx).text(cx));
        assert_eq!(draft.as_ref(), "90", "both keystrokes reach the field");
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        let saved_minutes = || {
            Settings::load(path.clone())
                .get()
                .recording
                .file_minutes
                .get()
        };
        assert_eq!(saved_minutes(), 60, "the newer edit restarts the delay");

        cx.simulate_keystrokes("enter");
        assert_eq!(
            saved_minutes(),
            90,
            "Enter saves the newer value immediately"
        );
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        assert_eq!(saved_minutes(), 90, "the old timer cannot change the value");
    }
}
