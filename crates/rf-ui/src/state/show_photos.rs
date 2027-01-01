//! Which photos the photo viewer opens with (VIEW-04), and what 보기 ▸ 설정 ▸ 사진 says.
//!
//! The viewer goes through the pictures of the active pane in the order the pane shows them, from
//! the one the cursor is on; when several of them are picked, through those alone. What it opens
//! with stays its list: the pane may go to another folder, and a picture that went away says so
//! when it is its turn.

use rf_core::{Entry, EntryKind, Missing, VPath};
use rf_preview::PictureKind;

use super::photo::Photos;
use super::wearing::ask_originals;
use super::{AppState, Effect, ToOriginals};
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
    /// says so. In the list of a label the disk of the one that shows first is asked before, and no other:
    /// one that sleeps would hold up the viewer.
    pub(super) fn show_photos(&mut self, side: usize) -> Vec<Effect> {
        self.close_quick_look();
        let photos = match self.photos_of(side) {
            Ok(photos) => photos,
            Err(none) => return vec![Effect::Notice(none.to_owned())],
        };
        match self.wears_of(side) {
            Some(what) => {
                let first = vec![photos.path().clone()];
                ask_originals(what, first, ToOriginals::View(photos))
            }
            None => self.open_photos(self.tab(side).location().clone(), photos),
        }
    }

    /// The viewer opens with `photos`, which the list at `from` has.
    pub(super) fn open_photos(&mut self, from: VPath, photos: Photos) -> Vec<Effect> {
        self.archives.photos_from = Some(from);
        vec![Effect::ShowPhotos(photos)]
    }

    /// The photo viewer closed: what it read its photos from is not in use for it any more.
    pub fn photos_closed(&mut self) {
        self.archives.photos_from = None;
    }

    /// The pictures of pane `side` in the order of its rows, at the one the cursor is on; those
    /// picked alone, when several are. What the user is told when there is no picture to show.
    fn photos_of(&self, side: usize) -> Result<Photos, &'static str> {
        let tab = self.tab(side);
        let rows = tab.visible();
        let selection = tab.selection();
        let picture = |row: &usize| rows.get(*row).is_some_and(|row| is_picture(row));
        let mut picked = selection.indices(rows);
        picked.retain(picture);
        let from = selection.cursor().unwrap_or(0);
        let several = picked.len() > 1;
        let (chosen, from) = if several {
            (picked, from)
        } else {
            // The one that is picked, wherever the cursor is; from a row that is no picture, the
            // next.
            let from = picked.first().copied().unwrap_or(from);
            ((0..rows.len()).filter(picture).collect(), from)
        };
        let nothing =
            |why: Option<Missing>| why.map_or_else(words::no_photos, words::original_missing);
        let mut missing = None;
        let mut start = None;
        let mut list = Vec::with_capacity(chosen.len());
        for row in chosen {
            let Some(path) = tab.path_of(&rows[row]) else {
                // Its disk is not there. That keeps no other from the viewer, but none shows in the place of
                // the one that is asked for.
                missing = missing.or(rows[row].missing);
                if row == from && !several {
                    return Err(nothing(missing));
                }
                continue;
            };
            if row == from || row > from && !several {
                start = start.or(Some(list.len()));
            }
            list.push(path);
        }
        Photos::new(list, start.unwrap_or(0)).ok_or_else(|| nothing(missing))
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
