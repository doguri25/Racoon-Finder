//! 꺼내기 (MACX-04): an external disk, a memory card, a disc, a disk image or, on macOS, a share of the
//! sidebar, or of 내 PC, is taken out of the system before the user unplugs it. A child of
//! [`state`](super), so these methods see the fields of [`AppState`].
//!
//! What goes is the disk, with every volume on it. The system does it on a worker ([`Effect::Eject`]),
//! and does not while anything reads or writes there. So the app does not ask it for a disk that a job
//! of its own still uses, and says so, and starts none there while it goes ([`AppState::may_run`]); and
//! every window lets go of the files it has open on the disk first ([`AppState::let_go_of`]). Its tabs
//! stay until the disk has gone, and then show the home folder ([`AppState::ejected`]); what did not
//! go is as it was, and the notice says which program uses it, where the system tells.
//!
//! What waits to be written to a slow stick may take minutes. The button in its row says so at once, and
//! a note a moment later, for the user must not unplug it yet. Which disks go is known once for all
//! windows ([`Ejects`]).

use rf_core::{Os, VPath};
use rf_jobs::{JobSpec, UndoRecord};
use rf_platform::DiskId;
use rf_platform::eject::{EjectError, Ejected};
use rf_vfs::{NameFolding, ShellPlace, is_within};

use super::{AppState, Effect, Ejects, load};
use crate::format::folder_label;
use crate::jobs::JobEffect;
use crate::pane::Pane;
use crate::places::{Place, PlaceKind};
use crate::words;

/// The name of 꺼내기 in the menus.
pub const EJECT_COMMAND: &str = "eject";

/// Whether `path`, or the archive it is in, is on one of the volumes mounted at `roots`.
pub(crate) fn is_on(path: &VPath, roots: &[VPath]) -> bool {
    let path = path.outermost();
    let folding = NameFolding::of(Os::CURRENT);
    roots.iter().any(|root| is_within(&path, root, folding))
}

/// Whether a walk of everything in `path` comes to one of the volumes mounted at `roots`.
fn comes_to(path: &VPath, roots: &[VPath]) -> bool {
    let folding = NameFolding::of(Os::CURRENT);
    is_on(path, roots) || roots.iter().any(|root| is_within(root, path, folding))
}

/// Whether this app was started from one of the volumes mounted at `roots`. No disk is asked.
fn runs_from(roots: &[VPath]) -> bool {
    let program = std::env::current_exe().ok();
    let program = program.and_then(|file| VPath::local(file).ok());
    program.is_some_and(|program| is_on(&program, roots))
}

impl AppState {
    /// The drives that the rows a command acts on in pane `side` stand for; none when the pane does
    /// not show 내 PC.
    pub(super) fn chosen_drives(&self, side: usize) -> Vec<&Place> {
        if self.shell_place_of(side) != Some(ShellPlace::Computer) {
            return Vec::new();
        }
        let drive_of = |origin: &std::path::Path| {
            self.places.iter().find(|place| {
                place.kind == PlaceKind::Drive && place.path.as_local() == Some(origin)
            })
        };
        self.target_entries(side)
            .into_iter()
            .filter_map(|(_, entry)| drive_of(entry.origin.as_deref()?))
            .collect()
    }

    /// Whether 꺼내기 is for what is chosen in pane `side`: drives of 내 PC that the user takes away.
    pub(super) fn can_eject(&self, side: usize) -> bool {
        let drives = self.chosen_drives(side);
        !drives.is_empty() && drives.iter().all(|place| place.ejects.is_some())
    }

    /// 꺼내기 of the item menu of 내 PC, in the active pane.
    pub fn eject_chosen(&mut self) -> Vec<Effect> {
        let side = self.active;
        if !self.can_eject(side) {
            return Vec::new();
        }
        let mut disks: Vec<DiskId> = Vec::new();
        for place in self.chosen_drives(side) {
            // Several volumes of one disk go as one.
            disks.extend(place.ejects.clone().filter(|disk| !disks.contains(disk)));
        }
        disks.iter().flat_map(|disk| self.eject(disk)).collect()
    }

    /// 꺼내기 of the row of the sidebar for the drive at `path`; nothing when it is there no more.
    pub(super) fn eject_drive(&self, path: &VPath) -> Vec<Effect> {
        // A favorite may be the same folder.
        let is_it = |place: &&Place| place.kind == PlaceKind::Drive && place.path == *path;
        let disk = self.places.iter().find(is_it);
        let disk = disk.and_then(|place| place.ejects.clone());
        disk.map(|disk| self.eject(&disk)).unwrap_or_default()
    }

    /// Asks for `disk` to be ejected.
    fn eject(&self, disk: &DiskId) -> Vec<Effect> {
        let on_it =
            |place: &&Place| place.kind == PlaceKind::Drive && place.ejects.as_ref() == Some(disk);
        let drives: Vec<&Place> = self.places.iter().filter(on_it).collect();
        let roots: Vec<VPath> = drives.iter().map(|place| place.path.clone()).collect();
        let idle = self.modal.is_none() && !self.quitting;
        if !idle || roots.is_empty() {
            return Vec::new();
        }
        let names: Vec<&str> = drives.iter().map(|place| place.label.as_str()).collect();
        let name = names.join(", ");
        let waits = self.eject_waits(&roots, &name);
        vec![waits.unwrap_or(Effect::Eject { roots, name })]
    }

    /// What is said when the disk `name`, whose volumes are at `roots`, cannot go now: a job still works
    /// on it, or it is the one that this app runs from, which no system lets go. `None` when it can.
    pub fn eject_waits(&self, roots: &[VPath], name: &str) -> Option<Effect> {
        if runs_from(roots) {
            return Some(Effect::Notice(words::eject_runs_here(name)));
        }
        let used = roots.iter().any(|root| self.jobs.work_in(root));
        used.then(|| Effect::Notice(words::eject_after_job(name)))
    }

    /// Whether the job that `effect` starts may: not one that works on a disk that is being ejected,
    /// which would go between two of its files. `history` gives the undo record that comes next, or
    /// (for `true`) the one that is redone next.
    pub fn may_run(
        &self,
        effect: &JobEffect,
        history: impl FnOnce(bool) -> Option<UndoRecord>,
    ) -> bool {
        let ejecting = self.ejecting();
        if ejecting.is_empty() {
            return true;
        }
        let works_there = |spec: &JobSpec| ejecting.iter().any(|root| spec.works_in(root));
        let undone = |record: Option<UndoRecord>| {
            record.is_some_and(|record| works_there(&JobSpec::Undo(record)))
        };
        !match effect {
            JobEffect::Submit { spec, .. } | JobEffect::Resubmit { spec, .. } => works_there(spec),
            JobEffect::Undo => undone(history(false)),
            JobEffect::Redo => undone(history(true)),
            _ => false,
        }
    }

    /// The disks that are being ejected are those of `ejects` from now on, which all windows share.
    pub fn share_ejects(&mut self, ejects: Ejects) {
        self.shell.ejects = ejects;
    }

    /// The volumes at `roots` are about to be ejected, by this window or another, and are among
    /// [`AppState::ejecting`], so that nothing of them is read. Walks and searches that come there
    /// stop, as do the counting and the checksums of a properties window. Their items have no preview,
    /// so that quick look closes, and what plays from them ends ([`AppState::follow_preview`]). The
    /// viewers' windows are the controller's.
    pub fn let_go_of(&mut self, roots: &[VPath]) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut stopped = Vec::new();
        for tab in self.panes.iter_mut().flat_map(Pane::tabs_mut) {
            let old = tab.generation();
            if comes_to(tab.location(), roots) && tab.stop_walk() {
                effects.extend(tab.recheck_left().map(Effect::Recheck));
                stopped.push((old, tab.generation()));
            }
        }
        for (old, new) in stopped {
            self.relisted(old, new);
        }
        let read = self.properties().is_some_and(|properties| {
            let mut items = properties.items.iter();
            items.any(|item| comes_to(&item.path, roots))
        });
        if read {
            effects.extend(self.stop_count());
            effects.extend(self.stop_hashes());
        }
        effects
    }

    /// The top folders of the volumes that are being ejected.
    pub fn ejecting(&self) -> Vec<VPath> {
        self.shell.ejects.roots()
    }

    /// The name of the disk `name` with the volumes at `more`, which the list did not have when it was
    /// asked for.
    pub fn eject_name(&self, name: &str, more: &[VPath]) -> String {
        let label = |root: &VPath| {
            let place = self.places.iter().find(|place| place.path == *root);
            place.map_or_else(|| folder_label(root), |place| place.label.clone())
        };
        let names = std::iter::once(name.to_owned()).chain(more.iter().map(label));
        names.collect::<Vec<_>>().join(", ")
    }

    /// Whether `path` is on a drive that is being ejected.
    pub fn is_being_ejected(&self, path: &VPath) -> bool {
        self.shell.ejects.has(path)
    }

    /// The system has answered for a disk, whose volumes at `gone` have gone: the tabs that showed a
    /// folder there, or what is in an archive there, show the home folder.
    pub fn ejected(&mut self, gone: &[VPath]) -> Vec<Effect> {
        let Some(home) = self.home.clone() else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        for tab in self.panes.iter_mut().flat_map(Pane::tabs_mut) {
            if is_on(tab.location(), gone) {
                effects.extend(load(Some(tab.navigate(home.clone()))));
            }
        }
        effects
    }

    /// Where a tab goes whose folder `path` went while its drive is being ejected: home, and not to
    /// the folder that the drives are mounted in. `None` for any other folder.
    pub(super) fn home_from_ejected(&self, path: &VPath) -> Option<VPath> {
        self.home.clone().filter(|_| self.is_being_ejected(path))
    }

    /// What the window that asked says of the drive `name`: that it has gone, or why it has not. That
    /// nobody knows whether all is written to it is said by its note ([`Ejects::end`]).
    pub fn eject_said(&mut self, name: &str, result: Result<Ejected, EjectError>) -> Vec<Effect> {
        match result {
            Ok(ejected) => vec![self.toast(words::eject_done(name, ejected), None)],
            Err(EjectError::Unfinished) => Vec::new(),
            Err(error) => vec![Effect::Notice(words::eject_failed(name, &error))],
        }
    }
}
