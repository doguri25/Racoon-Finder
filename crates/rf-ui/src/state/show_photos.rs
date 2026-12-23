//! Which photos the photo viewer opens with (VIEW-04), and what 보기 ▸ 설정 ▸ 사진 says.
//!
//! The viewer goes through the pictures of the active pane in the order the pane shows them, from
//! the one the cursor is on; when several of them are picked, through those alone. What it opens
//! with stays its list: the pane may go to another folder, and a picture that went away says so
//! when it is its turn.

use rf_core::{Entry, EntryKind, VPath};
use rf_preview::PictureKind;

use super::photo::Photos;
use super::{AppState, Effect};
use crate::settings::PhotoSettings;
use crate::words;

/// Whether `entry` is a picture, by its name.
fn is_picture(entry: &Entry) -> bool {
    entry.kind == EntryKind::File && PictureKind::of_name(&entry.name).is_some()
}

impl AppState {
    /// What 보기 ▸ 설정 ▸ 사진 says.
    pub fn photo_settings(&self) -> PhotoSettings {
        self.viewers.0
    }

    pub fn set_photo_settings(&mut self, settings: PhotoSettings) {
        self.viewers.0 = settings;
    }

    /// 사진 뷰어로 보기: the viewer opens with the pictures of pane `side`; with none, a notice
    /// says so.
    pub(super) fn show_photos(&mut self, side: usize) -> Vec<Effect> {
        self.close_quick_look();
        match self.photos_of(side) {
            Some(photos) => {
                self.archives.photos_from = Some(self.tab(side).location().clone());
                vec![Effect::ShowPhotos(photos)]
            }
            None => vec![Effect::Notice(words::no_photos().to_owned())],
        }
    }

    /// The photo viewer closed: what it read its photos from is not in use for it any more.
    pub fn photos_closed(&mut self) {
        self.archives.photos_from = None;
    }

    /// The pictures of pane `side` in the order of its rows, at the one the cursor is on; those
    /// picked alone, when several are. `None` when there is no picture.
    fn photos_of(&self, side: usize) -> Option<Photos> {
        let tab = self.tab(side);
        let rows = tab.visible();
        let selection = tab.selection();
        let picture = |row: &usize| rows.get(*row).is_some_and(|row| is_picture(row));
        let mut picked = selection.indices(rows);
        picked.retain(picture);
        let from = selection.cursor().unwrap_or(0);
        let (chosen, start) = if picked.len() > 1 {
            let start = picked.iter().position(|row| *row == from);
            (picked, start.unwrap_or(0))
        } else {
            // The one that is picked, wherever the cursor is; from a row that is no picture, the
            // next.
            let from = picked.first().copied().unwrap_or(from);
            let all: Vec<usize> = (0..rows.len()).filter(picture).collect();
            let start = all.iter().position(|row| *row >= from);
            (all, start.unwrap_or(0))
        };
        // Every row of a list has a path but one of a place of the system's, which has no pictures.
        let list = chosen
            .into_iter()
            .map(|row| tab.path_of(&rows[row]))
            .collect::<Option<Vec<VPath>>>()?;
        Photos::new(list, start)
    }

    /// Whether row `row` of pane `side` is a picture.
    pub(super) fn is_picture_row(&self, side: usize, row: usize) -> bool {
        let row = self.tab(side).visible().get(row);
        row.is_some_and(|row| is_picture(row))
    }

    /// Whether 열기 shows row `row` of pane `side` in the photo viewer: a picture, where the
    /// setting says so.
    pub(super) fn opens_in_viewer(&self, side: usize, row: usize) -> bool {
        self.viewers.0.on_open && self.is_picture_row(side, row)
    }

    /// Whether the item menu offers 사진 뷰어로 보기 for `items`: a picture is among them.
    pub(super) fn has_picture(items: &[(VPath, &Entry)]) -> bool {
        items.iter().any(|(_, entry)| is_picture(entry))
    }

    /// Whether the one item of `items` is a picture that 열기 shows in the viewer, so that the
    /// menu offers 기본 프로그램으로 열기 too.
    pub(super) fn is_viewed_picture(&self, items: &[(VPath, &Entry)]) -> bool {
        matches!(items, [(path, entry)]
            if self.viewers.0.on_open && is_picture(entry) && path.as_local().is_some())
    }
}
