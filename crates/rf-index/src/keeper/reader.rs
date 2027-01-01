//! The threads that read the disks, one for each disk ([`Lane`]). They are calm ones: nobody waits for what
//! they do. They know nothing of the stores, and give what they have read to the keeper.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use rf_platform::{DiskId, Tell, TreeMark, calm_this_thread};
use rf_vfs::CancelToken;

use super::site::Why;
use super::work::Word;
use crate::ground::{Ground, Sentry};
use crate::places::Place;
use crate::store::Item;

/// How many jobs a reader has before it at once: so many that it never waits for the keeper, and so few
/// that a change comes soon after them.
const AT_ONCE: usize = 8;

/// How long a disk may take for one answer before it is said to be silent.
const SILENCE: Duration = Duration::from_secs(30);

pub(super) enum Task {
    Watch {
        place: Box<Place>,
        since: Option<TreeMark>,
        tell: Tell,
    },
    List,
    Look,
}

pub(super) struct Job {
    pub(super) path: PathBuf,
    pub(super) task: Task,
}

pub(super) enum Answer {
    Watch(io::Result<Box<dyn Send>>),
    List(io::Result<Vec<Item>>),
    Look(io::Result<Option<Item>>),
}

/// What a reader was told to do, as the keeper keeps it in mind.
pub(super) struct Asked {
    pub(super) site: usize,
    /// Which store of the place it was for.
    pub(super) epoch: u64,
    pub(super) why: Why,
    pub(super) path: PathBuf,
}

/// What the readers have to read with.
#[derive(Clone)]
pub(super) struct Eyes {
    pub(super) ground: Arc<dyn Ground>,
    pub(super) sentry: Arc<dyn Sentry>,
    pub(super) cancel: CancelToken,
    pub(super) words: Sender<Word>,
}

/// A disk with its reader. The answers come in the order in which it was asked.
pub(super) struct Lane {
    pub(super) disk: Option<DiskId>,
    jobs: Sender<Job>,
    asked: VecDeque<Asked>,
    /// Since when the first of them is being read.
    since: Duration,
    is_silent: bool,
}

impl Lane {
    /// The reader goes on until the keeper is gone, or longer if the disk does not let it.
    pub(super) fn start(number: usize, disk: Option<DiskId>, eyes: Eyes) -> Lane {
        let (jobs, told) = mpsc::channel();
        let started = thread::Builder::new()
            .name("index-reader".to_owned())
            .spawn(move || read(number, &told, &eyes));
        Lane {
            disk,
            jobs,
            asked: VecDeque::new(),
            since: Duration::ZERO,
            // Nobody will ever answer.
            is_silent: started.is_err(),
        }
    }

    pub(super) fn has_room(&self) -> bool {
        self.asked.len() < AT_ONCE
    }

    pub(super) fn ask(&mut self, asked: Asked, job: Job, now: Duration) {
        if self.asked.is_empty() {
            self.since = now;
        }
        self.asked.push_back(asked);
        // Without a reader it is never answered, and the place is silent.
        let _ = self.jobs.send(job);
    }

    /// What was asked that an answer has come to now.
    pub(super) fn answered(&mut self, now: Duration) -> Option<Asked> {
        self.since = now;
        self.is_silent = false;
        self.asked.pop_front()
    }

    /// When it will be silent, if it does not answer until then. `None` if nothing is asked, or it is
    /// already.
    pub(super) fn silent_at(&self) -> Option<Duration> {
        (!self.asked.is_empty() && !self.is_silent).then(|| self.since + SILENCE)
    }

    pub(super) fn is_silent(&self) -> bool {
        self.is_silent
    }

    pub(super) fn set_silent(&mut self) {
        self.is_silent = true;
    }

    pub(super) fn asked(&self) -> impl Iterator<Item = &Asked> {
        self.asked.iter()
    }

    pub(super) fn asked_mut(&mut self) -> impl Iterator<Item = &mut Asked> {
        self.asked.iter_mut()
    }
}

/// Reads what it is told to, until nobody wants to know any more.
fn read(lane: usize, told: &Receiver<Job>, eyes: &Eyes) {
    let _calm = calm_this_thread();
    for Job { path, task } in told {
        if eyes.cancel.is_cancelled() {
            break;
        }
        let answer = eyes.answer(&path, task);
        // A watch that comes too late ends here.
        if eyes.words.send(Word::Answer { lane, answer }).is_err() {
            break;
        }
    }
}

impl Eyes {
    fn answer(&self, path: &Path, task: Task) -> Answer {
        match task {
            Task::Watch { place, since, tell } => Answer::Watch(
                self.may_read(path)
                    .and_then(|()| self.sentry.watch(&place, since, tell)),
            ),
            Task::List => Answer::List(
                self.may_read(path)
                    .and_then(|()| self.ground.list(path, &self.cancel)),
            ),
            Task::Look => {
                // To look at something in a folder is to read that.
                let folder = path.parent().unwrap_or(path);
                let may = self.may_read(folder);
                Answer::Look(may.and_then(|()| self.ground.look(path)))
            }
        }
    }

    fn may_read(&self, folder: &Path) -> io::Result<()> {
        if self.ground.may_read(folder) {
            Ok(())
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
}
