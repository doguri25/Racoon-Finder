//! The sums of folders that are known, for as long as the app runs: never more than so many, the oldest
//! going first. A folder is done after all that is below it, so those at the top, which are what is asked
//! for most, stay longest.
//!
//! What has changed since is marked, up to the top: the sum is still shown, and counted again in time.

use std::collections::{BTreeMap, HashSet};
use std::ops::Bound;
use std::path::MAIN_SEPARATOR;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_core::VPath;

use super::Sum;
use crate::path_key::path_key;

/// How many sums are written or marked while the lock is held once.
pub(super) const AT_ONCE: usize = 1_000;

/// How many folders a walk notes as changed while it goes. With more, all it finds is taken for changed.
const MOST_NOTED: usize = 10_000;

/// What a folder is found by. The top folder of a volume has none of the separators at its end, as it is
/// written among the keys of what is in it ([`keys_of_holders`](crate::path_key::keys_of_holders)).
pub(super) fn key_of(folder: &VPath) -> Arc<str> {
    let key = path_key(folder);
    key.trim_end_matches(MAIN_SEPARATOR).into()
}

/// What the sum of a folder is worth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Worth {
    Good,
    /// Something in the folder has changed since.
    Changed,
    /// There is more to be read than is in it: the time was up, or what the system asks about may be read
    /// by now. It is worth to count it again at once.
    Short,
}

struct One {
    sum: Sum,
    /// When it was counted.
    counted: Instant,
    /// The age of the oldest sum that is in it.
    as_of: Instant,
    worth: Worth,
    /// Its place in the order they came in.
    number: u64,
}

/// What is known of a folder to one who may count it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Known {
    /// Nothing that holds: count it.
    No,
    /// It holds this much, as of then.
    Good(Sum, Instant),
    /// It has changed, and is not to be counted again before this.
    NotBefore(Instant),
}

pub(super) struct Kept {
    /// The most there are.
    most: usize,
    /// From what age on a sum is not good any more.
    old: Duration,
    /// How long after a folder was counted it is counted again when it has changed.
    again: Duration,
    all: BTreeMap<Arc<str>, One>,
    by_age: BTreeMap<u64, Arc<str>>,
    next: u64,
    walks: Vec<Noted>,
    /// What went, and may still be among `all`.
    gone: Vec<Gone>,
}

/// A folder that went with its disk. What was known of it holds no more from then on, and is taken out
/// a part at a time, for there may be a lot of it.
struct Gone {
    root: Arc<str>,
    /// Those with a number below this are from before it went.
    before: u64,
    /// Those up to this are taken out already.
    up_to: Option<Arc<str>>,
}

impl Gone {
    fn has(&self, key: &str, one: &One) -> bool {
        let below = key.strip_prefix(&*self.root);
        let is_in = below.is_some_and(|rest| rest.is_empty() || rest.starts_with(MAIN_SEPARATOR));
        is_in && one.number < self.before
    }
}

/// What has changed while a walk goes: what it finds of these may be from before.
struct Noted {
    walk: u64,
    folders: HashSet<Arc<str>>,
    /// These with all that is below them.
    trees: HashSet<Arc<str>>,
    /// More than it can note.
    all: bool,
    /// These are not there any more, with all that was below them.
    gone: HashSet<Arc<str>>,
}

/// Whether the folder `key`, or one that it is in, is among `trees`.
fn is_in(key: &str, trees: &HashSet<Arc<str>>) -> bool {
    let above = |key: &str| key.rfind(MAIN_SEPARATOR);
    let mut ways = std::iter::successors(Some(key), |key| above(key).map(|end| &key[..end]));
    !trees.is_empty() && ways.any(|way| trees.contains(way))
}

impl Noted {
    fn note(&mut self, keys: &[Arc<str>], trees: bool) {
        let noted = if trees {
            &mut self.trees
        } else {
            &mut self.folders
        };
        noted.extend(keys.iter().cloned());
        if self.folders.len() + self.trees.len() > MOST_NOTED {
            self.all = true;
            self.folders.clear();
            self.trees.clear();
        }
    }

    fn has(&self, key: &str) -> bool {
        self.all || self.folders.contains(key) || is_in(key, &self.trees)
    }
}

impl Kept {
    pub(super) fn new(most: usize, old: Duration, again: Duration) -> Kept {
        Kept {
            most,
            old,
            again,
            all: BTreeMap::new(),
            by_age: BTreeMap::new(),
            next: 0,
            walks: Vec::new(),
            gone: Vec::new(),
        }
    }

    fn one(&self, key: &str) -> Option<&One> {
        let one = self.all.get(key)?;
        let went = self.gone.iter().any(|gone| gone.has(key, one));
        (!went).then_some(one)
    }

    /// The sum of a folder, and whether it is stale.
    pub(super) fn get(&self, key: &str, now: Instant) -> Option<(Sum, bool)> {
        let one = self.one(key)?;
        Some((one.sum, one.worth != Worth::Good || self.is_old(one, now)))
    }

    pub(super) fn look_up(&self, key: &str, now: Instant) -> Known {
        let Some(one) = self.one(key) else {
            return Known::No;
        };
        match one.worth {
            Worth::Good if !self.is_old(one, now) => Known::Good(one.sum, one.as_of),
            Worth::Changed if now.duration_since(one.counted) < self.again => {
                // What cannot be added up is further off than anybody waits.
                let then = one.counted.checked_add(self.again);
                then.map_or(Known::No, Known::NotBefore)
            }
            _ => Known::No,
        }
    }

    fn is_old(&self, one: &One, now: Instant) -> bool {
        now.duration_since(one.as_of) >= self.old
    }

    /// The walk `walk` begins: what changes from now on is noted for it, until it [ends](Kept::end).
    pub(super) fn begin(&mut self, walk: u64) {
        self.walks.push(Noted {
            walk,
            folders: HashSet::new(),
            trees: HashSet::new(),
            all: false,
            gone: HashSet::new(),
        });
    }

    pub(super) fn end(&mut self, walk: u64) {
        self.walks.retain(|noted| noted.walk != walk);
    }

    /// The walk `walk` has found `sums`, in the order the folders were done. What was known already is in
    /// them, as of `as_of`. No more than [`AT_ONCE`].
    pub(super) fn insert(
        &mut self,
        walk: u64,
        sums: impl IntoIterator<Item = (Arc<str>, Sum)>,
        as_of: Option<Instant>,
    ) {
        let now = Instant::now();
        let as_of = as_of.map_or(now, |then| then.min(now));
        let noted = self.walks.iter().find(|noted| noted.walk == walk);
        for (key, sum) in sums {
            if noted.is_some_and(|noted| is_in(&key, &noted.gone)) {
                continue;
            }
            let changed = noted.is_some_and(|noted| noted.has(&key));
            let one = One {
                sum,
                counted: now,
                as_of,
                worth: if changed { Worth::Changed } else { Worth::Good },
                number: self.next,
            };
            self.by_age.insert(self.next, Arc::clone(&key));
            self.next += 1;
            if let Some(before) = self.all.insert(key, one) {
                self.by_age.remove(&before.number);
            }
        }
        while self.all.len() > self.most
            && let Some((_, key)) = self.by_age.pop_first()
        {
            self.all.remove(&key);
        }
    }

    /// The time was up before the folder `key` was done, which has its sum by now.
    pub(super) fn cut_short(&mut self, key: &str) {
        if let Some(one) = self.all.get_mut(key) {
            one.worth = Worth::Short;
        }
    }

    /// The sums of the folders `keys` are worth no more than `worth`. No more than [`AT_ONCE`].
    pub(super) fn mark(&mut self, keys: &[Arc<str>], worth: Worth) {
        for key in keys {
            if let Some(one) = self.all.get_mut(key) {
                one.worth = one.worth.max(worth);
            }
        }
        for walk in &mut self.walks {
            walk.note(keys, false);
        }
    }

    /// The sums of what is below the folder `key` are not good any more. It marks [`AT_ONCE`] at most,
    /// those behind `from`, and says which was the last of them while there may be more.
    pub(super) fn mark_below(
        &mut self,
        key: &Arc<str>,
        from: Option<&Arc<str>>,
    ) -> Option<Arc<str>> {
        if from.is_none() {
            for walk in &mut self.walks {
                walk.note(std::slice::from_ref(key), true);
            }
        }
        let top = format!("{key}{MAIN_SEPARATOR}");
        let start = from.map_or(Bound::Included(top.as_str()), |from| Bound::Excluded(from));
        let mut last = None;
        let mut marked = 0;
        for (key, one) in self.all.range_mut::<str, _>((start, Bound::Unbounded)) {
            if !key.starts_with(&top) {
                return None;
            }
            one.worth = one.worth.max(Worth::Changed);
            marked += 1;
            if marked == AT_ONCE {
                last = Some(Arc::clone(key));
                break;
            }
        }
        last
    }
}

// What goes with a disk.
impl Kept {
    /// The folder `key` goes with its disk: nothing is known any more of it and of what is below it, and
    /// what the walks that go now find there is not taken. What is counted there later is of another disk.
    /// [`Kept::forget`] does the work of it.
    pub(super) fn leave(&mut self, key: Arc<str>) {
        for walk in &mut self.walks {
            walk.gone.insert(Arc::clone(&key));
        }
        self.gone.retain(|gone| gone.root != key);
        self.gone.push(Gone {
            root: key,
            before: self.next,
            up_to: None,
        });
    }

    /// Takes some of what went out, and says whether there may be more of it. It looks at [`AT_ONCE`] at
    /// most.
    pub(super) fn forget(&mut self) -> bool {
        let Some(mut gone) = self.gone.pop() else {
            return false;
        };
        let top = format!("{}{MAIN_SEPARATOR}", gone.root);
        let start = match &gone.up_to {
            Some(key) => Bound::Excluded(&**key),
            None => Bound::Included(top.as_str()),
        };
        let behind = self.all.range::<str, _>((start, Bound::Unbounded));
        let below = behind.take_while(|(key, _)| key.starts_with(&top));
        let some = below.take(AT_ONCE).map(|(key, _)| Arc::clone(key));
        let mut keys: Vec<Arc<str>> = some.collect();
        let last = (keys.len() == AT_ONCE).then(|| keys.last().cloned());
        keys.push(Arc::clone(&gone.root));
        for key in &keys {
            if let Some(one) = self.all.get(key)
                && gone.has(key, one)
            {
                self.by_age.remove(&one.number);
                self.all.remove(key);
            }
        }
        if let Some(last) = last {
            gone.up_to = last;
            self.gone.push(gone);
        }
        !self.gone.is_empty()
    }
}

#[cfg(test)]
impl Kept {
    pub(super) fn len(&self) -> usize {
        self.all.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(3600);

    fn key(way: &str) -> Arc<str> {
        way.replace('/', std::path::MAIN_SEPARATOR_STR).into()
    }

    fn with(ways: impl IntoIterator<Item = String>) -> Kept {
        let mut kept = Kept::new(100_000, LONG, Duration::ZERO);
        let sums = ways.into_iter().map(|way| (key(&way), Sum::NONE));
        kept.insert(0, sums, None);
        kept
    }

    fn is_stale(kept: &Kept, way: &str) -> bool {
        let found = kept.get(&key(way), Instant::now());
        found.expect("a sum").1
    }

    #[test]
    fn all_below_a_folder_is_marked_a_part_at_a_time() {
        let many = AT_ONCE * 2 + 5;
        let beside = ["/a", "/a b/c", "/a0/c", "/b/c"].map(str::to_owned);
        let mut kept = with((0..many).map(|one| format!("/a/{one:05}")).chain(beside));
        let mut from = None;
        let mut times = 0;
        loop {
            times += 1;
            from = kept.mark_below(&key("/a"), from.as_ref());
            if from.is_none() {
                break;
            }
        }
        assert_eq!(times, 3);
        assert!((0..many).all(|one| is_stale(&kept, &format!("/a/{one:05}"))));
        for way in ["/a", "/a b/c", "/a0/c", "/b/c"] {
            assert!(!is_stale(&kept, way), "{way}");
        }
        // The top of a Unix system has an empty key.
        let mut kept = with(["/a", "/b/c"].map(str::to_owned));
        assert_eq!(kept.mark_below(&key(""), None), None);
        assert!(is_stale(&kept, "/a") && is_stale(&kept, "/b/c"));
    }

    fn add(kept: &mut Kept, walk: u64, ways: &[&str]) {
        let sums = ways.iter().map(|way| (key(way), Sum::NONE));
        kept.insert(walk, sums, None);
    }

    /// The folders that something is known of.
    fn known(kept: &Kept) -> Vec<Arc<str>> {
        let is_known = |key: &&Arc<str>| kept.get(key, Instant::now()).is_some();
        kept.all.keys().filter(is_known).cloned().collect()
    }

    #[test]
    fn what_went_is_unknown_at_once_and_taken_out_a_part_at_a_time() {
        let many = AT_ONCE + 5;
        let beside = ["/a", "/a b/c", "/b"].map(str::to_owned);
        let mut kept = with((0..many).map(|one| format!("/a/{one:05}")).chain(beside));
        kept.leave(key("/a"));
        assert_eq!(known(&kept), [key("/a b/c"), key("/b")]);
        assert_eq!(kept.look_up(&key("/a/00001"), Instant::now()), Known::No);
        assert_eq!(kept.all.len(), many + 3, "that is for later");
        // Another disk is there before that is done.
        add(&mut kept, 0, &["/a/00001", "/a/new"]);
        let now = [key("/a b/c"), key("/a/00001"), key("/a/new"), key("/b")];
        assert_eq!(known(&kept), now);
        assert!(kept.forget());
        assert!(!kept.forget() && !kept.forget());
        let left: Vec<_> = kept.all.keys().cloned().collect();
        assert_eq!(left, now);
        assert_eq!(kept.by_age.len(), 4);
        // That one goes too, and another with it, while it is at it.
        kept.leave(key("/a"));
        kept.leave(key("/b"));
        kept.leave(key("/a"));
        assert!(kept.forget() && !kept.forget());
        assert_eq!(known(&kept), [key("/a b/c")]);
        assert_eq!((kept.all.len(), kept.by_age.len()), (1, 1));
        // The top of a Unix system has an empty key.
        kept.leave(key(""));
        assert_eq!(known(&kept), []);
        assert!(!kept.forget() && kept.all.is_empty());
    }

    #[test]
    fn what_a_walk_has_found_on_a_disk_that_went_is_not_taken() {
        let mut kept = with([]);
        kept.begin(1);
        kept.leave(key("/a"));
        add(&mut kept, 1, &["/a", "/a/b", "/a b"]);
        assert_eq!(known(&kept), [key("/a b")]);
        // A walk that begins later finds what is there then.
        kept.begin(2);
        add(&mut kept, 2, &["/a", "/a/b", "/a b"]);
        assert_eq!(known(&kept).len(), 3);
        kept.forget();
        assert_eq!(known(&kept).len(), 3);
    }

    #[test]
    fn what_changes_while_a_walk_goes_is_noted_for_it_alone() {
        let mut kept = with([]);
        let add = |kept: &mut Kept, walk: u64, way: &str| {
            kept.insert(walk, [(key(way), Sum::NONE)], None);
            is_stale(kept, way)
        };
        kept.mark(&[key("/a")], Worth::Changed);
        kept.begin(1);
        assert!(!add(&mut kept, 1, "/a"), "that was before");
        kept.mark(&[key("/a")], Worth::Changed);
        kept.mark_below(&key("/t"), None);
        assert!(add(&mut kept, 1, "/a"));
        assert!(add(&mut kept, 1, "/t/u/v"));
        assert!(!add(&mut kept, 1, "/a/b") && !add(&mut kept, 1, "/tt"));
        assert!(!add(&mut kept, 2, "/a"), "another walk");
        // More than it can note.
        let many: Vec<Arc<str>> = (0..=MOST_NOTED)
            .map(|one| key(&format!("/n/{one}")))
            .collect();
        many.chunks(AT_ONCE)
            .for_each(|some| kept.mark(some, Worth::Changed));
        assert!(add(&mut kept, 1, "/a/b"));
        kept.end(1);
        assert!(!add(&mut kept, 1, "/a/b"));
    }

    #[test]
    fn a_sum_is_as_old_as_the_oldest_in_it() {
        let now = Instant::now();
        let mut kept = Kept::new(10, Duration::from_secs(300), LONG);
        kept.insert(0, [("a".into(), Sum::NONE)], Some(now));
        let soon = now + Duration::from_secs(299);
        let late = now + Duration::from_secs(300);
        assert_eq!(kept.look_up("a", soon), Known::Good(Sum::NONE, now));
        assert_eq!(kept.look_up("a", late), Known::No);
        assert_eq!(kept.get("a", late), Some((Sum::NONE, true)));
        // What has changed waits for its time, unless there is more to be read.
        kept.mark(&["a".into()], Worth::Changed);
        assert!(matches!(kept.look_up("a", soon), Known::NotBefore(_)));
        kept.mark(&["a".into()], Worth::Short);
        kept.mark(&["a".into()], Worth::Changed);
        assert_eq!(kept.look_up("a", soon), Known::No);
        // So does one whose time was up.
        kept.insert(0, [("b".into(), Sum::NONE)], Some(now));
        kept.cut_short("b");
        assert_eq!(kept.look_up("b", soon), Known::No);
        assert_eq!(kept.get("b", soon), Some((Sum::NONE, true)));
    }
}
