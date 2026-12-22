//! Items that are packed as one stream: each opens only past all the ones before it.
//!
//! A job that reads many of them says so first ([`Pass`]), in the order it will ask for them. It
//! then gets them out of one going through: one that comes before its turn is kept in the
//! temporary folder until then. Without that, a job over a few thousand files would unpack the
//! archive a few thousand times.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rf_core::ArchiveProblem;
use rf_vfs::{CancelToken, Password};
use tempfile::{NamedTempFile, SpooledTempFile, TempPath};

use crate::stream::{Backend, damaged};

/// Going through items that are packed as one stream. Reading it gives the bytes of the item it is
/// at.
///
/// An error that lasts comes back from each later call: nothing after it can be read.
pub(crate) trait Run: Read + Send {
    /// Goes on to the next item and gives its place in the list; `None` after the last one. What
    /// is left of the item before is passed over.
    fn advance(&mut self) -> io::Result<Option<usize>>;
}

/// Where an item is in the streams of an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// By itself.
    Alone,
    /// In a run, which is known by a number, as the item `at` there: another one of the list when
    /// this is a second name of it.
    In { run: usize, at: usize },
}

/// Opens the item `at`, going through all that is in front of it when it must.
pub(crate) fn open(
    backend: &dyn Backend,
    at: usize,
    passwords: &[Password],
) -> io::Result<Box<dyn Read + Send>> {
    let Way::In { run, at } = backend.way(at) else {
        return backend.open(at, passwords);
    };
    let mut run = backend.start(run, passwords)?;
    while let Some(now) = run.advance()? {
        if now == at {
            return Ok(Box::new(run));
        }
    }
    Err(ArchiveProblem::Damaged.into())
}

/// How many bytes of small items are kept in memory before they go to a file.
const IN_MEMORY: usize = 32 << 20;
/// An item from this size on is kept in a file of its own, which goes away with it.
const LARGE: u64 = 4 << 20;
/// How much is read at once.
const CHUNK: usize = 16 << 10;

/// One going through an archive for a job that asks for the items it named, one after the other. One
/// it does not ask for in its turn, as it skips a file that is there already, it does not want.
pub(crate) struct Pass {
    backend: Arc<dyn Backend>,
    cancel: CancelToken,
    temp: PathBuf,
    state: Mutex<State>,
}

/// An item a job is going to ask for.
struct Wanted {
    /// The run it is in.
    run: usize,
    /// How often it still will: once for each of its names.
    times: usize,
    /// How long the list says it is.
    size: u64,
}

struct State {
    /// The items in the order they will be asked for, and how many had their turn.
    order: Vec<usize>,
    turn: usize,
    wanted: HashMap<usize, Wanted>,
    /// The wanted items of each run that it has not come to.
    ahead: HashMap<usize, BTreeSet<usize>>,
    kept: HashMap<usize, Kept>,
    small: Small,
    /// The run it is in.
    now: Option<Now>,
    /// Whether an item is read right now, by the one who asked for it: `now` is there.
    lent: bool,
    /// Runs that ended before their end, by their number: the last item they came to.
    broken: HashMap<usize, (Option<usize>, ArchiveProblem)>,
}

struct Now {
    number: usize,
    /// The item it is at; `None` in front of the first.
    at: Option<usize>,
    run: Box<dyn Run>,
}

/// The bytes of an item until they are asked for.
#[derive(Clone)]
enum Kept {
    Small {
        from: u64,
        len: u64,
        used: Arc<()>,
    },
    Large(Arc<TempPath>),
    /// Its bytes are damaged.
    Not(ArchiveProblem),
}

/// Small items one after the other in one file.
struct Small {
    file: SpooledTempFile,
    len: u64,
    /// Held by each item that is still to be read: without any, the file starts over.
    used: Arc<()>,
}

impl Pass {
    /// A pass for the items of `wanted`, in the order they will be asked for: their places in the
    /// list and their sizes. `None` when each of them opens by itself.
    pub(crate) fn new(
        backend: Arc<dyn Backend>,
        wanted: impl IntoIterator<Item = (usize, u64)>,
        cancel: CancelToken,
        temp: PathBuf,
    ) -> Option<Pass> {
        let mut order = Vec::new();
        let mut items: HashMap<usize, Wanted> = HashMap::new();
        let mut ahead: HashMap<usize, BTreeSet<usize>> = HashMap::new();
        for (at, size) in wanted {
            if let Way::In { run, at } = backend.way(at) {
                order.push(at);
                ahead.entry(run).or_default().insert(at);
                let item = items.entry(at).or_insert(Wanted {
                    run,
                    times: 0,
                    size,
                });
                item.times += 1;
            }
        }
        if order.is_empty() {
            return None;
        }
        let small = Small {
            file: tempfile::spooled_tempfile_in(IN_MEMORY, &temp),
            len: 0,
            used: Arc::default(),
        };
        Some(Pass {
            backend,
            cancel,
            temp,
            state: Mutex::new(State {
                order,
                turn: 0,
                wanted: items,
                ahead,
                kept: HashMap::new(),
                small,
                now: None,
                lent: false,
                broken: HashMap::new(),
            }),
        })
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Each item is noted when it is whole.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the item `at` of the list; `None` when the pass has no use for it: nobody said it
    /// would be asked for, or it had its turn.
    pub(crate) fn open(
        self: &Arc<Self>,
        at: usize,
        passwords: &[Password],
    ) -> Option<io::Result<Box<dyn Read + Send>>> {
        let Way::In { run, at } = self.backend.way(at) else {
            return None;
        };
        let mut state = self.state();
        state.wanted.get(&at)?;
        state.turn_of(at);
        let last = state.wanted.get(&at)?.times == 1;
        if !state.kept.contains_key(&at) {
            match self.come_to(&mut state, run, at, passwords) {
                Ok(true) => {}
                Ok(false) => {
                    state.pass_turn();
                    return None;
                }
                // It keeps its turn: it may be asked for again when the reason has gone, as after
                // the right password.
                Err(error) => return Some(Err(error)),
            }
            if last {
                state.pass_turn();
                let now = state.now.take()?;
                state.lent = true;
                return Some(Ok(Box::new(Lent {
                    pass: Arc::clone(self),
                    now: Some(now),
                    gone: false,
                })));
            }
            if let Err(error) = self.keep(&mut state, at) {
                return Some(Err(error));
            }
        }
        let kept = state.kept.get(&at).cloned();
        state.pass_turn();
        Some(match kept? {
            Kept::Small { from, len, used } => Ok(Box::new(FromSmall {
                pass: Arc::clone(self),
                at: from,
                end: from + len,
                _used: used,
            })),
            Kept::Large(path) => std::fs::File::open(&*path)
                .map(|file| Box::new(FromLarge { file, _path: path }) as Box<dyn Read + Send>),
            Kept::Not(problem) => Err(problem.into()),
        })
    }

    /// Brings the pass to the item `at` of the run `number`, and keeps what is wanted on the way.
    /// `false` when the pass is past it, or is lent out.
    fn come_to(
        &self,
        state: &mut State,
        number: usize,
        at: usize,
        passwords: &[Password],
    ) -> io::Result<bool> {
        if state.lent {
            return Ok(false);
        }
        if let Some((last, problem)) = state.broken.get(&number) {
            return if last.is_some_and(|last| last >= at) {
                Ok(false)
            } else {
                Err((*problem).into())
            };
        }
        if state.now.as_ref().is_some_and(|now| now.number != number) {
            // The rest of the run it is in, so that no run is gone through twice. What is wrong
            // with that one is for its own items.
            self.finish(state)
                .or_else(|error| match ArchiveProblem::of(&error) {
                    Some(_) => Ok(()),
                    None => Err(error),
                })?;
        }
        if state.now.is_none() {
            state.now = Some(Now {
                number,
                at: None,
                run: self.backend.start(number, passwords)?,
            });
        }
        loop {
            match state.now.as_ref().and_then(|now| now.at) {
                Some(now) if now == at => return Ok(true),
                Some(now) if now > at => return Ok(false),
                _ => {}
            }
            if !self.step(state)? {
                return Err(ArchiveProblem::Damaged.into());
            }
            let now = state.now.as_ref().and_then(|now| now.at);
            if let Some(now) = now.filter(|&now| now != at && state.wants(now)) {
                self.keep(state, now)?;
            }
        }
    }

    /// Goes through the rest of the run the pass is in, and lets go of it.
    fn finish(&self, state: &mut State) -> io::Result<()> {
        while state.has_more() && self.step(state)? {
            let now = state.now.as_ref().and_then(|now| now.at);
            if let Some(now) = now.filter(|&now| state.wants(now)) {
                self.keep(state, now)?;
            }
        }
        state.now = None;
        Ok(())
    }

    /// Goes on to the next item; `false` at the end of the run, which the pass then lets go of.
    fn step(&self, state: &mut State) -> io::Result<bool> {
        let Some(now) = &mut state.now else {
            return Ok(false);
        };
        // Here and not in the run, which knows of no job that is stopped.
        let next = self
            .read(&mut now.run, |_| {})
            .or_else(|error| match ArchiveProblem::of(&error) {
                // Of this item. Whether the next one can be read is for the run to say.
                Some(_) => Ok(()),
                None => Err(error),
            })
            .and_then(|()| now.run.advance().map_err(damaged));
        match next {
            Ok(Some(at)) => {
                now.at = Some(at);
                return Ok(true);
            }
            Ok(None) => {}
            Err(error) => {
                // With another password it may go on.
                let lasts = [ArchiveProblem::Damaged, ArchiveProblem::Swells];
                if let Some(problem) = ArchiveProblem::of(&error).filter(|it| lasts.contains(it)) {
                    state.broken.insert(now.number, (now.at, problem));
                }
                state.now = None;
                return Err(error);
            }
        }
        state.now = None;
        Ok(false)
    }

    /// Reads what is left of an item.
    fn read(&self, from: &mut dyn Read, mut each: impl FnMut(&[u8])) -> io::Result<()> {
        let mut chunk = [0; CHUNK];
        loop {
            if self.cancel.is_cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            match from.read(&mut chunk) {
                Ok(0) => return Ok(()),
                Ok(read) => each(&chunk[..read]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(damaged(error)),
            }
        }
    }

    /// Keeps the item `at`, which the pass is at. One that cannot be written (the disk is full) is
    /// left out: it is unpacked for itself when it is asked for.
    fn keep(&self, state: &mut State, at: usize) -> io::Result<()> {
        let State {
            wanted,
            kept,
            small,
            now: Some(now),
            ..
        } = state
        else {
            return Ok(());
        };
        let Some(Wanted { size, run, .. }) = wanted.get(&at) else {
            return Ok(());
        };
        let run = *run;
        // More than the list says is not kept, but that there is more is.
        let mut item = (&mut now.run).take(size.saturating_add(1));
        let mut written = Ok(());
        let done = if *size >= LARGE {
            let Ok(mut file) = NamedTempFile::new_in(&self.temp) else {
                state.come_past(run, at);
                return Ok(());
            };
            let read = self.read(&mut item, |bytes| {
                if written.is_ok() {
                    written = file.write_all(bytes);
                }
            });
            read.map(|()| Kept::Large(Arc::new(file.into_temp_path())))
        } else {
            if Arc::strong_count(&small.used) == 1 {
                small.len = 0;
            }
            let from = small.len;
            written = small.file.seek(SeekFrom::Start(from)).map(drop);
            let mut len = 0;
            let read = self.read(&mut item, |bytes| {
                if written.is_ok() {
                    written = small.file.write_all(bytes);
                }
                len += u64::try_from(bytes.len()).unwrap_or(0);
            });
            if read.is_ok() && written.is_ok() {
                small.len += len;
            }
            read.map(|()| Kept::Small {
                from,
                len,
                used: Arc::clone(&small.used),
            })
        };
        match done {
            Ok(done) if written.is_ok() => {
                kept.insert(at, done);
            }
            Ok(_) => {}
            Err(error) => match ArchiveProblem::of(&error) {
                Some(ArchiveProblem::Damaged) => {
                    kept.insert(at, Kept::Not(ArchiveProblem::Damaged));
                }
                Some(_) => {}
                // The file of the archive cannot be read: what comes next starts anew.
                None => {
                    state.now = None;
                    return Err(error);
                }
            },
        }
        state.come_past(run, at);
        Ok(())
    }
}

impl State {
    /// Whether the item `at` is wanted and not yet come to.
    fn wants(&self, at: usize) -> bool {
        let wanted = self.wanted.get(&at);
        wanted.is_some_and(|wanted| self.is_ahead(wanted.run, at))
    }

    fn is_ahead(&self, run: usize, at: usize) -> bool {
        self.ahead.get(&run).is_some_and(|run| run.contains(&at))
    }

    /// Whether the run it is in has something more for the job.
    fn has_more(&self) -> bool {
        self.now.as_ref().is_some_and(|now| {
            let from = now.at.map_or(0, |at| at + 1);
            let run = self.ahead.get(&now.number);
            run.is_some_and(|run| run.range(from..).next().is_some())
        })
    }

    /// Makes it the turn of the item `at`, which has one. The ones in front of it are not wanted.
    fn turn_of(&mut self, at: usize) {
        while self.order.get(self.turn).is_some_and(|&next| next != at) {
            self.pass_turn();
        }
    }

    /// Ends the turn of the item that has it.
    fn pass_turn(&mut self) {
        let Some(&at) = self.order.get(self.turn) else {
            return;
        };
        self.turn += 1;
        if let Some(wanted) = self.wanted.get_mut(&at) {
            wanted.times -= 1;
            if wanted.times == 0 {
                let run = wanted.run;
                self.wanted.remove(&at);
                self.kept.remove(&at);
                self.come_past(run, at);
            }
        }
    }

    fn come_past(&mut self, run: usize, at: usize) {
        if let Some(run) = self.ahead.get_mut(&run) {
            run.remove(&at);
        }
    }
}

impl fmt::Debug for Pass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pass")
            .field("backend", &self.backend)
            .finish_non_exhaustive()
    }
}

/// An item that is read as the pass comes to it. When it is let go of, the pass goes on.
struct Lent {
    pass: Arc<Pass>,
    now: Option<Now>,
    /// Whether the archive's file could not be read: what comes next starts anew.
    gone: bool,
}

impl Read for Lent {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(now) = &mut self.now else {
            return Ok(0);
        };
        now.run.read(buf).map_err(|error| {
            let error = damaged(error);
            self.gone |=
                ArchiveProblem::of(&error).is_none() && error.kind() != io::ErrorKind::Interrupted;
            error
        })
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        let mut state = self.pass.state();
        state.lent = false;
        state.now = self.now.take().filter(|_| !self.gone);
    }
}

struct FromSmall {
    pass: Arc<Pass>,
    at: u64,
    end: u64,
    _used: Arc<()>,
}

impl Read for FromSmall {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self.pass.state();
        let small = &mut state.small.file;
        small.seek(SeekFrom::Start(self.at))?;
        let read = small.take(self.end - self.at).read(buf)?;
        self.at += u64::try_from(read).unwrap_or(0);
        Ok(read)
    }
}

struct FromLarge {
    file: std::fs::File,
    /// Goes away after its reader.
    _path: Arc<TempPath>,
}

impl Read for FromLarge {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Runs of items whose bytes are their place in the list, four times over; the item `bad`
    /// ends its run.
    #[derive(Debug, Default)]
    struct Runs {
        all: Vec<std::ops::Range<usize>>,
        same: HashMap<usize, usize>,
        large: Option<usize>,
        bad: Option<usize>,
        started: AtomicUsize,
    }

    struct Going {
        next: usize,
        end: usize,
        bad: Option<usize>,
        large: Option<usize>,
        left: io::Cursor<Vec<u8>>,
    }

    impl Run for Going {
        fn advance(&mut self) -> io::Result<Option<usize>> {
            let at = self.next;
            if self.bad.is_some_and(|bad| at > bad) {
                return Err(ArchiveProblem::Damaged.into());
            }
            if at == self.end {
                return Ok(None);
            }
            self.left = io::Cursor::new(bytes(at, self.large));
            self.next += 1;
            Ok(Some(at))
        }
    }

    impl Read for Going {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.bad.is_some_and(|bad| self.next > bad) {
                return Err(ArchiveProblem::Damaged.into());
            }
            self.left.read(buf)
        }
    }

    fn bytes(at: usize, large: Option<usize>) -> Vec<u8> {
        let byte = u8::try_from(at).expect("a few");
        let len = if large == Some(at) { 5 << 20 } else { 4 };
        vec![byte; len]
    }

    impl Backend for Runs {
        fn way(&self, at: usize) -> Way {
            let at = self.same.get(&at).copied().unwrap_or(at);
            self.all
                .iter()
                .position(|run| run.contains(&at))
                .map_or(Way::Alone, |run| Way::In { run, at })
        }

        fn open(&self, at: usize, passwords: &[Password]) -> io::Result<Box<dyn Read + Send>> {
            open(self, at, passwords)
        }

        fn start(&self, run: usize, _: &[Password]) -> io::Result<Box<dyn Run>> {
            self.started.fetch_add(1, Ordering::Relaxed);
            let run = self.all[run].clone();
            Ok(Box::new(Going {
                next: run.start,
                end: run.end,
                bad: self.bad.filter(|bad| run.contains(bad)),
                large: self.large,
                left: io::Cursor::default(),
            }))
        }
    }

    /// A pass over `runs` for `wanted`, how often a run was started so far, and its folder.
    fn pass(runs: Runs, wanted: &[usize]) -> (Arc<Pass>, Arc<Runs>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("a folder");
        let runs = Arc::new(runs);
        let size = |at: usize| {
            (
                at,
                u64::try_from(bytes(at, runs.large).len()).expect("a size"),
            )
        };
        let pass = Pass::new(
            Arc::clone(&runs) as Arc<dyn Backend>,
            wanted.iter().map(|&at| size(at)).collect::<Vec<_>>(),
            CancelToken::new(),
            dir.path().to_path_buf(),
        );
        (Arc::new(pass.expect("runs")), runs, dir)
    }

    /// What the pass gives for an item.
    #[derive(Debug, PartialEq)]
    enum Got {
        Bytes(Vec<u8>),
        Error,
        /// Nothing: the item is to be opened by itself.
        Alone,
    }

    fn read(pass: &Arc<Pass>, at: usize) -> Got {
        let Some(opened) = pass.open(at, &[]) else {
            return Got::Alone;
        };
        let mut read = Vec::new();
        match opened.and_then(|mut opened| opened.read_to_end(&mut read)) {
            Ok(_) => Got::Bytes(read),
            Err(_) => Got::Error,
        }
    }

    #[test]
    fn each_run_is_gone_through_once_in_whatever_order() {
        let runs = Runs {
            all: vec![0..10, 10..20],
            large: Some(3),
            ..Runs::default()
        };
        let order = [7, 12, 3, 5, 18, 0, 11, 9];
        let (pass, runs, dir) = pass(runs, &order);
        for at in order {
            assert_eq!(read(&pass, at), Got::Bytes(bytes(at, Some(3))), "{at}");
        }
        assert_eq!(runs.started.load(Ordering::Relaxed), 2);
        // Each has had its turn, and what was kept is gone.
        assert_eq!(read(&pass, 7), Got::Alone);
        assert_eq!(read(&pass, 1), Got::Alone);
        assert_eq!(std::fs::read_dir(dir.path()).expect("there").count(), 0);
    }

    #[test]
    fn what_is_skipped_is_not_kept() {
        let runs = Runs {
            all: vec![0..10, 10..20],
            ..Runs::default()
        };
        // The third to come is asked for first, and nothing of the ones in front of it.
        let (pass, runs, _dir) = pass(runs, &[2, 4, 6, 5, 12, 11]);
        assert_eq!(read(&pass, 6), Got::Bytes(bytes(6, None)));
        let kept: Vec<usize> = pass.state().kept.keys().copied().collect();
        assert_eq!(kept, [5]);
        assert_eq!(read(&pass, 2), Got::Alone);
        assert_eq!(read(&pass, 11), Got::Bytes(bytes(11, None)));
        assert_eq!(pass.state().kept.len(), 0);
        assert_eq!(runs.started.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_second_name_gives_the_same_bytes() {
        let runs = Runs {
            all: std::iter::once(0..5).collect(),
            same: HashMap::from([(4, 1)]),
            ..Runs::default()
        };
        let (pass, runs, _dir) = pass(runs, &[1, 2, 4]);
        for (at, first) in [(1, 1), (2, 2), (4, 1)] {
            assert_eq!(read(&pass, at), Got::Bytes(bytes(first, None)));
        }
        assert_eq!(runs.started.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn an_item_that_is_half_read_does_not_shift_the_next() {
        let runs = Runs {
            all: std::iter::once(0..5).collect(),
            ..Runs::default()
        };
        let (pass, _, _dir) = pass(runs, &[0, 1, 2]);
        let mut opened = pass.open(0, &[]).expect("wanted").expect("open");
        opened.read_exact(&mut [0; 1]).expect("read");
        // Read by the one who asked: another one goes its own way meanwhile.
        assert!(pass.open(1, &[]).is_none());
        drop(opened);
        assert_eq!(read(&pass, 2), Got::Bytes(bytes(2, None)));
    }

    #[test]
    fn a_run_that_breaks_is_not_tried_for_each_item() {
        let runs = Runs {
            all: vec![0..10, 10..12],
            bad: Some(4),
            ..Runs::default()
        };
        let (pass, runs, _dir) = pass(runs, &[3, 4, 5, 6, 7, 1, 11]);
        assert_eq!(read(&pass, 3), Got::Bytes(bytes(3, None)));
        for at in [4, 5, 6, 7] {
            assert_eq!(read(&pass, at), Got::Error, "{at}");
        }
        assert_eq!(read(&pass, 1), Got::Bytes(bytes(1, None)));
        assert_eq!(read(&pass, 11), Got::Bytes(bytes(11, None)));
        assert_eq!(runs.started.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn what_is_wrong_with_a_run_is_not_wrong_with_the_next() {
        let runs = Runs {
            all: vec![0..3, 3..5],
            bad: Some(1),
            ..Runs::default()
        };
        // To come to 3 it leaves the run of 0, which breaks on the way to 2.
        let (pass, _, _dir) = pass(runs, &[0, 3, 2, 4]);
        assert_eq!(read(&pass, 0), Got::Bytes(bytes(0, None)));
        assert_eq!(read(&pass, 3), Got::Bytes(bytes(3, None)));
        assert_eq!(read(&pass, 2), Got::Error);
        assert_eq!(read(&pass, 4), Got::Bytes(bytes(4, None)));
    }

    #[test]
    fn a_stopped_job_stops_it() {
        let runs = Runs {
            all: std::iter::once(0..5).collect(),
            ..Runs::default()
        };
        let (pass, _, _dir) = pass(runs, &[3]);
        pass.cancel.cancel();
        assert_eq!(read(&pass, 3), Got::Error);
        assert!(pass.is_cancelled());
    }
}
