//! What the app keeps of a folder goes on under its new name when a job of the app renames it (a
//! rename, the joining of split names, and the undo and the redo of both): the tabs in the folder and
//! below it stay where they are, and so do the places Back and Forward lead to, the closed tabs, the
//! favorites, the recent folders and targets, and the folders' views.
//!
//! A watch tells of a folder that went away, and not where to. When it does so before the job has
//! ended, the tab has left for a folder above by then ([`AppState::found_existing`]); it is noted, and
//! comes back when the job says where the folder is.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use rf_core::VPath;
use rf_jobs::{
    JobId, JobReport, JobSpec, MovedItem, TransferItem, TransferMode, TransferSpec, UndoRecord,
};

use super::{AppState, Effect};
use crate::history::Way;
use crate::pane::Pane;
use crate::path_key::{any_holder, keys_of_holders, path_key};

/// A tab that left a folder which was not there any more, while a job ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Left {
    /// The tab, by its id.
    tab: u64,
    folder: VPath,
    /// Where it went.
    went: VPath,
    /// The jobs that ran then and have not ended: one of them may have renamed the folder.
    jobs: Vec<JobId>,
}

/// Where places are now, by where they were before a job gave folders other names, or moved items: those
/// that the job has moved.
#[derive(Debug, Default)]
pub(crate) struct Moved {
    now: HashMap<VPath, VPath>,
    /// Those of them that are folders whose items went into a folder that was there already.
    merged: HashSet<VPath>,
    /// Those of them that an earlier run of the job has moved, or a folder that they were in, and where this
    /// run alone has moved what it found there.
    earlier: HashMap<VPath, Option<VPath>>,
}

impl Moved {
    /// Where `places` are after `renames`, done in that order.
    ///
    /// The renames can be very many, and so can the places be (the items of collections). Most have to do
    /// with none of the others: the work is what looking up each once takes, and each move of a place.
    fn by<'a>(renames: &[(&VPath, &VPath)], places: impl Iterator<Item = &'a VPath>) -> Moved {
        let sources: Vec<Cow<'_, str>> = renames.iter().map(|(from, _)| path_key(from)).collect();
        // Which rename each of them is of; `None` for one that is of several.
        let mut renamed: HashMap<&str, Option<usize>> = HashMap::with_capacity(sources.len());
        for (number, key) in sources.iter().enumerate() {
            let of_several = |one: &mut Option<usize>| *one = None;
            let one = renamed.entry(key).and_modify(of_several);
            one.or_insert(Some(number));
        }
        let mut moved = HashMap::new();
        let mut now: Vec<(VPath, VPath)> = Vec::new();
        for place in places {
            match by_one(place, renames, &renamed) {
                ByOne::None => {}
                ByOne::To(there) => {
                    moved.insert(place.clone(), there);
                }
                ByOne::Several => now.push((place.clone(), place.clone())),
            }
        }
        // The places at and below each path, by their numbers, and some that have left it since.
        let mut below: HashMap<String, Vec<usize>> = HashMap::new();
        for (number, (_, place)) in now.iter().enumerate() {
            for key in keys_of_holders(place) {
                below.entry(key).or_default().push(number);
            }
        }
        for (key, (from, to)) in sources.iter().zip(renames) {
            let Some(mut numbers) = below.remove(&**key) else {
                continue;
            };
            numbers.sort_unstable();
            numbers.dedup();
            for number in numbers {
                let place = &mut now[number].1;
                if let Some(there) = after(place, from, to) {
                    for key in keys_of_holders(&there) {
                        below.entry(key).or_default().push(number);
                    }
                    *place = there;
                }
            }
        }
        moved.extend(now.into_iter().filter(|(was, now)| was != now));
        Moved {
            now: moved,
            ..Moved::default()
        }
    }

    /// Where `places` are after `renames`, all done at once: each item has the name of its target, in the
    /// folder it was in, wherever that is now. So the names of two may have changed places
    /// ([`UndoRecord::RenamedMany`]).
    fn at_once<'a>(renames: &[(&VPath, &VPath)], places: impl Iterator<Item = &'a VPath>) -> Moved {
        let given: HashMap<Cow<'_, str>, &VPath> = renames
            .iter()
            .map(|(from, to)| (path_key(from), *to))
            .collect();
        let now = places
            .filter(|place| any_holder(place, |key| given.contains_key(key)))
            .filter_map(|place| Some((place.clone(), named_now(place, &given)?)));
        Moved {
            now: now.filter(|(was, now)| was != now).collect(),
            ..Moved::default()
        }
    }

    /// [`Moved::by`] for the `renames` that the job of `report` did.
    fn of<'a>(
        report: &JobReport,
        renames: &[(&VPath, &VPath)],
        places: impl Iterator<Item = &'a VPath>,
    ) -> Moved {
        match report.undo {
            Some(UndoRecord::RenamedMany { .. }) => Moved::at_once(renames, places),
            _ => Moved::by(renames, places),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.now.is_empty()
    }

    /// Where the place `was` is now, if it has moved.
    pub(crate) fn now(&self, was: &VPath) -> Option<&VPath> {
        self.now.get(was)
    }

    /// Where that is now which was at the place `was` when this run of the job began, if it has moved: what an
    /// earlier run has moved from there, if one did, was something else.
    pub(crate) fn now_by_this_run(&self, was: &VPath) -> Option<&VPath> {
        match self.earlier.get(was) {
            Some(now) => now.as_ref(),
            None => self.now(was),
        }
    }

    /// Whether an earlier run of the job has moved what was at `was`, by itself or with a folder.
    pub(crate) fn is_earlier(&self, was: &VPath) -> bool {
        self.earlier.contains_key(was)
    }

    /// Whether the place `was` is a folder that went into one that was there already: that one has its
    /// items, and stays when the move is undone.
    pub(crate) fn is_merged(&self, was: &VPath) -> bool {
        self.merged.contains(was)
    }

    /// `place` goes to where it is now; whether it has moved.
    pub(crate) fn apply(&self, place: &mut VPath) -> bool {
        match self.now(place) {
            Some(now) => {
                *place = now.clone();
                true
            }
            None => false,
        }
    }
}

impl Moved {
    /// Where the items `places` are after the job of `report`, which renamed or moved them, by itself or
    /// with a folder that they are in. An item that a move left out, or that it has copied and not
    /// removed, is where it was.
    ///
    /// A tab does not follow a move, only what is kept of an item itself does.
    pub(crate) fn items<'a>(
        report: &JobReport,
        places: impl Iterator<Item = &'a VPath> + Clone,
    ) -> Moved {
        let mut renames = renames(report);
        let (mut removed, mut made): (&[VPath], &[MovedItem]) = (&[], &[]);
        if let Some(UndoRecord::Moved {
            moves,
            removed_dirs,
            copied_dirs,
            ..
        }) = &report.undo
        {
            renames = moves.iter().map(ends).collect();
            (removed, made) = (removed_dirs, copied_dirs);
        }
        let asked: &[TransferItem] = match &report.spec {
            JobSpec::Transfer(spec) if spec.mode == TransferMode::Move => &spec.items,
            _ => &[],
        };
        if renames.is_empty() && removed.is_empty() && report.moved_before.is_empty() {
            return Moved::default();
        }
        let mut moved = Moved::of(report, &renames, places.clone());
        moved.note_earlier(report, &renames);
        moved.folders(removed, made, &renames, asked, places.clone());
        moved.before(report, removed, places);
        moved
    }

    /// Notes which of the places an earlier run has given another name, by itself or with a folder: one of
    /// the `renames` that the job of `report` tells of.
    fn note_earlier(&mut self, report: &JobReport, renames: &[(&VPath, &VPath)]) {
        if report.done_before.is_empty() {
            return;
        }
        let before: HashSet<&VPath> = report.done_before.iter().collect();
        let new = renames.iter().filter(|(from, _)| !before.contains(from));
        let new: Vec<_> = new.copied().collect();
        let new = Moved::of(report, &new, self.now.keys());
        let earlier = self.now.iter().filter_map(|(was, now)| {
            let by_this_run = new.now(was);
            (by_this_run != Some(now)).then(|| (was.clone(), by_this_run.cloned()))
        });
        self.earlier = earlier.collect();
    }

    /// The folders `removed` that a move took apart, among the `places`: a folder that goes to another
    /// drive, or into one that is there, goes item by item. It is where the move `made` a folder for it,
    /// or where the items went that were in it (`moves`); one without items is where the folder went that
    /// it is in, or that the move was `asked` for.
    fn folders<'a>(
        &mut self,
        removed: &[VPath],
        made: &[MovedItem],
        moves: &[(&VPath, &VPath)],
        asked: &[TransferItem],
        places: impl Iterator<Item = &'a VPath>,
    ) {
        if removed.is_empty() {
            return;
        }
        let removed: HashSet<_> = removed.iter().map(path_key).collect();
        let gone: Vec<&VPath> = places
            .filter(|place| removed.contains(&path_key(place)))
            .collect();
        if gone.is_empty() {
            return;
        }
        let new: HashSet<_> = made.iter().map(|dir| path_key(&dir.from)).collect();
        let mut went: HashMap<String, VPath> = HashMap::new();
        for dir in made {
            went.insert(path_key(&dir.from).into_owned(), dir.to.clone());
        }
        for (from, to) in moves.iter().copied().chain(made.iter().map(ends)) {
            if let (Some(from), Some(to)) = (from.parent(), to.parent()) {
                went.entry(path_key(&from).into_owned()).or_insert(to);
            }
        }
        for item in asked {
            went.entry(path_key(&item.source).into_owned())
                .or_insert_with(|| item.target.clone());
        }
        for folder in gone {
            // The names from the folder that is known to the one that is kept.
            let mut names = Vec::new();
            let mut at = folder.clone();
            let now = loop {
                if let Some(to) = went.get(&*path_key(&at)) {
                    let mut names = names.iter().rev();
                    break names.try_fold(to.clone(), |to, name| to.join(name).ok());
                }
                let (Some(name), Some(parent)) = (at.file_name(), at.parent()) else {
                    break None;
                };
                names.push(name.to_owned());
                at = parent;
            };
            if let Some(now) = now.filter(|now| now != folder) {
                self.now.insert(folder.clone(), now);
                if !new.contains(&path_key(folder)) {
                    self.merged.insert(folder.clone());
                }
            }
        }
    }

    /// The `places` that an earlier run of the move had moved, which `report` goes on with after it was
    /// cut off: nothing told then where they went. All that was in a source that is gone is at its target,
    /// under its own name, or under the one that run chose.
    fn before<'a>(
        &mut self,
        report: &JobReport,
        removed: &[VPath],
        places: impl Iterator<Item = &'a VPath>,
    ) {
        let JobSpec::Transfer(TransferSpec {
            mode: TransferMode::Move,
            items,
            resumes: Some(resumes),
            ..
        }) = &report.spec
        else {
            return;
        };
        let removed: HashSet<_> = removed.iter().map(path_key).collect();
        let gone = items
            .iter()
            .filter(|item| removed.contains(&path_key(&item.source)))
            .map(|item| (&item.source, &item.target));
        let gone: Vec<_> = gone.chain(report.moved_before.iter().map(ends)).collect();
        if gone.is_empty() {
            return;
        }
        let sources: HashSet<_> = gone.iter().map(|(from, _)| path_key(from)).collect();
        let named = resumes
            .named
            .iter()
            .map(|item| (&item.source, &item.target));
        let renames: Vec<_> = named.chain(gone).collect();
        let left = places.filter(|place| {
            self.now(place).is_none() && any_holder(place, |key| sources.contains(key))
        });
        let before = Moved::by(&renames, left);
        // What has come to one of them since then went the same way, for its source is gone.
        let earlier = before.now.iter();
        let earlier = earlier.map(|(was, now)| (was.clone(), Some(now.clone())));
        self.earlier.extend(earlier);
        self.now.extend(before.now);
    }
}

/// What renames do to a place, as far as it is plain in which order they come.
enum ByOne {
    /// It stays: nothing is renamed at or above it, whatever else is.
    None,
    /// One of them moves it here, where none of the others is about it.
    To(VPath),
    Several,
}

/// What `renames` do to `place`, of which `renamed` has each by the key of its source.
fn by_one(
    place: &VPath,
    renames: &[(&VPath, &VPath)],
    renamed: &HashMap<&str, Option<usize>>,
) -> ByOne {
    let mut found = None;
    let mut is_at = true;
    let is_several = any_holder(place, |key| {
        let own = std::mem::take(&mut is_at);
        match renamed.get(key) {
            None => false,
            Some(Some(number)) if found.is_none() => {
                found = Some((*number, own));
                false
            }
            Some(_) => true,
        }
    });
    if is_several {
        return ByOne::Several;
    }
    let Some((number, own)) = found else {
        return ByOne::None;
    };
    let (from, to) = renames[number];
    let there = if own {
        Some(to.clone())
    } else {
        after(place, from, to)
    };
    match there {
        Some(there) if there == *place => ByOne::None,
        Some(there) if !any_holder(&there, |key| renamed.contains_key(key)) => ByOne::To(there),
        _ => ByOne::Several,
    }
}

/// Where `item` was, and where it went.
fn ends(item: &MovedItem) -> (&VPath, &VPath) {
    (&item.from, &item.to)
}

/// Where the items of [`UndoRecord::RenamedMany`] are now, in their order. The record has each by its new
/// name in the folder it was in, which may have another name itself.
pub(crate) fn now_of(items: &[MovedItem]) -> Vec<VPath> {
    let given: HashMap<Cow<'_, str>, &VPath> = items
        .iter()
        .map(|item| (path_key(&item.from), &item.to))
        .collect();
    let now = |item: &MovedItem| named_now(&item.from, &given).unwrap_or_else(|| item.to.clone());
    items.iter().map(now).collect()
}

/// Where `path` is now that the items `given`, by the keys of their paths, have the names of these targets;
/// `None` when neither it nor a folder it is in has got one.
fn named_now(path: &VPath, given: &HashMap<Cow<'_, str>, &VPath>) -> Option<VPath> {
    let Some(parent) = path.parent() else {
        return Some(VPath::archive(&named_now(&path.holder()?, given)?));
    };
    let to = given.get(&path_key(path));
    match (named_now(&parent, given), to) {
        (None, None) => None,
        (None, Some(to)) => Some((*to).clone()),
        (Some(folder), None) => folder.join(path.file_name()?).ok(),
        (Some(folder), Some(to)) => folder.join(to.file_name()?).ok(),
    }
}

/// Where `path` is after `from` became `to`; `None` when it is neither that nor in it.
fn after(path: &VPath, from: &VPath, to: &VPath) -> Option<VPath> {
    // As they mostly are written; a path that is deeper than `from` cannot be the same.
    let depth = |path: &VPath| path.as_local().map(|path| path.components().count());
    let deeper = depth(path) > depth(from);
    if path == from || (!deeper && path_key(path) == path_key(from)) {
        return Some(to.clone());
    }
    match path.parent() {
        Some(parent) => after(&parent, from, to)?.join(path.file_name()?).ok(),
        None => Some(VPath::archive(&after(&path.holder()?, from, to)?)),
    }
}

/// The renames that the job of `report` did, in their order: what each item was called and is called
/// now.
fn renames(report: &JobReport) -> Vec<(&VPath, &VPath)> {
    match &report.undo {
        Some(UndoRecord::Renamed { from, to }) => vec![(from, to)],
        Some(UndoRecord::RenamedMany { items }) => items.iter().map(ends).collect(),
        _ => Vec::new(),
    }
}

impl AppState {
    /// The job of `report` ended, of this window or (`other`) of another one, which has the lists that
    /// the windows share follow: see the module's documentation. The tabs in a folder that has another
    /// name now list it again.
    pub(super) fn follow_renames(&mut self, report: &JobReport, other: bool) -> Vec<Effect> {
        let renames = renames(report);
        let mut effects = Vec::new();
        if !renames.is_empty() {
            let mut places = self.places_of_tabs();
            if !other {
                places.extend(self.kept_folders());
            }
            let moved = Moved::of(report, &renames, places.iter());
            if !moved.is_empty() {
                self.take_back(&moved, report.id);
                effects = self.tabs_follow(&moved, other);
                if !other {
                    effects.extend(self.kept_follow(&moved));
                }
            }
        }
        for left in &mut self.kept.left {
            left.jobs.retain(|job| *job != report.id);
        }
        self.kept.left.retain(|left| !left.jobs.is_empty());
        // The session is saved with the new names; nothing more is listed.
        if self.quitting {
            effects.clear();
        }
        effects
    }

    /// The place `from`, which is no item of a disk, goes by `to` now: the tabs that show it stay, and
    /// what is kept of it does, unless the window that renamed it (`other`) has seen to that.
    pub(super) fn follow_place(&mut self, from: &VPath, to: &VPath, other: bool) -> Vec<Effect> {
        let mut places = self.places_of_tabs();
        if !other {
            places.extend(self.kept_folders());
        }
        let moved = Moved::by(&[(from, to)], places.iter());
        let mut effects = self.tabs_follow(&moved, other);
        if !other {
            effects.extend(self.kept_follow(&moved));
        }
        effects
    }

    /// The tab `tab` has left `folder`, which was not there any more, for `went`. While a job runs, it
    /// may have renamed it.
    pub(super) fn note_left(&mut self, tab: u64, folder: &VPath, went: &VPath) {
        let jobs = self.jobs.ids();
        if !jobs.is_empty() {
            self.kept.left.push(Left {
                tab,
                folder: folder.clone(),
                went: went.clone(),
                jobs,
            });
        }
    }

    /// The places of the tabs, and the folders they have left.
    fn places_of_tabs(&self) -> HashSet<VPath> {
        self.panes
            .iter()
            .flat_map(Pane::places)
            .chain(self.kept.left.iter().map(|left| &left.folder))
            .cloned()
            .collect()
    }

    /// The tabs that left a folder that `moved` knows while `job` ran, which has moved it, and have gone
    /// nowhere since, are in it again, under its old name.
    fn take_back(&mut self, moved: &Moved, job: JobId) {
        // The last one first: a tab may have left the folder that it had gone to.
        for at in (0..self.kept.left.len()).rev() {
            let left = &self.kept.left[at];
            if moved.now(&left.folder).is_none() || !left.jobs.contains(&job) {
                continue;
            }
            let left = self.kept.left.remove(at);
            let tab = self
                .panes
                .iter_mut()
                .flat_map(Pane::tabs_mut)
                .find(|tab| tab.id() == left.tab);
            let Some(tab) = tab else {
                continue;
            };
            let before = tab.history().list(Way::Back).next();
            let came_from_it = before.is_some_and(|place| place.folder == left.folder);
            if came_from_it && *tab.location() == left.went {
                tab.take_back();
            }
        }
    }

    /// The tabs' places are where `moved` says. Those that show such a folder list it again.
    ///
    /// When another window did the job, it may have told already what the folders' views are now, by which
    /// a folder had none under its old name: such a tab gets the view that is remembered.
    fn tabs_follow(&mut self, moved: &Moved, other: bool) -> Vec<Effect> {
        let requests: Vec<_> = self
            .panes
            .iter_mut()
            .flat_map(|pane| pane.follow(moved))
            .collect();
        requests
            .into_iter()
            .map(|(old, request)| {
                if other
                    && self.views.knows(&request.path)
                    && let Some(tab) = self.tab_by_generation(request.generation)
                {
                    tab.unsettle_view();
                }
                self.relisted(old, request.generation);
                Effect::Load(request)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use rf_core::Os;
    use rf_jobs::{Resumes, TransferOptions};
    use rf_vfs::NameFolding;

    use super::*;
    use crate::collections::{Collections, Kept};

    fn at(parts: &str) -> VPath {
        let path = parts
            .split('/')
            .fold(std::env::temp_dir(), |path, part| path.join(part));
        VPath::local(path).expect("a local path")
    }

    /// Where the `places` are after `renames`, each a pair of paths.
    fn moved(renames: &[(&str, &str)], places: &[VPath]) -> Moved {
        let renames: Vec<_> = renames
            .iter()
            .map(|(from, to)| (at(from), at(to)))
            .collect();
        let renames: Vec<_> = renames.iter().map(|(from, to)| (from, to)).collect();
        Moved::by(&renames, places.iter())
    }

    /// Most places have to do with one rename alone, and are not looked at again for the others.
    #[test]
    fn renames_count_in_their_order_for_every_place() {
        let renames = [
            ("a", "b"),
            ("b/c", "d"),
            ("e/f", "e/g"),
            ("e", "h"),
            ("i", "j"),
            ("j", "i"),
            ("k", "l"),
            ("k", "m"),
            ("n", "o/p"),
        ];
        let places = [
            "a", "a/x", "a/c", "a/c/x", "b", "b/c", "b/c/x", "d", "e", "e/f", "e/f/x", "e/x", "i",
            "i/x", "j", "j/x", "k", "k/x", "l", "n", "n/x/y", "o", "o/p", "q",
        ];
        let moved = moved(&renames, &places.map(at));
        for path in places {
            let place = at(path);
            let mut now = place.clone();
            for (from, to) in renames {
                now = after(&now, &at(from), &at(to)).unwrap_or(now);
            }
            let now = (now != place).then_some(&now);
            assert!(moved.now(&place) == now, "{path}");
        }
    }

    #[test]
    fn a_place_moves_with_every_folder_above_it() {
        let places = [at("a"), at("a/b/c"), at("ab"), at("x")];
        // What is in a folder comes before the folder, as the job does it.
        let moved = moved(&[("a/b/c", "a/b/C"), ("a/b", "a/B"), ("a", "A")], &places);
        assert_eq!(moved.now(&at("a")), Some(&at("A")));
        assert_eq!(moved.now(&at("a/b/c")), Some(&at("A/B/C")));
        assert_eq!(moved.now(&at("ab")), None);
        assert_eq!(moved.now(&at("x")), None);
    }

    fn item(from: &str, to: &str) -> MovedItem {
        MovedItem {
            from: at(from),
            to: at(to),
        }
    }

    /// A collection of the items `kept`.
    fn keeping(kept: &[&str]) -> Collections {
        let mut all = Collections::default();
        all.create("모음").expect("a new name");
        let items = kept.iter().map(|name| Kept {
            path: at(name),
            dir: false,
        });
        all.add("모음", items.collect());
        all
    }

    /// The items `kept` of a collection after a job that left `undo`.
    fn followed(kept: &[&str], undo: UndoRecord) -> Vec<VPath> {
        let spec = JobSpec::Rename {
            from: at("any"),
            to: at("name"),
        };
        let mut report = JobReport::new(JobId::generate(), &spec);
        report.undo = Some(undo);
        after_report(kept, &report)
    }

    /// The items `kept` of a collection after the job of `report`.
    fn after_report(kept: &[&str], report: &JobReport) -> Vec<VPath> {
        let mut all = keeping(kept);
        let moved = Moved::items(report, all.places());
        let changed = all.follow(&moved);
        assert_eq!(changed.is_empty(), moved.is_empty());
        items_of(&all)
    }

    fn items_of(all: &Collections) -> Vec<VPath> {
        let items = all.get("모음").expect("a collection").items();
        items.list().iter().map(|item| item.path.clone()).collect()
    }

    /// The report of a move of `items`, which goes on with one that was cut off when it `resumes`.
    fn of_a_move(items: &[(&str, &str)], resumes: Option<Resumes>) -> JobReport {
        let items = items.iter().map(|(source, target)| TransferItem {
            source: at(source),
            target: at(target),
        });
        let spec = JobSpec::Transfer(TransferSpec {
            mode: TransferMode::Move,
            items: items.collect(),
            options: TransferOptions::default(),
            retried: false,
            to_open: false,
            resumes: resumes.map(Box::new),
        });
        JobReport::new(JobId::generate(), &spec)
    }

    fn a_move(moves: &[(&str, &str)], gone: &[&str], made: &[(&str, &str)]) -> UndoRecord {
        UndoRecord::Moved {
            moves: moves.iter().map(|(from, to)| item(from, to)).collect(),
            created_dirs: made.iter().map(|(_, to)| at(to)).collect(),
            removed_dirs: gone.iter().map(|dir| at(dir)).collect(),
            overwritten: 0,
            copied_dirs: made.iter().map(|(from, to)| item(from, to)).collect(),
        }
    }

    #[test]
    fn a_kept_item_follows_a_rename() {
        let undo = UndoRecord::Renamed {
            from: at("a"),
            to: at("b"),
        };
        assert_eq!(
            followed(&["a/x", "a", "ab"], undo),
            [at("b/x"), at("b"), at("ab")]
        );
    }

    #[test]
    fn a_kept_file_follows_a_move() {
        // On one drive a folder goes as a whole.
        let undo = a_move(&[("a/d", "b/d"), ("a/x", "b/x (2)")], &[], &[]);
        assert_eq!(
            followed(&["a/d/e/f", "a/x", "a/y"], undo),
            [at("b/d/e/f"), at("b/x (2)"), at("a/y")]
        );
    }

    #[test]
    fn a_file_in_a_merged_folder_follows() {
        // `d` is in `b` already; `s` in it is not and is made there, as on another drive.
        let undo = a_move(
            &[("a/d/x", "b/d/x"), ("a/d/s/y", "b/d/s/y")],
            &["a/d/s", "a/d"],
            &[("a/d/s", "b/d/s")],
        );
        assert_eq!(
            followed(&["a/d", "a/d/x", "a/d/s", "a/d/s/y"], undo),
            [at("b/d"), at("b/d/x"), at("b/d/s"), at("b/d/s/y")]
        );
    }

    /// A folder that goes into one that is there and has no file of its own to say where it went.
    #[test]
    fn a_merged_folder_without_files_follows() {
        let mut report = of_a_move(&[("a/d", "b/d (2)")], None);
        report.undo = Some(a_move(&[], &["a/d/s/t", "a/d/s", "a/d"], &[]));
        assert_eq!(
            after_report(&["a/d", "a/d/s/t", "a/e"], &report),
            [at("b/d (2)"), at("b/d (2)/s/t"), at("a/e")]
        );
        // One folder in it has a file: the others are beside that one.
        let undo = a_move(&[("a/d/s/x", "b/d/s/x")], &["a/d/s/t", "a/d/s", "a/d"], &[]);
        assert_eq!(followed(&["a/d/s/t"], undo), [at("b/d/s/t")]);
    }

    /// The app ended in the middle of a move, which goes on at the next start.
    #[test]
    fn what_a_move_that_was_cut_off_had_moved_is_followed() {
        let resumes = Resumes {
            since: SystemTime::UNIX_EPOCH,
            named: vec![TransferItem {
                source: at("a/d/x"),
                target: at("b/d/x (2)"),
            }],
            partials: Vec::new(),
            places: Vec::new(),
            unswept: Vec::new(),
        };
        let items = [("a/d", "b/d"), ("a/f", "b/f"), ("a/g", "b/g")];
        let mut report = of_a_move(&items, Some(resumes));
        // Of `d` it moved `z` and what is in `s` now; `f` is as it was before, and `g` failed.
        report.undo = Some(a_move(
            &[("a/d/z", "b/d/z"), ("a/d/s/y", "b/d/s/y")],
            &["a/d/s", "a/d"],
            &[],
        ));
        report.moved_before = vec![item("a/f", "b/f")];
        assert_eq!(
            after_report(
                &["a/d/x", "a/d/w", "a/d/z", "a/d/s/y", "a/f/v", "a/g"],
                &report
            ),
            [
                at("b/d/x (2)"),
                at("b/d/w"),
                at("b/d/z"),
                at("b/d/s/y"),
                at("b/f/v"),
                at("a/g")
            ]
        );
        // Nothing was left to move.
        report.undo = None;
        assert_eq!(
            after_report(&["a/f", "a/d/w"], &report),
            [at("b/f"), at("a/d/w")]
        );
    }

    /// The reference goes back with its folder, though the other folder stays.
    #[test]
    fn the_undo_of_a_merge_takes_the_folder_back() {
        let merge = a_move(&[("a/d/x", "b/d/x")], &["a/d"], &[]);
        let UndoRecord::Moved { moves, .. } = &merge else {
            unreachable!("a move");
        };
        let back = UndoRecord::Moved {
            moves: moves
                .iter()
                .map(|one| MovedItem {
                    from: one.to.clone(),
                    to: one.from.clone(),
                })
                .collect(),
            created_dirs: vec![at("a/d")],
            removed_dirs: Vec::new(),
            overwritten: 0,
            copied_dirs: Vec::new(),
        };
        for kept in [&["c", "a/d", "a/d/x"][..], &["a/d", "c", "b/d", "a/d/x"]] {
            let mut all = keeping(kept);
            let mut done = |undo: &UndoRecord, made: &[VPath]| {
                let spec = JobSpec::Undo(undo.clone());
                let mut report = JobReport::new(JobId::generate(), &spec);
                report.undo = Some(undo.clone());
                let moved = Moved::items(&report, all.places());
                all.follow(&moved);
                all.unmerge(made);
                items_of(&all)
            };
            let merged = done(&merge, &[]);
            assert!(merged.contains(&at("b/d")) && !merged.contains(&at("a/d")));
            // The list shows them in an order of its own.
            let sorted = |mut items: Vec<VPath>| {
                items.sort();
                items
            };
            let was = sorted(kept.iter().map(|name| at(name)).collect());
            assert_eq!(sorted(done(&back, &[at("a/d")])), was);
            // Again, and it holds again.
            assert_eq!(sorted(done(&merge, &[])), sorted(merged));
            assert_eq!(sorted(done(&back, &[at("a/d")])), was);
        }
    }

    #[test]
    fn the_other_folder_that_was_taken_out_since_brings_none_back() {
        let mut all = keeping(&["a/d", "c"]);
        let mut report = of_a_move(&[("a/d", "b/d")], None);
        report.undo = Some(a_move(&[("a/d/x", "b/d/x")], &["a/d"], &[]));
        let moved = Moved::items(&report, all.places());
        all.follow(&moved);
        all.take_out("모음", &HashSet::from([at("b/d")]));
        assert_eq!(all.unmerge(&[at("a/d")]), Vec::<String>::new());
        assert_eq!(items_of(&all), [at("c")]);
    }

    /// The address that a job has may be written in other letters than the one that is kept, where the
    /// system takes both for one.
    #[test]
    fn a_kept_item_is_known_in_other_letters() {
        let folding = NameFolding::of(Os::CURRENT);
        let undo = a_move(&[("A/D", "b/D")], &[], &[]);
        let now = followed(&["a/d/x", "a/d"], undo);
        if folding.ignores_case() {
            assert_eq!(now, [at("b/D/x"), at("b/D")]);
        } else {
            assert_eq!(now, [at("a/d/x"), at("a/d")]);
        }
        // Another name in other letters alone is another name.
        let undo = UndoRecord::Renamed {
            from: at("a"),
            to: at("A"),
        };
        assert_eq!(followed(&["a/x"], undo), [at("A/x")]);
    }

    #[test]
    fn what_the_move_left_stays() {
        // `y` failed, so that its folder stays too.
        let undo = a_move(&[("a/d/x", "b/d/x")], &[], &[("a/d", "b/d")]);
        assert_eq!(
            followed(&["a/d", "a/d/x", "a/d/y"], undo),
            [at("a/d"), at("b/d/x"), at("a/d/y")]
        );
    }

    #[test]
    fn two_items_that_become_one_are_kept_once() {
        let undo = a_move(&[("a/x", "b/x")], &[], &[]);
        assert_eq!(followed(&["b/x", "a/x"], undo), [at("b/x")]);
    }

    #[test]
    fn a_rename_and_the_way_back_move_nothing() {
        let moved = moved(&[("a", "b"), ("b", "a")], &[at("a/c")]);
        assert!(moved.is_empty());
    }

    #[test]
    fn a_place_goes_with_each_of_many_renames() {
        // Away, back to where it was, on with the folder, and into one that another has left.
        let renames = [
            ("a/x", "b/x"),
            ("b/x", "a/x"),
            ("a", "c"),
            ("b", "d"),
            ("c", "b"),
            ("b/x", "b/y"),
        ];
        let places = [at("a/x"), at("a/z"), at("b/x"), at("b"), at("c/x")];
        let moved = moved(&renames, &places);
        assert_eq!(moved.now(&at("a/x")), Some(&at("b/y")));
        assert_eq!(moved.now(&at("a/z")), Some(&at("b/z")));
        assert_eq!(moved.now(&at("b")), Some(&at("d")));
        // What is where another place goes to moves with it from there.
        assert_eq!(moved.now(&at("b/x")), Some(&at("b/y")));
        assert_eq!(moved.now(&at("c/x")), Some(&at("b/y")));
    }

    #[test]
    fn many_kept_items_follow_a_move_of_many() {
        // Each move looks at its own item alone, not at all of them: this took minutes.
        let names: Vec<_> = (0..5_000)
            .map(|n| (format!("a/{n}"), format!("b/{n}")))
            .collect();
        let moves: Vec<_> = names.iter().map(|(from, to)| (&**from, &**to)).collect();
        let kept: Vec<_> = moves.iter().map(|(from, _)| *from).collect();
        let there: Vec<_> = moves.iter().map(|(_, to)| at(to)).collect();
        assert_eq!(followed(&kept, a_move(&moves, &[], &[])), there);
    }

    #[test]
    fn the_undo_goes_the_folder_first() {
        let moved = moved(&[("A", "a"), ("a/B", "a/b")], &[at("A/B")]);
        assert_eq!(moved.now(&at("A/B")), Some(&at("a/b")));
    }

    #[test]
    fn a_place_in_an_archive_moves_with_its_file() {
        let inside = |file: &str| VPath::archive(&at(file)).join("d").expect("a name");
        let nested = |file: &str| VPath::archive(&inside(file)).join("e").expect("a name");
        let places = [inside("a/z.zip"), nested("a/z.zip")];
        let moved = moved(&[("a/z.zip", "a/y.zip"), ("a", "b")], &places);
        assert_eq!(moved.now(&places[0]), Some(&inside("b/y.zip")));
        assert_eq!(moved.now(&places[1]), Some(&nested("b/y.zip")));
    }
}
