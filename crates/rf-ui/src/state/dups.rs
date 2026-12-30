//! 중복 파일 찾기… (DUP) from the state's side: which folders the window opens with, and the jobs that
//! take away what is chosen there ([`crate::dups`] is the window's own state).

use rf_core::{Entry, EntryKind, VPath};
use rf_jobs::{ConflictPolicy, DedupeSpec, JobSpec, TransferMode, TransferSpec};

use super::compare::is_on_a_disk;
use super::jobs::submit;
use super::{AppState, Effect, LEFT, RIGHT};
use crate::dups::Asked;
use crate::words;

impl AppState {
    /// Whether `items`, those chosen in a pane, are folders to look for duplicates in.
    pub(super) fn holds_dups(items: &[(VPath, &Entry)]) -> bool {
        let is_folder =
            |(path, entry): &(VPath, &Entry)| entry.kind == EntryKind::Dir && is_on_a_disk(path);
        !items.is_empty() && items.iter().all(is_folder)
    }

    /// Ctrl+Shift+F9: looks for duplicates in the folders chosen in pane `side`, or else in the one it shows.
    pub(super) fn find_dups(&mut self, side: usize) -> Vec<Effect> {
        let chosen = self.target_entries(side);
        if AppState::holds_dups(&chosen) {
            let folders = chosen.into_iter().map(|(path, _)| path);
            return vec![Effect::FindDups(folders.collect())];
        }
        self.find_dups_here(side)
    }

    /// Looks for duplicates in the folder that pane `side` shows, whatever is chosen in it.
    pub(super) fn find_dups_here(&self, side: usize) -> Vec<Effect> {
        let folder = self.tab(side).location();
        if is_on_a_disk(folder) {
            vec![Effect::FindDups(vec![folder.clone()])]
        } else {
            vec![Effect::Notice(words::dups_only_disks().to_owned())]
        }
    }

    /// 중복 파일 찾기… in the menu of the part of a list without rows: in the folder the active pane shows.
    pub fn folder_dups(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        self.find_dups_here(self.active)
    }

    /// The folders that the window offers to look in or to move files to: those the panes show, the active
    /// one's first, and the places of the sidebar.
    pub fn folders_at_hand(&self) -> Vec<VPath> {
        let mut folders: Vec<VPath> = Vec::new();
        let shown = [self.active, if self.active == LEFT { RIGHT } else { LEFT }];
        let shown = shown.map(|side| self.tab(side).location().clone());
        let places = self.pick_places().into_iter().map(|place| place.path);
        for folder in shown.into_iter().chain(places) {
            if is_on_a_disk(&folder) && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        folders
    }

    /// The active pane shows the file at `path`.
    pub fn show_dup(&mut self, path: &VPath) -> Vec<Effect> {
        let mut places = [None, None];
        places[self.active] = Some(path.clone());
        self.show_compared(places)
    }

    /// The job that does what the window was asked for. It goes on after an error as every other job does.
    pub fn thin_dups(&mut self, asked: Asked) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let spec = match asked {
            Asked::Thin { act, alike } => JobSpec::Dedupe(Box::new(DedupeSpec {
                alike,
                act,
                errors: self.error_policy(),
                resumed: false,
            })),
            Asked::Move(items) => {
                let mut options = self.transfer_options(TransferMode::Move);
                // Files of one name gather in one folder.
                options.conflict = ConflictPolicy::AutoRename;
                JobSpec::Transfer(TransferSpec {
                    mode: TransferMode::Move,
                    items,
                    options,
                    retried: false,
                    to_open: false,
                    resumes: None,
                })
            }
        };
        vec![submit(spec, None)]
    }
}
