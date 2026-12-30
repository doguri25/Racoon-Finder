//! 두 폴더 비교… (SYNC-01) from the state's side: which two folders the window opens with, and the job
//! that makes them alike ([`crate::compare`] is the window's own state).

use rf_core::{Entry, EntryKind, Scheme, VPath};
use rf_jobs::{JobSpec, SyncSpec, TransferMode};

use super::jobs::submit;
use super::{AppState, Effect, LEFT, RIGHT};
use crate::compare::Asked;
use crate::words;

/// The two folders among `items`, when they are the whole of it and can be compared.
fn two_folders(items: &[(VPath, &Entry)]) -> Option<(VPath, VPath)> {
    let [(first, one), (second, other)] = items else {
        return None;
    };
    let folders = one.kind == EntryKind::Dir && other.kind == EntryKind::Dir;
    let on_disks = is_on_a_disk(first) && is_on_a_disk(second);
    (folders && on_disks).then(|| (first.clone(), second.clone()))
}

pub(super) fn is_on_a_disk(path: &VPath) -> bool {
    path.scheme() == Scheme::Local
}

impl AppState {
    /// Whether `items`, those chosen in a pane, are two folders to compare.
    pub(super) fn compares(items: &[(VPath, &Entry)]) -> bool {
        two_folders(items).is_some()
    }

    /// Ctrl+F9: compares the two folders chosen in pane `side`, or else those of the two panes.
    pub(super) fn compare_folders(&mut self, side: usize) -> Vec<Effect> {
        let notice = |text: &str| vec![Effect::Notice(text.to_owned())];
        if let Some((left, right)) = two_folders(&self.target_entries(side)) {
            return vec![Effect::Compare(left, right)];
        }
        if !self.layout.dual {
            return notice(words::compare_needs_two());
        }
        let [left, right] = [LEFT, RIGHT].map(|side| self.tab(side).location().clone());
        if !is_on_a_disk(&left) || !is_on_a_disk(&right) {
            return notice(words::compare_only_disks());
        }
        if left == right {
            return notice(words::compare_same_folder());
        }
        vec![Effect::Compare(left, right)]
    }

    /// The panes show an item of the comparison: where it is on the left side in the left one, and on the
    /// right side in the right one. One pane alone shows it where it is, on the left side first.
    pub fn show_compared(&mut self, places: [Option<VPath>; 2]) -> Vec<Effect> {
        if self.quitting || self.modal.is_some() {
            return Vec::new();
        }
        let mut effects = self.wake_folders();
        let mut shown = places.into_iter().zip([LEFT, RIGHT]);
        let shown: Vec<(VPath, usize)> = if self.layout.dual {
            shown
                .filter_map(|(path, side)| Some((path?, side)))
                .collect()
        } else {
            let first = shown.find_map(|(path, _)| path);
            first.map(|path| (path, self.active)).into_iter().collect()
        };
        for (path, side) in shown {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            let name = name.to_os_string();
            effects.extend(self.navigate_shown(side, folder).map(Effect::Load));
            let row = self.tab_mut(side).select_names(&[name]);
            effects.extend(row.map(|row| Effect::ScrollTo { side, row }));
        }
        effects
    }

    /// The job that does what the window of the comparison was asked for. It is checked and goes on
    /// after an error as every copy does.
    pub fn sync_folders(&mut self, asked: Asked) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let options = self.transfer_options(TransferMode::Copy);
        let Asked {
            left,
            right,
            work,
            trash,
        } = asked;
        let spec = SyncSpec {
            left,
            right,
            work,
            trash,
            errors: options.errors,
            verify: options.verify,
        };
        vec![submit(JobSpec::Sync(Box::new(spec)), None)]
    }
}
