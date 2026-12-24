//! 풀어진 이름 합치기… (I18N-04) from the state's side: names whose Hangul letters are split, as
//! macOS writes them, get their joined form. The menu offers it for such a name and for a folder,
//! in which there may be some; a window asks ([`Confirm::compose_names`]), and a job does it
//! (`JobSpec::ComposeNames`), with one undo for all of its names.

use std::path::Path;

use rf_core::{Entry, EntryKind, VPath};
use rf_jobs::{JobReport, UndoRecord};
use rf_vfs::composed;

use super::follow::now_of;
use super::{AppState, Effect};
use crate::dialogs::{Confirm, Modal};

impl AppState {
    /// Whether there may be names to join among `items`, those chosen in pane `side`: nothing in an
    /// archive or a place of the shell gets another name so.
    pub(super) fn joins_names(&self, side: usize, items: &[(VPath, &Entry)]) -> bool {
        let on_a_disk = !self.in_archive(side) && self.shell_place_of(side).is_none();
        let joins = |entry: &Entry| entry.kind == EntryKind::Dir || is_split(entry);
        on_a_disk && items.iter().any(|(_, entry)| joins(entry))
    }

    /// 풀어진 이름 합치기…: the window for what is chosen in the active pane.
    pub fn compose_asked(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let items = self.target_entries(side);
        if !self.joins_names(side, &items) {
            return Vec::new();
        }
        let of = |which: fn(&Entry) -> bool| -> Vec<VPath> {
            items
                .iter()
                .filter(|(_, entry)| which(entry))
                .map(|(path, _)| path.clone())
                .collect()
        };
        let split = of(is_split);
        let folders = of(|entry| entry.kind == EntryKind::Dir);
        let items = items.into_iter().map(|(path, _)| path).collect();
        let window = Confirm::compose_names(items, &split, &folders, side);
        self.open(Modal::Confirm(window));
        Vec::new()
    }
}

/// Whether the letters of the item's name are split: its own, not those of the folders it is in, which
/// the name of a row has too in a list of what is below a folder.
pub(crate) fn is_split(entry: &Entry) -> bool {
    let name = Path::new(&entry.name).file_name();
    name.is_some_and(|name| composed(name).is_some())
}

/// The items to select once the job of `report` has given names or taken them back, where they are
/// now: those that the user chose, or all whose names an undo or a redo changed. `None` for another
/// job.
pub(super) fn renamed_items(report: &JobReport) -> Option<Vec<VPath>> {
    use rf_jobs::JobSpec;
    match (&report.spec, &report.undo) {
        (JobSpec::ComposeNames { .. } | JobSpec::RenameMany { .. }, _) => {
            Some(report.outputs.clone())
        }
        (JobSpec::Undo(_), Some(UndoRecord::RenamedMany { items })) => Some(now_of(items)),
        _ => None,
    }
}
