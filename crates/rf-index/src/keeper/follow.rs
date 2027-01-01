//! What was told of changes: gathered for a moment ([`Gathered`]), so that a folder in which a thousand files
//! change is read once, and counted until it is in the store ([`Rounds`]), for what is not there yet has to
//! be told again the next time.
//!
//! Nothing that is told is believed but that something is to be looked at. So it does no harm to hear it
//! twice, or late.

use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rf_platform::{TreeEvent, TreeMark};

use super::site::{Depth, Ear, Look, Now, Reach, Site, Spot, Step};
use super::walk::id_now;
use crate::left_out::{FOLDING, below};
use crate::store::{Item, ItemId, ItemKind, Named, Store};

/// For how long changes are gathered.
const MOMENT: Duration = Duration::from_secs(1);

/// How many items of one folder are looked at one by one. With more of them the folder is read.
const ONE_BY_ONE: usize = 64;

/// How many folders, and items by name, are kept in mind. With more of them nothing is, and all is walked.
const MOST: usize = 20_000;

/// A folder that gets another name this soon after something was read is read again. It may have been read
/// by its old name when that was another folder's already.
const SOON: Duration = Duration::from_secs(5);

/// The items of one folder that changed.
#[derive(Debug, Default)]
pub(super) struct Names {
    /// Each with whether all that is below it is to be looked at too.
    pub(super) each: HashMap<OsString, bool>,
    /// There are so many that the folder is to be read. Those of `each` are then the ones to be looked at
    /// below.
    pub(super) is_all: bool,
}

impl Names {
    pub(super) fn add(&mut self, name: &OsStr, below: bool) {
        if self.is_all && !below {
            return;
        }
        *self.each.entry(name.to_owned()).or_default() |= below;
        if self.each.len() > ONE_BY_ONE && !self.is_all {
            self.set_all();
        }
    }

    pub(super) fn set_all(&mut self) {
        self.is_all = true;
        self.each.retain(|_, below| *below);
    }

    /// Adds those of `other`, which are in the same folder.
    pub(super) fn join(&mut self, other: Names) {
        if other.is_all {
            self.set_all();
        }
        for (name, below) in other.each {
            self.add(&name, below);
        }
    }
}

/// What was told and not looked at yet.
#[derive(Debug, Default)]
pub(super) struct Gathered {
    folders: HashMap<PathBuf, Names>,
    /// When it is to be looked at.
    pub(super) due: Option<Duration>,
    /// The mark of the last that was told.
    mark: Option<TreeMark>,
}

impl Gathered {
    /// An item changed.
    pub(super) fn add(&mut self, folder: &Path, name: &OsStr, below: bool, now: Duration) {
        self.due.get_or_insert(now + MOMENT);
        if let Some(names) = self.folders.get_mut(folder) {
            names.add(name, below);
        } else {
            let mut names = Names::default();
            names.add(name, below);
            self.folders.insert(folder.to_path_buf(), names);
        }
    }

    /// All that was told up to `mark` is here now.
    pub(super) fn reach(&mut self, mark: Option<TreeMark>, now: Duration) {
        if mark.is_some() && self.mark != mark {
            self.mark = mark;
            self.due.get_or_insert(now + MOMENT);
        }
    }

    /// A folder has another name. What was told of it and below is by its old one.
    pub(super) fn rename(&mut self, from: &Path, to: &Path) {
        let is_of_it = |path: &PathBuf| path.starts_with(from);
        let old: Vec<PathBuf> = self
            .folders
            .keys()
            .filter(|it| is_of_it(it))
            .cloned()
            .collect();
        for path in old {
            let Some(names) = self.folders.remove(&path) else {
                continue;
            };
            let way = path.strip_prefix(from).unwrap_or(Path::new(""));
            let path = if way == Path::new("") {
                to.to_path_buf()
            } else {
                to.join(way)
            };
            self.folders.entry(path).or_default().join(names);
        }
    }

    /// Whether all that is below the item is to be looked at.
    fn is_below(&self, way: &Path) -> bool {
        let names = way.parent().and_then(|folder| self.folders.get(folder));
        let item = way.file_name().zip(names);
        item.is_some_and(|(name, names)| names.each.get(name) == Some(&true))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.due.is_none()
    }

    pub(super) fn is_too_much(&self) -> bool {
        let all = self.folders.len();
        all > MOST || all + self.folders.values().map(|it| it.each.len()).sum::<usize>() > MOST * 4
    }

    /// Forgets what is to be looked at, for all will be. How far it was told stays.
    pub(super) fn drop_all(&mut self) {
        self.folders.clear();
    }

    /// What is to be looked at now, with the mark that it ends at.
    pub(super) fn take(&mut self) -> (HashMap<PathBuf, Names>, Option<TreeMark>) {
        self.due = None;
        (std::mem::take(&mut self.folders), self.mark.take())
    }
}

/// What was told in one go.
#[derive(Debug)]
struct Round {
    mark: Option<TreeMark>,
    /// How much of it is still to be read.
    left: usize,
    owes: bool,
}

/// What was told and is being taken in, in the order in which it was told. The mark moves on over those that
/// are in the store, and stops before the first one that is not.
#[derive(Debug, Default)]
pub(super) struct Rounds {
    all: VecDeque<Round>,
    /// The number of the first of them.
    first: u64,
    /// Up to where the store has everything.
    pub(super) mark: Option<TreeMark>,
    /// Whether the store has all that was before: if not, no mark holds.
    pub(super) is_sound: bool,
}

impl Rounds {
    /// Those that go on from `mark`.
    pub(super) fn from(mark: Option<TreeMark>) -> Rounds {
        Rounds {
            is_sound: mark.is_some(),
            mark,
            ..Rounds::default()
        }
    }

    /// Begins one, and gives its number.
    pub(super) fn begin(&mut self, mark: Option<TreeMark>, owes: bool) -> u64 {
        // One that waits only for those before it is as good: there would be one more every second.
        match self.all.back_mut() {
            Some(last) if last.left == 0 && !owes && !last.owes => last.mark = mark.or(last.mark),
            _ => self.all.push_back(Round {
                mark,
                left: 0,
                owes,
            }),
        }
        self.first + self.all.len() as u64 - 1
    }

    /// There is more to be read for one. What belongs to none has no number.
    pub(super) fn add(&mut self, number: Option<u64>, more: usize) {
        if let Some(round) = self.round(number) {
            round.left += more;
        }
    }

    /// Something of one was read.
    pub(super) fn done(&mut self, number: Option<u64>) {
        if let Some(round) = self.round(number) {
            round.left = round.left.saturating_sub(1);
        }
        self.settle();
    }

    fn round(&mut self, number: Option<u64>) -> Option<&mut Round> {
        let at = number?.checked_sub(self.first)?;
        self.all.get_mut(usize::try_from(at).ok()?)
    }

    /// Moves the mark on as far as it holds.
    pub(super) fn settle(&mut self) {
        while self.is_sound && self.all.front().is_some_and(|round| round.left == 0) {
            if let Some(round) = self.all.pop_front() {
                self.first += 1;
                self.mark = round.mark.or(self.mark);
            }
        }
    }

    /// Whether something is still to be read.
    pub(super) fn is_open(&self) -> bool {
        self.all.iter().any(|round| round.left > 0)
    }

    /// Whether that is something that nobody will tell again.
    pub(super) fn owes(&self) -> bool {
        self.all.iter().any(|round| round.left > 0 && round.owes)
    }
}

/// Where a way leads, as far as it is known.
enum Lead {
    To(ItemId),
    /// As far as this folder, which has no folder that is written like the next name.
    Off(ItemId, OsString),
    /// Into a folder whose content is with a cloud alone, of which nothing is kept.
    Away,
}

fn lead(store: &Store, way: &Path) -> Lead {
    let mut at = store.root_id();
    for part in way.components() {
        let name = part.as_os_str();
        let next = match store.named(at, name) {
            Named::Just(id) => store.item(id).map(|item| (id, item)),
            _ => None,
        };
        match next {
            Some((_, item)) if item.kind == ItemKind::Folder && item.away => return Lead::Away,
            Some((id, item)) if item.kind == ItemKind::Folder => at = id,
            _ => return Lead::Off(at, name.to_owned()),
        }
    }
    Lead::To(at)
}

impl Site {
    /// Takes note of what was told. Whether nothing more will be.
    pub(super) fn hear(
        &mut self,
        events: Vec<TreeEvent>,
        mark: Option<TreeMark>,
        at: Duration,
    ) -> bool {
        let mut has_ended = false;
        for event in events {
            match event {
                TreeEvent::Changed(path) => self.gather(&path, false, at),
                TreeEvent::Below(path) => self.gather(&path, true, at),
                TreeEvent::Renamed { from, to } => self.hear_of_name(&from, &to, at),
                TreeEvent::Lost => self.lose(),
                TreeEvent::CaughtUp => {}
                TreeEvent::Ended => {
                    self.ear = Ear::Ended;
                    has_ended = true;
                    // With a mark, the next watch tells what this one does not.
                    if self.rounds.mark.is_none() {
                        self.lose();
                    }
                }
            }
        }
        self.gathered.reach(mark, at);
        if self.gathered.is_too_much() {
            self.gathered.drop_all();
            self.lose();
        }
        has_ended
    }

    fn gather(&mut self, path: &Path, is_below: bool, at: Duration) {
        let Some(way) = below(path, &self.place.root, FOLDING) else {
            return;
        };
        match (way.parent(), way.file_name()) {
            (Some(folder), Some(name)) if !self.outs.hides(&way) => {
                self.gathered.add(folder, name, is_below, at);
            }
            // All of the place.
            (None, _) if is_below => self.lose(),
            _ => {}
        }
    }

    /// A folder keeps what is known of it under its new name. Then both names are looked at all the same.
    fn hear_of_name(&mut self, from: &Path, to: &Path, at: Duration) {
        let way = |path: &Path| below(path, &self.place.root, FOLDING);
        let mut is_below = false;
        if let (Some(old), Some(new)) = (way(from), way(to)) {
            // By the old name nothing will be there any more.
            is_below = self.gathered.is_below(&old);
            if self.rename(&old, &new) {
                self.gathered.rename(&old, &new);
                is_below |=
                    self.rounds.is_open() || self.read_at.is_some_and(|read| at < read + SOON);
            } else {
                // Then what is known by the new name is another one.
                let lead = self.index.read(self.store, |store| lead(store, &new));
                is_below |= matches!(lead, Some(Lead::To(_)));
            }
        }
        self.gather(from, false, at);
        self.gather(to, is_below, at);
    }

    fn rename(&mut self, old: &Path, new: &Path) -> bool {
        let (Some(name), Some(above)) = (new.file_name(), new.parent()) else {
            return false;
        };
        let outs = &self.outs;
        let is_plain = |way: &Path| !outs.hides(way) && !outs.has_below(way);
        let enters = |way: &Path| way.file_name().is_some_and(|name| outs.enters(name));
        if !is_plain(old) || !is_plain(new) || !enters(old) || !enters(new) {
            return false;
        }
        let renamed = self.index.change(self.store, |store| {
            let (Lead::To(id), Lead::To(folder)) = (lead(store, old), lead(store, above)) else {
                return None;
            };
            store.rename(id, folder, name).map(|now| (id, now))
        });
        let Some((id, now)) = renamed.flatten() else {
            return false;
        };
        if id != now {
            self.moved.insert(id, now);
            if self.closed.remove(&id) {
                self.closed.insert(now);
            }
            if let Some(walk) = &mut self.walk {
                walk.rename(id, now);
            }
        }
        true
    }

    /// Changes were lost: what is known is as good as before, but only a walk tells what is missing.
    pub(super) fn lose(&mut self) {
        self.is_lost = true;
        self.rounds.is_sound = false;
        if let Some(walk) = &mut self.walk {
            walk.is_sound = false;
        }
    }

    /// Asks for all that was gathered.
    pub(super) fn flush(&mut self) {
        let (folders, mark) = self.gathered.take();
        let round = self.rounds.begin(mark, false);
        let mut all: HashMap<ItemId, Names> = HashMap::new();
        for (way, names) in folders {
            match self.index.read(self.store, |store| lead(store, &way)) {
                Some(Lead::To(folder)) => all.entry(folder).or_default().join(names),
                // What is in a new folder is found with that.
                Some(Lead::Off(folder, name)) if self.is_to_ask(folder) => {
                    all.entry(folder).or_default().add(&name, false);
                }
                _ => {}
            }
        }
        for (folder, names) in all {
            self.ask_for(folder, names, round);
        }
        self.rounds.settle();
    }

    /// Whether a name that `folder` does not have is to be looked for. If the first walk has not come there
    /// yet, it will find it.
    fn is_to_ask(&self, folder: ItemId) -> bool {
        let walk = self.walk.as_ref();
        self.checked.is_some() || walk.is_some_and(|walk| walk.has_asked(folder))
    }

    fn ask_for(&mut self, folder: ItemId, names: Names, round: u64) {
        let round = Some(round);
        let (mut is_all, mut is_deep) = (names.is_all, false);
        let mut spots = Vec::new();
        for (name, is_below) in names.each {
            let named = self
                .index
                .read(self.store, |store| store.named(folder, &name));
            let is_known = matches!(named, Some(Named::Just(_)));
            if !is_known && (named == Some(Named::Alike) || may_be_short(&name)) {
                // It is the name of an item that is known by another one, and which that is the folder says.
                is_all = true;
                is_deep |= is_below;
                continue;
            }
            let reach = if is_below {
                Reach::Below
            } else {
                Reach::Itself
            };
            let spot = Spot {
                folder,
                name,
                round,
                reach,
            };
            spots.push((spot, is_known));
        }
        if is_all {
            // One that is not known yet is new when the folder is read, and is read then.
            spots.retain(|(spot, is_known)| *is_known && spot.reach == Reach::Below);
            self.ask_step(folder, round, Depth::Itself);
        }
        if is_deep {
            self.ask_below(folder, round);
        }
        self.rounds.add(round, spots.len());
        let spots = spots.into_iter().map(|(spot, _)| Look::At(spot));
        self.looks.extend(spots);
    }

    /// The folders at `path` and below are to be read, as they are not left out any more. Nobody tells of
    /// them.
    pub(super) fn put_back(&mut self, path: &Path) {
        let way = below(path, &self.place.root, FOLDING).unwrap_or_default();
        let (Some(above), Some(name)) = (way.parent(), way.file_name()) else {
            return;
        };
        if self.outs.hides(&way) {
            return;
        }
        let spot = match self.index.read(self.store, |store| lead(store, above)) {
            Some(Lead::To(folder)) => (folder, name.to_owned()),
            Some(Lead::Off(folder, name)) => (folder, name),
            _ => return,
        };
        if !self.is_to_ask(spot.0) {
            return;
        }
        let round = Some(self.rounds.begin(None, true));
        self.rounds.add(round, 1);
        self.looks.push_back(Look::At(Spot {
            folder: spot.0,
            name: spot.1,
            round,
            reach: Reach::Back,
        }));
    }

    /// Takes in what is at a spot, which was looked for at `path`.
    pub(super) fn take_look(
        &mut self,
        mut spot: Spot,
        path: &Path,
        found: io::Result<Option<Item>>,
        now: Now,
    ) {
        spot.folder = id_now(&self.moved, spot.folder);
        let Some(folder) = self.path_of(spot.folder) else {
            self.rounds.done(spot.round);
            return;
        };
        if folder.join(&spot.name) != path {
            self.looks.push_front(Look::At(spot));
            return;
        }
        let round = spot.round;
        match found {
            Ok(Some(item)) if !self.outs.has(&self.way_of(path)) => self.put(spot, item),
            Ok(None) => {
                self.index.change(self.store, |store| {
                    if let Named::Just(id) = store.named(spot.folder, &spot.name) {
                        store.remove(id);
                    }
                });
            }
            // What cannot be looked at stays as it was.
            _ => {}
        }
        self.rounds.done(round);
        self.has_read(now);
    }

    fn put(&mut self, spot: Spot, item: Item) {
        let Spot {
            folder,
            name,
            round,
            reach,
        } = spot;
        let is_entered = self.outs.enters_item(&item);
        let put = self.index.change(self.store, |store| {
            let before = match store.named(folder, &name) {
                Named::Just(id) => store.item(id),
                Named::Nothing => None,
                // It came to be here by another name since.
                Named::Alike => return None,
            };
            store.put(folder, item).map(|id| (id, before))
        });
        let Some((id, before)) = put.flatten() else {
            self.ask_step(folder, round, Depth::Itself);
            return;
        };
        let was_entered = before.is_some_and(|item| item.kind == ItemKind::Folder && !item.away);
        match reach {
            _ if !is_entered => {}
            Reach::Back => self.ask_below(id, round),
            Reach::Below if was_entered => self.ask_below(id, round),
            _ if !was_entered && self.goes_below(folder) => {
                self.ask_step(id, round, Depth::New);
            }
            _ => {}
        }
    }

    fn ask_step(&mut self, folder: ItemId, round: Option<u64>, depth: Depth) {
        self.rounds.add(round, 1);
        self.steps.push_back(Step {
            folder,
            round,
            depth,
        });
    }

    /// Asks for a folder that is known, with all that is in it. That is a walk, and can wait.
    fn ask_below(&mut self, folder: ItemId, round: Option<u64>) {
        let is_it = |step: &Step| step.folder == folder && step.depth == Depth::All;
        // One that waits already is before this one in its round or in an earlier one, which this waits for.
        if self.later.iter().any(is_it) {
            return;
        }
        self.rounds.add(round, 1);
        self.later.push_back(Step {
            folder,
            round,
            depth: Depth::All,
        });
    }
}

/// Whether it looks like the short name that Windows makes for a long one (`ALONGN~1.TXT`). A change may be
/// told by either, and only the long one is in a store.
pub(super) fn may_be_short(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.windows(2)
        .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(event: u64) -> TreeMark {
        TreeMark {
            event,
            journal: [1; 16],
        }
    }

    #[test]
    fn the_mark_stops_before_what_is_not_read() {
        let mut rounds = Rounds::from(Some(mark(10)));
        let first = rounds.begin(Some(mark(20)), false);
        rounds.add(Some(first), 2);
        let second = rounds.begin(Some(mark(30)), false);
        rounds.add(Some(second), 1);
        rounds.done(Some(second));
        rounds.done(Some(first));
        assert_eq!(rounds.mark, Some(mark(10)));
        assert!(rounds.is_open());
        rounds.done(Some(first));
        assert_eq!(rounds.mark, Some(mark(30)));
        assert!(!rounds.is_open());

        // One that has nothing to be read moves it on at once.
        rounds.begin(Some(mark(40)), false);
        rounds.settle();
        assert_eq!(rounds.mark, Some(mark(40)));
    }

    #[test]
    fn without_all_that_was_before_no_mark_holds() {
        let mut rounds = Rounds::from(None);
        for event in 0..100 {
            rounds.begin(Some(mark(event)), false);
            rounds.settle();
        }
        assert_eq!(rounds.mark, None);
        // They are not kept one by one.
        assert_eq!(rounds.all.len(), 1);
        rounds.is_sound = true;
        rounds.settle();
        assert_eq!(rounds.mark, Some(mark(99)));
    }

    #[test]
    fn what_nobody_will_tell_again_is_known_until_it_is_read() {
        let mut rounds = Rounds::from(Some(mark(1)));
        let number = rounds.begin(None, true);
        rounds.add(Some(number), 1);
        assert!(rounds.owes());
        rounds.done(Some(number));
        assert!(!rounds.owes());
        assert_eq!(rounds.mark, Some(mark(1)));
    }

    #[test]
    fn many_names_are_a_folder_and_those_to_be_looked_at_below_stay() {
        let mut gathered = Gathered::default();
        let folder = Path::new("a");
        gathered.add(folder, "deep".as_ref(), true, Duration::ZERO);
        for number in 0..1_000 {
            let name = number.to_string();
            gathered.add(folder, name.as_ref(), false, Duration::ZERO);
        }
        assert_eq!(gathered.due, Some(MOMENT));
        let (folders, _) = gathered.take();
        let names = &folders[folder];
        assert!(names.is_all);
        assert_eq!(names.each.keys().collect::<Vec<_>>(), ["deep"]);
        assert!(gathered.is_empty());
    }

    #[test]
    fn what_was_told_below_a_folder_goes_with_its_name() {
        let mut gathered = Gathered::default();
        for folder in ["a", "a/b", "ab"] {
            gathered.add(Path::new(folder), "x".as_ref(), false, Duration::ZERO);
        }
        gathered.rename(Path::new("a"), Path::new("n"));
        let (folders, _) = gathered.take();
        let mut paths: Vec<&PathBuf> = folders.keys().collect();
        paths.sort();
        let expected = [
            Path::new("ab").to_path_buf(),
            "n".into(),
            Path::new("n").join("b"),
        ];
        assert_eq!(paths, expected.iter().collect::<Vec<_>>());
    }

    #[test]
    fn short_names_are_known_by_their_form() {
        for (name, short) in [
            ("ALONGN~1.TXT", true),
            ("PROGRA~2", true),
            ("~lock", false),
            ("a~b", false),
            ("~$1.docx", false),
            ("plain", false),
        ] {
            assert_eq!(may_be_short(name.as_ref()), short, "{name}");
        }
    }
}
