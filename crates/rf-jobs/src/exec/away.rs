//! Waiting for a drive or a network folder that went away while a job works on it (XFER-10).
//!
//! A job learns at its start which volumes its items are on ([`Ctx::learn_places`]). When a step
//! fails, it looks whether they are all there. If one is not, the step did not fail for good: the job
//! waits until the volume is back, and does the step again. A large file that was being copied goes on
//! where the disk was last known to have it.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rf_core::{ErrorKind, VPath};
use rf_vfs::{Mount, Provider};

use super::{Cause, Ctx, ExecEvent, Failed};
use crate::control::Control;
use crate::spec::JobSpec;

/// How long a job goes without looking at a drive that is not there, or seems to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patience {
    /// The time between two looks for a drive that is gone.
    pub look: Duration,
    /// How long after an error that sounds like a lost drive the drive may still seem to be there: the
    /// system takes a moment to let go of one that was pulled out.
    pub settle: Duration,
}

impl Default for Patience {
    fn default() -> Patience {
        Patience {
            look: Duration::from_secs(1),
            settle: Duration::from_secs(3),
        }
    }
}

/// How long a volume may take to say that it is there. One that takes longer (a server that does not
/// answer) is as good as gone.
const ANSWER: Duration = Duration::from_secs(5);

/// How often a job that waits for such an answer looks whether it was cancelled.
const GLANCE: Duration = Duration::from_millis(100);

/// How often in a row a step is done again that says that the drive is gone while the drive is there.
const BLIPS: u32 = 3;

/// The most folders a job asks for their volumes. What is in the others is still copied; it fails
/// when its drive goes, unless that is one of these.
const MOST_FOLDERS: usize = 64;

/// The volumes a job works on.
#[derive(Debug, Default)]
pub(super) struct Places {
    mounts: Vec<(Arc<dyn Provider>, Mount)>,
    /// Whether an error that may mean a lost drive turned out to mean a bad spot on one that is
    /// there: later ones are not waited out again, since there may be thousands.
    settled: bool,
}

impl Ctx<'_> {
    /// Learns which volumes the items of `spec` are on, and go to. A job that is over in one step
    /// learns nothing, and fails when its drive is not there.
    pub(super) fn learn_places(&mut self, spec: &JobSpec) {
        let mut folders = HashSet::new();
        let mut note = |path: &VPath| {
            if folders.len() < MOST_FOLDERS {
                let path = on_disk(path);
                folders.insert(path.parent().unwrap_or(path));
            }
        };
        match spec {
            JobSpec::Transfer(transfer) => {
                for item in &transfer.items {
                    note(&item.target);
                    note(&item.source);
                }
            }
            JobSpec::Delete(delete) => delete.paths.iter().for_each(note),
            JobSpec::Pack(pack) => {
                note(&pack.target);
                pack.sources.iter().for_each(note);
            }
            _ => {}
        }
        for folder in folders {
            let Ok(provider) = self.provider(&folder) else {
                continue;
            };
            let Some(mount) = provider.mount(&folder) else {
                continue;
            };
            if self.places.mounts.iter().all(|(_, known)| *known != mount) {
                self.places.mounts.push((provider, mount));
            }
        }
    }

    /// Finds out whether `failed` came of a volume that is not there, and notes it in `failed`: then
    /// what failed is worth another try once the volume is back.
    pub(super) fn judge(&mut self, failed: &mut Failed) -> bool {
        let lost = failed.lost.unwrap_or_else(|| self.is_lost(failed));
        failed.lost = Some(lost);
        lost
    }

    fn is_lost(&mut self, failed: &Failed) -> bool {
        let Cause::Error(error) = &failed.cause else {
            return false;
        };
        // What a volume that is there says, and what is not about a volume.
        let there = matches!(
            error.kind(),
            ErrorKind::Cancelled
                | ErrorKind::AlreadyExists
                | ErrorKind::DirectoryNotEmpty
                | ErrorKind::StorageFull
                | ErrorKind::CrossesDevices
                | ErrorKind::Unsupported
                | ErrorKind::PasswordNeeded
                | ErrorKind::PasswordWrong
        );
        if there || self.places.mounts.is_empty() {
            return false;
        }
        if !self.all_there() {
            return true;
        }
        let said = matches!(error.kind(), ErrorKind::Disconnected | ErrorKind::TimedOut);
        if !said && (self.places.settled || !error.may_be_gone()) {
            return false;
        }
        // The system may not have noticed yet that the drive is gone.
        let until = Instant::now() + self.env.patience.settle;
        while Instant::now() < until && !self.env.control.is_cancelled() {
            let step = self.env.patience.look.min(self.env.patience.settle / 4);
            self.env.control.rest(step);
            if !self.all_there() {
                return true;
            }
        }
        self.places.settled |= !said;
        said
    }

    /// Whether every volume of the job is there.
    fn all_there(&self) -> bool {
        let mut mounts = self.places.mounts.iter();
        mounts.all(|(provider, mount)| is_there(provider, mount, &self.env.control))
    }

    /// Waits for the volumes of the job when `failed` came of one that is not there, and says whether
    /// the step is to be done again. `blips` counts how often in a row the volumes were there after
    /// all. Fails once the job is cancelled.
    pub(super) fn waits_for_place(
        &mut self,
        failed: &mut Failed,
        blips: &mut u32,
    ) -> rf_core::Result<bool> {
        if !self.judge(failed) {
            return Ok(false);
        }
        self.check()?;
        if self.all_there() {
            *blips += 1;
            return Ok(*blips <= BLIPS);
        }
        *blips = 0;
        self.emit(ExecEvent::Away(true));
        let back = self.look_until_there();
        self.emit(ExecEvent::Away(false));
        back.map(|()| true)
    }

    fn look_until_there(&self) -> rf_core::Result<()> {
        loop {
            self.env.control.rest(self.env.patience.look);
            self.check()?;
            if self.all_there() {
                return Ok(());
            }
        }
    }
}

/// The file of the disk `path` is in, when it is in an archive, or in one in another; else `path`.
fn on_disk(path: &VPath) -> VPath {
    let mut path = path.clone();
    while let Some(holder) = path.holder() {
        path = holder;
    }
    path
}

/// Whether `mount` is there. A volume that does not answer in time, or before the job is cancelled, is
/// not: it is asked on a thread of its own, which ends when the system gives up.
fn is_there(provider: &Arc<dyn Provider>, mount: &Mount, control: &Control) -> bool {
    let (tell, told) = mpsc::channel();
    let asked = {
        let (provider, mount) = (Arc::clone(provider), mount.clone());
        thread::Builder::new()
            .name("rf-jobs-look".to_owned())
            .spawn(move || {
                let _ = tell.send(provider.is_mounted(&mount));
            })
    };
    if asked.is_err() {
        // No thread to be had: the job itself has to wait for the answer.
        return provider.is_mounted(mount);
    }
    let until = Instant::now() + ANSWER;
    loop {
        match told.recv_timeout(GLANCE) {
            Ok(there) => return there,
            Err(RecvTimeoutError::Timeout) if Instant::now() < until && !control.is_cancelled() => {
            }
            Err(_) => return false,
        }
    }
}
