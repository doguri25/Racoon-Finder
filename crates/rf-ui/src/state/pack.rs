//! Making archives (ARC-03) from the state's side: 압축하기… opens the window ([`crate::pack`]) for
//! what is chosen in a pane, and ‘이름’.zip으로 압축, and 압축해서 넣기 of a drop, make the archive at
//! once, as the last window made one. A job does it all; no archive is changed or replaced but
//! where its question is answered so.

use rf_core::{EntryKind, VPath};
use rf_jobs::{ConflictPolicy, JobId, JobSpec, PackSpec, TransferMode};
use rf_vfs::{Lock, PackHow};

use super::jobs::submit;
use super::{AppState, Effect, RIGHT};
use crate::convert::ConvertDraft;
use crate::dialogs::Modal;
use crate::jobs::JobEffect;
use crate::pack::{PackDraft, PackField, PackForm, archive_name};
use crate::pick::{PickPurpose, PickRequest, Picker, quick_targets};
use crate::words::{self, Blocked};

impl AppState {
    /// What a pack of pane `side` puts into an archive, and what that is called, without its
    /// ending; `None` when nothing is chosen, or nothing that is a file on a disk.
    fn items_to_pack(&self, side: usize) -> Option<(Vec<VPath>, String)> {
        if self.in_archive(side) || self.shell_place_of(side).is_some() {
            return None;
        }
        let mut items = self.target_entries(side);
        let one_is_dir = matches!(items.as_slice(), [(_, entry)] if entry.kind == EntryKind::Dir);
        let sources: Vec<VPath> = items.drain(..).map(|(path, _)| path).collect();
        if sources.is_empty() {
            return None;
        }
        let name = archive_name(&sources, one_is_dir, self.tab(side).location());
        Some((sources, name))
    }

    /// The title of ‘이름’.zip으로 압축 for what a pack of pane `side` is about; `None` when it is
    /// about nothing, and the menus offer none.
    pub fn pack_title(&self, side: usize) -> Option<String> {
        let (_, name) = self.items_to_pack(side)?;
        Some(words::pack_into(&name, self.archive_settings().pack_format))
    }

    /// 압축하기…: the window for what is chosen in pane `side`, starting with the format and the
    /// strength of the last one.
    pub(super) fn open_pack(&mut self, side: usize) -> Vec<Effect> {
        if let Some(refused) = self.blocked_here(side, Blocked::Pack) {
            return refused;
        }
        let Some((sources, name)) = self.items_to_pack(side) else {
            return vec![Effect::Notice(words::nothing_to_pack().to_owned())];
        };
        let settings = self.archive_settings();
        let how = (settings.pack_format, settings.pack_strength);
        let folder = self.folder_to_pack_in(side, &sources);
        let serial = self.next_pack();
        let draft = PackDraft::new(sources, name, folder, how, side, serial);
        self.open(Modal::Pack(Box::new(draft)));
        Vec::new()
    }

    /// The folder an archive of `sources`, chosen in pane `side`, goes to: the one the pane shows. A
    /// collection, or the list of a label, is none, so the one the first of them is in.
    fn folder_to_pack_in(&self, side: usize, sources: &[VPath]) -> VPath {
        let tab = self.tab(side);
        sources
            .first()
            .filter(|_| tab.is_gathered())
            .and_then(VPath::parent)
            .unwrap_or_else(|| tab.location().clone())
    }

    /// Another number for the next window.
    fn next_pack(&mut self) -> i32 {
        self.archives.packs = self.archives.packs.wrapping_add(1);
        self.archives.packs
    }

    /// ‘이름’.zip으로 압축: what is chosen in the active pane, into an archive beside it, without a
    /// question.
    pub fn pack_here(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let Some((sources, name)) = self.items_to_pack(side) else {
            return vec![Effect::Notice(words::nothing_to_pack().to_owned())];
        };
        let folder = self.folder_to_pack_in(side, &sources);
        self.pack_at_once(sources, &name, &folder, side)
    }

    /// 압축해서 넣기 in the menu of a drop that asks: what was dropped, into an archive in the folder
    /// it was dropped on. The drop is answered once.
    pub fn drop_menu_pack(&mut self) -> Vec<Effect> {
        let Some(asked) = self.asked_drop.take() else {
            return Vec::new();
        };
        if self.modal.is_some() || self.quitting || !asked.can_pack() {
            return Vec::new();
        }
        let from = asked.sources.first().and_then(VPath::parent);
        let from = from.as_ref().unwrap_or(&asked.folder);
        let name = archive_name(&asked.sources, asked.one_is_dir, from);
        self.pack_at_once(asked.sources, &name, &asked.folder, asked.side)
    }

    /// The job that makes an archive of `sources` called `name` in `folder`, asked for in pane
    /// `side`: as the last window made one, but open and in one file. A name that is taken gets a
    /// number.
    fn pack_at_once(
        &mut self,
        sources: Vec<VPath>,
        name: &str,
        folder: &VPath,
        side: usize,
    ) -> Vec<Effect> {
        let settings = self.archive_settings();
        let format = settings.pack_format;
        let Ok(target) = folder.join(format!("{name}.{}", format.ending())) else {
            return Vec::new();
        };
        let spec = JobSpec::Pack(PackSpec {
            sources,
            target,
            how: PackHow {
                format,
                strength: settings.pack_strength,
                lock: Lock::None,
            },
            piece: None,
            conflict: ConflictPolicy::AutoRename,
            errors: self.error_policy(),
        });
        vec![submit(spec, Some(side))]
    }

    /// The window that shows, when it is the one that makes an archive.
    fn pack_draft(&mut self) -> Option<&mut PackDraft> {
        match &mut self.modal {
            Some(Modal::Pack(draft)) => Some(draft),
            _ => None,
        }
    }

    /// The text of the window's field `field` changed to `text`.
    pub fn pack_edited(&mut self, field: PackField, text: &str) {
        if let Some(draft) = self.pack_draft() {
            draft.edit(field, text);
        }
    }

    /// A choice of the window changed, as `change` does it.
    pub fn pack_changed(&mut self, change: impl FnOnce(&mut PackForm)) {
        if let Some(draft) = self.pack_draft() {
            change(&mut draft.form);
        }
    }

    /// 바꾸기… beside the window's folder: the picker finds another one, over the window.
    pub fn pack_elsewhere(&mut self) -> Vec<Effect> {
        let Some(draft) = self.pack_draft() else {
            return Vec::new();
        };
        let side = draft.origin.unwrap_or(0);
        // Without the items: an archive may go into a folder that is packed.
        let request = PickRequest {
            mode: TransferMode::Copy,
            sources: Vec::new(),
            file_bytes: 0,
            folder_count: 0,
            other_count: 0,
            from_dir: draft.folder.clone(),
            archives: None,
        };
        let opposite = self.tab(RIGHT - side).location().clone();
        let tabs = self.open_tab_folders();
        let groups = quick_targets(&request, &opposite, &tabs, &self.recent, &self.places);
        if let Some(window) = self.modal.take() {
            self.later.push_front(window);
        }
        self.show_picker(Picker::for_purpose(
            PickPurpose::Pack,
            request,
            side,
            groups,
        ))
    }

    /// The picker over the window found `folder`, and has closed.
    pub(super) fn pack_found(&mut self, folder: VPath) {
        if let Some(draft) = self.pack_draft() {
            draft.folder = folder;
        }
    }

    /// 압축하기 (or Enter) in the window: it closes, and its job is submitted. While something is
    /// wrong or missing it stays open.
    pub fn pack_confirmed(&mut self) -> Vec<Effect> {
        let errors = self.error_policy();
        let Some(draft) = self.pack_draft() else {
            return Vec::new();
        };
        let Ok(spec) = draft.spec(errors) else {
            return Vec::new();
        };
        let (origin, replaces) = (draft.origin, draft.replaces);
        self.close();
        let settings = &mut self.archives.settings;
        settings.pack_format = spec.how.format;
        settings.pack_strength = spec.how.strength;
        let mut effects = Vec::new();
        if let Some(id) = replaces {
            effects.push(Effect::Job(JobEffect::Dismiss(id)));
            self.recovered_anew(id);
        }
        effects.push(submit(JobSpec::Pack(spec), origin));
        effects
    }

    /// The recovered job `id` is asked for anew. The window that offered it, which was under the one that
    /// asked for its password, has it no more, and closes with its last one.
    pub(super) fn recovered_anew(&mut self, id: JobId) {
        if let Some(Modal::Recovery(recovery)) = &mut self.modal {
            recovery.jobs.retain(|job| job.id != id);
            if recovery.jobs.is_empty() {
                self.close();
            }
        }
    }

    /// 다시 실행 of the job `index` in the window of recovered jobs, which was to lock what it makes:
    /// the password is nowhere, so the window for archives, or that of 바꾸기, opens over that one to ask
    /// for it. The job stays among the recovered ones until it is asked for.
    pub(super) fn pack_again(&mut self, index: usize) -> Vec<Effect> {
        let serial = self.next_pack();
        let Some(Modal::Recovery(recovery)) = &self.modal else {
            return Vec::new();
        };
        let window = recovery
            .jobs
            .get(index)
            .and_then(|job| match job.clone().rest() {
                JobSpec::Pack(spec) => {
                    PackDraft::again(job.id, spec, serial).map(|draft| Modal::Pack(Box::new(draft)))
                }
                JobSpec::Convert(spec) => ConvertDraft::again(job.id, spec, serial)
                    .map(|draft| Modal::Convert(Box::new(draft))),
                _ => None,
            });
        if let Some(window) = window
            && let Some(recovery) = self.modal.replace(window)
        {
            self.later.push_front(recovery);
        }
        Vec::new()
    }
}
