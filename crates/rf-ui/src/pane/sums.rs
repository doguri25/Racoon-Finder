//! How large the folders of a list are (META-06), for the column of the sizes and for an order by it.
//!
//! The folders are counted away from the tab (`controller/sums.rs`), once for each visit, those on screen
//! first, and then those that changed. What was counted before shows from the start, and until it is
//! counted again.
//!
//! The rows do not move under the pointer while the sizes come in: each folder has its place by the size
//! that was known when the places were given, which is once for a visit, when all of them are told of, and
//! then only when the user has the list made again or chooses an order. It is the same with the bars, which
//! show how large an item is beside the largest: they come once all are told of.
//!
//! Only folders of a disk are counted, each in the folder it is in or in a list of items of many places
//! ([`crate::gathered`]): not those of a list of what is below a folder, nor those in an archive, the trash or
//! another place.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rf_core::{Entry, EntryKind, Os, VPath};
use rf_vfs::{Change, NameFolding, SortKey, SortSpec, is_within};

use crate::counting::Sum;
use crate::counting::desk::{Counted, Desk, Why};
use crate::state::{Column, ViewMode};

use super::deep::Paths;
use super::{LoadStatus, Row, Tab, next_generation};

/// How many folders are looked up or marked while the sizes are locked.
const AT_ONCE: usize = 1_000;

/// How many times the tab looks for news of the folders it counts by itself before the status line tells of
/// it: most folders are counted by then, and the line would only flash.
const PATIENCE: u32 = 3;

/// What the size column has for a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// It is being counted: what it was before, if it was counted before.
    Counting(Option<Sum>),
    /// It was counted. What is `stale` may be another size now.
    Counted { sum: Sum, stale: bool },
}

/// The sizes of the folders of a list, by the names of its rows. Its copies are the same one: the list on
/// screen and the workers look at what the tab learns.
#[derive(Clone, Default)]
pub struct Sums(Arc<Mutex<Live>>);

#[derive(Default)]
struct Live {
    of: HashMap<OsString, Folder>,
    /// Goes up with everything a row may show.
    times: u64,
    /// Goes up when folders get another place in an order by size.
    settled: u64,
    /// Goes up when the bars are to be drawn by other sizes. 0 until then.
    weighed: u64,
    wanted: Wanted,
    turns: Vec<Going>,
    /// The folders have got their places in this visit.
    placed: bool,
    /// The user had the list made again: nothing that is known of its folders is good any more.
    anew: bool,
    /// The folders that were other ones when the app had it made again: nor is what is known of these.
    differ: HashSet<OsString>,
    halt: Option<Halt>,
}

/// What is known of one folder.
#[derive(Default)]
struct Folder {
    sum: Option<Sum>,
    /// It was told of since it has changed last, if only that it is not counted.
    good: bool,
    counts: bool,
    /// By what size it has its place, and by what it has its bar.
    placed: Option<u64>,
    weight: Option<Sum>,
    /// The count of the time its cell became another one.
    told: u64,
}

/// The folders that are to be asked for next.
#[derive(Default)]
enum Wanted {
    /// Those nothing good is known of.
    #[default]
    All,
    /// These, which are new or have changed.
    Some(HashSet<OsString>),
}

/// Why nothing is counted without being asked to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    /// The user stopped it here.
    ByHand,
    /// Power is saved.
    Spared,
}

/// Folders somebody was asked for, and that are not all told of.
struct Going {
    number: u64,
    why: Why,
    /// Those that are still to be told of, when only some of the list are asked for.
    names: Option<HashSet<OsString>>,
    /// Those that are being read now.
    now: HashSet<OsString>,
    of: usize,
    left: usize,
    /// One of them was begun, and how many times there was no end of them since.
    begun: bool,
    looks: u32,
    /// The status line does not tell of it: nobody waits for it.
    quiet: bool,
}

/// The folders of a list that are to be counted now, for a thread that finds out what is known of them.
pub struct ToCount {
    sums: Sums,
    turn: u64,
    rows: Vec<Row>,
    paths: Paths,
    why: Why,
    /// Nothing that is known of them is good any more, or nothing of these.
    anew: bool,
    differ: HashSet<OsString>,
}

/// Whether the order looks at the sizes of folders.
pub(super) fn looks_at_sizes(sort: SortSpec) -> bool {
    sort.primary.key == SortKey::Size || sort.secondary.is_some_and(|by| by.key == SortKey::Size)
}

/// Whether the folder of the row `now` is another one than the folder `before`, which had its name, or has
/// changed since, as far as a listing tells.
fn is_another(before: &Entry, now: &Entry) -> bool {
    fn differs<T: PartialEq>(before: Option<T>, now: Option<T>) -> bool {
        before.zip(now).is_some_and(|(before, now)| before != now)
    }
    differs(before.modified, now.modified)
        || differs(before.created, now.created)
        || differs(before.volume_id, now.volume_id)
        || differs(before.file_id, now.file_id)
        || (before.missing, before.cloud) != (now.missing, now.cloud)
}

impl Live {
    /// The cell of `name` is another one.
    fn show(&mut self, name: OsString, change: impl FnOnce(&mut Folder)) {
        self.times += 1;
        let folder = self.of.entry(name).or_default();
        change(folder);
        folder.told = self.times;
    }

    /// The folders are in their places by what is known of them now.
    fn settle(&mut self) {
        self.placed = true;
        let mut moves = false;
        for folder in self.of.values_mut() {
            let size = folder.sum.map(|sum| sum.bytes);
            moves |= std::mem::replace(&mut folder.placed, size) != size;
        }
        self.settled += u64::from(moves);
    }

    /// The bars show what is known now.
    fn weigh(&mut self) {
        let mut changes = self.weighed == 0;
        for folder in self.of.values_mut() {
            changes |= std::mem::replace(&mut folder.weight, folder.sum) != folder.sum;
        }
        self.weighed += u64::from(changes);
    }

    /// There is nothing more to wait for.
    fn is_over(&mut self) {
        self.weigh();
        if !self.placed {
            self.settle();
        }
    }

    /// Nothing more is told of the folders of `turn`.
    fn end(&mut self, turn: &Going) {
        for name in &turn.now {
            self.show(name.clone(), |folder| folder.counts = false);
        }
    }

    /// Ends the turns that `which` tells, and asks for their folders again the next time.
    fn break_off(&mut self, which: impl Fn(&Going) -> bool) {
        let turns = std::mem::take(&mut self.turns).into_iter();
        let (ended, left): (Vec<_>, Vec<_>) = turns.partition(which);
        self.turns = left;
        for turn in &ended {
            self.end(turn);
            self.wanted = Wanted::All;
        }
    }

    /// Those that were not counted are asked for the next time, whatever was told of them.
    fn ask_again(&mut self) {
        self.break_off(|turn| turn.why == Why::Shown);
        for folder in self.of.values_mut() {
            folder.good &= folder.sum.is_some();
        }
        self.wanted = Wanted::All;
    }

    /// `name` is to be counted again: it is new, or has changed.
    fn again(&mut self, name: &OsStr) {
        if let Some(folder) = self.of.get_mut(name).filter(|folder| folder.good) {
            folder.good = false;
            self.times += 1;
            folder.told = self.times;
        }
        let waits = |turn: &Going| {
            let names = turn.names.as_ref();
            names.is_some_and(|names| names.contains(name)) && !turn.now.contains(name)
        };
        if let Wanted::Some(names) = &mut self.wanted
            && !self.turns.iter().any(waits)
        {
            names.insert(name.to_owned());
        }
    }

    /// What is known of `name` is of another folder, on a disk that was there before.
    fn forget(&mut self, name: OsString) {
        if !self.of.contains_key(&name) {
            return;
        }
        self.again(&name);
        let mut weighed = false;
        self.show(name, |folder| {
            weighed = folder.weight.is_some();
            *folder = Folder {
                counts: folder.counts,
                ..Folder::default()
            };
        });
        self.placed = false;
        self.weighed += u64::from(weighed);
    }

    /// Whether `name` is asked for once more after `turn`, because it has changed since.
    fn is_asked_again(&self, name: &OsStr, turn: u64) -> bool {
        let later = |going: &Going| {
            let names = going.names.as_ref();
            going.number > turn && names.is_some_and(|names| names.contains(name))
        };
        let is_wanted = matches!(&self.wanted, Wanted::Some(names) if names.contains(name));
        is_wanted || self.turns.iter().any(later)
    }

    /// Power may not be saved any more.
    fn wake(&mut self) {
        if self.halt == Some(Halt::Spared) {
            self.halt = None;
        }
    }

    fn turn(&mut self, number: u64) -> Option<&mut Going> {
        self.turns.iter_mut().find(|turn| turn.number == number)
    }

    /// The folder `name` of `turn` is being read.
    fn began(&mut self, turn: u64, name: OsString) {
        let Some(going) = self.turn(turn) else {
            return;
        };
        going.begun = true;
        going.now.insert(name.clone());
        self.show(name, |folder| folder.counts = true);
    }

    /// The folder `name` of `turn` was told of: it holds `sum`, or is not counted.
    fn told(&mut self, turn: u64, name: OsString, sum: Option<Sum>) {
        let good = !self.is_asked_again(&name, turn);
        let all_again = matches!(self.wanted, Wanted::All);
        let Some(going) = self.turn(turn) else {
            return;
        };
        going.left = going.left.saturating_sub(1);
        going.now.remove(&name);
        if let Some(names) = &mut going.names {
            names.remove(&name);
        }
        let counts = self.turns.iter().any(|turn| turn.now.contains(&name));
        self.show(name, |folder| {
            // What it was before is no more than that when it is not counted again. And those that were not
            // counted may be by now, when all are to be asked for.
            folder.good = good && (sum.is_some() || folder.sum.is_none() && !all_again);
            folder.sum = sum.or(folder.sum);
            folder.counts = counts;
        });
    }
}

impl Sums {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is known of the folder of the row `entry`; `None` for one that was not counted, and for a file.
    pub fn of(&self, entry: &Entry) -> Option<Cell> {
        let live = self.live();
        let folder = live.of.get(&entry.name)?;
        if folder.counts {
            return Some(Cell::Counting(folder.sum));
        }
        let sum = folder.sum?;
        let stale = !folder.good;
        Some(Cell::Counted { sum, stale })
    }

    /// How many of how many folders were counted, while the user may wait for them.
    pub fn progress(&self) -> Option<(usize, usize)> {
        let live = self.live();
        let waits = |turn: &&Going| turn.why == Why::Asked || turn.looks >= PATIENCE;
        let loud = live.turns.iter().filter(|turn| turn.begun && !turn.quiet);
        let loud = loud.filter(waits);
        let (done, of) = loud.fold((0, 0), |(done, of), turn| {
            (done + turn.of - turn.left, of + turn.of)
        });
        (of > 0).then_some((done, of))
    }

    /// Whether those that nothing good is known of were not asked for yet.
    pub fn is_new(&self) -> bool {
        matches!(self.live().wanted, Wanted::All)
    }

    /// Whether folders are counted, or wait for it.
    pub fn is_counting(&self) -> bool {
        !self.live().turns.is_empty()
    }

    /// Whether `turn` is still waited for.
    pub fn has(&self, turn: u64) -> bool {
        self.live().turns.iter().any(|one| one.number == turn)
    }

    /// By what size the folder of `entry` has its place.
    pub(super) fn placed(&self, entry: &Entry) -> Option<u64> {
        self.live().of.get(&entry.name)?.placed
    }

    /// The number of the places the folders have: another one, and an order by size is another one too.
    pub(super) fn settled(&self) -> u64 {
        self.live().settled
    }

    /// The size the folder of `entry` has its bar by.
    pub fn weight(&self, entry: &Entry) -> Option<u64> {
        let live = self.live();
        Some(live.of.get(&entry.name)?.weight?.bytes)
    }

    /// The number of the sizes the bars are drawn by: another one, and they are to be drawn again. 0 while
    /// the sizes are still coming in for the first time.
    pub fn weighed(&self) -> u64 {
        self.live().weighed
    }

    /// The size of the largest folder among `rows` of which all was counted.
    pub fn largest<'a>(&self, rows: impl Iterator<Item = &'a Row>) -> u64 {
        let live = self.live();
        if live.of.is_empty() {
            return 0;
        }
        let folders = rows.filter(|row| row.kind == EntryKind::Dir);
        let sizes = folders.filter_map(|row| {
            let weight = live.of.get(&row.name)?.weight?;
            weight.whole.then_some(weight.bytes)
        });
        sizes.max().unwrap_or_default()
    }

    /// Whether the cell of the folder of `entry` became another one after the first `times`.
    pub fn is_newer(&self, entry: &Entry, times: u64) -> bool {
        let live = self.live();
        let folder = live.of.get(&entry.name);
        folder.is_some_and(|folder| folder.told > times)
    }

    /// How many times a cell became another one.
    pub fn times(&self) -> u64 {
        self.live().times
    }

    /// The user has the list made again: every folder is counted once more, and has its place by what is
    /// known.
    pub(super) fn renew(&self) {
        let mut live = self.live();
        live.break_off(|_| true);
        live.wanted = Wanted::All;
        live.differ.clear();
        live.wake();
        if live.of.is_empty() {
            return;
        }
        live.anew = true;
        live.times += 1;
        let times = live.times;
        for folder in live.of.values_mut() {
            folder.good = false;
            folder.told = times;
        }
        if live.placed {
            live.settle();
        }
    }

    /// The list was made again and has the rows `now` in the place of `before`. What is known of its folders
    /// is as good as it was, and what was asked for goes on, but for those that are new or other ones now.
    pub(super) fn relisted(&self, before: &[Row], now: &[Row]) {
        {
            let live = self.live();
            let knows_none = live.anew || live.of.is_empty();
            if knows_none && matches!(live.wanted, Wanted::All) {
                return;
            }
        }
        let is_folder = |row: &&Row| row.kind == EntryKind::Dir;
        let before = before.iter().filter(is_folder);
        let before: HashMap<&OsStr, &Row> = before.map(|row| (&*row.name, row)).collect();
        let changed = now.iter().filter(is_folder).filter_map(|row| {
            let was = before.get(&*row.name);
            let is_changed = was.is_none_or(|was| is_another(was, row));
            is_changed.then_some((&row.name, was.is_some()))
        });
        let changed: Vec<(&OsString, bool)> = changed.collect();
        let mut live = self.live();
        for (name, was_there) in changed {
            live.again(name);
            if was_there {
                live.differ.insert(name.clone());
            }
        }
    }

    /// An order by size is chosen: every folder has its place by what is known.
    pub(super) fn settle(&self) {
        let mut live = self.live();
        let placed = live.placed;
        live.settle();
        live.placed = placed;
    }

    /// Other rows may show, or others may be counted now: those nothing good is known of are asked for.
    pub fn want_all(&self) {
        self.live().wanted = Wanted::All;
    }

    /// An item of the list changes: a folder that comes or is another than it was is counted again, and one
    /// with a new name is what it was.
    pub(super) fn follow(&self, change: &Change) {
        let mut live = self.live();
        match change {
            Change::Upsert(entry) if entry.kind == EntryKind::Dir => live.again(&entry.name),
            Change::Renamed { from, to } if to.kind == EntryKind::Dir => {
                if let Some(mut folder) = live.of.remove(from) {
                    // Whoever reads it tells of it by its old name.
                    folder.counts = false;
                    live.of.insert(to.name.clone(), folder);
                }
                live.again(&to.name);
            }
            Change::Removed(name) => {
                live.of.remove(name);
                if let Wanted::Some(names) = &mut live.wanted {
                    names.remove(name);
                }
            }
            // A file may have come in the place of a folder.
            Change::Upsert(entry) | Change::Renamed { to: entry, .. } => {
                live.of.remove(&entry.name);
            }
        }
    }

    /// Forgets the folders that are none of `rows`, once those are most of what is known.
    pub(super) fn forget_others(&self, rows: &[Row]) {
        let mut live = self.live();
        if live.of.len() > AT_ONCE.max(rows.len().saturating_mul(2)) {
            let mut kept = HashMap::with_capacity(rows.len());
            for row in rows {
                if let Some((name, folder)) = live.of.remove_entry(&row.name) {
                    kept.insert(name, folder);
                }
            }
            live.of = kept;
        }
    }

    /// Nobody tells of the folders any more: the list does not show, or they are not wanted now. They are
    /// asked for again when they are.
    pub fn let_go(&self) {
        self.live().break_off(|_| true);
    }

    /// The same for the turns that are none of `kept`.
    pub fn let_go_but(&self, kept: &[u64]) {
        self.live().break_off(|turn| !kept.contains(&turn.number));
    }

    /// The same for what is counted without being asked to.
    pub fn let_go_of_shown(&self) {
        self.live().break_off(|turn| turn.why == Why::Shown);
    }

    /// The user stops the count: what is known by now is what there is, and this list does not go on by
    /// itself.
    pub fn stop(&self) {
        let mut live = self.live();
        live.break_off(|_| true);
        live.halt = Some(Halt::ByHand);
        live.is_over();
    }

    /// Folders that were not counted may be now: they are asked for once more. A list that was stopped stays so.
    pub fn ask_again(&self) {
        self.live().ask_again();
    }

    /// The user says anew what is counted without being asked to: that goes for folders that were not counted
    /// until now, and for a list that was stopped.
    pub fn start_over(&self) {
        let mut live = self.live();
        live.ask_again();
        live.halt = None;
    }

    /// Power may not be saved any more.
    pub fn wake(&self) {
        self.live().wake();
    }
}

/// The same one, not one that knows as much.
impl PartialEq for Sums {
    fn eq(&self, other: &Sums) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Sums {}

impl fmt::Debug for Sums {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Sums").field(&self.live().of.len()).finish()
    }
}

impl fmt::Debug for ToCount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToCount")
            .field("turn", &self.turn)
            .field("rows", &self.rows.len())
            .field("why", &self.why)
            .finish_non_exhaustive()
    }
}

impl ToCount {
    /// The number of their turn.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    pub fn why(&self) -> Why {
        self.why
    }

    /// How many folders are to be looked up.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// What `desk` knows of the folders shows from now on. Those that are to be counted, in their order:
    /// what the user asks for, and what is not known for sure. Empty when there is nothing to wait for; the
    /// turn is over then.
    pub fn look_up(&self, desk: &Desk) -> Vec<VPath> {
        let changed = |row: &&Row| self.anew || self.differ.contains(&row.name);
        let changed = self.rows.iter().filter(changed);
        let changed: Vec<VPath> = changed.filter_map(|row| self.paths.of(row)).collect();
        if !changed.is_empty() {
            desk.changed(&changed);
        }
        let mut left = Vec::new();
        let mut is_known = true;
        for some in self.rows.chunks(AT_ONCE) {
            let folders = some.iter().filter_map(|row| {
                let path = self.paths.of(row)?;
                let known = desk.known(&path);
                Some((row, path, known))
            });
            let folders: Vec<_> = folders.collect();
            let mut live = self.sums.live();
            if live.turn(self.turn).is_none() {
                return Vec::new();
            }
            for (row, path, known) in folders {
                let has = live.of.get(&row.name);
                let good = has.is_some_and(|folder| folder.good);
                let knows = has.is_some_and(|folder| folder.sum.is_some());
                if let Some((sum, stale)) = known.filter(|_| !good) {
                    live.show(row.name.clone(), |folder| {
                        (folder.sum, folder.good) = (Some(sum), !stale);
                    });
                }
                is_known &= knows || known.is_some();
                if self.why == Why::Asked || !(good || known.is_some_and(|(_, stale)| !stale)) {
                    left.push(path);
                }
            }
        }
        let mut live = self.sums.live();
        if live.turn(self.turn).is_none() {
            return Vec::new();
        }
        if left.is_empty() {
            live.turns.retain(|turn| turn.number != self.turn);
        }
        if is_known && !live.placed {
            // Whatever is counted again keeps its place.
            live.is_over();
        } else if live.turns.is_empty() {
            live.is_over();
        }
        left
    }

    /// `of` folders are asked for now. `false` when nobody waits for them any more.
    pub fn begin(&self, of: usize) -> bool {
        let mut live = self.sums.live();
        let Some(turn) = live.turn(self.turn) else {
            return false;
        };
        (turn.of, turn.left) = (of, of);
        true
    }

    /// They are not counted after all. When it is because power is `spared`, they will be once it is not.
    pub fn leave(&self, spared: bool) {
        let mut live = self.sums.live();
        let turn = self.turn;
        if spared && live.halt.is_none() && live.turn(turn).is_some() {
            live.break_off(|one| one.number == turn);
            live.halt = Some(Halt::Spared);
        }
        live.turns.retain(|one| one.number != turn);
        if live.turns.is_empty() {
            live.is_over();
        }
    }
}

impl Tab {
    /// What is known of the sizes of the folders of the rows.
    pub fn sums(&self) -> &Sums {
        &self.aside.sums
    }

    /// Whether the tab has a use for the sizes of its folders: a column shows them, or the order looks at
    /// them. Some lists have none whatever they show.
    pub fn sizes_folders(&self) -> bool {
        let shows = || {
            let columns = &self.view.columns;
            columns.iter().any(|it| it.column == Column::Size)
        };
        self.deep.is_none()
            && self.disk_folder().is_some()
            && (self.view.mode == ViewMode::Details && shows() || looks_at_sizes(self.order()))
    }

    /// Whether the folders of the list can be counted at all, by whatever it shows.
    pub fn has_folders_to_count(&self) -> bool {
        self.deep.is_none() && self.disk_folder().is_some() && self.status == LoadStatus::Ready
    }

    /// Whether one of the selected rows is a folder.
    pub fn has_selected_folder(&self) -> bool {
        self.picked().folders > 0
    }

    /// Whether the bars can show: nothing that is still to come changes what they are drawn by.
    pub fn is_weighed(&self) -> bool {
        !self.sizes_folders() || self.aside.sums.weighed() > 0
    }

    /// Whether the folders have other places in the order of the view now than the rows are in, and the rows
    /// can be put there. While they are still sorted, or the order waits for something else, they cannot:
    /// whatever ends that puts them there.
    pub fn is_sized_anew(&self) -> bool {
        looks_at_sizes(self.order())
            && self.sized != self.aside.sums.settled()
            && self.sorting.is_none()
            && !self.waits_to_sort()
    }

    /// The folders to count now by themselves, when there are any: those nothing good is known of, or that
    /// changed, those of the rows `first..=last` on screen before the others. Their turn has begun.
    pub fn to_count(&self, first: usize, last: usize) -> Option<ToCount> {
        if self.status != LoadStatus::Ready || !self.sizes_folders() {
            return None;
        }
        let sums = &self.aside.sums;
        let mut live = sums.live();
        if live.halt.is_some() {
            return None;
        }
        let wanted = match &mut live.wanted {
            Wanted::Some(names) if names.is_empty() => return None,
            wanted => std::mem::replace(wanted, Wanted::Some(HashSet::new())),
        };
        let rows = self.folders_from(first, last, |row| match &wanted {
            Wanted::All => true,
            Wanted::Some(names) => names.contains(&row.name),
        });
        let names = match wanted {
            Wanted::All => {
                // All that is still to be told of is among them.
                live.break_off(|turn| turn.why == Why::Shown);
                live.wanted = Wanted::Some(HashSet::new());
                None
            }
            Wanted::Some(names) => Some(names),
        };
        if rows.is_empty() {
            if live.turns.is_empty() {
                live.is_over();
            }
            return None;
        }
        Some(self.take_turn(&mut live, rows, names, Why::Shown))
    }

    /// The folders the user asks to have counted now, those of the rows `first..=last` on screen before the
    /// others: the selected ones (`chosen`), or all of the list, which take the place of every other turn.
    /// Their turn has begun.
    pub fn to_count_for_user(&self, first: usize, last: usize, chosen: bool) -> Option<ToCount> {
        if !self.has_folders_to_count() {
            return None;
        }
        let is_asked = |row: &Row| !chosen || self.selection.is_selected(&row.name);
        let rows = self.folders_from(first, last, is_asked);
        if rows.is_empty() {
            return None;
        }
        let mut live = self.aside.sums.live();
        if !chosen {
            live.break_off(|_| true);
            live.wanted = Wanted::Some(HashSet::new());
            live.halt = None;
        }
        // What is known of them shows as what it was before.
        for row in &rows {
            if live.of.get(&row.name).is_some_and(|folder| folder.good) {
                live.show(row.name.clone(), |folder| folder.good = false);
            }
        }
        let names = chosen.then(|| rows.iter().map(|row| row.name.clone()).collect());
        Some(self.take_turn(&mut live, rows, names, Why::Asked))
    }

    /// The folders of the list that `is_wanted` tells, each once: those of the rows `first..=last` first,
    /// then the other rows, then those that only the filter of the names hides.
    fn folders_from(
        &self,
        first: usize,
        last: usize,
        is_wanted: impl Fn(&Row) -> bool,
    ) -> Vec<Row> {
        let is_wanted = |row: &&Row| row.kind == EntryKind::Dir && is_wanted(row);
        let (rows, all) = (&self.visible, &self.all);
        let end = last.saturating_add(1).min(rows.len());
        let near = rows.get(first.min(end)..end).unwrap_or_default();
        let above = rows.get(..first.min(end)).unwrap_or_default();
        let below = rows.get(end..).unwrap_or_default();
        let shown = near.iter().chain(above).chain(below);
        let mut found: Vec<Row> = shown.filter(is_wanted).cloned().collect();
        if rows.len() < all.len() {
            let shown: HashSet<*const Entry> = found.iter().map(Arc::as_ptr).collect();
            let filter = self.shown_filter();
            let hidden = all.iter().filter(|row| filter.is_visible(row));
            let hidden = hidden.filter(|row| is_wanted(row) && !shown.contains(&Arc::as_ptr(row)));
            found.extend(hidden.cloned());
        }
        found
    }

    fn take_turn(
        &self,
        live: &mut Live,
        rows: Vec<Row>,
        names: Option<HashSet<OsString>>,
        why: Why,
    ) -> ToCount {
        let number = next_generation();
        // The turn of a few that the user chose says nothing of the others.
        let (anew, differ) = if why == Why::Asked && names.is_some() {
            (false, HashSet::new())
        } else {
            let differ = std::mem::take(&mut live.differ);
            (std::mem::take(&mut live.anew), differ)
        };
        live.turns.push(Going {
            number,
            why,
            quiet: why == Why::Shown && names.is_some(),
            names,
            now: HashSet::new(),
            of: 0,
            left: 0,
            begun: false,
            looks: 0,
        });
        ToCount {
            sums: self.aside.sums.clone(),
            turn: number,
            rows,
            paths: self.paths(),
            why,
            anew,
            differ,
        }
    }

    /// The folders of the rows `first..=last` on screen that are still to be told of: they are to be
    /// counted before the others.
    pub fn waiting_on_screen(&self, first: usize, last: usize) -> Vec<VPath> {
        if last < first {
            return Vec::new();
        }
        let rows = self.visible.iter().skip(first).take(last - first + 1);
        let live = self.aside.sums.live();
        let waits = |row: &&Row| {
            let folder = live.of.get(&row.name);
            row.kind == EntryKind::Dir && folder.is_none_or(|folder| !folder.good && !folder.counts)
        };
        let rows = rows.filter(waits);
        rows.filter_map(|row| self.path_of(row)).collect()
    }

    /// Takes what was told of the folders of `turn` since the last time, which may be nothing. `false`, and no
    /// change, for a turn the tab does not wait for any more.
    pub fn counted(&mut self, turn: u64, told: Vec<Counted>) -> bool {
        match self.aside.sums.live().turn(turn) {
            Some(going) => going.looks += u32::from(going.begun),
            None => return false,
        }
        for some in told {
            let (folder, sum) = match some {
                Counted::Began(folder) => {
                    if let Some(name) = self.name_of(&folder) {
                        self.aside.sums.live().began(turn, name);
                    }
                    continue;
                }
                Counted::Done(folder, sum) => (folder, Some(sum)),
                Counted::NotCounted(folder) => (folder, None),
                Counted::Ended => {
                    let mut live = self.aside.sums.live();
                    live.turns.retain(|one| one.number != turn);
                    if live.turns.is_empty() {
                        live.is_over();
                    }
                    continue;
                }
            };
            if let Some(name) = self.name_of(&folder) {
                self.aside.sums.live().told(turn, name, sum);
            }
        }
        true
    }

    /// The items at `changed` are others than they were, or what is in them: the folders of the rows they
    /// are, or are in, are to be counted again. With `None` any of them may be.
    pub fn changed_below(&self, changed: Option<&[VPath]>) {
        if self.deep.is_some() || self.disk_folder().is_none() {
            return;
        }
        let sums = &self.aside.sums;
        let Some(changed) = changed else {
            let names: Vec<OsString> = sums.live().of.keys().cloned().collect();
            let mut live = sums.live();
            for name in &names {
                live.again(name);
            }
            return;
        };
        let mut seen: HashSet<VPath> = HashSet::new();
        for path in changed {
            let mut at = Some(path.clone());
            while let Some(path) = at {
                // Each folder is climbed from once, however many of the items are in it.
                if !seen.insert(path.clone()) {
                    break;
                }
                let parent = path.parent();
                let is_row = self.is_gathered() || parent.as_ref() == Some(&self.location);
                if is_row && let Some(name) = self.name_of(&path) {
                    let mut live = sums.live();
                    if live.of.contains_key(&name) {
                        live.again(&name);
                    }
                }
                if is_row && !self.is_gathered() {
                    break;
                }
                at = parent;
            }
        }
    }

    /// The volume at `root` is another one than that on which the folders there were counted: nothing is known of
    /// them, and they have neither a place nor a bar by a size before they are counted.
    pub fn swapped(&self, root: &VPath) {
        if self.deep.is_some() || self.disk_folder().is_none() {
            return;
        }
        let folding = NameFolding::of(Os::CURRENT);
        let sums = &self.aside.sums;
        let all = || -> Vec<OsString> { sums.live().of.keys().cloned().collect() };
        let names: Vec<OsString> = if self.is_gathered() {
            let is_there = |name: &OsString| {
                let path = crate::collections::row_path(name);
                path.is_some_and(|path| is_within(&path, root, folding))
            };
            all().into_iter().filter(is_there).collect()
        } else if is_within(&self.location, root, folding) {
            all()
        } else {
            // It may be mounted on a folder of the list.
            self.name_of(root).into_iter().collect()
        };
        let mut live = sums.live();
        for name in names {
            live.forget(name);
        }
    }

    /// Each of the items `changed` is another one than it was, and so may be all that is in it: the folders of
    /// the rows that are somewhere in one of them are to be counted again. Those that are the items, or that
    /// these are in, are for [`Tab::changed_below`].
    pub fn changed_within(&self, changed: &HashSet<VPath>) {
        if self.deep.is_some() || self.disk_folder().is_none() {
            return;
        }
        let is_within = |path: VPath| {
            let mut holders = std::iter::successors(Some(path), VPath::parent);
            holders.any(|holder| changed.contains(&holder))
        };
        if !self.is_gathered() {
            if is_within(self.location.clone()) {
                self.changed_below(None);
            }
            return;
        }
        let sums = &self.aside.sums;
        let names: Vec<OsString> = sums.live().of.keys().cloned().collect();
        // Many are in the same folders.
        let mut known: HashMap<&OsStr, bool> = HashMap::new();
        let within = names.iter().filter(|&name| {
            let folder = Path::new(name).parent().map(Path::as_os_str);
            folder.is_some_and(|folder| {
                let is = known.entry(folder);
                *is.or_insert_with(|| crate::collections::row_path(folder).is_some_and(is_within))
            })
        });
        let within: Vec<&OsString> = within.collect();
        let mut live = sums.live();
        for name in within {
            live.again(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use rf_jobs::{JobId, JobReport, JobSpec, UndoRecord};
    use rf_vfs::{Beside as _, SortBy, SortOrder, VisibilityFilter};

    use super::super::{INLINE_SORT_ROWS, LoadRequest};
    use super::*;
    use crate::counting::tests::{Memory, at, desk_of, sum, vfs_of};
    use crate::facts::{Stamp, Told};
    use crate::state::{FolderView, Moved};

    fn folder(name: &str) -> Entry {
        Entry::new(name, EntryKind::Dir)
    }

    fn file(name: &str, size: u64) -> Entry {
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = size;
        entry
    }

    fn by_size(order: SortOrder) -> SortSpec {
        SortSpec {
            primary: SortBy {
                key: SortKey::Size,
                order,
            },
            ..SortSpec::default()
        }
    }

    fn lists(request: &LoadRequest, tab: &mut Tab, entries: Vec<Entry>) {
        tab.apply_batch(request.generation, entries);
        assert!(tab.finish(request.generation, Ok(())));
    }

    /// A tab that shows `entries` of the folder `top`, in the order of their names.
    fn tab(entries: Vec<Entry>) -> Tab {
        let filter = VisibilityFilter::default();
        let (mut tab, request) = Tab::new(at("top"), SortSpec::default(), filter);
        lists(&request, &mut tab, entries);
        tab
    }

    fn nothing_known() -> Desk {
        desk_of(&vfs_of(Memory::of(&[])).0)
    }

    fn names(tab: &Tab) -> Vec<&str> {
        let names = tab.visible().iter().map(|row| row.name.to_str());
        names.map(|name| name.expect("a plain name")).collect()
    }

    fn place(name: &str) -> VPath {
        at("top").join(name).expect("a name")
    }

    /// The rows are in order by what is known, and nobody sorts them elsewhere.
    fn settle(tab: &mut Tab) {
        assert_eq!(tab.take_sort_request(), None);
    }

    /// The folders of `tab` are asked for, as `desk` knows them. The turn, and those that are left.
    fn ask(tab: &Tab, desk: &Desk) -> (u64, Vec<VPath>) {
        let asked = tab.to_count(0, 20).expect("some to count");
        let left = asked.look_up(desk);
        assert!(left.is_empty() || asked.begin(left.len()));
        (asked.turn(), left)
    }

    fn done(name: &str, bytes: u64) -> Counted {
        Counted::Done(place(name), sum(bytes, 1, 0))
    }

    fn cell(tab: &Tab, name: &str) -> Option<Cell> {
        tab.sums().of(&folder(name))
    }

    fn known(bytes: u64, stale: bool) -> Cell {
        let sum = sum(bytes, 1, 0);
        Cell::Counted { sum, stale }
    }

    #[test]
    fn the_folders_on_screen_are_counted_first() {
        let mut entries: Vec<Entry> = (0..30).map(|n| folder(&format!("{n:02}"))).collect();
        entries.extend([file("one.txt", 1), Entry::new("link", EntryKind::Symlink)]);
        let mut hidden = folder("31");
        hidden.attributes |= rf_core::Attributes::HIDDEN;
        entries.push(hidden);
        let mut tab = tab(entries);
        let desk = nothing_known();
        let asked = tab.to_count(10, 12).expect("some to count");
        let folders = asked.look_up(&desk);
        let on_screen = ["10", "11", "12"].map(place);
        assert_eq!(folders[..3], on_screen);
        // Then the others, from the top, each once. What is hidden is not counted.
        assert_eq!(folders[3..6], ["00", "01", "02"].map(place));
        assert_eq!(folders.len(), 30);
        assert!(tab.to_count(10, 12).is_none(), "they are asked for once");

        // The screen moves on: those that are still to come there go first.
        assert!(asked.begin(folders.len()));
        let turn = asked.turn();
        assert!(tab.counted(turn, vec![Counted::Began(place("20")), done("21", 5)]));
        assert_eq!(tab.waiting_on_screen(20, 22), [place("22")]);

        // The rows of a filter go before those it hides, which are counted too.
        let filter = VisibilityFilter::default();
        let (mut filtered, request) = Tab::new(at("top"), SortSpec::default(), filter);
        let entries = ["a", "b", "c1", "d1"].map(folder);
        lists(&request, &mut filtered, entries.to_vec());
        filtered.set_name_filter("1", rf_search::PatternSyntax::Loose);
        assert_eq!(names(&filtered), ["c1", "d1"]);
        let asked = filtered.to_count(0, 9).expect("some to count");
        assert_eq!(asked.look_up(&desk), ["c1", "d1", "a", "b"].map(place));

        // Hidden ones are counted once they show.
        tab.set_show_hidden(true);
        let asked = tab.to_count(0, 0).expect("some to count");
        let folders = asked.look_up(&desk);
        assert!(folders.contains(&place("31")) && !folders.contains(&place("21")));
        assert!(!tab.sums().has(turn), "all that is left is in the new turn");
    }

    #[test]
    fn the_cell_says_what_is_known() {
        let mut tab = tab(["a", "b", "c", "d"].map(folder).to_vec());
        let desk = nothing_known();
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left.len(), 4);
        // What waits says nothing, and nobody waits for it before something is read.
        assert_eq!(cell(&tab, "a"), None);
        assert_eq!(tab.sums().progress(), None);
        assert!(tab.sums().is_counting());

        let times = tab.sums().times();
        assert!(tab.counted(turn, vec![Counted::Began(place("a"))]));
        assert_eq!(cell(&tab, "a"), Some(Cell::Counting(None)));
        assert_eq!(tab.sums().progress(), None, "it may be over at once");
        for _ in 0..PATIENCE {
            assert!(tab.counted(turn, Vec::new()));
        }
        assert_eq!(tab.sums().progress(), Some((0, 4)));
        assert!(tab.sums().is_newer(&folder("a"), times));
        assert!(!tab.sums().is_newer(&folder("b"), times));

        let partial = Sum {
            unreadable: 1,
            whole: false,
            ..sum(70, 2, 0)
        };
        let told = vec![
            done("a", 1000),
            Counted::Done(place("b"), partial),
            Counted::NotCounted(place("c")),
        ];
        assert!(tab.counted(turn, told));
        assert_eq!(cell(&tab, "a"), Some(known(1000, false)));
        let left_out = Cell::Counted {
            sum: partial,
            stale: false,
        };
        assert_eq!(cell(&tab, "b"), Some(left_out));
        assert_eq!(cell(&tab, "c"), None);
        assert_eq!(tab.sums().progress(), Some((3, 4)));
        assert!(tab.counted(turn, vec![done("d", 4), Counted::Ended]));
        assert_eq!(tab.sums().progress(), None);
        assert!(!tab.sums().is_counting());
        assert!(!tab.counted(turn, vec![done("d", 5)]), "that turn is over");

        // Listed again, the old value stays, as one that may be another, until it is counted again.
        let request = tab.refresh();
        assert_eq!(cell(&tab, "a"), Some(known(1000, true)));
        lists(
            &request,
            &mut tab,
            ["a", "b", "c", "d"].map(folder).to_vec(),
        );
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left.len(), 4);
        assert!(tab.counted(turn, vec![Counted::Began(place("a"))]));
        let before = Some(sum(1000, 1, 0));
        assert_eq!(cell(&tab, "a"), Some(Cell::Counting(before)));
        assert!(tab.counted(turn, vec![done("a", 2000), Counted::NotCounted(place("d"))]));
        assert_eq!(cell(&tab, "a"), Some(known(2000, false)));
        assert_eq!(cell(&tab, "d"), Some(known(4, true)), "nobody knows better");

        // In another folder nothing is known of these.
        let sums = tab.sums().clone();
        tab.navigate(at("elsewhere"));
        assert_ne!(*tab.sums(), sums);
        assert_eq!(cell(&tab, "a"), None);
    }

    #[test]
    fn the_order_by_size_changes_once() {
        let entries = || {
            let mut entries = ["a", "b", "c"].map(folder).to_vec();
            entries.push(file("z.txt", 7));
            entries
        };
        let mut tab = tab(entries());
        let desk = nothing_known();
        tab.set_view(FolderView::sorted(by_size(SortOrder::Descending)));
        settle(&mut tab);
        let (turn, _) = ask(&tab, &desk);
        assert_eq!(names(&tab), ["a", "b", "c", "z.txt"]);
        for (name, bytes) in [("a", 10), ("b", 30)] {
            assert!(tab.counted(turn, vec![done(name, bytes)]));
            assert!(!tab.is_sized_anew());
            settle(&mut tab);
            assert_eq!(names(&tab), ["a", "b", "c", "z.txt"], "nothing moves");
        }
        assert!(tab.counted(turn, vec![Counted::NotCounted(place("c")), Counted::Ended]));
        assert!(tab.is_sized_anew());
        settle(&mut tab);
        assert!(!tab.is_sized_anew());
        // The one that is not known is last, whichever way.
        assert_eq!(names(&tab), ["b", "a", "c", "z.txt"]);

        // One that is counted again later stays where it is, until the user orders the list.
        let generation = tab.generation();
        assert!(tab.apply_changes(generation, vec![Change::Upsert(folder("a"))]));
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [place("a")]);
        assert!(tab.counted(turn, vec![Counted::Began(place("a")), done("a", 90)]));
        assert_eq!(tab.sums().progress(), None, "nobody waits for it");
        assert!(tab.counted(turn, vec![Counted::Ended]));
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "a", "c", "z.txt"]);
        tab.set_sort(SortKey::Size);
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "a", "c", "z.txt"], "smallest first now");
        tab.set_sort(SortKey::Size);
        assert_eq!(names(&tab), ["a", "b", "c", "z.txt"]);

        // Made again, the list comes in the order of what is known, and keeps that.
        let request = tab.refresh();
        assert_eq!(request.aside.folder_size(&folder("a")), Some(90));
        lists(&request, &mut tab, entries());
        let (turn, _) = ask(&tab, &desk);
        let told = vec![done("a", 1), done("b", 2), done("c", 3), Counted::Ended];
        assert!(tab.counted(turn, told));
        settle(&mut tab);
        assert_eq!(names(&tab), ["a", "b", "c", "z.txt"]);
        // A folder that is renamed is as large as it was.
        let change = Change::Renamed {
            from: "b".into(),
            to: folder("bb"),
        };
        let generation = tab.generation();
        assert!(tab.apply_changes(generation, vec![change]));
        assert_eq!(cell(&tab, "bb"), Some(known(2, true)));
        assert_eq!(names(&tab), ["a", "bb", "c", "z.txt"]);
    }

    #[test]
    fn a_long_list_is_sorted_by_size_by_a_worker() {
        let count = INLINE_SORT_ROWS + 1;
        let mut tab = tab((0..count).map(|n| folder(&format!("{n:05}"))).collect());
        let view = FolderView::sorted(by_size(SortOrder::Descending));
        tab.set_view(view);
        let request = tab.take_sort_request().expect("the worker sorts");
        assert!(tab.apply_sort(request.run()));
        let (turn, left) = ask(&tab, &nothing_known());
        assert_eq!(left.len(), count);
        let told = left.into_iter().zip(0..);
        let told = told.map(|(path, n)| Counted::Done(path, sum(n, 1, 0)));
        assert!(tab.counted(turn, told.collect()));
        assert_eq!(tab.take_sort_request(), None);
        assert!(tab.counted(turn, vec![Counted::Ended]));
        assert!(tab.is_sized_anew());
        let request = tab.take_sort_request().expect("the worker sorts");
        assert!(!tab.is_sized_anew(), "it is under way");
        assert_eq!(tab.take_sort_request(), None);
        assert!(tab.apply_sort(request.run()));
        assert_eq!(tab.take_sort_request(), None);
        assert_eq!(names(&tab)[..2], ["02000", "01999"]);
    }

    #[test]
    fn what_was_counted_before_shows_and_has_its_place_at_once() {
        let (vfs, _) = vfs_of(Memory::of(&[("top/a/1", 10), ("top/b/2", 20)]));
        let desk = desk_of(&vfs);
        all_told(&desk, ["a", "b"].map(place).to_vec(), Why::Asked);

        let mut tab = tab(["a", "b"].map(folder).to_vec());
        tab.set_view(FolderView::sorted(by_size(SortOrder::Descending)));
        settle(&mut tab);
        assert!(!tab.is_weighed());
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [], "all of it is good still");
        assert!(!tab.sums().has(turn) && tab.is_weighed());
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "a"]);
        assert_eq!(cell(&tab, "a"), Some(known(10, false)));

        // What has changed since has its place by what it was.
        desk.touched(&[place("a")]);
        let (mut again, request) = Tab::new(
            at("top"),
            by_size(SortOrder::Ascending),
            VisibilityFilter::default(),
        );
        lists(&request, &mut again, ["b", "a"].map(folder).to_vec());
        let (_, left) = ask(&again, &desk);
        assert_eq!(left, [place("a")]);
        assert!(again.is_weighed());
        settle(&mut again);
        assert_eq!(names(&again), ["a", "b"]);
        assert_eq!(cell(&again, "a"), Some(known(10, true)));

        // The user has the list made again: nothing that is known is good any more, here and elsewhere.
        let request = tab.refresh();
        lists(&request, &mut tab, ["a", "b"].map(folder).to_vec());
        assert_eq!(ask(&tab, &desk).1, ["b", "a"].map(place));
        assert_eq!(cell(&tab, "b"), Some(known(20, true)));
        assert_eq!(desk.known(&place("b")), Some((sum(20, 1, 0), true)));
    }

    /// All that `desk` tells of `folders`, in order.
    fn all_told(desk: &Desk, folders: Vec<VPath>, why: Why) -> Vec<Counted> {
        let (tell, told) = std::sync::mpsc::channel();
        let tell = Mutex::new(tell);
        let turn = desk.ask(folders, why, move |one| {
            let _ = tell.lock().expect("one teller").send(one);
        });
        let mut all = Vec::new();
        while all.last() != Some(&Counted::Ended) {
            all.push(told.recv().expect("something is told"));
        }
        drop(turn);
        all
    }

    #[test]
    fn a_server_is_counted_only_when_asked() {
        let (vfs, _) = vfs_of(Memory::of(&[("server/a/1", 10), ("server/b/2", 20)]));
        let desk = desk_of(&vfs);
        let filter = VisibilityFilter::default();
        let (mut tab, request) = Tab::new(at("server"), SortSpec::default(), filter);
        lists(&request, &mut tab, ["a", "b"].map(folder).to_vec());
        let asked = tab.to_count(0, 9).expect("some to count");
        let left = asked.look_up(&desk);
        assert!(asked.begin(left.len()));
        let told = all_told(&desk, left, asked.why());
        assert!(tab.counted(asked.turn(), told));
        assert_eq!([cell(&tab, "a"), cell(&tab, "b")], [None, None]);
        assert!(!tab.sums().is_counting() && tab.is_weighed());
        assert!(tab.to_count(0, 9).is_none(), "it is not asked for again");
        // Once the setting says so it is, in a list that shows already too.
        tab.sums().start_over();
        let asked = tab.to_count(0, 9).expect("some to count");
        assert_eq!(asked.look_up(&desk).len(), 2);
        tab.sums().let_go();

        // The user asks for it.
        let asked = tab.to_count_for_user(0, 9, false).expect("some to count");
        let left = asked.look_up(&desk);
        assert!(asked.begin(left.len()));
        let told = all_told(&desk, left, asked.why());
        assert!(tab.counted(asked.turn(), told));
        assert_eq!(cell(&tab, "a"), Some(known(10, false)));
        assert_eq!(cell(&tab, "b"), Some(known(20, false)));
    }

    #[test]
    fn what_was_left_out_is_asked_for_again_once_it_can_be_counted() {
        let mut tab = tab(["a", "b", "c"].map(folder).to_vec());
        let desk = nothing_known();
        let (turn, _) = ask(&tab, &desk);
        // Their disk is to go: what was being read there, and what waited, is left.
        let left_out = |name: &str| Counted::NotCounted(place(name));
        let told = vec![
            done("c", 3),
            Counted::Began(place("a")),
            left_out("a"),
            left_out("b"),
            Counted::Ended,
        ];
        assert!(tab.counted(turn, told));
        assert!(tab.to_count(0, 9).is_none());
        // It stays.
        tab.sums().ask_again();
        let (_, left) = ask(&tab, &desk);
        assert_eq!(left, ["a", "b"].map(place));

        // What the user asked for is left too, and the list hears of that only after the disk stays.
        let asked = tab.to_count_for_user(0, 9, false).expect("some to count");
        let left = asked.look_up(&desk);
        assert!(asked.begin(left.len()));
        tab.sums().ask_again();
        let told = vec![left_out("a"), left_out("b"), left_out("c"), Counted::Ended];
        assert!(tab.counted(asked.turn(), told));
        assert_eq!(cell(&tab, "c"), Some(known(3, true)));
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, ["a", "b", "c"].map(place));
        // Those that are left once more are not asked for without end.
        let told = vec![left_out("a"), left_out("b"), left_out("c"), Counted::Ended];
        assert!(tab.counted(turn, told));
        assert!(tab.to_count(0, 9).is_none());

        // The user stopped it: that stays so.
        tab.sums().stop();
        tab.sums().ask_again();
        assert!(tab.to_count(0, 9).is_none());
    }

    #[test]
    fn a_change_elsewhere_makes_the_folder_stale() {
        let mut tab = tab(["a", "b", "c", "d"].map(folder).to_vec());
        let desk = nothing_known();
        let (turn, _) = ask(&tab, &desk);
        let told = ["a", "b", "c"].map(|name| done(name, 10));
        assert!(tab.counted(turn, told.to_vec()));
        assert!(tab.counted(turn, vec![Counted::Ended]));
        assert!(tab.to_count(0, 9).is_none());

        // The watch tells of the folders in the list, and a job of what is anywhere in them.
        let generation = tab.generation();
        let changes = vec![Change::Upsert(folder("a")), Change::Upsert(folder("new"))];
        assert!(tab.apply_changes(generation, changes));
        let deep = place("b").join("deep").expect("a name");
        let more = deep.join("more").expect("a name");
        tab.changed_below(Some(&[more, deep, at("other"), at("top")]));
        assert_eq!(cell(&tab, "a"), Some(known(10, true)));
        assert_eq!(cell(&tab, "b"), Some(known(10, true)));
        assert_eq!(cell(&tab, "c"), Some(known(10, false)));
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, ["a", "b", "new"].map(place));

        // One that changes while it waits is counted by then. One that changes while it is read is counted
        // once more.
        tab.changed_below(Some(&[place("a")]));
        assert!(tab.to_count(0, 9).is_none());
        assert!(tab.counted(turn, vec![Counted::Began(place("a"))]));
        tab.changed_below(Some(&[place("a")]));
        assert!(tab.counted(turn, vec![done("a", 11)]));
        assert_eq!(cell(&tab, "a"), Some(known(11, true)));
        let (second, left) = ask(&tab, &desk);
        assert_eq!(left, [place("a")]);
        assert!(tab.counted(turn, vec![done("b", 1), done("new", 1), Counted::Ended]));
        assert!(tab.counted(second, vec![done("a", 12), Counted::Ended]));
        assert_eq!(cell(&tab, "a"), Some(known(12, false)));

        // Too many changes to look through: all that was told of is asked for again.
        tab.changed_below(None);
        let (_, left) = ask(&tab, &desk);
        assert_eq!(left.len(), 4);

        // The rows of a list of items of many places are whole paths.
        for gathered in gathered_lists() {
            let (mut tab, request) =
                Tab::new(gathered, SortSpec::default(), VisibilityFilter::default());
            let rows = ["x", "y"].map(|name| {
                let name = crate::collections::row_name(&place(name));
                Entry::new(name, EntryKind::Dir)
            });
            lists(&request, &mut tab, rows.to_vec());
            let (turn, left) = ask(&tab, &desk);
            assert_eq!(left, ["x", "y"].map(place));
            assert!(tab.counted(turn, vec![done("x", 1), done("y", 2), Counted::Ended]));
            tab.changed_below(Some(&[place("x").join("in").expect("a name")]));
            let (_, left) = ask(&tab, &desk);
            assert_eq!(left, [place("x")]);
        }
    }

    /// The lists of items of many places: a collection, and all that wears a label or a tag.
    fn gathered_lists() -> [VPath; 3] {
        use crate::stickers::{Label, Tag, Wears};
        let tag = Tag::read("trip").expect("a tag");
        [
            crate::collections::collection_path("one"),
            crate::gathered::wearing_path(&Wears::Label(Label::Red)),
            crate::gathered::wearing_path(&Wears::Tag(tag)),
        ]
    }

    /// A folder of a disk that is not there has no address: nothing is asked of it, and what is asked of the
    /// others ends.
    #[test]
    fn a_folder_of_an_absent_disk_is_not_counted() {
        let [_, label, _] = gathered_lists();
        let (mut tab, request) = Tab::new(label, SortSpec::default(), VisibilityFilter::default());
        let away = crate::gathered::away_name("stick", Path::new("/top/away"));
        let here = crate::collections::row_name(&place("x"));
        let rows = [away.clone(), here].map(|name| Entry::new(name, EntryKind::Dir));
        lists(&request, &mut tab, rows.to_vec());
        let desk = nothing_known();
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [place("x")]);
        assert!(tab.counted(turn, vec![done("x", 1), Counted::Ended]));
        assert!(tab.to_count(0, 9).is_none());
        tab.changed_below(None);
        assert_eq!(ask(&tab, &desk).1, [place("x")]);
    }

    /// A job that merges a folder into one that was there changes what is anywhere below that.
    #[test]
    fn what_is_in_a_changed_folder_is_counted_again() {
        let mut tab = tab(["a", "b"].map(folder).to_vec());
        let desk = nothing_known();
        let (turn, _) = ask(&tab, &desk);
        assert!(tab.counted(turn, vec![done("a", 1), done("b", 2), Counted::Ended]));
        let within = |tab: &Tab, changed: VPath| tab.changed_within(&HashSet::from([changed]));
        // What is beside the list, or in it, says nothing of what is in the other folders of it.
        within(&tab, at("other"));
        within(&tab, place("a").join("in").expect("a name"));
        assert!(tab.to_count(0, 9).is_none());
        within(&tab, at("top"));
        assert_eq!(cell(&tab, "a"), Some(known(1, true)));
        assert_eq!(ask(&tab, &desk).1, ["a", "b"].map(place));

        // The others have items of many folders.
        for gathered in gathered_lists() {
            let (mut tab, request) =
                Tab::new(gathered, SortSpec::default(), VisibilityFilter::default());
            let rows = ["x", "y/in"].map(|way| {
                let way = way.split('/');
                let item = way.fold(at("top"), |item, name| item.join(name).expect("a name"));
                Entry::new(crate::collections::row_name(&item), EntryKind::Dir)
            });
            lists(&request, &mut tab, rows.to_vec());
            let (turn, left) = ask(&tab, &desk);
            let told = left
                .iter()
                .map(|one| Counted::Done(one.clone(), sum(1, 1, 0)));
            assert!(tab.counted(turn, told.chain([Counted::Ended]).collect()));
            within(&tab, place("y"));
            assert_eq!(ask(&tab, &desk).1, [left[1].clone()]);
        }
    }

    /// The next disk has the letter of the one before, and maybe folders of the same names.
    #[test]
    fn nothing_is_left_of_what_was_counted_on_the_disk_before() {
        let mut tab = tab(["a", "b"].map(folder).to_vec());
        tab.set_view(FolderView::sorted(by_size(SortOrder::Ascending)));
        settle(&mut tab);
        let desk = nothing_known();
        let (turn, _) = ask(&tab, &desk);
        assert!(tab.counted(turn, vec![done("a", 1), done("b", 2), Counted::Ended]));
        settle(&mut tab);
        assert_eq!(names(&tab), ["a", "b"]);

        tab.swapped(&at("other"));
        assert!(tab.to_count(0, 9).is_none());
        // One that is mounted on a folder of the list.
        let weighed = tab.sums().weighed();
        tab.swapped(&place("b"));
        assert_eq!(cell(&tab, "a"), Some(known(1, false)));
        assert_eq!(cell(&tab, "b"), None);
        assert_ne!(tab.sums().weighed(), weighed, "its bar goes");
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [place("b")]);
        assert!(tab.counted(turn, vec![done("b", 3), Counted::Ended]));

        // The one the list is on.
        let times = tab.sums().times();
        tab.swapped(&at("top"));
        for name in ["a", "b"] {
            assert_eq!(cell(&tab, name), None, "{name}");
            assert_eq!(tab.sums().placed(&folder(name)), None, "{name}");
            assert!(tab.sums().is_newer(&folder(name), times), "{name}");
        }
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, ["a", "b"].map(place));
        // They have their places by what this disk has.
        assert!(tab.counted(turn, vec![done("a", 9), done("b", 2), Counted::Ended]));
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "a"]);

        for gathered in gathered_lists() {
            let (mut tab, request) =
                Tab::new(gathered, SortSpec::default(), VisibilityFilter::default());
            let (here, there) = (place("x"), place("y").join("in").expect("a name"));
            let rows = [&here, &there].map(crate::collections::row_name);
            let rows = rows.map(|name| Entry::new(name, EntryKind::Dir));
            lists(&request, &mut tab, rows.to_vec());
            let (turn, left) = ask(&tab, &desk);
            let told = left
                .iter()
                .map(|one| Counted::Done(one.clone(), sum(1, 1, 0)));
            assert!(tab.counted(turn, told.chain([Counted::Ended]).collect()));
            tab.swapped(&place("y"));
            let cells = rows.each_ref().map(|row| tab.sums().of(row));
            assert_eq!(cells, [Some(known(1, false)), None]);
            assert_eq!(ask(&tab, &desk).1, [there]);
        }
    }

    /// The folder `name` as it was changed last `seconds` after the start of time.
    fn changed_at(name: &str, seconds: u64) -> Entry {
        let mut entry = folder(name);
        entry.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
        entry
    }

    /// The app lists a collection again each time the window comes to the front, and a folder whose watch has
    /// lost track of it.
    #[test]
    fn a_list_the_app_makes_again_keeps_what_is_known_and_its_order() {
        let (vfs, _) = vfs_of(Memory::of(&[
            ("top/a/1", 10),
            ("top/b/2", 30),
            ("top/c/3", 20),
        ]));
        let desk = desk_of(&vfs);
        all_told(&desk, ["a", "b", "c"].map(place).to_vec(), Why::Asked);
        let entries = || ["a", "b", "c"].map(|name| changed_at(name, 1)).to_vec();
        let mut tab = tab(entries());
        tab.set_view(FolderView::sorted(by_size(SortOrder::Descending)));
        settle(&mut tab);
        assert_eq!(ask(&tab, &desk).1, []);
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "c", "a"]);
        // One that was counted again since has kept its place.
        tab.changed_below(Some(&[place("a")]));
        desk.changed(&[place("a")]);
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [place("a")]);
        assert!(tab.counted(turn, vec![done("a", 90), Counted::Ended]));

        let request = tab.reload();
        assert_eq!(cell(&tab, "a"), Some(known(90, false)), "nothing is dim");
        lists(&request, &mut tab, entries());
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "c", "a"], "nothing moves");
        assert!(tab.to_count(0, 9).is_none(), "nothing is counted again");

        // But for what is new in it, or has changed since.
        let request = tab.reload();
        let mut now = entries();
        now[1] = changed_at("b", 2);
        now.push(folder("d"));
        lists(&request, &mut tab, now);
        settle(&mut tab);
        assert_eq!(names(&tab), ["b", "c", "a", "d"]);
        assert_eq!(cell(&tab, "b"), Some(known(30, true)));
        assert_eq!(cell(&tab, "c"), Some(known(20, false)));
        assert_eq!(ask(&tab, &desk).1, ["b", "d"].map(place));
        // The desk, which was told of no change, does not take the old size for a good one.
        let stale = |name| desk.known(&place(name)).expect("it was counted").1;
        assert!(stale("b") && !stale("c"));
    }

    #[test]
    fn what_was_asked_for_goes_on_when_the_app_makes_the_list_again() {
        let entries = || ["a", "b"].map(folder).to_vec();
        let mut tab = tab(entries());
        let desk = nothing_known();
        let asks = |tab: &Tab| {
            let asked = tab.to_count_for_user(0, 9, false).expect("some to count");
            let left = asked.look_up(&desk);
            assert!(asked.begin(left.len()));
            asked.turn()
        };
        let turn = asks(&tab);
        assert!(tab.counted(turn, vec![Counted::Began(place("a"))]));
        let request = tab.reload();
        assert!(tab.counted(turn, vec![done("a", 1)]), "told meanwhile");
        lists(&request, &mut tab, entries());
        assert_eq!(tab.sums().progress(), Some((1, 2)));
        assert!(
            tab.to_count(0, 9).is_none(),
            "nobody else is asked for them"
        );
        assert!(tab.counted(turn, vec![done("b", 2), Counted::Ended]));
        assert_eq!(cell(&tab, "a"), Some(known(1, false)));
        assert_eq!(cell(&tab, "b"), Some(known(2, false)));

        // The user has the list made again: all of it is looked at anew.
        let turn = asks(&tab);
        tab.refresh();
        assert!(!tab.sums().has(turn));
    }

    /// What the desk was not told of yet is not lost when the user has one folder counted first.
    #[test]
    fn a_folder_counted_first_leaves_the_others_to_be_counted_anew() {
        let (vfs, _) = vfs_of(Memory::of(&[("top/a/1", 10), ("top/b/2", 30)]));
        let desk = desk_of(&vfs);
        all_told(&desk, ["a", "b"].map(place).to_vec(), Why::Asked);
        let mut tab = tab(["a", "b"].map(folder).to_vec());
        assert_eq!(ask(&tab, &desk).1, []);
        let request = tab.refresh();
        lists(&request, &mut tab, ["a", "b"].map(folder).to_vec());
        let (selection, rows) = tab.selection_mut();
        selection.click(0, rows);
        let asked = tab.to_count_for_user(0, 9, true).expect("one to count");
        assert_eq!(asked.look_up(&desk), [place("a")]);
        assert!(asked.begin(1));
        assert!(tab.counted(asked.turn(), vec![done("a", 10), Counted::Ended]));
        assert_eq!(ask(&tab, &desk).1, [place("b")]);
    }

    /// What is told of a folder is told by its path, and is not for the tab once its own folder has another.
    #[test]
    fn a_folder_with_another_path_is_asked_for_by_that() {
        let mut tab = tab(["a", "b"].map(folder).to_vec());
        let desk = nothing_known();
        let (turn, _) = ask(&tab, &desk);
        assert!(tab.counted(turn, vec![done("a", 1), Counted::Began(place("b"))]));
        let (from, to) = (at("top"), at("now"));
        let spec = JobSpec::Rename {
            from: from.clone(),
            to: to.clone(),
        };
        let mut report = JobReport::new(JobId(1), &spec);
        report.undo = Some(UndoRecord::Renamed {
            from: from.clone(),
            to: to.clone(),
        });
        let moved = Moved::items(&report, [&from].into_iter());
        let request = tab.follow(&moved).expect("it is listed there");
        assert!(!tab.sums().has(turn));
        assert_eq!(cell(&tab, "b"), None, "nobody reads it any more");
        lists(&request, &mut tab, ["a", "b"].map(folder).to_vec());
        // The one that was counted is what it was.
        assert_eq!(ask(&tab, &desk).1, [to.join("b").expect("a name")]);
    }

    #[test]
    fn a_folder_renamed_while_it_is_read_does_not_count_for_ever() {
        let mut tab = tab(["a", "b"].map(folder).to_vec());
        let asked = tab.to_count_for_user(0, 9, false).expect("some to count");
        assert!(asked.begin(asked.look_up(&nothing_known()).len()));
        let turn = asked.turn();
        assert!(tab.counted(turn, vec![Counted::Began(place("a"))]));
        let change = Change::Renamed {
            from: "a".into(),
            to: folder("aa"),
        };
        let generation = tab.generation();
        assert!(tab.apply_changes(generation, vec![change]));
        assert_eq!(cell(&tab, "aa"), None, "nobody reads it by that name");
        // It is not there any more under the old one.
        let told = vec![
            Counted::NotCounted(place("a")),
            done("b", 1),
            Counted::Ended,
        ];
        assert!(tab.counted(turn, told));
        assert_eq!(cell(&tab, "aa"), None);
        assert!(!tab.sums().is_counting());
        // It waits to be counted by its new name.
        assert_eq!(ask(&tab, &nothing_known()).1, [place("aa")]);
    }

    /// The window looks for an order that can be made now: it would do so all the time.
    #[test]
    fn an_order_by_size_that_waits_for_more_cannot_be_made_yet() {
        let song = file("z.mp3", 7);
        let mut tab = tab(vec![folder("a"), folder("b"), song.clone()]);
        let order = SortSpec {
            secondary: Some(SortBy {
                key: SortKey::Length,
                order: SortOrder::Ascending,
            }),
            ..by_size(SortOrder::Descending)
        };
        tab.set_view(FolderView::sorted(order));
        settle(&mut tab);
        assert_eq!(tab.reading(), Some((0, 1)));
        let (turn, _) = ask(&tab, &nothing_known());
        assert!(tab.counted(turn, vec![done("a", 1), done("b", 2), Counted::Ended]));
        assert!(!tab.is_sized_anew(), "a file is still to be read");
        settle(&mut tab);
        assert_eq!(names(&tab), ["a", "b", "z.mp3"]);
        let told = Told {
            name: song.name.clone(),
            stamp: Stamp::of(&song),
            facts: Arc::default(),
        };
        let generation = tab.generation();
        assert!(tab.learn(generation, vec![told]));
        assert!(tab.is_sized_anew());
        settle(&mut tab);
        assert!(!tab.is_sized_anew());
        assert_eq!(names(&tab), ["b", "a", "z.mp3"]);

        // So it is while a worker still sorts a long list by what was known before.
        let count = INLINE_SORT_ROWS + 1;
        let mut tab = tests::tab((0..count).map(|n| folder(&format!("{n:05}"))).collect());
        tab.set_view(FolderView::sorted(by_size(SortOrder::Descending)));
        let request = tab.take_sort_request().expect("the worker sorts");
        let (turn, left) = ask(&tab, &nothing_known());
        let told = left.into_iter().zip(0..);
        let told = told.map(|(path, n)| Counted::Done(path, sum(n, 1, 0)));
        assert!(tab.counted(turn, told.chain([Counted::Ended]).collect()));
        assert!(!tab.is_sized_anew(), "it is not back yet");
        assert!(tab.apply_sort(request.run()));
        assert!(tab.is_sized_anew());
        let request = tab.take_sort_request().expect("the worker sorts");
        assert!(tab.apply_sort(request.run()));
        assert_eq!(names(&tab)[..2], ["02000", "01999"]);
    }

    #[test]
    fn stopped_by_hand_it_does_not_start_again_here() {
        let entries = || ["a", "b", "c"].map(folder).to_vec();
        let mut tab = tab(entries());
        let desk = nothing_known();
        tab.set_view(FolderView::sorted(by_size(SortOrder::Descending)));
        settle(&mut tab);
        let (turn, _) = ask(&tab, &desk);
        assert!(tab.counted(turn, vec![done("c", 5), Counted::Began(place("a"))]));
        tab.sums().stop();
        // What is known is what there is: the rows and the bars go by it.
        assert!(!tab.sums().is_counting() && tab.is_weighed());
        assert_eq!(cell(&tab, "a"), None, "nobody reads it any more");
        settle(&mut tab);
        assert_eq!(names(&tab), ["c", "a", "b"]);
        assert!(!tab.counted(turn, vec![done("a", 6)]));
        assert!(tab.to_count(0, 9).is_none());
        let request = tab.refresh();
        lists(&request, &mut tab, entries());
        assert!(tab.to_count(0, 9).is_none(), "not after it is listed again");

        // The user can still ask for some of them, and for all, which ends it.
        let (selection, rows) = tab.selection_mut();
        selection.click(1, rows);
        let asked = tab.to_count_for_user(0, 9, true).expect("one to count");
        assert_eq!(
            (asked.why(), asked.look_up(&desk)),
            (Why::Asked, vec![place("a")])
        );
        assert!(tab.to_count(0, 9).is_none());
        let asked = tab.to_count_for_user(0, 9, false).expect("some to count");
        assert_eq!(asked.look_up(&desk).len(), 3, "what is known too");
        assert!(asked.begin(3));
        assert!(tab.counted(asked.turn(), vec![Counted::Ended]));
        let generation = tab.generation();
        assert!(tab.apply_changes(generation, vec![Change::Upsert(folder("a"))]));
        assert!(tab.to_count(0, 9).is_some());

        // Elsewhere it goes on as before.
        tab.sums().stop();
        let request = tab.navigate(at("elsewhere"));
        lists(&request, &mut tab, entries());
        assert!(tab.to_count(0, 9).is_some());
    }

    #[test]
    fn what_nobody_tells_of_any_more_is_asked_for_again() {
        let mut tab = tab(["a", "b"].map(folder).to_vec());
        let desk = nothing_known();
        let (turn, _) = ask(&tab, &desk);
        assert!(tab.counted(turn, vec![done("a", 5), Counted::Began(place("b"))]));
        tab.sums().let_go();
        assert_eq!(cell(&tab, "b"), None);
        assert!(!tab.is_weighed(), "the list is not through yet");
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [place("b")]);

        // A tab that came from another window is told nothing of what was asked for there.
        tab.sums().let_go_but(&[turn]);
        assert!(tab.sums().has(turn));
        tab.sums().let_go_but(&[]);
        assert!(!tab.sums().has(turn));
        let (turn, left) = ask(&tab, &desk);
        assert_eq!(left, [place("b")]);

        // While power is saved nothing is, until somebody looks again.
        tab.sums().let_go();
        assert!(!tab.sums().has(turn));
        let asked = tab.to_count(0, 9).expect("some to count");
        asked.look_up(&desk);
        asked.leave(true);
        assert!(tab.is_weighed(), "nothing more comes");
        assert!(tab.to_count(0, 9).is_none());
        tab.sums().wake();
        assert_eq!(ask(&tab, &desk).1, [place("b")]);
    }

    #[test]
    fn some_lists_are_not_counted() {
        let filter = VisibilityFilter::default;
        let mut shown = tab(vec![folder("a")]);
        assert!(shown.sizes_folders());
        // Without the column, and in the other views, only an order by it needs it.
        let mut view = FolderView::sorted(SortSpec::default());
        view.columns.retain(|it| it.column != Column::Size);
        shown.set_view(view.clone());
        assert!(!shown.sizes_folders() && shown.is_weighed());
        assert!(shown.to_count(0, 9).is_none());
        view.sort = by_size(SortOrder::Ascending);
        shown.set_view(view.clone());
        assert!(shown.sizes_folders());
        view.columns = FolderView::default().columns;
        view.sort = SortSpec::default();
        view.mode = ViewMode::LargeIcons;
        shown.set_view(view);
        assert!(!shown.sizes_folders());

        for place in ["shell://trash", "shell://computer"] {
            let place = VPath::parse(place).expect("a place");
            let (mut tab, request) = Tab::new(place, SortSpec::default(), filter());
            lists(&request, &mut tab, vec![folder("a")]);
            assert!(!tab.sizes_folders() && tab.is_weighed());
            assert!(tab.to_count(0, 9).is_none());
            assert!(tab.to_count_for_user(0, 9, false).is_none());
        }

        // A list that is not there yet waits.
        let (tab, _) = Tab::new(at("top"), SortSpec::default(), filter());
        assert!(tab.to_count(0, 9).is_none() && !tab.is_weighed());
        // One without folders has its bars at once.
        let tab = tests::tab(vec![file("a", 1)]);
        assert!(tab.to_count(0, 9).is_none() && tab.is_weighed());
    }

    #[test]
    fn the_largest_is_one_of_which_all_was_counted() {
        let mut tab = tab(["a", "b", "c"].map(folder).to_vec());
        let (turn, _) = ask(&tab, &nothing_known());
        let partial = Sum {
            whole: false,
            ..sum(900, 2, 0)
        };
        let told = vec![
            done("a", 10),
            Counted::Done(place("b"), partial),
            done("c", 30),
        ];
        assert!(tab.counted(turn, told));
        let sums = tab.sums().clone();
        assert_eq!((sums.weighed(), sums.largest(tab.visible().iter())), (0, 0));
        assert_eq!(
            sums.weight(&folder("a")),
            None,
            "the others are still to come"
        );
        assert!(tab.counted(turn, vec![Counted::Ended]));
        assert_eq!(
            (sums.weighed(), sums.largest(tab.visible().iter())),
            (1, 30)
        );
        assert_eq!(sums.weight(&folder("b")), Some(900));
        assert_eq!(
            sums.largest(tab.visible()[..1].iter()),
            10,
            "of the rows that show"
        );
    }
}
