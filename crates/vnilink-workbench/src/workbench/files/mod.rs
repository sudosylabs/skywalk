// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! The tab a computer's files open in: this computer's files on the left, the other's on the
//! right, and the transfers between them below.
//!
//! The tab owns a [`FilesSession`] for the other computer and a [`Pane`] for each side. A
//! pane browses one folder at a time; it selects with the pointer and the keys the system's
//! file manager uses, and deletes for good after asking. Copies go one way or the other:
//! the Copy button sends the selection into the other pane's folder, a drag from one pane
//! drops into the other pane's folder or onto a folder in it, and files dragged in from the
//! system's file manager drop onto the other computer's pane. While a drag is over a pane it
//! says where the items will go; a drop where nothing can go says why.
//!
//! The other pane shows why its files aren't there while the service isn't open. Transfers
//! stay on the list until Clear Finished; a stopped one resumes when asked, or when the
//! service opens again.

mod pane;
mod transfers;

use std::collections::BTreeSet;

use gpui_kit::{
    App, AppContext, Context, Entity, ExternalPaths, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, PromptLevel, Render, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, Task, UniformListScrollHandle, Window, div, prelude::FluentBuilder as _,
};
use vnilink_app::FfiError;

use self::pane::Contents;
pub use self::pane::Pane;
use crate::{
    computers::Device,
    engine::{Engine, EngineEvent},
    files::{
        Copy, Disk, Ending, Entry, EntryKind, FilesEvent, FilesSession, Job, JobState, Listing,
        Location, Phase, Places, Side,
    },
    icons::Icon,
    platform::Platform,
    theme::{Theme, space},
    ui::{FieldEvent, Tone},
    workbench::tabs::{TabItem, TabService},
};

/// Shows `device`'s files: its tab when one is open, else a new one.
pub fn show(tabs: &Entity<TabService>, device: Device, window: &mut Window, cx: &mut App) {
    let existing = tabs
        .read(cx)
        .tabs()
        .iter()
        .find(|tab| {
            tab.view()
                .downcast::<FilesTab>()
                .is_ok_and(|files| files.read(cx).device.id == device.id)
        })
        .map(|tab| tab.id());
    match existing {
        Some(id) => tabs.update(cx, |tabs, cx| tabs.select(id, window, cx)),
        None => {
            crate::workbench::tabs::open_new(tabs, window, cx, |window, cx| {
                FilesTab::new(device, window, cx)
            });
        }
    }
}

/// A folder on this computer the engine watches for the tab; dropping it stops the watch.
struct LocalWatch {
    id: u64,
    core: std::sync::Arc<vnilink_app::VnilinkCore>,
}

impl Drop for LocalWatch {
    fn drop(&mut self) {
        self.core.unwatch_folder(self.id);
    }
}

/// Items dragged out of a pane.
#[derive(Clone, Debug)]
pub struct DraggedItems {
    from_side: Side,
    from: Location,
    names: Vec<String>,
}

/// What a drag is over: a pane, a folder in it, and how many items would go.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DropTarget {
    side: Side,
    folder: Option<SharedString>,
    count: usize,
    /// Nothing dragged from outside can go to this computer's own pane.
    refused: bool,
}

/// A `--files` sample: the tab in one state, without connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    /// Three files selected here, two transfers below.
    Still,
    /// Three items dragged onto a folder on the other computer.
    ToThere,
    /// Two items dragged from the other computer into this one's folder.
    ToHere,
    /// Four files dragged in from the system's file manager.
    FromSystem,
    /// The other computer's files aren't shown, for this reason.
    Ended(Ending),
}

impl Sample {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "still" => Self::Still,
            "to-there" => Self::ToThere,
            "to-here" => Self::ToHere,
            "from-system" => Self::FromSystem,
            other => Self::Ended(Ending::sample(other)?),
        })
    }
}

pub struct FilesTab {
    device: Device,
    session: Entity<FilesSession>,
    /// This computer's pane, then the other's.
    panes: [Pane; 2],
    drop: Option<DropTarget>,
    /// The folder watched on this computer.
    local_watch: Option<LocalWatch>,
    /// A sample reads no disk.
    sample: bool,
    _subscriptions: Vec<Subscription>,
}

impl FilesTab {
    pub fn new(device: Device, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| FilesSession::new(device.clone(), cx));
        let mut this = Self::with_session(device, session, false, window, cx);
        this.start(Side::Here, cx);
        this
    }

    /// The tab in a [`Sample`] state, without connecting or reading a disk.
    pub fn sample(
        device: Device,
        sample: Sample,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (phase, jobs) = match sample {
            Sample::Ended(ending) => {
                let jobs = match ending {
                    Ending::Lost => vec![sample::stopped()],
                    _ => Vec::new(),
                };
                (Phase::Ended(ending), jobs)
            }
            _ => (Phase::Live, sample::jobs()),
        };
        let session = cx.new(|_| FilesSession::sample(device.clone(), phase, jobs));
        let mut this = Self::with_session(device, session, true, window, cx);
        sample::fill(&mut this, sample);
        this
    }

    fn with_session(
        device: Device,
        session: Entity<FilesSession>,
        sample: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panes = [
            Pane::new(Side::Here, window, cx),
            Pane::new(Side::There, window, cx),
        ];
        let mut subscriptions = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.subscribe(&session, Self::session_event),
            cx.subscribe(&Engine::global(cx), |this, _, event: &EngineEvent, cx| {
                if let EngineEvent::FolderChanged { watch } = event
                    && this
                        .local_watch
                        .as_ref()
                        .is_some_and(|local| local.id == *watch)
                {
                    this.reload(Side::Here, cx);
                }
            }),
        ];
        for pane in &panes {
            let side = pane.side;
            subscriptions.push(cx.subscribe(&pane.filter, move |this, _, event, cx| {
                if let FieldEvent::Edited = event {
                    this.pane_mut(side).filtered();
                    cx.notify();
                }
            }));
        }
        Self {
            device,
            session,
            panes,
            drop: None,
            local_watch: None,
            sample,
            _subscriptions: subscriptions,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    fn pane(&self, side: Side) -> &Pane {
        match side {
            Side::Here => &self.panes[0],
            Side::There => &self.panes[1],
        }
    }

    fn pane_mut(&mut self, side: Side) -> &mut Pane {
        match side {
            Side::Here => &mut self.panes[0],
            Side::There => &mut self.panes[1],
        }
    }

    /// The name a side's computer goes by: the platform's words for this one.
    fn computer(&self, side: Side, cx: &App) -> SharedString {
        let words = crate::language::messages(cx);
        match side {
            Side::There => self.device.name.clone(),
            Side::Here => match Platform::CURRENT {
                Platform::MacOs => words.files_this_mac(),
                Platform::Windows => words.files_this_pc(),
                Platform::Linux => words.files_this_computer(),
            }
            .into(),
        }
    }

    fn disk(&self, side: Side, cx: &App) -> Option<Disk> {
        if self.sample {
            return None;
        }
        match side {
            Side::Here => Engine::global(cx).read(cx).core().map(Disk::Here),
            Side::There => self.session.read(cx).disk(),
        }
    }

    fn session_event(
        &mut self,
        _: Entity<FilesSession>,
        event: &FilesEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            FilesEvent::Opened => {
                if self.pane(Side::There).at.is_some() {
                    self.reload(Side::There, cx);
                    let at = self.pane(Side::There).at.clone();
                    self.session
                        .update(cx, |session, cx| session.watch(at.as_ref(), cx));
                } else {
                    self.start(Side::There, cx);
                }
            }
            FilesEvent::FolderChanged => self.reload(Side::There, cx),
            FilesEvent::Arrived(side, into) => {
                if self.pane(*side).at.as_ref() == Some(into) {
                    self.reload(*side, cx);
                }
            }
        }
    }

    /// Reads a side's places, then opens its home folder.
    fn start(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(disk) = self.disk(side, cx) else {
            return;
        };
        self.pane_mut(side).contents = Contents::Reading;
        let reading = cx.background_spawn(async move { disk.places() });
        self.pane_mut(side).reading = Some(cx.spawn(async move |this, cx| {
            let places = reading.await;
            this.update(cx, |this, cx| match places {
                Ok(places) => {
                    let start = places.start();
                    this.pane_mut(side).places = Some(places);
                    match start {
                        Some(at) => this.go(side, at, false, cx),
                        None => {
                            this.pane_mut(side).contents = Contents::Failed;
                            cx.notify();
                        }
                    }
                }
                Err(error) => {
                    tracing::info!(%error, ?side, "the places were not read");
                    this.pane_mut(side).contents = Contents::Failed;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Opens `at` in a side's pane; `remember` keeps the folder it leaves for Back.
    fn go(&mut self, side: Side, at: Location, remember: bool, cx: &mut Context<Self>) {
        let pane = self.pane_mut(side);
        if remember && let Some(left) = pane.at.replace(at.clone()) {
            pane.history.push(left);
        } else {
            pane.at = Some(at.clone());
        }
        pane.selected.clear();
        pane.anchor = None;
        pane.problem = None;
        pane.contents = Contents::Reading;
        pane.scroll = UniformListScrollHandle::new();
        self.watch(side, &at, cx);
        self.reload(side, cx);
        cx.notify();
    }

    fn back(&mut self, side: Side, cx: &mut Context<Self>) {
        if let Some(at) = self.pane_mut(side).history.pop() {
            self.go(side, at, false, cx);
        }
    }

    fn up(&mut self, side: Side, cx: &mut Context<Self>) {
        if let Some(at) = self.pane(side).at.as_ref().and_then(Location::parent) {
            self.go(side, at, true, cx);
        }
    }

    fn watch(&mut self, side: Side, at: &Location, cx: &mut Context<Self>) {
        if self.sample {
            return;
        }
        match side {
            Side::There => self
                .session
                .update(cx, |session, cx| session.watch(Some(at), cx)),
            Side::Here => {
                let Some(core) = Engine::global(cx).read(cx).core() else {
                    return;
                };
                // The folder left stops being watched now; the new one once it is.
                self.local_watch = None;
                let at = at.clone();
                cx.spawn(async move |this, cx| {
                    let watching = cx
                        .background_spawn(async move {
                            let id = core.watch_folder(at.root, at.path)?;
                            Ok::<_, FfiError>(LocalWatch { id, core })
                        })
                        .await;
                    match watching {
                        // A tab closed meanwhile drops the watch, which stops it.
                        Ok(watch) => {
                            this.update(cx, |this, _| this.local_watch = Some(watch))
                                .ok();
                        }
                        Err(error) => tracing::debug!(%error, "the folder here is not watched"),
                    }
                })
                .detach();
            }
        }
    }

    /// Reads a side's folder again, keeping what is selected in it.
    fn reload(&mut self, side: Side, cx: &mut Context<Self>) {
        let (Some(disk), Some(at)) = (self.disk(side, cx), self.pane(side).at.clone()) else {
            return;
        };
        let reading =
            cx.background_spawn(async move { disk.list(&at).map(|listing| (at, listing)) });
        self.pane_mut(side).reading = Some(cx.spawn(async move |this, cx| {
            let listing = reading.await;
            this.update(cx, |this, cx| {
                let pane = this.pane_mut(side);
                match listing {
                    Ok((at, listing)) if pane.at.as_ref() == Some(&at) => pane.listed(listing),
                    Ok(_) => return,
                    Err(error) => {
                        tracing::info!(%error, ?side, "the folder was not read");
                        pane.contents = Contents::Failed;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Copies a side's selection into the other pane's folder.
    fn copy_selection(&mut self, from_side: Side, cx: &mut Context<Self>) {
        let pane = self.pane(from_side);
        let (Some(from), Some(into)) = (pane.at.clone(), self.pane(from_side.other()).at.clone())
        else {
            return;
        };
        let names = pane.selected.iter().map(ToString::to_string).collect();
        self.copy(
            Copy {
                from_side,
                from,
                names,
                into,
            },
            cx,
        );
    }

    fn copy(&mut self, copy: Copy, cx: &mut Context<Self>) {
        if copy.names.is_empty() {
            return;
        }
        let onto = copy.from_side.other();
        let this = cx.entity().downgrade();
        self.session.update(cx, |session, cx| {
            session.copy(copy, cx, move |asked, cx| {
                if asked.is_err() {
                    this.update(cx, |this, cx| {
                        this.pane_mut(onto).problem = Some(pane::Problem::Text(
                            crate::language::messages(cx).files_copy_failed().into(),
                        ));
                        cx.notify();
                    })
                    .ok();
                }
            })
        });
    }

    /// Takes items dropped onto a side's pane, or onto the folder `folder` in it.
    fn drop_items(
        &mut self,
        onto: Side,
        folder: Option<SharedString>,
        items: &DraggedItems,
        cx: &mut Context<Self>,
    ) {
        self.drop = None;
        cx.notify();
        if items.from_side == onto {
            return;
        }
        let Some(into) = self.pane(onto).at.clone() else {
            return;
        };
        let into = match folder {
            Some(folder) => into.child(&folder),
            None => into,
        };
        self.copy(
            Copy {
                from_side: items.from_side,
                from: items.from.clone(),
                names: items.names.clone(),
                into,
            },
            cx,
        );
    }

    /// Takes files dropped in from the system's file manager: they can go only to the other
    /// computer, and only from where VniLink reaches them.
    fn drop_paths(
        &mut self,
        onto: Side,
        folder: Option<SharedString>,
        paths: &ExternalPaths,
        cx: &mut Context<Self>,
    ) {
        self.drop = None;
        cx.notify();
        if onto == Side::Here {
            self.pane_mut(Side::Here).problem = Some(pane::Problem::Text(
                crate::language::messages(cx).files_drop_other_side().into(),
            ));
            return;
        }
        let (Some(core), Some(into)) = (
            Engine::global(cx).read(cx).core().filter(|_| !self.sample),
            self.pane(onto).at.clone(),
        ) else {
            return;
        };
        let into = match folder {
            Some(folder) => into.child(&folder),
            None => into,
        };
        let paths: Vec<String> = paths
            .paths()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let located = cx.background_spawn(async move {
            let mut groups: Vec<(Location, Vec<String>)> = Vec::new();
            let mut unreachable = false;
            for path in paths {
                match core.locate(path) {
                    Ok(Some(found)) => {
                        let from = Location {
                            root: found.root,
                            path: found.path,
                        };
                        match groups.iter_mut().find(|(at, _)| *at == from) {
                            Some((_, names)) => names.push(found.name),
                            None => groups.push((from, vec![found.name])),
                        }
                    }
                    Ok(None) | Err(_) => unreachable = true,
                }
            }
            (groups, unreachable)
        });
        cx.spawn(async move |this, cx| {
            let (groups, unreachable) = located.await;
            this.update(cx, |this, cx| {
                for (from, names) in groups {
                    this.copy(
                        Copy {
                            from_side: Side::Here,
                            from,
                            names,
                            into: into.clone(),
                        },
                        cx,
                    );
                }
                if unreachable {
                    this.pane_mut(Side::There).problem = Some(pane::Problem::Text(
                        crate::language::messages(cx)
                            .files_drop_unreachable()
                            .into(),
                    ));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Notes what a drag is over, from a pane (`folder` is `None`) or a folder in it.
    fn drag_over(
        &mut self,
        target: Option<DropTarget>,
        from: Option<(Side, Option<SharedString>)>,
        cx: &mut Context<Self>,
    ) {
        let next = match (target, &self.drop) {
            // A pane keeps the folder a row in it found.
            (Some(target), Some(current))
                if target.folder.is_none() && current.side == target.side =>
            {
                Some(current.clone())
            }
            (Some(target), _) => Some(target),
            // Leaving: only what the leaver set goes.
            (None, Some(current)) => match from {
                Some((side, folder)) if current.side == side && folder.is_none() => None,
                Some((side, folder)) if current.side == side && current.folder == folder => {
                    Some(DropTarget {
                        folder: None,
                        ..current.clone()
                    })
                }
                _ => Some(current.clone()),
            },
            (None, None) => None,
        };
        if next != self.drop {
            self.drop = next;
            cx.notify();
        }
    }

    /// Asks, then deletes a side's selection for good.
    fn delete_selection(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane(side);
        let (Some(disk), Some(at)) = (self.disk(side, cx), pane.at.clone()) else {
            return;
        };
        let entries: Vec<Entry> = pane
            .listing()
            .map(|listing| {
                listing
                    .entries
                    .iter()
                    .filter(|entry| pane.selected.contains(&entry.name))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if entries.is_empty() {
            return;
        }
        let words = crate::language::messages(cx);
        let computer = self.computer(side, cx);
        let title = match entries.as_slice() {
            [entry] => words.files_delete_one(entry.name.as_ref(), computer.as_ref()),
            _ => words.files_delete_many(entries.len(), computer.as_ref()),
        };
        let detail = match entries.iter().any(Entry::is_folder) {
            true => words.files_delete_folder_detail(),
            false => words.files_delete_detail(),
        };
        // Cancel comes first, so Return doesn't delete.
        let answer = window.prompt(
            PromptLevel::Critical,
            &title,
            Some(&detail),
            &[words.files_cancel().as_str(), words.files_delete().as_str()],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await.ok() != Some(1) {
                return;
            }
            let deleted = cx
                .background_spawn(async move {
                    entries.into_iter().find_map(|entry| {
                        disk.delete(&at, &entry).err().map(|error| (entry, error))
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some((entry, error)) = deleted {
                    tracing::info!(%error, ?side, "an item was not deleted");
                    let problem = this.deletion_problem(side, &entry, &error, cx);
                    this.pane_mut(side).problem = Some(problem);
                }
                this.reload(side, cx);
            })
            .ok();
        })
        .detach();
    }

    fn deletion_problem(
        &self,
        side: Side,
        entry: &Entry,
        error: &FfiError,
        cx: &App,
    ) -> pane::Problem {
        let words = crate::language::messages(cx);
        let name = entry.name.as_ref();
        match (error, entry.is_folder(), side) {
            (FfiError::UnprovenEntry, true, Side::There) => pane::Problem::Text(
                words
                    .files_unproven_folder_remote(name, self.device.name.as_ref())
                    .into(),
            ),
            (FfiError::UnprovenEntry, true, Side::Here) => pane::Problem::Text(
                match Platform::CURRENT {
                    Platform::MacOs => words.files_unproven_folder_finder(name),
                    Platform::Windows => words.files_unproven_folder_explorer(name),
                    Platform::Linux => words.files_unproven_folder_local(name),
                }
                .into(),
            ),
            (FfiError::UnprovenEntry, false, _) => {
                pane::Problem::Stale(words.files_unproven(name).into())
            }
            _ => pane::Problem::Text(words.files_delete_failed(name).into()),
        }
    }
}

impl Focusable for FilesTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.panes[0].focus.clone()
    }
}

impl TabItem for FilesTab {
    fn label(&self, _: &App) -> SharedString {
        self.device.name.clone()
    }

    fn icon(&self, _: &App) -> Icon {
        Icon::Files
    }

    fn presence(&self, cx: &App) -> Option<Tone> {
        Some(match self.session.read(cx).phase() {
            Phase::Live => Tone::Ok,
            Phase::Connecting | Phase::Waiting | Phase::Reconnecting => Tone::Waiting,
            Phase::Ended(_) => Tone::Idle,
        })
    }

    /// Transfers still running stop with the tab, so it asks first.
    fn can_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        let running = self
            .session
            .read(cx)
            .jobs()
            .iter()
            .any(|job| job.state.is_active());
        if !running || self.sample {
            return Task::ready(true);
        }
        let words = crate::language::messages(cx);
        let name = self.device.name.as_ref();
        let answer = window.prompt(
            PromptLevel::Warning,
            &words.files_close_title(name),
            Some(&words.files_close_detail(name)),
            &[
                words.files_cancel().as_str(),
                words.files_close_anyway().as_str(),
            ],
            cx,
        );
        cx.spawn(async move |_, _| answer.await.ok() == Some(1))
    }
}

impl Render for FilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A drag that ended outside every pane leaves nothing over them.
        if !cx.has_active_drag() && !self.sample {
            self.drop = None;
        }
        let theme = Theme::get(cx);
        let jobs = self.session.read(cx).jobs().to_vec();
        let words = crate::language::messages(cx);
        div()
            .id("files")
            .role(gpui_kit::Role::Region)
            .aria_label(SharedString::from(
                words.files_region(self.device.name.as_ref()),
            ))
            .size_full()
            .flex()
            .flex_col()
            .gap(space::S2H)
            .px(space::S2)
            .pb(space::S2)
            .bg(theme.colors.window)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(space::S2H)
                    .child(self.render_pane(Side::Here, window, cx))
                    .child(self.render_pane(Side::There, window, cx)),
            )
            .when(!jobs.is_empty(), |tab| {
                tab.child(self.render_transfers(&jobs, cx))
            })
    }
}

/// What a dragged pane item looks like under the pointer: its first name, and how many go.
struct DragGhost {
    name: SharedString,
    count: usize,
}

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let colors = &theme.colors;
        div()
            .flex()
            .items_center()
            .gap(space::S2)
            .ml(space::S5)
            .mt(space::S5)
            .py(space::S1H)
            .pl(space::S2)
            .pr(space::S2H)
            .rounded(theme.radius.md)
            .bg(colors.overlay)
            .shadow(theme.float())
            .text_size(crate::theme::text::SMALL)
            .text_color(colors.text)
            .child(Icon::File.render(crate::theme::size::ICON_SIDEBAR, colors.text_muted))
            .child(self.name.clone())
            .when(self.count > 1, |ghost| {
                ghost.child(
                    div()
                        .px(space::S1H)
                        .rounded(theme.radius.lg)
                        .bg(colors.ink)
                        .text_color(colors.on_ink)
                        .text_size(crate::theme::text::LABEL)
                        .child(self.count.to_string()),
                )
            })
    }
}

/// The sample tab's folders and transfers, as the design canvas shows them.
mod sample {
    use super::*;

    /// Milliseconds since 1970 for `hour`:`minute`, `days` ago, where this computer is.
    fn at(days: i64, hour: i8, minute: i8) -> u64 {
        let now = crate::files::now();
        let today = now
            .with()
            .hour(hour)
            .minute(minute)
            .second(0)
            .build()
            .map_or(now.timestamp(), |time| time.timestamp());
        (today.as_millisecond() - days * 86_400_000).max(0) as u64
    }

    fn entry(name: &str, folder: bool, size: u64, modified_ms: u64) -> Entry {
        Entry {
            name: name.to_owned().into(),
            kind: match folder {
                true => EntryKind::Folder,
                false => EntryKind::File,
            },
            size,
            modified_ms,
            token: vnilink_app::FfiEntryToken {
                kind: vnilink_app::FfiTokenKind::Identity,
                dev: None,
                ino: None,
                born: None,
                fingerprint: None,
            },
        }
    }

    fn incoming() -> Location {
        Location::root(1)
            .child("Users")
            .child("studio")
            .child("Desktop")
            .child("Incoming")
    }

    pub(super) fn jobs() -> Vec<Job> {
        let moving = Job {
            id: 1,
            to: Side::There,
            state: JobState::Moving { started: true },
            total_bytes: 3_100_000_000,
            done_bytes: 1_400_000_000,
            files_total: 5,
            files_done: 2,
            waiting_file: None,
            current_file: Some("renders-proxy.mov".into()),
            error: None,
            destination: Some((incoming(), vec!["renders-proxy.mov".into()])),
            rate: Some(48_000_000.),
        };
        let deciding = Job {
            id: 2,
            state: JobState::Deciding,
            done_bytes: 0,
            files_total: 1,
            files_done: 0,
            total_bytes: 1_700_000_000,
            waiting_file: Some("renders-final.mov".into()),
            current_file: None,
            destination: Some((incoming(), vec!["renders-final.mov".into()])),
            rate: None,
            ..moving.clone()
        };
        vec![moving, deciding]
    }

    pub(super) fn stopped() -> Job {
        Job {
            state: JobState::Stopped,
            rate: None,
            ..jobs()[0].clone()
        }
    }

    pub(super) fn fill(tab: &mut FilesTab, sample: Sample) {
        let home = |user: &str| Location::root(1).child("Users").child(user);
        let places = |user: &str| Places {
            roots: vec![(1, "/".into())],
            home: Some(home(user)),
        };
        let here = home("ada").child("Projects").child("Renders");
        let mut here_listing = Listing {
            entries: vec![
                entry("Archive", true, 0, at(0, 9, 12)),
                entry("Stills", true, 0, at(1, 16, 30)),
                entry("renders-final.mov", false, 1_700_000_000, at(0, 11, 40)),
                entry("renders-proxy.mov", false, 410_000_000, at(0, 11, 42)),
                entry("colour-notes.pdf", false, 2_100_000, at(0, 8, 3)),
                entry("cut-v3.xml", false, 88_000, at(6, 10, 0)),
                entry("cut-v4.xml", false, 91_000, at(5, 10, 0)),
                entry("grade.cube", false, 1_100_000, at(8, 10, 0)),
                entry("readme.txt", false, 3_000, at(12, 10, 0)),
            ],
            ..Listing::default()
        };
        here_listing.sort();
        let mut there_listing = Listing {
            entries: vec![
                entry("Client", true, 0, at(9, 10, 0)),
                entry("renders-final.mov", false, 1_600_000_000, at(7, 10, 0)),
                entry("brief.pdf", false, 640_000, at(10, 10, 0)),
                entry("logo-pack.zip", false, 12_000_000, at(11, 10, 0)),
                entry("notes.md", false, 4_000, at(13, 10, 0)),
            ],
            ..Listing::default()
        };
        there_listing.sort();
        let names = |names: &[&str]| -> BTreeSet<SharedString> {
            names
                .iter()
                .map(|name| SharedString::from(name.to_string()))
                .collect()
        };
        {
            let pane = tab.pane_mut(Side::Here);
            pane.places = Some(places("ada"));
            pane.history = vec![home("ada").child("Projects")];
            pane.at = Some(here);
            pane.listed(here_listing);
        }
        {
            let pane = tab.pane_mut(Side::There);
            pane.places = Some(places("studio"));
            pane.at = Some(incoming());
            if !matches!(sample, Sample::Ended(_)) {
                pane.listed(there_listing);
            }
        }
        let files = ["renders-final.mov", "renders-proxy.mov", "colour-notes.pdf"];
        match sample {
            Sample::Still | Sample::ToThere => tab.pane_mut(Side::Here).selected = names(&files),
            Sample::ToHere => {
                tab.pane_mut(Side::There).selected = names(&["renders-final.mov", "brief.pdf"])
            }
            Sample::FromSystem | Sample::Ended(_) => {}
        }
        tab.drop = match sample {
            Sample::ToThere => Some(DropTarget {
                side: Side::There,
                folder: Some("Client".into()),
                count: 3,
                refused: false,
            }),
            Sample::ToHere => Some(DropTarget {
                side: Side::Here,
                folder: None,
                count: 2,
                refused: false,
            }),
            Sample::FromSystem => Some(DropTarget {
                side: Side::There,
                folder: None,
                count: 4,
                refused: false,
            }),
            Sample::Still | Sample::Ended(_) => None,
        };
    }
}
