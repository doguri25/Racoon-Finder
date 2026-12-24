//! What the window does with archives outside its state: a password is tried on a worker, the
//! provider forgets one, a file in one opens from a copy, and the menus offer the encodings of the
//! names and the choices of 보기 ▸ 설정 ▸ 압축 파일.

use std::time::Duration;

use rf_archive::NameEncoding;
use rf_core::{Error, VPath};
use rf_jobs::JobId;
use rf_vfs::{CancelToken, Password, Provider as _};

use super::{Controller, post, spawn_worker};
use crate::settings::ArchiveSettings;
use crate::state::{AppState, ArchiveWork, Effect, name_encoding_of};
use crate::unpack::{self, Unpack, UnpackWay};
use crate::{open, windows, words};

/// How long a file of an archive may take to open before the job panel shows it.
const OPENING_SHOWS_AFTER: Duration = Duration::from_millis(600);

impl Controller {
    /// Carries out `work` ([`Effect::Archive`]).
    pub(super) fn archive_work(&self, work: ArchiveWork) {
        let archives = self.files.archives();
        match work {
            ArchiveWork::Unlock { path, password } => self.unlock(path, password),
            ArchiveWork::Plan { asked, note } => self.plan_unpack(asked, note),
            ArchiveWork::ForgetPassword(archive) => self.forget_password(&archive),
            ArchiveWork::SetNameEncoding { file, encoding } => {
                archives.set_encoding(&file, encoding);
            }
            ArchiveWork::SetOptions(options) => archives.set_options(options),
            ArchiveWork::FolderForCopy(file) => self.folder_for_copy(file),
            ArchiveWork::OpenCopy(copy) => {
                let id = self.id;
                open::open_copy(copy, move |kind| {
                    post(id, move |c| c.notice(&words::cannot_open(kind)));
                });
            }
        }
    }

    /// Makes the folder `file` is copied into to be opened, on a worker
    /// ([`ArchiveWork::FolderForCopy`]).
    fn folder_for_copy(&self, file: VPath) {
        let (files, id) = (self.files.clone(), self.id);
        spawn_worker(id, "rf-ui-copy-folder", move || {
            let folder = match files.folder_for_copy() {
                Ok(folder) => VPath::local(&folder).map_err(|error| Error::from(error).kind()),
                Err(error) => {
                    Err(Error::io("make a folder for a copy", file.clone(), error).kind())
                }
            };
            post(id, move |c| {
                c.update(|state| state.copy_to_open(&file, folder));
            });
        });
    }

    /// Shows the row of the job `id`, which opens a file, in every window once it has taken a
    /// while ([`AppState::show_job`]).
    pub(super) fn show_job_later(id: JobId) {
        slint::Timer::single_shot(OPENING_SHOWS_AFTER, move || {
            windows::for_each(|c| {
                let shows = c
                    .state
                    .borrow_mut()
                    .as_mut()
                    .map(|state| state.show_job(id));
                if shows == Some(true) {
                    c.redraw_jobs(false);
                }
            });
        });
    }

    /// The provider forgets the password of `archive`, a file ([`ArchiveWork::ForgetPassword`]);
    /// another window that shows what is in it has it forgotten in its turn.
    fn forget_password(&self, archive: &VPath) {
        let taken = windows::others(self.id).into_iter().any(|other| {
            let takes = |c: &Controller| {
                let mut state = c.state.borrow_mut();
                state
                    .as_mut()
                    .is_some_and(|state| state.takes_lent(archive))
            };
            windows::with(other, takes) == Some(true)
        });
        if !taken {
            self.files.archives().forget(&VPath::archive(archive));
        }
    }

    /// Tries `password` on the archive at `path` on a worker, since the right one may take a while
    /// to tell from a wrong one ([`ArchiveWork::Unlock`]).
    fn unlock(&self, path: VPath, password: Password) {
        let archives = self.files.archives().clone();
        let id = self.id;
        spawn_worker(id, "rf-ui-unlock", move || {
            let result = archives.unlock(&path, &password);
            drop(password);
            let result = result.map_err(|error| error.kind());
            // Without its window nobody waits for it: another one has it forgotten.
            windows::post_or_active(id, move |c| {
                c.update(|state| state.unlocked(&path, result));
            });
        });
    }

    /// Looks into the archives of `asked` on a worker, for how they are unpacked
    /// ([`ArchiveWork::Plan`]).
    fn plan_unpack(&self, asked: Unpack, note: u64) {
        let (vfs, id) = (self.files.all(), self.id);
        spawn_worker(id, "rf-ui-unpack", move || {
            let planned = unpack::plan(&vfs, &asked, &CancelToken::new());
            post(id, move |c| {
                c.update(|state| state.unpack_planned(asked, note, planned));
            });
        });
    }

    /// The title of ‘이름’ 폴더에 풀기 in pane `side`; `None` when nothing is to unpack there.
    pub(super) fn unpack_title(&self, side: usize) -> Option<String> {
        self.state.borrow().as_ref()?.unpack_title(side)
    }

    /// The title of ‘이름’.zip으로 압축 in pane `side`; `None` when nothing is to pack there.
    pub(super) fn pack_title(&self, side: usize) -> Option<String> {
        self.state.borrow().as_ref()?.pack_title(side)
    }

    /// The encoding chosen for the names of the archive that pane `side` shows the inside of;
    /// `None` in any other folder.
    pub(super) fn name_encoding(&self, side: usize) -> Option<NameEncoding> {
        let state = self.state.borrow();
        let file = state.as_ref()?.archive_of(side)?;
        Some(self.files.archives().encoding(&file))
    }

    /// The choices of 보기 ▸ 설정 ▸ 압축 파일; `None` before the panes show.
    pub(super) fn archive_settings(&self) -> Option<ArchiveSettings> {
        self.state.borrow().as_ref().map(AppState::archive_settings)
    }

    /// The names of the archive in the active pane are read in `encoding`, in every window that
    /// shows it.
    fn set_name_encoding(&self, encoding: NameEncoding) {
        let file = {
            let state = self.state.borrow();
            state
                .as_ref()
                .and_then(|state| state.archive_of(state.active()))
        };
        let Some(file) = file else {
            return;
        };
        self.update(|state| state.set_name_encoding(encoding));
        for other in windows::others(self.id) {
            windows::with(other, |c| {
                c.update(|state| state.reread_archive(&file));
            });
        }
    }

    /// The commands of the menus for archives: the ways to unpack them but the key's, to pack at once,
    /// an encoding of the names, and the choices of 보기 ▸ 설정 ▸ 압축 파일. True when `name` was one of them.
    pub(super) fn archive_command(&self, name: &str) -> bool {
        if let Some(encoding) = name_encoding_of(name) {
            self.set_name_encoding(encoding);
            return true;
        }
        let at_once: Option<fn(&mut AppState) -> Vec<Effect>> = match name {
            "unpack-all" => Some(|state| state.unpack_by(UnpackWay::Auto)),
            "unpack-here" => Some(|state| state.unpack_by(UnpackWay::Here)),
            "unpack-named" => Some(|state| state.unpack_by(UnpackWay::Named)),
            "unpack-to" => Some(AppState::unpack_to),
            "pack-here" => Some(AppState::pack_here),
            _ => None,
        };
        if let Some(command) = at_once {
            self.update(command);
            return true;
        }
        let flip: fn(&mut ArchiveSettings) = match name {
            "toggle-archives-here" => |settings| settings.open_here = !settings.open_here,
            "toggle-archives-mac-files" => {
                |settings| settings.hide_mac_files = !settings.hide_mac_files
            }
            "toggle-archives-compose" => {
                |settings| settings.compose_names = !settings.compose_names
            }
            "toggle-transfers-compose" => {
                self.toggle_transfers_compose();
                return true;
            }
            "toggle-photos-on-open" => {
                self.change_photo_settings(|settings| settings.on_open = !settings.on_open);
                return true;
            }
            _ => return false,
        };
        self.update(|state| {
            let mut settings = state.archive_settings();
            flip(&mut settings);
            state.change_archive_settings(settings)
        });
        true
    }
}
