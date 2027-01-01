//! What is asked of a server for one call of the provider, and what its answers come to.
//!
//! Many servers say no more than that it did not work. Then what is there tells why: each answer of that
//! kind ends in a look, here and nowhere else.

use std::cell::Cell;
use std::ffi::OsString;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Instant, UNIX_EPOCH};

use rf_core::{Attributes, Entry, EntryKind, RemoteProblem, VPath};
use rf_platform::is_dot_file;
use rf_vfs::{CancelToken, LIST_BATCH_SIZE};

use crate::answers::Fault;
use crate::names::{LONGEST, Spelling, is_a_name};
use crate::pool::{Call, Pool, Way, lock};
use crate::profile::Profile;
use crate::seen::Folder;
use crate::session::{At, RawEntry, Session, size_of};
use crate::wait::{COMMAND, LISTING, TOLD};

/// The most that is taken of one folder. What goes on for longer is none.
pub(crate) const MOST_ITEMS: usize = 200_000;
const MOST_BYTES: usize = 64 * 1024 * 1024;

/// How deep a folder may be. What goes deeper has no end.
const DEEPEST: usize = 1_024;

/// A server with less room than that has none.
const FULL: u64 = 1024 * 1024;

/// One call of the provider, which may take many commands.
#[derive(Debug)]
pub(crate) struct Work {
    pub(crate) pool: Arc<Pool>,
    pub(crate) call: Call,
}

/// What [`Entry`] tells of an item of a server: what the protocols have in common. Of a time that is the
/// beginning of all times a server only means that it knows none, and a size it does not tell is shown as 0.
fn entry_of(name: OsString, raw: &Entry) -> Entry {
    let is_hidden = cfg!(not(windows)) && is_dot_file(&name);
    let mut entry = Entry::new(name, raw.kind);
    if raw.kind == EntryKind::File {
        entry.size = size_of(raw).unwrap_or(0);
    }
    entry.modified = raw.modified.filter(|time| *time != UNIX_EPOCH);
    if is_hidden {
        entry.attributes |= Attributes::HIDDEN;
    }
    entry
}

fn parent(way: &Way) -> Option<(Way, &Vec<u8>)> {
    let (name, above) = way.split_last()?;
    Some((above.to_vec(), name))
}

/// Whether the server has no more room where `way` is.
pub(crate) fn is_full(pool: &Arc<Pool>, call: &Call, way: &Way) -> bool {
    let above = parent(way).map_or_else(Way::new, |(above, _)| above);
    let room = pool.ask(call, COMMAND, &Cell::new(true), |session| {
        session.room(At(&above))
    });
    matches!(room, Ok(Some(room)) if room.available < FULL)
}

impl Work {
    /// Something is to be done at `path`. `own` cancels it, as what cancels the work of this thread.
    pub(crate) fn on(
        pool: &Arc<Pool>,
        path: &VPath,
        own: Option<&CancelToken>,
    ) -> Result<Work, Fault> {
        Ok(Work {
            pool: Arc::clone(pool),
            call: pool.call(path, own)?,
        })
    }

    /// The place `path` as the server writes it.
    pub(crate) fn way(&self, path: &VPath) -> Result<Way, Fault> {
        let names = path.segments().unwrap_or_default();
        let spelling = self.pool.spelling(&self.call.id)?;
        let has_to_see = lock(&spelling).has_to_see(names).map(<[String]>::to_vec);
        if let Some(dir) = has_to_see {
            self.look_at_names(&spelling, &dir)?;
        }
        // Asked for anew: the server may have said meanwhile that it writes UTF-8.
        let spelling = self.pool.spelling(&self.call.id)?;
        let way = lock(&spelling).write(names);
        way.ok_or(Fault::Name)
    }

    /// Lists the folder `dir` to see how names are written there. Until that has come to its end nothing is
    /// known: who wants to know it meanwhile, or after it was in vain, does the same.
    fn look_at_names(&self, spelling: &Mutex<Spelling>, dir: &[String]) -> Result<(), Fault> {
        let way = lock(spelling).write(dir).ok_or(Fault::Name)?;
        let listed = self.items(&way);
        match listed.map_err(|fault| self.why_not(&way, fault)) {
            Ok(items) => {
                let names = items.iter().map(|item| item.name.as_slice());
                lock(spelling).read(dir, names);
            }
            Err(fault) if fault.ends_connection() => return Err(fault),
            // It may come yet, as with a disk that somebody plugs in.
            Err(fault) if is_missing(fault) => return Ok(()),
            // What is done there next will tell.
            Err(_) => {}
        }
        lock(spelling).has_looked(dir);
        Ok(())
    }

    /// Asks for something that changes nothing.
    pub(crate) fn read<T>(
        &self,
        work: impl FnMut(&mut dyn Session) -> io::Result<T>,
    ) -> Result<T, Fault> {
        self.pool.ask(&self.call, COMMAND, &Cell::new(true), work)
    }

    /// Changes something. It is not said twice.
    pub(crate) fn change<T>(
        &self,
        work: impl FnMut(&mut dyn Session) -> io::Result<T>,
    ) -> Result<T, Fault> {
        self.pool.ask(&self.call, COMMAND, &Cell::new(false), work)
    }

    /// All items of the folder `way` that have a name.
    pub(crate) fn items(&self, way: &Way) -> Result<Vec<RawEntry>, Fault> {
        self.pool
            .ask(&self.call, LISTING, &Cell::new(true), |session| {
                let (mut items, mut meter) = (Vec::new(), Meter::new(self));
                session.list(At(way), &mut |item| {
                    self.call.check().map_err(Fault::into_io)?;
                    meter.count(&item.name)?;
                    if is_a_name(&item.name) {
                        items.push(item);
                    }
                    Ok(())
                })?;
                Ok(items)
            })
    }

    /// What is at `way`, a link itself. None when nothing is.
    pub(crate) fn find(&self, way: &Way) -> Result<Option<Entry>, Fault> {
        match self.read(|session| session.stat(At(way))) {
            Ok(entry) => Ok(Some(entry)),
            Err(fault) if is_missing(fault) => Ok(None),
            Err(fault) if fault.says_nothing() => self.find_in_list(way, fault),
            Err(fault) => Err(fault),
        }
    }

    /// Looks for `way` in the list of its folder, as its server only says of it that it did not work, which
    /// is `fault`.
    fn find_in_list(&self, way: &Way, fault: Fault) -> Result<Option<Entry>, Fault> {
        let Some((above, name)) = parent(way) else {
            return Err(fault);
        };
        match self.items(&above) {
            Ok(items) => {
                let mut items = items.into_iter();
                let found = items.find(|item| item.name == *name);
                Ok(found.map(|item| item.entry))
            }
            Err(fault) if is_missing(fault) => Ok(None),
            // Without its folder it is not there either.
            Err(fault) if fault.says_nothing() => match self.find(&above)? {
                Some(above) if matches!(above.kind, EntryKind::Dir | EntryKind::Symlink) => {
                    Err(fault)
                }
                _ => Ok(None),
            },
            Err(fault) => Err(fault),
        }
    }

    /// Why nothing could be done with what is at `way`, when the server only said that it did not work.
    pub(crate) fn why_not(&self, way: &Way, fault: Fault) -> Fault {
        if !fault.says_nothing() {
            return fault;
        }
        match self.find(way) {
            Ok(None) => io::ErrorKind::NotFound.into(),
            Err(other) if other.ends_connection() => other,
            _ => fault,
        }
    }

    /// Why nothing could be made at `way`.
    pub(crate) fn why_not_made(&self, way: &Way, fault: Fault) -> Fault {
        if !fault.says_nothing() {
            return fault;
        }
        match self.find(way) {
            Ok(Some(_)) => io::ErrorKind::AlreadyExists.into(),
            Err(other) if other.ends_connection() => other,
            _ => self.why_no_place(way, fault),
        }
    }

    /// Why the file `way` could not be written, which may be there.
    pub(crate) fn why_not_written(&self, way: &Way, fault: Fault) -> Fault {
        if !fault.says_nothing() {
            return fault;
        }
        match self.find(way) {
            Ok(Some(there)) if there.kind == EntryKind::Dir => io::ErrorKind::IsADirectory.into(),
            Err(other) if other.ends_connection() => other,
            _ => self.why_no_place(way, fault),
        }
    }

    /// Why there is no place for `way` in its folder.
    pub(crate) fn why_no_place(&self, way: &Way, fault: Fault) -> Fault {
        if !fault.says_nothing() {
            return fault;
        }
        if let Some((above, _)) = parent(way) {
            match self.find(&above) {
                Ok(None) => return io::ErrorKind::NotFound.into(),
                Ok(Some(above)) if matches!(above.kind, EntryKind::File | EntryKind::Other) => {
                    return io::ErrorKind::NotADirectory.into();
                }
                Err(other) if other.ends_connection() => return other,
                _ => {}
            }
        }
        if is_full(&self.pool, &self.call, way) {
            return io::ErrorKind::StorageFull.into();
        }
        fault
    }

    /// What is at the end of the links at `way`. None when nothing is there.
    pub(crate) fn find_following(&self, way: &Way) -> Result<Option<Entry>, Fault> {
        match self.read(|session| session.stat_following(At(way))) {
            Ok(mut entry) => {
                if entry.kind == EntryKind::Symlink {
                    // That was not the end.
                    entry.kind = EntryKind::Other;
                }
                Ok(Some(entry))
            }
            Err(fault) if is_missing(fault) => Ok(None),
            Err(fault) if fault.says_nothing() => match self.find(way)? {
                Some(entry) if entry.kind == EntryKind::Symlink => Err(fault),
                there => Ok(there),
            },
            Err(fault) => Err(fault),
        }
    }

    /// The item `path`, which is at `way`, a link itself.
    pub(crate) fn stat(&self, path: &VPath, way: &Way) -> Result<Entry, Fault> {
        let entry = self.find(way)?.ok_or(io::ErrorKind::NotFound)?;
        Ok(entry_of(path.shown_name().unwrap_or_default(), &entry))
    }

    /// As [`stat`](Self::stat), at the end of the links.
    pub(crate) fn stat_following(&self, path: &VPath, way: &Way) -> Result<Entry, Fault> {
        let entry = self.find_following(way)?.ok_or(io::ErrorKind::NotFound)?;
        Ok(entry_of(path.shown_name().unwrap_or_default(), &entry))
    }

    /// Gives `sink` what is in the folder `dir`.
    pub(crate) fn list(
        &self,
        dir: &VPath,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<Folder, Fault> {
        let way = self.way(dir)?;
        let can_repeat = Cell::new(true);
        let listed = self.pool.ask(&self.call, LISTING, &can_repeat, |session| {
            let spelling = self.pool.spelling(&self.call.id);
            let mut taker = Taker {
                work: self,
                dir: dir.segments().unwrap_or_default(),
                spelling: spelling.map_err(Fault::into_io)?,
                meter: Meter::new(self),
                waiting: Vec::new(),
                is_held: false,
                entries: Vec::new(),
                left_out: 0,
                can_repeat: &can_repeat,
                sink: &mut *sink,
            };
            session.list(At(&way), &mut |item| taker.take(item))?;
            // The list is over. What ends it now has nothing to do with the connection.
            Ok(taker.give().map(|()| Folder {
                entries: taker.entries.into(),
                left_out: taker.left_out,
            }))
        });
        let listed = listed.and_then(|given| given.map_err(|error| Fault::of(&error, None)));
        listed.map_err(|fault| {
            if !fault.says_nothing() {
                return fault;
            }
            match self.find(&way) {
                Ok(None) => io::ErrorKind::NotFound.into(),
                Ok(Some(entry)) if matches!(entry.kind, EntryKind::File | EntryKind::Other) => {
                    io::ErrorKind::NotADirectory.into()
                }
                Err(other) if other.ends_connection() => other,
                _ => fault,
            }
        })
    }

    /// Removes the item at `way`: a folder that is empty with `dir`, else one that is none.
    pub(crate) fn remove(&self, way: &Way, dir: bool) -> Result<(), Fault> {
        let removed = self.change(|session| session.remove(At(way), dir));
        removed.map_err(|fault| {
            let fault = self.why_not(way, fault);
            if !dir || !fault.says_nothing() {
                return fault;
            }
            match self.items(way) {
                Ok(items) if !items.is_empty() => io::ErrorKind::DirectoryNotEmpty.into(),
                Err(other) if other.ends_connection() => other,
                _ => fault,
            }
        })
    }

    /// Removes the folder `top` with all that is in it, as it is on the server now, and no link with what
    /// it leads to. What somebody else removes meanwhile is gone as well.
    pub(crate) fn remove_all(&self, top: Way) -> Result<(), Fault> {
        // Each folder with those in it that are left.
        let mut open: Vec<(Way, Vec<Vec<u8>>)> = Vec::new();
        let mut next = Some(top);
        loop {
            if let Some(way) = next.take() {
                if open.len() >= DEEPEST {
                    return Err(RemoteProblem::Odd.into());
                }
                let folders = self.remove_files(&way)?;
                open.push((way, folders));
            }
            let Some((way, folders)) = open.last_mut() else {
                return Ok(());
            };
            if let Some(name) = folders.pop() {
                let mut inner = way.clone();
                inner.push(name);
                next = Some(inner);
            } else {
                is_gone(self.remove(way, true))?;
                open.pop();
            }
        }
    }

    /// Removes what is in the folder `way`, but for the folders in it, and gives their names.
    fn remove_files(&self, way: &Way) -> Result<Vec<Vec<u8>>, Fault> {
        let items = match self.items(way) {
            Err(fault) if is_missing(fault) => return Ok(Vec::new()),
            items => items?,
        };
        let mut folders = Vec::new();
        let mut at = way.clone();
        for RawEntry { name, entry } in items {
            if entry.kind == EntryKind::Dir {
                folders.push(name);
                continue;
            }
            at.push(name);
            is_gone(self.remove(&at, false))?;
            at.pop();
        }
        Ok(folders)
    }
}

fn is_missing(fault: Fault) -> bool {
    // Below a file is nothing.
    matches!(
        fault,
        Fault::Item(io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
    )
}

fn is_gone(removed: Result<(), Fault>) -> Result<(), Fault> {
    match removed {
        Err(fault) if is_missing(fault) => Ok(()),
        removed => removed,
    }
}

/// How many items with a name are in the folder that `profile` begins with. For a test of it: nothing is
/// known of the server yet.
pub(crate) fn count_start(profile: &Profile, session: &mut dyn Session) -> io::Result<usize> {
    let mut spelling = Spelling::new(profile.names, false);
    if session.can().says_utf8 {
        spelling.is_said_to_be_utf8();
    }
    let mut names = |way: &Way| {
        let (mut names, mut meter) = (Vec::new(), Meter::default());
        session.list(At(way), &mut |item| {
            meter.count(&item.name)?;
            if is_a_name(&item.name) {
                names.push(item.name);
            }
            Ok(())
        })?;
        io::Result::Ok(names)
    };
    let written = |spelling: &Spelling, place: &[String]| {
        let way = spelling.write(place);
        way.ok_or_else(|| Fault::Name.into_io())
    };
    if let Some(dir) = spelling.has_to_see(&profile.start) {
        let there = names(&written(&spelling, dir)?)?;
        spelling.read(dir, there.iter().map(Vec::as_slice));
    }
    Ok(names(&written(&spelling, &profile.start)?)?.len())
}

/// Counts the items of a list, which may have no end.
#[derive(Default)]
struct Meter<'a> {
    /// How it goes, where others wait for the connection meanwhile.
    pace: Option<Pace<'a>>,
    items: usize,
    bytes: usize,
}

struct Pace<'a> {
    work: &'a Work,
    /// Until when items are taken.
    until: Instant,
    /// When others were told last that something comes.
    told: Instant,
}

impl Pace<'_> {
    /// Another item has come. `false` when that was too late.
    fn goes_on(&mut self) -> bool {
        let Work { pool, call } = self.work;
        let now = pool.clock.now();
        if now >= self.told + TOLD {
            self.told = now;
            pool.moved(&call.id);
        }
        now < self.until
    }
}

impl Meter<'_> {
    fn new(work: &Work) -> Meter<'_> {
        let now = work.pool.clock.now();
        Meter {
            pace: Some(Pace {
                work,
                until: now + LISTING,
                told: now,
            }),
            ..Meter::default()
        }
    }

    /// Takes note of one more. Fails when that was too much, or too late.
    fn count(&mut self, name: &[u8]) -> io::Result<()> {
        if self.pace.as_mut().is_some_and(|pace| !pace.goes_on()) {
            return Err(RemoteProblem::Slow.into());
        }
        self.items += 1;
        self.bytes += name.len();
        if self.items > MOST_ITEMS || self.bytes > MOST_BYTES || name.len() > LONGEST {
            return Err(RemoteProblem::Odd.into());
        }
        Ok(())
    }
}

/// Hands on what a list gives. Names that are not of ASCII wait for the others where nobody has said how
/// they are written: all of them together tell.
struct Taker<'a> {
    work: &'a Work,
    dir: &'a [String],
    spelling: Arc<Mutex<Spelling>>,
    meter: Meter<'a>,
    waiting: Vec<RawEntry>,
    is_held: bool,
    /// What was handed on.
    entries: Vec<Entry>,
    left_out: usize,
    can_repeat: &'a Cell<bool>,
    sink: &'a mut dyn FnMut(Vec<Entry>),
}

impl Taker<'_> {
    fn take(&mut self, item: RawEntry) -> io::Result<()> {
        self.work.call.check().map_err(Fault::into_io)?;
        self.meter.count(&item.name)?;
        if !is_a_name(&item.name) {
            self.left_out += 1;
            return Ok(());
        }
        self.is_held |= !item.name.is_ascii() && !lock(&self.spelling).is_told();
        self.waiting.push(item);
        if self.waiting.len() >= LIST_BATCH_SIZE && !self.is_held {
            self.give()?;
        }
        Ok(())
    }

    /// Hands on what waits.
    fn give(&mut self) -> io::Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        let waiting = std::mem::take(&mut self.waiting);
        let names = waiting.iter().map(|item| item.name.as_slice());
        let names = lock(&self.spelling).read(self.dir, names);
        let mut entries = waiting.iter().zip(names);
        loop {
            let batch = entries.by_ref().take(LIST_BATCH_SIZE);
            let batch = batch.map(|(item, name)| entry_of(name.into(), &item.entry));
            let batch: Vec<Entry> = batch.collect();
            if batch.is_empty() {
                return Ok(());
            }
            self.entries.extend_from_slice(&batch);
            self.can_repeat.set(false);
            (self.sink)(batch);
            self.work.call.check().map_err(Fault::into_io)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_has_so_many_items_and_so_many_bytes() {
        let mut meter = Meter::default();
        for _ in 0..MOST_ITEMS {
            meter.count(b"a").unwrap();
        }
        assert!(meter.count(b"a").is_err());

        let (mut meter, longest) = (Meter::default(), vec![b'a'; LONGEST]);
        for _ in 0..MOST_BYTES / LONGEST {
            meter.count(&longest).unwrap();
        }
        assert!(meter.count(b"a").is_err());
        assert!(Meter::default().count(&[b'a'; LONGEST + 1]).is_err());
    }
}
