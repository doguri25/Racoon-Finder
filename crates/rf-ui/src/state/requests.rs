//! A place another program asks the app to open (WINX-05): a second start of the app with a
//! folder, or the launcher. A child of [`state`](super), so these methods see the fields of
//! [`AppState`].
//!
//! Where it opens is the setting 보기 ▸ 설정 ▸ 밖에서 연 폴더 ([`OpenIn`]): a new tab in the
//! active pane (the default), a new window (a new tab of the one a resident app hides behind its
//! tray icon), or the active pane's tab that shows. The window comes to the front, from behind
//! the tray icon too, and a window over it (a dialog) stays as it is: with one open, the place opens in a new tab rather than in the tab under it. The
//! items the request names are selected once the folder's listing is in.
//!
//! A path is looked at on a worker ([`Effect::LookAtAsked`], [`Loader::look_at_asked`]): a
//! folder opens, another item opens its folder with the item selected, and nothing at all is
//! told in a notice.
//!
//! [`Loader::look_at_asked`]: crate::loader::Loader::look_at_asked

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use rf_core::{Os, VPath};
use rf_ipc::{OpenRequest, OpenTarget, Source};
use rf_vfs::{NameFolding, ShellPlace, spellings};

use super::{AppState, Effect, load};
use crate::loader::Looked;
use crate::settings::{Found, OpenIn, WinEOpens};
use crate::words;

impl AppState {
    /// Where a folder another program asks the app to open goes (보기 ▸ 설정, WINX-05).
    pub fn open_in(&self) -> OpenIn {
        self.open_in
    }

    pub fn set_open_in(&mut self, open_in: OpenIn) {
        self.open_in = open_in;
    }

    /// The window, which a start at sign-in left hidden, shows for the place asked for next: it
    /// opens in a new tab here rather than in a new window beside this one.
    pub fn show_for_asked(&mut self) {
        self.shows_for_asked = true;
    }

    /// Another program asks the window to open `request` (WINX-05), where
    /// [`AppState::open_in`] says. The Win+E key's request ([`Source::WinE`]) opens the place
    /// `win_e` says instead of its own. A path is looked at on a worker first
    /// ([`Effect::LookAtAsked`], then [`AppState::asked_looked`]); 내 PC, 휴지통 and home open
    /// at once, and so does [`OpenTarget::Last`], the folder the active pane shows. Nothing
    /// while the app ends.
    pub fn open_asked(&mut self, request: OpenRequest, win_e: WinEOpens) -> Vec<Effect> {
        self.open_asked_in(request, win_e, self.open_in)
    }

    /// [`AppState::open_asked`] for one of several places asked for at once: each opens in a new
    /// tab, whatever [`AppState::open_in`] says. The active pane's tab can go to one of them only,
    /// and a window for each buries the screen.
    pub fn open_asked_among(&mut self, request: OpenRequest, win_e: WinEOpens) -> Vec<Effect> {
        self.open_asked_in(request, win_e, OpenIn::Tab)
    }

    fn open_asked_in(
        &mut self,
        request: OpenRequest,
        win_e: WinEOpens,
        open_in: OpenIn,
    ) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let target = asked_target(&request, win_e);
        let select = request.select;
        if let OpenTarget::Path(path) = &target {
            return match VPath::local(path) {
                Ok(path) => vec![Effect::LookAtAsked {
                    path,
                    select,
                    open_in,
                }],
                // Not a whole path: the second start made it whole, so nothing is there.
                Err(_) => self.asked_gone(&path.to_string_lossy()),
            };
        }
        let last = self.last_folder().clone();
        match place_of(&target, self.home.as_ref(), Some(&last)) {
            Some(folder) => self.open_found(folder, &select, open_in),
            None => self.show_for_nothing(),
        }
    }

    /// What the worker found at `path`, which a request from outside named
    /// ([`AppState::open_asked`]): a folder opens where `open_in` says, and
    /// another item's folder opens with the item selected besides the items of `select`;
    /// nothing at all is told in a notice, and the window comes to the front all the same.
    pub fn asked_looked(
        &mut self,
        path: VPath,
        mut select: Vec<PathBuf>,
        looked: Looked,
        open_in: OpenIn,
    ) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        match (looked, path.parent(), path.as_local()) {
            (Looked::Folder | Looked::Offline, ..) => self.open_found(path, &select, open_in),
            (Looked::Item, Some(folder), Some(item)) => {
                select.push(item.to_path_buf());
                self.open_found(folder, &select, open_in)
            }
            (Looked::Item | Looked::Gone, ..) => self.asked_gone(&path.to_string()),
        }
    }

    /// The place a request from outside asked for opens in a new tab of the active pane, with
    /// the items of `select` selected there: the new window [`OpenIn::Window`] asked for could
    /// not open.
    pub fn open_asked_in_tab(&mut self, folder: VPath, select: &[PathBuf]) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        self.open_found(folder, select, OpenIn::Tab)
    }

    /// Selects the items of `select` that are in the folder of the active pane's tab, as soon
    /// as they show: those of a request from outside, once a new window shows its folder.
    pub fn select_asked(&mut self, select: &[PathBuf]) -> Vec<Effect> {
        let side = self.active;
        let names = names_in(self.tab(side).location(), select, Os::CURRENT);
        if names.is_empty() {
            return Vec::new();
        }
        self.tab_mut(side)
            .select_names(&names)
            .map(|row| Effect::ScrollTo { side, row })
            .into_iter()
            .collect()
    }

    /// The folder the active pane shows, or the one its tab stands in for (it shows home until
    /// that folder's drive comes back).
    fn last_folder(&self) -> &VPath {
        let tab = self.tab(self.active);
        tab.stands_in_for().unwrap_or(tab.location())
    }

    /// Opens `folder` where `open_in` says, selects the items of `select` that are in it once
    /// they show, and brings the window to the front. A new window is the controller's to open
    /// ([`Effect::OpenWindow`]), after this one has come back: a window hidden behind the tray
    /// icon would otherwise still count as hidden, and the app's end after its last job
    /// (`after_job`) would close the new window under the user. Behind a resident app's icon this
    /// window is the new one ([`AppState::show_for_asked`] too): the folder opens in a new tab of
    /// it, rather than two windows showing at once. The active pane's tab goes to `folder` only
    /// while no window is over this one: a dialog stays as it is, so the folder opens in a new
    /// tab under it.
    fn open_found(&mut self, folder: VPath, select: &[PathBuf], open_in: OpenIn) -> Vec<Effect> {
        let side = self.active;
        let hidden =
            std::mem::take(&mut self.shows_for_asked) || (self.background && self.resident());
        if open_in == OpenIn::Window && !hidden {
            let mut effects = self.come_back();
            effects.push(Effect::OpenWindow {
                folder,
                select: select.to_vec(),
            });
            return effects;
        }
        let mut effects = self.wake_folders();
        let request = match open_in {
            OpenIn::Pane if self.modal.is_none() => self.navigate_shown(side, folder),
            OpenIn::Tab | OpenIn::Pane | OpenIn::Window => Some(self.panes[side].add_tab(folder)),
        };
        effects.extend(load(request));
        effects.extend(self.select_asked(select));
        effects.extend(self.come_back());
        effects
    }

    /// The window comes to the front, and a request from outside opens nothing in it.
    fn show_for_nothing(&mut self) -> Vec<Effect> {
        self.shows_for_asked = false;
        self.come_back()
    }

    /// `left` of the places asked for at once were too many to open ([`MOST_PLACES`]): a notice
    /// says so.
    ///
    /// [`MOST_PLACES`]: crate::controller::MOST_PLACES
    pub fn asked_too_many(&mut self, most: usize, left: usize) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        vec![Effect::Notice(words::places_left_out(most, left))]
    }

    /// The place `shown` that a request from outside named is not there: a notice says so, in
    /// the window, which comes to the front.
    fn asked_gone(&mut self, shown: &str) -> Vec<Effect> {
        let mut effects = self.show_for_nothing();
        effects.push(Effect::Notice(words::asked_place_gone(shown)));
        effects
    }
}

/// The folder `target` names: a path as it is (whole, or none), the home folder `home`, 내 PC,
/// 휴지통, or `last`, the folder the active pane shows. `None` when there is none to name.
pub fn place_of(target: &OpenTarget, home: Option<&VPath>, last: Option<&VPath>) -> Option<VPath> {
    match target {
        OpenTarget::Path(path) => VPath::local(path).ok(),
        OpenTarget::Home => home.cloned(),
        OpenTarget::ThisPc => Some(ShellPlace::Computer.path()),
        OpenTarget::Trash => Some(ShellPlace::Trash.path()),
        OpenTarget::Last => last.cloned(),
    }
}

/// Where a start of the app opens the place its command line names (WINX-05): the folder the
/// left pane of the window active last shows in a new tab ([`StartPlace`]). `path` is the
/// target's path made whole ([`start_folders`](super::start_folders)); `look` tells what the
/// start's look at it found, on a worker, with the tabs' folders and within the same wait (a
/// path that did not answer in time is taken for a folder, as before): a file's folder opens,
/// with the file selected. 내 PC, 휴지통 and home are always there, and not looked at. `None`
/// for the active pane's last folder, which the session shows as it is, and for a home folder
/// there is none of.
pub fn start_place(
    target: &OpenTarget,
    path: &VPath,
    home: Option<&VPath>,
    look: impl FnOnce(&VPath) -> Looked,
) -> Option<StartPlace> {
    if !matches!(target, OpenTarget::Path(_)) {
        return place_of(target, home, None).map(|folder| StartPlace {
            folder,
            item: None,
            looked_at: false,
        });
    }
    let item = match (look(path), path.parent(), path.as_local()) {
        (Looked::Item, Some(folder), Some(item)) => Some((folder, item.to_path_buf())),
        _ => None,
    };
    Some(match item {
        Some((folder, item)) => StartPlace {
            folder,
            item: Some(item),
            looked_at: true,
        },
        None => StartPlace {
            folder: path.clone(),
            item: None,
            looked_at: true,
        },
    })
}

/// The folder a start of the app opens at ([`start_place`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartPlace {
    /// The folder the left pane shows.
    pub folder: VPath,
    /// The file the command line named, to select there.
    pub item: Option<PathBuf>,
    /// Whether the folder is the one a path names, which the start looks for with the tabs'
    /// folders; a place is always there.
    pub looked_at: bool,
}

impl StartPlace {
    /// What is known of [`StartPlace::folder`] for the left pane
    /// ([`Session::with_start`](crate::settings::Session::with_start)), from `looked`, what the
    /// start's look at the path found, if it answered in time: a place is there, and so is the
    /// folder of a file; `None` for a path not known in time, which opens all the same.
    pub fn found(&self, looked: Option<Looked>) -> Option<Found> {
        if !self.looked_at || self.item.is_some() {
            return Some(Found::Folder);
        }
        looked.map(Looked::found)
    }
}

/// The place `request` names: the Win+E key's ([`Source::WinE`]) opens the place `win_e` says,
/// whether it comes to an app that runs or starts the app (`--wine`).
pub fn asked_target(request: &OpenRequest, win_e: WinEOpens) -> OpenTarget {
    if request.source == Source::WinE {
        win_e_target(win_e)
    } else {
        request.target.clone()
    }
}

/// The place the Win+E key opens, as the setting `win_e_opens` says.
pub fn win_e_target(opens: WinEOpens) -> OpenTarget {
    match opens {
        WinEOpens::Home => OpenTarget::Home,
        WinEOpens::ThisPc => OpenTarget::ThisPc,
        WinEOpens::Last => OpenTarget::Last,
    }
}

/// The names of the items of `select` that are right in `folder`, in their order; the others
/// are left out. Where `os` takes the two Unicode forms of a name for one (macOS), each comes in all
/// its spellings: the system hands paths on with their letters split, whatever the folder has.
pub fn names_in(folder: &VPath, select: &[PathBuf], os: Os) -> Vec<OsString> {
    let spelled = |name: &OsStr| {
        if NameFolding::of(os).ignores_form() {
            spellings(name)
        } else {
            vec![name.to_os_string()]
        }
    };
    select
        .iter()
        .filter(|path| {
            path.parent()
                .and_then(|parent| VPath::local(parent).ok())
                .is_some_and(|parent| parent == *folder)
        })
        .filter_map(|path| path.file_name())
        .flat_map(spelled)
        .collect()
}
