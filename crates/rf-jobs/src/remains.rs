//! What a job that is not to run again left on the disks, and clearing that away.
//!
//! Something of it may still be there under a name of the app's: a large file it was in the middle of, a
//! temporary file that could not be removed, or an item that stepped aside for another one. The engine
//! clears that away on a thread of its own, and the journal keeps the job until it is done
//! ([`Record::LetGo`](crate::journal::Record::LetGo)).
//!
//! What is on a server that nobody is connected to is not asked about: a start of the app makes no
//! connection, and neither does the end of a job. The engine holds on to it until somebody has opened that
//! server ([`JobEngine::sweep`](crate::JobEngine::sweep)).

use rf_core::{Scheme, VPath};
use rf_vfs::Vfs;

use crate::exec::{let_go, remove_left};
use crate::id::JobId;
use crate::journal::{IncompleteJob, remove_orphans};
use crate::naming::temp_job;
use crate::report::{FailureReason, JobReport};
use crate::spec::{JobSpec, Partial, Ring, Unswept};

/// What a job that is not to run again may have left on the disks.
#[derive(Clone, Debug, Default)]
pub(crate) struct Remains {
    /// Large files it was in the middle of.
    pub partials: Vec<Partial>,
    /// The rings whose first items may be aside.
    pub rings: Vec<Ring>,
    /// The folders in which there may be something under a temporary name of it, or of a run before it.
    pub unswept: Vec<Unswept>,
    /// Whether that may be a folder of its own ([`has_rooms`]).
    pub rooms: bool,
}

impl Remains {
    /// What the runs before it left to a job of `spec` that did not get to see to it.
    pub(crate) fn of_runs_before(spec: &JobSpec) -> Remains {
        Remains {
            partials: spec.left(),
            rings: spec.rings_left(),
            unswept: spec.unswept_left(),
            rooms: has_rooms(spec),
        }
    }

    /// What `job`, which the journal had, left: in `folders`, and in those its runs before it left.
    pub(crate) fn of_recovered(job: &IncompleteJob, folders: &[VPath]) -> Remains {
        let mut left = Remains {
            partials: job.partials.clone(),
            rings: job.all_rings(),
            ..Remains::of_runs_before(&job.spec)
        };
        left.add(job.id, folders.to_vec());
        left
    }

    /// Something under a temporary name of `job` may be in `folders` too.
    pub(crate) fn add(&mut self, job: JobId, folders: Vec<VPath>) {
        if let Some(known) = self.unswept.iter_mut().find(|known| known.job == job) {
            let new = folders
                .into_iter()
                .filter(|dir| !known.folders.contains(dir));
            known.folders.extend(new.collect::<Vec<_>>());
        } else if !folders.is_empty() {
            self.unswept.push(Unswept { job, folders });
        }
    }

    /// What the job of `report` could not remove. A file that it went on with has the number of an earlier
    /// run in its name, and is looked for by that.
    pub(crate) fn add_left_behind(&mut self, report: &JobReport) {
        for warning in &report.warnings {
            if warning.reason != Some(FailureReason::TempLeftBehind) {
                continue;
            }
            let Some(path) = &warning.target else {
                continue;
            };
            let job = path.file_name().and_then(temp_job).unwrap_or(report.id);
            self.add(job, path.parent().into_iter().collect());
        }
    }

    pub(crate) fn is_nothing(&self) -> bool {
        self.partials.is_empty() && self.rings.is_empty() && self.unswept.is_empty()
    }

    /// Whether the journal keeps the job until this is cleared away. A large file on a disk goes at once,
    /// or never; one on a server may have to wait.
    pub(crate) fn are_noted(&self) -> bool {
        let mut partials = self.partials.iter();
        !self.rings.is_empty()
            || !self.unswept.is_empty()
            || partials.any(|partial| partial.temp.scheme() == Scheme::Remote)
    }

    /// Whether any of it is in `root` or below.
    pub(crate) fn are_below(&self, root: &VPath) -> bool {
        let partials = self.partials.iter().map(|partial| &partial.temp);
        let rings = self.rings.iter().map(|ring| &ring.at);
        let folders = self.unswept.iter().flat_map(|left| &left.folders);
        let mut all = partials.chain(rings).chain(folders);
        all.any(|path| path.starts_with(root))
    }

    /// Clears it away, and gives what stays: what is on a server nobody is connected to, on a drive that
    /// is not there, or held by something.
    pub(crate) fn cleared(self, vfs: &Vfs) -> Remains {
        let partials = remove_left(vfs, self.partials);
        let mut unswept = Vec::new();
        for Unswept { job, folders } in self.unswept {
            let (_, folders) = remove_orphans(vfs, job, &folders, &[], self.rooms);
            if !folders.is_empty() {
                unswept.push(Unswept { job, folders });
            }
        }
        Remains {
            partials,
            rings: let_go(vfs, self.rings),
            unswept,
            rooms: self.rooms,
        }
    }
}

/// Whether the job of `spec` works in folders of its own.
pub(crate) fn has_rooms(spec: &JobSpec) -> bool {
    matches!(spec, JobSpec::Convert(_))
}

/// What the engine still has to clear away of one job that is over.
#[derive(Debug)]
pub(crate) struct Held {
    pub job: JobId,
    pub left: Remains,
    /// Whether the journal waits to hear that it is done ([`Remains::are_noted`]).
    pub is_noted: bool,
    /// Whether a thread is at it.
    pub is_at_it: bool,
    /// Whether that thread is to go over it once more: somebody opened a server it may have passed by.
    pub again: bool,
}

impl Held {
    pub(crate) fn new(job: JobId, left: Remains) -> Held {
        Held {
            job,
            is_noted: left.are_noted(),
            left,
            is_at_it: false,
            again: false,
        }
    }
}
