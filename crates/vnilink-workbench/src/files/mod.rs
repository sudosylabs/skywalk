// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Files on this computer and another, for the tab that shows them side by side.
//!
//! [`FilesSession`] connects to the other computer and asks to be let in to its Files service
//! ([`crate::connection`]), then follows the service: its transfers, and how the folder it
//! watches there changes. Every engine call that can wait runs in the background.
//!
//! A [`Disk`] is either side, read the same way: its places, a folder's [`Listing`], and
//! deleting what a listing showed. Copies always go through the other computer's service as
//! one transfer (a job) for the items of one folder, and the engine moves the bytes; the
//! session only asks for them and answers what a transfer asks ([`FilesSession::resolve`]).
//!
//! Like a desktop, nothing redials once it ends: the tab says why ([`Ending`]) and offers to
//! try again. Transfers keep what has arrived; opening the service again takes back the ones
//! it left stopped. Closing the tab closes the service in the background.

mod words;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{App, AppContext, Context, SharedString, Subscription, Task, WeakEntity};
use vnilink_app::{
    FfiConflictChoice, FfiDirPage, FfiEntryKind, FfiEntryToken, FfiError, FfiJobDirection,
    FfiJobSnapshot, FfiJobState, FfiServiceInfo, FfiServiceKind, FfiSessionPhase, FilesService,
    VnilinkCore,
};

pub use words::{entry_size, item_count, modified, now, size};

pub use crate::connection::Ending;
use crate::{
    computers::Device,
    connection::{self, Refused, Step},
    engine::Engine,
};

/// How often a live service is asked about its transfers and the folder it watches.
const LIVE_CHECK: Duration = Duration::from_millis(300);
/// The most entries a listing reads; a folder with more says it shows only these.
pub const MOST_ENTRIES: usize = 5000;
const PAGE: u16 = 500;

/// Which computer a pane or a transfer's end is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// This computer.
    Here,
    /// The computer the tab is for.
    There,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Here => Self::There,
            Self::There => Self::Here,
        }
    }
}

/// A folder on one computer: a root (`/` or a drive) and the path under it, `/`-separated,
/// empty for the root itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    pub root: u64,
    pub path: String,
}

impl Location {
    pub fn root(root: u64) -> Self {
        Self {
            root,
            path: String::new(),
        }
    }

    /// The folder `name` inside this one.
    pub fn child(&self, name: &str) -> Self {
        let path = match self.path.is_empty() {
            true => name.to_owned(),
            false => format!("{}/{name}", self.path),
        };
        Self {
            root: self.root,
            path,
        }
    }

    /// The folder this one is in; `None` for a root.
    pub fn parent(&self) -> Option<Self> {
        if self.path.is_empty() {
            return None;
        }
        let path = self
            .path
            .rsplit_once('/')
            .map_or(String::new(), |(parent, _)| parent.to_owned());
        Some(Self {
            root: self.root,
            path,
        })
    }

    /// Its folders from the root, each with the location it opens; the root's own is empty.
    pub fn parts(&self) -> Vec<(String, Location)> {
        let mut at = Location::root(self.root);
        let mut parts = Vec::new();
        for name in self.path.split('/').filter(|name| !name.is_empty()) {
            at = at.child(name);
            parts.push((name.to_owned(), at.clone()));
        }
        parts
    }

    /// Whether this is `folder` or a folder inside it.
    pub fn is_within(&self, folder: &Location) -> bool {
        self.root == folder.root
            && (folder.path.is_empty()
                || self.path == folder.path
                || self.path.starts_with(&format!("{}/", folder.path)))
    }

    /// Its own name; `None` for a root.
    pub fn name(&self) -> Option<&str> {
        self.path.rsplit('/').next().filter(|name| !name.is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    /// A link, copied as itself.
    Link,
    Other,
}

/// One item a listing showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: SharedString,
    pub kind: EntryKind,
    pub size: u64,
    /// When it last changed, in milliseconds since 1970; zero when the system didn't say.
    pub modified_ms: u64,
    /// What a change hands back, so the engine refuses a replaced item.
    pub token: FfiEntryToken,
}

impl Entry {
    pub fn is_folder(&self) -> bool {
        self.kind == EntryKind::Folder
    }
}

/// A folder's items, folders first, each group by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// The folder holds more than [`MOST_ENTRIES`].
    pub truncated: bool,
    /// Names that are not text, so they are not listed.
    pub unnamed: u64,
}

impl Listing {
    fn read(pages: impl FnMut(u64) -> Result<FfiDirPage, FfiError>) -> Result<Self, FfiError> {
        let mut pages = pages;
        let mut listing = Self::default();
        let mut offset = Some(0);
        while let Some(at) = offset {
            let page = pages(at)?;
            listing.unnamed += page.non_utf8_skipped;
            listing.truncated |= page.truncated;
            listing
                .entries
                .extend(page.entries.into_iter().map(|entry| Entry {
                    name: entry.name.into(),
                    kind: match entry.kind {
                        FfiEntryKind::File => EntryKind::File,
                        FfiEntryKind::Dir => EntryKind::Folder,
                        FfiEntryKind::Symlink => EntryKind::Link,
                        FfiEntryKind::Other => EntryKind::Other,
                    },
                    size: entry.size,
                    modified_ms: entry.mtime_ms,
                    token: entry.token,
                }));
            if listing.entries.len() >= MOST_ENTRIES {
                listing.truncated |= page.next_offset.is_some();
                listing.entries.truncate(MOST_ENTRIES);
                break;
            }
            offset = page.next_offset;
        }
        listing.sort();
        Ok(listing)
    }

    pub fn sort(&mut self) {
        self.entries.sort_by(|a, b| {
            b.is_folder()
                .cmp(&a.is_folder())
                .then_with(|| natural_key(&a.name).cmp(&natural_key(&b.name)))
        });
    }
}

/// The order a person expects names in: letters without case, so "b" follows "A".
fn natural_key(name: &str) -> (String, &str) {
    (name.to_lowercase(), name)
}

/// Where a pane starts on one computer: its roots, and its home folder when it has one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// Each root's id and name (`/` or a drive).
    pub roots: Vec<(u64, SharedString)>,
    pub home: Option<Location>,
}

impl Places {
    fn from(places: vnilink_app::FfiPlaces) -> Self {
        let home = places
            .folders
            .iter()
            .find(|folder| folder.kind == vnilink_app::FfiFolderKind::Home)
            .map(|folder| Location {
                root: folder.root,
                path: folder.path.clone(),
            });
        Self {
            roots: places
                .roots
                .into_iter()
                .map(|root| (root.id, root.name.into()))
                .collect(),
            home,
        }
    }

    /// Where a pane opens: home, else the first root.
    pub fn start(&self) -> Option<Location> {
        self.home
            .clone()
            .or_else(|| self.roots.first().map(|(id, _)| Location::root(*id)))
    }

    /// The name a root is shown by: `/`, or a drive's own such as `C:`.
    pub fn root_label(&self, root: u64) -> Option<SharedString> {
        self.roots
            .iter()
            .find(|(id, _)| *id == root)
            .map(|(_, name)| name.clone())
    }
}

/// One side's disk, read the same way whichever computer it is on. Every call blocks.
#[derive(Clone)]
pub enum Disk {
    Here(Arc<VnilinkCore>),
    There(Arc<FilesService>),
}

impl Disk {
    pub fn places(&self) -> Result<Places, FfiError> {
        match self {
            Self::Here(core) => core.places(),
            Self::There(service) => service.places(),
        }
        .map(Places::from)
    }

    pub fn list(&self, at: &Location) -> Result<Listing, FfiError> {
        Listing::read(|offset| match self {
            Self::Here(core) => core.list_dir(at.root, at.path.clone(), offset, PAGE),
            Self::There(service) => service.list(at.root, at.path.clone(), offset, PAGE),
        })
    }

    /// Makes the folder `name` in `at`; a name already there is refused.
    pub fn create_folder(&self, at: &Location, name: &str) -> Result<(), FfiError> {
        let (root, path, name) = (at.root, at.path.clone(), name.to_owned());
        match self {
            Self::Here(core) => core.create_dir(root, path, name),
            Self::There(service) => service.mkdir(root, path, name),
        }
    }

    /// Renames `entry` of `at` to `to`, in the same folder. A replaced item, and a name
    /// already there, are refused.
    pub fn rename(&self, at: &Location, entry: &Entry, to: &str) -> Result<(), FfiError> {
        let (root, path, name) = (at.root, at.path.clone(), entry.name.to_string());
        let (token, to) = (Some(entry.token), to.to_owned());
        match self {
            Self::Here(core) => core.rename_entry(root, path, name, token, to),
            Self::There(service) => service.rename(root, path, name, token, to),
        }
    }

    /// Takes `entry` of `at` away: to its computer's Trash with [`Removal::Trash`], where a
    /// place with no Trash refuses as `Unsupported`, or for good. A replaced item is refused.
    pub fn remove(&self, at: &Location, entry: &Entry, removal: Removal) -> Result<(), FfiError> {
        let (root, path, name) = (at.root, at.path.clone(), entry.name.to_string());
        let (token, trash) = (Some(entry.token), removal == Removal::Trash);
        match self {
            Self::Here(core) => core.delete_entry(root, path, name, token, trash),
            Self::There(service) => service.delete(root, path, name, token, trash),
        }
    }
}

/// How an item is taken away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// To its computer's Trash, where it can be put back from.
    Trash,
    /// For good.
    Delete,
}

/// Why a name can't be given to an item, before asking its computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    /// It has a character no computer takes in a name: `/`, `\`, `:` or nothing.
    Character(char),
    /// `.` and `..` name folders themselves.
    Reserved,
    TooLong,
}

/// The longest name, in bytes, every computer takes.
const LONGEST_NAME: usize = 255;

/// Checks a name as every computer would, so the pane can say what is wrong with it.
pub fn name_problem(name: &str) -> Option<NameProblem> {
    if name.is_empty() {
        return Some(NameProblem::Empty);
    }
    if name == "." || name == ".." {
        return Some(NameProblem::Reserved);
    }
    if name.len() > LONGEST_NAME {
        return Some(NameProblem::TooLong);
    }
    name.chars()
        .find(|c| matches!(c, '/' | '\\' | ':' | '\0'))
        .map(NameProblem::Character)
}

/// `base`, or `base 2`, `base 3` and on: the first that no item of `taken` goes by.
pub fn free_name<'a>(base: &str, taken: impl IntoIterator<Item = &'a str> + Clone) -> String {
    let free = |name: &str| !taken.clone().into_iter().any(|known| known == name);
    std::iter::once(base.to_owned())
        .chain((2..).map(|number| format!("{base} {number}")))
        .find(|name| free(name))
        .unwrap_or_else(|| base.to_owned())
}

/// Where the connection to the other computer's files is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    /// Someone at the other computer has to accept this one.
    Waiting,
    Live,
    /// The connection dropped and the engine is bringing it back.
    Reconnecting,
    Ended(Ending),
}

/// Where a transfer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    /// Reading what to copy.
    Preparing,
    /// Moving bytes; `started` is false until the first have moved.
    Moving {
        started: bool,
    },
    /// A name it copies is already there; the person decides.
    Deciding,
    /// Stopped; it keeps what has arrived and can resume.
    Stopped,
    Cancelled,
    Failed,
    Done,
}

impl JobState {
    /// Whether it still has work to do: it holds the service open.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Moving { .. } | Self::Deciding)
    }

    /// Whether it ended, so Clear Finished takes it away.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Cancelled | Self::Failed | Self::Done)
    }
}

/// One transfer with the other computer, as its row shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: u64,
    /// The side it copies to.
    pub to: Side,
    pub state: JobState,
    pub total_bytes: u64,
    /// Live progress. Only the accounting totals represent delivery.
    pub done_bytes: u64,
    pub accounting: Option<vnilink_app::FfiJobAccounting>,
    pub files_total: u64,
    pub files_done: u64,
    pub skipped_files: u64,
    pub skipped_symlinks: u64,
    /// The name a decision is about.
    pub waiting_file: Option<SharedString>,
    pub conflict: Option<vnilink_app::FfiConflictId>,
    pub current_file: Option<SharedString>,
    /// Why it stopped, failed or is trying again, in the engine's words.
    pub error: Option<SharedString>,
    /// The folder it copies into and the names it copies, when this computer asked for it.
    pub destination: Option<(Location, Vec<SharedString>)>,
    /// Bytes a second, from the last two checks, while it moves.
    pub rate: Option<f64>,
}

impl Job {
    fn from(job: FfiJobSnapshot, rate: Option<f64>) -> Self {
        let state = match job.state {
            FfiJobState::Preparing => JobState::Preparing,
            FfiJobState::Serving | FfiJobState::Transferring => JobState::Moving {
                started: job.done_bytes > 0 || job.state == FfiJobState::Transferring,
            },
            FfiJobState::WaitingDecision => JobState::Deciding,
            FfiJobState::Interrupted => JobState::Stopped,
            FfiJobState::Cancelled => JobState::Cancelled,
            FfiJobState::Failed => JobState::Failed,
            FfiJobState::Complete => JobState::Done,
        };
        let base = |path: String| -> SharedString {
            path.rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned()
                .into()
        };
        Self {
            id: job.id,
            to: match job.direction {
                FfiJobDirection::Upload => Side::There,
                FfiJobDirection::Download => Side::Here,
            },
            state,
            total_bytes: job.total_bytes,
            done_bytes: job.done_bytes,
            accounting: job.accounting,
            files_total: job.files_total,
            files_done: job.files_done,
            skipped_files: job.skipped_files,
            skipped_symlinks: job.skipped_symlinks,
            waiting_file: job.waiting_file.map(base),
            conflict: job.conflict,
            current_file: job.current_file.map(base),
            error: job.error.map(Into::into),
            destination: job.destination.map(|destination| {
                (
                    Location {
                        root: destination.root,
                        path: destination.folder,
                    },
                    destination
                        .items
                        .into_iter()
                        .map(|item| item.name.into())
                        .collect(),
                )
            }),
            rate,
        }
    }

    /// The work this transfer still intends to copy. Old records have
    /// counts but no skipped sizes, so cannot support an estimate.
    pub fn transfer_bytes(&self) -> Option<u64> {
        if self.skipped_files == 0 {
            return Some(self.total_bytes);
        }
        self.total_bytes.checked_sub(self.accounting?.skipped.bytes)
    }

    /// How far it is, from 0 to 1.
    pub fn progress(&self) -> f32 {
        match (
            self.state,
            self.transfer_bytes().unwrap_or(self.total_bytes),
        ) {
            (JobState::Done, _) => 1.,
            (_, 0) => 0.,
            (_, total) => (self.done_bytes as f64 / total as f64).min(1.) as f32,
        }
    }
}

/// What a copy asks for: the items `names` of the folder `from` on side `from_side`, into the
/// folder `into` on the other side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub from_side: Side,
    pub from: Location,
    pub names: Vec<String>,
    pub into: Location,
}

/// The open service, and what it gives back.
struct Open {
    core: Arc<VnilinkCore>,
    owner: FfiServiceInfo,
    closed: std::sync::Once,
    service: Arc<FilesService>,
    /// The jobs this service owns, plus failed claims it cannot list yet.
    initial: Vec<FfiJobSnapshot>,
    recovery: Vec<Job>,
}

// A successful background open may outlive the tab awaiting it. Normal
// closure already ran on the executor by the time the last reference drops.
impl Drop for Open {
    fn drop(&mut self) {
        self.close();
    }
}

impl Open {
    /// Attaches to and opens the Files service of a connection the other computer let this
    /// one in to, and takes back the transfers a lost service left. Blocks.
    fn attach(core: Arc<VnilinkCore>, connection: u64, generation: u64) -> Result<Self, FfiError> {
        let owner =
            core.attach_controller_service(connection, generation, FfiServiceKind::Files)?;
        let service = match core.open_files_service(owner.id, owner.generation) {
            Ok(service) => service,
            Err(error) => {
                core.retire_controller_service(&owner);
                return Err(error);
            }
        };
        // A failed claim is absent from jobs(). Merge both results before
        // the first frame so it immediately has a reason and a retry action.
        let (initial, recovery) = match service.resume_orphans().and_then(|recovered| {
            let initial = service.jobs()?;
            Ok((initial, recovery_errors(recovered)))
        }) {
            Ok(jobs) => jobs,
            Err(error) => {
                service.close();
                core.retire_controller_service(&owner);
                return Err(error);
            }
        };
        Ok(Self {
            core,
            owner,
            closed: std::sync::Once::new(),
            service,
            initial,
            recovery,
        })
    }

    fn close(&self) {
        self.closed.call_once(|| {
            self.service.watch(None);
            self.service.close();
            self.core.retire_controller_service(&self.owner);
        });
    }
}

/// A check of the live service.
struct Check {
    ended: Option<Ending>,
    reconnecting: bool,
    jobs: Option<(u64, Vec<FfiJobSnapshot>)>,
    folder: u64,
}

/// What happened, for the tab to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilesEvent {
    /// The service opened: read the other computer's places.
    Opened,
    /// The folder watched there changed.
    FolderChanged,
    /// A transfer finished: the folder it copied into has new items.
    Arrived(Side, Location),
}

impl gpui_kit::EventEmitter<FilesEvent> for FilesSession {}

/// One tab's connection to a computer's files.
pub struct FilesSession {
    device: Device,
    phase: Phase,
    core: Option<Arc<VnilinkCore>>,
    connection: Option<u64>,
    open: Option<Arc<Open>>,
    jobs: Vec<Job>,
    /// Failed claims are absent from this service's list. A failed resume
    /// after a successful claim can also have a more useful reason here.
    recovery: Vec<Job>,
    /// The last job revision read, and when each job's bytes were last seen.
    revision: Option<u64>,
    seen: Vec<(u64, u64, Instant)>,
    folder_revision: u64,
    connecting: Option<Task<()>>,
    watching: Option<Task<()>>,
    _release: Option<Subscription>,
}

impl FilesSession {
    pub fn new(device: Device, cx: &mut Context<Self>) -> Self {
        let release = cx.on_release(|this: &mut Self, cx: &mut App| this.close(cx));
        let mut this = Self::empty(device, Phase::Connecting);
        this._release = Some(release);
        this.connect(cx);
        this
    }

    /// A session shown as `phase` with `jobs`, without connecting, for a sample.
    pub fn sample(device: Device, phase: Phase, jobs: Vec<Job>) -> Self {
        let mut this = Self::empty(device, phase);
        this.jobs = jobs;
        this
    }

    fn empty(device: Device, phase: Phase) -> Self {
        Self {
            device,
            phase,
            core: None,
            connection: None,
            open: None,
            jobs: Vec::new(),
            recovery: Vec::new(),
            revision: None,
            seen: Vec::new(),
            folder_revision: 0,
            connecting: None,
            watching: None,
            _release: None,
        }
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    /// The other computer's disk, while the service is open.
    pub fn disk(&self) -> Option<Disk> {
        self.open
            .as_ref()
            .map(|open| Disk::There(open.service.clone()))
    }

    /// Watches `folder` on the other computer, so the tab hears when it changes.
    pub fn watch(&self, folder: Option<&Location>, cx: &mut Context<Self>) {
        let Some(open) = self.open.clone() else {
            return;
        };
        let folder = folder.map(|at| (at.root, at.path.clone()));
        cx.background_spawn(async move { open.service.watch(folder) })
            .detach();
    }

    /// Connects again after an ending.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Ended(_)) {
            self.connect(cx);
        }
    }

    /// Asks for `copy`, as one transfer; `done` hears whether the engine took it.
    pub fn copy(
        &mut self,
        copy: Copy,
        cx: &mut Context<Self>,
        done: impl FnOnce(Result<(), FfiError>, &mut App) + 'static,
    ) {
        let Some(open) = self.open.clone() else {
            return;
        };
        let asked = cx.background_spawn(async move {
            let Copy {
                from_side,
                from,
                names,
                into,
            } = copy;
            match from_side {
                Side::Here => open
                    .service
                    .upload(from.root, from.path, names, into.root, into.path),
                Side::There => open
                    .service
                    .download(from.root, from.path, names, into.root, into.path),
            }
        });
        cx.spawn(async move |this, cx| {
            let asked = asked.await.map(|_| ());
            if let Err(error) = &asked {
                tracing::info!(%error, "the copy was not started");
            }
            this.update(cx, |this, cx| {
                this.revision = None;
                done(asked, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Answers the decision transfer `job` waits on.
    pub fn resolve(
        &mut self,
        job: u64,
        conflict: vnilink_app::FfiConflictId,
        choice: FfiConflictChoice,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self
            .jobs
            .iter_mut()
            .find(|row| row.id == job && row.conflict == Some(conflict))
        else {
            return;
        };
        row.conflict = None;
        self.act(job, cx, move |service| {
            service
                .job_resolve(job, conflict, choice, false)
                .map(|_| ())
        });
    }

    pub fn cancel(&mut self, job: u64, cx: &mut Context<Self>) {
        self.act(job, cx, move |service| service.job_cancel(job).map(|_| ()));
    }

    pub fn resume(&mut self, job: u64, cx: &mut Context<Self>) {
        let recover = self.recovery.iter().any(|row| row.id == job);
        self.act(job, cx, move |service| {
            if recover {
                service.adopt_job(job)?;
            }
            service.job_resume(job).map(|_| ())
        });
    }

    /// Takes the finished transfers off the list.
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        let finished: Vec<u64> = self
            .jobs
            .iter()
            .filter(|job| job.state.is_finished())
            .map(|job| job.id)
            .collect();
        self.recovery.retain(|row| !finished.contains(&row.id));
        self.jobs.retain(|job| !job.state.is_finished());
        cx.notify();
        let Some(open) = self.open.clone() else {
            return;
        };
        cx.background_spawn(async move {
            for job in finished {
                if let Err(error) = open.service.job_forget(job) {
                    tracing::debug!(%error, "a finished transfer was not forgotten");
                }
            }
        })
        .detach();
    }

    fn act(
        &mut self,
        job: u64,
        cx: &mut Context<Self>,
        action: impl FnOnce(&FilesService) -> Result<(), FfiError> + Send + 'static,
    ) {
        let Some(open) = self.open.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let service = open.service.clone();
            let done = cx.background_spawn(async move { action(&service) }).await;
            this.update(cx, |this, cx| {
                if !this
                    .open
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(&open, active))
                {
                    return;
                }
                this.revision = None;
                this.recovery.retain(|row| row.id != job);
                if let Err(error) = done {
                    tracing::info!(%error, job, "the transfer did not take the answer");
                    if let Some(row) = this.jobs.iter_mut().find(|row| {
                        row.id == job && matches!(row.state, JobState::Stopped | JobState::Failed)
                    }) {
                        row.error = Some(error.to_string().into());
                        this.recovery.push(row.clone());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Connecting;
        cx.notify();
        let Some(core) = Engine::global(cx).read(cx).core() else {
            self.end(Ending::EngineClosed, cx);
            return;
        };
        self.core = Some(core.clone());
        let endpoint = self.device.id.to_string();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let opened = open(core, endpoint, this.clone(), cx).await;
            this.update(cx, |this, cx| match opened {
                Ok(open) => this.go_live(open, cx),
                Err(ending) => this.end(ending, cx),
            })
            .ok();
        }));
    }

    fn go_live(&mut self, mut open: Open, cx: &mut Context<Self>) {
        let initial = std::mem::take(&mut open.initial);
        self.recovery = std::mem::take(&mut open.recovery);
        let open = Arc::new(open);
        self.open = Some(open);
        self.phase = Phase::Live;
        self.revision = None;
        self.take_jobs(initial, cx);
        cx.emit(FilesEvent::Opened);
        self.watching = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some((open, revision, connection))) = this.read_with(cx, |this, _| {
                    this.open
                        .clone()
                        .map(|open| (open, this.revision, this.connection))
                }) else {
                    return;
                };
                let check = cx
                    .background_spawn(async move { check(&open, revision, connection) })
                    .await;
                if !matches!(
                    this.update(cx, |this, cx| this.checked(check, cx)),
                    Ok(true)
                ) {
                    return;
                }
                cx.background_executor().timer(LIVE_CHECK).await;
            }
        }));
        cx.notify();
    }

    /// Takes in a check of the live service; `false` once it has ended.
    fn checked(&mut self, check: Check, cx: &mut Context<Self>) -> bool {
        if let Some(ending) = check.ended {
            self.end(ending, cx);
            return false;
        }
        let phase = match check.reconnecting {
            true => Phase::Reconnecting,
            false => Phase::Live,
        };
        if self.phase != phase {
            self.phase = phase;
            cx.notify();
        }
        if check.folder != self.folder_revision {
            self.folder_revision = check.folder;
            cx.emit(FilesEvent::FolderChanged);
        }
        if let Some((revision, jobs)) = check.jobs {
            self.revision = Some(revision);
            self.take_jobs(jobs, cx);
        }
        true
    }

    fn take_jobs(&mut self, jobs: Vec<FfiJobSnapshot>, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut jobs: Vec<Job> =
            jobs.into_iter()
                .map(|job| {
                    let rate = self.seen.iter().find(|(id, ..)| *id == job.id).and_then(
                        |(_, done, at)| {
                            let seconds = now.duration_since(*at).as_secs_f64();
                            (seconds > 0. && job.done_bytes > *done)
                                .then(|| (job.done_bytes - done) as f64 / seconds)
                        },
                    );
                    let rate = rate.or_else(|| {
                        self.jobs
                            .iter()
                            .find(|known| known.id == job.id)
                            .and_then(|known| known.rate)
                    });
                    Job::from(job, rate)
                })
                .collect();
        include_recovery(&mut self.recovery, &mut jobs);
        for job in &jobs {
            let was_done = self
                .jobs
                .iter()
                .any(|known| known.id == job.id && known.state == JobState::Done);
            if job.state == JobState::Done
                && !was_done
                && let Some((into, _)) = &job.destination
            {
                cx.emit(FilesEvent::Arrived(job.to, into.clone()));
            }
        }
        self.seen = jobs
            .iter()
            .map(|job| (job.id, job.done_bytes, now))
            .collect();
        if self.jobs != jobs {
            self.jobs = jobs;
            cx.notify();
        }
    }

    fn end(&mut self, ending: Ending, cx: &mut Context<Self>) {
        if ending == Ending::Failed {
            tracing::warn!("the files ended for an unexpected reason");
        }
        self.phase = Phase::Ended(ending);
        self.connecting = None;
        self.watching = None;
        // What stopped stays on the list: it resumes once the service is open again.
        for job in &mut self.jobs {
            if job.state.is_active() {
                job.state = JobState::Stopped;
                job.rate = None;
            }
        }
        self.close(cx);
        cx.notify();
    }

    /// Closes the service in the background.
    fn close(&mut self, cx: &mut App) {
        self.connection = None;
        if let Some(open) = self.open.take() {
            cx.background_spawn(async move { open.close() }).detach();
        }
    }
}

fn recovery_errors(jobs: Vec<FfiJobSnapshot>) -> Vec<Job> {
    jobs.into_iter()
        .filter(|job| {
            matches!(job.state, FfiJobState::Interrupted | FfiJobState::Failed)
                && job.error.is_some()
        })
        .map(|job| Job::from(job, None))
        .collect()
}

/// Keep a recovery error visible until the owner actually makes progress.
fn include_recovery(recovery: &mut Vec<Job>, jobs: &mut Vec<Job>) {
    recovery.retain_mut(|pending| {
        if let Some(row) = jobs.iter_mut().find(|row| row.id == pending.id) {
            if row.state != pending.state {
                return false;
            }
            row.error = pending.error.clone();
        } else {
            // Adoption failed, so offer Resume even for a failed transfer.
            pending.state = JobState::Stopped;
            jobs.push(pending.clone());
        }
        true
    });
}

/// How the live service is doing now. Blocks.
fn check(open: &Open, revision: Option<u64>, connection: Option<u64>) -> Check {
    let phase = connection.map(|connection| {
        open.core
            .controller_session(connection)
            .map(|info| info.phase)
    });
    let reconnecting = matches!(phase, Some(Ok(FfiSessionPhase::Reconnecting)));
    let ended = match phase {
        Some(Ok(FfiSessionPhase::Failed { .. } | FfiSessionPhase::Closed) | Err(_)) => {
            Some(Ending::Lost)
        }
        _ if open.service.is_cancelled() => {
            Some(connection::service_ending(&open.core, &open.owner).unwrap_or(Ending::Lost))
        }
        _ => None,
    };
    let jobs = open.service.job_revision().ok().and_then(|now| {
        if revision == Some(now) {
            return None;
        }
        match open.service.jobs() {
            Ok(jobs) => Some((now, jobs)),
            Err(error) => {
                tracing::debug!(%error, "the transfers were not read");
                None
            }
        }
    });
    Check {
        ended,
        reconnecting,
        jobs,
        folder: open.service.folder_revision(),
    }
}

/// Connects to `endpoint`, waits to be let in, and opens its Files service.
async fn open(
    core: Arc<VnilinkCore>,
    endpoint: String,
    this: WeakEntity<FilesSession>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<Open, Ending> {
    let failed = |error: FfiError| {
        tracing::warn!(%error, "the files could not be opened");
        Ending::from_error(&error)
    };
    let told = move |step: Step, cx: &mut gpui_kit::AsyncApp| {
        this.update(cx, |this, cx| match step {
            Step::Begun(connection) => this.connection = Some(connection),
            Step::Waiting if this.phase == Phase::Connecting => {
                this.phase = Phase::Waiting;
                cx.notify();
            }
            Step::Answered if this.phase == Phase::Waiting => {
                this.phase = Phase::Connecting;
                cx.notify();
            }
            Step::Waiting | Step::Answered => {}
        })
        .is_ok()
    };
    let admitted = connection::admit(core.clone(), endpoint, FfiServiceKind::Files, cx, told)
        .await
        .map_err(|refused| match refused {
            Refused::Error(error) => failed(error),
            Refused::Unreachable | Refused::Gone => Ending::Lost,
        })?;
    cx.background_spawn(async move { Open::attach(core, admitted.connection, admitted.generation) })
        .await
        .map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_claim_survives_refresh_until_the_transfer_resumes() {
        let recovered = FfiJobSnapshot {
            id: 8,
            peer: "peer".into(),
            label: "report".into(),
            direction: FfiJobDirection::Download,
            sender: false,
            state: FfiJobState::Failed,
            total_bytes: 90,
            done_bytes: 15,
            accounting: None,
            files_total: 4,
            files_done: 1,
            resumed_files: 0,
            skipped_files: 1,
            skipped_symlinks: 2,
            waiting_file: None,
            conflict: None,
            current_file: None,
            error: Some("the transfer is busy".into()),
            destination: None,
        };
        let mut active = recovered.clone();
        active.id = 9;
        active.state = FfiJobState::Transferring;
        let mut recovery = recovery_errors(vec![recovered, active]);
        assert_eq!(recovery.len(), 1);
        let mut rows = vec![];
        include_recovery(&mut recovery, &mut rows);
        assert_eq!(rows[0].state, JobState::Stopped);
        assert_eq!(rows[0].error.as_deref(), Some("the transfer is busy"));
        assert_eq!(rows[0].files_done, 1);
        assert_eq!(rows[0].skipped_files, 1);
        assert_eq!(rows[0].skipped_symlinks, 2);
        rows[0].error = Some("the owner went away".into());
        include_recovery(&mut recovery, &mut rows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].error.as_deref(), Some("the transfer is busy"));
        rows[0].state = JobState::Moving { started: true };
        rows[0].error = None;
        include_recovery(&mut recovery, &mut rows);
        assert!(recovery.is_empty());
        assert!(rows[0].error.is_none());
        rows.clear();
        include_recovery(&mut recovery, &mut rows);
        assert!(rows.is_empty());
    }

    #[test]
    fn a_new_name_is_checked_as_every_computer_checks_one() {
        assert_eq!(name_problem(""), Some(NameProblem::Empty));
        assert_eq!(name_problem(".."), Some(NameProblem::Reserved));
        assert_eq!(name_problem("a:b"), Some(NameProblem::Character(':')));
        assert_eq!(name_problem(&"x".repeat(256)), Some(NameProblem::TooLong));
        assert_eq!(name_problem(".config"), None);
    }

    #[test]
    fn a_new_folder_takes_the_first_free_name() {
        let taken = ["untitled folder", "untitled folder 2", "notes"];
        assert_eq!(
            free_name("untitled folder", taken.iter().copied()),
            "untitled folder 3"
        );
        assert_eq!(free_name("New folder", taken.iter().copied()), "New folder");
    }

    #[test]
    fn a_location_knows_its_folders_and_parent() {
        let at = Location::root(7)
            .child("Users")
            .child("ada")
            .child("Renders");
        assert_eq!(at.path, "Users/ada/Renders");
        assert_eq!(at.name(), Some("Renders"));
        assert_eq!(
            at.parts()
                .into_iter()
                .map(|(name, at)| format!("{name}={}", at.path))
                .collect::<Vec<_>>(),
            ["Users=Users", "ada=Users/ada", "Renders=Users/ada/Renders"]
        );
        assert_eq!(at.parent().map(|at| at.path), Some("Users/ada".to_owned()));
        let home = Location::root(7).child("Users").child("ada");
        assert!(at.is_within(&home) && home.is_within(&home));
        assert!(at.is_within(&Location::root(7)));
        assert!(
            !Location::root(7)
                .child("Users")
                .child("adam")
                .is_within(&home)
        );
        assert!(!at.is_within(&Location::root(8)));
        assert_eq!(
            Location::root(7).child("a").parent(),
            Some(Location::root(7))
        );
        assert_eq!(Location::root(7).parent(), None);
        assert_eq!(Location::root(7).name(), None);
    }

    #[test]
    fn a_listing_puts_folders_first_and_ignores_case() {
        let token = FfiEntryToken {
            kind: vnilink_app::FfiTokenKind::Identity,
            dev: None,
            ino: None,
            born: None,
            fingerprint: None,
        };
        let entry = |name: &str, kind| vnilink_app::FfiFsEntry {
            name: name.to_owned(),
            kind,
            size: 1,
            mtime_ms: 0,
            token,
        };
        let mut pages = vec![
            FfiDirPage {
                entries: vec![
                    entry("b.txt", FfiEntryKind::File),
                    entry("Zeta", FfiEntryKind::Dir),
                ],
                total: 4,
                next_offset: Some(2),
                truncated: false,
                non_utf8_skipped: 1,
            },
            FfiDirPage {
                entries: vec![
                    entry("A.txt", FfiEntryKind::File),
                    entry("alpha", FfiEntryKind::Dir),
                ],
                total: 4,
                next_offset: None,
                truncated: false,
                non_utf8_skipped: 0,
            },
        ]
        .into_iter();
        let listing = Listing::read(|_| Ok(pages.next().expect("a page"))).expect("listed");
        let names: Vec<_> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_ref())
            .collect();
        assert_eq!(names, ["alpha", "Zeta", "A.txt", "b.txt"]);
        assert_eq!(listing.unnamed, 1);
        assert!(!listing.truncated);
    }
}
