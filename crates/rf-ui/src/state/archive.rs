//! Archives in the panes (PRD ARC-01, 06, 08), from the state's side: a file with an archive's
//! name opens as a folder in its pane, and what is in it is listed, looked at, searched and copied
//! out as in a folder of the disk (`rf_archive`).
//!
//! - **Opening goes by the name alone** ([`AppState::open_file`]): no look at the file on this
//!   thread. When its bytes turn out to be no archive the app reads, the tab goes back and the file
//!   opens in its own app ([`AppState::not_an_archive`]).
//! - **A locked list asks for its password** ([`AppState::list_locked`]) over the pane that shows
//!   it. The password goes to a worker ([`Effect::Unlock`]) and from there to the provider alone:
//!   no state, log or setting keeps it. One that 기억 was off for is forgotten when no tab shows
//!   the archive any more and no job runs ([`AppState::forget_passwords`]).
//! - **Nothing in an archive is changed**: a command that would is refused with a notice
//!   ([`AppState::archive_refusal`]), and so is one that needs a file of the disk.

use rf_archive::Format;
use rf_core::{ErrorKind, VPath};
use rf_jobs::PasswordAnswer;
use rf_vfs::Password;

use super::{AppState, Effect, LEFT, RIGHT, load};
use crate::dialogs::{Modal, PasswordDialog, PasswordFor};
use crate::history::Way;
use crate::jobs::JobEffect;
use crate::keys::Command;
use crate::loader::{LoadEvent, is_locked};
use crate::pane::{LoadStatus, Pane, Tab};
use crate::resolver::QuestionId;
use crate::words::{self, Blocked};

/// What the window keeps of the archives it opened.
#[derive(Debug)]
pub(super) struct ArchiveWork {
    /// The tabs sent into a file by its name, until their listing says what the file is.
    opening: Vec<Opening>,
    /// The archives whose passwords are to be forgotten.
    lent: Vec<VPath>,
    /// Whether 기억 is on in the next window that asks for a password.
    keep: bool,
    /// [`PasswordDialog::serial`] of the last one.
    serial: i32,
}

impl Default for ArchiveWork {
    fn default() -> ArchiveWork {
        ArchiveWork {
            opening: Vec::new(),
            lent: Vec::new(),
            keep: true,
            serial: 0,
        }
    }
}

/// A tab on its way into a file with an archive's name.
#[derive(Debug)]
struct Opening {
    /// The tab's request.
    generation: u64,
    file: VPath,
    /// The tab was opened for it, beside a pinned one.
    forked: bool,
}

/// Whether `place` is in the archive `file`, or in one that is in it.
fn is_inside(place: &VPath, file: &VPath) -> bool {
    std::iter::successors(place.holder(), VPath::holder).any(|holder| holder == *file)
}

impl AppState {
    /// Whether pane `side` shows the inside of an archive.
    pub(super) fn in_archive(&self, side: usize) -> bool {
        self.tab(side).location().holder().is_some()
    }

    /// Opens `file` from tab `index` of pane `side`: an archive shows its inside there (or in a
    /// tab beside a pinned one), any other file opens in its app.
    pub(super) fn open_file(&mut self, side: usize, index: usize, file: VPath) -> Vec<Effect> {
        if !file.file_name().is_some_and(Format::is_archive_name) {
            return open_outside(file);
        }
        let pane = &self.panes[side];
        let shows = pane.active() == index;
        let forked = pane.tabs().get(index).is_some_and(Tab::pinned);
        let Some(request) = self.navigate_tab(side, index, VPath::archive(&file)) else {
            return Vec::new();
        };
        let generation = request.generation;
        let known = self.generations();
        let opening = &mut self.archives.opening;
        opening.retain(|opening| known.contains(&opening.generation));
        opening.push(Opening {
            generation,
            file,
            forked,
        });
        let mut effects = vec![Effect::Load(request)];
        // No one move of the other pane follows it there.
        if shows {
            effects.extend(self.sync_lost());
        }
        effects
    }

    /// Takes the end of a tab's first listing of a file it was sent into by its name: when that is
    /// no archive the app can read, the tab goes back to where it was, and the file opens in its
    /// own app. `None` for any other event.
    pub(super) fn not_an_archive(&mut self, event: &LoadEvent) -> Option<Vec<Effect>> {
        if !matches!(
            event,
            LoadEvent::Failed { .. }
                | LoadEvent::Listed { .. }
                | LoadEvent::Found { .. }
                | LoadEvent::Locked { .. }
        ) {
            return None;
        }
        let generation = event.generation();
        let opening = &mut self.archives.opening;
        let at = opening
            .iter()
            .position(|opening| opening.generation == generation)?;
        let Opening { file, forked, .. } = opening.swap_remove(at);
        let LoadEvent::Failed {
            kind: ErrorKind::Unsupported,
            ..
        } = event
        else {
            return None;
        };
        let (side, index) = self.place_of(generation)?;
        let mut effects = if forked {
            let shows = self.panes[side].active() == index;
            self.close_one(side, index);
            if shows {
                self.panes[side].select_tab(index.saturating_sub(1));
            }
            Vec::new()
        } else {
            load(self.panes[side].tabs_mut()[index].go_back())
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        effects.push(Effect::Notice(words::archive_not_read(&name)));
        effects.extend(open_outside(file));
        Some(effects)
    }

    /// The list of the archive that the tab whose request was `generation` shows is locked, and
    /// `path` is what its password unlocks. The window asks for it, unless another shows already or
    /// the pane shows another tab: the tab's own message has 다시 시도, which asks then.
    pub(super) fn list_locked(&mut self, generation: u64, path: VPath) {
        let shows = [LEFT, RIGHT].into_iter().any(|side| {
            (self.layout.dual || side == self.active) && self.tab(side).generation() == generation
        });
        let Some(archive) = path.holder().filter(|_| shows && self.modal.is_none()) else {
            return;
        };
        let dialog = self.password_dialog(archive, PasswordFor::List(path), false);
        self.open(Modal::Password(dialog));
    }

    /// The window that asks for the password of `archive`. `wrong`: the last one given was.
    pub(super) fn password_dialog(
        &mut self,
        archive: VPath,
        asks: PasswordFor,
        wrong: bool,
    ) -> PasswordDialog {
        self.archives.serial = self.archives.serial.wrapping_add(1);
        PasswordDialog {
            archive,
            asks,
            wrong,
            trying: false,
            keep: self.archives.keep,
            serial: self.archives.serial,
        }
    }

    /// 확인 in the window that asks for a password: a worker tries it, or the job that asked goes
    /// on with it. `keep`: 기억, until the app ends.
    pub fn password_given(&mut self, text: &str, keep: bool) -> Vec<Effect> {
        let Some(Modal::Password(dialog)) = &mut self.modal else {
            return Vec::new();
        };
        if text.is_empty() || dialog.trying {
            return Vec::new();
        }
        self.archives.keep = keep;
        dialog.keep = keep;
        let password = Password::new(text);
        match &dialog.asks {
            PasswordFor::List(path) => {
                let path = path.clone();
                dialog.trying = true;
                vec![Effect::Unlock { path, password }]
            }
            PasswordFor::Job(id) => {
                let id = *id;
                self.close();
                let answer = Some(PasswordAnswer { password, keep });
                vec![Effect::Job(JobEffect::AnswerPassword(id, answer))]
            }
        }
    }

    /// What the worker found of the password given for the list at `path`
    /// ([`Effect::Unlock`]): the tabs that wait for it list their folders, or the window asks
    /// again.
    pub fn unlocked(&mut self, path: &VPath, result: Result<(), ErrorKind>) -> Vec<Effect> {
        let Some(archive) = path.holder() else {
            return Vec::new();
        };
        let waits = |modal: &Modal| {
            matches!(modal, Modal::Password(dialog)
                if dialog.trying && matches!(&dialog.asks, PasswordFor::List(at) if at == path))
        };
        let shown = self.modal.as_ref().is_some_and(waits);
        let Some(at) = self
            .modal
            .iter()
            .chain(&self.later)
            .position(waits)
            .filter(|_| !self.quitting)
        else {
            // It was closed meanwhile: nobody wants the password kept.
            return result
                .map(|()| Effect::ForgetPassword(archive))
                .into_iter()
                .collect();
        };
        let serial = self.archives.serial.wrapping_add(1);
        let dialog = self.modal.iter_mut().chain(&mut self.later).nth(at);
        let Some(Modal::Password(dialog)) = dialog else {
            return Vec::new();
        };
        if matches!(result, Err(kind) if is_locked(kind)) {
            dialog.wrong = true;
            dialog.trying = false;
            dialog.serial = serial;
            self.archives.serial = serial;
            return Vec::new();
        }
        let keep = dialog.keep;
        if shown {
            self.close();
        } else {
            self.later.retain(|modal| !waits(modal));
        }
        if let Err(kind) = result {
            return vec![Effect::Notice(words::cannot_open(kind))];
        }
        let lent = &mut self.archives.lent;
        lent.retain(|lent| *lent != archive);
        if !keep {
            lent.push(archive.clone());
        }
        self.relist(|tab| waits_for_password(tab) && is_inside(tab.location(), &archive))
    }

    /// The window that asks for the password of a list closed without one: each pane that shows it
    /// goes back to the folder the archive is in, where the archive is selected.
    pub(super) fn password_refused(&mut self, path: &VPath) -> Vec<Effect> {
        let Some((archive, folder)) = path.holder().zip(path.above()) else {
            return Vec::new();
        };
        let name = archive.file_name().unwrap_or_default().to_os_string();
        let mut effects = Vec::new();
        for side in [LEFT, RIGHT] {
            let tab = self.tab(side);
            if !waits_for_password(tab) || !is_inside(tab.location(), &archive) {
                continue;
            }
            let back = tab.history().list(Way::Back).next();
            let came_from_there = back.is_some_and(|place| place.folder == folder);
            let request = self.move_shown(side, |tab| {
                if came_from_there {
                    tab.go_back()
                } else {
                    Some(tab.navigate(folder.clone()))
                }
            });
            effects.extend(load(request));
            let selected = self.tab_mut(side).select_names(std::slice::from_ref(&name));
            effects.extend(selected.map(|row| Effect::ScrollTo { side, row }));
        }
        effects
    }

    /// The question `id` of a job for a password was closed without one.
    pub(super) fn job_password_refused(id: QuestionId) -> Vec<Effect> {
        vec![Effect::Job(JobEffect::AnswerPassword(id, None))]
    }

    /// The passwords given with 기억 off go once no tab shows their archives and no job runs, which
    /// may read from them. The controller calls this after every change.
    pub fn forget_passwords(&mut self) -> Vec<Effect> {
        if self.archives.lent.is_empty() || self.jobs.active() > 0 {
            return Vec::new();
        }
        let shows = |archive: &VPath| {
            let mut tabs = self.panes.iter().flat_map(Pane::tabs);
            tabs.any(|tab| is_inside(tab.location(), archive))
        };
        let (kept, gone) = std::mem::take(&mut self.archives.lent)
            .into_iter()
            .partition(shows);
        self.archives.lent = kept;
        gone.into_iter().map(Effect::ForgetPassword).collect()
    }

    /// What `command` does in pane `side` when it shows the inside of an archive, in the place of
    /// what it does in a folder of the disk; `None` for such a folder, and for a command that works
    /// in an archive as well.
    pub(super) fn archive_refusal(
        &mut self,
        side: usize,
        command: &Command,
    ) -> Option<Vec<Effect>> {
        if !self.in_archive(side) {
            return None;
        }
        let what = match command {
            Command::NewFolder => Blocked::NewFolder,
            Command::Rename => Blocked::Rename,
            Command::Trash | Command::DeletePermanently => Blocked::Delete,
            Command::Paste | Command::PasteMove => Blocked::Paste,
            Command::Cut => Blocked::Cut,
            Command::OpenWith | Command::RunAsAdmin => Blocked::OpenWith,
            Command::OpenTerminal => Blocked::Terminal,
            // The system knows no item in an archive: the app's own window and menu show.
            Command::SystemProperties => return Some(self.open_properties(side)),
            Command::SystemMenu => return Some(self.app_menu(side)),
            _ => return None,
        };
        Some(vec![Effect::Notice(words::archive_blocked(what))])
    }
}

/// Whether `tab` could not list its folder for want of a password.
fn waits_for_password(tab: &Tab) -> bool {
    matches!(tab.status(), LoadStatus::Failed(kind) if is_locked(kind))
}

/// Opens `file` in its app. One in an archive is no file an app can open.
fn open_outside(file: VPath) -> Vec<Effect> {
    if file.holder().is_some() {
        return vec![Effect::Notice(words::archive_blocked(Blocked::Open))];
    }
    vec![Effect::OpenFile(file)]
}
