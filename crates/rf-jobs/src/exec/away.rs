//! Waiting for a drive, a network folder or a server that went away while a job works on it (XFER-10).
//!
//! A job learns at its start which volumes its items are on ([`Ctx::learn_places`]). When a step
//! fails, it looks whether they are all there. If one is not, the step did not fail for good: the job
//! waits until the volume is back, and does the step again. A large file that was being copied goes on
//! where the disk was last known to have it, and what the drive did not keep of the files before it is
//! made again ([`super::lately`]).
//!
//! A transfer that goes on with what an earlier run left waits for the volumes of that run before it
//! does anything ([`Ctx::find_places`]).

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rf_core::{ErrorKind, Scheme, VPath};
use rf_vfs::{DiskId, Mount, Provider, working};

use super::{Cause, Ctx, ExecEvent, Failed};
use crate::control::Control;
use crate::journal::{Record, remove_orphans};
use crate::spec::{JobSpec, KnownVolume, Resumes, TransferSpec, Unswept};
use crate::undo::UndoRecord;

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

/// The volumes a job waits for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missing {
    /// Their top folders.
    pub roots: Vec<VPath>,
    /// The disks they are on, as far as those are known.
    pub disks: Vec<DiskId>,
}

/// The volumes a job works on.
#[derive(Debug, Default)]
pub(super) struct Places {
    volumes: Vec<Volume>,
    /// Whether an error that may mean a lost drive turned out to mean a bad spot on one that is
    /// there: later ones are not waited out again, since there may be thousands.
    settled: bool,
    /// How often the job has gone on after a volume was not there.
    waits: u32,
}

impl Places {
    /// How often the job has gone on after a volume was not there: what was on it may have changed
    /// each time.
    pub(super) fn waits(&self) -> u32 {
        self.waits
    }

    fn add(&mut self, provider: Arc<dyn Provider>, mount: Mount) {
        // What an earlier run noted of a volume is no more than these.
        let told = |mount: &Mount| (mount.root().to_owned(), mount.id().to_owned());
        let new = told(&mount);
        if self.volumes.iter().all(|known| told(&known.mount) != new) {
            self.volumes.push(Volume {
                provider,
                mount,
                disk: Arc::default(),
                asked: RefCell::default(),
            });
        }
    }

    /// Asks which disks the volumes are on, on a thread of its own: it is of use only once one of them
    /// is gone, and the job does not wait for a disk that does not answer.
    fn ask_disks(&self) {
        let unknown = |volume: &&Volume| volume.disk.get().is_none();
        let asked: Vec<_> = self
            .volumes
            .iter()
            .filter(unknown)
            .filter_map(|volume| {
                let provider = Arc::clone(&volume.provider);
                Some((provider, volume.root()?, Arc::clone(&volume.disk)))
            })
            .collect();
        let ask = move || {
            for (provider, root, disk) in asked {
                if let Some(found) = provider.disk(&root) {
                    let _ = disk.set(found);
                }
            }
        };
        // Without a thread to be had they stay unknown.
        let _ = thread::Builder::new()
            .name("rf-jobs-disks".to_owned())
            .spawn(ask);
    }
}

#[derive(Debug)]
struct Volume {
    provider: Arc<dyn Provider>,
    mount: Mount,
    /// The disk it is on, once that is known.
    disk: Arc<OnceLock<DiskId>>,
    /// Where the answer comes to a question that took too long. It is waited for the next time: a
    /// server that never answers is asked once.
    asked: RefCell<Option<Receiver<bool>>>,
}

impl Volume {
    /// Whether the volume is there. One that does not answer in time, or before the job is cancelled,
    /// is not: it is asked on a thread of its own, which ends when the system gives up.
    fn is_there(&self, control: &Control) -> bool {
        let still_out = |told: &Receiver<bool>| told.try_recv() == Err(TryRecvError::Empty);
        // An answer that came since says nothing of now.
        let asked = self.asked.take().filter(still_out);
        let Some(told) = asked.or_else(|| self.ask(control)) else {
            // No thread to be had: the job itself has to wait for the answer.
            return self.provider.is_mounted(&self.mount);
        };
        let until = Instant::now() + ANSWER;
        loop {
            match told.recv_timeout(GLANCE) {
                Ok(there) => return there,
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= until || control.is_cancelled() {
                self.asked.replace(Some(told));
                return false;
            }
        }
    }

    fn ask(&self, control: &Control) -> Option<Receiver<bool>> {
        let (tell, told) = mpsc::channel();
        let (provider, mount) = (Arc::clone(&self.provider), self.mount.clone());
        let cancel = control.cancel_token();
        thread::Builder::new()
            .name("rf-jobs-look".to_owned())
            .spawn(move || {
                let _working = working(&cancel);
                let _ = tell.send(provider.is_mounted(&mount));
            })
            .ok()?;
        Some(told)
    }

    fn root(&self) -> Option<VPath> {
        let root = self.mount.root();
        match root.to_str().map(VPath::parse) {
            // A server has an address where a volume has a folder.
            Some(Ok(server)) if server.scheme() == Scheme::Remote => Some(server),
            _ => VPath::local(root).ok(),
        }
    }
}

/// The root of the [`Mount`] of a volume that was noted as `root`.
fn mounted_at(root: &VPath) -> Option<PathBuf> {
    match root.scheme() {
        Scheme::Remote => Some(PathBuf::from(root.to_uri())),
        _ => root.to_extended_length(),
    }
}

impl Ctx<'_> {
    /// Waits until the volumes are there that the earlier runs of `spec` worked on: without them it
    /// would take what those did for gone. Then removes what they left of temporary files where nobody
    /// could look until now, and tells what it could not look at: a server may let nobody in before it has a
    /// password, or go away again. Fails once the job is cancelled.
    pub(super) fn find_places(&mut self, spec: &TransferSpec) -> rf_core::Result<()> {
        let Some(before) = &spec.resumes else {
            return Ok(());
        };
        let Resumes {
            places,
            unswept,
            partials,
            ..
        } = &**before;
        for KnownVolume { root, id } in places {
            if let (Ok(provider), Some(path)) = (self.provider(root), mounted_at(root)) {
                self.places.add(provider, Mount::new(path, id));
            }
        }
        self.wait_until_there()?;
        let mut stays = Vec::new();
        for Unswept { job, folders } in unswept {
            let (_, folders) = remove_orphans(self.env.vfs, *job, folders, partials, false);
            if !folders.is_empty() {
                stays.push(Unswept { job: *job, folders });
            }
        }
        self.emit(ExecEvent::Unswept(stays));
        Ok(())
    }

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
            JobSpec::Convert(convert) => convert.sources.iter().for_each(note),
            JobSpec::Sync(sync) => {
                let work = &sync.work;
                for copy in &work.copies {
                    note(&copy.to);
                    note(&copy.from);
                }
                work.deletes.iter().for_each(|it| note(&it.path));
                work.folders.iter().for_each(|it| note(&it.to));
            }
            JobSpec::Dedupe(dedupe) => {
                for alike in &dedupe.alike {
                    note(&alike.keep.path);
                    alike.go.iter().for_each(|go| note(&go.path));
                }
            }
            JobSpec::ComposeNames { items, .. } => items.iter().for_each(note),
            JobSpec::RenameMany { items, .. } => items.iter().for_each(|item| note(&item.path)),
            JobSpec::MakeFolders { parent, names } => {
                // They are all in one folder.
                let first = names.iter().find_map(|name| parent.join(name).ok());
                first.iter().for_each(note);
            }
            JobSpec::Undo(
                record @ (UndoRecord::Moved { .. }
                | UndoRecord::Copied { .. }
                | UndoRecord::RenamedMany { .. }
                | UndoRecord::FoldersMade { .. }
                | UndoRecord::FoldersRemoved { .. }
                | UndoRecord::Synced { .. }),
            ) => {
                record.paths().into_iter().flatten().for_each(note);
            }
            _ => {}
        }
        for folder in folders {
            let Ok(provider) = self.provider(&folder) else {
                continue;
            };
            if let Some(mount) = provider.mount(&folder) {
                self.places.add(provider, mount);
            }
        }
        // Whoever listens is told of them.
        if self.env.on_event.is_some() {
            self.places.ask_disks();
        }
        if matches!(spec, JobSpec::Transfer(_)) {
            self.note_places();
        }
    }

    /// Notes the volumes in the journal, for a later run to wait for ([`find_places`](Self::find_places)).
    fn note_places(&self) {
        let Some(journal) = self.env.journal else {
            return;
        };
        let volumes = self.places.volumes.iter();
        let known = volumes
            .filter(|volume| volume.mount.lasts())
            .filter_map(|volume| {
                let id = volume.mount.id().to_owned();
                volume.root().map(|root| KnownVolume { root, id })
            });
        let places: Vec<_> = known.collect();
        if !places.is_empty() {
            journal.append(Record::Places {
                job: self.id,
                places,
            });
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
        if there || self.places.volumes.is_empty() {
            return false;
        }
        if !self.all_there() {
            return true;
        }
        let said = matches!(
            error.kind(),
            ErrorKind::Disconnected | ErrorKind::TimedOut | ErrorKind::NoHost
        );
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
    pub(super) fn all_there(&self) -> bool {
        let mut volumes = self.places.volumes.iter();
        volumes.all(|volume| volume.is_there(&self.env.control))
    }

    /// Whether `error` says that an item is gone, and not the drive it was on.
    pub(super) fn is_gone(&self, error: &rf_core::Error) -> bool {
        error.kind() == ErrorKind::NotFound && self.all_there()
    }

    /// The volumes of the job that are not there, if any are not.
    fn missing(&self) -> Option<Missing> {
        let volumes = self.places.volumes.iter();
        let gone: Vec<_> = volumes
            .filter(|volume| !volume.is_there(&self.env.control))
            .collect();
        (!gone.is_empty()).then(|| Missing {
            roots: gone.iter().filter_map(|volume| volume.root()).collect(),
            disks: gone
                .iter()
                .filter_map(|volume| volume.disk.get().cloned())
                .collect(),
        })
    }

    /// Waits for the volumes of the job when `failed` came of one that is not there, and says whether
    /// the step is to be done again. `blips` counts how often in a row the volumes were there after
    /// all, and the step came no further. Fails once the job is cancelled.
    pub(super) fn waits_for_place(
        &mut self,
        failed: &mut Failed,
        blips: &mut u32,
    ) -> rf_core::Result<bool> {
        if !self.judge(failed) {
            return Ok(false);
        }
        self.check()?;
        self.places.waits += 1;
        if self.all_there() {
            *blips += 1;
            return Ok(*blips <= BLIPS);
        }
        *blips = 0;
        self.wait_until_there().map(|()| true)
    }

    /// Waits until every volume of the job is there, and tells which are not meanwhile. Fails once the
    /// job is cancelled.
    fn wait_until_there(&self) -> rf_core::Result<()> {
        let mut told = None;
        let back = loop {
            let Some(missing) = self.missing() else {
                break Ok(());
            };
            if let Err(cancelled) = self.check() {
                break Err(cancelled);
            }
            if told.as_ref() != Some(&missing) {
                self.emit(ExecEvent::Away(Some(missing.clone())));
                told = Some(missing);
            }
            self.env.control.rest(self.env.patience.look);
            if let Err(cancelled) = self.check() {
                break Err(cancelled);
            }
        };
        if told.is_some() {
            self.emit(ExecEvent::Away(None));
        }
        back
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Fault, FaultyProvider};

    /// What an earlier run noted of a volume is less than what the system tells of it now.
    #[test]
    fn a_volume_that_was_noted_is_waited_for_once() {
        let dir = tempfile::tempdir().unwrap();
        let disk = FaultyProvider::local(Vec::new());
        let noted = Mount::new(dir.path(), "a share");
        let mut places = Places::default();
        for mount in [
            noted.clone(),
            noted.clone().of_passing_numbers(),
            noted.standing_for("the address of the share"),
        ] {
            places.add(Arc::clone(&disk) as _, mount);
        }
        assert_eq!(places.volumes.len(), 1);
        // Another volume there, and the same one elsewhere.
        places.add(Arc::clone(&disk) as _, Mount::new(dir.path(), "a stick"));
        let elsewhere = Mount::new(dir.path().join("x"), "a share");
        places.add(Arc::clone(&disk) as _, elsewhere);
        assert_eq!(places.volumes.len(), 3);
    }

    /// The question it has not answered stands, however often the job looks.
    #[test]
    fn a_volume_that_does_not_answer_is_asked_once() {
        let dir = tempfile::tempdir().unwrap();
        let under = VPath::local(dir.path()).unwrap();
        let drive = Fault::Drive {
            under: under.clone(),
            after: None,
        };
        let disk = FaultyProvider::local(vec![drive, Fault::DriveIsMute]);
        let mount = disk.mount(&under).unwrap();
        disk.unplug();
        let mut places = Places::default();
        places.add(Arc::clone(&disk) as _, mount);
        let volume = &places.volumes[0];
        // Cancelled, so that nobody waits for the answer here.
        let cancelled = Control::new();
        cancelled.cancel();
        for _ in 0..5 {
            assert!(!volume.is_there(&cancelled));
        }
        disk.plug_in();
        let begun = Instant::now();
        while !volume.is_there(&Control::new()) {
            assert!(begun.elapsed() < ANSWER);
        }
        // Once then, and once now that it answers.
        assert!((1..=2).contains(&disk.drive_asked()), "{disk:?}");
        disk.unplug();
        assert!(!volume.is_there(&cancelled));
    }
}
