//! The files 보기 ▸ 테마 ▸ 내 테마 reads and writes (THEME-05).

use std::path::PathBuf;

use rf_core::EntryKind;

use super::AppState;
use crate::own_theme;

impl AppState {
    /// The one file chosen in the active pane, when it can be a theme by its name and is on a disk.
    pub fn theme_file(&self) -> Option<PathBuf> {
        let chosen = self.chosen_entries(self.active);
        let [(path, entry)] = chosen.as_slice() else {
            return None;
        };
        let can_be =
            entry.kind != EntryKind::Dir && own_theme::is_named_so(&entry.name.to_string_lossy());
        path.as_local().filter(|_| can_be).map(PathBuf::from)
    }

    /// The folder of the active pane, when it is one of a disk.
    pub fn folder_to_write(&self) -> Option<PathBuf> {
        self.tab(self.active)
            .location()
            .as_local()
            .map(PathBuf::from)
    }
}
