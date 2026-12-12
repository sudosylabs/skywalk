// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! What a pane changes in its folder: an item's name, a new folder, and items taken away.
//!
//! A name is changed where the item is listed: its row turns into a field, Return or leaving
//! the field keeps the new name, Escape keeps the old one. A new folder takes the first free
//! name its computer would give one, and its row opens for naming at once. A name is checked
//! the way every computer checks one before it is asked for, so the pane can say what is
//! wrong with it.
//!
//! Taking items away moves them to their computer's Trash (the Recycle Bin on Windows).
//! This computer's items go without asking, since they can be put back from there; the other
//! computer's items are asked about first, since only someone at it can put them back. A
//! place with no Trash asks before deleting instead. Deleting for good always asks, with Cancel first. A change the drive
//! can't prove acts on the item listed is refused, and the pane says where it can be done.
//!
//! An item's menu (a right click, Shift+F10 or the Menu key) offers what the selection can
//! do; on the empty part of a pane it offers a new folder.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, Pixels, Point, PromptLevel, ScrollStrategy,
    SharedString, Subscription, WeakEntity, Window,
};
use vnilink_app::FfiError;

use super::{FilesTab, pane};
use crate::{
    computers::System,
    files::{Disk, Entry, Location, NameProblem, Removal, Side, free_name, name_problem},
    platform::Platform,
    ui::{FieldEvent, MenuEntry, MenuItem, TextField},
};

/// An item whose row is a field for its new name.
pub struct Renaming {
    pub(super) entry: Entry,
    folder: Location,
    pub(super) field: Entity<TextField>,
    _committed: Subscription,
}

/// Where a side's computer puts what is taken away, as that computer names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Trash,
    RecycleBin,
}

impl Bin {
    fn of(windows: bool) -> Self {
        match windows {
            true => Self::RecycleBin,
            false => Self::Trash,
        }
    }

    /// The selector the messages choose its words by.
    fn key(self) -> &'static str {
        match self {
            Self::Trash => "trash",
            Self::RecycleBin => "recycle",
        }
    }
}

/// A change refused, for the words that say so.
#[derive(Clone, Copy, Debug)]
enum Change {
    Rename,
    Remove(Removal, Bin),
}

impl Change {
    fn key(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::Remove(Removal::Trash, bin) => bin.key(),
            Self::Remove(Removal::Delete, _) => "delete",
        }
    }
}

/// Why taking items away is asked about first.
#[derive(Clone, Copy, Debug)]
enum Asking {
    /// Delete Permanently was chosen.
    Chosen,
    /// The items were to go to the Trash, but where they are has none.
    NoBin(Bin),
    /// The items go to the other computer's Trash, where only someone at it can put them
    /// back.
    ThereBin(Bin),
}

impl Asking {
    /// What is done once the question is answered yes.
    fn removal(self) -> Removal {
        match self {
            Self::ThereBin(_) => Removal::Trash,
            Self::Chosen | Self::NoBin(_) => Removal::Delete,
        }
    }
}

/// Where an item menu was asked for.
#[derive(Clone, Debug)]
pub enum Pointed {
    /// A right click on an item.
    Item(SharedString, Point<Pixels>),
    /// A right click on the pane where no item is.
    Empty(Point<Pixels>),
    /// The keyboard, for the selection.
    Keyboard,
}

/// What the open item menu is for, kept apart from the tab so its entries are built while
/// the tab is being changed.
pub struct MenuFor {
    tab: WeakEntity<FilesTab>,
    side: Side,
    items: Vec<Entry>,
    copy_to: Option<SharedString>,
    bin: Bin,
}

pub type MenuState = Rc<RefCell<Option<MenuFor>>>;

impl FilesTab {
    /// The Trash a side's items go to.
    pub(super) fn bin(&self, side: Side) -> Bin {
        Bin::of(match side {
            Side::Here => Platform::CURRENT == Platform::Windows,
            Side::There => self.device.system == Some(System::Windows),
        })
    }

    /// The selector for a side's operating system, which names a new folder.
    fn system_key(&self, side: Side) -> &'static str {
        let system = match side {
            Side::Here => Some(match Platform::CURRENT {
                Platform::MacOs => System::Macos,
                Platform::Windows => System::Windows,
                Platform::Linux => System::Linux,
            }),
            Side::There => self.device.system,
        };
        match system {
            Some(System::Macos) => "macos",
            Some(System::Windows) => "windows",
            Some(System::Linux) | None => "other",
        }
    }

    /// The selected items of a side, as listed.
    pub(super) fn selected_entries(&self, side: Side) -> Vec<Entry> {
        let pane = self.pane(side);
        pane.listing()
            .map(|listing| {
                listing
                    .entries
                    .iter()
                    .filter(|entry| pane.selected.contains(&entry.name))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn entry(&self, side: Side, name: &str) -> Option<Entry> {
        self.pane(side)
            .listing()?
            .entries
            .iter()
            .find(|entry| entry.name.as_ref() == name)
            .cloned()
    }

    /// Turns `name`'s row into a field for its new name.
    pub(super) fn start_rename(
        &mut self,
        side: Side,
        name: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(entry), Some(folder)) = (self.entry(side, &name), self.pane(side).at.clone())
        else {
            return;
        };
        let label = crate::language::messages(cx).files_rename_label(name.as_ref());
        let field = cx.new(|cx| {
            let mut field = TextField::new(label, window, cx).with_width(gpui_kit::px(260.));
            field.replace(name.clone(), window, cx);
            field
        });
        let committed = cx.subscribe_in(
            &field,
            window,
            move |this, _, event: &FieldEvent, window, cx| {
                if let FieldEvent::Committed = event {
                    this.commit_rename(side, window, cx);
                }
            },
        );
        field.update(cx, |field, cx| field.focus(window, cx));
        let pane = self.pane_mut(side);
        pane.selected = [name.clone()].into();
        pane.anchor = Some(name.clone());
        pane.cursor = Some(name.clone());
        pane.problem = None;
        pane.renaming = Some(Renaming {
            entry,
            folder,
            field,
            _committed: committed,
        });
        cx.notify();
    }

    /// Leaves the name as it was.
    pub(super) fn cancel_rename(
        &mut self,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_mut(side).renaming.take().is_some() {
            window.focus(&self.pane(side).focus, cx);
            cx.notify();
        }
    }

    /// Gives the item the name in its field, once that name is one its computer can take.
    fn commit_rename(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.pane_mut(side).renaming.take() else {
            return;
        };
        // Return leaves the keyboard on the list; a click elsewhere has already moved it.
        if renaming.field.read(cx).is_focused() {
            window.focus(&self.pane(side).focus, cx);
        }
        cx.notify();
        let to = renaming.field.read(cx).text(cx).trim().to_owned();
        let entry = renaming.entry;
        let at = renaming.folder;
        if to == entry.name.as_ref() || self.pane(side).at.as_ref() != Some(&at) {
            return;
        }
        // A folder watch can replace this row while the field keeps focus.
        // Hand the original token to the engine even if the row still matches.
        if self.entry(side, &entry.name).as_ref() != Some(&entry) {
            let problem = crate::language::messages(cx).files_rename_stale(entry.name.as_ref());
            self.pane_mut(side).problem = Some(pane::Problem::Stale(problem.into()));
            return;
        }
        let words = crate::language::messages(cx);
        let refused = match name_problem(&to) {
            Some(NameProblem::Empty) => Some(words.files_name_empty()),
            Some(NameProblem::Character(character)) => {
                Some(words.files_name_character(character.to_string()))
            }
            Some(NameProblem::Reserved) => Some(words.files_name_reserved(&to)),
            Some(NameProblem::TooLong) => Some(words.files_name_too_long()),
            // Another item has the name; the same one in other letters is a new name for it.
            None if self.entry(side, &to).is_some() => Some(words.files_name_taken(&to)),
            None => None,
        };
        if let Some(refused) = refused {
            self.pane_mut(side).problem = Some(pane::Problem::Text(refused.into()));
            return;
        }
        let Some(disk) = self.disk(side, cx) else {
            return;
        };
        let renamed = {
            let (entry, to, at) = (entry.clone(), to.clone(), at.clone());
            cx.background_spawn(async move { disk.rename(&at, &entry, &to) })
        };
        cx.spawn(async move |this, cx| {
            let renamed = renamed.await;
            this.update(cx, |this, cx| {
                if this.pane(side).at.as_ref() != Some(&at) {
                    return;
                }
                match renamed {
                    Ok(()) => {
                        let to = SharedString::from(to);
                        let pane = this.pane_mut(side);
                        pane.selected = [to.clone()].into();
                        pane.anchor = Some(to.clone());
                        pane.cursor = Some(to);
                    }
                    Err(FfiError::FileExists) => {
                        let taken = crate::language::messages(cx).files_name_taken(&to);
                        this.pane_mut(side).problem = Some(pane::Problem::Text(taken.into()));
                    }
                    Err(error) => {
                        tracing::info!(%error, ?side, "an item was not renamed");
                        let problem = this.change_problem(side, Change::Rename, &entry, &error, cx);
                        this.pane_mut(side).problem = Some(problem);
                    }
                }
                this.reload(side, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Makes a folder in a side's folder and opens its name for changing.
    pub(super) fn new_folder(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(disk), Some(at)) = (self.disk(side, cx), self.pane(side).at.clone()) else {
            return;
        };
        let base = crate::language::messages(cx).files_untitled_folder(self.system_key(side));
        let name = {
            let listing = self.pane(side).listing();
            let taken = listing
                .map(|listing| listing.entries.as_slice())
                .unwrap_or_default();
            free_name(&base, taken.iter().map(|entry| entry.name.as_ref()))
        };
        let made = {
            let name = name.clone();
            cx.background_spawn(async move {
                disk.create_folder(&at, &name)?;
                disk.list(&at).map(|listing| (at, listing))
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            this.update_in(cx, |this, window, cx| match made {
                Ok((at, listing)) if this.pane(side).at.as_ref() == Some(&at) => {
                    this.pane_mut(side).listed(listing);
                    let name = SharedString::from(name);
                    let index = this
                        .rows(side, cx)
                        .iter()
                        .position(|row| row.name() == &name);
                    if let Some(index) = index {
                        this.pane(side)
                            .scroll
                            .scroll_to_item(index, ScrollStrategy::Center);
                    }
                    this.start_rename(side, name, window, cx);
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::info!(%error, ?side, "a folder was not made");
                    let failed = crate::language::messages(cx).files_folder_failed();
                    this.pane_mut(side).problem = Some(pane::Problem::Text(failed.into()));
                    this.reload(side, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Takes a side's selection away: to the Trash, or for good after asking.
    pub(super) fn remove_selection(
        &mut self,
        side: Side,
        removal: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = self.selected_entries(side);
        if entries.is_empty() {
            return;
        }
        match (removal, side) {
            (Removal::Trash, Side::Here) => self.remove(side, entries, removal, window, cx),
            (Removal::Trash, Side::There) => {
                let bin = self.bin(side);
                self.ask_to_remove(side, entries, Asking::ThereBin(bin), window, cx)
            }
            (Removal::Delete, _) => self.ask_to_remove(side, entries, Asking::Chosen, window, cx),
        }
    }

    /// Asks before taking `entries` away, and takes them away on yes.
    fn ask_to_remove(
        &mut self,
        side: Side,
        entries: Vec<Entry>,
        asking: Asking,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let words = crate::language::messages(cx);
        let computer = self.computer(side, cx);
        let (title, detail) = match asking {
            Asking::Chosen => (
                match entries.as_slice() {
                    [entry] => words.files_delete_one(entry.name.as_ref(), computer.as_ref()),
                    _ => words.files_delete_many(entries.len(), computer.as_ref()),
                },
                match entries.iter().any(Entry::is_folder) {
                    true => words.files_delete_folder_detail(),
                    false => words.files_delete_detail(),
                },
            ),
            Asking::NoBin(bin) => (
                match entries.as_slice() {
                    [entry] => words.files_no_bin_one(entry.name.as_ref(), bin.key()),
                    _ => words.files_no_bin_many(entries.len(), bin.key()),
                },
                words.files_no_bin_detail(computer.as_ref()),
            ),
            Asking::ThereBin(bin) => (
                match entries.as_slice() {
                    [entry] => {
                        words.files_bin_there_one(entry.name.as_ref(), bin.key(), computer.as_ref())
                    }
                    _ => words.files_bin_there_many(entries.len(), bin.key(), computer.as_ref()),
                },
                words.files_bin_there_detail(computer.as_ref(), entries.len()),
            ),
        };
        let (level, confirm) = match asking {
            Asking::ThereBin(bin) => (PromptLevel::Warning, words.files_move_to_bin(bin.key())),
            Asking::Chosen | Asking::NoBin(_) => (PromptLevel::Critical, words.files_delete()),
        };
        // Cancel comes first, so Return doesn't take anything away.
        let answer = window.prompt(
            level,
            &title,
            Some(&detail),
            &[words.files_cancel().as_str(), confirm.as_str()],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() != Some(1) {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                this.remove(side, entries, asking.removal(), window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Takes `entries` away from a side's folder. What can't go to a Trash is asked about.
    fn remove(
        &mut self,
        side: Side,
        entries: Vec<Entry>,
        removal: Removal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(disk), Some(at)) = (self.disk(side, cx), self.pane(side).at.clone()) else {
            return;
        };
        let bin = self.bin(side);
        let removed = cx.background_spawn(async move { remove_each(&disk, &at, entries, removal) });
        cx.spawn_in(window, async move |this, cx| {
            let failed = removed.await;
            this.update_in(cx, |this, window, cx| {
                let (no_bin, refused): (Vec<_>, Vec<_>) =
                    failed.into_iter().partition(|(_, error)| {
                        removal == Removal::Trash && matches!(error, FfiError::Unsupported { .. })
                    });
                if let Some((entry, error)) = refused.first() {
                    tracing::info!(%error, ?side, "an item was not taken away");
                    let change = Change::Remove(removal, bin);
                    let problem = this.change_problem(side, change, entry, error, cx);
                    this.pane_mut(side).problem = Some(problem);
                }
                this.reload(side, cx);
                if !no_bin.is_empty() {
                    let entries = no_bin.into_iter().map(|(entry, _)| entry).collect();
                    this.ask_to_remove(side, entries, Asking::NoBin(bin), window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// What the pane says of a change its computer refused.
    fn change_problem(
        &self,
        side: Side,
        change: Change,
        entry: &Entry,
        error: &FfiError,
        cx: &App,
    ) -> pane::Problem {
        let words = crate::language::messages(cx);
        let (name, action) = (entry.name.as_ref(), change.key());
        let text = match (error, entry.is_folder(), side) {
            (FfiError::ExclusiveRenameUnavailable, _, _) => {
                words.files_exclusive_rename_unavailable(name)
            }
            (FfiError::UnprovenEntry, true, Side::There) => {
                words.files_unproven_folder_remote(name, action, self.device.name.as_ref())
            }
            (FfiError::UnprovenEntry, true, Side::Here) => match Platform::CURRENT {
                Platform::MacOs => words.files_unproven_folder_finder(name, action),
                Platform::Windows => words.files_unproven_folder_explorer(name, action),
                Platform::Linux => words.files_unproven_folder_local(name, action),
            },
            (FfiError::UnprovenEntry, false, _) => {
                return pane::Problem::Stale(words.files_unproven(name).into());
            }
            _ => match change {
                Change::Rename => words.files_rename_failed(name),
                Change::Remove(Removal::Trash, bin) => words.files_bin_failed(name, bin.key()),
                Change::Remove(Removal::Delete, _) => words.files_delete_failed(name),
            },
        };
        pane::Problem::Text(text.into())
    }

    /// Opens the item menu of a side: for the item pointed at, the empty pane, or the
    /// selection.
    pub(super) fn open_menu(
        &mut self,
        side: Side,
        pointed: Pointed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane(side).renaming.is_some() {
            return;
        }
        window.focus(&self.pane(side).focus, cx);
        let pane = self.pane_mut(side);
        let at = match &pointed {
            Pointed::Item(name, at) => {
                if !pane.selected.contains(name) {
                    pane.selected = [name.clone()].into();
                    pane.anchor = Some(name.clone());
                }
                pane.cursor = Some(name.clone());
                Some(*at)
            }
            Pointed::Empty(at) => {
                pane.selected.clear();
                pane.anchor = None;
                Some(*at)
            }
            Pointed::Keyboard => None,
        };
        let at = at.unwrap_or_else(|| {
            pane.cursor_bounds
                .get()
                .map(|bounds| {
                    bounds.bottom_left() + gpui_kit::point(gpui_kit::px(24.), gpui_kit::px(0.))
                })
                .unwrap_or_default()
        });
        let items = self.selected_entries(side);
        let live = self.sample || self.session.read(cx).phase() == &crate::files::Phase::Live;
        let copy_to =
            (live && self.pane(side.other()).at.is_some() && !items.is_empty()).then(|| {
                let words = crate::language::messages(cx);
                SharedString::from(
                    words.files_copy_to(items.len(), self.computer(side.other(), cx).as_ref()),
                )
            });
        self.menu_for.replace(Some(MenuFor {
            tab: cx.entity().downgrade(),
            side,
            items,
            copy_to,
            bin: self.bin(side),
        }));
        let by_key = matches!(pointed, Pointed::Keyboard);
        self.menu
            .update(cx, |menu, cx| menu.open_at(at, by_key, window, cx));
        cx.notify();
    }
}

/// Takes each entry away, and gives back those refused with why.
fn remove_each(
    disk: &Disk,
    at: &Location,
    entries: Vec<Entry>,
    removal: Removal,
) -> Vec<(Entry, FfiError)> {
    entries
        .into_iter()
        .filter_map(|entry| {
            disk.remove(at, &entry, removal)
                .err()
                .map(|error| (entry, error))
        })
        .collect()
}

/// The item menu's entries, for what [`FilesTab::open_menu`] kept.
pub fn menu_entries(state: &MenuState, cx: &App) -> Vec<MenuEntry> {
    let state = state.borrow();
    let Some(MenuFor {
        tab,
        side,
        items,
        copy_to,
        bin,
    }) = state.as_ref()
    else {
        return Vec::new();
    };
    let (side, bin) = (*side, *bin);
    let words = crate::language::messages(cx);
    let act = |run: fn(&mut FilesTab, Side, &mut Window, &mut Context<FilesTab>)| {
        let tab = tab.clone();
        move |window: &mut Window, cx: &mut App| {
            tab.update(cx, |tab, cx| run(tab, side, window, cx)).ok();
        }
    };
    let mut entries = Vec::new();
    match items.as_slice() {
        [] => {
            entries.push(
                MenuItem::new(
                    words.files_new_folder(),
                    act(|tab, side, window, cx| tab.new_folder(side, window, cx)),
                )
                .into_entry(),
            );
            return entries;
        }
        [item] => {
            if item.is_folder() {
                let (tab, name) = (tab.clone(), item.name.clone());
                entries.push(
                    MenuItem::new(words.files_open_item(), move |_, cx| {
                        tab.update(cx, |tab, cx| tab.open(side, name.clone(), cx))
                            .ok();
                    })
                    .into_entry(),
                );
            }
            let (tab, name) = (tab.clone(), item.name.clone());
            entries.push(
                MenuItem::new(words.files_rename(), move |window, cx| {
                    tab.update(cx, |tab, cx| {
                        tab.start_rename(side, name.clone(), window, cx)
                    })
                    .ok();
                })
                .into_entry(),
            );
        }
        _ => {}
    }
    if let Some(copy_to) = copy_to {
        let tab = tab.clone();
        entries.push(
            MenuItem::new(copy_to.clone(), move |_, cx| {
                tab.update(cx, |tab, cx| tab.copy_selection(side, cx)).ok();
            })
            .into_entry(),
        );
    }
    entries.push(MenuEntry::Separator);
    entries.push(
        MenuItem::new(
            words.files_move_to_bin(bin.key()),
            act(|tab, side, window, cx| tab.remove_selection(side, Removal::Trash, window, cx)),
        )
        .into_entry(),
    );
    entries.push(
        MenuItem::new(
            words.files_delete_permanently(),
            act(|tab, side, window, cx| tab.remove_selection(side, Removal::Delete, window, cx)),
        )
        .danger()
        .into_entry(),
    );
    entries
}
