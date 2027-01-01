//! The places that got their labels and tags with the files that came there: by a job, or by another program,
//! which a look at the folder found out. The file itself may have shown there before, without them. A list in
//! the order of the labels puts such a row where it belongs, and leaves one where it is that the user labeled
//! there ([`crate::pane`]).

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use rf_core::VPath;

use super::next_serial;

/// The most places that are kept, of all times together, and of how many times. The lists ask each time.
const MOST_PLACES: usize = 10_000;
const MOST_TIMES: usize = 64;

/// See the module's documentation. A clone is shared until something else comes.
#[derive(Clone, Default)]
pub(crate) struct Came {
    /// When something came last: a later time is a larger number, in every store of this run.
    last: u64,
    /// The last time of those whose places are not kept.
    lost: u64,
    /// The places of the times since, the newest at the end.
    kept: Arc<VecDeque<(u64, Arc<[VPath]>)>>,
}

/// Where the files are is not for the log.
impl fmt::Debug for Came {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Came")
            .field("last", &self.last)
            .finish_non_exhaustive()
    }
}

impl Came {
    /// When something came last.
    pub(crate) fn last(&self) -> u64 {
        self.last
    }

    /// Something came to `places`, or went from there, now.
    pub(super) fn note(&mut self, places: impl IntoIterator<Item = VPath>) {
        let places: Arc<[VPath]> = places.into_iter().take(MOST_PLACES + 1).collect();
        if places.is_empty() {
            return;
        }
        self.last = next_serial();
        let kept = Arc::make_mut(&mut self.kept);
        kept.push_back((self.last, places));
        let mut count: usize = kept.iter().map(|(_, places)| places.len()).sum();
        while (count > MOST_PLACES || kept.len() > MOST_TIMES)
            && let Some((time, places)) = kept.pop_front()
        {
            count -= places.len();
            self.lost = time;
        }
    }

    /// The places that something came to after `time`; `None` when they are not kept.
    pub(crate) fn since(&self, time: u64) -> Option<impl Iterator<Item = &VPath>> {
        let kept = self.kept.iter().filter(move |(at, _)| *at > time);
        (time >= self.lost).then(|| kept.flat_map(|(_, places)| places.iter()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::disks::DiskSeen;
    use super::super::meet::Met;
    use super::super::tests::{at, give, items, moved_by_a_job};
    use super::super::{Label, Proof, Stickers};
    use super::*;

    fn places(names: &[&str]) -> Vec<VPath> {
        names.iter().map(|name| at(name)).collect()
    }

    /// In the order of their names.
    fn since(came: &Came, time: u64) -> Option<Vec<VPath>> {
        let places = came.since(time)?;
        let mut places: Vec<VPath> = places.cloned().collect();
        places.sort();
        Some(places)
    }

    #[test]
    fn what_came_last_is_kept() {
        let mut came = Came::default();
        assert_eq!(since(&came, 0), Some(Vec::new()));
        came.note([]);
        assert_eq!(came.last(), 0);
        came.note(places(&["a/1", "a/2"]));
        let before = came.clone();
        came.note(places(&["b/1"]));
        assert_eq!(since(&came, 0), Some(places(&["a/1", "a/2", "b/1"])));
        assert_eq!(since(&came, before.last()), Some(places(&["b/1"])));
        assert_eq!(since(&came, came.last()), Some(Vec::new()));
        // A list may know of more than one that it was made of.
        assert_eq!(since(&before, came.last()), Some(Vec::new()));
        assert_eq!(since(&before, 0), Some(places(&["a/1", "a/2"])));
        // So may another store.
        let mut other = Came::default();
        other.note(places(&["c/1"]));
        assert_eq!(since(&other, came.last()), Some(places(&["c/1"])));
    }

    #[test]
    fn no_more_is_kept_than_fits() {
        let many = |count: usize| vec![at("a/1"); count];
        let count = |came: &Came, time| came.since(time).map(Iterator::count);
        let mut came = Came::default();
        came.note(many(MOST_PLACES + 1));
        assert_eq!(count(&came, 0), None);
        let first = came.last();
        came.note(many(MOST_PLACES));
        assert_eq!(count(&came, first), Some(MOST_PLACES));
        let second = came.last();
        came.note(many(1));
        assert_eq!(count(&came, first), None, "the older ones went");
        assert_eq!(count(&came, second), Some(1));
        for _ in 0..MOST_TIMES {
            came.note(many(1));
        }
        assert_eq!(count(&came, second), None);
        assert_eq!(came.kept.len(), MOST_TIMES);
    }

    /// What the user labels did not come, nor did what was only looked at.
    #[test]
    fn what_is_elsewhere_now_has_come() {
        let disk = |root| DiskSeen::new(Some("one".to_owned()), at(root), true);
        let mut all = Stickers::default();
        all.disk_seen(&disk("old"));
        all.change(&items("old", &["1", "dir/"]), &give(Label::Red));
        all.change(&items("old/dir/b", &["2"]), &give(Label::Blue));
        let proof = Proof::default();
        let as_of = None;
        let looked_at = |path| Met::Renewed {
            path: at(path),
            proof,
            as_of,
        };
        all.meet_them(["old/1", "old/dir"].map(looked_at).to_vec());
        assert_eq!(all.came().last(), 0);

        // A folder takes along what is in it.
        let moved = |from: &str, to: &str| Met::Moved {
            from: at(from),
            to: at(to),
            proof,
            as_of,
        };
        all.meet_them(vec![
            moved("old/1", "old/3"),
            moved("old/dir", "old/new"),
            moved("old/none", "old/4"),
        ]);
        let came = ["old/1", "old/3", "old/dir", "old/new", "old/new/b/2"];
        assert_eq!(since(all.came(), 0), Some(places(&came)));
        let before = all.came().last();
        moved_by_a_job(&mut all, &[("old/new/b", "old/c")]);
        let came = ["old/c/2", "old/new/b/2"];
        assert_eq!(since(all.came(), before), Some(places(&came)));

        // So does a disk that has another place by now.
        let before = all.came().last();
        let here = disk("new");
        all.disk_seen(&here);
        assert_eq!(since(all.came(), before), Some(Vec::new()));
        all.disk_seen(&DiskSeen {
            left: vec![at("old")],
            ..here
        });
        let came = ["new/3", "new/c/2", "new/new"];
        assert_eq!(since(all.came(), before), Some(places(&came)));
    }
}
