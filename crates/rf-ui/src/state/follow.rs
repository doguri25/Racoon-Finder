//! What the app keeps of a folder goes on under its new name when a job of the app renames it (a
//! rename, the joining of split names, and the undo and the redo of both): the tabs in the folder and
//! below it stay where they are, and so do the places Back and Forward lead to, the closed tabs, the
//! favorites, the recent folders and targets, and the folders' views.
//!
//! A watch tells of a folder that went away, and not where to. When it does so before the job has
//! ended, the tab has left for a folder above by then ([`AppState::found_existing`]); it is noted, and
//! comes back when the job says where the folder is.

use std::collections::{HashMap, HashSet};
use std::iter::successors;

use rf_core::VPath;
use rf_jobs::{JobId, JobReport, UndoRecord};

use super::{AppState, Effect};
use crate::history::Way;
use crate::pane::Pane;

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

/// Where places are now, by where they were before a job gave folders other names: those that the
/// job has moved.
#[derive(Debug, Default)]
pub(crate) struct Moved(HashMap<VPath, VPath>);

impl Moved {
    /// Where `places` are after `renames`, done in that order.
    ///
    /// The renames can be very many, and most have to do with none of the places: each is looked up
    /// among the folders above them, once.
    fn by<'a>(
        renames: impl Iterator<Item = (&'a VPath, &'a VPath)>,
        places: impl Iterator<Item = VPath>,
    ) -> Moved {
        let mut now: HashMap<VPath, VPath> = places.map(|place| (place.clone(), place)).collect();
        let mut above: HashSet<VPath> = now.keys().flat_map(with_holders).collect();
        for (from, to) in renames {
            if !above.contains(from) {
                continue;
            }
            for place in now.values_mut() {
                if let Some(there) = after(place, from, to) {
                    above.extend(with_holders(&there));
                    *place = there;
                }
            }
        }
        now.retain(|was, now| was != now);
        Moved(now)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Where the place `was` is now, if it has moved.
    pub(crate) fn now(&self, was: &VPath) -> Option<&VPath> {
        self.0.get(was)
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

/// `path` and all that it is in: the folders above it, and the files of the archives.
fn with_holders(path: &VPath) -> impl Iterator<Item = VPath> + use<> {
    successors(Some(path.clone()), |path| {
        path.parent().or_else(|| path.holder())
    })
}

/// Where `path` is after `from` became `to`; `None` when it is neither that nor in it.
fn after(path: &VPath, from: &VPath, to: &VPath) -> Option<VPath> {
    if path == from {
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
        Some(UndoRecord::RenamedMany { items }) => {
            items.iter().map(|item| (&item.from, &item.to)).collect()
        }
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
            let moved = Moved::by(renames.into_iter(), places.into_iter());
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
    use super::*;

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
        Moved::by(
            renames.iter().map(|(from, to)| (from, to)),
            places.iter().cloned(),
        )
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

    #[test]
    fn a_rename_and_the_way_back_move_nothing() {
        let moved = moved(&[("a", "b"), ("b", "a")], &[at("a/c")]);
        assert!(moved.is_empty());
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
