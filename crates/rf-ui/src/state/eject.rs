//! 꺼내기 (MACX-04): an external disk, a disk image or a share of the sidebar, or of 내 PC, is taken
//! out of the system before the user unplugs it. A child of [`state`](super), so these methods see
//! the fields of [`AppState`].
//!
//! The system does it on a worker ([`Effect::Eject`]), and does not while anything reads or writes
//! there. So the app does not ask it for a disk that a job of its own still uses, and says so; and every
//! window lets go of the files it has open on the disk first ([`AppState::let_go_of`]). Its tabs
//! stay until the disk has gone, and then show the home folder ([`AppState::ejected`]); a disk that
//! did not go is as it was, and the notice says which program uses it, where the system tells.

use rf_core::VPath;
use rf_platform::eject::EjectError;
use rf_vfs::ShellPlace;

use super::{AppState, Effect, load};
use crate::places::{Place, PlaceKind};
use crate::words;

/// The name of 꺼내기 in the menus.
pub const EJECT_COMMAND: &str = "eject";

impl AppState {
    /// The drives that the rows a command acts on in pane `side` stand for; none when the pane does
    /// not show 내 PC.
    fn chosen_drives(&self, side: usize) -> Vec<&Place> {
        if self.shell_place_of(side) != Some(ShellPlace::Computer) {
            return Vec::new();
        }
        let drive_of = |origin: &std::path::Path| {
            self.places.iter().find(|place| {
                place.kind == PlaceKind::Drive && place.path.as_local() == Some(origin)
            })
        };
        self.target_entries(side)
            .into_iter()
            .filter_map(|(_, entry)| drive_of(entry.origin.as_deref()?))
            .collect()
    }

    /// Whether 꺼내기 is for what is chosen in pane `side`: drives of 내 PC that the user takes away.
    pub(super) fn can_eject(&self, side: usize) -> bool {
        let drives = self.chosen_drives(side);
        !drives.is_empty() && drives.iter().all(|place| place.ejects)
    }

    /// 꺼내기 of the item menu of 내 PC, in the active pane.
    pub fn eject_chosen(&mut self) -> Vec<Effect> {
        let side = self.active;
        if !self.can_eject(side) {
            return Vec::new();
        }
        let drives: Vec<Place> = self.chosen_drives(side).into_iter().cloned().collect();
        drives.iter().flat_map(|place| self.eject(place)).collect()
    }

    /// 꺼내기 of the menu of row `row` of tree `tree`.
    pub fn eject_tree_row(&mut self, tree: usize, row: usize) -> Vec<Effect> {
        let place = self.trees.get(tree).and_then(|shown| {
            let path = &shown.node(shown.node_at(row)?)?.path;
            self.places.iter().find(|place| place.path == *path)
        });
        match place.cloned() {
            Some(place) => self.eject(&place),
            None => Vec::new(),
        }
    }

    /// Asks for the drive `place` to be ejected.
    fn eject(&mut self, place: &Place) -> Vec<Effect> {
        let idle = self.modal.is_none() && !self.quitting;
        if !idle || !place.ejects || self.shell.ejecting.contains(&place.path) {
            return Vec::new();
        }
        if self.jobs.work_in(&place.path) {
            return vec![Effect::Notice(words::eject_after_job(&place.label))];
        }
        vec![Effect::Eject {
            root: place.path.clone(),
            name: place.label.clone(),
        }]
    }

    /// The drive at `root` is about to be ejected, by this window or another: nothing of it is read
    /// until [`AppState::ejected`]. Its items have no preview, so that quick look closes, and what
    /// plays from it ends ([`AppState::follow_preview`]). The viewers' windows are the controller's.
    pub fn let_go_of(&mut self, root: &VPath) {
        self.shell.ejecting.push(root.clone());
    }

    /// Whether `path` is on a drive that is being ejected.
    pub fn is_being_ejected(&self, path: &VPath) -> bool {
        let path = path.outermost();
        self.shell
            .ejecting
            .iter()
            .any(|root| path.starts_with(root))
    }

    /// The drive at `root` has gone (`gone`), or stays: the tabs that showed a folder of it, or what
    /// is in an archive there, show the home folder.
    pub fn ejected(&mut self, root: &VPath, gone: bool) -> Vec<Effect> {
        self.shell.ejecting.retain(|other| other != root);
        let Some(home) = self.home.clone().filter(|_| gone) else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        for pane in &mut self.panes {
            for tab in pane.tabs_mut() {
                if tab.location().outermost().starts_with(root) {
                    effects.extend(load(Some(tab.navigate(home.clone()))));
                }
            }
        }
        effects
    }

    /// Where a tab goes whose folder `path` went while its drive is being ejected: home, and not to
    /// the folder that the drives are mounted in. `None` for any other folder.
    pub(super) fn home_from_ejected(&self, path: &VPath) -> Option<VPath> {
        self.home.clone().filter(|_| self.is_being_ejected(path))
    }

    /// What the window that asked says of the drive `name`: that it has gone, or why it has not.
    pub fn eject_said(&mut self, name: &str, result: Result<(), EjectError>) -> Vec<Effect> {
        match result {
            Ok(()) => vec![self.toast(words::eject_done(name), None)],
            Err(error) => vec![Effect::Notice(words::eject_failed(name, &error))],
        }
    }
}
