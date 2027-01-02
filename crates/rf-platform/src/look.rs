//! A look at all drives at once ([`Look`]), for a list that no drive may hold up: a server that is switched
//! off does not answer for a minute, and a disk that sleeps has to start turning first.
//!
//! Each drive is asked on a thread of its own. However many looks there are, there is one thread for a
//! drive at most, as a drive that never answers keeps it: disks come and go for days, and each time
//! somebody looks. A look that begins while a drive is being asked gets the answer to a question of its
//! own, asked after that: the one under way may be about the disk that was in the drive before.
//!
//! A disk that is about to be ejected is left alone ([`Look::spare`]): an open handle would keep it.

use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use rf_core::VPath;

use crate::drives::ListedRoot;
use crate::volume::{self, DiskSpace, MountedRoot, Told};

/// A drive or mounted volume that can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundRoot {
    pub root: MountedRoot,
    /// Its size and free space, when the system tells.
    pub space: Option<DiskSpace>,
}

/// What a [`Look`] knows by now. Each list is in the order of [`mounted_roots`](crate::mounted_roots).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Those that `mounted_roots` would give.
    pub roots: Vec<FoundRoot>,
    /// Those that answered that they cannot be read. A disk that was just put in may be one for a moment,
    /// as its letter comes before its file system, and is worth another look soon. A reader without a card
    /// stays one: so not for ever.
    pub unreadable: Vec<ListedRoot>,
    /// Volumes that are among `roots` already, where they are mounted too.
    pub twice: Vec<ListedRoot>,
    /// Those that have not answered yet, and those that were spared ([`Look::spare`]). What was known of
    /// them before may still be so.
    pub silent: Vec<ListedRoot>,
}

/// What a drive answered.
#[derive(Clone, Debug)]
enum Answer {
    Volume(Told, Option<DiskSpace>),
    /// It is none: a folder of another volume.
    Other,
    Unreadable,
    /// It was not asked.
    Spared,
}

/// A look at all drives and mounted volumes, each asked at once.
pub struct Look {
    places: Vec<ListedRoot>,
    heard: Arc<Heard>,
}

/// What the drives answered to one look.
struct Heard {
    /// In the order of its places; `None` for one that is silent.
    answers: Mutex<Vec<Option<Answer>>>,
    more: Condvar,
    told: Box<dyn Fn() + Send + Sync>,
}

impl Look {
    /// Asks all drives, and calls `told` each time one has answered, from the thread of that drive: also
    /// before this returns, and no more once the look is dropped, but for a call that is under way. Who
    /// only waits gives a `told` that does nothing.
    ///
    /// It reads which folders there are to mount volumes in: not for the UI thread.
    pub fn begin(told: impl Fn() + Send + Sync + 'static) -> Look {
        Look::at(&ASKER, volume::places(), told)
    }

    /// Has no look ask the drives at `roots` for as long as what this returns is there. They are silent
    /// then, and nobody waits for them.
    pub fn spare(roots: &[VPath]) -> Spared {
        ASKER.spare(roots)
    }

    /// All that are looked at, in the order of [`mounted_roots`](crate::mounted_roots).
    pub fn listed(&self) -> &[ListedRoot] {
        &self.places
    }

    fn at(
        asker: &Arc<Asker>,
        places: Vec<ListedRoot>,
        told: impl Fn() + Send + Sync + 'static,
    ) -> Look {
        let heard = Arc::new(Heard {
            answers: Mutex::new(vec![None; places.len()]),
            more: Condvar::new(),
            told: Box::new(told),
        });
        for (at, place) in places.iter().enumerate() {
            let heard = Arc::downgrade(&heard);
            asker.ask(place, Waiting { heard, at });
        }
        Look { places, heard }
    }

    /// Waits until all have answered, `patience` at most, and says whether they have.
    pub fn wait(&self, patience: Duration) -> bool {
        let silent = |answers: &mut Vec<Option<Answer>>| answers.iter().any(Option::is_none);
        let answers = lock(&self.heard.answers);
        let more = &self.heard.more;
        let waited = more
            .wait_timeout_while(answers, patience, silent)
            .unwrap_or_else(PoisonError::into_inner);
        !waited.1.timed_out()
    }

    /// What is known by now.
    pub fn found(&self) -> Found {
        let answers = lock(&self.heard.answers).clone();
        let mut found = Found::default();
        let mut volumes = Vec::new();
        for (place, answer) in self.places.iter().zip(answers) {
            match answer {
                Some(Answer::Volume(told, space)) => volumes.push((told, space)),
                Some(Answer::Other) => {}
                Some(Answer::Unreadable) => found.unreadable.push(place.clone()),
                Some(Answer::Spared) | None => found.silent.push(place.clone()),
            }
        }
        let all: Vec<ListedRoot> = volumes.iter().map(|(told, _)| listed(&told.root)).collect();
        let volumes = volume::each_once(volumes, |(told, _)| told);
        let roots = volumes.map(|(told, space)| FoundRoot {
            root: told.root,
            space,
        });
        found.roots = roots.collect();
        found.twice = all;
        let once = |place: &ListedRoot| found.roots.iter().any(|one| one.root.path == place.path);
        found.twice.retain(|place| !once(place));
        found
    }
}

impl fmt::Debug for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Look").finish_non_exhaustive()
    }
}

fn listed(root: &MountedRoot) -> ListedRoot {
    ListedRoot {
        path: root.path.clone(),
        kind: root.kind.clone(),
    }
}

/// Asks the drive at `place`, and waits for it.
fn ask(place: &ListedRoot) -> Answer {
    match volume::ask(place) {
        Ok(Some(told)) => {
            let space = volume::disk_space(&told.root.path).ok();
            Answer::Volume(told, space)
        }
        Ok(None) => Answer::Other,
        Err(_) => Answer::Unreadable,
    }
}

/// What asks the drives of this system for every look of the program.
static ASKER: LazyLock<Arc<Asker>> = LazyLock::new(|| Asker::new(ask));

/// Asks drives, each on one thread at most.
struct Asker {
    ask: Box<dyn Fn(&ListedRoot) -> Answer + Send + Sync>,
    drives: Mutex<Drives>,
    /// A thread has done with its drive.
    done: Condvar,
}

#[derive(Default)]
struct Drives {
    /// Those that have a thread now, and who waits for the answer to its next question.
    busy: HashMap<VPath, Vec<Waiting>>,
    /// Those that are not to be asked, once for each [`Spared`].
    spared: Vec<VPath>,
}

/// Keeps every look from some drives ([`Look::spare`]).
pub struct Spared {
    asker: Arc<Asker>,
    roots: Vec<VPath>,
}

impl Spared {
    /// Waits until none of the drives is being asked any more, `patience` at most, and says whether none is.
    pub fn wait(&self, patience: Duration) -> bool {
        let asked = |drives: &mut Drives| {
            let mut roots = self.roots.iter();
            roots.any(|root| drives.busy.contains_key(root))
        };
        let drives = lock(&self.asker.drives);
        let waited = self
            .asker
            .done
            .wait_timeout_while(drives, patience, asked)
            .unwrap_or_else(PoisonError::into_inner);
        !waited.1.timed_out()
    }
}

impl Drop for Spared {
    fn drop(&mut self) {
        let spared = &mut lock(&self.asker.drives).spared;
        for root in &self.roots {
            if let Some(at) = spared.iter().position(|other| other == root) {
                spared.swap_remove(at);
            }
        }
    }
}

impl fmt::Debug for Spared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spared").finish_non_exhaustive()
    }
}

/// A look that waits for a drive, the one at `at` in its list.
struct Waiting {
    heard: Weak<Heard>,
    at: usize,
}

impl Waiting {
    fn tell(&self, answer: &Answer) {
        let Some(heard) = self.heard.upgrade() else {
            return;
        };
        if let Some(told) = lock(&heard.answers).get_mut(self.at) {
            *told = Some(answer.clone());
        }
        heard.more.notify_all();
        (heard.told)();
    }
}

impl Asker {
    fn new(ask: impl Fn(&ListedRoot) -> Answer + Send + Sync + 'static) -> Arc<Asker> {
        Arc::new(Asker {
            ask: Box::new(ask),
            drives: Mutex::default(),
            done: Condvar::new(),
        })
    }

    fn spare(self: &Arc<Self>, roots: &[VPath]) -> Spared {
        lock(&self.drives).spared.extend_from_slice(roots);
        Spared {
            asker: Arc::clone(self),
            roots: roots.to_vec(),
        }
    }

    /// Asks the drive at `place` for `waiting`. One that is being asked already is asked once more when it
    /// has answered.
    fn ask(self: &Arc<Self>, place: &ListedRoot, waiting: Waiting) {
        let mut drives = lock(&self.drives);
        if drives.spared.contains(&place.path) {
            drop(drives);
            waiting.tell(&Answer::Spared);
            return;
        }
        if let Some(others) = drives.busy.get_mut(&place.path) {
            others.push(waiting);
            return;
        }
        drives.busy.insert(place.path.clone(), vec![waiting]);
        drop(drives);
        let asker = Arc::clone(self);
        let drive = place.clone();
        let thread = thread::Builder::new()
            .name("rf-platform-drive".to_owned())
            .spawn(move || {
                while let Some(waiting) = asker.next_for(&drive.path) {
                    // A question that fails must not leave the drive busy for ever.
                    let answer = catch_unwind(AssertUnwindSafe(|| (asker.ask)(&drive)));
                    let answer = answer.unwrap_or(Answer::Unreadable);
                    for look in waiting {
                        look.tell(&answer);
                    }
                }
            });
        if thread.is_err() {
            // The system has no thread left. Who looks can look again.
            while let Some(waiting) = self.next_for(&place.path) {
                for look in waiting {
                    look.tell(&Answer::Unreadable);
                }
            }
        }
    }

    /// The looks that wait for an answer of `drive` and are still there. With none of them, or when the
    /// drive is to be spared from now on, it is asked no more, and the next look starts a thread for it again.
    fn next_for(&self, drive: &VPath) -> Option<Vec<Waiting>> {
        let mut drives = lock(&self.drives);
        let spared = drives.spared.contains(drive);
        let mut waiting = std::mem::take(drives.busy.get_mut(drive)?);
        waiting.retain(|look| look.heard.strong_count() > 0);
        if !spared && !waiting.is_empty() {
            return Some(waiting);
        }
        drives.busy.remove(drive);
        drop(drives);
        self.done.notify_all();
        for look in waiting {
            look.tell(&Answer::Spared);
        }
        None
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Receiver, Sender};

    use super::*;
    use crate::volume::RootKind;

    /// Longer than anything here takes that is not to hang.
    const LONG: Duration = Duration::from_secs(60);

    fn place(name: &str) -> ListedRoot {
        let root = if cfg!(windows) { r"Q:\" } else { "/" };
        ListedRoot {
            path: VPath::local(std::path::Path::new(root).join(name)).expect("a path"),
            kind: RootKind::Volume(name.into()),
        }
    }

    fn named(place: &ListedRoot) -> String {
        match &place.kind {
            RootKind::Volume(name) => name.to_string_lossy().into_owned(),
            kind => panic!("{kind:?}"),
        }
    }

    /// The volume at `place`, on `device`, with `total` bytes.
    fn volume(place: &ListedRoot, device: Option<u64>, total: u64) -> Answer {
        let root = MountedRoot {
            path: place.path.clone(),
            kind: place.kind.clone(),
            ejects: None,
        };
        let space = DiskSpace {
            total,
            free: 0,
            available: 0,
        };
        Answer::Volume(Told { root, device }, Some(space))
    }

    /// The names of what was found, of what cannot be read and of what is silent.
    fn names(look: &Look) -> [Vec<String>; 3] {
        let found = look.found();
        let kinds = |places: &[ListedRoot]| places.iter().map(named).collect();
        let roots = found.roots.iter().map(|found| listed(&found.root));
        let roots: Vec<ListedRoot> = roots.collect();
        [
            kinds(&roots),
            kinds(&found.unreadable),
            kinds(&found.silent),
        ]
    }

    /// An asker for whom `server` only answers when it is let go: what tells that it is being asked, and
    /// what lets one question go. The n-th question has an answer of n bytes.
    fn one_hangs() -> (Arc<Asker>, Receiver<()>, Sender<()>) {
        let (asked, is_asked) = mpsc::channel();
        let (let_go, go) = mpsc::channel();
        let hangs = Mutex::new((asked, go, 0));
        let asker = Asker::new(move |place| {
            if named(place) != "server" {
                return volume(place, None, 1);
            }
            let mut hangs = lock(&hangs);
            hangs.2 += 1;
            let _ = hangs.0.send(());
            let _ = hangs.1.recv();
            volume(place, None, hangs.2)
        });
        (asker, is_asked, let_go)
    }

    #[test]
    fn a_drive_that_hangs_keeps_no_other() {
        let (asker, is_asked, let_go) = one_hangs();
        let (told, hears) = mpsc::channel();
        let places = ["disk", "server", "stick"].map(place).into();
        let look = Look::at(&asker, places, move || {
            let _ = told.send(());
        });
        is_asked.recv_timeout(LONG).expect("the server is asked");
        for _ in 0..2 {
            hears.recv_timeout(LONG).expect("another answers");
        }
        assert!(!look.wait(Duration::ZERO));
        let none = Vec::<String>::new();
        let server = vec!["server".to_owned()];
        assert_eq!(names(&look), [names_of("disk stick"), none.clone(), server]);

        let_go.send(()).expect("the server waits");
        assert!(look.wait(LONG));
        hears.recv_timeout(LONG).expect("the server answers");
        // Where the list has it, whenever it came.
        let all = names_of("disk server stick");
        assert_eq!(names(&look), [all, none.clone(), none]);
        assert_eq!(look.found().roots[0].space.expect("its space").total, 1);
        // Nobody is told once nobody looks.
        drop(look);
        let end = hears.recv_timeout(LONG);
        assert_eq!(end, Err(mpsc::RecvTimeoutError::Disconnected));
    }

    fn names_of(names: &str) -> Vec<String> {
        names.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_drive_that_hangs_has_one_thread_and_no_old_answer() {
        let (asker, is_asked, let_go) = one_hangs();
        let look = || Look::at(&asker, vec![place("server")], || {});
        let first = look();
        is_asked.recv_timeout(LONG).expect("the server is asked");
        // Disks come and go, and nobody waits for what was looked for before the last.
        for _ in 0..10 {
            drop(look());
        }
        let last = look();
        let_go.send(()).expect("the server waits");
        assert!(first.wait(LONG));
        assert_eq!(first.found().roots[0].space.expect("its space").total, 1);
        // The last began after the question whose answer that was: it has one of its own.
        is_asked.recv_timeout(LONG).expect("it is asked anew");
        assert!(!last.wait(Duration::ZERO));
        let_go.send(()).expect("the server waits");
        assert!(last.wait(LONG));
        assert_eq!(last.found().roots[0].space.expect("its space").total, 2);
        // Nobody waited for more, so that the next question is the third.
        let_go
            .send(())
            .expect("the server hears this when it is asked");
        let next = look();
        assert!(next.wait(LONG));
        assert_eq!(next.found().roots[0].space.expect("its space").total, 3);
    }

    /// A disk that is to go is asked nothing: an open handle would keep it.
    #[test]
    fn a_spared_drive_is_asked_nothing_and_stays_silent() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let asks = Arc::clone(&asked);
        let asker = Asker::new(move |place| {
            lock(&asks).push(named(place));
            volume(place, None, 1)
        });
        let places: Vec<ListedRoot> = ["disk", "stick"].map(place).into();
        let look = || Look::at(&asker, places.clone(), || {});
        let spared = asker.spare(&[place("stick").path]);
        assert!(spared.wait(Duration::ZERO), "nobody asks it");
        let none = Vec::<String>::new();
        let during = look();
        assert!(during.wait(LONG), "there is nothing to wait for");
        let silent = names_of("stick");
        assert_eq!(names(&during), [names_of("disk"), none.clone(), silent]);
        assert_eq!(*lock(&asked), names_of("disk"));
        assert_eq!(during.listed(), places);

        // It stays so for as long as one of those that spare it is there.
        let again = asker.spare(&[place("stick").path]);
        drop(spared);
        assert!(look().wait(LONG));
        assert!(!lock(&asked).contains(&"stick".to_owned()));
        drop(again);
        let after = look();
        assert!(after.wait(LONG));
        assert_eq!(names(&after), [names_of("disk stick"), none.clone(), none]);
    }

    #[test]
    fn who_spares_a_drive_waits_for_the_question_under_way_and_for_no_other() {
        let (asker, is_asked, let_go) = one_hangs();
        let look = || Look::at(&asker, vec![place("server")], || {});
        let first = look();
        is_asked.recv_timeout(LONG).expect("the server is asked");
        let waits = look();
        let spared = asker.spare(&[place("server").path]);
        assert!(!spared.wait(Duration::ZERO), "it is being asked");
        let_go.send(()).expect("the server waits");
        assert!(spared.wait(LONG));
        assert!(first.wait(LONG) && waits.wait(LONG));
        assert_eq!(first.found().roots.len(), 1);
        // The one that waited for its own question is told that there is none.
        let none = Vec::<String>::new();
        assert_eq!(names(&waits), [none.clone(), none, names_of("server")]);
        assert!(is_asked.try_recv().is_err(), "it was asked once");
    }

    #[test]
    fn what_cannot_be_read_is_told_from_what_is_no_volume() {
        let asker = Asker::new(|place| match named(place).as_str() {
            "reader" => Answer::Unreadable,
            "folder" => Answer::Other,
            "again" | "disk" => volume(place, Some(1), 1),
            _ => volume(place, Some(2), 1),
        });
        let places = ["disk", "folder", "reader", "again", "stick"];
        let look = Look::at(&asker, places.map(place).into(), || {});
        assert!(look.wait(LONG));
        // A volume that is reached in two ways is listed once.
        let found = [names_of("disk stick"), names_of("reader"), Vec::new()];
        assert_eq!(names(&look), found);
        assert_eq!(
            look.found().twice,
            [place("again")],
            "it is there all the same"
        );
    }

    #[test]
    fn a_question_that_fails_is_an_answer() {
        let fails = Mutex::new(true);
        let asker = Asker::new(move |place| {
            if std::mem::take(&mut *lock(&fails)) {
                // As a panic, without its message in the log of the tests.
                std::panic::resume_unwind(Box::new(()));
            }
            volume(place, None, 1)
        });
        let look = || {
            let look = Look::at(&asker, vec![place("disk")], || {});
            assert!(look.wait(LONG));
            names(&look)
        };
        let none = Vec::<String>::new();
        assert_eq!(look(), [none.clone(), names_of("disk"), none.clone()]);
        assert_eq!(look(), [names_of("disk"), none.clone(), none]);
    }

    #[test]
    fn the_disk_of_the_system_is_found() {
        let look = Look::begin(|| {});
        assert!(look.wait(LONG));
        let found = look.found();
        let root = VPath::local(if cfg!(windows) { r"C:\" } else { "/" }).expect("a path");
        let system = found.roots.iter().find(|found| found.root.path == root);
        let system = system.expect("the disk of the system");
        assert!(system.space.expect("its space").total > 0);
    }
}
