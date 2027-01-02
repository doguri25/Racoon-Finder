//! A tab that lists what is below its folder, however deep, in place of the folder's own items
//! (PRD section FIND): everything there (the flat view, FIND-06), or what a search finds.
//!
//! The rows are found by a walk on a worker thread ([`Loader::request`] of a request with a
//! [`DeepRequest`]), which keeps them in the tab's order and hands over the whole list each time
//! it has found more ([`LoadEvent::Found`]), so the UI thread sorts nothing. A row's name is its
//! path from the tab's folder (`보고서/3월/a.txt`) and its label the item's own name, so rows of
//! one name in different folders stay apart in the selection and in what is done to them. Their
//! addresses are made in one place, [`Tab::path_of`].
//!
//! In a flat view by folder ([`Flat::ByFolder`]) the rows are in the order of their folders
//! ([`SortSpec::by_folder`]), and each folder's own row is the head of those in it
//! ([`under_heads`]).
//!
//! No watch follows such a list: what a job of the app changes is looked at again
//! ([`Tab::recheck`]), one look after another, and F5 walks again. A search for a label or for tags
//! follows these besides, by which its rows are found ([`Tab::follow_sought`]).
//!
//! [`Loader::request`]: crate::loader::Loader::request
//! [`LoadEvent::Found`]: crate::loader::LoadEvent::Found

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rf_core::{Entry, EntryKind, VPath};
use rf_search::{Kinds, Query, Scope, Walked, item_path};
use rf_vfs::{Change, SortSpec, VisibilityFilter, folder_of_row};
use serde::{Deserialize, Serialize};

use super::{INLINE_SORT_ROWS, LoadStatus, Row, Tab, put_in_order};
use crate::collections;
use crate::gathered::{is_gathered, wears_at};
use crate::loader::{LoadRequest, Snapshot};
use crate::search::{Search, Sought};
use crate::state::Column;
use crate::stickers::sought::Most;
use crate::stickers::{Stickers, Wears};

/// For how much the rows of a search for a label or for tags are looked at again one by one when that is
/// another. To tell it takes the thread of the window some milliseconds at most; for more the search is run
/// again, which takes no longer then.
const MOST_AGAIN: Most = Most {
    items: 10_000,
    others: 1_000,
};

/// Which rows a flat view has, kept with the settings: `flat_view = "files"`, `"all"` or
/// `"by-folder"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Flat {
    /// The files alone.
    #[default]
    Files,
    /// The files and the folders.
    All,
    /// The files, those of each folder below its own row.
    ByFolder,
}

/// What a tab lists of what is below its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Every item however deep (the flat view).
    Flat(Flat),
    /// What a search finds (FIND-02).
    Search(Arc<Search>),
}

impl Asked {
    /// What the walk looks for, with the items `visibility` shows.
    fn request(&self, visibility: VisibilityFilter) -> DeepRequest {
        match self {
            Asked::Flat(flat) => DeepRequest {
                query: Query {
                    kinds: match flat {
                        Flat::Files => Kinds::Files,
                        Flat::All | Flat::ByFolder => Kinds::All,
                    },
                    ..Query::default()
                },
                scope: Scope {
                    visibility,
                    ..Scope::default()
                },
                sought: None,
            },
            Asked::Search(search) => DeepRequest {
                query: search.query.clone(),
                scope: search.scope(visibility),
                sought: search.sought.clone(),
            },
        }
    }
}

/// What the worker walks the folders below a tab's folder for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeepRequest {
    pub query: Query,
    pub scope: Scope,
    /// What the items have to wear: the worker walks no folder then, but looks at those that are known to
    /// wear it.
    pub sought: Option<Arc<Sought>>,
}

/// An item below a tab's folder that a job of the app changed, made or took away, by the name
/// its row has or would have ([`Tab::name_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    pub name: OsString,
    /// The name it had, when the job renamed it: the renamed item stays in the list that had it,
    /// whatever the list was asked for.
    pub was: Option<OsString>,
}

/// What a worker looks at again for a list of what is below a folder
/// ([`Loader::recheck`](crate::loader::Loader::recheck)): the items a job touched, and the rows
/// of the list, which tell what is no longer there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recheck {
    /// The tab's request, which the changes found are for.
    pub generation: u64,
    pub folder: VPath,
    pub deep: Arc<DeepRequest>,
    pub items: Vec<Touched>,
    pub rows: Vec<Row>,
    /// The labels and tags as they are when the worker starts, for a search by them.
    pub stickers: Snapshot,
}

/// What follows for the rows of a search for a label or for tags from what these are now
/// ([`Tab::follow_sought`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FollowSought {
    Nothing,
    /// Some items are to be looked at again ([`Tab::next_look`]).
    Look,
    /// So many that it has to be searched again.
    Search,
}

/// Where a tab is, or was: its folder, and what it lists of what is below it when it does not
/// list the folder itself. One place of the visit history (NAV-04).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabPlace {
    pub folder: VPath,
    pub asked: Option<Asked>,
}

impl From<VPath> for TabPlace {
    fn from(folder: VPath) -> TabPlace {
        TabPlace {
            folder,
            asked: None,
        }
    }
}

/// A place is a folder when it lists that folder itself.
impl PartialEq<VPath> for TabPlace {
    fn eq(&self, folder: &VPath) -> bool {
        self.asked.is_none() && self.folder == *folder
    }
}

/// How far the walk of a [`Deep`] list is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walk {
    /// On its way.
    Going,
    /// The user stopped it: the rows are those found by then.
    Stopped,
    /// It has read everything there is, but for what [`Walked`] counts.
    Ended(Walked),
}

/// The list of a tab that shows what is below its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deep {
    asked: Asked,
    walk: Walk,
    /// The rows are those of the walk before this one, which stay until this one ends (F5).
    holds: bool,
    folders: u64,
    found: usize,
    /// What jobs touched since the walk under way began: it may have found an item before the
    /// job changed it and hand it over after, so they are looked at once more at its end.
    touched: Vec<Touched>,
    /// What a worker looks at again now. The next look starts once it has answered, with the
    /// rows as they are then: of two at once, the older could tell last how an item was before.
    looking: Vec<Touched>,
    /// What jobs touched since, for the next look.
    waiting: Vec<Touched>,
    /// The labels and tags that the rows of a search for some are by, but for what is still looked at.
    by: Option<Snapshot>,
}

impl Deep {
    pub(super) fn new(asked: Asked) -> Deep {
        Deep {
            asked,
            walk: Walk::Going,
            holds: false,
            folders: 0,
            found: 0,
            touched: Vec::new(),
            looking: Vec::new(),
            waiting: Vec::new(),
            by: None,
        }
    }

    pub fn asked(&self) -> &Asked {
        &self.asked
    }

    pub fn walk(&self) -> Walk {
        self.walk
    }

    /// How many folders the walk has read.
    pub fn folders(&self) -> u64 {
        self.folders
    }

    /// How many items the walk has found.
    pub fn found(&self) -> usize {
        self.found
    }

    fn going(&self) -> bool {
        self.walk == Walk::Going
    }

    /// Forgets the looks: another generation's answers do not come here.
    fn drop_looks(&mut self) {
        self.looking.clear();
        self.waiting.clear();
    }
}

/// What the rows of a list are named by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named {
    /// Their names in the list's folder.
    Name,
    /// Their way from there: a list of what is below it.
    Way,
    /// Their whole paths: the list of items of many places ([`collections::row_name`]).
    Path,
}

impl Named {
    /// How the rows of a list of `folder` are named, or of what is below it (`deep`).
    fn of(folder: &VPath, deep: bool) -> Named {
        if is_gathered(folder) {
            Named::Path
        } else if deep {
            Named::Way
        } else {
            Named::Name
        }
    }
}

/// Where the rows of a tab are: what [`Tab::path_of`] makes their addresses of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    location: VPath,
    named: Named,
}

impl Paths {
    /// The rows are items of `folder`.
    pub fn in_folder(folder: VPath) -> Paths {
        Paths {
            location: folder,
            named: Named::Name,
        }
    }

    /// The address of the item `entry`, a row there.
    pub fn of(&self, entry: &Entry) -> Option<VPath> {
        row_path(&self.location, self.named, entry)
    }
}

/// The address of the row `entry` of a list of `folder`, whose rows are `named`.
fn row_path(folder: &VPath, named: Named, entry: &Entry) -> Option<VPath> {
    match named {
        Named::Name => folder.join(&entry.name).ok(),
        Named::Way => item_path(folder, &entry.name),
        Named::Path => collections::row_path(&entry.name),
    }
}

/// How many items `rows` has, in the order `sort`: a folder that heads the rows below it is none.
pub(crate) fn found_in(rows: &[Row], sort: SortSpec) -> usize {
    if sort.by_folder {
        rows.iter().filter(|row| row.kind != EntryKind::Dir).count()
    } else {
        rows.len()
    }
}

/// The rows of `all`, in an order by folder, that `shows` finds by their places in it and their entries,
/// those of each folder below its own row, and how many such heads there are. A folder with nothing to
/// show has none; one whose own row is not in the list (it came with a job since, or the list is at its
/// most) gets one that tells its name alone.
pub(super) fn under_heads(
    all: &[Row],
    mut shows: impl FnMut(usize, &Entry) -> bool,
) -> (Vec<Row>, usize) {
    let mut rows: Vec<Row> = Vec::with_capacity(all.len());
    let mut heads = 0;
    // The last folder's row, and the folder the rows are in now.
    let mut own: Option<&Row> = None;
    let mut folder = OsStr::new("");
    for (at, row) in all.iter().enumerate() {
        if row.kind == EntryKind::Dir {
            own = Some(row);
            continue;
        }
        if !shows(at, row) {
            continue;
        }
        let its = folder_of_row(row);
        if its != folder {
            folder = its;
            if !folder.is_empty() {
                let own = own.filter(|own| own.name == folder);
                rows.push(own.map_or_else(|| Row::new(head_of(folder)), Row::clone));
                heads += 1;
            }
        }
        rows.push(Row::clone(row));
    }
    (rows, heads)
}

/// A row for `folder`, of which nothing but its name is known.
fn head_of(folder: &OsStr) -> Entry {
    let mut head = Entry::new(folder, EntryKind::Dir);
    head.label = Path::new(folder).file_name().map(OsStr::to_owned);
    head
}

impl Tab {
    /// What the tab lists of what is below its folder; `None` for the folder itself.
    pub fn deep(&self) -> Option<&Deep> {
        self.deep.as_ref()
    }

    /// Whether the tab lists what is below its folder folder by folder, each folder's row over those
    /// of its files.
    pub fn by_folder(&self) -> bool {
        self.deep
            .as_ref()
            .is_some_and(|deep| deep.asked == Asked::Flat(Flat::ByFolder))
    }

    /// Whether the tab lists a collection ([`crate::collections`]).
    pub fn is_collection(&self) -> bool {
        collections::collection_at(&self.location).is_some()
    }

    /// The label or the tag that all items of the tab's list wear, when it is the list of one
    /// ([`crate::gathered`]).
    pub fn lists_wearers(&self) -> Option<Wears> {
        wears_at(&self.location)
    }

    /// Whether the tab lists items that the user gathered from many places: a collection, or all that wears a
    /// label or a tag.
    pub fn is_gathered(&self) -> bool {
        is_gathered(&self.location)
    }

    /// Whether the tab's rows are items of many folders, each at its own address: a list of what is
    /// below its folder, or one of items that were gathered.
    pub fn gathers(&self) -> bool {
        self.deep.is_some() || self.is_gathered()
    }

    /// The folder of a disk that the names of the rows lead on from: the one the tab shows, or the
    /// empty path for items that were gathered, whose rows are named by their whole paths. `None` for a place
    /// that is on no disk.
    pub fn disk_folder(&self) -> Option<&Path> {
        if self.is_gathered() {
            Some(Path::new(""))
        } else {
            self.location.as_local()
        }
    }

    /// Where the tab is, as the history keeps it.
    pub fn place(&self) -> TabPlace {
        TabPlace {
            folder: self.location.clone(),
            asked: self.deep.as_ref().map(|deep| deep.asked.clone()),
        }
    }

    /// Whether the tab's rows are the items of `folder`, whole: its listing is in, and it lists
    /// the folder itself, not what is below it.
    pub fn lists(&self, folder: &VPath) -> bool {
        self.status == LoadStatus::Ready && self.deep.is_none() && self.location == *folder
    }

    /// Whether a walk of folders is on its way for the tab.
    pub fn walking(&self) -> bool {
        self.deep.as_ref().is_some_and(Deep::going)
    }

    /// Which hidden items the tab's rows show: those the window shows, those a search asks
    /// for, and all that were gathered, which are only what the user put there or labeled.
    pub(super) fn shown_filter(&self) -> VisibilityFilter {
        if self.is_gathered() {
            return VisibilityFilter {
                show_hidden: true,
                show_system: true,
            };
        }
        match self.deep.as_ref().map(Deep::asked) {
            Some(Asked::Search(search)) => search.visibility(self.filter),
            _ => self.filter,
        }
    }

    /// Lists what `asked` finds below the tab's folder. The folder is behind the list in the
    /// history; a list that shows already is replaced, and is no place of its own. The filter
    /// box's text stays for the flat view, whose rows are the folder's too, and so does the filter by what
    /// the rows wear; a search has its own.
    pub fn show_deep(&mut self, asked: Asked) -> LoadRequest {
        if self.deep.is_none() {
            self.history.visit(self.place());
        }
        // What the user chose for a list that shows stays, but for the column of the folders, which
        // comes back where it was.
        let by_folder = asked == Asked::Flat(Flat::ByFolder);
        let settled = self.deep.is_some() && !self.view_unsettled();
        if self.deep.is_some() && by_folder != self.by_folder() {
            let view = self.view.clone();
            self.view = if by_folder {
                let columns = &view.columns;
                let at = columns
                    .iter()
                    .position(|shown| shown.column == Column::Path);
                self.path_column = at.map(|at| (at, columns[at]));
                view.by_folder()
            } else if let Some((at, column)) = self.path_column.take() {
                view.with_column(at, column)
            } else {
                view.below()
            };
        }
        let keeps_filter = matches!(asked, Asked::Flat(_));
        let filter = (
            std::mem::take(&mut self.name_filter),
            self.name_pattern.take(),
            self.filter_problem.take(),
        );
        let worn_filter = std::mem::take(&mut self.worn_filter);
        let request = self.load(TabPlace {
            folder: self.location.clone(),
            asked: Some(asked),
        });
        if settled {
            self.view_for = Some((self.location.clone(), self.list_kind()));
        }
        if keeps_filter {
            (self.name_filter, self.name_pattern, self.filter_problem) = filter;
            self.worn_filter = worn_filter;
        }
        request
    }

    /// Goes from a list of what is below the folder to the folder itself: a step back when that
    /// is what is behind it, so that Forward lists it again. `None` when the tab lists its
    /// folder.
    pub fn leave_deep(&mut self) -> Option<LoadRequest> {
        self.deep.as_ref()?;
        let behind = self.history.list(crate::history::Way::Back).next();
        if behind.is_some_and(|place| *place == self.location) {
            return self.go_back();
        }
        self.history.visit(self.place());
        Some(self.load(self.location.clone().into()))
    }

    /// Stops the walk on its way; the rows found stay. The tab takes a generation of its own,
    /// so nothing the walk still reports reaches it, and its ticket goes. `false`, and no
    /// change, when none is on its way.
    pub fn stop_walk(&mut self) -> bool {
        let Some(deep) = self.deep.as_mut().filter(|deep| deep.going()) else {
            return false;
        };
        deep.walk = Walk::Stopped;
        deep.holds = false;
        // What they were for is looked at anew under the new generation (`recheck_left`).
        deep.drop_looks();
        deep.found = found_in(&self.all, self.shown_sort);
        self.generation = super::next_generation();
        self.pending.clear();
        self.status = LoadStatus::Ready;
        true
    }

    /// The address of the item `entry`, a row of the tab.
    pub fn path_of(&self, entry: &Entry) -> Option<VPath> {
        row_path(&self.location, self.named(), entry)
    }

    /// Where the rows of the tab are, for a thread that makes the addresses of many.
    pub fn paths(&self) -> Paths {
        Paths {
            location: self.location.clone(),
            named: self.named(),
        }
    }

    fn named(&self) -> Named {
        Named::of(&self.location, self.deep.is_some())
    }

    /// The name a row of the tab has for the item at `path`: `None` for one the tab's list does
    /// not reach (whether it has such a row is another matter; a list of items of many places can have any
    /// item of a disk).
    pub fn name_of(&self, path: &VPath) -> Option<OsString> {
        if self.is_gathered() {
            return path.as_local().map(|_| collections::row_name(path));
        }
        let mut names = vec![path.file_name()?.to_owned()];
        let mut folder = path.parent()?;
        while folder != self.location {
            self.deep.as_ref()?;
            names.push(folder.file_name()?.to_owned());
            folder = folder.parent()?;
        }
        Some(names.iter().rev().collect::<PathBuf>().into_os_string())
    }

    /// What the request of a new walk asks for, once the tab's list is ready for it: the rows
    /// of a walk that ended stay until the new one has (F5 in a list that is whole), and others
    /// go, since the new walk brings them again.
    pub(super) fn deep_request(&mut self) -> Option<Arc<DeepRequest>> {
        let deep = self.deep.as_mut()?;
        let holds = matches!(deep.walk, Walk::Ended(_)) && !self.all.is_empty();
        deep.walk = Walk::Going;
        deep.holds = holds;
        deep.folders = 0;
        deep.found = 0;
        deep.touched.clear();
        deep.drop_looks();
        deep.by = None;
        let request = Arc::new(deep.asked.request(self.filter));
        if !holds {
            self.all.clear();
            self.shown_sort = self.order();
            self.refresh_visible();
        }
        Some(request)
    }

    /// Takes the list `entries` a walk of request `generation` has found so far, in the order
    /// `sort`; the last one with what the walk did (`done`). The changes since the walk began go
    /// on top of each. The rows of a walk before it stay until then. `false`, and no change, for
    /// another request.
    pub fn apply_found(
        &mut self,
        generation: u64,
        sort: SortSpec,
        entries: Vec<Row>,
        done: Option<Walked>,
    ) -> bool {
        let walks = generation == self.generation;
        let Some(deep) = self.deep.as_mut().filter(|deep| walks && deep.going()) else {
            return false;
        };
        deep.found = found_in(&entries, sort);
        match done {
            Some(walked) => {
                deep.folders = walked.folders;
                deep.walk = Walk::Ended(walked);
                deep.holds = false;
            }
            None if deep.holds => return true,
            None => {}
        }
        self.all = entries;
        self.shown_sort = sort;
        self.ordered = self.requested_known;
        self.sized = self.requested_sized;
        self.place_by(self.requested_placed.clone());
        let since = if done.is_some() {
            std::mem::take(&mut self.pending)
        } else {
            self.pending.clone()
        };
        self.merge(since);
        // The order was changed since the worker began.
        let is_other = sort != self.order();
        if is_other && self.all.len() <= INLINE_SORT_ROWS && !self.waits_for_worn() {
            self.note_order();
            put_in_order(&mut self.all, self.shown_sort, &self.aside);
        }
        self.place_arrived();
        self.status = LoadStatus::Ready;
        self.was_listed = true;
        self.refresh_visible();
        // The cursor nobody moved stays on the first row, whatever comes before it.
        let untouched = self.selection.user_cursor().is_none() && self.selection.is_empty();
        if untouched && self.pending_select.is_empty() {
            self.looks_new();
            self.selection.place_cursor(0, &self.visible);
        }
        true
    }

    /// Takes how far the walk of request `generation` is. `false`, and no change, for another.
    pub fn apply_searching(&mut self, generation: u64, folders: u64, found: usize) -> bool {
        let walks = generation == self.generation;
        let Some(deep) = self.deep.as_mut().filter(|deep| walks && deep.going()) else {
            return false;
        };
        deep.folders = folders;
        deep.found = found;
        true
    }

    /// The walk of request `generation` failed: the folder itself could not be read, or not to
    /// its end. What it found by then stays, as a list with a folder unread; with nothing found
    /// the tab shows the error (`false`, and the caller does that).
    pub(super) fn walk_failed(&mut self, generation: u64) -> bool {
        let walks = generation == self.generation;
        let any = !self.all.is_empty();
        let Some(deep) = self.deep.as_mut().filter(|deep| walks && deep.going()) else {
            return false;
        };
        deep.walk = Walk::Ended(Walked {
            folders: deep.folders,
            unread_folders: 1,
            ..Walked::default()
        });
        if deep.holds || !any {
            deep.holds = false;
            return false;
        }
        self.pending.clear();
        true
    }

    /// Takes changes that come while a walk is on its way: they change the rows there are, and
    /// go on top of every list the walk still brings.
    pub(super) fn change_while_walking(&mut self, changes: Vec<Change>) {
        self.pending.extend(changes.iter().cloned());
        self.merge(changes);
        self.refresh_visible();
    }

    /// What a worker is to look at again now that a job touched the items at `paths`, each with
    /// the address it had when it was renamed; `None` when none of them is below the folder, the
    /// tab lists its folder itself, or a look is under way, after which they have theirs
    /// ([`Tab::looked`]).
    pub fn recheck(&mut self, paths: &[(VPath, Option<VPath>)]) -> Option<Recheck> {
        self.note_touched(paths);
        self.next_look()
    }

    /// Keeps the items at `paths`, which a job touched, for the next look: nothing is looked at
    /// while the window rests ([`Tab::look_anew`]).
    pub fn note_touched(&mut self, paths: &[(VPath, Option<VPath>)]) {
        if self.deep.is_none() {
            return;
        }
        let items: Vec<Touched> = paths
            .iter()
            .filter_map(|(path, was)| {
                Some(Touched {
                    name: self.name_of(path)?,
                    was: was.as_ref().and_then(|was| self.name_of(was)),
                })
            })
            .collect();
        let Some(deep) = self.deep.as_mut() else {
            return;
        };
        if deep.going() {
            deep.touched.extend(items.iter().cloned());
        }
        deep.waiting.extend(items);
    }

    /// [`Tab::recheck`] of what jobs touched while the walk was on its way, once it has ended or
    /// was stopped.
    pub fn recheck_left(&mut self) -> Option<Recheck> {
        let deep = self.deep.as_mut().filter(|deep| !deep.going())?;
        deep.waiting.append(&mut deep.touched);
        self.next_look()
    }

    /// The look under way has answered: the next one, when jobs have touched more since.
    pub fn looked(&mut self) -> Option<Recheck> {
        self.deep.as_mut()?.looking.clear();
        self.next_look()
    }

    /// The window shows again after a rest, which stopped the look under way: what that one was
    /// for, and what jobs touched meanwhile, is looked at now.
    pub fn look_anew(&mut self) -> Option<Recheck> {
        let deep = self.deep.as_mut()?;
        let mut items = std::mem::take(&mut deep.looking);
        items.append(&mut deep.waiting);
        deep.waiting = items;
        self.next_look()
    }

    /// Brings a search for a label or for tags up to what `stickers` say: what wears something else since the
    /// last time, or was renamed, is kept for the next look. A walk that was asked for just now is by them.
    pub(crate) fn follow_sought(&mut self, stickers: &Arc<Stickers>) -> FollowSought {
        let Some(deep) = &mut self.deep else {
            return FollowSought::Nothing;
        };
        let Asked::Search(search) = &deep.asked else {
            return FollowSought::Nothing;
        };
        let Some(sought) = &search.sought else {
            return FollowSought::Nothing;
        };
        let now = Snapshot(Arc::clone(stickers));
        if deep.by.as_ref() == Some(&now) {
            return FollowSought::Nothing;
        }
        let Some(before) = deep.by.replace(now) else {
            return FollowSought::Nothing;
        };
        match stickers.sought_since(&before.0, &self.location, sought, MOST_AGAIN) {
            None => FollowSought::Search,
            Some(since) if since.is_empty() => FollowSought::Nothing,
            Some(since) => {
                self.note_touched(&since);
                FollowSought::Look
            }
        }
    }

    /// The next look at what was touched, unless one is under way or nothing was.
    pub(crate) fn next_look(&mut self) -> Option<Recheck> {
        let deep = self.deep.as_mut()?;
        if !deep.looking.is_empty() || deep.waiting.is_empty() {
            return None;
        }
        deep.looking = std::mem::take(&mut deep.waiting);
        Some(Recheck {
            generation: self.generation,
            folder: self.location.clone(),
            deep: Arc::new(deep.asked.request(self.filter)),
            items: deep.looking.clone(),
            rows: self.all.clone(),
            stickers: Snapshot::default(),
        })
    }

    /// The order the walk on its way is to bring the rows in from now on, when the view has
    /// another one than it was asked for.
    pub fn take_walk_sort(&mut self) -> Option<SortSpec> {
        let sort = self.order();
        if !self.walking() || self.requested_sort == sort {
            return None;
        }
        self.requested_sort = sort;
        Some(sort)
    }
}
