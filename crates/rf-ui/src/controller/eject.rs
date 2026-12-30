//! Carries out 꺼내기 (MACX-04, [`crate::state::EJECT_COMMAND`]): every window lets go of the files it has
//! open on the drive, then a worker has the system eject it, and every window learns whether it went.

use rf_core::VPath;
use rf_platform::eject::{eject, is_mounted};

use super::{Controller, find_places_for, spawn_worker};
use crate::jobs::JobEffect;
use crate::state::{Effect, is_on};
use crate::{windows, words};

impl Controller {
    /// Ejects the disk whose volumes are mounted at `roots`, which shows as `name`.
    pub(super) fn eject(&self, roots: Vec<VPath>, name: String) {
        let id = self.id;
        let going = roots.clone();
        windows::post_all(move |c| c.let_go_of(&going));
        // After it, in the order they were posted; and whichever window is left then.
        windows::post_or_active(id, move |c| {
            // A job may have begun since the disk was asked for.
            let waits = |c: &Controller| c.state.borrow().as_ref()?.eject_waits(&roots, &name);
            if let Some(notice) = waits(c) {
                windows::post_all(move |c| c.update(|state| state.ejected(&roots, &[])));
                c.apply(vec![notice]);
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
