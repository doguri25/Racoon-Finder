//! What fills the stores and keeps them as the disks are ([`Keeper`]).
//!
//! Each place is watched first and then walked, so that no change is lost in between. One thread for each
//! disk reads the folders, out of the way of everybody, and gives what it read to the one thread
//! `index-keeper`, which writes it to the stores and the snapshots: who searches waits for a lock that the
//! latter holds, and must never wait for a calm thread. A disk that does not answer holds up its reader
//! alone, and nobody waits for that.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use std::{fmt, fs, io, thread};

use rf_vfs::CancelToken;

use crate::ground::{Clock, Ground, Sentry};
use crate::index::Index;
use crate::places::Places;
use crate::snapshot;

mod follow;
mod reader;
mod site;
mod walk;
mod work;

use work::{Word, Work};

/// What a place is busy with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Doing {
    /// Its folders are read for the first time: what is not read yet is not found.
    FirstWalk,
    /// It is looked for what has changed while nobody watched.
    CatchingUp,
    /// There is something to be read, and that waits ([`Keeper::rest`]).
    Resting,
    /// Its disk has not answered for half a minute, or has not said yet what it is.
    Silent,
    /// All is known, and changes are taken in as they come.
    Following,
}

/// A place as the user sees it: those that are shown by one name are one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceState {
    pub shown: String,
    pub items: usize,
    pub doing: Doing,
    /// When all folders were looked at last.
    pub checked: Option<SystemTime>,
    /// How many folders could not be read.
    pub closed: usize,
}

/// What a [`Keeper`] begins with.
pub struct Setup {
    /// Whether the folders of the system and of the programs are searched too.
    pub system_too: bool,
    /// The folders that the user was in last.
    pub recent: Vec<PathBuf>,
    /// The folders that the user does not want to be searched.
    pub left_out: Vec<PathBuf>,
    /// Tells what is searched ([`crate::places_of_this_pc`]). It may take as long as it likes.
    pub places: fn(bool, &[PathBuf]) -> Places,
    pub ground: Arc<dyn Ground>,
    pub sentry: Arc<dyn Sentry>,
    pub clock: Arc<dyn Clock>,
    /// The folder of the snapshots, which is the keeper's alone. `None`: nothing is written.
    pub shelf: Option<PathBuf>,
    /// How long no folder is walked at first: the computer has enough to do when its user signs in.
    pub wait: Duration,
    /// It was turned on by the user just now: the first walk is made though power is to be saved.
    pub by_hand: bool,
    /// Called on the thread of the keeper when [`Keeper::state`] is another. It is to be quick.
    pub changed: Box<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for Setup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The folders are nobody's business.
        f.debug_struct("Setup")
            .field("system_too", &self.system_too)
            .field("wait", &self.wait)
            .field("by_hand", &self.by_hand)
            .finish_non_exhaustive()
    }
}

/// Why no folders are to be walked now. Changes are taken in all the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    /// Files are being copied, or something else that the disk is needed for.
    pub jobs: bool,
    /// Power is to be saved. That does not count for what the user has asked for by hand, nor for a place
    /// that was not looked at as a whole for three days.
    pub power: bool,
}

/// How a [`Keeper`] ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// With snapshots of what it knows.
    Save,
    /// At once. The snapshots stay as they are.
    Leave,
    /// At once, and the snapshots are deleted.
    Forget,
}

/// Keeps the names of the files of this computer in an [`Index`]. There is to be one for a shelf.
///
/// Dropping it is [`Keeper::end`] with [`Ending::Leave`], without a wait.
pub struct Keeper {
    shared: Arc<Shared>,
    words: Sender<Word>,
}

/// What the handle and the thread have together.
struct Shared {
    index: Arc<Index>,
    shelf: Option<PathBuf>,
    state: Mutex<(Vec<PlaceState>, Vec<String>)>,
    ending: Mutex<Option<End>>,
    over: Mutex<Over>,
    is_over: Condvar,
    /// Ends what the readers do.
    cancel: CancelToken,
}

/// How far the thread is with its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Over {
    Not,
    /// It writes no file any more.
    Through,
    /// And the snapshots are deleted.
    Forgotten,
}

/// What [`Keeper::end`] was told.
#[derive(Clone, Copy, Debug)]
struct End {
    how: Ending,
    within: Duration,
}

/// What is locked; a thread that panicked does not make it unusable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn ending(&self) -> Option<End> {
        *lock(&self.ending)
    }

    fn set_over(&self, over: Over) {
        *lock(&self.over) = over;
        self.is_over.notify_all();
    }

    /// Waits until nothing is written any more.
    fn wait(&self, within: Duration) -> Over {
        let over = lock(&self.over);
        let (over, _) = self
            .is_over
            .wait_timeout_while(over, within, |over| *over == Over::Not)
            .unwrap_or_else(PoisonError::into_inner);
        *over
    }
}

/// Deletes the snapshots, and the folder if nobody else has put something there.
fn forget(shelf: &Path) -> io::Result<()> {
    snapshot::tidy(shelf, &[])?;
    match fs::remove_dir(shelf) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// [`forget`] on a thread of its own, for a disk may hang. Whether it was done in that time.
fn forget_within(shelf: PathBuf, within: Duration) -> bool {
    let (done, is_done) = mpsc::channel();
    let deleting = thread::Builder::new()
        .name("index-forget".to_owned())
        .spawn(move || {
            let _ = done.send(forget(&shelf).is_ok());
        });
    deleting.is_ok() && is_done.recv_timeout(within).unwrap_or(false)
}

impl Keeper {
    /// Begins to fill an [`Index`]. This and all else but [`Keeper::end`] comes back at once.
    pub fn start(setup: Setup) -> Keeper {
        let (words, heard) = mpsc::channel();
        let shared = Arc::new(Shared {
            index: Arc::default(),
            shelf: setup.shelf.clone(),
            state: Mutex::default(),
            ending: Mutex::new(None),
            over: Mutex::new(Over::Not),
            is_over: Condvar::new(),
            cancel: CancelToken::new(),
        });
        let work = Work::new(setup, Arc::clone(&shared), words.clone());
        let started = thread::Builder::new()
            .name("index-keeper".to_owned())
            .spawn(move || work.run(&heard));
        if started.is_err() {
            shared.set_over(Over::Through);
        }
        Keeper { shared, words }
    }

    /// What is searched. It stays the same one until the end, and is empty after that, but for
    /// [`Ending::Save`].
    pub fn index(&self) -> Arc<Index> {
        Arc::clone(&self.shared.index)
    }

    /// The places, and the drives that are not searched, as they are shown. None of either until the
    /// drives have said what they are.
    pub fn state(&self) -> (Vec<PlaceState>, Vec<String>) {
        lock(&self.shared.state).clone()
    }

    pub fn rest(&self, rest: Rest) {
        self.say(Word::Rest(rest));
    }

    /// The user wants all of it to be read anew. What is known is found until then.
    pub fn again(&self) {
        self.say(Word::Again);
    }

    /// The user is about to search: where nobody tells of changes, all is looked at again, unless that was
    /// done in the last ten minutes. Drives that came or went are seen too.
    pub fn opened(&self) {
        self.say(Word::Opened);
    }

    /// The folders that are not to be searched from now on, all of them. What was known of one that is new
    /// goes at once, from the snapshot too, and one that is not among them any more is read.
    pub fn leave_out(&self, folders: Vec<PathBuf>) {
        self.say(Word::LeaveOut(folders));
    }

    /// Ends it, and waits at most `within` until no file is written any more: `true` if that is so, and if
    /// with [`Ending::Forget`] none is left. `false` if a disk still holds up a write, or a file cannot be
    /// deleted. With [`Ending::Leave`] and `Forget` the index is empty at once, whatever hangs.
    ///
    /// It may be called again, to end it otherwise.
    pub fn end(&self, how: Ending, within: Duration) -> bool {
        let began = Instant::now();
        {
            let mut ending = lock(&self.shared.ending);
            let is_to_go = ending.is_some_and(|end| end.how == Ending::Forget);
            let how = if is_to_go { Ending::Forget } else { how };
            *ending = Some(End { how, within });
        }
        if how != Ending::Save {
            self.shared.cancel.cancel();
            self.shared.index.clear();
            *lock(&self.shared.state) = (Vec::new(), Vec::new());
        }
        self.say(Word::End);
        match (self.shared.wait(within), &self.shared.shelf) {
            (Over::Not, _) => false,
            (Over::Through, Some(shelf)) if how == Ending::Forget => {
                // It was through before it was told to, or could not delete them.
                forget_within(shelf.clone(), within.saturating_sub(began.elapsed()))
            }
            _ => true,
        }
    }

    /// If nobody hears it, it is over, and there is nothing to be done.
    fn say(&self, word: Word) {
        let _ = self.words.send(word);
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        // Once it has ended there is nothing more to do, and a snapshot being written is to be whole.
        if self.shared.ending().is_none() {
            self.end(Ending::Leave, Duration::ZERO);
        }
    }
}

impl fmt::Debug for Keeper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keeper").finish_non_exhaustive()
    }
}
