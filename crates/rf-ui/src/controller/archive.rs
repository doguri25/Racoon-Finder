//! What the window does with archives outside its state: a password is tried on a worker, and the
//! provider forgets one.

use rf_core::VPath;
use rf_vfs::{Password, Provider as _};

use super::{Controller, post, spawn_worker};

impl Controller {
    /// Tries `password` on the archive at `path` on a worker, since the right one may take a while
    /// to tell from a wrong one (`Effect::Unlock`).
    pub(super) fn unlock(&self, path: VPath, password: Password) {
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

    pub(super) fn forget_password(&self, archive: &VPath) {
        self.files.archives().forget(archive);
    }
}
