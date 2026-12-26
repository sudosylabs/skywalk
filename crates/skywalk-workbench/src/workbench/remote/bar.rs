// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The session bar over a live desktop, and what sits around it.
//!
//! The bar names the computer and whether this one controls it, then holds the picture's
//! size, the display shown, sound, privacy mode, a More menu and full screen. It shows when
//! the desktop goes live, then steps aside until the pointer reaches the top edge; it stays
//! while the pointer is on it or on what is wrong beside it, while one of its menus is open, while the picture doesn't have the keyboard, and while
//! this computer only views. What is wrong with the picture shows beside it whatever the
//! bar does, and opens the picture's details. Under it, a notice says what became of a
//! command for a few seconds; at the bottom left a hint says how keys are typed and which
//! keys reach the bar. On the bar the arrow keys move between its controls, and Escape gives
//! the keyboard back to the picture.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window,
    accesskit::{Role, Toggled},
    base::{Button, Toolbar},
    div,
    prelude::FluentBuilder,
    px,
};
use skywalk_app::FfiSystemAction;

use super::RemoteTab;
use crate::language::messages;
use crate::{
    desktop::{Privacy, SystemRequest},
    diagnostics,
    icons::Icon,
    platform::Platform,
    settings::{
        Settings,
        model::{Choice, PictureSize, Typing},
    },
    theme::{Theme, size, space, text},
    ui::{IconButton, Menu, MenuEntry, MenuItem, Tone, Trigger, presence_dot},
};

/// The key context of the session bar.
pub const BAR_KEY_CONTEXT: &str = "RemoteBar";

/// How close to the top edge the pointer brings the bar back.
const TOP_EDGE: Pixels = px(48.);
/// How long the bar stays once the desktop goes live.
const FIRST_SHOWN: Duration = Duration::from_secs(3);
const DETAILS_WIDTH: Pixels = px(260.);

pub(super) struct Bar {
    near_top: bool,
    /// Whether the pointer is on the bar or on the condition beside it. Both hide the stage
    /// from the pointer, so the stage alone would take the pointer for gone and hide them.
    over_bar: bool,
    over_condition: bool,
    revealed: bool,
    reveal: Option<Task<()>>,
    pub(super) details: bool,
    picture_menu: Entity<Menu>,
    display_menu: Entity<Menu>,
    more_menu: Entity<Menu>,
}

impl Bar {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<RemoteTab>,
    ) -> (Self, Vec<Subscription>) {
        let tab = cx.weak_entity();
        let picture_label = {
            let tab = tab.clone();
            Rc::new(move |cx: &App| -> SharedString {
                tab.upgrade()
                    .map(|tab| (tab.read(cx).picture_size.label())(messages(cx)).into())
                    .unwrap_or_default()
            })
        };
        let picture_menu = cx.new(|cx| {
            let tab = tab.clone();
            Menu::new(
                "remote-picture-size",
                messages(cx).settings_picture_size(),
                Trigger::Text(picture_label),
                move |cx| picture_entries(&tab, cx),
                cx,
            )
        });
        let display_menu = cx.new(|cx| {
            let tab = tab.clone();
            Menu::new(
                "remote-display",
                messages(cx).remote_display_label(),
                Trigger::Icon(Icon::Display),
                move |cx| display_entries(&tab, cx),
                cx,
            )
        });
        let more_menu = cx.new(|cx| {
            let tab = tab.clone();
            Menu::new(
                "remote-more",
                messages(cx).remote_more_label(),
                Trigger::Icon(Icon::More),
                move |cx| more_entries(&tab, cx),
                cx,
            )
        });
        let subscriptions = [&picture_menu, &display_menu, &more_menu]
            .map(|menu| cx.observe_in(menu, window, |_, _, _, cx| cx.notify()))
            .into();
        let bar = Self {
            near_top: false,
            over_bar: false,
            over_condition: false,
            revealed: false,
            reveal: None,
            details: false,
            picture_menu,
            display_menu,
            more_menu,
        };
        (bar, subscriptions)
    }

    /// Shows the bar for a moment, as when the desktop goes live.
    pub(super) fn reveal(&mut self, cx: &mut Context<RemoteTab>) {
        // A bar that went with the last desktop never heard the pointer leave it.
        self.over_bar = false;
        self.over_condition = false;
        self.revealed = true;
        self.reveal = Some(cx.spawn(async move |tab, cx| {
            cx.background_executor().timer(FIRST_SHOWN).await;
            tab.update(cx, |tab, cx| {
                tab.bar.revealed = false;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Follows the pointer `from_top` below the tab's top edge.
    pub(super) fn pointer_at(&mut self, from_top: Pixels, cx: &mut Context<RemoteTab>) {
        let near_top = from_top < TOP_EDGE;
        if near_top != self.near_top {
            self.near_top = near_top;
            cx.notify();
        }
    }

    /// Puts the keyboard on the bar's first control, the picture's size.
    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<RemoteTab>) {
        self.picture_menu
            .update(cx, |menu, cx| menu.focus(window, cx));
    }

    /// Opens the More menu once the tab is done updating, since the menu reads the tab.
    pub(super) fn open_more(&mut self, window: &mut Window, cx: &mut Context<RemoteTab>) {
        let menu = self.more_menu.clone();
        window.defer(cx, move |window, cx| {
            menu.update(cx, |menu, cx| menu.toggle(window, cx));
        });
    }

    fn menu_open(&self, cx: &App) -> bool {
        [&self.picture_menu, &self.display_menu, &self.more_menu]
            .iter()
            .any(|menu| menu.read(cx).is_open())
    }
}

/// Runs `change` on the tab, if it is still open.
fn on_tab(
    tab: &gpui_kit::WeakEntity<RemoteTab>,
    change: impl Fn(&mut RemoteTab, &mut Window, &mut Context<RemoteTab>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let tab = tab.clone();
    move |window, cx| {
        tab.update(cx, |tab, cx| change(tab, window, cx)).ok();
    }
}

fn picture_entries(tab: &gpui_kit::WeakEntity<RemoteTab>, cx: &App) -> Vec<MenuEntry> {
    let Some(current) = tab.upgrade().map(|tab| tab.read(cx).picture_size) else {
        return Vec::new();
    };
    PictureSize::ALL
        .iter()
        .map(|&choice| {
            MenuItem::new(
                (choice.label())(messages(cx)),
                on_tab(tab, move |tab, _, cx| {
                    tab.picture_size = choice;
                    cx.notify();
                }),
            )
            .checked(choice == current)
            .into_entry()
        })
        .collect()
}

fn display_entries(tab: &gpui_kit::WeakEntity<RemoteTab>, cx: &App) -> Vec<MenuEntry> {
    let Some(tab_entity) = tab.upgrade() else {
        return Vec::new();
    };
    let shown = tab_entity
        .read(cx)
        .display
        .as_ref()
        .map(|(display, _)| display.id);
    let session = tab_entity.read(cx).session.read(cx);
    session
        .displays()
        .iter()
        .enumerate()
        .map(|(index, display)| {
            let id = display.id;
            MenuItem::new(
                messages(cx).remote_display_number((index + 1).to_string()),
                on_tab(tab, move |tab, _, cx| {
                    tab.session
                        .update(cx, |session, cx| session.show_display(id, cx));
                }),
            )
            .detail(format!("{} × {}", display.width, display.height))
            .checked(Some(id) == shown)
            .into_entry()
        })
        .collect()
}

fn more_entries(tab: &gpui_kit::WeakEntity<RemoteTab>, cx: &App) -> Vec<MenuEntry> {
    let Some(tab_entity) = tab.upgrade() else {
        return Vec::new();
    };
    let this = tab_entity.read(cx);
    let session = this.session.read(cx);
    let typing = RemoteTab::typing(cx);
    let mut entries = vec![
        MenuItem::new(
            match this.bar.details {
                true => messages(cx).remote_hide_details(),
                false => messages(cx).remote_show_details(),
            },
            on_tab(tab, |tab, _, cx| {
                tab.bar.details = !tab.bar.details;
                cx.notify();
            }),
        )
        .into_entry(),
        MenuItem::new(
            match session.muted() {
                true => messages(cx).remote_unmute(),
                false => messages(cx).remote_mute(),
            },
            on_tab(tab, |tab, _, cx| tab.toggle_sound(cx)),
        )
        .into_entry(),
        MenuEntry::Separator,
        MenuItem::new(
            messages(cx).clipboard_send(),
            on_tab(tab, |tab, _, cx| {
                tab.session
                    .update(cx, |session, cx| session.send_clipboard(cx));
            }),
        )
        .disabled(!session.can_send_clipboard())
        .into_entry(),
        MenuItem::new(
            messages(cx).clipboard_copy_from(session.device().name.as_ref()),
            on_tab(tab, |tab, _, cx| {
                tab.session
                    .update(cx, |session, cx| session.copy_clipboard(cx));
            }),
        )
        .disabled(!session.can_copy_clipboard())
        .into_entry(),
        MenuEntry::Separator,
        MenuEntry::Heading(messages(cx).settings_typing().into()),
    ];
    for &choice in Typing::ALL {
        let translate = choice == Typing::TranslateShortcuts;
        let mut item = MenuItem::new(
            (choice.label())(messages(cx)),
            on_tab(tab, move |tab, _, cx| tab.set_typing(choice, cx)),
        )
        .checked(choice == typing);
        if translate {
            item = item
                .detail("Linux · X11")
                .disabled(!session.translates_shortcuts());
        }
        entries.push(item.into_entry());
    }
    if session.keyboards_differ() {
        let swapped = session.swapped();
        entries.push(
            MenuItem::new(
                messages(cx).remote_swap(),
                on_tab(tab, move |tab, _, cx| {
                    tab.session
                        .update(cx, |session, cx| session.set_swapped(!swapped, cx));
                }),
            )
            .checked(swapped)
            .into_entry(),
        );
    }
    let asking = session.asking();
    entries.extend([
        MenuEntry::Separator,
        MenuItem::new(
            messages(cx).remote_lock(),
            on_tab(tab, |tab, _, cx| {
                tab.session.update(cx, |session, cx| {
                    session.ask(SystemRequest::Action(FfiSystemAction::Lock), cx)
                });
            }),
        )
        .disabled(asking)
        .into_entry(),
        MenuItem::new(
            messages(cx).remote_power_menu(),
            on_tab(tab, |tab, window, cx| tab.confirm_power(window, cx)),
        )
        .disabled(asking)
        .into_entry(),
        MenuEntry::Separator,
        MenuItem::new(messages(cx).files_open(), {
            let device = this.device.clone();
            move |window, cx| {
                if let Some(Some(workbench)) = window.root::<crate::workbench::Workbench>() {
                    let tabs = workbench.read(cx).tabs().clone();
                    crate::workbench::files::show(&tabs, device.clone(), window, cx);
                }
            }
        })
        .into_entry(),
        MenuItem::new(messages(cx).menu_export_diagnostics(), diagnostics::export).into_entry(),
        MenuItem::new(
            messages(cx).menu_open_logs_folder(),
            diagnostics::open_logs_folder,
        )
        .into_entry(),
        MenuEntry::Separator,
        MenuItem::new(
            messages(cx).desktop_disconnect(),
            on_tab(tab, |tab, _, cx| {
                tab.session.update(cx, |session, cx| session.disconnect(cx));
            }),
        )
        .danger()
        .into_entry(),
    ]);
    entries
}

impl RemoteTab {
    fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        self.session
            .update(cx, |session, cx| session.toggle_sound(cx));
    }

    fn toggle_privacy(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| {
            let on = session.privacy() == Privacy::Off;
            session.ask(SystemRequest::Privacy(on), cx)
        });
    }

    /// Changes how keys are typed, for every computer: it is a setting.
    fn set_typing(&mut self, typing: Typing, cx: &mut Context<Self>) {
        let saved = Settings::global(cx).update(cx, |settings, cx| {
            settings.update(move |settings| settings.input.typing = typing, cx)
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = saved.await {
                this.update(cx, |this, cx| {
                    this.session.update(cx, |session, cx| {
                        let words = messages(cx);
                        session.say(words.desktop_typing_save_failed(error.message(words)), cx)
                    })
                })
                .ok();
            }
        })
        .detach();
    }

    /// The bar, what is wrong with the picture, a notice, the details and the keyboard hint.
    pub(super) fn overlays(
        &self,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let session = self.session.read(cx);
        let controlling = session.controlling();
        let name = self.device.name.clone();
        let condition = session
            .picture()
            .and_then(|picture| picture.condition(&name, messages(cx)));
        let details = session
            .picture()
            .filter(|_| self.bar.details)
            .map(|picture| picture.details(&name, messages(cx)));
        let shown = self.bar.revealed
            || self.bar.near_top
            || self.bar.over_bar
            || self.bar.over_condition
            || self.bar.menu_open(cx)
            || !focused
            || !controlling
            || self.confirming;
        let notice = session.notice().cloned().or_else(|| {
            let privacy = session.privacy();
            let partial = matches!(privacy, Privacy::Screen | Privacy::Input);
            (privacy == Privacy::Unknown || (partial && shown))
                .then(|| privacy.message(name.as_ref(), messages(cx)).into())
        });
        let mut top = div()
            .absolute()
            .top(space::S3)
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(space::S2);
        let mut row = div().flex().items_center().gap(space::S2);
        if shown {
            row = row.child(self.session_bar(controlling, window, cx));
        }
        if let Some(condition) = condition {
            row = row.child(self.condition(condition, cx));
        }
        top = top.child(row);
        if let Some(notice) = notice {
            top = top.child(self.notice(notice, cx));
        }
        let mut overlays = vec![top.into_any_element()];
        if let Some(rows) = details {
            overlays.push(self.details(rows, cx).into_any_element());
        }
        if (shown && controlling) || self.composing.is_some() {
            overlays.push(self.hint(cx).into_any_element());
        }
        overlays
    }

    fn session_bar(
        &self,
        controlling: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let session = self.session.read(cx);
        let name = &self.device.name;
        let (label, tone) = match controlling {
            true => (messages(cx).remote_controlling(name.as_ref()), Tone::Ok),
            false => (messages(cx).remote_viewing(name.as_ref()), Tone::Waiting),
        };
        let privacy = session.privacy();
        let asking = session.asking();
        let several_displays = session.displays().len() > 1;
        let full_screen = window.is_fullscreen();
        Toolbar::new("remote-bar")
            .key_context(BAR_KEY_CONTEXT)
            .aria_label(SharedString::from(
                messages(cx).remote_session(name.as_ref()),
            ))
            .occlude()
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.bar.over_bar = *over;
                cx.notify();
            }))
            .flex()
            .items_center()
            .gap(space::S1)
            .pl(space::S3)
            .pr(space::S1)
            .py(space::S1)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::CONTROL)
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .pr(space::S2)
                    .child(presence_dot(tone, cx))
                    .child(label),
            )
            .when(controlling, |bar| {
                bar.child(separator(cx))
                    .child(self.bar.picture_menu.clone())
                    .when(several_displays, |bar| {
                        bar.child(self.bar.display_menu.clone())
                    })
            })
            .child(separator(cx))
            .child(
                toggle(
                    "remote-sound",
                    if session.muted() {
                        Icon::SoundOff
                    } else {
                        Icon::Audio
                    },
                    messages(cx).remote_sound_label(),
                    Some(!session.muted()),
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sound(cx))),
            )
            .when(controlling, |bar| {
                bar.child(
                    toggle(
                        "remote-privacy",
                        Icon::Privacy,
                        match privacy {
                            Privacy::Off => messages(cx).settings_privacy_mode(),
                            Privacy::Unknown => messages(cx).system_privacy_release(),
                            _ => privacy.message(name, messages(cx)),
                        },
                        (privacy != Privacy::Unknown).then_some(privacy != Privacy::Off),
                        asking,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_privacy(cx))),
                )
                .child(self.bar.more_menu.clone())
            })
            .child(
                IconButton::new(
                    "remote-full-screen",
                    if full_screen {
                        Icon::ExitFullScreen
                    } else {
                        Icon::FullScreen
                    },
                    if full_screen {
                        messages(cx).remote_exit_fullscreen()
                    } else {
                        messages(cx).remote_fullscreen()
                    },
                )
                .on_click(|_, window, _| window.toggle_fullscreen()),
            )
            .when(!controlling, |bar| bar.child(self.bar.more_menu.clone()))
    }

    fn condition(&self, condition: String, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let focused = theme.focus_ring(colors.overlay);
        Button::new("remote-condition")
            .accessibility_label(SharedString::from(
                messages(cx).remote_condition_details(&condition),
            ))
            .occlude()
            .flex()
            .items_center()
            .gap(space::S2)
            .h(size::CONTROL)
            .px(space::S3)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::CONTROL)
            .text_color(colors.text)
            .hover(|style| style.bg(colors.hover))
            .focus_visible(|style| style.shadow(focused))
            .child(Icon::Warning.render(size::ICON_TAB, colors.waiting))
            .child(condition)
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.bar.over_condition = *over;
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.bar.details = true;
                cx.notify();
            }))
    }

    fn notice(&self, notice: SharedString, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        div()
            .id("remote-notice")
            .role(Role::Status)
            .occlude()
            .max_w(px(480.))
            .px(space::S3)
            .py(space::S2)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::BODY)
            .text_color(colors.text)
            .child(notice)
    }

    fn details(&self, rows: Vec<(String, String)>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        div()
            .id("remote-details")
            .role(Role::Group)
            .aria_label(messages(cx).remote_picture_details())
            .occlude()
            .absolute()
            .right(space::S3)
            .bottom(space::S3)
            .w(DETAILS_WIDTH)
            .flex()
            .flex_col()
            .gap(space::S1)
            .p(space::S3)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::CONTROL)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(space::S1)
                    .child(
                        div()
                            .text_size(text::SECTION)
                            .text_color(colors.text)
                            .child(messages(cx).remote_picture_details()),
                    )
                    .child(
                        IconButton::new(
                            "remote-details-close",
                            Icon::Close,
                            messages(cx).remote_hide_details(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bar.details = false;
                            cx.notify();
                        })),
                    ),
            )
            .children(rows.into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .justify_between()
                    .gap(space::S3)
                    .child(div().text_color(colors.text_muted).child(label))
                    .child(div().text_color(colors.text).child(value))
            }))
    }

    /// How keys are typed, and an input method's composition while there is one.
    fn hint(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let session = self.session.read(cx);
        let catalog = messages(cx);
        let mode = (RemoteTab::typing(cx).label())(catalog);
        let words = match (&self.composing, session.swapped()) {
            (Some(composing), _) => catalog.remote_composing(composing.as_str()),
            (None, true) if Platform::CURRENT == Platform::MacOs => {
                catalog.remote_swapped_mac(mode)
            }
            (None, true) => catalog.remote_swapped_other(mode),
            (None, false) => mode,
        };
        let release = match Platform::CURRENT {
            Platform::MacOs => catalog.remote_release_mac(),
            Platform::Windows | Platform::Linux => catalog.remote_release_other(),
        };
        div()
            .id("remote-hint")
            .absolute()
            .left(space::S3)
            .bottom(space::S3)
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .h(size::CONTROL)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(text::CONTROL)
            .text_color(colors.text_muted)
            .child(Icon::Keyboard.render(size::ICON_TAB, colors.text_muted))
            .child(words)
            .when(self.composing.is_none(), |hint| {
                hint.child(separator(cx)).child(release)
            })
    }
}

fn separator(cx: &App) -> impl IntoElement {
    div()
        .mx(space::S1)
        .w(px(1.))
        .h(px(16.))
        .bg(Theme::get(cx).colors.line)
}

/// An icon button that is on or off, drawn filled while it is on.
fn toggle(
    id: impl Into<ElementId>,
    icon: Icon,
    label: String,
    on: Option<bool>,
    disabled: bool,
    cx: &App,
) -> Button {
    let theme = Theme::get(cx);
    let colors = &theme.colors;
    let focused = theme.focus_ring(colors.overlay);
    let (background, foreground) = match (on == Some(true), disabled) {
        (_, true) => (gpui_kit::transparent_black(), colors.disabled),
        (true, false) => (colors.selected, colors.text),
        (false, false) => (gpui_kit::transparent_black(), colors.text_muted),
    };
    Button::new(id)
        .accessibility_label(label)
        .disabled(disabled)
        .aria_toggled(match on {
            Some(true) => Toggled::True,
            Some(false) => Toggled::False,
            None => Toggled::Mixed,
        })
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size::CONTROL)
        .rounded(theme.radius.md)
        .bg(background)
        .when(!disabled, |button| {
            button
                .hover(|style| style.bg(colors.hover))
                .focus_visible(|style| style.shadow(focused))
        })
        .child(icon.render(size::ICON_BUTTON_GLYPH, foreground))
}
