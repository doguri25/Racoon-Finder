//! What the text viewer opens with (VIEW-06), and which of the two viewers suits an item.
//!
//! One key opens both: a picture shows in the photo viewer, with the others of its pane, and any
//! other file in the text viewer.

use rf_core::{Entry, EntryKind, VPath};

use super::{AppState, Effect};
use crate::format;
use crate::settings::TextSettings;

/// Whether `entry` is a file that the text viewer may read: a link is, whose end only the reading
/// tells.
fn is_file(entry: &Entry) -> bool {
    matches!(entry.kind, EntryKind::File | EntryKind::Symlink)
}

impl AppState {
    /// How the text viewer shows a file: what was chosen there last.
    pub fn text_settings(&self) -> TextSettings {
        self.viewers.1
    }

    pub fn set_text_settings(&mut self, settings: TextSettings) {
        self.viewers.1 = settings;
    }

    /// The viewer that suits what is picked in pane `side` opens: the text viewer for a file that
    /// is no picture, else the photo viewer with the pictures of the pane.
    pub(super) fn view(&mut self, side: usize) -> Vec<Effect> {
        match self.text_of(side) {
            Some(path) => self.show_text(path),
            None => self.show_photos(side),
        }
    }

    /// The viewer that suits the item under the cursor of pane `side`, which quick look shows; what
    /// neither of them shows stays in quick look.
    pub(super) fn view_shown(&mut self, side: usize) -> Vec<Effect> {
        let tab = self.tab(side);
        let Some(row) = tab.selection().cursor() else {
            return Vec::new();
        };
        if self.is_picture_row(side, row) {
            return self.show_photos(side);
        }
        let entry = tab.visible().get(row);
        let path = entry
            .filter(|entry| may_be_text(entry))
            .and_then(|entry| tab.path_of(entry));
        path.map_or_else(Vec::new, |path| self.show_text(path))
    }

    fn show_text(&mut self, path: VPath) -> Vec<Effect> {
        self.close_quick_look();
        self.archives.text_from = Some(path.clone());
        vec![Effect::ShowText(path)]
    }

    /// The text viewer closed: the archive its file may be in is not in use for it any more.
    pub fn text_closed(&mut self) {
        self.archives.text_from = None;
    }

    /// The file of pane `side` that is to show as text: the one that is picked, or the one under
    /// the cursor. `None` when that is no such file, or when pictures are among several.
    fn text_of(&self, side: usize) -> Option<VPath> {
        let tab = self.tab(side);
        let picked = tab.selection().indices(tab.visible());
        let row = match picked[..] {
            [one] => one,
            _ => tab.selection().cursor()?,
        };
        if picked.iter().any(|row| self.is_picture_row(side, *row))
            || self.is_picture_row(side, row)
        {
            return None;
        }
        let entry = tab.visible().get(row)?;
        is_file(entry).then(|| tab.path_of(entry)).flatten()
    }

    /// Whether the item menu offers 텍스트 뷰어로 보기 for `items`: one file that may be a text.
    pub(super) fn has_text(items: &[(VPath, &Entry)]) -> bool {
        matches!(items, [(_, entry)] if may_be_text(entry))
    }
}

/// Whether `entry` is a file that may be a text, by its name: none that is known to be something
/// else.
fn may_be_text(entry: &Entry) -> bool {
    entry.kind == EntryKind::File && format::may_be_text(entry)
}
