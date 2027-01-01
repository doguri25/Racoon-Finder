//! 디스크 사용량 from the state's side: what its window counts, and an item of it in a pane
//! ([`crate::usage`] is the window's own state).

use rf_core::VPath;

use super::compare::is_on_a_disk;
use super::{AppState, Effect};
use crate::path_key::path_key;
use crate::places::PlaceKind;
use crate::usage::Subject;
use crate::words;

/// The name of 디스크 사용량 보기 in the menus of a drive.
pub const USAGE_COMMAND: &str = "usage";

impl AppState {
    /// What the window counts when it is asked for `folder`. `None` when that is on no disk, which the
    /// notice says ([`usage_only_disks`](crate::words::usage_only_disks)).
    pub fn usage_of(&self, folder: &VPath) -> Option<Subject> {
        let key = path_key(folder);
        let drive = self
            .places
            .iter()
            .any(|place| place.kind == PlaceKind::Drive && path_key(&place.path) == key);
        is_on_a_disk(folder).then(|| Subject {
            folder: folder.clone(),
            drive,
        })
    }

    /// [`AppState::usage_of`] the folder that the active pane shows.
    pub fn usage_here(&self) -> Option<Subject> {
        self.usage_of(self.tab(self.active).location())
    }

    /// 디스크 사용량 보기 in the 보기 menu and in that of the part of a list without rows: of the folder the
    /// active pane shows, whatever is chosen in it.
    pub fn folder_usage(&mut self) -> Vec<Effect> {
        self.show_usage_of(self.tab(self.active).location())
    }

    /// 디스크 사용량 보기 of the item menu of 내 PC: of the drive chosen in the active pane.
    pub fn chosen_usage(&mut self) -> Vec<Effect> {
        match self.chosen_drives(self.active)[..] {
            [drive] => self.show_usage_of(&drive.path),
            _ => Vec::new(),
        }
    }

    /// 디스크 사용량 보기 of the row of the sidebar for the drive at `path`; nothing when it is there no more.
    pub(super) fn drive_usage(&self, path: &VPath) -> Vec<Effect> {
        let key = path_key(path);
        let mut drives = self.places.iter().filter(|it| it.kind == PlaceKind::Drive);
        match drives.find(|drive| path_key(&drive.path) == key) {
            Some(drive) => self.show_usage_of(&drive.path),
            None => Vec::new(),
        }
    }

    fn show_usage_of(&self, folder: &VPath) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        // Every window has let go of it: what is read there now would keep it from going.
        if self.is_being_ejected(folder) {
            return vec![Effect::Notice(words::eject_under_way().to_owned())];
        }
        vec![match self.usage_of(folder) {
            Some(subject) => Effect::ShowUsage(subject),
            None => Effect::Notice(words::usage_only_disks().to_owned()),
        }]
    }

    /// The active pane shows the item at `path`: a drive itself, which is in no folder, with what is in it.
    pub fn show_used(&mut self, path: &VPath) -> Vec<Effect> {
        if path.parent().is_some() {
            return self.show_dup(path);
        }
        if self.quitting || self.modal.is_some() {
            return Vec::new();
        }
        let mut effects = self.wake_folders();
        effects.extend(self.go_to(path.clone()));
        effects
    }
}
