//! What the text viewer opens with (VIEW-06), and which of the viewers suits an item.
//!
//! One key opens them all: a picture shows in the photo viewer, with the others of its pane, a PDF
//! file in the PDF viewer (`show_pdf`), and any other file in the text viewer.

use rf_core::{Entry, EntryKind, VPath};
use rf_platform::document::is_named as is_document;

use super::{AppState, Effect};
use crate::format;
use crate::preview::PreviewContent;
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

    /// The viewer that suits what is picked in pane `side` opens: the PDF viewer or the text viewer
    /// for a file that is no picture, else the photo viewer with the pictures of the pane.
    pub(super) fn view(&mut self, side: usize) -> Vec<Effect> {
        match self.file_of(side) {
            Some((path, true)) => self.show_pdf(path),
            Some((path, false)) => self.show_text(path),
            None => self.show_photos(side),
        }
    }

    /// The viewer that suits the item under the cursor of pane `side`, which quick look shows, or the
    /// app of a sound, a video or a document; what none of them shows stays in quick look.
    pub(super) fn view_shown(&mut self, side: usize) -> Vec<Effect> {
        let tab = self.tab(side);
        let Some(row) = tab.selection().cursor() else {
            return Vec::new();
        };
        if self.is_picture_row(side, row) {
            return self.show_photos(side);
        }
        let entry = tab.visible().get(row).filter(|entry| is_file(entry));
        if let Some(entry) = entry
            && (format::media_kind(entry).is_some() || self.shows_document(entry))
        {
            let Some(path) = tab.path_of(entry) else {
                return Vec::new();
            };
            self.close_quick_look();
            return self.open_outside(path);
        }
        let is_pdf = entry.is_some_and(|entry| format::is_pdf(entry));
        let path = entry
            .filter(|entry| is_pdf || may_be_text(entry))
            .and_then(|entry| tab.path_of(entry));
        match path {
            Some(path) if is_pdf => self.show_pdf(path),
            Some(path) => self.show_text(path),
            None => Vec::new(),
        }
    }

    /// Whether `entry`, which quick look shows, is a document of another program; one that is written
    /// in letters, and shows them, is a text.
    fn shows_document(&self, entry: &Entry) -> bool {
        is_document(entry.shown_name())
            && !matches!(
                self.preview().and_then(|shown| shown.content),
                Some(PreviewContent::Text(_))
            )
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

    /// The file of pane `side` that is to show as text or as a PDF file, and whether it is one: the
    /// file that is picked, or the one under the cursor. `None` when that is a picture or no file,
    /// or when pictures are among several.
    fn file_of(&self, side: usize) -> Option<(VPath, bool)> {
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
        let path = is_file(entry).then(|| tab.path_of(entry)).flatten()?;
        Some((path, format::is_pdf(entry)))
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
