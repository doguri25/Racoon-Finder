//! The threads that count for the window of 디스크 사용량, and what they read.
//!
//! Only the newest errand is wanted ([`Newest`]), so that one thread is enough while the disks answer. One
//! that does not, as of a server that is gone, keeps its thread for as long as it likes: nothing can call
//! that back. So an errand for another folder does not wait behind it, and gets a thread of its own. The one
//! that was left behind ends once its disk answers.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rf_core::VPath;
use rf_vfs::{CancelToken, Vfs};

use super::super::newest::{Job, Newest, Outcome};
use crate::counting::desk::Desk;
use crate::state::is_on;
use crate::usage::{Answer, Errand};

/// How often what was found so far is told while it is counted.
const TELLS_EVERY: Duration = Duration::from_millis(500);

/// How many threads there are at most, all but one of them in folders that do not answer. With more of those
/// the next errand waits after all.
const MOST: usize = 8;

/// The number of a window, and that of an errand of it.
pub(super) type Ticket = (u64, u64);

/// Takes what is told of an errand; `None` when it broke off.
type Tell = Arc<dyn Fn(Ticket, Option<Answer>) + Send + Sync>;

/// An errand for the window `serial`.
pub(super) struct Work {
    pub(super) serial: u64,
    pub(super) errand: Errand,
}

impl Job for Work {
    type Ticket = Ticket;

    fn slot(&self) -> u64 {
        0
    }

    fn ticket(&self) -> Ticket {
        (self.serial, self.errand.number)
    }
}

/// The folders that are being read now: a disk that is to go waits until none of them is on it.
#[derive(Clone, Default)]
pub(in super::super) struct Reads(Arc<Mutex<BTreeMap<Ticket, Vec<VPath>>>>);

impl Reads {
    /// Whether something at `roots` is being read.
    pub(in super::super) fn is_on(&self, roots: &[VPath]) -> bool {
        let all = self.all();
        all.values().flatten().any(|folder| is_on(folder, roots))
    }

    /// The errand `ticket` reads in a folder from now on, which has these `names`, until what this gives goes.
    pub(super) fn begin(&self, ticket: Ticket, names: Vec<VPath>) -> Reading<'_> {
        self.all().insert(ticket, names);
        Reading {
            reads: self,
            ticket,
        }
    }

    fn all(&self) -> MutexGuard<'_, BTreeMap<Ticket, Vec<VPath>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An errand that reads. It does not any more once this goes, however it ends.
pub(super) struct Reading<'a> {
    reads: &'a Reads,
    ticket: Ticket,
}

impl Reading<'_> {
    /// The folder has the name `real` too.
    pub(super) fn also(&self, real: VPath) {
        self.reads.all().entry(self.ticket).or_default().push(real);
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.reads.all().remove(&self.ticket);
    }
}

/// A thread, and the folder of the last errand it was given.
struct Worker {
    jobs: Newest<Work, (Ticket, Answer)>,
    folder: VPath,
}

/// The threads of a window. Those that have nothing to do end when the next errand comes, but for the one that
/// takes it.
pub(super) struct Workers {
    vfs: Vfs,
    desk: Desk,
    pub(super) reads: Reads,
    so_far: Tell,
    done: Tell,
    all: RefCell<Vec<Worker>>,
}

impl Workers {
    /// They read what `vfs` lists, with `desk`, and tell `so_far` how far an errand is and `done` what came
    /// of it. Both are called by the threads, and `done` by who submits when there is no thread to be had.
    pub(super) fn new(
        vfs: Vfs,
        desk: Desk,
        so_far: impl Fn(Ticket, Option<Answer>) + Send + Sync + 'static,
        done: impl Fn(Ticket, Option<Answer>) + Send + Sync + 'static,
    ) -> Workers {
        Workers {
            vfs,
            desk,
            reads: Reads::default(),
            so_far: Arc::new(so_far),
            done: Arc::new(done),
            all: RefCell::default(),
        }
    }

    /// Does `work`, and nothing else any more.
    pub(super) fn submit(&self, work: Work) {
        self.stop();
        let folder = work.errand.folder().clone();
        let mut all = self.all.borrow_mut();
        // A second one in the same folder would only wait for the same answer.
        let is_there = |one: &Worker| one.jobs.is_busy() && one.folder == folder;
        let at = all.iter().position(is_there);
        let at = at.or_else(|| all.iter().position(|one| !one.jobs.is_busy()));
        let at = at.or_else(|| (all.len() >= MOST).then(|| all.len() - 1));
        let mut worker = match at {
            Some(at) => all.remove(at),
            None => self.worker(folder.clone()),
        };
        worker.folder = folder;
        // Without a thread it comes back as failed.
        let _ = worker.jobs.submit(work);
        all.retain(|one| one.jobs.is_busy());
        all.push(worker);
    }

    /// Nothing that was submitted is wanted any more.
    pub(super) fn stop(&self) {
        for worker in self.all.borrow().iter() {
            worker.jobs.stop();
        }
    }

    /// One more, for `folder` at first. Its thread starts with the errand.
    fn worker(&self, folder: VPath) -> Worker {
        let (vfs, desk, reads) = (self.vfs.clone(), self.desk.clone(), self.reads.clone());
        let (so_far, done) = (Arc::clone(&self.so_far), Arc::clone(&self.done));
        let work = move |work: Work, cancel: &CancelToken| {
            let ticket = work.ticket();
            let reading = reads.begin(ticket, work.errand.names());
            let mut tell = |_, answer| {
                if let Answer::At(real) = &answer {
                    reading.also(real.clone());
                }
                so_far(ticket, Some(answer));
            };
            let done = work.errand.run(&vfs, &desk, cancel, TELLS_EVERY, &mut tell);
            done.map(|(_, answer)| (ticket, answer))
        };
        let deliver = move |outcome: Outcome<Ticket, (Ticket, Answer)>| match outcome {
            Outcome::Done((ticket, answer)) => done(ticket, Some(answer)),
            Outcome::Failed(ticket) => done(ticket, None),
        };
        Worker {
            jobs: Newest::new("rf-ui-usage", Duration::ZERO, work, deliver),
            folder,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver};

    use super::*;
    use crate::counting::tests::{Memory, at, desk_of, vfs_of};
    use crate::usage::{Subject, Usage, UsageEffect};

    /// How long a test waits for what should come.
    const WAIT: Duration = Duration::from_secs(20);

    /// The threads over `memory`, and what comes of their errands.
    fn workers(memory: Memory) -> (Workers, Receiver<(Ticket, Option<Answer>)>) {
        let (vfs, _) = vfs_of(memory);
        let desk = desk_of(&vfs);
        let (tell, told) = mpsc::channel();
        let done = move |ticket, answer| {
            let _ = tell.send((ticket, answer));
        };
        (Workers::new(vfs, desk, |_, _| {}, done), told)
    }

    /// Counts the folder `way`, for the window `serial`: its first errand.
    fn count(workers: &Workers, serial: u64, way: &str) {
        let (_, effects) = Usage::new(Subject {
            folder: at(way),
            drive: false,
        });
        for effect in effects {
            match effect {
                UsageEffect::Work(errand) => workers.submit(Work { serial, errand }),
                other => panic!("{other:?}"),
            }
        }
    }

    /// The window whose count came to its end next, and the bytes that were found.
    #[track_caller]
    fn next(told: &Receiver<(Ticket, Option<Answer>)>) -> (u64, u64) {
        match told.recv_timeout(WAIT) {
            Ok(((serial, _), Some(Answer::Done { levels, .. }))) => {
                (serial, levels[0].node.sum.bytes)
            }
            other => panic!("{other:?}"),
        }
    }

    /// A share whose server is gone: the window is closed, and opened for a disk that is well.
    #[test]
    fn a_folder_that_does_not_answer_holds_up_no_other() {
        let memory = Memory::of(&[("dead/a", 1), ("well/b", 20), ("good/c", 300)]);
        let dead = memory.gate("dead");
        let (workers, told) = workers(memory);
        count(&workers, 1, "dead");
        dead.wait_for();
        workers.stop();
        count(&workers, 2, "well");
        assert_eq!(next(&told), (2, 20));
        // The thread that is free takes the next one.
        count(&workers, 3, "good");
        assert_eq!(next(&told), (3, 300));
        assert_eq!(workers.all.borrow().len(), 2);
        // It is not forgotten what keeps its disk from going.
        assert!(workers.reads.is_on(&[at("dead")]));
        assert!(!workers.reads.is_on(&[at("well"), at("good")]));
        dead.open();
    }

    /// However often it is asked for the same folder, no more than one thread waits there, and what was asked
    /// last is done once it answers.
    #[test]
    fn a_folder_that_does_not_answer_costs_one_thread() {
        let memory = Memory::of(&[("dead/a", 1), ("well/b", 20)]);
        let dead = memory.gate("dead");
        let (workers, told) = workers(memory);
        count(&workers, 1, "dead");
        dead.wait_for();
        for round in 1..=3 {
            count(&workers, 10 * round, "well");
            assert_eq!(next(&told), (10 * round, 20));
            count(&workers, 10 * round + 1, "dead");
            count(&workers, 10 * round + 2, "dead");
            assert_eq!(workers.all.borrow().len(), 1);
            assert_eq!(dead.came(), 1);
        }
        dead.open();
        assert_eq!(next(&told), (32, 1));
        assert!(!workers.reads.is_on(&[at("dead")]));
    }

    /// There is an end to it: then the next errand waits for the one that was left last.
    #[test]
    fn there_are_not_more_threads_than_the_most() {
        let ways: Vec<String> = (0..MOST).map(|number| format!("dead{number}")).collect();
        let files: Vec<String> = ways.iter().map(|way| format!("{way}/a")).collect();
        let mut files: Vec<(&str, u64)> = files.iter().map(|file| (file.as_str(), 1)).collect();
        files.push(("well/b", 20));
        let memory = Memory::of(&files);
        let gates: Vec<_> = ways.iter().map(|way| memory.gate(way)).collect();
        let (workers, told) = workers(memory);
        for (serial, (way, gate)) in (1..).zip(ways.iter().zip(&gates)) {
            count(&workers, serial, way);
            gate.wait_for();
        }
        count(&workers, 99, "well");
        assert_eq!(workers.all.borrow().len(), MOST);
        gates[MOST - 1].open();
        assert_eq!(next(&told), (99, 20));
        for gate in &gates {
            gate.open();
        }
    }

    /// An eject waits for it whatever name the disk is asked for by.
    #[test]
    fn what_a_link_leads_to_is_read_too() {
        let mut memory = Memory::of(&[("home/usb/a", 1), ("home/other/b", 20)]);
        memory.leads = Some((at("home/usb"), at("stick/photos")));
        let held = memory.gate("home/usb");
        let (workers, told) = workers(memory);
        count(&workers, 1, "home/usb");
        held.wait_for();
        for root in ["stick", "home"] {
            assert!(workers.reads.is_on(&[at(root)]), "{root}");
        }
        assert!(!workers.reads.is_on(&[at("card")]));
        held.open();
        assert_eq!(next(&told), (1, 1));
        assert!(!workers.reads.is_on(&[at("stick"), at("home")]));
    }
}
