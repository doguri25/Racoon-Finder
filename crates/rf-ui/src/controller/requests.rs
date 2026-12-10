//! A place another program asks the app to open (WINX-05), on the thread of the event loop: the
//! window that was active last takes it ([`Controller::open_request`]) and opens it where
//! 보기 ▸ 설정 ▸ 밖에서 연 폴더 says ([`AppState::open_asked`]). A path is looked at on a worker
//! ([`Controller::look_at_asked`]), and a new window opens as 새 창 opens one
//! ([`Controller::open_asked_window`]).
//!
//! [`AppState::open_asked`]: crate::state::AppState::open_asked

use std::path::PathBuf;

use rf_core::VPath;
use rf_ipc::OpenRequest;

use super::{Controller, Early, find_folders, find_places, post, spawn_worker, with};
use crate::state::Effect;

impl Controller {
    /// Another program asks the app to open `request` in this window (WINX-05): it opens where
    /// 밖에서 연 폴더 says, and the window comes to the front. Before the window shows its
    /// folders it waits, and opens once they show ([`Controller::open`]); nothing while the app
    /// ends.
    pub fn open_request(&self, request: OpenRequest) {
        if self.state.borrow().is_none() {
            self.early.borrow_mut().push(Early::Asked(request));
            return;
        }
        let win_e = self.settings.borrow().win_e_opens;
        self.update(|state| state.open_asked(request, win_e));
    }

    /// Looks at `path`, a place another program asked the app to open, on a worker thread, and
    /// hands what is there to
    /// [`AppState::asked_looked`](crate::state::AppState::asked_looked) with `select`.
    pub(super) fn look_at_asked(&self, path: VPath, select: Vec<PathBuf>) {
        let id = self.id;
        let loader = self.loader.clone();
        spawn_worker(id, "rf-ui-asked", move || {
            let looked = loader.look_at_asked(&path);
            post(id, move |c| {
                c.update(|state| state.asked_looked(path, select, looked));
            });
        });
    }

    /// 새 창 ([`Effect::NewWindow`]), or a new window at a place another program asked the app
    /// to open ([`Effect::OpenWindow`]).
    pub(super) fn open_window(&self, effect: Effect) {
        if let Effect::OpenWindow { folder, select } = effect {
            self.open_asked_window(folder, select);
        } else {
            self.open_beside();
        }
    }

    /// Opens another main window beside this one, as 새 창 does, with its left pane at `folder`
    /// and the items of `select` selected there once they show: the place another program asked
    /// the app to open, as 밖에서 연 폴더 says. A window that cannot open (it says so) leaves the
    /// place to a new tab of this one.
    pub(super) fn open_asked_window(&self, folder: VPath, select: Vec<PathBuf>) {
        let Some((id, session)) = self.show_beside_at(Some(folder.clone())) else {
            self.update(|state| state.open_asked_in_tab(folder, &select));
            return;
        };
        with(id, |c| {
            c.early.borrow_mut().push(Early::Select(select));
            find_folders(id, c.loader.clone(), session, None);
            if c.places.borrow().is_empty() {
                find_places(id);
            }
        });
    }
}
