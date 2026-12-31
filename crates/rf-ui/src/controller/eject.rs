//! Carries out 꺼내기 (MACX-04, [`crate::state::EJECT_COMMAND`]): every window lets go of the files it has
//! open on the drive, then a worker has the system eject it, and every window learns whether it went.
//! The list of the drives may be older than the disk, so that a worker first asks the system for all
//! that goes with it.

use std::time::Duration;

use rf_core::VPath;
use rf_platform::eject::{all_of, eject, is_mounted};

use super::{Controller, find_places_for, spawn_worker};
use crate::jobs::JobEffect;
use crate::state::{Effect, is_on};
use crate::{windows, words};

/// How long a disk may take to go before a note says that it is on its way.
const EJECT_SHOWS_AFTER: Duration = Duration::from_secs(1);

impl Controller {
    /// Ejects the disk whose volumes are mounted at `roots`, which shows as `name`.
    pub(super) fn eject(&self, roots: Vec<VPath>, name: String) {
        let id = self.id;
        let going = roots.clone();
        windows::post_all(move |c| c.let_go_of(&going));
        let (going, shown) = (roots.clone(), name.clone());
        slint::Timer::single_shot(EJECT_SHOWS_AFTER, move || {
            windows::post_or_active(id, move |c| {
                c.update(|state| state.eject_goes_on(&going, &shown));
            });
        });
        // After it, in the order they were posted; and whichever window is left then.
        windows::post_or_active(id, move |c| {
            if c.stays(&roots, &name) {
                return;
            }
            spawn_worker(id, "rf-ui-eject", move || {
                let all = all_of(&roots);
                windows::post_or_active(id, move |c| c.eject_all(roots.len(), all, name));
            });
        });
    }

    /// Goes on with all that goes with the disk `name`, whose volumes are mounted at `roots`: the first
    /// `known` of them were asked for, and every window lets go of the others now.
    fn eject_all(&self, known: usize, roots: Vec<VPath>, name: String) {
        let id = self.id;
        let more = roots.get(known..).unwrap_or_default().to_vec();
        let state = self.state.borrow();
        let name = match state.as_ref() {
            Some(state) => state.eject_name(&name, &more),
            None => name,
        };
        drop(state);
        if !more.is_empty() {
            windows::post_all(move |c| c.let_go_of(&more));
        }
        windows::post_or_active(id, move |c| {
            if c.stays(&roots, &name) {
                return;
            }
            spawn_worker(id, "rf-ui-eject", move || {
                let result = eject(&roots);
                // Some may have gone although one is in use.
                let went = |root: &&VPath| !is_mounted(root);
                let gone: Vec<VPath> = roots.iter().filter(went).cloned().collect();
                windows::post_all(move |c| c.update(|state| state.ejected(&roots, &gone)));
                windows::post_or_active(id, move |c| {
                    find_places_for(windows::in_order());
                    c.update(|state| state.eject_said(&name, result));
                });
            });
        });
    }

    /// Whether the disk `name`, whose volumes are at `roots`, is not to go after all, which is said
    /// then: a job may have begun there since it was asked for.
    fn stays(&self, roots: &[VPath], name: &str) -> bool {
        let state = self.state.borrow();
        let waits = state
            .as_ref()
            .and_then(|state| state.eject_waits(roots, name));
        drop(state);
        let Some(notice) = waits else {
            return false;
        };
        let roots = roots.to_vec();
        windows::post_all(move |c| c.update(|state| state.ejected(&roots, &[])));
        self.apply(vec![notice]);
        true
    }

    /// Says that the job `effect` is not started, for the disk that it would work on is being ejected;
    /// `None` when it may start.
    pub(super) fn held_by_eject(&self, effect: &JobEffect) -> Option<Effect> {
        let next = |redone: bool| {
            let engine = self.jobs.engine();
            let mut records = if redone {
                engine.redo_history()
            } else {
                engine.undo_history()
            };
            records.pop()
        };
        let state = self.state.borrow();
        let held = !state.as_ref()?.may_run(effect, next);
        held.then(|| Effect::Notice(words::eject_under_way().to_owned()))
    }

    /// The viewers that show a file of the volumes at `roots` close, and nothing else of them is read.
    pub(super) fn let_go_of(&self, roots: &[VPath]) {
        let is_there = |path: &VPath| is_on(path, roots);
        if self.text_file().is_some_and(|path| is_there(&path)) {
            self.close_text();
        }
        if self.pdf_file().is_some_and(|path| is_there(&path)) {
            self.close_pdf();
        }
        if self.photo_file().is_some_and(|path| is_there(&path)) {
            self.close_photos();
        }
        let compared = self.compare.folders();
        if compared.is_some_and(|folders| folders.iter().any(is_there)) {
            self.close_compare();
        }
        if self.dups.folders().iter().any(is_there) {
            self.close_dups();
        }
        self.update(|state| state.let_go_of(roots));
        self.schedule_facts();
        self.schedule_thumbs();
        self.schedule_icons();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rf_jobs::{JobId, JobSpec, TransferMode, TransferOptions, TransferSpec};

    use super::super::testkit::Bench;
    use super::*;
    use crate::jobs::Started;
    use crate::words::JobWork;

    fn told(bench: &Bench) -> Vec<VPath> {
        let c = bench.controller();
        c.state
            .borrow()
            .as_ref()
            .expect("a state")
            .ejecting()
            .to_vec()
    }

    /// The list of the drives may be older than the disk: a volume of it that nobody has asked for is
    /// let go of too, and keeps the disk while a job works there.
    #[test]
    fn all_that_goes_with_a_disk_is_let_go_of() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let folder = |name: &str| VPath::local(dir.path().join(name)).expect("a local path");
        // The volumes are not there: the worker finds nothing to take out, whatever disk the temporary
        // folder is on.
        for name in ["left", "right"] {
            std::fs::create_dir(dir.path().join(name)).expect("a folder");
        }
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        let bench = Bench::new(dir.path(), &left, &right, &[], (1280.0, 800.0));
        let c = bench.controller();
        let both = vec![folder("usb"), folder("store")];

        c.let_go_of(&both[..1]);
        c.eject_all(1, both.clone(), "USB".to_owned());
        assert_eq!(told(&bench), both[..1]);
        windows::run_posted();
        assert_eq!(told(&bench), both);
        c.update(|state| state.ejected(&both, &[]));

        let copy = TransferSpec::into_dir(
            TransferMode::Copy,
            &[folder("right").join("a.txt").expect("a name")],
            &both[1],
            TransferOptions::default(),
        );
        c.update(|state| {
            state.track(Started {
                id: JobId(1),
                spec: Some(Arc::new(JobSpec::Transfer(copy.expect("a transfer")))),
                work: JobWork::Copy,
                origin: None,
                via_history: false,
            });
            Vec::new()
        });
        c.let_go_of(&both[..1]);
        c.eject_all(1, both, "USB".to_owned());
        // The answer is posted by what was posted.
        windows::run_posted();
        windows::run_posted();
        assert_eq!(told(&bench), [], "the disk stays, and is free again");
        bench.finish();
    }
}
