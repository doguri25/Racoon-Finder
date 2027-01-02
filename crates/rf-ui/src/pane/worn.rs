//! What the rows of a list wear, which is the labels and tags of [`crate::stickers`], and the filter by it.
//!
//! The list of one folder has the folder's own map, which all share: to give it to a tab costs nothing. A list
//! of many folders (what is below one, a collection, all that wears one label) has a [`Table`] of those that something in them is known
//! of, and so has one of a folder where very many items wear something, which are faster to look up there. It
//! is made here while it is short, and on a worker for very many items ([`Tab::dress`]).
//!
//! A row stays where it is when its label changes, in an order by the labels too: it is not to run away from
//! under the hand that labeled it. It goes to its place when the folder is listed again or another order is
//! chosen. Only one whose label came there with the file goes to its place at once ([`placed`]), and when a
//! disk of the list is seen after the rows were put in order, which is when their labels show for the first
//! time, all are put in order once more.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, VPath};
use rf_vfs::Change;

use super::{INLINE_SORT_ROWS, LoadStatus, Row, Tab};
use crate::collections::Items;
use crate::gathered::{Gathered, Source, gathered_at};
use crate::loader::Snapshot;
use crate::selection::{AT_ONCE, read_ahead};
use crate::stickers::came::Came;
use crate::stickers::{Folder, Label, Sticker, Stickers, Tag, Wears};
use crate::words::{self, FilteredBy};
use placed::Placed;
use table::Table;

pub(super) mod placed;
mod table;

/// The most items of folders in which something changed that are looked through on the thread of the window to
/// tell which rows of a list of all that wears one label go: that takes some milliseconds.
const MOST_COMPARED: usize = 20_000;

/// What the rows of a list wear, by the names of the rows, and what the labels are called. Two are equal
/// when the rows show the same with both.
#[derive(Clone, Default)]
pub struct Worn {
    list: List,
    names: [Option<Arc<str>>; 7],
    /// How many disks were not seen in this run that the rows may be on: what is known from there does not
    /// show.
    unseen: usize,
    /// The places that got theirs with the files that came there.
    came: Came,
}

#[derive(Clone, Default)]
enum List {
    #[default]
    Nothing,
    /// That of the folder whose items the rows are.
    Own(Arc<Folder>),
    /// What the rows of many folders wear, or very many of one.
    Many(Arc<Table>),
}

impl PartialEq for List {
    fn eq(&self, other: &List) -> bool {
        match (self, other) {
            (List::Nothing, List::Nothing) => true,
            (List::Own(one), List::Own(other)) => Arc::ptr_eq(one, other),
            (List::Many(one), List::Many(other)) => Arc::ptr_eq(one, other) || one.is_as(other),
            _ => false,
        }
    }
}

impl PartialEq for Worn {
    fn eq(&self, other: &Worn) -> bool {
        self.list == other.list && self.names == other.names
    }
}

impl Eq for Worn {}

/// What the items wear is not for the log.
impl fmt::Debug for Worn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = match &self.list {
            List::Nothing => "nothing",
            List::Own(_) => "own",
            List::Many(_) => "many",
        };
        f.debug_struct("Worn")
            .field("list", &list)
            .finish_non_exhaustive()
    }
}

impl Worn {
    /// What the item of the row `entry` wears; `None` for nothing.
    pub fn of(&self, entry: &Entry) -> Option<&Sticker> {
        match &self.list {
            List::Nothing => None,
            List::Own(folder) => folder.get(&entry.name).map(|item| &item.sticker),
            List::Many(table) => table.get(&entry.name),
        }
    }

    /// What each of `rows` wears, in their order: for very many that is much faster than one by one.
    fn each(&self, rows: &[Row]) -> Vec<Option<&Sticker>> {
        match &self.list {
            List::Nothing => vec![None; rows.len()],
            List::Own(_) => {
                let each = rows.chunks(AT_ONCE).flat_map(|rows| {
                    read_ahead(rows);
                    rows.iter().map(|row| self.of(row))
                });
                each.collect()
            }
            List::Many(table) => table.each(rows),
        }
    }

    /// Whether nothing is known of any row.
    pub fn is_empty(&self) -> bool {
        match &self.list {
            List::Nothing => true,
            List::Own(folder) => folder.items().next().is_none(),
            List::Many(table) => table.is_empty(),
        }
    }

    /// The name the user gave `label`; `None` for that of its color.
    pub fn label_name(&self, label: Label) -> Option<&str> {
        self.names[label as usize].as_deref()
    }

    /// What `say` makes of `what` with the name that it has here.
    pub(crate) fn say<R>(&self, what: &WornBy, say: impl FnOnce(FilteredBy<'_>) -> R) -> R {
        match what {
            WornBy::Any => say(FilteredBy::Any),
            WornBy::One(Wears::Label(label)) => {
                let name = words::label_name(*label, self.label_name(*label));
                say(FilteredBy::Label(&name))
            }
            WornBy::One(Wears::Tag(tag)) => say(FilteredBy::Tag(tag.text())),
        }
    }
}

/// The number of the label of what wears `sticker`, for an order by it.
pub(super) fn label_number(sticker: Option<&Sticker>) -> Option<u8> {
    sticker?.label.map(Label::number)
}

/// Its tags as the column shows them, for an order by them.
pub(super) fn tags_text(sticker: Option<&Sticker>) -> Option<Arc<str>> {
    let sticker = sticker.filter(|sticker| !sticker.tags.is_empty())?;
    Some(sticker.tags_text().into())
}

/// Whose stickers a list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wearers {
    /// Those of the items of the folder.
    In(VPath),
    /// Those of all that is below it.
    Below(VPath),
    /// Those of the items of a collection; `None` for one that is no more.
    Of(Option<Arc<Items>>),
    /// Those of all that wears this.
    Wearing(Wears),
}

impl Wearers {
    /// Those of a list of `place`, or of what is below it (`deep`); `kept` are the items of a collection.
    pub(crate) fn new(place: &VPath, deep: bool, kept: Option<&Source>) -> Wearers {
        match gathered_at(place) {
            Some(Gathered::Collection(_)) => Wearers::Of(match kept {
                Some(Source::Items(items)) => Some(Arc::clone(items)),
                _ => None,
            }),
            Some(Gathered::Wears(what)) => Wearers::Wearing(what),
            None if deep => Wearers::Below(place.clone()),
            None => Wearers::In(place.clone()),
        }
    }

    /// What they wear by `stickers`. It takes a while for very many ([`Wearers::are_many`]).
    pub(crate) fn wear(&self, stickers: &Stickers) -> Worn {
        let many = |table: Table| {
            if table.is_empty() {
                List::Nothing
            } else {
                List::Many(Arc::new(table))
            }
        };
        let list = match self {
            Wearers::In(folder) => match stickers.folder(folder) {
                None => List::Nothing,
                Some(own) if has_many(own) => many(Table::of_folder(own)),
                Some(own) => List::Own(Arc::clone(own)),
            },
            Wearers::Below(folder) => many(Table::below(folder, stickers)),
            Wearers::Of(Some(items)) => many(Table::of_items(items, stickers)),
            Wearers::Wearing(what) => many(Table::of_wearers(what, stickers)),
            Wearers::Of(None) => List::Nothing,
        };
        Worn {
            list,
            names: stickers.label_names().clone(),
            unseen: self.unseen(stickers),
            came: stickers.came().clone(),
        }
    }

    /// How many disks that they may be on were not seen yet.
    fn unseen(&self, stickers: &Stickers) -> usize {
        match self {
            Wearers::In(folder) => stickers.unseen(folder),
            Wearers::Below(folder) => stickers.unseen_below(folder),
            Wearers::Of(Some(items)) => {
                stickers.unseen_of(items.list().iter().map(|item| &item.path))
            }
            // Once one is seen, the list is made again.
            Wearers::Of(None) | Wearers::Wearing(_) => 0,
        }
    }

    /// Whether they are so many that a worker makes the table of what they wear.
    fn are_many(&self, stickers: &Stickers) -> bool {
        match self {
            Wearers::In(folder) => stickers.folder(folder).is_some_and(|own| has_many(own)),
            Wearers::Of(None) => false,
            Wearers::Below(folder) => stickers.has_more_below(folder, INLINE_SORT_ROWS),
            Wearers::Of(Some(items)) => {
                items.list().len() > INLINE_SORT_ROWS && !stickers.is_empty()
            }
            Wearers::Wearing(what) => stickers.count(what) > INLINE_SORT_ROWS,
        }
    }
}

/// Whether so many items of `folder` wear something that its rows get a table of their own.
fn has_many(folder: &Folder) -> bool {
    folder.items().nth(INLINE_SORT_ROWS).is_some()
}

/// What a worker is to make for a tab: the table of what its rows wear, which are very many. The [`Dressed`]
/// goes back to the tab (`AppState::dressed`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DressRequest {
    /// The tab that asked ([`Tab::id`]): a newer request of it takes the place of one that waits.
    pub tab: u64,
    /// The generation of the tab's list.
    pub generation: u64,
    wearers: Wearers,
    stickers: Snapshot,
}

/// What the rows of a tab wear, as a [`DressRequest`] asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dressed {
    pub generation: u64,
    /// Which content of the store it was made of ([`Stickers::serial`]).
    pub serial: u64,
    pub worn: Worn,
}

impl DressRequest {
    /// Which content of the store it is asked for ([`Stickers::serial`]).
    pub fn serial(&self) -> u64 {
        self.stickers.0.serial()
    }

    /// Makes the table: call it on a worker thread.
    pub fn run(self) -> Dressed {
        Dressed {
            generation: self.generation,
            serial: self.serial(),
            worn: self.wearers.wear(&self.stickers.0),
        }
    }
}

/// What rows can be chosen by of what they wear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WornBy {
    /// They wear anything.
    Any,
    One(Wears),
}

/// Which rows a tab shows by what they wear: those that wear one of these. Nothing is chosen at first, and
/// every row shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WornFilter {
    /// Whatever wears anything.
    pub any: bool,
    pub labels: Vec<Label>,
    pub tags: Vec<Tag>,
}

impl WornFilter {
    pub fn is_empty(&self) -> bool {
        !self.any && self.labels.is_empty() && self.tags.is_empty()
    }

    /// Whether what wears `sticker` is chosen.
    fn shows(&self, sticker: Option<&Sticker>) -> bool {
        let has_label = |label| self.labels.contains(&label);
        sticker.is_some_and(|sticker| {
            self.any
                || sticker.label.is_some_and(has_label)
                || sticker.tags.iter().any(|tag| self.tags.contains(tag))
        })
    }

    /// Whether `what` is chosen.
    pub fn has(&self, what: &WornBy) -> bool {
        match what {
            WornBy::Any => self.any,
            WornBy::One(Wears::Label(label)) => self.labels.contains(label),
            WornBy::One(Wears::Tag(tag)) => self.tags.contains(tag),
        }
    }

    /// What is chosen: the labels in their order, then the tags by their names.
    pub fn chosen(&self) -> impl Iterator<Item = WornBy> {
        let any = self.any.then_some(WornBy::Any);
        let labels = self.labels.iter().copied().map(Wears::Label);
        let tags = self.tags.iter().cloned().map(Wears::Tag);
        any.into_iter().chain(labels.chain(tags).map(WornBy::One))
    }

    /// Chooses `what`, or drops it when it was chosen. That they wear anything says all that the others say:
    /// it stands alone, and goes when one of them is chosen.
    pub fn toggle(&mut self, what: WornBy) {
        match what {
            WornBy::Any => {
                *self = WornFilter {
                    any: !self.any,
                    ..WornFilter::default()
                };
            }
            WornBy::One(Wears::Label(label)) => {
                self.any = false;
                toggle(&mut self.labels, label);
            }
            WornBy::One(Wears::Tag(tag)) => {
                self.any = false;
                toggle(&mut self.tags, tag);
            }
        }
    }
}

/// Takes `one` out of `list`, or puts it in where its order has it.
fn toggle<T: Ord>(list: &mut Vec<T>, one: T) {
    match list.binary_search(&one) {
        Ok(at) => {
            list.remove(at);
        }
        Err(at) => list.insert(at, one),
    }
}

impl Tab {
    /// What the rows wear.
    pub fn worn(&self) -> &Worn {
        &self.aside.worn
    }

    /// Whether the rows wear what `stickers` say, or a worker makes that.
    pub(crate) fn is_dressed(&self, stickers: &Stickers) -> bool {
        self.dressed == Some((stickers.serial(), self.generation))
    }

    /// The rows wear what `stickers` say from now on; `kept` are the items of the collection the tab lists.
    /// For very many a worker is to make that, which it is given in the request: the rows stay as they are
    /// until then.
    pub(crate) fn dress(
        &mut self,
        stickers: &Arc<Stickers>,
        kept: Option<&Source>,
    ) -> Option<DressRequest> {
        let wearers = Wearers::new(&self.location, self.deep.is_some(), kept);
        let dressed = (stickers.serial(), self.generation);
        let before = self.dressed.replace(dressed);
        let is_asked = before.is_none_or(|(_, generation)| generation != self.generation);
        // The worker that lists the rows has the same stickers for their order.
        let is_for_listing = is_asked && self.status == LoadStatus::Loading;
        self.dressing = wearers.are_many(stickers);
        if self.dressing {
            if is_for_listing {
                let (unseen, came) = (wearers.unseen(stickers), stickers.came().last());
                self.requested_placed = Placed::awaited(stickers.serial(), unseen, came);
            }
            return Some(DressRequest {
                tab: self.id,
                generation: self.generation,
                wearers,
                stickers: Snapshot(Arc::clone(stickers)),
            });
        }
        let worn = wearers.wear(stickers);
        if is_for_listing {
            self.requested_placed = Placed::by(&worn);
        }
        self.wear(worn);
        None
    }

    /// The labels and tags that the rows of the list of all that wears one of them were found by, as the
    /// worker says that lists it.
    pub(super) fn found_by(&mut self, generation: u64, stickers: &Snapshot) {
        if self.generation == generation {
            self.found_by = Some(Arc::clone(&stickers.0));
        }
    }

    /// The tab asks for the list of all that wears a label or a tag by `stickers`.
    pub(crate) fn asks_by(&mut self, stickers: &Stickers) {
        self.asked_by = stickers.serial();
    }

    /// Brings the list of all that wears a label or a tag up to what `stickers` say: the rows go whose items
    /// do not wear it any more. Whether it has to be listed again, as others wear it now, which a worker has
    /// to look at first.
    pub(crate) fn follow_wearers(&mut self, stickers: &Arc<Stickers>) -> bool {
        // What changes while it is being listed counts once the rows are there.
        if self.status != LoadStatus::Ready {
            return false;
        }
        let Some(what) = self.lists_wearers() else {
            return false;
        };
        let serial = stickers.serial();
        let Some(before) = self
            .found_by
            .take_if(|before| serial != self.asked_by && serial != before.serial())
        else {
            return false;
        };
        self.found_by = Some(Arc::clone(stickers));
        let since = stickers.worn_since(&before, &what, MOST_COMPARED);
        if since.more {
            return true;
        }
        if !since.gone.is_empty() {
            let gone = since.gone.into_iter().map(Change::Removed);
            self.apply_changes(self.generation, gone.collect());
        }
        false
    }

    /// Takes what a worker made for a [`DressRequest`] of the tab. `false`, and no change, for what it no
    /// longer waits for.
    pub(crate) fn apply_dressed(&mut self, dressed: Dressed) -> bool {
        if !self.waits_to_dress(dressed.generation, dressed.serial) {
            return false;
        }
        self.wear(dressed.worn);
        true
    }

    /// The worker could not do it: the rows stay as they are. `false`, and no change, for a request the tab
    /// no longer waits for.
    pub(crate) fn dress_failed(&mut self, generation: u64, serial: u64) -> bool {
        let waits = self.waits_to_dress(generation, serial);
        if waits {
            self.dressing = false;
        }
        waits
    }

    fn waits_to_dress(&self, generation: u64, serial: u64) -> bool {
        self.dressing && self.dressed == Some((serial, generation))
    }

    /// The rows wear `worn` from now on, each where it is, or in its place when that came with its file; under a
    /// filter by what they wear some go, and others come. Whether anything is another than it was.
    pub fn wear(&mut self, worn: Worn) -> bool {
        self.dressing = false;
        let is_new = self.aside.worn != worn;
        // Which disks were seen, and what came, may be something else all the same.
        self.aside.worn = worn;
        let serial = self.dressed.map(|(serial, _)| serial);
        let sorting = self.sorting.as_mut().map(|sorting| &mut sorting.placed);
        let listed = [&mut self.placed, &mut self.requested_placed];
        for placed in listed.into_iter().chain(sorting) {
            placed.hear(&self.aside.worn, serial);
        }
        let has_moved = self.place_arrived();
        if has_moved || is_new && !self.worn_filter.is_empty() {
            self.refresh_visible();
        }
        is_new || has_moved
    }

    /// Whether the order of the view looks at what the rows wear, and a worker still makes that.
    pub(super) fn waits_for_worn(&self) -> bool {
        self.dressing && self.order().needs_labels()
    }

    /// Whether all the rows are to be put once more in an order that looks at what they wear, as when a disk of
    /// the list was seen since.
    pub(super) fn is_worn_anew(&self) -> bool {
        self.order().needs_labels() && self.placed.is_over(&self.aside.worn)
    }

    /// The filter of the rows by what they wear.
    pub fn worn_filter(&self) -> &WornFilter {
        &self.worn_filter
    }

    /// Shows only the rows that `filter` chooses by what they wear, of those that the other filters show.
    /// The selection keeps the rows that still show.
    pub fn set_worn_filter(&mut self, filter: WornFilter) {
        if self.worn_filter != filter {
            self.worn_filter = filter;
            self.refresh_visible();
        }
    }

    /// Which of all the rows the filter by what they wear chooses; `None` while nothing is chosen, for every
    /// one.
    pub(super) fn chosen_by_worn(&self) -> Option<Vec<bool>> {
        let filter = &self.worn_filter;
        let worn = (!filter.is_empty()).then(|| self.worn().each(&self.all))?;
        Some(worn.into_iter().map(|it| filter.shows(it)).collect())
    }

    /// The labels that the items of the list have, in their order, then the tags by their names, each with
    /// the number of items: of all that would show without the filters by name and by these.
    pub fn worn_here(&self) -> Vec<(Wears, usize)> {
        let mut labels = [0; Label::ALL.len()];
        let mut tags: BTreeMap<&Tag, usize> = BTreeMap::new();
        for sticker in self.worn_by_items() {
            if let Some(label) = sticker.label {
                labels[label as usize] += 1;
            }
            for tag in &sticker.tags {
                *tags.entry(tag).or_default() += 1;
            }
        }
        let labels = Label::ALL.into_iter().zip(labels);
        let labels = labels.map(|(label, count)| (Wears::Label(label), count));
        let tags = tags
            .into_iter()
            .map(|(tag, count)| (Wears::Tag(tag.clone()), count));
        labels.filter(|(_, count)| *count > 0).chain(tags).collect()
    }

    /// Whether `what` is one of [`Tab::worn_here`]: it takes no longer than until the first item that wears it.
    pub(crate) fn is_worn_here(&self, what: &Wears) -> bool {
        self.worn_by_items().any(|sticker| sticker.wears(what))
    }

    /// What the items of the list wear, of all that would show without the filters by name and by these.
    fn worn_by_items(&self) -> impl Iterator<Item = &Sticker> {
        let (worn, filter) = (self.worn(), self.shown_filter());
        let has_heads = self.by_folder();
        let rows: &[Row] = if worn.is_empty() { &[] } else { &self.all };
        let each = rows
            .chunks(AT_ONCE)
            .flat_map(|rows| rows.iter().zip(worn.each(rows)));
        each.filter_map(move |(row, sticker)| {
            // A folder that heads those below it is no item there.
            let is_item = filter.is_visible(row) && !(has_heads && row.kind == EntryKind::Dir);
            sticker.filter(|_| is_item)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::SystemTime;

    use rf_core::{EntryKind, FileId};
    use rf_search::{PatternSyntax, Walked};
    use rf_vfs::{Change as Seen, SortBy, SortKey, SortOrder, SortSpec, VisibilityFilter};

    use super::super::{Aside, Asked, Flat, put_in_order};
    use super::*;
    use crate::collections::{Kept, collection_path, row_name};
    use crate::search::SearchForm;
    use crate::stickers::disks::DiskSeen;
    use crate::stickers::file::to_text;
    use crate::stickers::meet::Met;
    use crate::stickers::tests::{at, items, moved_by_a_job, seen, tag, whole};
    use crate::stickers::{Change, LabelChange, Proof};

    /// What is known: the items at these paths with their labels and tags.
    type Known<'a> = &'a [(&'a str, Option<Label>, &'a [&'a str])];

    fn store(known: Known<'_>) -> Stickers {
        let mut stickers = Stickers::default();
        put(&mut stickers, known);
        seen(stickers)
    }

    /// Gives the items `known` exactly these labels and tags.
    fn put(stickers: &mut Stickers, known: Known<'_>) {
        for (path, label, tags) in known {
            let (folder, name) = path.rsplit_once('/').expect("an item of a folder");
            let change = Change {
                label: label.map_or(LabelChange::TakeOff, LabelChange::Give),
                add: tags.iter().map(|text| tag(text)).collect(),
                drop: Vec::new(),
            };
            stickers.change(&items(folder, &[name]), &change);
        }
    }

    fn file(name: &str) -> Entry {
        Entry::new(name, EntryKind::File)
    }

    fn by(key: SortKey, order: SortOrder) -> SortSpec {
        SortSpec {
            primary: SortBy { key, order },
            ..SortSpec::default()
        }
    }

    /// A tab that lists the files `names` of the folder `a`, each wearing what `stickers` say.
    fn tab(names: &[&str], sort: SortSpec, stickers: &Arc<Stickers>) -> Tab {
        let (mut tab, request) = Tab::new(at("a"), sort, VisibilityFilter::default());
        assert_eq!(tab.dress(stickers, None), None);
        list(&mut tab, request.generation, names);
        tab
    }

    fn list(tab: &mut Tab, generation: u64, names: &[&str]) {
        assert!(tab.apply_batch(generation, names.iter().map(|name| file(name)).collect()));
        assert!(tab.finish(generation, Ok(())));
    }

    fn names(tab: &Tab) -> Vec<&str> {
        let names = tab.visible().iter().map(|row| row.name.to_str());
        names.map(|name| name.expect("a plain name")).collect()
    }

    fn filter(labels: &[Label], tags: &[&str]) -> WornFilter {
        WornFilter {
            any: false,
            labels: labels.to_vec(),
            tags: tags.iter().map(|text| tag(text)).collect(),
        }
    }

    const RED: Option<Label> = Some(Label::Red);
    const BLUE: Option<Label> = Some(Label::Blue);

    #[test]
    fn the_filter_shows_one_of_the_chosen_and_the_text_too() {
        let stickers = Arc::new(store(&[
            ("a/1.txt", RED, &[]),
            ("a/2.txt", BLUE, &["trip"]),
            ("a/3.jpg", RED, &["work"]),
            ("a/4.txt", None, &["Trip"]),
            ("b/5.txt", RED, &[]),
        ]));
        let all = ["1.txt", "2.txt", "3.jpg", "4.txt", "5.txt"];
        let mut tab = tab(&all, SortSpec::default(), &stickers);
        {
            let (selection, rows) = tab.selection_mut();
            selection.click(2, rows);
            selection.toggle(4, rows);
        }

        tab.set_worn_filter(filter(&[Label::Red], &["TRIP"]));
        assert_eq!(names(&tab), all[..4]);
        tab.set_name_filter("txt", PatternSyntax::Loose);
        assert_eq!(names(&tab), ["1.txt", "2.txt", "4.txt"]);
        // What no longer shows is not selected, and the cursor is on a row that shows.
        assert_eq!(tab.selection().indices(tab.visible()), [0; 0]);
        assert!(tab.selection().cursor().is_some_and(|row| row < 3));
        tab.set_worn_filter(filter(&[], &[]));
        assert_eq!(names(&tab), ["1.txt", "2.txt", "4.txt", "5.txt"]);

        let any = WornFilter {
            any: true,
            ..WornFilter::default()
        };
        tab.set_worn_filter(any);
        assert_eq!(names(&tab), ["1.txt", "2.txt", "4.txt"]);
        assert_eq!(
            tab.status_parts(None)[1],
            "거르기: txt, 라벨·태그 있음 · 3/5"
        );
        tab.set_name_filter("", PatternSyntax::Loose);
        assert_eq!(names(&tab), all[..4]);
        assert_eq!(
            tab.worn_here(),
            [
                (Wears::Label(Label::Red), 2),
                (Wears::Label(Label::Blue), 1),
                (Wears::Tag(tag("trip")), 2),
                (Wears::Tag(tag("work")), 1),
            ],
            "the folder's own, whatever shows"
        );
    }

    #[test]
    fn whatever_wears_anything_stands_alone() {
        let mut chosen = WornFilter::default();
        let red = WornBy::One(Wears::Label(Label::Red));
        let trip = WornBy::One(Wears::Tag(tag("trip")));
        chosen.toggle(trip.clone());
        chosen.toggle(WornBy::One(Wears::Label(Label::Gray)));
        chosen.toggle(red.clone());
        assert_eq!(chosen, filter(&[Label::Red, Label::Gray], &["trip"]));
        assert!(chosen.has(&red) && !chosen.has(&WornBy::Any));
        chosen.toggle(WornBy::Any);
        assert_eq!(chosen.chosen().collect::<Vec<_>>(), [WornBy::Any]);
        chosen.toggle(trip.clone());
        assert!(chosen.chosen().eq([trip.clone()]));
        chosen.toggle(trip);
        assert!(chosen.is_empty());
    }

    #[test]
    fn the_filter_goes_with_the_folder_as_the_text_does() {
        let stickers = Arc::new(store(&[("a/1.txt", RED, &[])]));
        let mut tab = tab(&["1.txt", "2.txt"], SortSpec::default(), &stickers);
        let red = filter(&[Label::Red], &[]);
        tab.set_worn_filter(red.clone());
        let request = tab.reload();
        list(&mut tab, request.generation, &["1.txt", "2.txt", "3.txt"]);
        assert_eq!(names(&tab), ["1.txt"], "the folder is listed again");

        // The rows of the flat view are the folder's too.
        tab.show_deep(Asked::Flat(Flat::Files));
        assert_eq!(*tab.worn_filter(), red);
        tab.leave_deep();
        assert!(tab.worn_filter().is_empty());

        tab.set_worn_filter(red.clone());
        tab.navigate(at("b"));
        assert!(tab.worn_filter().is_empty());

        // A search chooses by itself.
        tab.set_worn_filter(red);
        let form = SearchForm {
            name: "1".to_owned(),
            ..SearchForm::default()
        };
        let search = form.read(&crate::search::now(&jiff::tz::TimeZone::UTC));
        let search = search.expect("a search");
        tab.show_deep(Asked::Search(Arc::new(search)));
        assert!(tab.worn_filter().is_empty());
    }

    #[test]
    fn a_label_given_under_the_filter_brings_the_row() {
        let mut stickers = store(&[("a/1", RED, &[])]);
        let mut tab = tab(
            &["1", "2", "3"],
            SortSpec::default(),
            &Arc::new(stickers.clone()),
        );
        let look = tab.look();
        put(&mut stickers, &[("a/3", BLUE, &[])]);
        assert_eq!(tab.dress(&Arc::new(stickers.clone()), None), None);
        assert_eq!(tab.look(), look, "the same rows show");

        tab.set_worn_filter(filter(&[Label::Red], &[]));
        assert_eq!(names(&tab), ["1"]);
        put(&mut stickers, &[("a/2", RED, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        assert_eq!(names(&tab), ["1", "2"]);
        put(&mut stickers, &[("a/1", BLUE, &[])]);
        tab.dress(&Arc::new(stickers), None);
        assert_eq!(names(&tab), ["2"]);
    }

    #[test]
    fn a_row_labelled_stays_where_it_is() {
        let mut stickers = store(&[("a/2", BLUE, &[])]);
        let order = by(SortKey::Label, SortOrder::Ascending);
        let mut tab = tab(&["1", "2", "3"], order, &Arc::new(stickers.clone()));
        assert_eq!(names(&tab), ["2", "1", "3"]);

        put(&mut stickers, &[("a/3", RED, &[])]);
        let stickers = Arc::new(stickers);
        tab.dress(&stickers, None);
        assert_eq!(
            tab.worn().of(&tab.visible()[2]).and_then(|it| it.label),
            RED
        );
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab), ["2", "1", "3"]);

        // Another order, or the same the other way round, looks at all of them again.
        tab.set_sort(SortKey::Label);
        assert_eq!(tab.take_sort_request(), None, "few are put in order here");
        assert_eq!(
            names(&tab),
            ["2", "3", "1"],
            "none is last in either direction"
        );
        tab.set_sort(SortKey::Label);
        tab.take_sort_request();
        assert_eq!(names(&tab), ["3", "2", "1"]);

        // So does another look at the folder.
        let mut stickers = Arc::unwrap_or_clone(stickers);
        put(&mut stickers, &[("a/1", RED, &[])]);
        let stickers = Arc::new(stickers);
        tab.dress(&stickers, None);
        assert_eq!(names(&tab), ["3", "2", "1"]);
        let request = tab.reload();
        tab.dress(&stickers, None);
        list(&mut tab, request.generation, &["1", "2", "3"]);
        assert_eq!(names(&tab), ["1", "3", "2"]);
    }

    #[test]
    fn an_order_by_labels_is_made_once_they_are_known() {
        let known = store(&[("a/2", RED, &[])]);
        // As the file has it: nobody knows yet that the disk is there.
        let unseen = whole(&to_text(&known));
        let order = by(SortKey::Label, SortOrder::Ascending);
        // The file is read after the folder was listed, and the disk is seen after that.
        let mut tab = tab(&["1", "2", "3"], order, &Arc::default());
        assert_eq!(names(&tab), ["1", "2", "3"]);
        tab.dress(&Arc::new(unseen.clone()), None);
        assert!(tab.worn().is_empty());
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab), ["1", "2", "3"]);
        tab.dress(&Arc::new(seen(unseen.clone())), None);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab), ["2", "1", "3"]);

        // An order by something else is none of their business.
        tab.set_sort(SortKey::Name);
        tab.dress(&Arc::new(unseen.clone()), None);
        let look = tab.look();
        tab.dress(&Arc::new(seen(unseen)), None);
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(tab.look(), look);
    }

    #[test]
    fn a_row_of_a_collection_stays_when_its_disk_is_seen_by_its_label() {
        // Something else is known from the disk, which nobody has asked yet: no item of the collection is
        // near it.
        let disk = DiskSeen::new(Some("one".to_owned()), at(""), true);
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk);
        put(&mut stickers, &[("b/9", BLUE, &[])]);
        let mut stickers = whole(&to_text(&stickers));
        let places = [at("a/1"), at("a/2")];
        let kept = places.clone().map(|path| Kept { path, dir: false });
        let kept = Source::Items(Arc::new(Items::from_iter(kept)));
        let (mut tab, request) = Tab::new(
            collection_path("trip"),
            by(SortKey::Label, SortOrder::Ascending),
            VisibilityFilter::default(),
        );
        let dress = |tab: &mut Tab, stickers: &Stickers| {
            assert_eq!(tab.dress(&Arc::new(stickers.clone()), Some(&kept)), None);
            assert_eq!(tab.take_sort_request(), None);
        };
        dress(&mut tab, &stickers);
        let rows = places.each_ref().map(|path| {
            let name = row_name(path);
            name.to_str().expect("text").to_owned()
        });
        list(
            &mut tab,
            request.generation,
            &rows.each_ref().map(String::as_str),
        );
        assert_eq!(names(&tab), rows);

        put(&mut stickers, &[("a/2", RED, &[])]);
        dress(&mut tab, &stickers);
        // The worker that looks at what was labeled tells the disk.
        stickers.disk_seen(&disk);
        dress(&mut tab, &stickers);
        assert_eq!(names(&tab), rows);
        let second = tab.worn().of(&tab.visible()[1]);
        assert_eq!(second.and_then(|it| it.label), RED);
    }

    /// The watch tells of the files `names`, which are new or were saved.
    fn told(tab: &mut Tab, names: &[&str]) {
        let changes = names.iter().map(|name| Seen::Upsert(file(name)));
        assert!(tab.apply_changes(tab.generation(), changes.collect()));
    }

    #[test]
    fn a_row_labelled_in_its_place_leads_no_other_astray() {
        let mut stickers = store(&[("a/0", BLUE, &[])]);
        let order = by(SortKey::Label, SortOrder::Ascending);
        let rows = ["0", "1", "2", "3", "4", "5", "6"];
        let mut tab = tab(&rows, order, &Arc::new(stickers.clone()));
        // One that had none gets a label, and the one that had one loses it.
        put(&mut stickers, &[("a/3", RED, &[]), ("a/0", None, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        for saved in ["1", "2", "4", "5", "6"] {
            told(&mut tab, &[saved]);
            assert_eq!(names(&tab), rows, "{saved} is as it was");
        }
        told(&mut tab, &["1a", "2a", "3a", "6a"]);
        let rows = ["0", "1", "1a", "2", "2a", "3", "3a", "4", "5", "6", "6a"];
        assert_eq!(names(&tab), rows);

        // A row that comes again goes by what it wears now, and so do those that come after it.
        told(&mut tab, &["3"]);
        put(&mut stickers, &[("a/3", None, &[]), ("a/1b", BLUE, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        told(&mut tab, &["1b"]);
        told(&mut tab, &["1", "4", "6a"]);
        let rows = [
            "3", "0", "1b", "1", "1a", "2", "2a", "3a", "4", "5", "6", "6a",
        ];
        assert_eq!(names(&tab), rows);

        // By the tags it is the same.
        put(&mut stickers, &[("a/1b", None, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        tab.set_sort(SortKey::Tags);
        assert_eq!(tab.take_sort_request(), None);
        let rows = [
            "0", "1", "1a", "1b", "2", "2a", "3", "3a", "4", "5", "6", "6a",
        ];
        assert_eq!(names(&tab), rows);
        put(&mut stickers, &[("a/6", None, &["trip"])]);
        tab.dress(&Arc::new(stickers), None);
        for saved in ["0", "1a", "3", "5", "6a"] {
            told(&mut tab, &[saved]);
            assert_eq!(names(&tab), rows, "{saved} is as it was");
        }
    }

    #[test]
    fn a_label_that_came_with_its_file_puts_the_row_in_its_place() {
        let mut stickers = store(&[("a/2", BLUE, &[]), ("b/x", RED, &[]), ("b/y", BLUE, &[])]);
        let order = by(SortKey::Label, SortOrder::Ascending);
        let mut tab = tab(&["1", "2", "3"], order, &Arc::new(stickers.clone()));
        put(&mut stickers, &[("a/3", RED, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        // The files of a long job show before it has ended.
        told(&mut tab, &["x", "y"]);
        assert_eq!(names(&tab), ["2", "1", "3", "x", "y"]);
        moved_by_a_job(&mut stickers, &[("b/x", "a/x"), ("b/y", "a/y")]);
        tab.dress(&Arc::new(stickers.clone()), None);
        let rows = ["x", "2", "y", "1", "3"];
        assert_eq!(names(&tab), rows, "the one that the user labelled stays");
        assert_eq!(tab.take_sort_request(), None);

        // What goes does not run to the end first, and nothing of elsewhere moves a row.
        moved_by_a_job(&mut stickers, &[("a/2", "c/2")]);
        put(&mut stickers, &[("a/1", RED, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        assert_eq!(names(&tab), rows);
        // What came once is the user's from then on.
        put(&mut stickers, &[("a/x", None, &[])]);
        moved_by_a_job(&mut stickers, &[("c/2", "d/2")]);
        tab.dress(&Arc::new(stickers.clone()), None);
        assert_eq!(names(&tab), rows);

        // Another program gave a file another name, which the next look at the folder found out.
        let proof = Proof {
            file: Some(FileId(7)),
            made: Some(SystemTime::UNIX_EPOCH),
        };
        let as_of = None;
        stickers.meet_them(vec![Met::Renewed {
            path: at("a/y"),
            proof,
            as_of,
        }]);
        tab.dress(&Arc::new(stickers.clone()), None);
        let renamed = Seen::Renamed {
            from: "y".into(),
            to: file("z"),
        };
        tab.apply_changes(tab.generation(), vec![renamed]);
        assert_eq!(names(&tab), ["x", "2", "1", "3", "z"]);
        stickers.meet_them(vec![Met::Moved {
            from: at("a/y"),
            to: at("a/z"),
            proof,
            as_of,
        }]);
        tab.dress(&Arc::new(stickers), None);
        assert_eq!(names(&tab), ["x", "2", "z", "1", "3"]);
    }

    #[test]
    fn a_label_may_come_while_the_rows_do() {
        let mut stickers = store(&[("a/2", BLUE, &[]), ("b/3", RED, &[])]);
        let order = by(SortKey::Label, SortOrder::Ascending);
        let mut tab = tab(&["1", "2", "3"], order, &Arc::new(stickers.clone()));
        assert_eq!(names(&tab), ["2", "1", "3"]);
        // The worker that lists the folder puts it in order by what was known before.
        let request = tab.reload();
        tab.dress(&Arc::new(stickers.clone()), None);
        moved_by_a_job(&mut stickers, &[("b/3", "a/3")]);
        tab.dress(&Arc::new(stickers.clone()), None);
        let listed = ["2", "1", "3"].map(file).to_vec();
        assert!(tab.apply_sorted(request.generation, listed));
        assert_eq!(names(&tab), ["3", "2", "1"]);
        told(&mut tab, &["1", "2"]);
        assert_eq!(names(&tab), ["3", "2", "1"]);

        // So does the one that puts very many in another order.
        let many: Vec<String> = (0..=INLINE_SORT_ROWS).map(|i| format!("{i:05}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let request = tab.reload();
        list(&mut tab, request.generation, &many);
        tab.set_sort(SortKey::Name);
        let sort = tab.take_sort_request().expect("a worker sorts");
        assert!(tab.apply_sort(sort.run()));
        put(&mut stickers, &[("b/x", RED, &[]), ("a/00009", BLUE, &[])]);
        tab.dress(&Arc::new(stickers.clone()), None);
        tab.set_sort(SortKey::Label);
        let sort = tab.take_sort_request().expect("a worker sorts");
        put(&mut stickers, &[("a/00007", RED, &[])]);
        told(&mut tab, &["x"]);
        moved_by_a_job(&mut stickers, &[("b/x", "a/00005")]);
        tab.dress(&Arc::new(stickers), None);
        assert!(tab.apply_sort(sort.run()));
        told(&mut tab, &["00006", "00004"]);
        let first = [
            "00005", "00009", "00000", "00001", "00002", "00003", "00004", "00006", "00007",
        ];
        assert_eq!(names(&tab)[..9], first);
    }

    /// The rows of very many come before a worker has told what they wear, in an order by just that.
    #[test]
    fn the_order_of_very_many_holds_once_it_is_known_what_they_wear() {
        let many: Vec<String> = (0..=INLINE_SORT_ROWS).map(|i| format!("{i:05}")).collect();
        let paths: Vec<String> = many.iter().map(|name| format!("a/{name}")).collect();
        let known: Vec<(&str, Option<Label>, &[&str])> = paths
            .iter()
            .map(|path| (path.as_str(), BLUE, [].as_slice()))
            .collect();
        let mut stickers = store(&known);
        put(&mut stickers, &[("a/00007", RED, &[])]);
        let order = by(SortKey::Label, SortOrder::Ascending);
        let (mut tab, request) = Tab::new(at("a"), order, VisibilityFilter::default());
        let listed = |tab: &mut Tab, generation, asked: &DressRequest| {
            let aside = Aside {
                worn: asked.clone().run().worn,
                ..Aside::default()
            };
            let mut rows: Vec<Entry> = many.iter().map(|name| file(name)).collect();
            put_in_order(&mut rows, order, &aside);
            assert!(tab.apply_sorted(generation, rows));
            assert_eq!(tab.take_sort_request(), None, "a worker is at it");
        };
        let asked = tab.dress(&Arc::new(stickers.clone()), None);
        let asked = asked.expect("a worker looks them up");
        listed(&mut tab, request.generation, &asked);
        assert!(tab.apply_dressed(asked.run()));
        assert_eq!(tab.take_sort_request(), None, "they came in that order");
        put(&mut stickers, &[("a/00009", RED, &[])]);
        let asked = tab.dress(&Arc::new(stickers.clone()), None);
        assert!(tab.apply_dressed(asked.expect("once more").run()));
        told(&mut tab, &["00003", "x"]);
        let first = ["00007", "00000", "00001", "00002", "00003", "00004"];
        assert_eq!(names(&tab)[..6], first);
        assert_eq!(names(&tab)[9], "00009", "it stays");
        assert_eq!(names(&tab).last(), Some(&"x"));

        // What comes before that is known has no place yet, and neither has what was labelled since.
        let all = ["00007", "00009", "00000"];
        for is_labelled in [false, true] {
            let request = tab.reload();
            let asked = tab.dress(&Arc::new(stickers.clone()), None);
            let mut asked = asked.expect("a worker looks them up");
            listed(&mut tab, request.generation, &asked);
            if is_labelled {
                put(&mut stickers, &[("a/00005", RED, &[])]);
                let again = tab.dress(&Arc::new(stickers.clone()), None);
                asked = again.expect("once more");
            } else {
                told(&mut tab, &["00003"]);
            }
            assert!(tab.apply_dressed(asked.run()));
            let sort = tab.take_sort_request().expect("a worker sorts");
            assert!(tab.apply_sort(sort.run()));
            assert_eq!(tab.take_sort_request(), None);
            if is_labelled {
                assert_eq!(names(&tab)[..3], ["00005", "00007", "00009"]);
            } else {
                assert_eq!(names(&tab)[..3], all);
            }
        }
    }

    #[test]
    fn what_came_goes_to_its_place_in_all_that_a_walk_brings() {
        let mut stickers = store(&[("a/b/2", BLUE, &[]), ("c/x", RED, &[])]);
        let order = by(SortKey::Label, SortOrder::Ascending);
        let mut tab = tab(&[], order, &Arc::new(stickers.clone()));
        let request = tab.show_deep(Asked::Flat(Flat::Files));
        assert_eq!(tab.dress(&Arc::new(stickers.clone()), None), None);
        let found = |tab: &mut Tab, names: &[&str], done| {
            let rows = names.iter().map(|name| file(&way(name)));
            let rows = super::super::shared(rows);
            assert!(tab.apply_found(request.generation, order, rows, done));
        };
        found(&mut tab, &["b/2", "b/1", "b/x"], None);
        moved_by_a_job(&mut stickers, &[("c/x", "a/b/x")]);
        tab.dress(&Arc::new(stickers), None);
        assert_eq!(names(&tab), ["b/x", "b/2", "b/1"].map(way));
        // The walk knows what was known as it began.
        let all = ["b/2", "b/1", "b/3", "b/x"];
        let rows = ["b/x", "b/2", "b/1", "b/3"].map(way);
        for done in [None, Some(Walked::default())] {
            found(&mut tab, &all, done);
            assert_eq!(names(&tab), rows);
        }
        assert_eq!(tab.take_sort_request(), None);
    }

    /// The way from a folder to an item below it.
    fn way(parts: &str) -> String {
        let way: PathBuf = parts.split('/').collect();
        way.to_str().expect("text").to_owned()
    }

    #[test]
    fn a_list_of_many_folders_wears_what_each_place_wears() {
        let mut stickers = store(&[
            ("a/1", RED, &[]),
            ("a/b/1", BLUE, &[]),
            ("a/b/c/2", None, &["trip"]),
            ("ab/1", RED, &[]),
        ]);
        let mut tab = tab(&[], SortSpec::default(), &Arc::new(stickers.clone()));
        let request = tab.show_deep(Asked::Flat(Flat::Files));
        assert_eq!(tab.dress(&Arc::new(stickers.clone()), None), None);
        let ways = ["1", "b/1", "b/2", "b/c/1", "b/c/2"].map(way);
        let rows = super::super::shared(ways.iter().map(|name| file(name)));
        tab.apply_found(
            request.generation,
            request.sort,
            rows,
            Some(Walked::default()),
        );
        let wears = |tab: &Tab, name: &str| {
            let sticker = tab.worn().of(&file(name));
            sticker.map(|one| (one.label, one.tags_text()))
        };
        let label = |label| Some((label, String::new()));
        let found = ways.each_ref().map(|name| wears(&tab, name));
        let trip = Some((None, "trip".to_owned()));
        assert_eq!(found, [label(RED), label(BLUE), None, None, trip.clone()]);
        tab.set_worn_filter(filter(&[Label::Blue], &["trip"]));
        assert_eq!(names(&tab), [ways[1].as_str(), ways[4].as_str()]);
        // Nothing of it changed: the rows are told of nothing.
        put(&mut stickers, &[("ab/2", RED, &[])]);
        let look = tab.look();
        tab.dress(&Arc::new(stickers.clone()), None);
        assert_eq!(tab.look(), look);

        // The items of a collection are named by their places.
        let places = [at("a/1"), at("a/b/1"), at("a/b/2"), at("ab/1")];
        let kept: Items = places
            .iter()
            .map(|path| Kept {
                path: path.clone(),
                dir: false,
            })
            .collect();
        let (mut tab, request) = Tab::new(
            collection_path("trip"),
            SortSpec::default(),
            VisibilityFilter::default(),
        );
        let kept = Source::Items(Arc::new(kept));
        assert_eq!(tab.dress(&Arc::new(stickers), Some(&kept)), None);
        let rows = places.each_ref().map(|path| {
            let name = row_name(path);
            name.to_str().expect("text").to_owned()
        });
        let all: Vec<&str> = rows.iter().map(String::as_str).collect();
        list(&mut tab, request.generation, &all);
        let found = rows.each_ref().map(|name| wears(&tab, name));
        assert_eq!(found, [label(RED), label(BLUE), None, label(RED)]);
    }

    #[test]
    fn very_many_of_one_folder_get_a_table_too() {
        let many: Vec<String> = (0..INLINE_SORT_ROWS).map(|i| format!("{i:05}")).collect();
        let paths: Vec<String> = many.iter().map(|name| format!("a/{name}")).collect();
        let known: Vec<(&str, Option<Label>, &[&str])> = paths
            .iter()
            .map(|path| (path.as_str(), BLUE, [].as_slice()))
            .collect();
        let mut stickers = store(&known);
        put(&mut stickers, &[("a/00007", RED, &["trip"])]);
        let mut rows: Vec<&str> = many.iter().map(String::as_str).collect();
        rows.extend(["x", "y"]);
        // No worker is asked for as many as this.
        let mut tab = tab(&rows, SortSpec::default(), &Arc::new(stickers.clone()));
        tab.set_worn_filter(filter(&[Label::Red], &[]));
        assert_eq!(names(&tab), ["00007"]);

        put(&mut stickers, &[("a/x", RED, &[])]);
        let stickers = Arc::new(stickers);
        let asked = tab.dress(&stickers, None).expect("a worker looks them up");
        assert_eq!(names(&tab), ["00007"], "the rows stay until then");
        assert!(tab.apply_dressed(asked.run()));
        assert_eq!(names(&tab), ["00007", "x"]);
        tab.set_worn_filter(filter(&[], &["trip"]));
        assert_eq!(names(&tab), ["00007"]);
        tab.set_worn_filter(filter(&[Label::Blue], &[]));
        assert_eq!(names(&tab).len(), INLINE_SORT_ROWS - 1);
        assert_eq!(names(&tab)[6..8], ["00006", "00008"]);
        let here = [
            (Wears::Label(Label::Red), 2),
            (Wears::Label(Label::Blue), INLINE_SORT_ROWS - 1),
            (Wears::Tag(tag("trip")), 1),
        ];
        assert_eq!(tab.worn_here(), here);
    }

    #[test]
    fn a_worker_looks_up_what_very_many_wear() {
        let many: Vec<String> = (0..=INLINE_SORT_ROWS).map(|i| format!("{i:05}")).collect();
        let paths: Vec<String> = many.iter().map(|name| format!("a/b/{name}")).collect();
        let known: Vec<(&str, Option<Label>, &[&str])> = paths
            .iter()
            .map(|path| (path.as_str(), BLUE, [].as_slice()))
            .collect();
        let mut stickers = store(&known);
        put(&mut stickers, &[("a/b/00007", RED, &[])]);
        let first = Arc::new(stickers.clone());

        let order = by(SortKey::Label, SortOrder::Ascending);
        let mut tab = tab(&[], order, &first);
        let request = tab.show_deep(Asked::Flat(Flat::Files));
        let asked = tab.dress(&first, None).expect("a worker looks them up");
        assert!(tab.is_dressed(&first), "it is asked once");
        let rows = many.iter().map(|name| file(&way(&format!("b/{name}"))));
        tab.apply_found(
            request.generation,
            by(SortKey::Name, SortOrder::Ascending),
            super::super::shared(rows),
            Some(Walked::default()),
        );
        assert!(tab.worn().is_empty());
        assert_eq!(tab.take_sort_request(), None, "the order waits for that");

        // A label given meanwhile: what was asked for first is no longer waited for.
        put(&mut stickers, &[("a/b/00009", RED, &[])]);
        let second = Arc::new(stickers);
        assert!(!tab.is_dressed(&second));
        let again = tab.dress(&second, None).expect("a worker looks them up");
        assert_ne!(asked.serial(), again.serial());
        assert!(!tab.apply_dressed(asked.run()));
        assert!(tab.worn().is_empty());
        assert!(tab.apply_dressed(again.clone().run()));
        assert!(!tab.apply_dressed(again.run()), "taken once");
        let sort = tab.take_sort_request().expect("a worker sorts");
        assert!(tab.apply_sort(sort.run()));
        let first = ["b/00007", "b/00009", "b/00000"].map(way);
        assert_eq!(names(&tab)[..3], first);

        // The rows stay as they are when it cannot be done.
        let third = Arc::new(store(&known));
        let asked = tab.dress(&third, None).expect("a worker looks them up");
        assert!(!tab.dress_failed(asked.generation, asked.serial() + 1));
        assert!(tab.dress_failed(asked.generation, asked.serial()));
        assert!(!tab.worn().is_empty());
        assert!(tab.is_dressed(&third), "it is not asked again and again");
    }
}
