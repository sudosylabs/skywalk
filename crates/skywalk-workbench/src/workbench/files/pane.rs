// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! One side of the Files tab: a folder's items, what is selected in them, and where it is.
//!
//! The pane is a list box with several selections, one row per item: a click selects, the
//! platform's secondary key adds or removes one, Shift selects a run; a double click or
//! Return opens a folder. The arrow keys move, Backspace (or the secondary key with Up) goes
//! to the enclosing folder. F2 renames the item at the cursor, the secondary key with Shift
//! and N makes a folder, and Delete (the secondary key with Backspace on a Mac) moves the
//! selection to the Trash; with Shift (Option and the secondary key on a Mac) it deletes for
//! good after asking. Shift+F10 or the Menu key opens the selection's menu, as a right click
//! does.

use std::{cell::Cell, collections::BTreeSet, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, DragMoveEvent, Entity,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, ScrollStrategy, SharedString, StatefulInteractiveElement,
    Styled, Task, UniformListScrollHandle, Window, base::Button, canvas, div,
    prelude::FluentBuilder as _, px, uniform_list,
};

use super::{
    DragGhost, DraggedItems, DropTarget, FilesTab,
    changes::{Pointed, Renaming},
};
use crate::{
    files::{Entry, Listing, Location, Phase, Removal, Side, entry_size, item_count, modified},
    icons::Icon,
    theme::{Theme, inset_ring, size, space, text},
    ui::{
        ButtonKind, IconButton, Menu, MenuEntry, MenuItem, StatusCard, TextButton, TextField,
        Trigger,
    },
};

/// The path a pane shows for `at`, each part with where it goes: the drive (or `/`), then
/// the last few folders, the ones between folded into one `…` that opens the last of them.
fn crumbs(
    at: &Location,
    places: Option<&crate::files::Places>,
    computer: &SharedString,
) -> Vec<(SharedString, Location)> {
    let root = places
        .and_then(|places| places.root_label(at.root))
        .unwrap_or_else(|| computer.clone());
    let mut crumbs = vec![(root, Location::root(at.root))];
    let parts = at.parts();
    let hidden = parts.len().saturating_sub(SHOWN_FOLDERS);
    if hidden > 0 {
        crumbs.push(("…".into(), parts[hidden - 1].1.clone()));
    }
    crumbs.extend(
        parts
            .into_iter()
            .skip(hidden)
            .map(|(name, at)| (name.into(), at)),
    );
    crumbs
}

/// The places a pane's menu goes to: home, then each drive, the current one checked.
fn place_entries(tab: &gpui_kit::WeakEntity<FilesTab>, side: Side, cx: &App) -> Vec<MenuEntry> {
    let Some(tab_entity) = tab.upgrade() else {
        return Vec::new();
    };
    let pane = tab_entity.read(cx).pane(side);
    let Some(places) = pane.places.clone() else {
        return Vec::new();
    };
    let at = pane.at.clone();
    let words = crate::language::messages(cx);
    let go = |name: SharedString, to: Location, checked: bool| {
        let tab = tab.clone();
        MenuItem::new(name, move |_, cx| {
            tab.update(cx, |tab, cx| tab.go(side, to.clone(), true, cx))
                .ok();
        })
        .checked(checked)
        .into_entry()
    };
    let in_home = |home: &Location| at.as_ref().is_some_and(|at| at.is_within(home));
    let mut entries = Vec::new();
    if let Some(home) = &places.home {
        entries.push(go(words.files_home().into(), home.clone(), in_home(home)));
    }
    let home_checked = places.home.as_ref().is_some_and(in_home);
    for (root, name) in &places.roots {
        let here = !home_checked && at.as_ref().is_some_and(|at| at.root == *root);
        entries.push(go(name.clone(), Location::root(*root), here));
    }
    entries
}

/// How many of a folder's enclosing folders its path shows, the folder itself included.
const SHOWN_FOLDERS: usize = 2;
/// The widest an enclosing folder's crumb is drawn, and the folder's own.
const CRUMB: gpui_kit::Pixels = px(120.);
const CURRENT_CRUMB: gpui_kit::Pixels = px(220.);
const ROW: gpui_kit::Pixels = px(30.);
const MODIFIED: gpui_kit::Pixels = px(120.);
const SIZE: gpui_kit::Pixels = px(70.);
const FILTER: gpui_kit::Pixels = px(150.);

/// What the pane shows of its folder.
pub enum Contents {
    /// Nothing to read yet: the other computer's service isn't open.
    Waiting,
    Reading,
    Ready(Listing),
    Failed,
}

/// Something that went wrong in the pane, shown at its foot until the folder changes.
#[derive(Clone, Debug)]
pub enum Problem {
    Text(SharedString),
    /// The listing is out of date: Refresh reads it again.
    Stale(SharedString),
}

/// A row of the pane: an item of the folder, or one a transfer is bringing.
#[derive(Clone)]
pub(super) enum Row {
    Item(Entry),
    Arriving {
        name: SharedString,
        status: SharedString,
    },
}

impl Row {
    pub(super) fn name(&self) -> &SharedString {
        match self {
            Self::Item(entry) => &entry.name,
            Self::Arriving { name, .. } => name,
        }
    }
}

pub struct Pane {
    pub(super) side: Side,
    pub(super) focus: FocusHandle,
    pub(super) places: Option<crate::files::Places>,
    pub(super) at: Option<Location>,
    /// Where Back goes, latest last.
    pub(super) history: Vec<Location>,
    pub(super) contents: Contents,
    pub(super) selected: BTreeSet<SharedString>,
    /// Where a Shift selection runs from, and where the keys are.
    pub(super) anchor: Option<SharedString>,
    pub(super) cursor: Option<SharedString>,
    pub(super) filter: Entity<TextField>,
    /// The computer's name, opening the places a pane can go to: home and every drive.
    pub(super) places_menu: Entity<Menu>,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) problem: Option<Problem>,
    pub(super) reading: Option<Task<()>>,
    /// The item whose name is being changed in its row.
    pub(super) renaming: Option<Renaming>,
    /// Where the cursor's row was last drawn, for a menu the keyboard opens.
    pub(super) cursor_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Pane {
    pub(super) fn new(side: Side, window: &mut Window, cx: &mut Context<FilesTab>) -> Self {
        let words = crate::language::messages(cx);
        let (label, placeholder) = (words.files_filter_label(), words.files_filter());
        let filter = cx.new(|cx| {
            let mut field = TextField::new(label, window, cx)
                .with_icon(Icon::Search)
                .with_width(FILTER);
            field.set_placeholder(placeholder, window, cx);
            field
        });
        let tab = cx.weak_entity();
        let places_menu = cx.new(|cx| {
            let label_tab = tab.clone();
            Menu::new(
                SharedString::from(format!("places-{side:?}")),
                crate::language::messages(cx).files_places(),
                Trigger::Text(Rc::new(move |cx| {
                    label_tab
                        .upgrade()
                        .map(|tab| tab.read(cx).computer(side, cx))
                        .unwrap_or_default()
                })),
                move |cx| place_entries(&tab, side, cx),
                cx,
            )
        });
        cx.observe(&places_menu, |_, _, cx| cx.notify()).detach();
        Self {
            side,
            focus: cx.focus_handle().tab_stop(true),
            places: None,
            at: None,
            history: Vec::new(),
            contents: match side {
                Side::Here => Contents::Reading,
                Side::There => Contents::Waiting,
            },
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            filter,
            places_menu,
            scroll: UniformListScrollHandle::new(),
            problem: None,
            reading: None,
            renaming: None,
            cursor_bounds: Rc::default(),
        }
    }

    pub(super) fn listing(&self) -> Option<&Listing> {
        match &self.contents {
            Contents::Ready(listing) => Some(listing),
            _ => None,
        }
    }

    /// Takes a folder's items in, keeping the selection that is still there.
    pub(super) fn listed(&mut self, listing: Listing) {
        let names: BTreeSet<&SharedString> =
            listing.entries.iter().map(|entry| &entry.name).collect();
        self.selected.retain(|name| names.contains(name));
        if self
            .cursor
            .as_ref()
            .is_some_and(|name| !names.contains(name))
        {
            self.cursor = None;
        }
        self.contents = Contents::Ready(listing);
    }

    /// The filter changed: what it hides is no longer selected.
    pub(super) fn filtered(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    fn filter_text(&self, cx: &App) -> String {
        self.filter.read(cx).text(cx).trim().to_lowercase()
    }
}

impl FilesTab {
    /// The rows a side shows: the items its filter keeps, then those still arriving.
    pub(super) fn rows(&self, side: Side, cx: &App) -> Vec<Row> {
        let pane = self.pane(side);
        let Some(listing) = pane.listing() else {
            return Vec::new();
        };
        let filter = pane.filter_text(cx);
        let kept = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
        let mut rows: Vec<Row> = listing
            .entries
            .iter()
            .filter(|entry| kept(&entry.name))
            .cloned()
            .map(Row::Item)
            .collect();
        let words = crate::language::messages(cx);
        for job in self.session.read(cx).jobs() {
            let Some((into, names)) = &job.destination else {
                continue;
            };
            if job.to != side || !job.state.is_active() || pane.at.as_ref() != Some(into) {
                continue;
            }
            for name in names {
                let listed = listing.entries.iter().any(|entry| &entry.name == name);
                if !listed && kept(name) {
                    rows.push(Row::Arriving {
                        name: name.clone(),
                        status: super::transfers::arrival(job, words).into(),
                    });
                }
            }
        }
        rows
    }

    fn click_row(
        &mut self,
        side: Side,
        row: &Row,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Row::Item(entry) = row else {
            window.focus(&self.pane(side).focus, cx);
            return;
        };
        // A click in the field naming the row stays in the field.
        if self
            .pane(side)
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.entry.name == entry.name)
        {
            return;
        }
        window.focus(&self.pane(side).focus, cx);
        if event.click_count() >= 2 && entry.is_folder() {
            self.open(side, entry.name.clone(), cx);
            return;
        }
        let modifiers = event.modifiers();
        let order: Vec<SharedString> = self
            .rows(side, cx)
            .iter()
            .filter_map(|row| match row {
                Row::Item(entry) => Some(entry.name.clone()),
                Row::Arriving { .. } => None,
            })
            .collect();
        let pane = self.pane_mut(side);
        let name = entry.name.clone();
        if modifiers.shift
            && let Some(anchor) = pane.anchor.clone()
        {
            select_run(pane, &order, &anchor, &name);
        } else if modifiers.secondary(cx) {
            if !pane.selected.remove(&name) {
                pane.selected.insert(name.clone());
            }
            pane.anchor = Some(name.clone());
        } else {
            pane.selected = BTreeSet::from([name.clone()]);
            pane.anchor = Some(name.clone());
        }
        pane.cursor = Some(name);
        cx.notify();
    }

    pub(super) fn open(&mut self, side: Side, folder: SharedString, cx: &mut Context<Self>) {
        if let Some(at) = self.pane(side).at.as_ref().map(|at| at.child(&folder)) {
            self.go(side, at, true, cx);
        }
    }

    fn key(
        &mut self,
        side: Side,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        // The field naming an item takes every key but Escape, which keeps the old name.
        if self.pane(side).renaming.is_some() {
            if keystroke.key == "escape" {
                self.cancel_rename(side, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let secondary = keystroke.modifiers.secondary(cx);
        let (shift, alt) = (keystroke.modifiers.shift, keystroke.modifiers.alt);
        let order: Vec<SharedString> = self
            .rows(side, cx)
            .iter()
            .filter_map(|row| match row {
                Row::Item(entry) => Some(entry.name.clone()),
                Row::Arriving { .. } => None,
            })
            .collect();
        match keystroke.key.as_str() {
            "up" if secondary => self.up(side, cx),
            "down" if secondary => self.open_cursor(side, cx),
            "up" | "down" => {
                let step: isize = if keystroke.key == "up" { -1 } else { 1 };
                let pane = self.pane_mut(side);
                let at = pane
                    .cursor
                    .as_ref()
                    .and_then(|name| order.iter().position(|known| known == name));
                let next = match at {
                    None if step > 0 => 0,
                    None => order.len().saturating_sub(1),
                    Some(at) => at
                        .saturating_add_signed(step)
                        .min(order.len().saturating_sub(1)),
                };
                let Some(name) = order.get(next).cloned() else {
                    return;
                };
                match (shift, pane.anchor.clone()) {
                    (true, Some(anchor)) => select_run(pane, &order, &anchor, &name),
                    _ => {
                        pane.selected = BTreeSet::from([name.clone()]);
                        pane.anchor = Some(name.clone());
                    }
                }
                pane.cursor = Some(name);
                pane.scroll.scroll_to_item(next, ScrollStrategy::Center);
                cx.notify();
            }
            "enter" => self.open_cursor(side, cx),
            "backspace" if secondary && alt => {
                self.remove_selection(side, Removal::Delete, window, cx)
            }
            "backspace" if secondary => self.remove_selection(side, Removal::Trash, window, cx),
            "backspace" => self.up(side, cx),
            "delete" if shift => self.remove_selection(side, Removal::Delete, window, cx),
            "delete" => self.remove_selection(side, Removal::Trash, window, cx),
            "f2" => {
                if let Some(name) = self.pane(side).cursor.clone() {
                    self.start_rename(side, name, window, cx);
                }
            }
            "n" if secondary && shift => self.new_folder(side, window, cx),
            "contextmenu" => self.open_menu(side, Pointed::Keyboard, window, cx),
            "f10" if shift => self.open_menu(side, Pointed::Keyboard, window, cx),
            "a" if secondary => {
                let pane = self.pane_mut(side);
                pane.selected = order.into_iter().collect();
                cx.notify();
            }
            "escape" => {
                let pane = self.pane_mut(side);
                pane.selected.clear();
                pane.anchor = None;
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn open_cursor(&mut self, side: Side, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let folder = pane.cursor.clone().filter(|name| {
            pane.listing().is_some_and(|listing| {
                listing
                    .entries
                    .iter()
                    .any(|entry| &entry.name == name && entry.is_folder())
            })
        });
        if let Some(folder) = folder {
            self.open(side, folder, cx);
        }
    }

    /// What a drag over a side's pane, or the folder `folder` in it, would do.
    fn target(
        side: Side,
        folder: Option<SharedString>,
        from: Option<Side>,
        count: usize,
    ) -> Option<DropTarget> {
        match from {
            Some(from) if from == side => None,
            Some(_) => Some(DropTarget {
                side,
                folder,
                count,
                refused: false,
            }),
            // From the system's file manager.
            None => Some(DropTarget {
                side,
                folder: folder.filter(|_| side == Side::There),
                count,
                refused: side == Side::Here,
            }),
        }
    }

    pub(super) fn render_pane(
        &self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let pane = self.pane(side);
        let words = crate::language::messages(cx);
        let computer = self.computer(side, cx);
        let columns = (
            words.files_name(),
            words.files_modified(),
            words.files_size(),
        );
        let list_label = SharedString::from(words.files_list_label(computer.as_ref()));
        let dropping = self.drop.as_ref().filter(|drop| drop.side == side);
        let active = pane.focus.contains_focused(window, cx);
        let ring = match (dropping.is_some_and(|drop| !drop.refused), active) {
            (true, _) => vec![inset_ring(colors.ink, px(2.))],
            (false, true) => vec![inset_ring(colors.line_strong, px(1.))],
            (false, false) => vec![inset_ring(colors.line, px(1.))],
        };
        let this = cx.entity().downgrade();
        let over_pane = {
            let this = this.clone();
            move |target: Option<DropTarget>, cx: &mut App| {
                this.update(cx, |tab, cx| tab.drag_over(target, Some((side, None)), cx))
                    .ok();
            }
        };
        let over_items = over_pane.clone();
        let live = self.session.read(cx).phase() == &Phase::Live || side == Side::Here;

        div()
            .id(match side {
                Side::Here => "pane-here",
                Side::There => "pane-there",
            })
            .role(gpui_kit::Role::Region)
            .aria_label(list_label)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .rounded(theme.radius.lg)
            .bg(colors.panel)
            .shadow(ring)
            .overflow_hidden()
            .on_drag_move::<DraggedItems>(move |event: &DragMoveEvent<DraggedItems>, _, cx| {
                let over = event.bounds.contains(&event.event.position);
                let items = event.drag(cx);
                let target = over
                    .then(|| Self::target(side, None, Some(items.from_side), items.names.len()))
                    .flatten();
                over_items(target, cx);
            })
            .on_drag_move::<ExternalPaths>(move |event: &DragMoveEvent<ExternalPaths>, _, cx| {
                let over = event.bounds.contains(&event.event.position);
                let count = event.drag(cx).paths().len();
                let target = over
                    .then(|| Self::target(side, None, None, count))
                    .flatten();
                over_pane(target, cx);
            })
            .on_drop(cx.listener(move |this, items: &DraggedItems, _, cx| {
                this.drop_items(side, None, items, cx)
            }))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                this.drop_paths(side, None, paths, cx)
            }))
            .child(self.header(side, &computer, cx))
            .when(live, |pane_view| {
                pane_view.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(26.))
                        .px(space::S5)
                        .text_size(text::LABEL)
                        .text_color(colors.text_muted)
                        .child(div().flex_1().child(columns.0))
                        .child(div().w(MODIFIED).child(columns.1))
                        .child(div().w(SIZE).text_right().child(columns.2)),
                )
            })
            .child(match live {
                true => self.body(side, &computer, cx),
                false => self.ending(cx),
            })
            .when_some(pane.problem.clone(), |pane_view, problem| {
                pane_view.child(self.problem(side, problem, cx))
            })
            .child(self.footer(side, cx))
            .when_some(dropping.cloned(), |pane_view, drop| {
                pane_view.child(self.pill(side, &drop, cx))
            })
            .into_any_element()
    }

    fn header(&self, side: Side, computer: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let pane = self.pane(side);
        let words = crate::language::messages(cx);
        let crumbs = match &pane.at {
            Some(at) => crumbs(at, pane.places.as_ref(), computer),
            None => Vec::new(),
        };
        let last = crumbs.len().saturating_sub(1);
        let crumbs: Vec<AnyElement> = crumbs
            .into_iter()
            .enumerate()
            .flat_map(|(index, (name, at))| {
                let current = index == last;
                let crumb = Button::new(SharedString::from(format!("crumb-{index}")))
                    .role(gpui_kit::Role::Link)
                    .accessibility_label(name.clone())
                    .flex_none()
                    .max_w(match current {
                        true => CURRENT_CRUMB,
                        false => CRUMB,
                    })
                    .overflow_hidden()
                    .justify_start()
                    .px(space::S0)
                    .rounded(theme.radius.sm)
                    .text_color(match current {
                        true => colors.text,
                        false => colors.text_muted,
                    })
                    .when(!current, |crumb| {
                        crumb.hover(|style| style.text_color(colors.text)).on_click(
                            cx.listener(move |this, _, _, cx| this.go(side, at.clone(), true, cx)),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .line_height(gpui_kit::relative(text::TRUNCATED_LINE))
                            .child(name),
                    )
                    .into_any_element();
                let separator = (index > 0).then(|| {
                    div()
                        .flex_none()
                        .text_color(colors.text_faint)
                        .child("›")
                        .into_any_element()
                });
                separator.into_iter().chain([crumb])
            })
            .collect();
        div()
            .flex()
            .items_center()
            .gap(space::S2)
            .h(size::PANEL_HEADER - px(4.))
            .pl(space::S3)
            .pr(space::S2H)
            .child(Icon::Computers.render(size::ICON_TAB, colors.text_muted))
            .child(
                div()
                    .flex_none()
                    .text_size(text::BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(pane.places_menu.clone()),
            )
            .child(
                IconButton::new(
                    SharedString::from(format!("back-{side:?}")),
                    Icon::Back,
                    words.files_back(),
                )
                .disabled(pane.history.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| this.back(side, cx))),
            )
            .child(
                IconButton::new(
                    SharedString::from(format!("up-{side:?}")),
                    Icon::ChevronUp,
                    words.files_up(),
                )
                .disabled(pane.at.as_ref().and_then(Location::parent).is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.up(side, cx))),
            )
            .child(
                div()
                    .id(SharedString::from(format!("location-{side:?}")))
                    .role(gpui_kit::Role::Navigation)
                    .aria_label(SharedString::from(words.files_location()))
                    .flex()
                    .items_center()
                    .gap(space::S1)
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(text::SMALL)
                    .children(crumbs),
            )
            .child(
                IconButton::new(
                    SharedString::from(format!("new-folder-{side:?}")),
                    Icon::NewFolder,
                    words.files_new_folder(),
                )
                .disabled(pane.listing().is_none())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.new_folder(side, window, cx)),
                ),
            )
            .child(pane.filter.clone())
            .into_any_element()
    }

    fn body(&self, side: Side, computer: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let pane = self.pane(side);
        let words = crate::language::messages(cx);
        let rows = self.rows(side, cx);
        let message = match &pane.contents {
            Contents::Waiting | Contents::Reading => Some(words.files_reading(computer.as_ref())),
            Contents::Failed => Some(words.files_cant_open()),
            Contents::Ready(_) if rows.is_empty() => {
                let filter = pane.filter.read(cx).text(cx);
                Some(match filter.trim().is_empty() {
                    true => words.files_empty(),
                    false => words.files_no_match(filter.trim()),
                })
            }
            Contents::Ready(_) => None,
        };
        if let Some(message) = message {
            return div()
                .id(SharedString::from(format!("list-{side:?}")))
                .track_focus(&pane.focus)
                .on_key_down(
                    cx.listener(move |this, event, window, cx| this.key(side, event, window, cx)),
                )
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(text::BODY)
                .text_color(colors.text_muted)
                .child(message)
                .into_any_element();
        }
        let count = rows.len();
        let label = words.files_list_label(computer.as_ref());
        let list = uniform_list(
            SharedString::from(format!("rows-{side:?}")),
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let rows = this.rows(side, cx);
                range
                    .filter_map(|index| rows.get(index).map(|row| this.row(side, index, row, cx)))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&pane.scroll)
        .flex_1()
        .px(space::S2)
        .py(space::S0);
        div()
            .id(SharedString::from(format!("list-{side:?}")))
            .track_focus(&pane.focus)
            .role(gpui_kit::Role::ListBox)
            .aria_label(SharedString::from(label))
            .on_key_down(
                cx.listener(move |this, event, window, cx| this.key(side, event, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                    this.open_menu(side, Pointed::Empty(event.position), window, cx)
                }),
            )
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .into_any_element()
    }

    fn row(&self, side: Side, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = theme.colors.clone();
        let high_contrast = theme.is_high_contrast();
        let pane = self.pane(side);
        let words = crate::language::messages(cx);
        let now = crate::files::now();
        let selected = pane.selected.contains(row.name());
        let (label, when, size_text, arriving) = match row {
            Row::Item(entry) => {
                let when = modified(entry.modified_ms, &now, words);
                let size_text = entry_size(entry, words);
                let label = match entry.is_folder() {
                    true => words.files_folder_row(entry.name.as_ref(), &when),
                    false => words.files_file_row(entry.name.as_ref(), &size_text, &when),
                };
                (label, when, size_text, false)
            }
            Row::Arriving { name, status } => (
                words.files_arriving_row(name.as_ref(), status.as_ref()),
                words.files_arriving(status.as_ref()),
                String::new(),
                true,
            ),
        };
        let folder = matches!(row, Row::Item(entry) if entry.is_folder());
        let target = self
            .drop
            .as_ref()
            .is_some_and(|drop| drop.side == side && drop.folder.as_ref() == Some(row.name()));
        let icon = match folder {
            true => Icon::Files,
            false => Icon::File,
        };
        let name = row.name().clone();
        let renaming = pane
            .renaming
            .as_ref()
            .filter(|renaming| renaming.entry.name == name)
            .map(|renaming| renaming.field.clone());
        let at_cursor = pane.cursor.as_ref() == Some(&name);
        let mut element = div()
            .id(("row", index))
            .relative()
            .role(gpui_kit::Role::ListBoxOption)
            .aria_label(SharedString::from(label))
            .aria_selected(selected)
            .flex()
            .items_center()
            .w_full()
            .h(ROW)
            .px(space::S2H)
            .rounded(theme.radius.md)
            .text_size(text::BODY)
            .text_color(match arriving {
                true => colors.text_muted,
                false => colors.text,
            })
            .when(selected && !high_contrast, |row| row.bg(colors.selected))
            .when(selected && high_contrast, |row| {
                row.shadow(vec![inset_ring(colors.selected_ring, px(2.))])
            })
            .when(target, |row| {
                row.bg(colors.hover)
                    .shadow(vec![inset_ring(colors.ink, px(2.))])
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .flex_1()
                    .min_w_0()
                    .child(icon.render(
                        size::ICON_TAB,
                        match folder {
                            true => colors.text_secondary,
                            false => colors.text_muted,
                        },
                    ))
                    .child(match renaming.clone() {
                        Some(field) => field.into_any_element(),
                        None => div()
                            .min_w_0()
                            .truncate()
                            .child(name.clone())
                            .into_any_element(),
                    }),
            )
            .child(
                div()
                    .w(MODIFIED)
                    .flex_none()
                    .truncate()
                    .text_size(text::SMALL)
                    .text_color(match arriving {
                        true => colors.waiting,
                        false => colors.text_muted,
                    })
                    .child(when),
            )
            .child(
                div()
                    .w(SIZE)
                    .flex_none()
                    .text_right()
                    .text_size(text::SMALL)
                    .text_color(colors.text_muted)
                    .child(size_text),
            );
        let row_value = row.clone();
        element = element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.click_row(side, &row_value, event, window, cx)
        }));
        if at_cursor {
            let bounds = pane.cursor_bounds.clone();
            element = element.child(
                canvas(move |row, _, _| bounds.set(Some(row)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            );
        }
        if let Row::Item(_) = row {
            let pointed = name.clone();
            element = element.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                    this.open_menu(
                        side,
                        Pointed::Item(pointed.clone(), event.position),
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }),
            );
        }
        if let (Row::Item(_), Some(at), None) = (row, pane.at.clone(), &renaming) {
            let names: Vec<String> = match selected {
                true => pane.selected.iter().map(ToString::to_string).collect(),
                false => vec![name.to_string()],
            };
            let first = name.clone();
            element = element.on_drag(
                DraggedItems {
                    from_side: side,
                    from: at,
                    names,
                },
                move |items, _, _, cx| {
                    cx.new(|_| DragGhost {
                        name: first.clone(),
                        count: items.names.len(),
                    })
                },
            );
        }
        if folder {
            let this = cx.entity().downgrade();
            let over = move |target: Option<DropTarget>, folder: SharedString, cx: &mut App| {
                this.update(cx, |tab, cx| {
                    tab.drag_over(target, Some((side, Some(folder))), cx)
                })
                .ok();
            };
            let over_paths = over.clone();
            let (items_name, paths_name) = (name.clone(), name.clone());
            let (drop_items, drop_paths) = (name.clone(), name.clone());
            element = element
                .on_drag_move::<DraggedItems>(move |event: &DragMoveEvent<DraggedItems>, _, cx| {
                    let items = event.drag(cx);
                    let target = event
                        .bounds
                        .contains(&event.event.position)
                        .then(|| {
                            Self::target(
                                side,
                                Some(items_name.clone()),
                                Some(items.from_side),
                                items.names.len(),
                            )
                        })
                        .flatten();
                    over(target, items_name.clone(), cx);
                })
                .on_drag_move::<ExternalPaths>(
                    move |event: &DragMoveEvent<ExternalPaths>, _, cx| {
                        let count = event.drag(cx).paths().len();
                        let target = event
                            .bounds
                            .contains(&event.event.position)
                            .then(|| Self::target(side, Some(paths_name.clone()), None, count))
                            .flatten()
                            .filter(|target| target.folder.is_some());
                        over_paths(target, paths_name.clone(), cx);
                    },
                )
                .can_drop(
                    move |value, _, _| match value.downcast_ref::<DraggedItems>() {
                        Some(items) => items.from_side != side,
                        None => side == Side::There,
                    },
                )
                .on_drop(cx.listener(move |this, items: &DraggedItems, _, cx| {
                    this.drop_items(side, Some(drop_items.clone()), items, cx)
                }))
                .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                    this.drop_paths(side, Some(drop_paths.clone()), paths, cx)
                }));
        }
        element.into_any_element()
    }

    /// Why the other computer's files aren't shown, and what can be done.
    fn ending(&self, cx: &mut Context<Self>) -> AnyElement {
        let words = crate::language::messages(cx);
        let name = self.device.name.as_ref();
        let (title, body, retry) = match self.session.read(cx).phase().clone() {
            Phase::Connecting => (words.files_connecting(name), String::new(), false),
            Phase::Waiting => (
                words.desktop_waiting(name),
                words.desktop_waiting_help(name),
                false,
            ),
            Phase::Reconnecting => (
                words.files_reconnecting(name),
                words.files_lost_help(),
                false,
            ),
            Phase::Ended(ending) => {
                let wording = ending.wording(crate::connection::Service::Files, name, words);
                (wording.title, wording.body, wording.retry)
            }
            Phase::Live => unreachable!("a live pane shows its folder"),
        };
        let mut card = StatusCard::new("files-ending", Icon::Files, title).body(body);
        if retry {
            card = card.button(
                TextButton::new(
                    "files-retry",
                    words.files_try_again(),
                    ButtonKind::Secondary,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session.update(cx, |session, cx| session.retry(cx))
                })),
            );
        }
        div().flex_1().child(card).into_any_element()
    }

    fn problem(&self, side: Side, problem: Problem, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = crate::language::messages(cx);
        let (text_value, refresh) = match problem {
            Problem::Text(text) => (text, false),
            Problem::Stale(text) => (text, true),
        };
        div()
            .id(SharedString::from(format!("problem-{side:?}")))
            .role(gpui_kit::Role::Alert)
            .flex()
            .items_center()
            .gap(space::S2H)
            .mx(space::S3)
            .mb(space::S2)
            .px(space::S3)
            .py(space::S2)
            .rounded(theme.radius.lg)
            .bg(colors.overlay)
            .shadow(vec![inset_ring(colors.danger.opacity(0.4), px(1.))])
            .text_size(text::SMALL)
            .child(Icon::Warning.render(size::ICON_TAB, colors.danger))
            .child(div().flex_1().child(text_value))
            .when(refresh, |banner| {
                banner.child(
                    TextButton::new(
                        SharedString::from(format!("refresh-{side:?}")),
                        words.files_refresh(),
                        ButtonKind::Secondary,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pane_mut(side).problem = None;
                        this.reload(side, cx);
                    })),
                )
            })
            .into_any_element()
    }

    fn footer(&self, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let pane = self.pane(side);
        let words = crate::language::messages(cx);
        let session = self.session.read(cx);
        let rows = self.rows(side, cx);
        let shown = rows
            .iter()
            .filter(|row| matches!(row, Row::Item(_)))
            .count();
        let selected: Vec<&Entry> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(entry) if pane.selected.contains(&entry.name) => Some(entry),
                _ => None,
            })
            .collect();
        let status = match (selected.len(), pane.listing()) {
            (_, None) => String::new(),
            (0, Some(listing)) => {
                let mut status = item_count(shown, words);
                if listing.truncated {
                    status = words.files_truncated(shown);
                }
                if listing.unnamed > 0 {
                    status = format!(
                        "{status} · {}",
                        words.files_unnamed(listing.unnamed as usize)
                    );
                }
                match (side, self.device.route) {
                    (Side::There, Some(route)) => words.files_items_route(
                        &status,
                        &match route {
                            skywalk_app::domain::Route::Direct => words.files_connected_directly(),
                            skywalk_app::domain::Route::Relay => words.files_through_relay(),
                        },
                    ),
                    _ => status,
                }
            }
            (count, Some(_)) => {
                let bytes: u64 = selected
                    .iter()
                    .filter(|entry| !entry.is_folder())
                    .map(|entry| entry.size)
                    .sum();
                match bytes {
                    0 => words.files_selected(count, shown),
                    bytes => {
                        words.files_selected_size(count, shown, crate::files::size(bytes, words))
                    }
                }
            }
        };
        let other = self.pane(side.other());
        let can_copy = !selected.is_empty()
            && other.at.is_some()
            && (self.sample || session.phase() == &Phase::Live);
        let copy_label =
            words.files_copy_to(selected.len(), self.computer(side.other(), cx).as_ref());
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(40.))
            .px(space::S5)
            .border_t_1()
            .border_color(colors.line)
            .text_size(text::SMALL)
            .text_color(colors.text_muted)
            .child(div().truncate().child(status))
            .when(can_copy, |footer| {
                footer.child(
                    TextButton::new(
                        SharedString::from(format!("copy-{side:?}")),
                        copy_label,
                        ButtonKind::Primary,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_selection(side, cx))),
                )
            })
            .into_any_element()
    }

    /// Where a drag over this pane would put its items.
    fn pill(&self, side: Side, drop: &DropTarget, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        let words = crate::language::messages(cx);
        let pane = self.pane(side);
        let text_value = match drop.refused {
            true => words.files_drop_other_side(),
            false => {
                let folder: SharedString = match &drop.folder {
                    Some(folder) => folder.clone(),
                    None => pane
                        .at
                        .as_ref()
                        .and_then(|at| at.name().map(|name| SharedString::from(name.to_owned())))
                        .unwrap_or_else(|| self.computer(side, cx)),
                };
                words.files_drop_into(drop.count, folder.as_ref())
            }
        };
        div()
            .absolute()
            .bottom(px(52.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id(SharedString::from(format!("drop-{side:?}")))
                    .role(gpui_kit::Role::Status)
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .h(px(30.))
                    .px(space::S4)
                    .rounded(px(15.))
                    .bg(match drop.refused {
                        true => colors.overlay,
                        false => colors.ink,
                    })
                    .text_color(match drop.refused {
                        true => colors.text,
                        false => colors.on_ink,
                    })
                    .shadow(theme.float())
                    .text_size(text::SMALL)
                    .font_weight(FontWeight::MEDIUM)
                    .when(!drop.refused, |pill| {
                        pill.child(Icon::Download.render(size::ICON_TAB, colors.on_ink))
                    })
                    .child(text_value),
            )
            .into_any_element()
    }
}

/// Selects the run of `order` from `anchor` to `to`.
fn select_run(pane: &mut Pane, order: &[SharedString], anchor: &SharedString, to: &SharedString) {
    let (Some(start), Some(end)) = (
        order.iter().position(|name| name == anchor),
        order.iter().position(|name| name == to),
    ) else {
        return;
    };
    let (low, high) = (start.min(end), start.max(end));
    pane.selected = order[low..=high].iter().cloned().collect();
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        computers::Sample as Devices, engine::Engine, platform::Platform, theme::Scheme,
        workbench::files::Sample,
    };

    /// The Files tab in `sample`'s state, on the canvas's first computer.
    fn tab(sample: Sample, cx: &mut TestAppContext) -> (Entity<FilesTab>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::language::english(cx);
            cx.set_global(Theme::new(Scheme::Dark, Platform::CURRENT));
            let engine = cx.new(|_| Engine::sample(Devices::List));
            Engine::set_global(engine, cx);
        });
        let device = match Devices::List.devices() {
            crate::computers::Devices::Ready(list) => list[0].clone(),
            _ => unreachable!("the list sample has computers"),
        };
        cx.add_window_view(|window, cx| FilesTab::sample(device, sample, window, cx))
    }

    fn selected(tab: &Entity<FilesTab>, side: Side, cx: &mut VisualTestContext) -> Vec<String> {
        tab.read_with(cx, |tab, _| {
            tab.pane(side)
                .selected
                .iter()
                .map(ToString::to_string)
                .collect()
        })
    }

    fn rows(tab: &Entity<FilesTab>, side: Side, cx: &mut VisualTestContext) -> Vec<String> {
        tab.read_with(cx, |tab, cx| {
            tab.rows(side, cx)
                .iter()
                .map(|row| match row {
                    Row::Item(entry) => entry.name.to_string(),
                    Row::Arriving { name, .. } => format!("{name} (arriving)"),
                })
                .collect()
        })
    }

    fn places(tab: &Entity<FilesTab>, side: Side, cx: &mut VisualTestContext) -> Vec<MenuItem> {
        let weak = tab.downgrade();
        cx.update(|_, cx| place_entries(&weak, side, cx))
            .into_iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item(item) => Some(item),
                _ => None,
            })
            .collect()
    }

    fn location(tab: &Entity<FilesTab>, side: Side, cx: &mut VisualTestContext) -> String {
        tab.read_with(cx, |tab, _| {
            let at = tab.pane(side).at.clone().expect("the pane is somewhere");
            format!("{}:/{}", at.root, at.path)
        })
    }

    #[test]
    fn a_deep_folder_folds_its_path_into_one_crumb() {
        let places = crate::files::Places {
            roots: vec![(4, "C:".into())],
            home: None,
        };
        let seen = |at: &Location| {
            crumbs(at, Some(&places), &"Studio PC".into())
                .into_iter()
                .map(|(name, to)| format!("{name}={}", to.path))
                .collect::<Vec<_>>()
        };
        let users = Location::root(4).child("Users");
        assert_eq!(seen(&Location::root(4)), ["C:="]);
        assert_eq!(
            seen(&users.child("ada")),
            ["C:=", "Users=Users", "ada=Users/ada"]
        );
        assert_eq!(
            seen(&users.child("ada").child("Projects").child("Renders")),
            [
                "C:=",
                "…=Users/ada",
                "Projects=Users/ada/Projects",
                "Renders=Users/ada/Projects/Renders"
            ]
        );
    }

    /// Nothing keeps a pane in its home folder: Up climbs to the drive, and the computer's
    /// menu goes to any drive or back home.
    #[gpui_kit::test]
    fn a_pane_reaches_every_drive_and_the_folders_above_home(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Still, cx);
        tab.update(cx, |tab, _| {
            let places = tab.pane_mut(Side::Here).places.as_mut().unwrap();
            places.roots.push((2, "D:".into()));
        });
        let seen = |items: Vec<MenuItem>| items.iter().map(MenuItem::seen).collect::<Vec<_>>();
        assert_eq!(seen(places(&tab, Side::Here, cx)), ["Home ✓", "/", "D:"]);
        for _ in 0..4 {
            tab.update(cx, |tab, cx| tab.up(Side::Here, cx));
        }
        assert_eq!(location(&tab, Side::Here, cx), "1:/");
        assert_eq!(seen(places(&tab, Side::Here, cx)), ["Home", "/ ✓", "D:"]);
        let drive = places(&tab, Side::Here, cx).remove(2);
        cx.update(|window, cx| drive.choose(window, cx));
        assert_eq!(location(&tab, Side::Here, cx), "2:/");
        assert_eq!(seen(places(&tab, Side::Here, cx)), ["Home", "/", "D: ✓"]);
        let home = places(&tab, Side::Here, cx).remove(0);
        cx.update(|window, cx| home.choose(window, cx));
        assert_eq!(location(&tab, Side::Here, cx), "1:/Users/ada");
    }

    #[gpui_kit::test]
    fn folders_come_first_and_a_transfer_shows_what_it_brings(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Still, cx);
        assert_eq!(
            rows(&tab, Side::There, cx),
            [
                "Client",
                "brief.pdf",
                "logo-pack.zip",
                "notes.md",
                "renders-final.mov",
                "renders-proxy.mov (arriving)",
            ]
        );
    }

    #[gpui_kit::test]
    fn each_transfer_names_its_result_and_retry_in_the_accessibility_tree(cx: &mut TestAppContext) {
        use crate::files::{FilesSession, JobState};

        let (tab, cx) = tab(Sample::Still, cx);
        cx.simulate_accessibility_activation();
        tab.update(cx, |tab, cx| {
            let mut jobs = super::super::sample::jobs();
            jobs[0].state = JobState::Stopped;
            jobs[0].error = Some("the drive changed".into());
            jobs[1].state = JobState::Done;
            jobs[1].waiting_file = None;
            jobs[1].skipped_files = 1;
            tab.session.update(cx, |session, _| {
                *session = FilesSession::sample(tab.device.clone(), Phase::Live, jobs);
            });
            cx.notify();
        });
        cx.run_until_parked();
        let tree = cx.update(|window, _| window.debug_a11y_tree_json().expect("a Files tree"));
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let nodes = tree["nodes"].as_object().unwrap();
        for (role, item, result) in [
            ("Group", "renders-proxy.mov", "the drive changed"),
            ("Button", "renders-proxy.mov", "Try again"),
            ("Group", "renders-final.mov", "1 skipped · No files copied"),
        ] {
            let node = nodes
                .values()
                .find(|node| {
                    node["aria"]["role"] == role
                        && node["aria"]["label"].as_str().is_some_and(|label| {
                            let label = label.replace(['\u{2068}', '\u{2069}'], "");
                            label.contains(item) && label.contains(result)
                        })
                })
                .unwrap_or_else(|| panic!("missing {role} for {item} and {result}"));
            if role == "Button" {
                assert!(
                    node["aria"]["on_action"]
                        .as_array()
                        .is_some_and(|actions| actions.iter().any(|action| action == "Click"))
                );
            }
        }
    }

    #[gpui_kit::test]
    fn the_filter_keeps_matching_names_and_drops_the_selection(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Still, cx);
        let filter = tab.read_with(cx, |tab, _| tab.pane(Side::Here).filter.clone());
        cx.update(|window, cx| {
            filter.update(cx, |field, cx| field.focus(window, cx));
        });
        cx.simulate_input("CUT");
        cx.run_until_parked();
        assert_eq!(rows(&tab, Side::Here, cx), ["cut-v3.xml", "cut-v4.xml"]);
        assert!(selected(&tab, Side::Here, cx).is_empty());
    }

    #[gpui_kit::test]
    fn the_arrow_keys_move_and_shift_selects_a_run(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::FromSystem, cx);
        cx.update(|window, cx| {
            let focus = tab.read(cx).pane(Side::Here).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes("down down");
        assert_eq!(selected(&tab, Side::Here, cx), ["Stills"]);
        cx.simulate_keystrokes("shift-down shift-down");
        assert_eq!(
            selected(&tab, Side::Here, cx),
            ["Stills", "colour-notes.pdf", "cut-v3.xml"]
        );
        cx.simulate_keystrokes("escape");
        assert!(selected(&tab, Side::Here, cx).is_empty());
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        assert_eq!(selected(&tab, Side::Here, cx).len(), 9);
    }

    #[gpui_kit::test]
    fn a_drag_says_where_it_goes_until_it_leaves(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Still, cx);
        let over = |side, folder: Option<&str>| {
            FilesTab::target(
                side,
                folder.map(|name| name.to_owned().into()),
                Some(Side::Here),
                3,
            )
        };
        // Nothing dragged from a pane drops back into it.
        assert_eq!(over(Side::Here, None), None);
        tab.update(cx, |tab, cx| {
            // A folder row reports first, then its pane: the pane keeps the folder.
            tab.drag_over(
                over(Side::There, Some("Client")),
                Some((Side::There, Some("Client".into()))),
                cx,
            );
            tab.drag_over(over(Side::There, None), Some((Side::There, None)), cx);
            assert_eq!(
                tab.drop
                    .as_ref()
                    .and_then(|drop| drop.folder.clone())
                    .as_deref(),
                Some("Client")
            );
            // Leaving the row leaves the pane's target.
            tab.drag_over(None, Some((Side::There, Some("Client".into()))), cx);
            assert_eq!(
                tab.drop.as_ref().map(|drop| drop.folder.clone()),
                Some(None)
            );
            // Leaving the pane leaves nothing.
            tab.drag_over(None, Some((Side::There, None)), cx);
            assert_eq!(tab.drop, None);
        });
        // Files from the system's file manager can only go to the other computer.
        let refused = FilesTab::target(Side::Here, Some("Archive".into()), None, 2)
            .expect("a refusal is shown");
        assert!(refused.refused && refused.folder.is_none());
    }

    fn renaming(tab: &Entity<FilesTab>, cx: &mut VisualTestContext) -> Option<(String, String)> {
        tab.read_with(cx, |tab, cx| {
            tab.pane(Side::Here).renaming.as_ref().map(|renaming| {
                let text = renaming.field.read(cx).text(cx);
                (renaming.entry.name.to_string(), text.to_string())
            })
        })
    }

    fn problem(tab: &Entity<FilesTab>, cx: &mut VisualTestContext) -> Option<String> {
        tab.read_with(cx, |tab, _| match &tab.pane(Side::Here).problem {
            Some(Problem::Text(text) | Problem::Stale(text)) => Some(text.to_string()),
            None => None,
        })
    }

    #[gpui_kit::test]
    fn f2_names_the_item_in_its_row_and_escape_keeps_its_name(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::FromSystem, cx);
        cx.update(|window, cx| {
            let focus = tab.read(cx).pane(Side::Here).focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes("down down down f2");
        assert_eq!(
            renaming(&tab, cx),
            Some(("colour-notes.pdf".into(), "colour-notes.pdf".into()))
        );
        // Backspace edits the name; it doesn't leave the folder.
        cx.simulate_keystrokes("backspace backspace backspace backspace escape");
        cx.run_until_parked();
        assert_eq!(renaming(&tab, cx), None);
        assert_eq!(selected(&tab, Side::Here, cx), ["colour-notes.pdf"]);
        let at = tab.read_with(cx, |tab, _| tab.pane(Side::Here).at.clone().unwrap());
        assert_eq!(at.name(), Some("Renders"));
    }

    #[gpui_kit::test]
    fn a_name_no_computer_takes_is_refused_before_asking(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::FromSystem, cx);
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.start_rename(Side::Here, "readme.txt".into(), window, cx)
            })
        });
        cx.simulate_keystrokes("backspace backspace backspace backspace");
        cx.simulate_input("a/b");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(renaming(&tab, cx), None);
        assert_eq!(
            problem(&tab, cx).as_deref(),
            Some("A name can’t contain “\u{2068}/\u{2069}”.")
        );
        // A name another item has is refused too.
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.start_rename(Side::Here, "cut-v3.xml".into(), window, cx)
            })
        });
        cx.simulate_keystrokes("backspace backspace backspace backspace backspace");
        cx.simulate_input("4.xml");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            problem(&tab, cx).as_deref(),
            Some("There’s already an item named “\u{2068}cut-v4.xml\u{2069}” here.")
        );
    }

    #[gpui_kit::test]
    fn renaming_refuses_a_replacement_with_the_same_name(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::FromSystem, cx);
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.start_rename(Side::Here, "readme.txt".into(), window, cx);
                let pane = tab.pane_mut(Side::Here);
                let mut listing = pane.listing().unwrap().clone();
                let entry = listing
                    .entries
                    .iter_mut()
                    .find(|entry| entry.name.as_ref() == "readme.txt")
                    .unwrap();
                entry.token.ino = Some(entry.token.ino.unwrap_or_default().wrapping_add(1));
                pane.listed(listing);
            })
        });
        cx.simulate_input("new");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(renaming(&tab, cx), None);
        assert!(
            problem(&tab, cx).is_some_and(|text| text.contains("changed while you were renaming"))
        );
    }

    #[gpui_kit::test]
    fn the_item_menu_renames_the_item_it_opened_on(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::FromSystem, cx);
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.open_menu(
                    Side::Here,
                    Pointed::Item("grade.cube".into(), gpui_kit::point(px(40.), px(80.))),
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert_eq!(selected(&tab, Side::Here, cx), ["grade.cube"]);
        let menu = tab.read_with(cx, |tab, _| tab.menu.clone());
        assert!(menu.read_with(cx, |menu, _| menu.is_open()));
        // Rename is first for a file.
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        assert_eq!(
            renaming(&tab, cx).map(|(name, _)| name).as_deref(),
            Some("grade.cube")
        );
    }

    #[gpui_kit::test]
    fn the_other_computers_items_go_to_its_trash_only_after_asking(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Still, cx);
        let before = rows(&tab, Side::There, cx);
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.pane_mut(Side::There).selected = ["notes.md".into()].into_iter().collect();
                tab.remove_selection(Side::There, Removal::Trash, window, cx)
            })
        });
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(rows(&tab, Side::There, cx), before);
    }

    #[gpui_kit::test]
    async fn a_tab_without_running_transfers_closes_without_asking(cx: &mut TestAppContext) {
        let (tab, cx) = tab(Sample::Ended(crate::files::Ending::NotShared), cx);
        use crate::workbench::tabs::TabItem as _;
        let closing = cx.update(|window, cx| tab.update(cx, |tab, cx| tab.can_close(window, cx)));
        assert!(closing.await);
    }
}
