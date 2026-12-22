//! What the window does with archives outside its state: a password is tried on a worker, the
//! provider forgets one, and the menus offer the encodings of the names and the choices of 보기 ▸
//! 설정 ▸ 압축 파일.

use rf_archive::NameEncoding;
use rf_core::VPath;
use rf_vfs::{Password, Provider as _};

use super::{Controller, post, spawn_worker};
use crate::settings::ArchiveSettings;
use crate::state::{AppState, ArchiveWork, name_encoding_of};
use crate::windows;

impl Controller {
    /// Carries out `work` ([`Effect::Archive`](crate::state::Effect::Archive)).
    pub(super) fn archive_work(&self, work: ArchiveWork) {
        let archives = self.files.archives();
        match work {
            ArchiveWork::Unlock { path, password } => self.unlock(path, password),
            ArchiveWork::ForgetPassword(archive) => archives.forget(&archive),
            ArchiveWork::SetNameEncoding { file, encoding } => {
                archives.set_encoding(&file, encoding);
            }
            ArchiveWork::SetOptions(options) => archives.set_options(options),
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
            post(id, move |c| {
                c.update(|state| state.unlocked(&path, result));
            });
        });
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

    /// The commands of the menus for archives: an encoding of the names, and the choices of 보기 ▸
    /// 설정 ▸ 압축 파일. True when `name` was one of them.
    pub(super) fn archive_command(&self, name: &str) -> bool {
        if let Some(encoding) = name_encoding_of(name) {
            self.set_name_encoding(encoding);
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
