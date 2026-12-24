//! Carries out 꺼내기 (MACX-04, [`crate::state::EJECT_COMMAND`]): every window lets go of the files it has
//! open on the drive, then a worker has the system eject it, and every window learns whether it went.

use rf_core::VPath;
use rf_platform::eject::eject;

use super::{Controller, find_places_for, post, spawn_worker};
use crate::windows;

impl Controller {
    /// Ejects the drive `root`, which shows as `name`.
    pub(super) fn eject(&self, root: VPath, name: String) {
        let id = self.id;
        let gone = root.clone();
        windows::post_all(move |c| c.let_go_of(&gone));
        // After it, in the order they were posted.
        post(id, move |_| {
            spawn_worker(id, "rf-ui-eject", move || {
                let result = eject(&root);
                let gone = result.is_ok();
                windows::post_all(move |c| c.update(|state| state.ejected(&root, gone)));
                windows::post_or_active(id, move |c| {
                    if gone {
                        find_places_for(windows::in_order());
                    }
                    c.update(|state| state.eject_said(&name, result));
                });
            });
        });
    }

    /// The viewers that show a file of the drive `root` close, and nothing else of it is read.
    fn let_go_of(&self, root: &VPath) {
        let is_there = |path: &VPath| path.outermost().starts_with(root);
        if self.text_file().is_some_and(|path| is_there(&path)) {
            self.close_text();
        }
        if self.pdf_file().is_some_and(|path| is_there(&path)) {
            self.close_pdf();
        }
        if self.photo_file().is_some_and(|path| is_there(&path)) {
            self.close_photos();
        }
        self.update(|state| {
            state.let_go_of(root);
            Vec::new()
        });
        self.schedule_facts();
        self.schedule_thumbs();
    }
}
