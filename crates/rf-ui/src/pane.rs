//! The state of the folder panes: tabs, their listings, sort, filter and selection.
//!
//! Everything here is plain data that the UI thread owns; nothing touches the file system.
//! A tab asks for its folder with a [`LoadRequest`], which the controller hands to
//! [`Loader::request`](crate::loader::Loader::request), and takes the [`LoadEvent`]s that come
//! back through [`Pane::handle`] (or the `apply_*` methods of [`Tab`]).
//!
//! Every request has a new generation number, unique in the process. A tab keeps the
//! generation of its last request and drops every event of another one, so a late listing,
//! change or free-space figure of a folder it has left never reaches the folder it shows now,
//! and an event of a closed tab never reaches another tab. A tab that moves (along the tab
//! bar, or to the other pane) keeps its generation, so its listing follows it there; a tab
//! that comes back after it was closed ([`Pane::reopen`]) or a copy of one
//! ([`Pane::duplicate`]) is a new tab with a request of its own.
//!
//! A tab shows its folder in a [`FolderView`]: a view mode, columns and an order of the rows.
//! A long listing is put in a new order on a worker thread ([`Tab::take_sort_request`]), which
//! hands it back with the tab's generation and the number of that sort: the rows stay in the
//! old order until it comes, and a sort the tab no longer waits for is dropped. An order by what is
//! in the files waits until all of them were read (`pane/told.rs`). How large the folders are is in
//! `pane/sums.rs`. What the rows wear, and the filter by
//! it, is in `pane/worn.rs`.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rf_core::{Entry, EntryKind, ErrorKind, Facts, Os, VPath};
use rf_search::{NamePattern, PatternError, PatternSyntax};
use rf_vfs::{
    Beside, Change, NameFolding, SortKey, SortSpec, TrashItem, VisibilityFilter, fold_name,
    merge_entries, sort_entries_with,
};

mod deep;
mod sums;
mod told;
mod worn;

pub use deep::{Asked, Deep, DeepRequest, Flat, Paths, Recheck, TabPlace, Touched, Walk};
pub(crate) use deep::{FollowSought, found_in};
use sums::looks_at_sizes;
pub use sums::{Cell as SizeCell, Sums, ToCount};
use told::Gathering;
pub(crate) use worn::Wearers;
use worn::placed::Placed;
pub use worn::{DressRequest, Dressed, Worn, WornBy, WornFilter};

use crate::dialogs::total_size;
use crate::facts::Known;
use crate::gathered::{renamed_by, renamed_rows};
use crate::history::{History, Way};
use crate::light::hue::{Hue, Tally};
use crate::loader::{LoadEvent, LoadRequest, Snapshot};
use crate::selection::Selection;
use crate::state::{FolderView, Moved, ShownColumn};
use crate::stickers::Stickers;
use crate::words;

/// How long after a key the next one still adds to the type-to-select prefix (NAV-14).
pub const TYPE_TO_SELECT_WINDOW: Duration = Duration::from_secs(1);

/// How many closed tabs a pane keeps to reopen ([`Pane::reopen`]); the oldest goes first.
pub const CLOSED_TABS_KEPT: usize = 10;

/// The most rows a tab puts in a new order on the UI thread; a longer listing is sorted on a
/// worker ([`Tab::take_sort_request`]). Sorting takes some microseconds a row (the natural
/// order of the names), so this many take a few milliseconds.
pub const INLINE_SORT_ROWS: usize = 2_000;

/// A row of a tab. The lists that hold it (every item, those that show, the screen's rows)
/// share it, so that a change of a long list copies no item.
pub type Row = Arc<Entry>;

/// `entries` as rows.
pub fn shared(entries: impl IntoIterator<Item = Entry>) -> Vec<Row> {
    entries.into_iter().map(Row::new).collect()
}

/// What is known of the rows beside what their entries hold: it goes with them wherever they are put in
/// order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Aside {
    /// What is in the files.
    pub known: Known,
    /// The labels and tags.
    pub worn: Worn,
    /// How large the folders are.
    pub sums: Sums,
}

impl Beside for Aside {
    fn facts(&self, entry: &Entry) -> Option<Arc<Facts>> {
        self.known.of(entry)
    }

    fn folder_size(&self, entry: &Entry) -> Option<u64> {
        self.sums.placed(entry)
    }

    fn label(&self, entry: &Entry) -> Option<u8> {
        worn::label_number(self.worn.of(entry))
    }

    fn tags(&self, entry: &Entry) -> Option<Arc<str>> {
        worn::tags_text(self.worn.of(entry))
    }
}

/// A tab's rows to put in a new order on a worker thread: [`SortRequest::run`] there, and the
/// [`Sorted`] rows back to the tab (`AppState::sorted`).
#[derive(Clone, PartialEq, Eq)]
pub struct SortRequest {
    /// The tab that asked ([`Tab::id`]): a newer sort of the same tab takes the place of one
    /// that waits for the worker.
    pub tab: u64,
    /// The generation of the tab's listing: the rows are dropped if the tab has listed again
    /// or moved on by the time they come.
    pub generation: u64,
    /// The number of this sort: the rows are dropped if the tab has asked for another since.
    pub serial: u64,
    pub sort: SortSpec,
    pub entries: Vec<Row>,
    /// What is known of them, for an order by it.
    pub aside: Aside,
}

impl std::fmt::Debug for SortRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SortRequest")
            .field("tab", &self.tab)
            .field("generation", &self.generation)
            .field("serial", &self.serial)
            .field("sort", &self.sort)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl SortRequest {
    /// Sorts the rows. It takes long for many rows: call it on a worker thread.
    pub fn run(mut self) -> Sorted {
        put_in_order(&mut self.entries, self.sort, &self.aside);
        Sorted {
            generation: self.generation,
            serial: self.serial,
            entries: self.entries,
        }
    }
}

/// Sorts `entries` by `sort`, and by what is known `aside` of them where it looks at that.
pub(crate) fn put_in_order<T: std::borrow::Borrow<Entry>>(
    entries: &mut Vec<T>,
    sort: SortSpec,
    aside: &Aside,
) {
    sort_entries_with(entries, &sort, aside);
}

/// The rows of a [`SortRequest`], in its order.
#[derive(Clone, PartialEq, Eq)]
pub struct Sorted {
    pub generation: u64,
    pub serial: u64,
    pub entries: Vec<Row>,
}

impl std::fmt::Debug for Sorted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sorted")
            .field("generation", &self.generation)
            .field("serial", &self.serial)
            .field("entries", &self.entries.len())
            .finish()
    }
}

/// A generation that no request has had yet: the tabs and the folder tree
/// ([`crate::tree`]) draw from the same count, so a generation names one request in the
/// whole process.
pub(crate) fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Where a tab's listing stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStatus {
    /// A request is out and its listing has not come. After a reload the old rows still
    /// show meanwhile; after a move to another folder there are none.
    Loading,
    /// The rows are the folder's listing, kept up to date by its watch.
    Ready,
    /// The folder could not be listed; the tab shows no rows.
    Failed(ErrorKind),
}

/// What opening a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenAction {
    /// The row is a folder: show it in the tab ([`Tab::navigate`]).
    Navigate(VPath),
    /// The row is a file: open it with the app the system picks for it.
    OpenFile(VPath),
    /// The row is a link, and only `Provider::stat_target`, which the UI thread does not call,
    /// tells whether it leads to a folder. The controller hands it to
    /// [`Loader::follow`](crate::loader::Loader::follow) with the tab's generation; the
    /// result (`Navigate` for a link to a folder, `OpenFile` for anything else) comes back with
    /// that generation, and only a tab that still has it
    /// ([`Pane::tab_by_generation_mut`]) takes it, so a slow link cannot move a tab the user
    /// has moved on from.
    Follow(VPath),
}

impl OpenAction {
    /// The folder, the file or the link that it opens.
    pub fn path(&self) -> &VPath {
        match self {
            OpenAction::Navigate(path) | OpenAction::OpenFile(path) | OpenAction::Follow(path) => {
                path
            }
        }
    }
}

/// Which list of a folder a tab shows, as far as it decides what columns it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListKind {
    /// Its own items.
    Folder,
    /// What is below it, each row with the folder it is in.
    Below,
    /// The files below it under the rows of their folders.
    ByFolder,
}

/// What the trash holds together (the strip above its list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrashSum {
    /// How many items it holds, those inside a folder not counted.
    pub items: usize,
    /// Their size, when the trash knows it for every one (a trashed folder's is often not known).
    pub bytes: Option<u64>,
    /// How many of them can go back where they were: the trash keeps their original place.
    pub restorable: usize,
}

impl TrashSum {
    fn of(trash: &HashMap<OsString, TrashItem>) -> TrashSum {
        TrashSum {
            items: trash.len(),
            bytes: total_size(trash.values()),
            restorable: trash
                .values()
                .filter(|item| item.original.is_some())
                .count(),
        }
    }
}

/// One folder tab: where it is, what it lists, in which order, and what is selected.
///
/// The fields change only through the methods, which keep them consistent: `visible` is
/// `all` without the items the filter hides, both in the order of `shown_sort` (the view's
/// order, or the one before it while a worker sorts), and the selection and the cursor refer to
/// `visible`.
///
/// It is not `Clone`: a copy would share the tab's generation and take its events too
/// ([`Pane::duplicate`] makes a copy with a request of its own).
#[allow(
    clippy::struct_excessive_bools,
    reason = "each flag is a separate fact of the tab, not states of one machine"
)]
#[derive(Debug)]
pub struct Tab {
    /// Names the tab for as long as it is open, wherever it moves and whatever it lists: a
    /// drag of the tab carries it.
    id: u64,
    /// A pinned tab stays at its folder: a move to another one opens in a new tab beside it
    /// (NAV-01, [`Tab::fork`]).
    pinned: bool,
    /// The tab came back after it was closed ([`Pane::reopen`]) or after its folder rested
    /// ([`Tab::leave_when_gone`]), and its first listing has not come: a folder that is gone by
    /// now is not shown as an error, but left for the nearest folder above it
    /// ([`Tab::take_reopened`]).
    reopened: bool,
    location: VPath,
    /// What the tab lists of what is below `location`, in place of its items.
    deep: Option<Deep>,
    history: History<TabPlace>,
    /// Every item of the folder, sorted by `shown_sort`.
    all: Vec<Row>,
    /// The items of `all` that `filter` shows and whose names `name_filter` finds, in the same
    /// order: the rows on screen.
    visible: Vec<Row>,
    /// How many items of `all` `filter` shows, whatever their names. A folder's row that heads the
    /// rows below it ([`Tab::by_folder`]) is no item, here and in `heads`, its number on screen.
    unfiltered: usize,
    heads: usize,
    /// The view mode, the columns and the order the tab shows its folder in.
    view: FolderView,
    /// The folder whose remembered view `view` is (`AppState::settle_views`), and which of its lists
    /// ([`Tab::list_kind`]) it is for; `None` until one is given.
    view_for: Option<(VPath, ListKind)>,
    /// Where the column that tells the folders was, and how it was, when the heads of a list by folder
    /// took its place: it comes back there.
    path_column: Option<(usize, ShownColumn)>,
    /// The order `all` is in: the order of `view`, or the one before it while a worker puts the
    /// rows in the new one.
    shown_sort: SortSpec,
    /// What is known of what is in the files of `all`, and of what its items wear, for the columns that
    /// show it and for an order by it.
    aside: Aside,
    /// What is known of the tags of the rows ([`Tab::untagged_on_screen`]).
    tagged: Known,
    /// How much was known when `all` was put in its order ([`Known::times`]).
    ordered: u64,
    /// The places its folders had then by their sizes ([`Sums::settled`]).
    sized: u64,
    /// What they wore then, for an order that looks at it.
    placed: Placed,
    /// By which labels and tags the rows of a list of all that wears one of them were found
    /// ([`Tab::follow_wearers`]), and the content of the store that it was asked for by.
    found_by: Option<Arc<Stickers>>,
    asked_by: u64,
    /// What the rows were given last to wear: which content of the store, and for which listing. A worker
    /// may still make that (`dressing`).
    dressed: Option<(u64, u64)>,
    dressing: bool,
    /// The files an order waits for.
    gathering: Gathering,
    /// The sort a worker does for the tab: its number and its order.
    sorting: Option<Sorting>,
    /// The changes the watch reported since the worker took the rows to sort; they go on top of
    /// what it gives back.
    since_sort: Vec<Change>,
    filter: VisibilityFilter,
    /// What finds the rows' names, as it was typed, while it is not empty (the toolbar's "이
    /// 폴더에서 거르기"): it filters this folder, and goes when the tab goes elsewhere.
    name_filter: String,
    /// `name_filter` as the pattern the rows are matched against; none without a filter, and
    /// for a text that is no pattern, which hides no row.
    name_pattern: Option<NamePattern>,
    /// Why `name_filter` is no pattern.
    filter_problem: Option<PatternError>,
    /// The filter by what the rows wear, which goes with the folder as `name_filter` does.
    worn_filter: WornFilter,
    selection: Selection,
    /// Another number whenever `visible` or `selection` may have changed ([`Tab::look`]).
    look: u64,
    /// The rows that were selected at a look, for the status line.
    picked: Cell<Option<(u64, Picked)>>,
    /// How many of each kind of item the rows are ([`Tab::mix`]), once it was asked for.
    mix: Cell<Option<Tally>>,
    generation: u64,
    status: LoadStatus,
    /// The folder has been listed since the tab came to it.
    was_listed: bool,
    /// The bytes the user can still write on the folder's volume, once known.
    free: Option<u64>,
    /// The type-to-select prefix and when its last key came.
    type_buffer: (String, Instant),
    /// The batches of the listing in progress ([`Tab::apply_batch`]).
    incoming: Vec<Entry>,
    /// Changes the watch reported before the listing came; they go on top of it.
    pending: Vec<Change>,
    /// The order the listing in progress was asked for in, and how much was known then, and what its rows
    /// wear there.
    requested_sort: SortSpec,
    requested_known: u64,
    requested_sized: u64,
    requested_placed: Placed,
    /// The names [`Tab::select_names`] waits for: each is selected when it shows.
    pending_select: Vec<OsString>,
    /// Whether a name of the same call shows selected already, so that the waiting names join
    /// the selection rather than take its place.
    pending_joins: bool,
    /// How many times the user has changed the selection ([`Tab::selection_epoch`]).
    selection_epoch: u64,
    /// The row a waiting [`Tab::select_names`] selected, until [`Tab::take_revealed`].
    revealed: Option<usize>,
    /// The folder of the last run that the tab shows home in place of, until it goes
    /// somewhere ([`Tab::stand_in_for`]).
    stands_in_for: Option<VPath>,
    /// In the trash (`shell://trash`), the record of each row by its name (the item's id), as
    /// the listing that gave the rows found it ([`LoadEvent::TrashItems`]): what a restore or a
    /// delete for good of the row acts on, with the stamp that tells whether the trash still
    /// holds that item. Empty elsewhere.
    trash: HashMap<OsString, TrashItem>,
    /// The records of the listing on its way, until its rows come.
    incoming_trash: Option<HashMap<OsString, TrashItem>>,
    /// What they come to together, counted once as they come ([`Tab::trash_sum`]).
    trash_sum: Option<TrashSum>,
}

/// How many rows are selected, and what they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Picked {
    rows: usize,
    files: usize,
    folders: usize,
    /// Of the files.
    bytes: u64,
}

/// A sort that a worker does for a tab.
#[derive(Clone, Debug)]
struct Sorting {
    serial: u64,
    sort: SortSpec,
    /// How much was known when it was asked for, and what the rows wore.
    known: u64,
    sized: u64,
    placed: Placed,
}

impl Tab {
    /// A tab that is about to show `location` in the default view in the order `sort`, and
    /// the request for its listing.
    pub fn new(location: VPath, sort: SortSpec, filter: VisibilityFilter) -> (Tab, LoadRequest) {
        Tab::with_view(location, FolderView::sorted(sort), filter)
    }

    /// A tab that is about to show `location` in `view`, and the request for its listing.
    pub fn with_view(
        location: VPath,
        view: FolderView,
        filter: VisibilityFilter,
    ) -> (Tab, LoadRequest) {
        Tab::at(location.into(), view, filter)
    }

    /// A tab that is about to show `place` in `view`, and the request for its listing.
    fn at(place: TabPlace, view: FolderView, filter: VisibilityFilter) -> (Tab, LoadRequest) {
        let mut tab = Tab::idle(place.folder.clone(), view, filter);
        let request = tab.load(place);
        (tab, request)
    }

    /// A tab for going on from this one: at its folder, with its history and its order, not
    /// pinned, and with no request yet. The caller makes it move at once ([`Tab::navigate`], a
    /// step back, forward or up), which asks for the listing of where it goes; it is put in a
    /// pane only then ([`Pane::open_beside`]). A pinned tab's moves go to such a tab.
    #[must_use]
    pub fn fork(&self) -> Tab {
        let mut tab = Tab::idle(self.location.clone(), self.view.clone(), self.filter);
        tab.history = self.history.clone();
        tab.deep.clone_from(&self.deep);
        tab
    }

    /// A tab at `location` that has asked for nothing yet (generation 0, which no request
    /// has).
    fn idle(location: VPath, view: FolderView, filter: VisibilityFilter) -> Tab {
        let sort = view.sort;
        Tab {
            id: next_generation(),
            pinned: false,
            reopened: false,
            location,
            deep: None,
            history: History::default(),
            all: Vec::new(),
            visible: Vec::new(),
            unfiltered: 0,
            heads: 0,
            view,
            view_for: None,
            path_column: None,
            shown_sort: sort,
            aside: Aside::default(),
            tagged: Known::default(),
            ordered: 0,
            sized: 0,
            placed: Placed::default(),
            dressed: None,
            dressing: false,
            found_by: None,
            asked_by: 0,
            gathering: Gathering::default(),
            sorting: None,
            since_sort: Vec::new(),
            filter,
            name_filter: String::new(),
            name_pattern: None,
            filter_problem: None,
            worn_filter: WornFilter::default(),
            selection: Selection::default(),
            look: next_generation(),
            picked: Cell::new(None),
            mix: Cell::new(None),
            generation: 0,
            status: LoadStatus::Loading,
            was_listed: false,
            free: None,
            type_buffer: (String::new(), Instant::now()),
            incoming: Vec::new(),
            pending: Vec::new(),
            requested_sort: sort,
            requested_known: 0,
            requested_sized: 0,
            requested_placed: Placed::default(),
            pending_select: Vec::new(),
            pending_joins: false,
            selection_epoch: 0,
            revealed: None,
            stands_in_for: None,
            trash: HashMap::new(),
            incoming_trash: None,
            trash_sum: None,
        }
    }

    /// What names the tab while it is open, wherever it moves.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the tab is pinned: it stays at its folder, and a move to another one opens in a
    /// new tab beside it.
    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_pinned(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    /// Whether the tab was reopened and still waits for its first listing; it is not any more
    /// after this. Any other request of the tab ends the wait too.
    pub fn take_reopened(&mut self) -> bool {
        std::mem::take(&mut self.reopened)
    }

    /// The listing the tab waits for is the first in a while: a folder that went meanwhile is
    /// left as a reopened tab leaves it.
    pub fn leave_when_gone(&mut self) {
        self.reopened = true;
    }

    /// The folder the tab shows, or is loading.
    pub fn location(&self) -> &VPath {
        &self.location
    }

    /// The places Back and Forward go to.
    pub fn history(&self) -> &History<TabPlace> {
        &self.history
    }

    /// Every item of the folder, hidden ones too, in the tab's order.
    pub fn all(&self) -> &[Row] {
        &self.all
    }

    /// The rows on screen: the items the filter shows, in the tab's order.
    pub fn visible(&self) -> &[Row] {
        &self.visible
    }

    /// The order of the rows, as the user chose it (the rows may still be in the one before,
    /// while a worker sorts them).
    pub fn sort(&self) -> SortSpec {
        self.view.sort
    }

    /// The order the rows are to be in: the user's, within each folder in a list by folder.
    fn order(&self) -> SortSpec {
        SortSpec {
            by_folder: self.by_folder(),
            ..self.view.sort
        }
    }

    /// The view mode, the columns and the order of the rows.
    pub fn view(&self) -> &FolderView {
        &self.view
    }

    /// Shows the folder in `view`; the rows are put in its order.
    pub fn set_view(&mut self, view: FolderView) {
        self.view = view;
        self.resort();
    }

    /// Which of the lists of its folder the tab shows, as far as it decides the columns.
    fn list_kind(&self) -> ListKind {
        match self.deep {
            None => ListKind::Folder,
            Some(_) if self.by_folder() => ListKind::ByFolder,
            Some(_) => ListKind::Below,
        }
    }

    /// Whether the tab is to be given the view remembered for its folder: it has come to
    /// another one, or goes over between its folder and a list of what is below it.
    pub fn view_unsettled(&self) -> bool {
        let settled = |(folder, kind): &(VPath, ListKind)| {
            *folder == self.location && *kind == self.list_kind()
        };
        !self.view_for.as_ref().is_some_and(settled)
    }

    /// Gives the tab `view`, the view remembered for its folder. When `request` is the request
    /// for its listing, not sent yet, it asks for the listing in the view's order, which the
    /// worker that lists it sorts it in.
    pub fn settle_view(&mut self, view: FolderView, request: Option<&mut LoadRequest>) {
        self.view_for = Some((self.location.clone(), self.list_kind()));
        self.path_column = None;
        self.set_view(view);
        if let Some(request) = request.filter(|request| request.generation == self.generation) {
            request.sort = self.order();
            self.requested_sort = request.sort;
        }
    }

    /// The tab's folder forgot its view: it is to be given the one remembered for it again.
    pub fn unsettle_view(&mut self) {
        self.view_for = None;
    }

    /// The sort a worker is to do, when the rows are not in the order of the view and no
    /// worker sorts them for it yet: the rows, which stay in the old order until
    /// [`Tab::apply_sort`] takes them back. An order by what is in the files waits for those that
    /// are still to be read ([`Tab::reading`]), and few rows are put in it here.
    pub fn take_sort_request(&mut self) -> Option<SortRequest> {
        let sort = self.order();
        self.gather();
        let asked = self
            .sorting
            .as_ref()
            .is_some_and(|asked| asked.sort == sort);
        if self.waits_to_sort() || self.in_order() || asked {
            return None;
        }
        let is_told_later = waits_for_others(sort) || looks_at_sizes(sort);
        if is_told_later && self.all.len() <= INLINE_SORT_ROWS {
            self.sort_now();
            return None;
        }
        let serial = next_generation();
        self.sorting = Some(Sorting {
            serial,
            sort,
            known: self.aside.known.times(),
            sized: self.aside.sums.settled(),
            placed: Placed::by(&self.aside.worn),
        });
        self.since_sort.clear();
        Some(SortRequest {
            tab: self.id,
            generation: self.generation,
            serial,
            sort,
            entries: self.all.clone(),
            aside: self.aside.clone(),
        })
    }

    /// Whether the rows cannot be put in another order yet: they are still to come, or what the order looks
    /// at is, as far as [`Tab::gather`] has seen.
    fn waits_to_sort(&self) -> bool {
        // The worker of a walk keeps the rows it brings in order itself.
        self.status != LoadStatus::Ready
            || self.walking()
            || self.reading().is_some()
            || self.waits_for_worn()
    }

    /// Whether the rows are in the order of the view, as far as the files are known and the disks were
    /// seen.
    fn in_order(&self) -> bool {
        let sort = self.order();
        self.shown_sort == sort
            && (!sort.needs_facts() || self.ordered == self.aside.known.times())
            && (!looks_at_sizes(sort) || self.sized == self.aside.sums.settled())
            && !self.is_worn_anew()
    }

    /// The rows are put in the order of the view now, by what is known of them by now.
    fn note_order(&mut self) {
        self.shown_sort = self.order();
        self.ordered = self.aside.known.times();
        self.sized = self.aside.sums.settled();
        self.place_by(Placed::by(&self.aside.worn));
    }

    /// Puts the rows in the order of the view, here.
    fn sort_now(&mut self) {
        self.note_order();
        put_in_order(&mut self.all, self.shown_sort, &self.aside);
        self.sorting = None;
        self.since_sort.clear();
        self.refresh_visible();
    }

    /// Takes the rows a worker sorted, when they are those of the sort the tab waits for: they
    /// are the rows, with the changes since on top of them. `false`, and no change, for rows the
    /// tab no longer waits for (it listed again, moved on, or asked for another order).
    pub fn apply_sort(&mut self, sorted: Sorted) -> bool {
        let is_listed = sorted.generation == self.generation;
        let waits = |asked: &mut Sorting| is_listed && sorted.serial == asked.serial;
        let Some(asked) = self.sorting.take_if(waits) else {
            return false;
        };
        self.all = sorted.entries;
        self.shown_sort = asked.sort;
        self.ordered = asked.known;
        self.sized = asked.sized;
        self.place_by(asked.placed);
        let since = std::mem::take(&mut self.since_sort);
        self.merge(since);
        self.place_arrived();
        self.refresh_visible();
        true
    }

    /// The sort the tab waits for, of its listing `generation` and number `serial`, could not be
    /// done (the worker panicked, or no thread could be started for it): the tab stops waiting,
    /// and shows its rows in the order they are in, which its view takes again, so that no other
    /// worker is asked for the same sort. `false`, and no change, for a sort it no longer waits
    /// for.
    pub fn sort_failed(&mut self, generation: u64, serial: u64) -> bool {
        let waits = self
            .sorting
            .as_ref()
            .is_some_and(|asked| asked.serial == serial);
        if generation != self.generation || !waits {
            return false;
        }
        self.sorting = None;
        self.since_sort.clear();
        self.view.sort = SortSpec {
            by_folder: false,
            ..self.shown_sort
        };
        self.ordered = self.aside.known.times();
        self.sized = self.aside.sums.settled();
        self.placed.settle(&self.aside.worn);
        true
    }

    /// Puts the rows in the order of the view: at once when they are few, or else later, by a
    /// worker ([`Tab::take_sort_request`]). While a listing is on its way, the listing brings the
    /// order. An order by what is in the files, or by what the rows wear, is made only there.
    fn resort(&mut self) {
        let sort = self.order();
        if self.shown_sort == sort {
            self.sorting = None;
            self.since_sort.clear();
            return;
        }
        if looks_at_sizes(sort) {
            self.aside.sums.settle();
        }
        if self.status == LoadStatus::Loading || waits_for_others(sort) {
            return;
        }
        if self.all.len() <= INLINE_SORT_ROWS {
            self.sort_now();
        }
    }

    /// Which hidden and system items show.
    pub fn filter(&self) -> VisibilityFilter {
        self.filter
    }

    /// The filter of the rows' names as it was typed; empty for none.
    pub fn name_filter(&self) -> &str {
        &self.name_filter
    }

    /// Why the filter is no pattern, and hides no row; `None` for one that is, and for none.
    pub fn filter_problem(&self) -> Option<PatternError> {
        self.filter_problem
    }

    /// Shows only the rows whose names `text` finds, written in `syntax`, ignoring case, and on
    /// macOS the Unicode form ([`NamePattern`]); every row for an empty one, and for
    /// one that is no pattern ([`Tab::filter_problem`]): it is most often one half typed. The
    /// selection keeps the rows that still show.
    pub fn set_name_filter(&mut self, text: &str, syntax: PatternSyntax) {
        let (pattern, problem) = match NamePattern::new(text, syntax, true, Os::CURRENT) {
            Ok(pattern) => (pattern, None),
            Err(problem) => (None, Some(problem)),
        };
        text.clone_into(&mut self.name_filter);
        self.filter_problem = problem;
        if self.name_pattern != pattern {
            self.name_pattern = pattern;
            self.refresh_visible();
        }
    }

    /// The selected rows, the cursor and the anchor, as positions in [`Tab::visible`].
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// The selection to change, with the rows it refers to: a click is
    /// `let (selection, rows) = tab.selection_mut(); selection.click(i, rows);`. It is for a
    /// change the user makes (a click, a key, a selection tool): the name a job or
    /// [`Tab::go_up`] waits to select ([`Tab::select_names`]) is forgotten, so that it does not
    /// take the selection the user chose when it shows later.
    pub fn selection_mut(&mut self) -> (&mut Selection, &[Row]) {
        self.user_selects();
        (&mut self.selection, &self.visible)
    }

    /// Names the rows on screen and which of them are selected: while it is the same number, both are as
    /// they were, in every tab. What goes through all of them is done once for each look, or 100,000
    /// selected rows would be counted at every key.
    pub fn look(&self) -> u64 {
        self.look
    }

    /// The rows or the selection change.
    fn looks_new(&mut self) {
        self.look = next_generation();
    }

    /// How many times the user has changed the selection of the tab ([`Tab::selection_mut`],
    /// [`Tab::type_to_select`]): a job that ends selects its item only where this is as it was
    /// when the job was submitted.
    pub fn selection_epoch(&self) -> u64 {
        self.selection_epoch
    }

    /// The user changes the selection: the names waiting to be selected are forgotten, and the
    /// selection epoch moves on.
    fn user_selects(&mut self) {
        self.pending_select.clear();
        self.selection_epoch += 1;
        self.looks_new();
    }

    /// The generation of the tab's last request; events of any other are dropped.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Where the listing stands.
    pub fn status(&self) -> LoadStatus {
        self.status
    }

    /// The bytes the user can still write on the folder's volume, once known.
    pub fn free(&self) -> Option<u64> {
        self.free
    }

    /// Goes to the folder `to` and leaves the current one on the Back list. The rows, the
    /// selection and the free space are cleared until the listing of `to` comes.
    ///
    /// Going to the folder the tab is at is a [`Tab::reload`] and adds nothing to the
    /// history; from a list of what is below it, it is [`Tab::leave_deep`].
    pub fn navigate(&mut self, to: VPath) -> LoadRequest {
        if to == self.location {
            if let Some(request) = self.leave_deep() {
                return request;
            }
            // Chosen again: it is the folder the tab shows now, not a stand-in.
            self.stands_in_for = None;
            return self.refresh();
        }
        self.history.visit(self.place());
        self.load(to.into())
    }

    /// Lists the folder again. The rows and the selection stay until the new listing
    /// replaces them, which keeps the selection of the rows still there. The files that said nothing
    /// of what is in them are asked again. This is for the app itself, which does it whenever it may have
    /// missed something: how large the folders are that are as they were is not found out again.
    pub fn reload(&mut self) -> LoadRequest {
        self.aside.known.forget_silent();
        self.start_request()
    }

    /// The user has the folder listed again (F5): as [`Tab::reload`], and its folders are counted once more.
    pub fn refresh(&mut self) -> LoadRequest {
        self.aside.sums.renew();
        self.reload()
    }

    /// Goes to the folder before this one; `None` when there is none.
    pub fn go_back(&mut self) -> Option<LoadRequest> {
        let previous = self.history.go_back(self.place())?;
        Some(self.load(previous))
    }

    /// The tab is in the folder before this one as if it had never left it: Forward does not lead
    /// here. Nothing is listed; the next request brings the rows.
    pub fn take_back(&mut self) {
        if let Some(previous) = self.history.unvisit() {
            self.load(previous);
        }
    }

    /// The folders the tab keeps: where it is, the one it stands in for, and those of its history.
    fn places(&self) -> impl Iterator<Item = &VPath> {
        places_of(&self.location, &self.history).chain(&self.stands_in_for)
    }

    /// The folders the tab keeps are where `moved` says. When the one it shows has moved, the request
    /// that lists it there; the rows and the selection stay until then, as on a reload.
    fn follow(&mut self, moved: &Moved) -> Option<LoadRequest> {
        for place in self.history.places_mut() {
            moved.apply(&mut place.folder);
        }
        if let Some(folder) = &mut self.stands_in_for {
            moved.apply(folder);
        }
        // The view is the same folder's.
        if let Some((folder, _)) = &mut self.view_for {
            moved.apply(folder);
        }
        moved.apply(&mut self.location).then(|| {
            // What is still told of its folders goes by where they were.
            self.aside.sums.let_go();
            self.reload()
        })
    }

    /// The places `gone` are no more: the tab keeps none of them. When it shows one, the request for
    /// where it goes, which is where it was before, else the folder after, else `home`.
    fn forget(&mut self, gone: &HashSet<VPath>, home: Option<&VPath>) -> Option<LoadRequest> {
        self.history.retain(|place| !gone.contains(&place.folder));
        self.stands_in_for.take_if(|folder| gone.contains(folder));
        if !gone.contains(&self.location) {
            let place = self.place();
            self.history.join_equals(&place);
            return None;
        }
        let next = self
            .history
            .leave()
            .or_else(|| home.cloned().map(TabPlace::from));
        Some(match next {
            Some(next) => {
                self.history.join_equals(&next);
                self.load(next)
            }
            // With nowhere to go it says that the place is not there.
            None => self.reload(),
        })
    }

    /// Goes to the folder after this one; `None` when there is none.
    pub fn go_forward(&mut self) -> Option<LoadRequest> {
        let next = self.history.go_forward(self.place())?;
        Some(self.load(next))
    }

    /// Goes to the folder `index` places along the history `way` (0 is the next one), in one
    /// move ([`History::go_to`]); `None` when the history is not that long.
    pub fn go_to(&mut self, way: Way, index: usize) -> Option<LoadRequest> {
        let place = self.history.go_to(way, index, self.place())?;
        Some(self.load(place))
    }

    /// Goes to the parent folder, like [`Tab::navigate`], from an archive to the folder its file
    /// is in; `None` at a root. The folder or the archive it came from is selected, with the
    /// cursor, once it shows ([`Tab::select_names`]). From a list of what is below the folder it
    /// goes to the folder itself ([`Tab::leave_deep`]).
    pub fn go_up(&mut self) -> Option<LoadRequest> {
        if self.deep.is_some() {
            return self.leave_deep();
        }
        let parent = self.location.above()?;
        let came_from = self.location.shown_name();
        let request = self.navigate(parent);
        self.pending_select = came_from.into_iter().collect();
        self.pending_joins = false;
        Some(request)
    }

    /// The folder that request `generation` asked for is `to`, an address in an archive that the
    /// path asked for goes on into ([`LoadEvent::Inside`]): the tab is there now, and has been
    /// nowhere else on the way. `false`, and no change, for another request.
    pub fn move_inside(&mut self, generation: u64, to: VPath) -> bool {
        if !self.is_loading(generation) {
            return false;
        }
        self.location = to;
        self.dressed = None;
        true
    }

    /// The place the tab shows is `place` from now on, under the same step of its history; the next
    /// listing brings its rows.
    pub fn stand_at(&mut self, place: VPath) {
        self.location = place;
        self.dressed = None;
    }

    /// Whether the folder has been listed since the tab came to it.
    pub fn was_listed(&self) -> bool {
        self.was_listed
    }

    /// Takes one batch of the listing of request `generation`, unsorted. The rows change only
    /// at [`Tab::finish`], which sorts and filters the whole listing once. `false`, and no
    /// change, for a batch of another request or one that comes after the listing ended.
    pub fn apply_batch(&mut self, generation: u64, entries: Vec<Entry>) -> bool {
        if !self.is_loading(generation) {
            return false;
        }
        self.incoming.extend(entries);
        true
    }

    /// Ends the listing of request `generation`: with `Ok`, the batches become the rows
    /// (sorted here, on the calling thread); with `Err`, the tab shows that error and no rows.
    /// `false`, and no change, for another request or a listing that has ended already.
    pub fn finish(&mut self, generation: u64, result: Result<(), ErrorKind>) -> bool {
        if result.is_err() && self.walk_failed(generation) {
            return true;
        }
        if !self.is_loading(generation) {
            return false;
        }
        match result {
            Ok(()) => {
                let mut entries = std::mem::take(&mut self.incoming);
                self.note_order();
                put_in_order(&mut entries, self.shown_sort, &self.aside);
                self.show_listing(entries);
            }
            Err(kind) => {
                self.incoming.clear();
                self.pending.clear();
                self.all.clear();
                self.status = LoadStatus::Failed(kind);
                self.refresh_visible();
            }
        }
        true
    }

    /// Takes the whole listing of request `generation`, sorted by the worker in the order
    /// the request asked for, which keeps a long sort off the UI thread. When the tab's order
    /// has changed since, a short listing is sorted again here, and a long one shows in the
    /// order it came in until a worker sorts it ([`Tab::take_sort_request`]). `false`, and no
    /// change, for another request or a listing that has ended already.
    pub fn apply_sorted(&mut self, generation: u64, mut entries: Vec<Entry>) -> bool {
        if !self.is_loading(generation) {
            return false;
        }
        self.shown_sort = self.requested_sort;
        self.ordered = self.requested_known;
        self.sized = self.requested_sized;
        let placed = std::mem::take(&mut self.requested_placed);
        self.place_by(placed);
        let is_other = self.requested_sort != self.order();
        if is_other && entries.len() <= INLINE_SORT_ROWS && !self.waits_for_worn() {
            self.note_order();
            put_in_order(&mut entries, self.shown_sort, &self.aside);
        }
        self.incoming.clear();
        self.show_listing(entries);
        true
    }

    /// Takes changes the watch of request `generation` reported. A new or changed item is
    /// put where the order puts it (in place of the item of the same name, if any), a removed
    /// one goes, and a renamed one goes under its old name and comes under its new one. The
    /// selection and the cursor stay on the names that are still there.
    ///
    /// Changes that come before the listing are kept and go on top of it once it comes.
    /// `false`, and no change, for changes of another request.
    pub fn apply_changes(&mut self, generation: u64, changes: Vec<Change>) -> bool {
        if generation != self.generation {
            return false;
        }
        for change in &changes {
            match change {
                Change::Renamed { from, to } => {
                    self.aside.known.renamed(from, &to.name);
                    self.tagged.renamed(from, &to.name);
                    self.tagged.touched(&to.name);
                }
                Change::Upsert(entry) => self.tagged.touched(&entry.name),
                Change::Removed(_) => {}
            }
            self.aside.sums.follow(change);
        }
        if self.walking() {
            self.change_while_walking(changes);
            return true;
        }
        match self.status {
            LoadStatus::Loading => self.pending.extend(changes),
            LoadStatus::Ready => {
                if self.sorting.is_some() {
                    self.since_sort.extend(changes.iter().cloned());
                }
                let renamed = match self.lists_wearers() {
                    Some(_) => renamed_by(&self.selection.names(&self.visible), &changes),
                    None => HashMap::new(),
                };
                self.merge(changes);
                self.refresh_renamed(&renamed);
            }
            // There are no rows to change.
            LoadStatus::Failed(_) => {}
        }
        true
    }

    /// Takes the records of the trash's items of request `generation`
    /// ([`LoadEvent::TrashItems`]), which become the rows' records with the rows of the same
    /// listing. `false`, and no change, for another request or a listing that has ended.
    pub fn apply_trash_items(&mut self, generation: u64, items: Vec<TrashItem>) -> bool {
        if !self.is_loading(generation) {
            return false;
        }
        self.incoming_trash = Some(
            items
                .into_iter()
                .map(|item| (OsString::from(item.id.as_str()), item))
                .collect(),
        );
        true
    }

    /// The record of the trash's item that the row called `name` shows, as the listing of the
    /// rows found it; `None` outside the trash, and for a name of no row.
    pub fn trash_item(&self, name: &OsStr) -> Option<&TrashItem> {
        self.trash.get(name)
    }

    /// How much the trash holds, as the listing of the rows found it: every item, those that a
    /// filter hides too, as the question before the trash is emptied counts them. `None` outside
    /// the trash, and until its first listing has come.
    pub fn trash_sum(&self) -> Option<&TrashSum> {
        self.trash_sum.as_ref()
    }

    /// The items that were at `gone` in the trash have left it: no command acts on their rows any
    /// more, which stay until the next listing.
    pub(crate) fn forget_trashed(&mut self, gone: &HashSet<&Path>) {
        let before = self.trash.len();
        self.trash
            .retain(|_, item| !gone.contains(item.location.as_path()));
        if self.trash.len() != before {
            self.trash_sum = Some(TrashSum::of(&self.trash));
        }
    }

    /// Takes the free space of the volume of request `generation`. `false`, and no change,
    /// for another request.
    pub fn apply_space(&mut self, generation: u64, available: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.free = Some(available);
        true
    }

    /// Sorts by `key` alone: ascending for a new key, the other way round for the key that
    /// sorts now (a second click on a column head, [`FolderView::sort_by`]). Folders stay
    /// where the order puts them (first, or among the files).
    pub fn set_sort(&mut self, key: SortKey) {
        let mut view = self.view.clone();
        view.sort_by(key, false);
        self.set_view(view);
    }

    /// Shows or hides the hidden items. The selection keeps the rows that still show.
    pub fn set_show_hidden(&mut self, show: bool) {
        self.filter.show_hidden = show;
        self.aside.sums.want_all();
        self.refresh_visible();
    }

    /// What opening row `i` does: a folder is shown in the tab, a link is followed, and
    /// anything else is opened as a file. `None` for a row past the end.
    pub fn open_target(&self, i: usize) -> Option<OpenAction> {
        let entry = self.visible.get(i)?;
        let path = self.path_of(entry)?;
        Some(match entry.kind {
            EntryKind::Dir => OpenAction::Navigate(path),
            EntryKind::Symlink => OpenAction::Follow(path),
            EntryKind::File | EntryKind::Other => OpenAction::OpenFile(path),
        })
    }

    /// How many items the tab shows: its rows but for those that head others.
    pub fn items(&self) -> usize {
        self.visible.len() - self.heads
    }

    /// How many of each kind of item the rows are, for the light of the folder ([`crate::light`]):
    /// counted once for each set of rows, and by a few thousand of them alone in a long list, whose
    /// shares they tell well enough.
    pub fn mix(&self) -> Tally {
        const SEEN: usize = 4096;
        if let Some(mix) = self.mix.get() {
            return mix;
        }
        let step = self.visible.len() / SEEN + 1;
        let seen = self.visible.iter().step_by(step);
        let hues = seen.map(|row| Hue::of_entry(row));
        let mix = hues.collect::<Tally>().times(step);
        self.mix.set(Some(mix));
        mix
    }

    /// How many items the tab would show without the filter box's text.
    pub fn unfiltered(&self) -> usize {
        self.unfiltered
    }

    /// The parts of the status line ([`words::status_parts`]): the selection (its size is the
    /// sum of the selected files; a folder is counted as `+폴더`, never looked into), the
    /// rows, the filter while one hides rows, and the room left on the folder's drive; before all
    /// of them how many files were read, while an order waits for them ([`Tab::reading`]). The
    /// room is the tab's own, once a worker has read it, else `drive_free`, what the sidebar
    /// knows of the drive. Nothing here looks at the disk.
    pub fn status_parts(&self, drive_free: Option<u64>) -> Vec<String> {
        let picked = self.picked();
        // By folder, the rows that head others are no items: beside items they count as folders alone.
        let selected = if self.by_folder() && picked.folders < picked.rows {
            picked.rows - picked.folders
        } else {
            picked.rows
        };
        let worn: Vec<String> = self
            .worn_filter
            .chosen()
            .map(|what| self.worn().say(&what, |by| by.chip()))
            .collect();
        let is_filtered = !self.name_filter.is_empty() || !worn.is_empty();
        let filter = is_filtered.then(|| words::StatusFilter {
            text: &self.name_filter,
            worn: &worn,
            problem: self.filter_problem,
            shown: self.items(),
            of: self.unfiltered,
        });
        words::status_parts(&words::StatusFacts {
            items: self.items(),
            selected,
            selected_bytes: (picked.files > 0).then_some(picked.bytes),
            selected_folders: picked.folders,
            filter,
            free: self.free.or(drive_free),
            reading: self.reading(),
        })
    }

    /// The selected rows, counted once for each look.
    fn picked(&self) -> Picked {
        if let Some((look, picked)) = self.picked.get()
            && look == self.look
        {
            debug_assert_eq!(picked, self.count_picked(), "the look is as it was");
            return picked;
        }
        let picked = self.count_picked();
        self.picked.set(Some((self.look, picked)));
        picked
    }

    fn count_picked(&self) -> Picked {
        let mut picked = Picked::default();
        let rows = self.visible.iter();
        for row in rows.filter(|row| self.selection.is_selected(&row.name)) {
            picked.rows += 1;
            match row.kind {
                EntryKind::File => {
                    picked.files += 1;
                    picked.bytes += row.size;
                }
                EntryKind::Dir => picked.folders += 1,
                _ => {}
            }
        }
        picked
    }

    /// Moves the cursor to the first row whose name starts with what was typed, ignoring case,
    /// and on macOS the Unicode form ([`search_key`]), and selects that row alone (NAV-14); a row that
    /// heads those of its folder shows its whole way there, which may start with it too. Keys
    /// typed within [`TYPE_TO_SELECT_WINDOW`] of the last one add to the prefix; after a pause
    /// `text` starts a new one, and a prefix of spaces alone does nothing. Returns the row moved
    /// to, or `None` (and the selection stays) when no name matches. The user chooses here: a
    /// name that a job or [`Tab::go_up`] waits to select is forgotten, as for
    /// [`Tab::selection_mut`].
    pub fn type_to_select(&mut self, text: &str, now: Instant) -> Option<usize> {
        self.user_selects();
        let (prefix, last) = &mut self.type_buffer;
        if now.saturating_duration_since(*last) > TYPE_TO_SELECT_WINDOW {
            prefix.clear();
        }
        *last = now;
        prefix.push_str(text);
        if prefix.trim().is_empty() {
            prefix.clear();
            return None;
        }
        let wanted = search_key(OsStr::new(prefix.as_str()), Os::CURRENT);
        let starts = |name: &OsStr| search_key(name, Os::CURRENT).starts_with(&wanted);
        let heads = self.by_folder();
        let row = self.visible.iter().position(|entry| {
            starts(entry.shown_name())
                || heads && entry.kind == EntryKind::Dir && starts(&entry.name)
        })?;
        self.selection.click(row, &self.visible);
        Some(row)
    }

    /// Whether a name is being typed to select (NAV-14) at `now`: some of it has been typed, its
    /// last key came within [`TYPE_TO_SELECT_WINDOW`], and no other key came since
    /// ([`Tab::end_typing`]). A Space then types into the name rather than open quick look
    /// ([`keys::pane_command`](crate::keys::pane_command)).
    pub fn typing(&self, now: Instant) -> bool {
        let (prefix, last) = &self.type_buffer;
        !prefix.is_empty() && now.saturating_duration_since(*last) <= TYPE_TO_SELECT_WINDOW
    }

    /// A key other than a typed character came: the next one starts a new name.
    pub fn end_typing(&mut self) {
        self.type_buffer.0.clear();
    }

    /// Selects the rows called `names` and no others, and puts the cursor on the first of them
    /// in the list: the items a job has just made, renamed or pasted. A name that does not show
    /// yet is selected when it comes (by the listing or the watch): the first to come takes the
    /// selection's place and the cursor when none of `names` showed, and the others join it,
    /// unless the tab moves to another folder first or the user changes the selection meanwhile
    /// ([`Tab::selection_mut`], [`Tab::type_to_select`]). Gives the cursor's row when one of
    /// them shows already.
    pub fn select_names(&mut self, names: &[OsString]) -> Option<usize> {
        let wanted: HashSet<&OsStr> = names.iter().map(OsString::as_os_str).collect();
        let first = self
            .visible
            .iter()
            .position(|entry| wanted.contains(entry.name.as_os_str()));
        if let Some(first) = first {
            self.looks_new();
            self.selection.click(first, &self.visible);
            self.selection
                .select_where(&self.visible, true, |_, entry| {
                    wanted.contains(entry.name.as_os_str())
                });
        }
        let shown: HashSet<&OsStr> = self
            .visible
            .iter()
            .map(|entry| entry.name.as_os_str())
            .collect();
        self.pending_select = names
            .iter()
            .filter(|name| !shown.contains(name.as_os_str()))
            .cloned()
            .collect();
        self.pending_joins = first.is_some();
        first
    }

    /// The row a waiting [`Tab::select_names`] has selected since the last call, to scroll to.
    pub fn take_revealed(&mut self) -> Option<usize> {
        self.revealed.take()
    }

    /// Makes the tab stand in for `folder`, a folder of the last run that is not there yet (a
    /// slow drive, an unplugged one): it shows another folder (home) meanwhile, and the
    /// settings keep `folder` for it. A reload keeps that; going anywhere ends it.
    pub fn stand_in_for(&mut self, folder: VPath) {
        self.stands_in_for = Some(folder);
    }

    /// The folder the tab stands in for, if it does.
    pub fn stands_in_for(&self) -> Option<&VPath> {
        self.stands_in_for.as_ref()
    }

    /// Ends the tab's standing in (its folder turned out to be gone).
    pub fn end_stand_in(&mut self) {
        self.stands_in_for = None;
    }

    /// Whether the listing of request `generation` is still awaited.
    fn is_loading(&self, generation: u64) -> bool {
        generation == self.generation && self.status == LoadStatus::Loading
    }

    /// Moves to `to` without touching the history: no rows, no selection, no free space, and no
    /// folder stood in for any more.
    fn load(&mut self, to: TabPlace) -> LoadRequest {
        self.location = to.folder;
        self.deep = to.asked.map(Deep::new);
        self.stands_in_for = None;
        self.all.clear();
        self.shown_sort = self.order();
        self.aside = Aside::default();
        self.dressing = false;
        self.found_by = None;
        self.tagged = Known::default();
        self.ordered = 0;
        self.sized = 0;
        self.placed = Placed::default();
        self.gathering = Gathering::default();
        self.visible.clear();
        self.looks_new();
        self.unfiltered = 0;
        self.heads = 0;
        self.name_filter.clear();
        self.name_pattern = None;
        self.filter_problem = None;
        self.worn_filter = WornFilter::default();
        self.selection = if self.by_folder() {
            Selection::among_heads()
        } else {
            Selection::default()
        };
        self.was_listed = false;
        self.free = None;
        self.pending_select.clear();
        self.revealed = None;
        self.trash.clear();
        self.trash_sum = None;
        self.start_request()
    }

    /// A request with a new generation for the tab's folder; the rows stay as they are.
    fn start_request(&mut self) -> LoadRequest {
        self.generation = next_generation();
        self.tagged.all_stale();
        self.reopened = false;
        self.status = LoadStatus::Loading;
        self.incoming.clear();
        self.pending.clear();
        self.requested_sort = self.order();
        self.requested_known = self.aside.known.times();
        self.requested_sized = self.aside.sums.settled();
        self.requested_placed = Placed::by(&self.aside.worn);
        self.sorting = None;
        self.since_sort.clear();
        self.incoming_trash = None;
        LoadRequest {
            generation: self.generation,
            path: self.location.clone(),
            sort: self.order(),
            deep: self.deep_request(),
            aside: self.aside.clone(),
            // The window's state puts them in (`AppState::settle_views`).
            kept: None,
            stickers: Snapshot::default(),
        }
    }

    /// Makes the sorted `entries`, with the changes that came before them, the rows. A list
    /// without a cursor (a folder just opened) gets it on its first row, nothing selected, so
    /// that the keys start from there; that row is not chosen by the user, and no command that
    /// changes files acts on it ([`Selection::place_cursor`]).
    fn show_listing(&mut self, entries: Vec<Entry>) {
        let before = std::mem::replace(&mut self.all, shared(entries));
        // The rows of the trash and their records come of one listing.
        if let Some(trash) = self.incoming_trash.take() {
            self.trash_sum = Some(TrashSum::of(&trash));
            self.trash = trash;
        }
        let pending = std::mem::take(&mut self.pending);
        self.merge(pending);
        self.place_arrived();
        self.status = LoadStatus::Ready;
        self.was_listed = true;
        self.aside.sums.relisted(&before, &self.all);
        self.aside.sums.forget_others(&self.all);
        // A disk may have gone or come back since the rows that show were listed.
        let renamed = match self.lists_wearers() {
            Some(_) => {
                let chosen = self.selection.names(&self.visible);
                renamed_rows(&chosen, &self.visible, &self.all)
            }
            None => HashMap::new(),
        };
        self.refresh_renamed(&renamed);
        if self.selection.cursor().is_none() && self.pending_select.is_empty() {
            self.looks_new();
            self.selection.place_cursor(0, &self.visible);
        }
    }

    /// Applies `changes`, in their order, to `all`, which stays in its order.
    fn merge(&mut self, changes: Vec<Change>) {
        if !changes.is_empty() {
            let (sort, placed) = (self.shown_sort, &mut self.placed);
            merge_changes(&mut self.all, changes, sort, placed, &self.aside);
        }
    }

    /// Filters `all` into `visible` again and carries the selection over.
    fn refresh_visible(&mut self) {
        self.refresh_renamed(&HashMap::new());
    }

    /// [`Tab::refresh_visible`] once rows of `all` have other names: `renamed` has the new ones by the old ones.
    fn refresh_renamed(&mut self, renamed: &HashMap<OsString, OsString>) {
        let filter = self.shown_filter();
        let old = std::mem::take(&mut self.visible);
        let mut unfiltered = 0;
        let wanted = self.name_pattern.as_ref();
        let chosen = self.chosen_by_worn();
        let finds = |at: usize, entry: &Entry| {
            chosen.as_ref().is_none_or(|chosen| chosen[at])
                && wanted.is_none_or(|it| it.matches(entry.shown_name()))
        };
        let mut shows = |at: usize, entry: &Entry| {
            let is_visible = filter.is_visible(entry);
            unfiltered += usize::from(is_visible);
            is_visible && finds(at, entry)
        };
        (self.visible, self.heads) = if self.by_folder() {
            deep::under_heads(&self.all, shows)
        } else {
            let rows = self.all.iter().enumerate();
            let rows = rows.filter(|(at, row)| shows(*at, row));
            (rows.map(|(_, row)| Row::clone(row)).collect(), 0)
        };
        self.unfiltered = unfiltered;
        self.mix.set(None);
        self.gathering.look_again();
        self.looks_new();
        self.selection.reconcile_as(&old, &self.visible, renamed);
        self.select_arrived();
    }

    /// Selects the names [`Tab::select_names`] waits for that show now: the first of them takes
    /// the selection's place and the cursor (to scroll to, [`Tab::take_revealed`]) when none of
    /// the same call was selected before, and the others join the selection.
    fn select_arrived(&mut self) {
        if self.pending_select.is_empty() {
            return;
        }
        let waiting: HashSet<&OsStr> = self
            .pending_select
            .iter()
            .map(OsString::as_os_str)
            .collect();
        let arrived: HashSet<OsString> = self
            .visible
            .iter()
            .filter(|entry| waiting.contains(entry.name.as_os_str()))
            .map(|entry| entry.name.clone())
            .collect();
        let Some(first) = self
            .visible
            .iter()
            .position(|entry| arrived.contains(&entry.name))
        else {
            return;
        };
        if !self.pending_joins {
            self.selection.click(first, &self.visible);
            self.revealed = Some(first);
            self.pending_joins = true;
        }
        self.selection
            .select_where(&self.visible, true, |_, entry| {
                arrived.contains(&entry.name)
            });
        self.pending_select.retain(|name| !arrived.contains(name));
    }
}

/// Whether an order looks at what is found out apart from the rows: it is made only once that is there
/// ([`Tab::take_sort_request`]).
fn waits_for_others(sort: SortSpec) -> bool {
    sort.needs_facts() || sort.needs_labels()
}

/// Applies `changes`, in their order, to `entries`, which are sorted by `sort` and stay so; where it looks at
/// what they wear, that is what `placed` says of those that are there, and comes to hold for the new ones.
///
/// The rows that go are dropped in one pass, and the rows that come are merged in with one more
/// ([`merge_entries`]), so a burst of changes costs little more than a single one.
fn merge_changes(
    entries: &mut Vec<Row>,
    changes: Vec<Change>,
    sort: SortSpec,
    placed: &mut Placed,
    aside: &Aside,
) {
    // The names whose current row goes, and the rows that come, by name (a later change of a
    // name replaces an earlier one).
    let mut gone: HashSet<OsString> = HashSet::new();
    let mut arrived: HashMap<OsString, Entry> = HashMap::new();
    for change in changes {
        match change {
            Change::Upsert(entry) => {
                gone.insert(entry.name.clone());
                arrived.insert(entry.name.clone(), entry);
            }
            Change::Removed(name) => {
                arrived.remove(&name);
                gone.insert(name);
            }
            Change::Renamed { from, to } => {
                arrived.remove(&from);
                gone.insert(from);
                // An item that was there under the new name has been replaced.
                gone.insert(to.name.clone());
                arrived.insert(to.name.clone(), to);
            }
        }
    }
    if !gone.is_empty() {
        entries.retain(|entry| !gone.contains(&entry.name));
    }
    let arrived = shared(arrived.into_values());
    if sort.needs_labels() {
        placed.change(&gone, &arrived, &aside.worn);
    }
    merge_entries(entries, arrived, &sort, &placed.beside(aside), aside);
}

/// What [`Pane::handle`] did with an event, and what the caller does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handled {
    /// No tab of the pane has the event's generation: the event is late, and was dropped.
    Stale,
    /// Tab `tab` took the event; redraw it if it shows.
    Applied { tab: usize },
    /// Tab `tab` may have missed changes and lists its folder again: the caller hands
    /// `request` to the loader and drops the ticket of the event's generation.
    Reload {
        tab: usize,
        request: Box<LoadRequest>,
    },
    /// The watch of tab `tab` ended at `path` and no change follows: the folder was removed,
    /// moved or replaced by another one, or the watch failed while it is still there. The tab
    /// is left as it is, and the caller:
    ///
    /// 1. keeps the ticket of `generation`: a listing that is still running still comes;
    /// 2. on a worker thread, waits a moment (a folder replaced in one go, such as
    ///    `rm -rf dist && mkdir dist`, is back by then) and finds
    ///    [`Loader::nearest_existing_parent`] of `path`;
    /// 3. back on the UI thread, if the tab still has `generation`
    ///    ([`Pane::tab_by_generation_mut`]), navigates it to that folder, or home when none is
    ///    left. When the folder found is `path` itself, [`Tab::navigate`] lists it again with a
    ///    new watch, which shows a replaced folder's new contents; the caller allows that at
    ///    most once per folder every few seconds, so that a watch that keeps failing on a
    ///    folder that is there cannot reload it in a loop.
    ///
    /// [`Loader::nearest_existing_parent`]: crate::loader::Loader::nearest_existing_parent
    Vanished {
        tab: usize,
        generation: u64,
        path: VPath,
    },
}

/// One of the two folder panes: its tabs, of which one shows, and the tabs it closed last. A
/// pane has at least one tab.
#[derive(Debug)]
pub struct Pane {
    tabs: Vec<Tab>,
    active: usize,
    /// The tabs closed last, the last one at the back: at most [`CLOSED_TABS_KEPT`].
    closed: VecDeque<ClosedTab>,
}

/// What [`Pane::reopen`] brings back of a closed tab: where it was in the tab bar, its folder
/// and history, its order, and whether it was pinned. Its rows and selection are not kept: the
/// folder is listed again.
#[derive(Debug)]
struct ClosedTab {
    /// Its position when it was closed.
    index: usize,
    place: TabPlace,
    history: History<TabPlace>,
    view: FolderView,
    pinned: bool,
}

impl Pane {
    /// A pane with one tab, about to show `location` in the default order, and the request
    /// for its listing.
    pub fn new(location: VPath, filter: VisibilityFilter) -> (Pane, LoadRequest) {
        let (tab, request) = Tab::new(location, SortSpec::default(), filter);
        (
            Pane {
                tabs: vec![tab],
                active: 0,
                closed: VecDeque::new(),
            },
            request,
        )
    }

    /// The tabs, in the order of the tab bar.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// The tabs, to change one (to show hidden items in every tab, for example).
    pub fn tabs_mut(&mut self) -> &mut [Tab] {
        &mut self.tabs
    }

    /// The folders that the tabs keep, those of the closed ones too.
    pub(crate) fn places(&self) -> impl Iterator<Item = &VPath> {
        let closed = self
            .closed
            .iter()
            .flat_map(|closed| places_of(&closed.place.folder, &closed.history));
        self.tabs.iter().flat_map(Tab::places).chain(closed)
    }

    /// The folders that the tabs keep are where `moved` says. The requests that list the folders shown
    /// again, each with the generation of its tab's listing before.
    pub(crate) fn follow(&mut self, moved: &Moved) -> Vec<(u64, LoadRequest)> {
        for closed in &mut self.closed {
            moved.apply(&mut closed.place.folder);
            for place in closed.history.places_mut() {
                moved.apply(&mut place.folder);
            }
        }
        self.tabs
            .iter_mut()
            .filter_map(|tab| Some((tab.generation, tab.follow(moved)?)))
            .collect()
    }

    /// The places `gone` are no more: no tab keeps one, nor a closed one, which goes when it has no
    /// other place. The requests of the tabs that showed one, for where they go ([`Tab::forget`]).
    pub(crate) fn forget(
        &mut self,
        gone: &HashSet<VPath>,
        home: Option<&VPath>,
    ) -> Vec<LoadRequest> {
        self.closed.retain_mut(|closed| {
            closed.history.retain(|place| !gone.contains(&place.folder));
            if gone.contains(&closed.place.folder) {
                match closed.history.leave() {
                    Some(place) => closed.place = place,
                    None => return false,
                }
            }
            closed.history.join_equals(&closed.place);
            true
        });
        self.tabs
            .iter_mut()
            .filter_map(|tab| tab.forget(gone, home))
            .collect()
    }

    /// The position of the tab that shows.
    pub fn active(&self) -> usize {
        self.active
    }

    /// The tab that shows.
    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// The tab that shows, to change.
    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Opens a tab at `location` after the last one and shows it. It takes the order and the
    /// filter of the tab that showed.
    pub fn add_tab(&mut self, location: VPath) -> LoadRequest {
        let current = self.active_tab();
        let (tab, request) = Tab::with_view(location, current.view.clone(), current.filter);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        request
    }

    /// Closes tab `i` and returns it, so that the caller can drop its ticket; the pane keeps
    /// what [`Pane::reopen`] needs to bring it back. The tab that showed keeps showing, or its
    /// right neighbour (the left one at the end) when it was `i`. `None`, and no change, for
    /// the last tab or a position past the end.
    pub fn close_tab(&mut self, i: usize) -> Option<Tab> {
        let closed = self.take_tab(i)?;
        if self.closed.len() == CLOSED_TABS_KEPT {
            self.closed.pop_front();
        }
        self.closed.push_back(ClosedTab {
            index: i,
            place: closed.place(),
            history: closed.history.clone(),
            view: closed.view.clone(),
            pinned: closed.pinned,
        });
        Some(closed)
    }

    /// Whether a closed tab is there to reopen.
    pub fn can_reopen(&self) -> bool {
        !self.closed.is_empty()
    }

    /// Opens the tab closed last again, where it was in the tab bar (or at the end, when the
    /// bar is shorter now), at its folder, with its history, its order and its pin, and shows
    /// it. It is a new tab: the request for its listing has a new generation, so a late event
    /// of the closed one does not reach it; and it is [reopened](Tab::take_reopened) until that
    /// listing comes. `None` when no closed tab is left.
    pub fn reopen(&mut self) -> Option<LoadRequest> {
        let closed = self.closed.pop_back()?;
        let filter = self.active_tab().filter;
        let (mut tab, request) = Tab::at(closed.place, closed.view, filter);
        tab.history = closed.history;
        tab.pinned = closed.pinned;
        tab.reopened = true;
        let at = closed.index.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
        Some(request)
    }

    /// Opens a copy of tab `i` right after it, at its folder, with its history and its order,
    /// not pinned, and shows it; the copy lists the folder itself. `None` for a position past
    /// the end.
    pub fn duplicate(&mut self, i: usize) -> Option<LoadRequest> {
        let original = self.tabs.get(i)?;
        let (mut tab, request) = Tab::at(original.place(), original.view.clone(), original.filter);
        tab.history = original.history.clone();
        self.open_beside(i, tab);
        Some(request)
    }

    /// Puts `tab`, which has made its request ([`Tab::fork`]), right after tab `i`, and shows
    /// it.
    pub fn open_beside(&mut self, i: usize, tab: Tab) {
        let at = (i + 1).min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
    }

    /// Moves tab `from` to `slot`, a place between the tabs as they are now (0 before the
    /// first, the number of tabs after the last). The tab that shows keeps showing. `false`,
    /// and no change, when that leaves the tab where it is or a position is past the end.
    pub fn move_tab(&mut self, from: usize, slot: usize) -> bool {
        if from >= self.tabs.len() || slot > self.tabs.len() || slot == from || slot == from + 1 {
            return false;
        }
        let shown = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        let to = if slot > from { slot - 1 } else { slot };
        self.tabs.insert(to, tab);
        self.active = self.position(shown).unwrap_or(0);
        true
    }

    /// Takes tab `i` out of the pane, to put it in the other one ([`Pane::insert_tab`]); the
    /// pane does not keep it to reopen. The tab that showed keeps showing, or its right
    /// neighbour (the left one at the end) when it was `i`. `None`, and no change, for the last
    /// tab or a position past the end.
    pub fn take_tab(&mut self, i: usize) -> Option<Tab> {
        if self.tabs.len() <= 1 || i >= self.tabs.len() {
            return None;
        }
        let taken = self.tabs.remove(i);
        if i < self.active || self.active == self.tabs.len() {
            self.active -= 1;
        }
        Some(taken)
    }

    /// Puts `tab`, taken from the other pane with its listing and generation, at `slot` (past
    /// the end: after the last tab), and shows it.
    pub fn insert_tab(&mut self, slot: usize, tab: Tab) {
        let at = slot.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
    }

    /// The position of the tab whose id is `id`, if it is in this pane.
    pub fn position(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Shows tab `i`; `false`, and no change, for a position past the end.
    pub fn select_tab(&mut self, i: usize) -> bool {
        if i >= self.tabs.len() {
            return false;
        }
        self.active = i;
        true
    }

    /// The tab whose last request has `generation`, if any.
    pub fn tab_by_generation_mut(&mut self, generation: u64) -> Option<&mut Tab> {
        self.tabs
            .iter_mut()
            .find(|tab| tab.generation == generation)
    }

    /// Hands `event` to the tab that asked for it, whichever tab shows, and says what to do
    /// next. A rescan reloads the tab here; a vanished folder is left to the caller, which
    /// needs a worker thread to find where to go.
    pub fn handle(&mut self, event: LoadEvent) -> Handled {
        let generation = event.generation();
        let Some(tab) = self
            .tabs
            .iter()
            .position(|tab| tab.generation == generation)
        else {
            return Handled::Stale;
        };
        let target = &mut self.tabs[tab];
        match event {
            // A tab never asks for names (`Loader::list_names`).
            LoadEvent::Names { .. } => return Handled::Stale,
            LoadEvent::Listed { entries, .. } => {
                target.apply_sorted(generation, entries);
            }
            LoadEvent::Found {
                sort,
                entries,
                done,
                ..
            } => {
                target.apply_found(generation, sort, entries, done);
            }
            LoadEvent::Searching { folders, found, .. } => {
                target.apply_searching(generation, folders, found);
            }
            LoadEvent::Failed { kind, .. } => {
                target.finish(generation, Err(kind));
            }
            LoadEvent::Inside { path, .. } => {
                target.move_inside(generation, path);
            }
            LoadEvent::Locked { .. } => {
                target.finish(generation, Err(ErrorKind::PasswordNeeded));
            }
            LoadEvent::Changes { changes, .. } => {
                target.apply_changes(generation, changes);
            }
            // The caller goes on with the next look ([`Tab::looked`]).
            LoadEvent::Rechecked { changes, .. } => {
                if !changes.is_empty() {
                    target.apply_changes(generation, changes);
                }
            }
            LoadEvent::Space { available, .. } => {
                target.apply_space(generation, available);
            }
            LoadEvent::TrashItems { items, .. } => {
                target.apply_trash_items(generation, items);
            }
            // It is of the archive, not of this tab: the state keeps it. What is known of the disks goes to
            // who keeps the labels and tags.
            LoadEvent::Archive { .. } | LoadEvent::Disk { .. } | LoadEvent::Met { .. } => {}
            LoadEvent::Wearing { stickers, .. } => target.found_by(generation, &stickers),
            LoadEvent::Rescan { .. } => {
                return Handled::Reload {
                    tab,
                    request: Box::new(target.reload()),
                };
            }
            LoadEvent::Vanished { .. } => {
                return Handled::Vanished {
                    tab,
                    generation,
                    path: target.location.clone(),
                };
            }
        }
        Handled::Applied { tab }
    }
}

/// The folder `here` and those of `history`.
fn places_of<'a>(
    here: &'a VPath,
    history: &'a History<TabPlace>,
) -> impl Iterator<Item = &'a VPath> {
    let visited = [Way::Back, Way::Forward]
        .into_iter()
        .flat_map(|way| history.list(way));
    std::iter::once(here).chain(visited.map(|place| &place.folder))
}

/// `path` and the folders above it, the root first: the pieces of a tab's path row. An archive is
/// one of them, in the folder its file is in.
pub fn ancestors(path: &VPath) -> Vec<VPath> {
    let mut chain = vec![path.clone()];
    while let Some(parent) = chain.last().and_then(VPath::above) {
        chain.push(parent);
    }
    chain.reverse();
    chain
}

/// The key a name is found by when the user types to find it, on `os`: type to select
/// (NAV-14), and the folder tree's filter. Case never counts, on any system;
/// where `os` takes the two Unicode forms of a name for one (macOS), they fold alike too, so the
/// composed text an input method types finds a decomposed name. See `rf_vfs::fold_name`.
pub fn search_key(text: &OsStr, os: Os) -> String {
    fold_name(text, NameFolding::of(os).ignoring_case())
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::time::Duration;

    use rf_core::{Attributes, EntryKind};
    use rf_vfs::SortOrder;

    use super::*;

    fn folder(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    fn file(name: &str, size: u64) -> Entry {
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = size;
        entry
    }

    fn dir(name: &str) -> Entry {
        Entry::new(name, EntryKind::Dir)
    }

    fn hidden(mut entry: Entry) -> Entry {
        entry.attributes |= Attributes::HIDDEN;
        entry
    }

    /// No names, to compare an empty list with.
    const NONE: [&str; 0] = [];

    fn names(entries: &[Row]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| entry.name.to_str().expect("test names are text"))
            .collect()
    }

    /// A tab at `at` that has listed `entries` (in any order).
    fn ready_tab(at: &str, entries: Vec<Entry>) -> Tab {
        let (mut tab, request) =
            Tab::new(folder(at), SortSpec::default(), VisibilityFilter::default());
        assert!(tab.apply_batch(request.generation, entries));
        assert!(tab.finish(request.generation, Ok(())));
        assert_eq!(tab.status(), LoadStatus::Ready);
        tab
    }

    fn selected(tab: &Tab) -> Vec<&str> {
        let indices = tab.selection().indices(tab.visible());
        indices
            .into_iter()
            .map(|i| tab.visible()[i].name.to_str().expect("test names are text"))
            .collect()
    }

    #[test]
    fn navigate_bumps_generation() {
        let mut tab = ready_tab("a", vec![file("x", 1)]);
        let before = tab.generation();
        tab.selection_mut().0.select_all(&[OsString::from("x")]);

        let request = tab.navigate(folder("b"));
        assert!(request.generation > before);
        assert_eq!(request.generation, tab.generation());
        assert_eq!(request.path, folder("b"));
        assert_eq!(tab.location(), &folder("b"));
        assert_eq!(tab.status(), LoadStatus::Loading);
        assert!(tab.visible().is_empty() && tab.all().is_empty());
        assert!(tab.selection().is_empty());
        assert!(tab.history().can_back());

        // Opening the folder the tab is at reloads it: a new generation, no new history.
        let again = tab.navigate(folder("b"));
        assert!(again.generation > request.generation);
        assert_eq!(tab.go_back().map(|r| r.path), Some(folder("a")));
        assert!(!tab.history().can_back());
    }

    #[test]
    fn generations_differ_across_tabs() {
        let (one, first) = Tab::new(
            folder("a"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        let (two, second) = Tab::new(
            folder("a"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        assert_ne!(first.generation, second.generation);
        assert_ne!(one.generation(), two.generation());
    }

    #[test]
    fn stale_listing_is_dropped() {
        let (mut tab, at_a) = Tab::new(
            folder("a"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        let at_b = tab.navigate(folder("b"));

        // A's listing comes in late, in batches or sorted: B's screen does not take it.
        assert!(!tab.apply_batch(at_a.generation, vec![file("from-a", 1)]));
        assert!(!tab.finish(at_a.generation, Ok(())));
        assert!(!tab.apply_sorted(at_a.generation, vec![file("from-a", 1)]));
        assert!(!tab.finish(at_a.generation, Err(ErrorKind::NotFound)));
        assert!(!tab.apply_space(at_a.generation, 5));
        assert_eq!(tab.status(), LoadStatus::Loading);
        assert_eq!(names(tab.visible()), NONE);
        assert_eq!(tab.free(), None);

        assert!(tab.apply_sorted(at_b.generation, vec![file("from-b", 1)]));
        assert!(tab.apply_space(at_b.generation, 7));
        assert_eq!(names(tab.visible()), ["from-b"]);
        assert_eq!(tab.free(), Some(7));
        // A listing comes once: a second one for the same request is not taken either.
        assert!(!tab.apply_sorted(at_b.generation, vec![file("again", 1)]));
        assert_eq!(names(tab.visible()), ["from-b"]);
    }

    #[test]
    fn listing_is_sorted_and_filtered_once() {
        let (mut tab, request) = Tab::new(
            folder("a"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        assert!(tab.apply_batch(request.generation, vec![file("b10", 1), dir("z")]));
        assert!(tab.apply_batch(
            request.generation,
            vec![file("b2", 1), hidden(file("h", 1))]
        ));
        // Nothing shows before the listing is complete.
        assert_eq!(names(tab.visible()), NONE);
        assert!(tab.finish(request.generation, Ok(())));
        assert_eq!(names(tab.visible()), ["z", "b2", "b10"]);
        assert_eq!(names(tab.all()), ["z", "b2", "b10", "h"]);

        // A listing sorted by the worker in an order the tab has left since is sorted again.
        let request = tab.reload();
        tab.set_sort(SortKey::Name);
        assert!(tab.apply_sorted(
            request.generation,
            vec![dir("z"), file("a", 1), file("b", 1)]
        ));
        assert_eq!(names(tab.visible()), ["z", "b", "a"]);

        let request = tab.reload();
        assert!(tab.finish(request.generation, Err(ErrorKind::PermissionDenied)));
        assert_eq!(
            tab.status(),
            LoadStatus::Failed(ErrorKind::PermissionDenied)
        );
        assert_eq!(names(tab.visible()), NONE);
    }

    #[test]
    fn stale_changes_are_dropped() {
        let (mut tab, at_a) = Tab::new(
            folder("a"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        let at_b = tab.navigate(folder("b"));
        assert!(tab.apply_sorted(at_b.generation, vec![file("b1", 1)]));

        // A's watch reports a change after the tab left A.
        assert!(!tab.apply_changes(
            at_a.generation,
            vec![
                Change::Upsert(file("from-a", 1)),
                Change::Removed(OsString::from("b1")),
            ]
        ));
        assert_eq!(names(tab.visible()), ["b1"]);

        // Through the pane, the late events are reported as stale.
        let (mut pane, first) = Pane::new(folder("a"), VisibilityFilter::default());
        let second = pane.active_tab_mut().navigate(folder("b"));
        for event in [
            LoadEvent::Changes {
                generation: first.generation,
                changes: vec![Change::Upsert(file("from-a", 1))],
            },
            LoadEvent::Listed {
                generation: first.generation,
                entries: vec![file("from-a", 1)],
            },
            LoadEvent::Space {
                generation: first.generation,
                available: 1,
            },
            LoadEvent::Rescan {
                generation: first.generation,
            },
            LoadEvent::Vanished {
                generation: first.generation,
            },
        ] {
            assert_eq!(pane.handle(event), Handled::Stale);
        }
        assert_eq!(pane.active_tab().generation(), second.generation);
        assert_eq!(pane.active_tab().status(), LoadStatus::Loading);
    }

    #[test]
    fn changes_keep_selection_by_name() {
        let mut tab = ready_tab(
            "a",
            vec![file("a", 1), file("b", 2), file("c", 3), file("d", 4)],
        );
        let generation = tab.generation();
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(1, rows);
            selection.toggle(3, rows);
        }
        assert_eq!(selected(&tab), ["b", "d"]);

        // Another app adds a0, removes c, renames a to z and rewrites b.
        assert!(tab.apply_changes(
            generation,
            vec![
                Change::Upsert(file("a0", 1)),
                Change::Removed(OsString::from("c")),
                Change::Renamed {
                    from: OsString::from("a"),
                    to: file("z", 1),
                },
                Change::Upsert(file("b", 20)),
            ]
        ));
        assert_eq!(names(tab.visible()), ["a0", "b", "d", "z"]);
        assert_eq!(tab.visible()[1].size, 20);
        assert_eq!(selected(&tab), ["b", "d"]);
        // The cursor stays on d, which moved up a row.
        assert_eq!(tab.selection().cursor(), Some(2));

        // A change the listing already showed changes nothing, and removing what is not
        // there either.
        assert!(tab.apply_changes(
            generation,
            vec![
                Change::Upsert(file("d", 4)),
                Change::Removed(OsString::from("gone"))
            ]
        ));
        assert_eq!(names(tab.visible()), ["a0", "b", "d", "z"]);

        // Many changes at once land in order too.
        let many: Vec<Change> = (0..300)
            .map(|i| Change::Upsert(file(&format!("m{i}"), 1)))
            .collect();
        assert!(tab.apply_changes(generation, many));
        assert_eq!(tab.visible().len(), 304);
        assert_eq!(names(&tab.visible()[..4]), ["a0", "b", "d", "m0"]);
        assert_eq!(names(&tab.visible()[4..6]), ["m1", "m2"]);
        assert_eq!(tab.visible()[303].name, "z");
        assert_eq!(selected(&tab), ["b", "d"]);
    }

    #[test]
    fn a_changed_row_moves_to_its_place() {
        let mut tab = ready_tab(
            "a",
            vec![file("a", 10), file("b", 20), file("c", 30), dir("d")],
        );
        tab.set_sort(SortKey::Size);
        assert_eq!(names(tab.visible()), ["d", "a", "b", "c"]);
        let generation = tab.generation();
        // a grows past c, x arrives in the middle, and y and w at the ends.
        assert!(tab.apply_changes(
            generation,
            vec![
                Change::Upsert(file("a", 40)),
                Change::Upsert(file("x", 25)),
                Change::Upsert(file("y", 99)),
                Change::Upsert(file("w", 1)),
            ]
        ));
        assert_eq!(names(tab.visible()), ["d", "w", "b", "x", "c", "a", "y"]);
        assert_eq!(names(tab.all()), names(tab.visible()));
    }

    #[test]
    fn changes_during_loading_are_kept() {
        let (mut tab, request) = Tab::new(
            folder("a"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        // The watch starts before the listing, so its changes can arrive first.
        assert!(tab.apply_changes(
            request.generation,
            vec![
                Change::Upsert(file("new", 1)),
                Change::Removed(OsString::from("old"))
            ]
        ));
        assert_eq!(names(tab.visible()), NONE);
        assert!(tab.apply_sorted(request.generation, vec![file("keep", 1), file("old", 1)]));
        assert_eq!(names(tab.visible()), ["keep", "new"]);
    }

    #[test]
    fn sort_toggles_on_same_key() {
        let mut tab = ready_tab(
            "a",
            vec![file("b", 30), dir("d"), file("a", 10), file("c", 20)],
        );
        assert_eq!(names(tab.visible()), ["d", "a", "b", "c"]);
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(1, rows);
        }

        tab.set_sort(SortKey::Name);
        assert_eq!(tab.sort().primary.order, SortOrder::Descending);
        // Folders stay first in either direction.
        assert_eq!(names(tab.visible()), ["d", "c", "b", "a"]);
        assert_eq!(selected(&tab), ["a"]);
        assert_eq!(tab.selection().cursor(), Some(3));

        tab.set_sort(SortKey::Name);
        assert_eq!(tab.sort().primary.order, SortOrder::Ascending);
        assert_eq!(names(tab.visible()), ["d", "a", "b", "c"]);

        // Another key starts ascending.
        tab.set_sort(SortKey::Size);
        assert_eq!(tab.sort().primary.key, SortKey::Size);
        assert_eq!(tab.sort().primary.order, SortOrder::Ascending);
        assert_eq!(names(tab.visible()), ["d", "a", "c", "b"]);
        tab.set_sort(SortKey::Size);
        assert_eq!(names(tab.visible()), ["d", "b", "c", "a"]);
        // The next listing is asked for in the new order.
        assert_eq!(tab.reload().sort, tab.sort());
    }

    /// A tab at `at` that has listed `count` files `f0`, `f1`, … of growing sizes, more than
    /// the UI thread sorts.
    fn long_tab(count: usize) -> Tab {
        ready_tab(
            "long",
            (0..count)
                .map(|i| file(&format!("f{i}"), u64::try_from(i).unwrap_or(0)))
                .collect(),
        )
    }

    #[test]
    fn a_long_listing_is_sorted_by_a_worker_and_the_rows_wait_in_their_order() {
        let count = INLINE_SORT_ROWS + 1;
        let mut tab = long_tab(count);
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(1, rows);
        }
        tab.set_sort(SortKey::Size);
        // The header says the new order at once; the rows keep the old one meanwhile.
        assert_eq!(tab.sort().primary.key, SortKey::Size);
        assert_eq!(tab.visible()[0].name, "f0");
        assert_eq!(tab.visible()[1].name, "f1");
        let request = tab.take_sort_request().expect("a worker sorts");
        assert_eq!(request.generation, tab.generation());
        assert_eq!(request.entries.len(), count);
        // Asked once.
        assert_eq!(tab.take_sort_request(), None);

        // A change while the worker sorts goes on top of what it gives back.
        let generation = tab.generation();
        assert!(tab.apply_changes(
            generation,
            vec![
                Change::Upsert(file("new", 0)),
                Change::Removed(OsString::from("f2"))
            ]
        ));
        let by_size = request.run();
        assert!(tab.apply_sort(by_size.clone()));
        assert_eq!(tab.visible().len(), count);
        assert_eq!(names(&tab.visible()[..3]), ["f0", "new", "f1"]);
        assert!(!tab.visible().iter().any(|entry| entry.name == "f2"));
        // The selection follows its name, and the same rows again are no news.
        assert_eq!(selected(&tab), ["f1"]);
        assert!(!tab.apply_sort(by_size));

        // Another order asked for before the first came: the first is dropped.
        tab.set_sort(SortKey::Size);
        let first = tab.take_sort_request().expect("descending");
        tab.set_sort(SortKey::Name);
        let second = tab.take_sort_request().expect("by name");
        assert!(!tab.apply_sort(first.run()));
        assert!(tab.apply_sort(second.run()));
        assert_eq!(tab.visible()[0].name, "f0");

        // A reload drops a sort in progress; so does a move elsewhere.
        tab.set_sort(SortKey::Size);
        let late = tab.take_sort_request().expect("a worker sorts");
        let reload = tab.reload();
        assert!(!tab.apply_sort(late.run()));
        // The listing comes in the order asked for: no worker needed.
        assert_eq!(reload.sort, tab.sort());
        assert!(tab.apply_sorted(reload.generation, vec![file("b", 2), file("a", 1)]));
        assert_eq!(tab.take_sort_request(), None);
    }

    #[test]
    fn a_short_listing_is_sorted_at_once_and_a_listing_in_an_old_order_waits_for_a_worker() {
        let mut tab = long_tab(INLINE_SORT_ROWS);
        tab.set_sort(SortKey::Size);
        tab.set_sort(SortKey::Size);
        assert_eq!(tab.take_sort_request(), None);
        let first = format!("f{}", INLINE_SORT_ROWS - 1);
        assert_eq!(tab.visible()[0].name.to_str(), Some(first.as_str()));

        // A long listing asked for in the order before a change of it shows as it came, then a
        // worker sorts it.
        let request = tab.reload();
        tab.set_sort(SortKey::Name);
        let came: Vec<Entry> = (0..=INLINE_SORT_ROWS)
            .rev()
            .map(|i| file(&format!("f{i}"), 0))
            .collect();
        assert!(tab.apply_sorted(request.generation, came));
        let last = format!("f{INLINE_SORT_ROWS}");
        assert_eq!(tab.visible()[0].name.to_str(), Some(last.as_str()));
        let sort = tab.take_sort_request().expect("a worker sorts");
        assert!(tab.apply_sort(sort.run()));
        assert_eq!(tab.visible()[0].name, "f0");
    }

    #[test]
    fn hidden_toggle_refilters() {
        let mut tab = ready_tab("a", vec![file("a", 1), hidden(file("ab", 1)), file("b", 1)]);
        assert_eq!(names(tab.visible()), ["a", "b"]);
        assert_eq!(tab.all().len(), 3);

        tab.set_show_hidden(true);
        assert!(tab.filter().show_hidden);
        assert_eq!(names(tab.visible()), ["a", "ab", "b"]);
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(1, rows);
            selection.toggle(2, rows);
        }
        assert_eq!(selected(&tab), ["ab", "b"]);

        // Hiding drops the hidden item from the selection and keeps the rest.
        tab.set_show_hidden(false);
        assert_eq!(names(tab.visible()), ["a", "b"]);
        assert_eq!(selected(&tab), ["b"]);
        assert!(!tab.selection().is_selected(OsStr::new("ab")));

        // A hidden item that another app adds stays out of sight.
        let generation = tab.generation();
        assert!(tab.apply_changes(generation, vec![Change::Upsert(hidden(file("ac", 1)))]));
        assert_eq!(names(tab.visible()), ["a", "b"]);
        assert_eq!(tab.all().len(), 4);
    }

    #[test]
    fn the_status_parts_follow_the_selection_the_filter_and_the_room() {
        let mut entries = vec![
            dir("문서"),
            dir("사진"),
            file("설계안.pdf", 1_000_000),
            file("메모.txt", 477_427),
        ];
        entries.extend((0..5).map(|i| file(&format!("z{i}"), 1)));
        let mut tab = ready_tab("a", entries);
        let generation = tab.generation();
        assert_eq!(tab.status_parts(None), ["항목 9개"]);
        // The sidebar's drive stands in for the room until the tab has read its own.
        assert_eq!(
            tab.status_parts(Some(5 * 1024 * 1024 * 1024)),
            ["항목 9개", "남은 공간 5 GB"]
        );
        assert!(tab.apply_space(generation, 212 * 1024 * 1024 * 1024));
        assert_eq!(tab.status_parts(None), ["항목 9개", "남은 공간 212 GB"]);
        // The tab's own reading wins over the drive's.
        assert_eq!(
            tab.status_parts(Some(5 * 1024 * 1024 * 1024)),
            ["항목 9개", "남은 공간 212 GB"]
        );

        let find = |tab: &Tab, name: &str| {
            tab.visible()
                .iter()
                .position(|entry| entry.name == name)
                .expect("the row is listed")
        };
        let (pdf, txt, docs) = (
            find(&tab, "설계안.pdf"),
            find(&tab, "메모.txt"),
            find(&tab, "문서"),
        );
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(pdf, rows);
            selection.toggle(txt, rows);
        }
        assert_eq!(
            tab.status_parts(None),
            ["2개 선택", "크기 1.4 MB", "항목 9개", "남은 공간 212 GB"]
        );

        // A folder adds to the count but not to the size, and is told apart.
        {
            let (selection, rows) = tab.selection_mut();
            selection.toggle(docs, rows);
        }
        assert_eq!(
            tab.status_parts(None),
            [
                "3개 선택",
                "크기 1.4 MB",
                "+폴더 1개",
                "항목 9개",
                "남은 공간 212 GB"
            ]
        );
        // Folders alone have no size to show.
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(docs, rows);
        }
        assert_eq!(
            tab.status_parts(None),
            ["1개 선택", "폴더 1개", "항목 9개", "남은 공간 212 GB"]
        );
    }

    #[test]
    fn a_name_filter_keeps_the_rows_that_match_and_says_so() {
        let mut tab = ready_tab(
            "a",
            vec![
                dir("docs"),
                file("Alpha.txt", 1),
                file("beta.TXT", 2),
                file("gamma.md", 3),
                hidden(file(".notes.txt", 4)),
            ],
        );
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(1, rows);
            selection.toggle(3, rows);
        }
        // Any part of the name, in any case; hidden items stay hidden.
        tab.set_name_filter("TxT", PatternSyntax::Loose);
        assert_eq!(tab.name_filter(), "TxT");
        assert_eq!(names(tab.visible()), ["Alpha.txt", "beta.TXT"]);
        assert_eq!(names(tab.all()).len(), 5);
        // The selection keeps the rows that still show.
        assert_eq!(selected(&tab), ["Alpha.txt"]);
        let generation = tab.generation();
        assert!(tab.apply_space(generation, 212 * 1024 * 1024 * 1024));
        assert_eq!(
            tab.status_parts(None),
            [
                "1개 선택",
                "크기 1 바이트",
                "항목 2개",
                "거르기: TxT · 2/4",
                "남은 공간 212 GB"
            ]
        );
        // A row that comes is filtered too.
        assert!(tab.apply_changes(
            generation,
            vec![
                Change::Upsert(file("delta.txt", 1)),
                Change::Upsert(file("epsilon", 1))
            ]
        ));
        assert_eq!(names(tab.visible()), ["Alpha.txt", "beta.TXT", "delta.txt"]);
        // A reload keeps it; nothing matches: no rows, and the count says why.
        tab.reload();
        tab.set_name_filter("zzz", PatternSyntax::Loose);
        assert_eq!(names(tab.visible()), NONE);
        let parts = tab.status_parts(None);
        assert!(parts.contains(&"항목 0개".to_owned()), "{parts:?}");
        assert!(parts.contains(&"거르기: zzz · 0/6".to_owned()), "{parts:?}");
        // Cleared, every row shows again, and the line is as before.
        tab.set_name_filter("", PatternSyntax::Loose);
        assert_eq!(tab.visible().len(), 6);
        let parts = tab.status_parts(None);
        assert!(parts.contains(&"항목 6개".to_owned()), "{parts:?}");
        assert!(
            !parts.iter().any(|part| part.starts_with("거르기")),
            "{parts:?}"
        );
        // It filters this folder only: another folder starts without it.
        tab.set_name_filter("txt", PatternSyntax::Loose);
        tab.navigate(folder("b"));
        assert_eq!(tab.name_filter(), "");
    }

    #[test]
    fn the_filter_takes_wildcards_a_text_and_regular_expressions() {
        let mut tab = ready_tab(
            "a",
            vec![
                file("a.txt", 1),
                file("b.TXT.bak", 1),
                file("note 12", 1),
                file("note x", 1),
            ],
        );
        let mut show = |text: &str, syntax| {
            tab.set_name_filter(text, syntax);
            assert_eq!(tab.filter_problem(), None);
            names(tab.visible())
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(show("*.txt", PatternSyntax::Loose), ["a.txt"]);
        assert_eq!(show(".txt", PatternSyntax::Loose), ["a.txt", "b.TXT.bak"]);
        // The same text in another way filters again.
        assert_eq!(show(".txt", PatternSyntax::Regex), ["a.txt", "b.TXT.bak"]);
        assert_eq!(show("*.txt", PatternSyntax::Text), Vec::<String>::new());
        assert_eq!(show(r"\d+$", PatternSyntax::Regex), ["note 12"]);
    }

    #[test]
    fn a_filter_that_is_no_expression_hides_no_row_and_says_why() {
        let mut tab = ready_tab("a", vec![file("a.txt", 1), file("b.md", 1)]);
        tab.set_name_filter("txt", PatternSyntax::Regex);
        assert_eq!(names(tab.visible()), ["a.txt"]);
        // Half typed: every row shows, the text stays, and the line says why.
        tab.set_name_filter("txt(", PatternSyntax::Regex);
        assert_eq!(names(tab.visible()), ["a.txt", "b.md"]);
        assert_eq!(tab.name_filter(), "txt(");
        assert_eq!(tab.filter_problem(), Some(PatternError::Invalid));
        let parts = tab.status_parts(None);
        assert!(
            parts.contains(&"거르기: txt( · 올바른 정규식이 아닙니다".to_owned()),
            "{parts:?}"
        );
        // Written to its end, or gone, it is no problem any more.
        tab.set_name_filter("txt()", PatternSyntax::Regex);
        assert_eq!(tab.filter_problem(), None);
        assert_eq!(names(tab.visible()), ["a.txt"]);
        tab.set_name_filter("(", PatternSyntax::Regex);
        tab.navigate(folder("b"));
        assert_eq!((tab.name_filter(), tab.filter_problem()), ("", None));
    }

    /// 한글 composed (NFC) and decomposed (NFD).
    const NFC: &str = "한글";
    const NFD: &str = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";

    #[test]
    fn a_name_searched_for_ignores_case_everywhere_and_the_unicode_form_on_macos() {
        let key = |text: &str, os| search_key(OsStr::new(text), os);
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            assert_eq!(key("Notes.TXT", os), key("notes.txt", os), "{os:?}");
        }
        assert_eq!(key(NFD, Os::MacOs), key(NFC, Os::MacOs));
        assert_eq!(key(&format!("{NFD} 문서"), Os::MacOs), "한글 문서");
        for os in [Os::Windows, Os::Other] {
            assert_ne!(key(NFD, os), key(NFC, os), "{os:?}");
        }
    }

    /// On macOS the composed name an input method types finds a decomposed one, by its start
    /// and in the name filter; elsewhere the two forms stay apart, as their names do.
    #[cfg(target_os = "macos")]
    #[test]
    fn typing_and_the_filter_find_a_decomposed_name_on_macos() {
        let at = |ms| Instant::now() + Duration::from_millis(ms);
        let decomposed = format!("{NFD}.txt");
        let mut tab = ready_tab("a", vec![file("a.txt", 1), file(&decomposed, 1)]);
        assert_eq!(tab.type_to_select(NFC, at(0)), Some(1));
        tab.set_name_filter(NFC, PatternSyntax::Loose);
        assert_eq!(names(tab.visible()), [decomposed.as_str()]);
    }

    #[test]
    fn type_to_select_jumps_by_prefix() {
        let mut tab = ready_tab(
            "a",
            vec![
                file("alpha", 1),
                file("beta", 1),
                file("Bravo", 1),
                file("charlie", 1),
            ],
        );
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);

        assert_eq!(tab.type_to_select("b", at(0)), Some(1));
        assert_eq!(selected(&tab), ["beta"]);
        // Typing on within a second adds to the prefix, ignoring case.
        assert_eq!(tab.type_to_select("R", at(500)), Some(2));
        assert_eq!(selected(&tab), ["Bravo"]);
        assert_eq!(tab.selection().cursor(), Some(2));
        // After a pause the prefix starts again.
        assert_eq!(tab.type_to_select("c", at(2_000)), Some(3));
        // No match leaves the cursor where it is.
        assert_eq!(tab.type_to_select("x", at(2_200)), None);
        assert_eq!(tab.selection().cursor(), Some(3));
        // A space alone does not start a prefix.
        assert_eq!(tab.type_to_select(" ", at(5_000)), None);
        assert_eq!(tab.type_to_select("a", at(5_100)), Some(0));
    }

    #[test]
    fn open_target_follows_the_kind() {
        let link = Entry::new("link", EntryKind::Symlink);
        let tab = ready_tab("a", vec![dir("sub"), file("f.txt", 1), link]);
        let at = |name: &str| folder("a").join(name).expect("a plain name");
        assert_eq!(tab.open_target(0), Some(OpenAction::Navigate(at("sub"))));
        assert_eq!(tab.open_target(1), Some(OpenAction::OpenFile(at("f.txt"))));
        assert_eq!(tab.open_target(2), Some(OpenAction::Follow(at("link"))));
        assert_eq!(tab.open_target(3), None);
    }

    #[test]
    fn back_forward_and_up() {
        let child = folder("a").join("child").expect("a plain name");
        let (mut tab, _) = Tab::new(
            child.clone(),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        assert_eq!(tab.go_back(), None);

        let up = tab.go_up().expect("the folder has a parent");
        assert_eq!(up.path, folder("a"));
        assert_eq!(tab.location(), &folder("a"));
        assert_eq!(tab.status(), LoadStatus::Loading);

        let back = tab.go_back().expect("the child is behind");
        assert_eq!(back.path, child);
        assert!(back.generation > up.generation);
        assert!(tab.history().can_forward());
        let forward = tab.go_forward().expect("the parent is ahead");
        assert_eq!(forward.path, folder("a"));
        assert!(!tab.history().can_forward());

        let root = VPath::local(std::env::temp_dir().ancestors().last().expect("a root"))
            .expect("a local path");
        tab.navigate(root);
        assert_eq!(tab.go_up(), None);
    }

    #[test]
    fn events_reach_the_tab_that_asked() {
        let (mut pane, first) = Pane::new(folder("a"), VisibilityFilter::default());
        let second = pane.add_tab(folder("b"));
        assert_eq!(pane.tabs().len(), 2);
        assert_eq!(pane.active(), 1);
        assert_eq!(pane.active_tab().location(), &folder("b"));

        // The first tab's listing goes to the first tab, even though the second one shows.
        let handled = pane.handle(LoadEvent::Listed {
            generation: first.generation,
            entries: vec![file("in-a", 1)],
        });
        assert_eq!(handled, Handled::Applied { tab: 0 });
        assert_eq!(names(pane.tabs()[0].visible()), ["in-a"]);
        assert_eq!(names(pane.tabs()[1].visible()), NONE);

        // A rescan reloads the tab; the old generation is stale from then on.
        let Handled::Reload { tab: 1, request } = pane.handle(LoadEvent::Rescan {
            generation: second.generation,
        }) else {
            panic!("a rescan reloads the tab");
        };
        assert_eq!(request.path, folder("b"));
        assert_eq!(
            pane.handle(LoadEvent::Failed {
                generation: second.generation,
                kind: ErrorKind::NotFound,
            }),
            Handled::Stale
        );
        assert_eq!(
            pane.handle(LoadEvent::Vanished {
                generation: request.generation,
            }),
            Handled::Vanished {
                tab: 1,
                generation: request.generation,
                path: folder("b"),
            }
        );
        assert!(pane.tab_by_generation_mut(request.generation).is_some());
        assert!(pane.tab_by_generation_mut(second.generation).is_none());

        // Tabs open, switch and close; the last one stays.
        assert!(pane.select_tab(0));
        assert!(!pane.select_tab(2));
        assert_eq!(pane.active(), 0);
        let closed = pane.close_tab(0).expect("two tabs are open");
        assert_eq!(closed.location(), &folder("a"));
        assert_eq!(pane.active(), 0);
        assert_eq!(pane.active_tab().location(), &folder("b"));
        assert!(pane.close_tab(0).is_none());
        assert!(pane.close_tab(5).is_none());

        // A new tab keeps the order and the filter of the tab it was opened from.
        pane.active_tab_mut().set_sort(SortKey::Size);
        pane.active_tab_mut().set_show_hidden(true);
        let third = pane.add_tab(folder("c"));
        assert_eq!(third.sort, pane.tabs()[0].sort());
        assert!(pane.active_tab().filter().show_hidden);
    }
}
