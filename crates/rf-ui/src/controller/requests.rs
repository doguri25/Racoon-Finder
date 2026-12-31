//! A place another program asks the app to open (WINX-05). The app's server of requests
//! ([`serve_requests`]) takes it on a thread of its own and posts it to the event loop, where
//! the window that was active last takes it ([`Controller::open_request`]) and opens it where
//! 보기 ▸ 설정 ▸ 밖에서 연 폴더 says ([`AppState::open_asked`]). A path is looked at on a worker
//! ([`Controller::look_at_asked`]), and a new window opens as 새 창 opens one
//! ([`Controller::open_asked_window`]).
//!
//! [`AppState::open_asked`]: crate::state::AppState::open_asked

use std::path::PathBuf;

use rf_core::VPath;
use rf_ipc::{Endpoint, OpenRequest, Request, Server};

use super::asked::MOST_PLACES;
use super::{Controller, Early, find_folders, find_places, resident, spawn_worker, with};
use crate::instance::{self, RequestStop};
use crate::state::Effect;
use crate::windows;

/// Serves `endpoint` (the app's, `rf_ipc::Endpoint::for_app`) on a thread of its own, for as
/// long as the [`Server`] lives: each request is posted to the event loop and answered at once
/// ([`instance::answer`]), and `stop`, the app's end, makes the answer `ENDING`. A server that
/// cannot start (on Windows, another user's app or another copy of this one, installed or
/// portable, holds the pipe's name in this session) is no server: the app goes on without one,
/// and its second starts say that it runs.
pub fn serve_requests(endpoint: Option<&Endpoint>, stop: RequestStop) -> Option<Server> {
    let endpoint = endpoint?;
    let served = rf_ipc::serve(endpoint, move |request| {
        instance::answer(&stop, || post_request(request))
    });
    served
        .inspect_err(|error| log_no_server(endpoint, error))
        .ok()
}

/// Tells why the app runs without a server of requests, where a developer or a report of a user
/// sees it.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log_no_server(endpoint: &Endpoint, error: &std::io::Error) {
    eprintln!("no requests from other programs: {endpoint}: {error}");
}

/// Hands `request` to the event loop ([`take_request`]): `false` once the loop has ended.
fn post_request(request: Request) -> bool {
    slint::invoke_from_event_loop(move || take_request(request)).is_ok()
}

/// A request another program sent, on the thread of the event loop: the window that was active
/// last opens the place ([`Controller::open_request`]), or shows, as for a second start's
/// request to show (`show.request`). Nothing when no window is open: the app is ending.
fn take_request(request: Request) {
    match request {
        Request::Open(request) => windows::with_active(|c| c.open_request(request)),
        Request::Show => windows::with_active(Controller::show_asked),
    };
}

impl Controller {
    /// Another program asks the app to open `request` in this window (WINX-05): it opens where
    /// 밖에서 연 폴더 says, and the window comes to the front. Before the window shows its
    /// folders it waits, and opens once they show ([`Controller::open`]): a window that a start
    /// at sign-in left behind the tray icon shows meanwhile. Nothing while the app ends.
    pub fn open_request(&self, request: OpenRequest) {
        self.open_request_as(request, false);
    }

    /// [`Controller::open_request`], for a request that may be one of several made at once
    /// (`among`, [`AppState::open_asked_among`](crate::state::AppState::open_asked_among)).
    pub(super) fn open_request_as(&self, request: OpenRequest, among: bool) {
        if self.state.borrow().is_none() {
            let showed = resident::start_hidden();
            self.early.borrow_mut().push(Early::Asked {
                request,
                showed,
                among,
            });
            if showed {
                self.show_in_front();
            }
            return;
        }
        let win_e = self.settings.borrow().win_e_opens;
        self.update(|state| {
            if among {
                state.open_asked_among(request, win_e)
            } else {
                state.open_asked(request, win_e)
            }
        });
    }

    /// The user is told that `left` places of one ask did not open: with those that do, once the
    /// window shows its folders.
    pub(super) fn tell_left_out(&self, left: usize) {
        if self.has_state() {
            self.update(|state| state.asked_too_many(MOST_PLACES, left));
        } else {
            self.early.borrow_mut().push(Early::LeftOut(left));
        }
    }

    /// Looks at the path of `asked` ([`Effect::LookAtAsked`]), a place another program asked the
    /// app to open, on a worker thread, and hands what is there to
    /// [`AppState::asked_looked`](crate::state::AppState::asked_looked): in this window, or, when
    /// it has closed meanwhile (a slow drive), in the window active then, as a request from
    /// outside goes to it ([`take_request`]).
    pub(super) fn look_at_asked(&self, asked: Effect) {
        let Effect::LookAtAsked {
            path,
            select,
            open_in,
        } = asked
        else {
            return;
        };
        let id = self.id;
        let loader = self.loader.clone();
        spawn_worker(id, "rf-ui-asked", move || {
            let looked = loader.look_at_asked(&path);
            windows::post_or_active(id, move |c| {
                c.update(|state| state.asked_looked(path, select, looked, open_in));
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
