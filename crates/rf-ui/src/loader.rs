//! Lists and watches a tab's folder on a worker thread, and finds where to go when it is gone.
//! The inside of an archive is a folder as any other here, but that nothing watches it; a path as
//! a person writes it, which goes on into an archive (`C:\자료\사진.zip\2024`), is found there
//! ([`LoadEvent::Inside`]).
//!
//! Every [`Provider`] call blocks, so none of them runs on the UI thread: [`Loader::request`]
//! starts a worker thread and returns at once. The worker starts the folder's watch first and
//! then lists the folder (so no change between the two is lost), sorts the listing and reads
//! the free space. What it finds reaches the caller as [`LoadEvent`]s through a sink closure:
//! an `mpsc` channel in tests, `slint::invoke_from_event_loop` in the app. Each event carries
//! the generation of its [`LoadRequest`], which is how a tab drops the events of a folder it
//! has left.
//!
//! [`Loader::list_folders`] is the same work without the watch and the free space, for the
//! folder tree: one listing of the folders in a folder. [`Loader::list_names`] lists the names
//! of the folders in a folder that start with a prefix, for the address bar's lists (NAV-03),
//! at most a limit of them. [`Loader::follow`] works the same way for a link a tab opens, and
//! its result carries the tab's generation too.
//! Where something has a label or a tag ([`crate::stickers`]), the disks are asked what they are, and which
//! of the items have moved, once the list was sent ([`LoadEvent::Disk`], [`LoadEvent::Met`]).
//! [`Loader::nearest_existing_parent`], [`Loader::inspect_target`] and [`Loader::check_copy`]
//! block and are called on a worker thread.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use rf_archive::Format;
use rf_core::{Entry, EntryKind, Error, ErrorKind, Missing, Os, VPath};
use rf_jobs::{CopyFound, CreatedItem};
use rf_search::{LookedAgain, MAX_FOUND, Step, Walked, look_again, walk};
use rf_vfs::{
    CancelToken, Capabilities, Change, NameFolding, Provider, ShellPlace, SortSpec, TrashItem, Vfs,
    VisibilityFilter, WatchEvent, WatchHandle, fold_name, merge_entries, name_text, sort_by_name,
    trash_entry,
};

use crate::collections::Kept;
use crate::counting::desk::Desk;
use crate::format::shell_place_at;
use crate::gathered::{Source, is_gathered};
use crate::pane::{
    Aside, DeepRequest, OpenAction, Recheck, Row, Wearers, found_in, put_in_order, shared,
};
use crate::pick::TargetFacts;
use crate::settings::Found;
use crate::stickers::disks::DiskSeen;
use crate::stickers::meet::Met;

mod collected;
mod disks;
mod sought;
mod wearing;

pub use disks::{Proved, ShownList, Snapshot};
use sought::{query_again, query_below};

/// What a tab asks the [`Loader`] for: the listing of `path` in the order `sort`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadRequest {
    /// The tab's generation when it asked; every event of this request carries it.
    pub generation: u64,
    /// The folder to list and watch.
    pub path: VPath,
    /// The order the worker sorts the listing in.
    pub sort: SortSpec,
    /// What to find below the folder, however deep, in place of listing it: no watch then.
    pub deep: Option<Arc<DeepRequest>>,
    /// What is known of the items, for an order by it: a folder that is listed again comes in it. What they
    /// wear is made of `stickers` by the worker.
    pub aside: Aside,
    /// What the rows are when `path` is no folder but the address of items of many places
    /// ([`crate::gathered`]); `None` for any other path, and for a collection that is no more.
    pub kept: Option<Source>,
    /// The labels and tags there are, which tell what is to be asked of the disks; none for a list that
    /// shows none. The controller puts them in.
    pub stickers: Snapshot,
}

impl LoadRequest {
    /// What is known of the items for the order `sort`: what they wear too, when that looks at it. It
    /// may take a while: a worker calls it.
    fn aside_for(&self, sort: SortSpec) -> Aside {
        let mut aside = self.aside.clone();
        if sort.needs_labels() {
            let wearers = Wearers::new(&self.path, self.deep.is_some(), self.kept.as_ref());
            aside.worn = wearers.wear(&self.stickers.0);
        }
        aside
    }
}

/// What the address bar asks the [`Loader`] for ([`Loader::list_names`]): the names of the
/// folders in `folder` that start with `prefix`, as the user would see them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamesRequest {
    /// The generation of the list that asked; every event of this request carries it.
    pub generation: u64,
    /// The folder whose folders are listed.
    pub folder: VPath,
    /// The start of the names wanted ([`name_starts_with`]); empty for all of them.
    pub prefix: String,
    /// Which hidden folders count: those the panes show.
    pub filter: VisibilityFilter,
    /// How many names to send at most; the others are only counted.
    pub limit: usize,
    /// The system whose rule the prefix follows ([`name_starts_with`]).
    pub os: Os,
}

/// How many links a [`Loader::list_names`] follows at most, for each name it may send: links
/// that lead elsewhere than to folders do not make it follow links without end.
pub const MOST_FOLLOWED: usize = 2;

/// A folder a [`Loader::list_names`] found: its name, and whether it is a link (a symbolic link,
/// or a junction on Windows) that leads to a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderName {
    pub name: OsString,
    pub link: bool,
}

impl FolderName {
    /// A folder that is no link.
    pub fn folder(name: impl Into<OsString>) -> FolderName {
        FolderName {
            name: name.into(),
            link: false,
        }
    }
}

/// Whether the folder name `name` starts with `prefix`, typed into the path field, on `os`,
/// both folded as the file systems of `os` mostly compare names ([`rf_vfs::fold_name`]):
/// ignoring case on Windows and macOS, and on macOS the Unicode form too (a name in NFD, as
/// HFS+ writes it, starts with the NFC text an input method types); as spelled elsewhere.
pub fn name_starts_with(name: &OsStr, prefix: &str, os: Os) -> bool {
    NameStart::new(prefix, os).matches(name)
}

/// The start of a folder name typed into the path field, folded once by the rule of a system
/// ([`name_starts_with`]), to test many names against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameStart {
    folding: NameFolding,
    key: String,
}

impl NameStart {
    /// `prefix`, as the names of `os` are compared.
    pub fn new(prefix: &str, os: Os) -> NameStart {
        let folding = NameFolding::of(os);
        NameStart {
            folding,
            key: fold_name(OsStr::new(prefix), folding),
        }
    }

    /// Whether `name` starts with it. Where case counts, the name is not copied (only a name
    /// that is no Unicode, or one to compose to NFC, is).
    pub fn matches(&self, name: &OsStr) -> bool {
        if self.key.is_empty() {
            return true;
        }
        if self.folding.ignores_case() {
            fold_name(name, self.folding).starts_with(&self.key)
        } else {
            name_text(name, self.folding).starts_with(&self.key)
        }
    }
}

/// What the work of one [`LoadRequest`] reports, from a worker thread or the watch's thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadEvent {
    /// The whole folder, sorted by the request's `sort`. Sent once.
    Listed {
        generation: u64,
        entries: Vec<Entry>,
    },
    /// What a walk of the folders below the folder has found so far ([`LoadRequest::deep`]), all
    /// of it, in the order `sort`: the request's, or the one [`LoadTicket::set_sort`] gave
    /// since. Sent each time there is more, and once at the end with what the walk did.
    Found {
        generation: u64,
        sort: SortSpec,
        entries: Vec<Row>,
        done: Option<Walked>,
    },
    /// How far such a walk is: how many folders it has read, and how many items found.
    Searching {
        generation: u64,
        folders: u64,
        found: usize,
    },
    /// The folder could not be listed. No `Listed` or `Space` follows.
    Failed { generation: u64, kind: ErrorKind },
    /// The path asked for goes on into an archive, which is a file: what follows is of `path`,
    /// the same place as an address in that archive.
    Inside { generation: u64, path: VPath },
    /// The folder is in an archive that needs a password before it can be listed, in place of
    /// `Failed`: `path` is what the password unlocks (`Provider::unlock`).
    Locked { generation: u64, path: VPath },
    /// The folder is in the archive `file`, and whether a job can change that
    /// (`Capabilities::WRITE`). Sent each time such a folder is listed, right before `Listed`.
    Archive {
        generation: u64,
        file: VPath,
        changes: bool,
    },
    /// Children of the folder changed (the watch's `WatchEvent::Changes`). It can come before
    /// `Listed`, and can repeat what the listing already shows.
    Changes {
        generation: u64,
        changes: Vec<Change>,
    },
    /// What a look again at the items a job touched found ([`Loader::recheck`]), also when that
    /// is nothing: the next look waits for it ([`Tab::looked`](crate::pane::Tab::looked)).
    Rechecked {
        generation: u64,
        changes: Vec<Change>,
    },
    /// The watch may have lost changes: the folder must be listed again.
    Rescan { generation: u64 },
    /// The watch ended and no other change follows: the folder was removed, moved or replaced,
    /// or the watch failed while the folder is still there. The listing, if it is still
    /// running, still comes, so the ticket stays. [`Loader::nearest_existing_parent`] tells
    /// where to go; [`Handled::Vanished`](crate::pane::Handled::Vanished) has the whole
    /// protocol.
    Vanished { generation: u64 },
    /// The bytes the user can still write on the folder's volume. Sent after `Listed`, and
    /// only when the provider can tell.
    Space { generation: u64, available: u64 },
    /// The items of the trash, as its listing found them (`shell://trash`, NAV-16): the record
    /// of each row of the `Listed` that follows, named by its id, with the stamp that a restore
    /// or a delete for good checks before it acts (the item must still be the one the user saw).
    /// Sent once, right before that `Listed`. The trash cannot be watched: no `Changes` follow.
    TrashItems {
        generation: u64,
        items: Vec<TrashItem>,
    },
    /// The folders a [`Loader::list_names`] found, in the natural order of their names: at most
    /// its request's `limit` of them, how many more folders there are, and whether links were
    /// left unexamined (past the limit, or past the most links a listing follows), which may
    /// lead to more folders: with `more` at 0 and no link left, `names` are all there are.
    /// Sent once, in place of `Listed`; a listing that fails sends `Failed` instead.
    Names {
        generation: u64,
        names: Vec<FolderName>,
        more: usize,
        links_left: bool,
    },
    /// The disk that the folder is on, or one that items of the list may be on, as the labels and tags have
    /// to know it. Sent after `Listed`, and only where something is known of what is there; but before it for a
    /// list of all that wears a label or a tag. Who keeps the labels and tags takes it, not the tab.
    Disk {
        generation: u64,
        seen: Box<DiskSeen>,
    },
    /// The labels and tags that a list of all that wears one of them was found by, with the disks that were
    /// found for it. Sent before its `Listed`, and again when another disk answers.
    Wearing { generation: u64, stickers: Snapshot },
    /// Items with a label or a tag that are rows of the list now. Sent after the `Disk` they are on, maybe
    /// in parts.
    Met { generation: u64, met: Vec<Met> },
}

impl LoadEvent {
    /// The generation of the request this event answers.
    pub fn generation(&self) -> u64 {
        match self {
            LoadEvent::Listed { generation, .. }
            | LoadEvent::Found { generation, .. }
            | LoadEvent::Searching { generation, .. }
            | LoadEvent::Failed { generation, .. }
            | LoadEvent::Inside { generation, .. }
            | LoadEvent::Locked { generation, .. }
            | LoadEvent::Changes { generation, .. }
            | LoadEvent::Rechecked { generation, .. }
            | LoadEvent::Rescan { generation }
            | LoadEvent::Vanished { generation }
            | LoadEvent::Space { generation, .. }
            | LoadEvent::TrashItems { generation, .. }
            | LoadEvent::Archive { generation, .. }
            | LoadEvent::Names { generation, .. }
            | LoadEvent::Disk { generation, .. }
            | LoadEvent::Wearing { generation, .. }
            | LoadEvent::Met { generation, .. } => *generation,
        }
    }
}

/// Starts the worker threads that list and watch folders. Cloning is cheap.
#[derive(Clone, Debug)]
pub struct Loader {
    vfs: Vfs,
    /// The threads that ask the drives for the items of collections.
    asking: collected::Asking,
    /// What is known of the sizes of folders ([`Loader::minding`]).
    sizes: Option<Desk>,
}

impl Loader {
    /// A loader that reaches folders through `vfs`.
    pub fn new(vfs: Vfs) -> Loader {
        Loader {
            vfs,
            asking: collected::Asking::default(),
            sizes: None,
        }
    }

    /// The same loader, whose lists come only when what `sizes` knows of their folders is of the disk that is
    /// there now ([`Desk::listed`]): it shows with them.
    #[must_use]
    pub fn minding(self, sizes: Desk) -> Loader {
        Loader {
            sizes: Some(sizes),
            ..self
        }
    }

    /// Lists and watches `request.path` on a new worker thread and returns at once; may be
    /// called on the UI thread.
    ///
    /// The worker starts the watch (when the location can be watched), lists the folder,
    /// sorts it by `request.sort` and sends one `Listed` (or one `Failed`), then a `Space`.
    /// The watch goes on sending `Changes`, `Rescan` and finally `Vanished` until the ticket
    /// is dropped or cancelled. A watch that cannot start leaves the listing without live
    /// updates.
    ///
    /// For a request with [`LoadRequest::deep`] the worker walks the folders below instead: it
    /// starts no watch, and sends `Found` as it finds items and `Searching` now and then.
    ///
    /// `sink` is called one call at a time, and never after the ticket's
    /// [`LoadTicket::cancel`] has returned: on the worker thread or the watch's thread, or,
    /// when no worker thread can start, once with `Failed` on the calling thread before
    /// `request` returns. It must not block, since a cancel waits for a call in progress, and
    /// it must never cancel or drop its own ticket, or wait for anything that does: that would
    /// wait for the very call it is in.
    pub fn request(
        &self,
        request: LoadRequest,
        sink: impl FnMut(LoadEvent) + Send + 'static,
    ) -> LoadTicket {
        self.start(request, Mode::Live, sink)
    }

    /// Lists the folders in `request.path` once, on a new worker thread, for a node of the
    /// folder tree; returns at once, so it may be called on the UI thread.
    ///
    /// The worker sends one `Listed` with the folders alone (no file, no link), sorted by
    /// `request.sort`, or one `Failed`, and ends: it starts no watch and reads no free space.
    /// `sink` is called as for [`Loader::request`], and the ticket stops the listing the same
    /// way.
    pub fn list_folders(
        &self,
        request: LoadRequest,
        sink: impl FnMut(LoadEvent) + Send + 'static,
    ) -> LoadTicket {
        self.start(request, Mode::Folders, sink)
    }

    /// Lists the names of the folders in `request.folder` once, on a new worker thread, for a
    /// list of the address bar (NAV-03); returns at once, so it may be called on the UI thread.
    ///
    /// The worker keeps the folders and the links that `request.filter` shows and whose names
    /// start with `request.prefix` ([`name_starts_with`]), by name alone while it reads the
    /// folder, sorts them in the natural order of their names, and sends one `Names` with the
    /// first `request.limit` of them and the count of the rest, or one `Failed`, and ends. A
    /// link counts when it leads to a folder: the worker follows the links among the first
    /// `limit` names, at most [`MOST_FOLLOWED`] times `limit` of them, and no other; it says when
    /// it left links unexamined. However large the folder, the UI thread gets at most `limit`
    /// names, and the ticket stops the listing at its next batch (and between links).
    /// `sink` is called as for [`Loader::request`].
    pub fn list_names(
        &self,
        request: NamesRequest,
        sink: impl FnMut(LoadEvent) + Send + 'static,
    ) -> LoadTicket {
        let NamesRequest {
            generation,
            folder,
            prefix,
            filter,
            limit,
            os,
        } = request;
        let request = LoadRequest {
            generation,
            path: folder,
            sort: SortSpec::default(),
            deep: None,
            aside: Aside::default(),
            kept: None,
            stickers: Snapshot::default(),
        };
        let rule = NameRule {
            start: NameStart::new(&prefix, os),
            filter,
            limit,
        };
        self.start(request, Mode::Names(rule), sink)
    }

    /// Starts the worker of `request`, doing the work `mode` names.
    fn start(
        &self,
        request: LoadRequest,
        mode: Mode,
        sink: impl FnMut(LoadEvent) + Send + 'static,
    ) -> LoadTicket {
        let shared = Arc::new(Mutex::new(Shared {
            sink: Some(Box::new(sink)),
            watch: None,
            order: None,
        }));
        let ticket = LoadTicket {
            generation: request.generation,
            cancel: CancelToken::new(),
            shared: Arc::clone(&shared),
        };
        let worker = Worker {
            vfs: self.vfs.clone(),
            asking: self.asking.clone(),
            sizes: self.sizes.clone().filter(|_| mode == Mode::Live),
            mode,
            cancel: ticket.cancel.clone(),
            shared,
        };
        let generation = request.generation;
        let path = request.path.clone();
        let spawned = std::thread::Builder::new()
            .name("rf-ui-loader".into())
            .spawn(move || worker.run(request));
        if let Err(error) = spawned {
            let kind = Error::io("spawn the folder loader", path, error).kind();
            emit(&ticket.shared, LoadEvent::Failed { generation, kind });
        }
        ticket
    }

    /// Where a tab goes once the watch of its folder `path` has ended ([`LoadEvent::Vanished`]):
    /// `path` itself when it is a folder (it was replaced by a new one, or only its watch
    /// failed), which the tab then lists again; else the nearest folder above it that is there
    /// (for a place in an archive that is gone, the folder that held it); or `None` when none is
    /// left (a removed drive).
    ///
    /// Blocks; call it on a worker thread, a moment after the event, so that a folder replaced
    /// in one go (`rm -rf dist && mkdir dist`) is back by then.
    pub fn nearest_existing_parent(&self, path: &VPath) -> Option<VPath> {
        let mut candidate = Some(path.clone());
        while let Some(folder) = candidate {
            if is_folder(&self.vfs, &folder) {
                return Some(folder);
            }
            candidate = folder.above();
        }
        None
    }

    /// What became of the items `asked` names, and of the rows below them, in a list of what is
    /// below a folder: a [`Change::Upsert`] for each item a walk would find there now, and a
    /// [`Change::Removed`] for each other one. An item that cannot be looked at stays as it is,
    /// and so do the rows below a folder that cannot be read. Blocks; call it on a worker
    /// thread. Empty once `cancel` is cancelled.
    pub fn recheck(&self, asked: &Recheck, cancel: &CancelToken) -> Vec<Change> {
        let Ok(provider) = self.vfs.provider(&asked.folder) else {
            return Vec::new();
        };
        let touched: HashSet<&OsStr> = asked.items.iter().map(|item| &*item.name).collect();
        // The item of `touched` that `name` is, or is below: the outermost one.
        let under = |name: &OsStr| {
            Path::new(name)
                .ancestors()
                .filter_map(|path| touched.get(path.as_os_str()).copied())
                .last()
        };
        let mut rows: HashMap<&OsStr, Vec<&OsStr>> = HashMap::new();
        for row in &asked.rows {
            if let Some(item) = under(&row.name) {
                rows.entry(item).or_default().push(&row.name);
            }
        }
        let shown = |name: &OsStr| rows.get(name).is_some_and(|rows| rows.contains(&name));
        let was: HashSet<&OsStr> = asked
            .items
            .iter()
            .filter_map(|item| item.was.as_deref())
            .collect();
        let names = asked.rows.iter().map(|row| row.name.as_os_str());
        let listed: HashSet<&OsStr> = names.filter(|name| was.contains(name)).collect();
        let query = query_again(&self.vfs, asked, |name| listed.contains(name));
        // The names a rename has taken away, unless a later one gave them back: the disk may
        // still find the item under one that differs from its new name in case alone.
        let fold = |name: &OsStr| fold_name(name, NameFolding::CaseAndForm);
        let mut left: HashSet<&OsStr> = HashSet::new();
        for item in &asked.items {
            if let Some(was) = item.was.as_deref()
                && fold(was) == fold(&item.name)
            {
                left.insert(was);
                left.remove(&*item.name);
            }
        }
        let mut seen: HashSet<&OsStr> = HashSet::new();
        let mut changes = Vec::new();
        for item in &asked.items {
            let name = &*item.name;
            // The look at the folder it is in finds it too.
            if under(name) != Some(name) || !seen.insert(name) {
                continue;
            }
            let keep = shown(name) || item.was.as_deref().is_some_and(|was| listed.contains(was));
            let looked = if left.contains(name) {
                Ok(LookedAgain::default())
            } else {
                look_again(
                    provider.as_ref(),
                    &asked.folder,
                    name,
                    keep,
                    &query,
                    &asked.deep.scope,
                    MAX_FOUND,
                    cancel,
                )
            };
            if cancel.is_cancelled() {
                return Vec::new();
            }
            let Ok(LookedAgain { found, unread }) = looked else {
                continue;
            };
            let unread: HashSet<&Path> = unread.iter().map(PathBuf::as_path).collect();
            // A row that is there may be below a folder that was not read, or be a file whose
            // content was not.
            let cannot_tell = |row: &OsStr| {
                !unread.is_empty() && Path::new(row).ancestors().any(|at| unread.contains(at))
            };
            let there: HashSet<&OsStr> = found.iter().map(|entry| &*entry.name).collect();
            let below = rows.get(name).into_iter().flatten().copied();
            let gone: Vec<Change> = std::iter::once(name)
                .chain(below.filter(|row| *row != name))
                .filter(|row| !there.contains(row) && !cannot_tell(row))
                .map(|row| Change::Removed(row.to_owned()))
                .collect();
            changes.extend(gone);
            changes.extend(found.into_iter().map(Change::Upsert));
        }
        changes
    }

    /// The bytes free for writing on the drive of the folder `path`, when it can be told: what
    /// a listing reports after its entries ([`LoadEvent::Space`]), read again. Blocks; call it
    /// on a worker thread.
    pub fn free_space(&self, path: &VPath) -> Option<u64> {
        let provider = self.vfs.provider(path).ok()?;
        let space = provider.space(path).ok()??;
        Some(space.available)
    }

    /// How `made`, an item a copy job made that an undo could not send to the trash, and its
    /// original `original` are now ([`rf_jobs::check_copy`], which the delete of the copies
    /// runs again for each copy right before it deletes it): the copy beside what the job left
    /// and, while it is that, its original beside it. `at` is when the job ended, and `cancel`
    /// stops the look (the app ends): what is not looked at then cannot be told.
    ///
    /// Blocks (a large folder, a slow drive); call it on a worker thread.
    pub fn check_copy(
        &self,
        made: &CreatedItem,
        at: Option<SystemTime>,
        original: &VPath,
        cancel: &CancelToken,
    ) -> CopyFound {
        rf_jobs::check_copy(&self.vfs, made, at, original, cancel)
    }

    /// Which of `paths` can be put in a collection (FIND-07), and how many others cannot: those that
    /// are not there, and drives. What does not let itself be looked at can, and so can what a drive
    /// does not tell of in time.
    ///
    /// Blocks; call it on a worker thread.
    pub fn items_to_keep(&self, paths: &[VPath], most: usize) -> (Vec<Kept>, usize) {
        collected::to_keep(&self.vfs, &self.asking, paths, most)
    }

    /// What is at `path`, a folder of the last run that a tab is to show again: the folder (or
    /// a link to one); nothing, while the folders that held it are there; or nothing because
    /// its drive, share or volume is not there ([`Found::Offline`]): no folder above it is there
    /// (a Windows drive or share that is not connected), or it lies where the system puts
    /// removable and network volumes and the nearest folder there is at or above that place
    /// ([`volume_not_there`]: an unplugged one's folder goes). A list of items of many places is on no
    /// drive: its tab shows it, and tells itself when there is no such collection any more.
    ///
    /// Blocks (a slow or sleeping drive, a network folder); call it on a worker thread.
    pub fn look_at(&self, path: &VPath) -> Found {
        if is_gathered(path) {
            return Found::Folder;
        }
        if self.vfs.provider(path).is_err() {
            return Found::Offline;
        }
        if is_folder(&self.vfs, path) {
            return Found::Folder;
        }
        match why_missing(&self.vfs, path) {
            Missing::Gone => Found::Gone,
            Missing::Offline => Found::Offline,
        }
    }

    /// What is at `path`, a place a request from outside names (WINX-05): a folder, which a
    /// pane then opens; a drive or share that is not there now, which opens as a folder too
    /// and the pane tells of it; another item, whose folder opens with the item selected; or
    /// nothing at all.
    ///
    /// Blocks (a slow or sleeping drive, a network folder); call it on a worker thread.
    pub fn look_at_asked(&self, path: &VPath) -> Looked {
        match self.look_at(path) {
            Found::Folder => Looked::Folder,
            Found::Offline => Looked::Offline,
            // The folders above it are there, so the look at the item itself is quick.
            Found::Gone => match self.vfs.provider(path) {
                Ok(provider) if provider.stat(path).is_ok() => Looked::Item,
                _ => Looked::Gone,
            },
        }
    }

    /// What is at `typed`, a path typed into the destination picker, and where that is: a path that
    /// goes on into an archive, as people write it, is of a place in it. See
    /// [`Loader::inspect_target`].
    ///
    /// Blocks; call it on a worker thread.
    pub fn inspect_typed(&self, typed: VPath, from_dir: &VPath) -> (VPath, TargetFacts) {
        let facts = self.inspect_target(&typed, from_dir);
        let goes_on = typed.as_local().is_some()
            && matches!(
                facts.folder,
                Err(ErrorKind::NotFound | ErrorKind::NotADirectory)
            );
        match goes_on.then(|| into_archive(&self.vfs, &typed)).flatten() {
            Some(inside) => {
                let facts = self.inspect_target(&inside, from_dir);
                (inside, facts)
            }
            None => (typed, facts),
        }
    }

    /// What is at `target`, a folder the destination picker may copy or move items to that
    /// are in the folder `from_dir`: whether it is a folder (following links), whether its
    /// location takes changes, the room free there, and whether it is on the volume of
    /// `from_dir`. A target that is no folder tells only that.
    ///
    /// Blocks (a slow or sleeping drive, a network folder); call it on a worker thread.
    pub fn inspect_target(&self, target: &VPath, from_dir: &VPath) -> TargetFacts {
        let refused = |kind: ErrorKind| TargetFacts {
            folder: Err(kind),
            writable: false,
            available: None,
            same_volume: false,
            other_volume: false,
        };
        let provider = match self.vfs.provider(target) {
            Ok(provider) => provider,
            Err(error) => return refused(error.kind()),
        };
        let entry = match provider.stat_target(target) {
            Ok(entry) if entry.kind == EntryKind::Dir => entry,
            Ok(_) => return refused(ErrorKind::NotADirectory),
            Err(error) => return refused(error.kind()),
        };
        let writable = provider.capabilities(target).contains(Capabilities::WRITE);
        let available = provider
            .space(target)
            .ok()
            .flatten()
            .map(|space| space.available);
        let volumes = self
            .vfs
            .provider(from_dir)
            .ok()
            .filter(|source| source.scheme() == provider.scheme())
            .and_then(|source| source.stat_target(from_dir).ok())
            .and_then(|source| source.volume_id.zip(entry.volume_id));
        TargetFacts {
            folder: Ok(()),
            writable,
            available,
            same_volume: volumes.is_some_and(|(from, to)| from == to),
            other_volume: volumes.is_some_and(|(from, to)| from != to),
        }
    }

    /// Finds out on a new worker thread what opening the link at `link` does (the
    /// [`OpenAction::Follow`] of a row of the tab whose last request had `generation`) and
    /// hands it to `sink` with that generation; returns at once, so it may be called on the UI
    /// thread. The tab takes the result only if it still has `generation`: the user may have
    /// moved on while a slow link was looked up.
    ///
    /// `sink` is called once: on the worker thread, or on the calling thread, with the error,
    /// when no worker thread can start.
    pub fn follow(
        &self,
        generation: u64,
        link: VPath,
        sink: impl FnOnce(Followed) + Send + 'static,
    ) {
        // The worker takes the sink; if the worker cannot start, it is still here.
        let slot = Arc::new(Mutex::new(Some(sink)));
        let worker_slot = Arc::clone(&slot);
        let vfs = self.vfs.clone();
        let worker_link = link.clone();
        let spawned = std::thread::Builder::new()
            .name("rf-ui-follow".into())
            .spawn(move || {
                let result = resolve_link(&vfs, &worker_link);
                let sink = worker_slot
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(sink) = sink {
                    sink(Followed { generation, result });
                }
            });
        if let Err(error) = spawned {
            let kind = Error::io("spawn the link follower", link, error).kind();
            let sink = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(sink) = sink {
                sink(Followed {
                    generation,
                    result: Err(kind),
                });
            }
        }
    }
}

/// What [`Loader::follow`] found for a link opened in the tab whose request had `generation`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Followed {
    /// The tab's generation when it asked; a tab with another one by now drops the result.
    pub generation: u64,
    /// `Navigate` when the link leads to a folder, else `OpenFile`; the error's kind for a
    /// link to nothing, or one that cannot be followed.
    pub result: Result<OpenAction, ErrorKind>,
}

/// What opening the link at `link` does. Blocks.
fn resolve_link(vfs: &Vfs, link: &VPath) -> Result<OpenAction, ErrorKind> {
    let provider = vfs.provider(link).map_err(|error| error.kind())?;
    let target = provider.stat_target(link).map_err(|error| error.kind())?;
    Ok(if target.kind == EntryKind::Dir {
        OpenAction::Navigate(link.clone())
    } else {
        OpenAction::OpenFile(link.clone())
    })
}

/// Whether the link `name` in `folder` leads to a folder.
fn leads_to_folder(provider: &dyn Provider, folder: &VPath, name: &OsStr) -> bool {
    folder
        .join(name)
        .ok()
        .and_then(|link| provider.stat_target(&link).ok())
        .is_some_and(|target| target.kind == EntryKind::Dir)
}

/// What [`Loader::look_at_asked`] found at a place a request from outside names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked {
    /// A folder (or a link to one).
    Folder,
    /// An item that is no folder: a file, or a link that leads nowhere.
    Item,
    /// Nothing is there, though the folders above it are.
    Gone,
    /// Its drive, share or volume is not there now: it opens as a folder, and the pane tells.
    Offline,
}

impl Looked {
    /// What it means for a folder a tab is to show: an item is no folder, so the folder is
    /// gone.
    pub fn found(self) -> Found {
        match self {
            Looked::Folder => Found::Folder,
            Looked::Item | Looked::Gone => Found::Gone,
            Looked::Offline => Found::Offline,
        }
    }
}

/// What [`Loader::look_at`] found, for a look that tells no item apart from nothing.
impl From<Found> for Looked {
    fn from(found: Found) -> Looked {
        match found {
            Found::Folder => Looked::Folder,
            Found::Gone => Looked::Gone,
            Found::Offline => Looked::Offline,
        }
    }
}

/// Whether `path` is a folder, or a link to one. A place that does not tell is taken for one
/// ([`may_be_folder`]).
fn is_folder(vfs: &Vfs, path: &VPath) -> bool {
    // The window knows which collections and labels there are, and has asked for one of them.
    if is_gathered(path) {
        return true;
    }
    let Ok(provider) = vfs.provider(path) else {
        return false;
    };
    match provider.stat(path) {
        Ok(entry) if entry.kind == EntryKind::Dir => true,
        Ok(entry) if entry.kind == EntryKind::Symlink => provider
            .stat_target(path)
            .is_ok_and(|target| target.kind == EntryKind::Dir),
        Ok(_) => false,
        Err(error) => may_be_folder(error.kind()),
    }
}

/// Whether a place that a look at failed with `kind` is taken for a folder, whose pane then tells
/// what is in the way: one in an archive whose list is locked, as only its password tells; and one
/// in a folder that macOS keeps from the app, which hides even what kind of item it is.
fn may_be_folder(kind: ErrorKind) -> bool {
    is_locked(kind) || kind == ErrorKind::PrivacyDenied
}

/// Why nothing is at `path`, by the nearest folder above it that is there. Blocks.
fn why_missing(vfs: &Vfs, path: &VPath) -> Missing {
    let on_disk = path.outermost();
    let mut above = path.above();
    while let Some(folder) = above {
        if is_folder(vfs, &folder) {
            let mounts = match (on_disk.as_local(), folder.as_local()) {
                (Some(path), Some(nearest)) => volume_not_there(path, nearest),
                _ => false,
            };
            return if mounts {
                Missing::Offline
            } else {
                Missing::Gone
            };
        }
        above = folder.above();
    }
    Missing::Offline
}

/// What the file `path` is, or the one that a link there leads to: that one is read, so its size,
/// its time and where it is stored are what counts. Of a link that cannot be followed, the link.
/// Blocks.
pub fn followed(provider: &dyn Provider, path: &VPath) -> rf_core::Result<Entry> {
    let entry = provider.stat(path)?;
    if entry.kind != EntryKind::Symlink {
        return Ok(entry);
    }
    Ok(provider.stat_target(path).unwrap_or(entry))
}

/// Whether what failed with `kind` needs a password.
pub fn is_locked(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::PasswordNeeded | ErrorKind::PasswordWrong)
}

/// The address of `path` in the archive that one of the names in it is the file of: the way
/// people write a place in an archive reads as a path of the disk ([`VPath`]'s `Display`). `None`
/// for a path with no archive in it. Blocks.
fn into_archive(vfs: &Vfs, path: &VPath) -> Option<VPath> {
    let provider = vfs.provider(path).ok()?;
    let mut after: Vec<OsString> = Vec::new();
    let mut file = path.clone();
    loop {
        let name = file.file_name()?.to_os_string();
        let is_file = |file: &VPath| {
            provider
                .stat_target(file)
                .is_ok_and(|entry| entry.kind == EntryKind::File)
        };
        if Format::is_archive_name(&name) && is_file(&file) {
            break;
        }
        after.push(name);
        file = file.parent()?;
    }
    let mut inside = VPath::archive(&file);
    for name in after.iter().rev() {
        inside = inside.join(name).ok()?;
    }
    // Another archive may be in it.
    let deeper = (!is_folder(vfs, &inside)).then(|| into_archive(vfs, &inside));
    Some(deeper.flatten().unwrap_or(inside))
}

/// The cancel tokens of the workers' looks at copies and their originals
/// ([`Loader::check_copy`]). Each look has its own: the next one cancels it, since a newer
/// check replaces it and its answer would be dropped, and [`CopyChecks::stop`] cancels it and
/// every look that starts after, as the app ends.
#[derive(Debug, Default)]
pub struct CopyChecks {
    current: CancelToken,
    stopped: bool,
}

impl CopyChecks {
    /// The token of a new look; the look before it stops. Once stopped, it is cancelled
    /// already.
    pub fn start(&mut self) -> CancelToken {
        self.current.cancel();
        self.current = CancelToken::new();
        if self.stopped {
            self.current.cancel();
        }
        self.current.clone()
    }

    /// Stops the look under way, and any that starts later: the app ends.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.current.cancel();
    }
}

/// Whether `folder` is where the system puts the folders of removable and network volumes:
/// `/Volumes` (macOS), `/media`, `/media/<user>`, `/run/media/<user>` and `/mnt` (Linux). A
/// folder missing right below it is a volume that is not there.
pub fn holds_volumes(folder: &Path) -> bool {
    let mut parts = folder.components();
    if parts.next() != Some(Component::RootDir) {
        return false;
    }
    let names: Vec<&OsStr> = parts.map(Component::as_os_str).collect();
    let names: Vec<Option<&str>> = names.iter().map(|name| name.to_str()).collect();
    matches!(
        names.as_slice(),
        [Some("Volumes" | "media" | "mnt")]
            | [Some("media"), Some(_)]
            | [Some("run"), Some("media"), Some(_)]
    )
}

/// Whether `path`, missing, whose nearest folder that is there is `nearest`, is on a
/// removable or network volume that is not there: a folder where the system puts such volumes
/// ([`holds_volumes`]) holds it, and is `nearest` or is missing too (after a restart,
/// `/run/media/<user>` is made only once a volume is).
pub fn volume_not_there(path: &Path, nearest: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|folder| holds_volumes(folder) && folder.starts_with(nearest))
}

/// The running work of one [`Loader::request`]. Dropping it cancels the work.
#[must_use = "dropping the ticket stops the listing and the watch at once"]
pub struct LoadTicket {
    generation: u64,
    cancel: CancelToken,
    shared: Arc<Mutex<Shared>>,
}

impl LoadTicket {
    /// The generation of the request this ticket runs.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The rows of a walk under way ([`LoadRequest::deep`]) come in the order `sort` from now
    /// on, those found already too. Nothing for other work, whose rows come once.
    pub fn set_sort(&self, sort: SortSpec) {
        lock(&self.shared).order = Some(sort);
    }

    /// Stops the work: the listing stops at its next batch, the watch stops, and the sink is
    /// dropped. Once this returns the sink is not called again. Quick, so the UI thread may
    /// call it (and drop the ticket); calling it again does nothing.
    pub fn cancel(&self) {
        self.cancel.cancel();
        // Taken out under the lock, dropped after it: dropping the watch waits for a watch
        // event in progress, which may be waiting for this lock to call the sink.
        let (sink, watch) = {
            let mut shared = lock(&self.shared);
            (shared.sink.take(), shared.watch.take())
        };
        drop(watch);
        drop(sink);
    }
}

impl Drop for LoadTicket {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl fmt::Debug for LoadTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadTicket")
            .field("generation", &self.generation)
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// The sink type [`Loader::request`] stores.
type Sink = Box<dyn FnMut(LoadEvent) + Send>;

/// What a ticket shares with its worker and its watch.
struct Shared {
    /// `None` once the ticket is cancelled.
    sink: Option<Sink>,
    /// The folder's watch, kept here so that the ticket, not the sink, drops it.
    watch: Option<WatchHandle>,
    /// The order a walk is to bring its rows in from now on, until it has seen it.
    order: Option<SortSpec>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Calls the sink with `event`, unless the ticket is cancelled.
fn emit(shared: &Mutex<Shared>, event: LoadEvent) {
    if let Some(sink) = lock(shared).sink.as_mut() {
        sink(event);
    }
}

/// What a worker does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    /// A tab's folder ([`Loader::request`]): the watch, the listing and the free space.
    Live,
    /// A tree node's folders ([`Loader::list_folders`]): the listing of the folders alone.
    Folders,
    /// The names of some folders in a folder, for the address bar ([`Loader::list_names`]).
    Names(NameRule),
}

/// Which folders a [`Mode::Names`] listing keeps, and how many of their names it sends.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NameRule {
    /// The start of the names wanted, folded once.
    start: NameStart,
    filter: VisibilityFilter,
    limit: usize,
}

impl NameRule {
    /// What the listing keeps of `entry`: its name, when it is a folder or a link (which may
    /// lead to one) that the filter shows and whose name starts with the prefix.
    fn candidate(&self, entry: Entry) -> Option<FolderName> {
        let link = match entry.kind {
            EntryKind::Dir => false,
            EntryKind::Symlink => true,
            EntryKind::File | EntryKind::Other => return None,
        };
        (self.filter.is_visible(&entry) && self.start.matches(&entry.name)).then_some(FolderName {
            name: entry.name,
            link,
        })
    }
}

/// The worker thread's part of one request.
struct Worker {
    vfs: Vfs,
    asking: collected::Asking,
    /// That of the loader, for a list that may show sizes.
    sizes: Option<Desk>,
    mode: Mode,
    cancel: CancelToken,
    shared: Arc<Mutex<Shared>>,
}

impl Worker {
    fn run(self, mut request: LoadRequest) {
        let generation = request.generation;
        let mut done = self.work(&request);
        // The path may go on into an archive, which no folder of the disk does.
        if let Err(error) = &done
            && request.path.as_local().is_some()
            && matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
            && !self.cancel.is_cancelled()
            && let Some(path) = into_archive(&self.vfs, &request.path)
        {
            // It is of the file, if it started. Dropped after the lock.
            let watch = lock(&self.shared).watch.take();
            drop(watch);
            request.path = path.clone();
            emit(&self.shared, LoadEvent::Inside { generation, path });
            done = self.work(&request);
        }
        let Err(error) = done else {
            return;
        };
        if self.cancel.is_cancelled() {
            return;
        }
        let kind = error.kind();
        let event = match error {
            Error::Io { path, .. } if self.mode == Mode::Live && is_locked(kind) => {
                LoadEvent::Locked { generation, path }
            }
            _ => LoadEvent::Failed { generation, kind },
        };
        emit(&self.shared, event);
    }

    /// Does what `request` asks, once, for its path as it is, and sends all of it but why it
    /// failed. What was cancelled did not fail.
    fn work(&self, request: &LoadRequest) -> rf_core::Result<()> {
        let LoadRequest {
            generation,
            ref path,
            sort,
            ref deep,
            aside: _,
            ref kept,
            stickers: _,
        } = *request;
        if is_gathered(path) {
            match kept {
                Some(Source::Items(items)) => self.send_collected(request, items),
                Some(Source::Wearing(stickers, what)) => self.send_wearing(request, stickers, what),
                None => {
                    return Err(Error::io(
                        "list a collection",
                        path.clone(),
                        std::io::ErrorKind::NotFound.into(),
                    ));
                }
            }
            return Ok(());
        }
        let provider = self.vfs.provider(path)?;
        if let Mode::Names(rule) = &self.mode {
            return self.send_names(provider.as_ref(), path, generation, rule);
        }
        let live = self.mode == Mode::Live;
        if live && shell_place_at(path) == Some(ShellPlace::Trash) {
            return self.send_trash(provider.as_ref(), generation, sort);
        }
        if let Some(deep) = deep.as_ref().filter(|_| live) {
            return self.send_found(provider.as_ref(), request, deep);
        }
        if live {
            let watchable = provider.capabilities(path).contains(Capabilities::WATCH);
            if self.cancel.is_cancelled() {
                return Ok(());
            }
            if watchable {
                self.start_watch(provider.as_ref(), path, generation);
            }
        }

        let mut entries = Vec::new();
        let listed = provider.list(path, &self.cancel, &mut |batch| match &self.mode {
            Mode::Live => entries.extend(batch),
            // A listing of names went to `send_names`.
            Mode::Folders | Mode::Names(_) => entries.extend(
                batch
                    .into_iter()
                    .filter(|entry| entry.kind == EntryKind::Dir),
            ),
        });
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        listed?;
        put_in_order(&mut entries, sort, &request.aside_for(sort));
        if live {
            self.send_archive(provider.as_ref(), path, generation);
        }
        if let Some(sizes) = &self.sizes {
            sizes.listed(path);
        }
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        // The labels and tags are looked up after the list was sent, which has the rows then.
        let rows = (live && !request.stickers.0.is_empty()).then(|| entries.clone());
        emit(
            &self.shared,
            LoadEvent::Listed {
                generation,
                entries,
            },
        );
        if let Some(sizes) = &self.sizes {
            sizes.listed_mounts(path);
        }
        if let Some(rows) = rows {
            self.look(generation)
                .at_folder(path, rows, &request.stickers);
        }
        if live {
            self.send_space(provider.as_ref(), path, generation);
        }
        Ok(())
    }

    /// The look at the disks for the labels and tags of the list `generation`.
    fn look(&self, generation: u64) -> disks::Look {
        disks::Look {
            vfs: self.vfs.clone(),
            asking: self.asking.clone(),
            cancel: self.cancel.clone(),
            shared: Arc::clone(&self.shared),
            generation,
        }
    }

    /// The room left on the volume of `folder`, when it can be told.
    fn send_space(&self, provider: &dyn Provider, folder: &VPath, generation: u64) {
        if self.cancel.is_cancelled() {
            return;
        }
        if let Ok(Some(space)) = provider.space(folder) {
            let available = space.available;
            emit(
                &self.shared,
                LoadEvent::Space {
                    generation,
                    available,
                },
            );
        }
    }

    /// Tells whether the archive `folder` is in takes changes ([`LoadEvent::Archive`]); nothing for
    /// a folder of a disk. The folder was listed before, which opened the archive: this only looks
    /// at what is known of it.
    fn send_archive(&self, provider: &dyn Provider, folder: &VPath, generation: u64) {
        let Some(file) = folder.holder() else {
            return;
        };
        let changes = provider.capabilities(folder).contains(Capabilities::WRITE);
        if !self.cancel.is_cancelled() {
            emit(
                &self.shared,
                LoadEvent::Archive {
                    generation,
                    file,
                    changes,
                },
            );
        }
    }

    /// The work of the [`Mode::Live`] `request` for what is below its folder (`deep`): a walk, whose
    /// rows are kept in order here and sent whole each time there are more, since
    /// the rows are shared and the tab has nothing to do but show them.
    fn send_found(
        &self,
        provider: &dyn Provider,
        request: &LoadRequest,
        deep: &DeepRequest,
    ) -> rf_core::Result<()> {
        let (folder, generation) = (&request.path, request.generation);
        let (query, mut asked) = query_below(&self.vfs, folder, deep, &request.stickers);
        if query.places.is_none() {
            self.look(generation).below(folder, &request.stickers);
        }
        let mut sort = request.sort;
        let mut aside = request.aside_for(sort);
        let mut rows: Vec<Row> = Vec::new();
        // Puts the rows in the order asked for since; whether it did.
        let reorder = |rows: &mut Vec<Row>, sort: &mut SortSpec, aside: &mut Aside| {
            let Some(order) = lock(&self.shared).order.take() else {
                return false;
            };
            *sort = order;
            *aside = request.aside_for(order);
            put_in_order(rows, order, aside);
            true
        };
        let mut found = |rows: &[Row], sort: SortSpec, done: Option<Walked>| {
            for seen in asked.take_new() {
                let seen = Box::new(seen);
                self.tell(LoadEvent::Disk { generation, seen });
            }
            emit(
                &self.shared,
                LoadEvent::Found {
                    generation,
                    sort,
                    entries: rows.to_vec(),
                    done,
                },
            );
        };
        let mut told = false;
        let walked = walk(
            provider,
            folder,
            &query,
            &deep.scope,
            MAX_FOUND,
            &self.cancel,
            &mut |step| {
                let reordered = reorder(&mut rows, &mut sort, &mut aside);
                if !std::mem::replace(&mut told, true) {
                    self.send_archive(provider, folder, generation);
                }
                match step {
                    Step::Found(entries) => {
                        merge_entries(&mut rows, shared(entries), &sort, &aside, &aside);
                        found(&rows, sort, None);
                    }
                    Step::Progress { folders } => {
                        if reordered && !rows.is_empty() {
                            found(&rows, sort, None);
                        }
                        emit(
                            &self.shared,
                            LoadEvent::Searching {
                                generation,
                                folders,
                                found: found_in(&rows, sort),
                            },
                        );
                    }
                }
            },
        );
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        let walked = walked?;
        // A walk that found nothing had nothing to tell on the way.
        if !told {
            self.send_archive(provider, folder, generation);
        }
        reorder(&mut rows, &mut sort, &mut aside);
        found(&rows, sort, Some(walked));
        self.send_space(provider, folder, generation);
        Ok(())
    }

    /// The work of a [`Mode::Live`] request for the trash: its items, as one listing of the
    /// trash finds them ([`Provider::trash_items`]), sent as [`LoadEvent::TrashItems`] and then as
    /// their rows ([`rf_vfs::trash_entry`]) sorted by `sort`. No watch (the trash has none) and
    /// no free space.
    fn send_trash(
        &self,
        provider: &dyn Provider,
        generation: u64,
        sort: SortSpec,
    ) -> rf_core::Result<()> {
        let listed = provider.trash_items();
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        let items = listed?;
        let mut entries: Vec<Entry> = items.iter().map(trash_entry).collect();
        put_in_order(&mut entries, sort, &Aside::default());
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        emit(&self.shared, LoadEvent::TrashItems { generation, items });
        emit(
            &self.shared,
            LoadEvent::Listed {
                generation,
                entries,
            },
        );
        Ok(())
    }

    /// The work of a [`Mode::Names`] request for `folder`: the names that `rule` keeps, sorted,
    /// at most its limit of them, the links among them that lead to folders only.
    fn send_names(
        &self,
        provider: &dyn Provider,
        folder: &VPath,
        generation: u64,
        rule: &NameRule,
    ) -> rf_core::Result<()> {
        let mut found = Vec::new();
        let listed = provider.list(folder, &self.cancel, &mut |batch| {
            found.extend(batch.into_iter().filter_map(|entry| rule.candidate(entry)));
        });
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        listed?;
        sort_by_name(&mut found, |each| each.name.as_os_str());
        let mut names = Vec::with_capacity(found.len().min(rule.limit));
        let (mut more, mut links_left, mut followed) = (0, false, 0);
        let most_followed = rule.limit.saturating_mul(MOST_FOLLOWED);
        for each in found {
            if names.len() >= rule.limit {
                if each.link {
                    links_left = true;
                } else {
                    more += 1;
                }
            } else if !each.link {
                names.push(each);
            } else if followed == most_followed {
                links_left = true;
            } else {
                if self.cancel.is_cancelled() {
                    return Ok(());
                }
                followed += 1;
                if leads_to_folder(provider, folder, &each.name) {
                    names.push(each);
                }
            }
        }
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        emit(
            &self.shared,
            LoadEvent::Names {
                generation,
                names,
                more,
                links_left,
            },
        );
        Ok(())
    }

    /// Starts the watch and hands it to the ticket; a watch that fails to start is left out.
    fn start_watch(&self, provider: &dyn Provider, path: &VPath, generation: u64) {
        let shared = Arc::clone(&self.shared);
        let sink = Box::new(move |event: WatchEvent| {
            let event = match event {
                WatchEvent::Changes(changes) => LoadEvent::Changes {
                    generation,
                    changes,
                },
                WatchEvent::Rescan => LoadEvent::Rescan { generation },
                WatchEvent::Ended => LoadEvent::Vanished { generation },
            };
            emit(&shared, event);
        });
        let Ok(watch) = provider.watch(path, sink) else {
            return;
        };
        // A ticket cancelled meanwhile has no use for it; dropped after the lock.
        let unused = {
            let mut shared = lock(&self.shared);
            if shared.sink.is_some() {
                shared.watch = Some(watch);
                None
            } else {
                Some(watch)
            }
        };
        drop(unused);
    }
}

#[cfg(test)]
mod tests {
    use rf_search::{ContentPattern, Query, Scope};

    use super::*;
    use crate::collections::collection_path;
    use crate::counting::desk::{Counted, Why};
    use crate::counting::tests::{Memory, at, desk_of, vfs_of};
    use crate::pane::Touched;

    /// Counts `folder`, as a list of its folder would have it.
    fn count(desk: &Desk, folder: &VPath) {
        let (tell, told) = std::sync::mpsc::channel();
        let tell = Mutex::new(tell);
        let _turn = desk.ask(vec![folder.clone()], Why::Shown, move |one| {
            let _ = tell.lock().expect("one teller").send(one);
        });
        let wait = std::time::Duration::from_secs(20);
        while told.recv_timeout(wait).expect("something is told") != Counted::Ended {}
        assert!(desk.known(folder).is_some());
    }

    /// What is known of the sizes when a list comes shows with it. It is not to be that of the disk that had
    /// the letter before.
    #[test]
    fn a_list_comes_when_it_is_known_which_disk_it_is_of() {
        let (vfs, memory) = vfs_of(Memory::of(&[("usb/a/x", 5)]));
        let desk = desk_of(&vfs);
        let loader = Loader::new(vfs).minding(desk.clone());
        let (usb, folder) = (at("usb"), at("usb/a"));
        // Whether the folder is known when the list `path` comes.
        let knows = |path: VPath, kept: Option<Source>| {
            let (tell, told) = std::sync::mpsc::channel();
            let request = LoadRequest {
                generation: 1,
                path,
                sort: SortSpec::default(),
                deep: None,
                aside: Aside::default(),
                kept,
                stickers: Snapshot::default(),
            };
            let (desk, folder) = (desk.clone(), folder.clone());
            let _ticket = loader.request(request, move |event| {
                if matches!(event, LoadEvent::Listed { .. }) {
                    let _ = tell.send(desk.known(&folder).is_some());
                }
            });
            told.recv_timeout(std::time::Duration::from_secs(20))
                .expect("a list")
        };
        let item = Kept {
            path: folder.clone(),
            dir: true,
        };
        let items = Source::Items(Arc::new([item].into_iter().collect()));
        for (path, kept) in [(usb.clone(), None), (collection_path("one"), Some(items))] {
            memory.put_in(&usb, "red");
            count(&desk, &folder);
            assert!(knows(path.clone(), kept.clone()), "the same disk");
            memory.put_in(&usb, "blue");
            assert!(!knows(path, kept), "another disk");
        }
    }

    /// A disk may be mounted on a folder of the list. It may be slow to say which it is, and the list does not
    /// wait for that.
    #[test]
    fn the_disks_on_the_folders_of_a_list_are_asked_after_it_came() {
        let mut memory = Memory::of(&[("one/usb/x", 5)]);
        memory.space = Some(rf_platform::DiskSpace {
            total: 9,
            free: 9,
            available: 9,
        });
        let (vfs, memory) = vfs_of(memory);
        let desk = desk_of(&vfs);
        let loader = Loader::new(vfs).minding(desk.clone());
        let usb = at("one/usb");
        memory.put_in(&at("one"), "system");
        memory.put_in(&usb, "red");
        count(&desk, &usb);
        memory.put_in(&usb, "blue");
        let request = LoadRequest {
            generation: 1,
            path: at("one"),
            sort: SortSpec::default(),
            deep: None,
            aside: Aside::default(),
            kept: None,
            stickers: Snapshot::default(),
        };
        let (tell, told) = std::sync::mpsc::channel();
        let asks = desk.clone();
        let folder = usb.clone();
        let _ticket = loader.request(request, move |event| {
            let _ = tell.send((event, asks.known(&folder).is_some()));
        });
        let next = || {
            told.recv_timeout(std::time::Duration::from_secs(20))
                .expect("something is told")
        };
        assert!(matches!(next(), (LoadEvent::Listed { .. }, true)));
        // What comes after the list is told when that is done.
        assert!(matches!(next(), (LoadEvent::Space { .. }, false)));
    }

    /// What a look at `items` of a list of everything below `folder`, which has `rows`, says of
    /// each name.
    fn looked_at(folder: &Path, rows: &[&str], items: &[(&str, Option<&str>)]) -> Vec<String> {
        let mut vfs = Vfs::new();
        vfs.register(Arc::new(rf_vfs::LocalProvider::new()));
        let asked = Recheck {
            generation: 1,
            folder: VPath::local(folder).expect("an absolute path"),
            deep: Arc::new(DeepRequest {
                query: Query::default(),
                scope: Scope::default(),
                sought: None,
            }),
            stickers: Snapshot::default(),
            items: items
                .iter()
                .map(|(name, was)| Touched {
                    name: name.into(),
                    was: was.map(OsString::from),
                })
                .collect(),
            rows: rows
                .iter()
                .map(|name| Arc::new(Entry::new(*name, EntryKind::File)))
                .collect(),
        };
        let changes = Loader::new(vfs).recheck(&asked, &CancelToken::new());
        let told = changes.iter().map(|change| match change {
            Change::Upsert(entry) => format!("+{}", entry.name.display()),
            Change::Removed(name) => format!("-{}", name.display()),
            Change::Renamed { .. } => panic!("a look tells of no rename"),
        });
        told.collect()
    }

    /// A rename that changes only the case of a name leaves one row, also where the disk finds
    /// the item under both; and one that goes back at once leaves the first.
    #[test]
    fn a_rename_of_the_case_alone_leaves_one_row() {
        // The first name is the item's; the second finds it too, or is one more file on a disk
        // that tells the two apart.
        let folder_of = |names: [&str; 2]| {
            let t = tempfile::tempdir().expect("a folder");
            for name in names {
                std::fs::write(t.path().join(name), "x").expect("a file");
            }
            t
        };
        let t = folder_of(["X.txt", "x.txt"]);
        let there = [("X.txt", Some("x.txt")), ("x.txt", None)];
        assert_eq!(
            looked_at(t.path(), &["x.txt"], &there),
            ["+X.txt", "-x.txt"]
        );
        let t = folder_of(["x.txt", "X.txt"]);
        let back = [("x.txt", Some("X.txt")), ("X.txt", None)];
        assert_eq!(
            looked_at(t.path(), &["x.txt"], &[there, back].concat()),
            ["-X.txt", "+x.txt"]
        );
    }

    /// Its pane then says what is in the way, instead of "없습니다".
    #[test]
    fn a_place_that_does_not_tell_is_taken_for_a_folder() {
        for kind in [ErrorKind::PrivacyDenied, ErrorKind::PasswordNeeded] {
            assert!(may_be_folder(kind), "{kind:?}");
        }
        for kind in [ErrorKind::NotFound, ErrorKind::PermissionDenied] {
            assert!(!may_be_folder(kind), "{kind:?}");
        }
    }

    /// A file that cannot be read at the moment (another program holds it) may still hold what
    /// was looked for: its row stays.
    #[test]
    fn a_row_whose_file_cannot_be_read_now_stays() {
        let t = tempfile::tempdir().expect("a folder");
        let folder = VPath::local(t.path()).expect("an absolute path");
        std::fs::create_dir(t.path().join("sub")).expect("a folder");
        for name in ["held.txt", "other.txt"] {
            std::fs::write(t.path().join("sub").join(name), "needle").expect("a file");
        }
        // The file goes before it opens: its content cannot be read.
        let vfs = crate::test_provider::Hooked::vfs(
            |_, _| {},
            |path| {
                if path.file_name() == Some(OsStr::new("held.txt")) {
                    std::fs::remove_file(path.as_local().expect("a local path")).expect("it goes");
                }
            },
        );
        let below = |name: &str| Path::new("sub").join(name).into_os_string();
        let row = |name: &str| Arc::new(Entry::new(below(name), EntryKind::File));
        let asked = Recheck {
            generation: 1,
            folder,
            deep: Arc::new(DeepRequest {
                query: Query {
                    content: ContentPattern::new("needle", false, false).expect("a pattern"),
                    ..Query::default()
                },
                scope: Scope::default(),
                sought: None,
            }),
            stickers: Snapshot::default(),
            items: vec![Touched {
                name: "sub".into(),
                was: None,
            }],
            rows: vec![row("gone.txt"), row("held.txt"), row("other.txt")],
        };
        let changes = Loader::new(vfs).recheck(&asked, &CancelToken::new());
        let removed: Vec<&OsString> = changes
            .iter()
            .filter_map(|change| match change {
                Change::Removed(name) => Some(name),
                _ => None,
            })
            .collect();
        assert_eq!(removed, [&OsString::from("sub"), &below("gone.txt")]);
        let found = |name: &str| {
            changes
                .iter()
                .any(|change| matches!(change, Change::Upsert(entry) if entry.name == below(name)))
        };
        assert!(found("other.txt") && !found("held.txt"));
    }
}
