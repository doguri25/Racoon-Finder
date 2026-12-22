//! Unpacking archives (ARC-05): those chosen in a folder, or the one a pane shows the inside of. A
//! worker looks into them first ([`crate::unpack::plan`]), asking for the password of a locked list,
//! and then one job copies what is in them, with everything a copy has: its progress, the questions
//! it asks, and an undo.
//!
//! In an archive, the items chosen come out next to the archive's file, as they would with a copy;
//! without any the whole archive is unpacked there. An archive in an archive is unpacked next to the
//! file on the disk.

use std::collections::HashSet;

use rf_archive::{Format, whole_name};
use rf_core::{EntryKind, VPath};
use rf_jobs::{JobSpec, TransferMode, TransferOptions, TransferSpec};

use super::archive::{ArchiveWork, is_inside};
use super::jobs::submit;
use super::{AppState, Effect, RIGHT};
use crate::dialogs::{Modal, PasswordFor};
use crate::pick::{PickPurpose, PickRequest, Picker, quick_targets};
use crate::unpack::{Planned, Unpack, UnpackWay, folder_name};
use crate::words;

impl AppState {
    /// The archives an unpack of pane `side` is about, each with the folder it goes into: the one
    /// the pane is in, else those chosen there, when nothing else is.
    fn archives_to_unpack(&self, side: usize) -> Option<Vec<(VPath, VPath)>> {
        if let Some(file) = self.archive_of(side) {
            let folder = file.outermost().parent()?;
            return Some(vec![(VPath::archive(&file), folder)]);
        }
        let mut archives = Vec::new();
        // An archive that was cut in pieces is one, however many of them are chosen. Those after the
        // first have names that many files have, which are no archives by themselves.
        let (mut wholes, mut pieces) = (HashSet::new(), Vec::new());
        // Two names that differ in case alone are two files, on a disk that has both.
        let mut names = HashSet::new();
        for (path, entry) in self.target_entries(side) {
            path.as_local()?;
            if entry.kind != EntryKind::File {
                return None;
            }
            let (name, folder) = (path.file_name()?, path.parent()?);
            let whole = (folder.clone(), whole_name(&name.to_string_lossy()));
            if !Format::is_archive_name(name) {
                pieces.push(whole);
                continue;
            }
            let is_new = names.insert((folder.clone(), name.to_string_lossy().to_lowercase()));
            if wholes.insert(whole) || !is_new {
                archives.push((VPath::archive(&path), folder));
            }
        }
        let known = pieces.iter().all(|piece| wholes.contains(piece));
        (known && !archives.is_empty()).then_some(archives)
    }

    /// The title of ‘이름’ 폴더에 풀기 for what an unpack of pane `side` is about; `None` when it is
    /// about nothing, and the menus offer none.
    pub fn unpack_title(&self, side: usize) -> Option<String> {
        let archives = self.archives_to_unpack(side)?;
        Some(match archives.as_slice() {
            [(archive, _)] => words::unpack_into(&folder_name(archive).to_string_lossy()),
            _ => words::unpack_into_each().to_owned(),
        })
    }

    /// The key of 알아서 풀기 and the toolbar's button, in pane `side`: in an archive with items
    /// chosen, those come out.
    pub(super) fn unpack(&mut self, side: usize) -> Vec<Effect> {
        let tab = self.tab(side);
        if self.in_archive(side) && !tab.selection().indices(tab.visible()).is_empty() {
            return self.unpack_chosen(side);
        }
        self.unpack_archives(side, UnpackWay::Auto)
    }

    /// An item of 압축 풀기 ▸: the archives of the active pane, `way`.
    pub fn unpack_by(&mut self, way: UnpackWay) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        self.unpack_archives(self.active, way)
    }

    fn unpack_archives(&mut self, side: usize, way: UnpackWay) -> Vec<Effect> {
        match self.archives_to_unpack(side) {
            Some(archives) => self.look_into(Unpack {
                archives,
                way,
                origin: side,
            }),
            None => vec![Effect::Notice(words::no_archive_chosen().to_owned())],
        }
    }

    /// 압축 파일 옆에 풀기: the items chosen in the archive that pane `side` is in.
    fn unpack_chosen(&mut self, side: usize) -> Vec<Effect> {
        let folder = self
            .archive_of(side)
            .and_then(|file| file.outermost().parent());
        let Some(folder) = folder else {
            return Vec::new();
        };
        let items: Vec<VPath> = self
            .target_entries(side)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        if items.is_empty() {
            return Vec::new();
        }
        let options = self.unpack_options();
        match TransferSpec::into_dir(TransferMode::Copy, &items, &folder, options) {
            Ok(spec) => vec![submit(JobSpec::Transfer(spec), Some(side))],
            Err(error) => vec![Effect::Notice(words::cannot_transfer(error.kind()))],
        }
    }

    fn unpack_options(&self) -> TransferOptions {
        TransferOptions {
            errors: self.error_policy(),
            ..TransferOptions::default()
        }
    }

    /// Has a worker look into the archives of `asked`, with a notice for as long as it takes;
    /// [`AppState::unpack_planned`] takes what it finds.
    pub(super) fn look_into(&mut self, asked: Unpack) -> Vec<Effect> {
        let (note, busy) = self.busy(words::unpack_looking());
        self.archives.look_begins();
        vec![busy, Effect::Archive(ArchiveWork::Plan { asked, note })]
    }

    /// The worker found how the archives of `asked` are unpacked, whose notice was `note`: a job
    /// does it, once the password of a locked list is given.
    pub fn unpack_planned(&mut self, asked: Unpack, note: u64, planned: Planned) -> Vec<Effect> {
        self.archives.look_ends();
        let mut effects = vec![Effect::NotBusy(note)];
        if self.quitting {
            return effects;
        }
        match planned {
            Planned::Locked(path) => {
                if let Some(archive) = path.holder() {
                    let asks = PasswordFor::Unpack { path, asked };
                    let dialog = self.password_dialog(archive, asks, false);
                    self.open(Modal::Password(dialog));
                }
            }
            Planned::Copies(items) if items.is_empty() => {
                effects.push(Effect::Notice(words::nothing_to_unpack().to_owned()));
            }
            Planned::Copies(items) => {
                let options = self.unpack_options();
                let spec = JobSpec::Transfer(TransferSpec::copies(items, options));
                effects.push(submit(spec, Some(asked.origin)));
            }
        }
        effects
    }

    /// The window that asked for what unlocks `path` closed without it: the archives of `asked` but
    /// that one are unpacked.
    pub(super) fn unpack_others(&mut self, path: &VPath, mut asked: Unpack) -> Vec<Effect> {
        if let Some(locked) = path.holder() {
            asked
                .archives
                .retain(|(archive, _)| !is_inside(archive, &locked));
        }
        if asked.archives.is_empty() || path.holder().is_none() {
            return Vec::new();
        }
        self.look_into(asked)
    }

    /// 위치를 골라 풀기…: the picker finds the folder the archives of the active pane are unpacked
    /// in, each as 알아서 풀기 does it.
    pub fn unpack_to(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let Some(archives) = self.archives_to_unpack(side) else {
            return vec![Effect::Notice(words::no_archive_chosen().to_owned())];
        };
        let Some((_, from_dir)) = archives.first().cloned() else {
            return Vec::new();
        };
        let request = PickRequest {
            mode: TransferMode::Copy,
            sources: archives.into_iter().map(|(archive, _)| archive).collect(),
            file_bytes: 0,
            folder_count: 0,
            other_count: 0,
            from_dir,
            archives: None,
        };
        let opposite = self.tab(RIGHT - side).location().clone();
        let tabs = self.open_tab_folders();
        let groups = quick_targets(&request, &opposite, &tabs, &self.recent, &self.places);
        self.show_picker(Picker::for_purpose(
            PickPurpose::Unpack,
            request,
            side,
            groups,
        ))
    }

    /// The picker found `folder` for `archives`, asked for in pane `origin`.
    pub(super) fn unpack_into(
        &mut self,
        archives: Vec<VPath>,
        folder: &VPath,
        origin: usize,
    ) -> Vec<Effect> {
        self.look_into(Unpack {
            archives: archives
                .into_iter()
                .map(|archive| (archive, folder.clone()))
                .collect(),
            way: UnpackWay::Auto,
            origin,
        })
    }
}
