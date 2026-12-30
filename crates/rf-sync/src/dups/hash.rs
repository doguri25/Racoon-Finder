//! Which of the files are alike. By content they are told apart by their sizes, then by the hashes of
//! their first bytes, and only what is left is read to the end.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::hash::Hash;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Error, ErrorKind, FileId, VPath, VolumeId};
use rf_vfs::{CancelToken, Medium, NameFolding, fold_name};

use super::gather::{Gathered, Miss, Now};
use super::{By, Refused, Stage};
use crate::content::{BLOCK, at_once};

/// How much of a file is read first. One that is no longer is read whole by that.
const HEAD: u64 = 64 << 10;

/// How often the reading tells how far it is.
const TOLD_EVERY: Duration = Duration::from_millis(100);

/// A hash that nobody can make two files for: BLAKE3.
type Digest = [u8; blake3::OUT_LEN];

/// The files that are alike, by their places among all that were gathered.
#[derive(Debug, Default)]
pub(super) struct Alike {
    /// Two at least in each, and no two of them the same file.
    pub(super) groups: Vec<Vec<usize>>,
    /// How many other names a file has, for those that have any.
    pub(super) other_names: HashMap<usize, usize>,
}

impl Alike {
    /// Takes the names of one file in a group for one, and drops the groups that have no two files. What
    /// `itself` makes of a file's number is the same for all its names; one without a number is taken for
    /// a file of its own.
    ///
    /// The name that comes first stands for the file, and it alone is read and shown from then on. Should
    /// two files be taken for one after all (a disk and its copy, number by number), nothing is said of
    /// the other.
    fn once(&mut self, found: &Gathered<'_>) {
        for group in &mut self.groups {
            for (_, names) in by_number(group, found, std::convert::identity) {
                group.extend(as_one(&mut self.other_names, found, &names));
            }
        }
        self.groups.retain(|group| group.len() > 1);
    }

    /// The same for a file that a server has. A share that is mounted twice, or is of this computer, is
    /// another volume each time, but a file has the number that the server gives it. That is not enough to
    /// leave one of them unread, only to have one of two that are alike. It says nothing of two files that
    /// were both found on disks of this computer.
    fn once_on_a_server(&mut self, found: &Gathered<'_>) {
        for group in &mut self.groups {
            for (_, names) in by_number(group, found, |(_, number)| number) {
                let is_on_one = |file: &usize| found.is_on_a_server(*file);
                let (mut names, mut here): (Vec<usize>, Vec<usize>) =
                    names.into_iter().partition(is_on_one);
                here.sort_unstable();
                if !names.is_empty() {
                    names.extend((!here.is_empty()).then(|| here.remove(0)));
                    group.extend(as_one(&mut self.other_names, found, &names));
                }
                group.extend(here);
            }
        }
        self.groups.retain(|group| group.len() > 1);
    }

    /// The files of all the groups in the order they were listed in, which has those of a folder
    /// together: a disk that turns has less way to go.
    fn files(&self) -> Vec<usize> {
        let mut files: Vec<usize> = self.groups.iter().flatten().copied().collect();
        files.sort_unstable();
        files
    }
}

/// Takes the files that have a number out of `group`, those together of whose numbers `itself` makes the
/// same.
fn by_number<T: Eq + Hash>(
    group: &mut Vec<usize>,
    found: &Gathered<'_>,
    itself: impl Fn((VolumeId, FileId)) -> T,
) -> HashMap<T, Vec<usize>> {
    let mut names: HashMap<T, Vec<usize>> = HashMap::with_capacity(group.len());
    group.retain(|&file| match found.files[file].identity {
        Some(identity) => {
            names.entry(itself(identity)).or_default().push(file);
            false
        }
        None => true,
    });
    names
}

/// The one of `names`, all of one file, that stands for it, with the rest noted in `other_names`.
fn as_one(
    other_names: &mut HashMap<usize, usize>,
    found: &Gathered<'_>,
    names: &[usize],
) -> Option<usize> {
    let first = found.first(names)?;
    let known = names.iter().filter_map(|it| other_names.remove(it));
    let more = names.len() - 1 + known.sum::<usize>();
    if more > 0 {
        other_names.insert(first, more);
    }
    Some(first)
}

/// The files that have their key in common with another one.
fn by_key<K: Ord>(keyed: impl Iterator<Item = (K, usize)>) -> Vec<Vec<usize>> {
    let mut keyed: Vec<(K, usize)> = keyed.collect();
    keyed.sort_unstable();
    keyed
        .chunk_by(|one, other| one.0 == other.0)
        .filter(|alike| alike.len() > 1)
        .map(|alike| alike.iter().map(|&(_, file)| file).collect())
        .collect()
}

/// A name to compare by; one that is no text is like none but itself.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Name<'a> {
    Text(String),
    Bytes(&'a OsStr),
}

fn by_name(found: &Gathered<'_>, files: impl Iterator<Item = usize>) -> Vec<Vec<usize>> {
    by_key(files.map(|file| {
        let name = found.name(file);
        let key = match name.to_str() {
            Some(_) => Name::Text(fold_name(name, NameFolding::CaseAndForm)),
            None => Name::Bytes(name),
        };
        (key, file)
    }))
}

fn by_size(found: &Gathered<'_>) -> Vec<Vec<usize>> {
    let files = found.files.iter().enumerate();
    by_key(files.map(|(at, file)| (file.size, at)))
}

/// Finds the files of `found` that are alike, and counts there what could not be told of.
pub(super) fn alike(
    found: &mut Gathered<'_>,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
) -> Result<Alike, Refused> {
    let by = found.ask.by;
    let groups = match by {
        By::Content => by_size(found),
        By::NameAndSize => {
            let of_one_size = by_size(found).into_iter();
            of_one_size
                .flat_map(|files| by_name(found, files.into_iter()))
                .collect()
        }
        By::Name => by_name(found, 0..found.files.len()),
    };
    let mut alike = Alike {
        groups,
        other_names: HashMap::new(),
    };
    alike.once(found);
    if by == By::Content {
        tell_by_content(&mut alike, found, cancel, tell)?;
    } else {
        tell_one_by_number(&mut alike, found, cancel, tell)?;
    }
    if found.media.contains(&Medium::Network) {
        alike.once_on_a_server(found);
    }
    if cancel.is_cancelled() {
        return Err(Refused::Cancelled);
    }
    Ok(alike)
}

/// Asks for the numbers of the files that the lists had none of (Windows), to know two names of one
/// file.
fn tell_one_by_number(
    alike: &mut Alike,
    found: &mut Gathered<'_>,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
) -> Result<(), Refused> {
    let mut to_ask = alike.files();
    to_ask.retain(|&file| found.files[file].identity.is_none());
    if to_ask.is_empty() {
        return Ok(());
    }
    let looking = Looking::new(found, (to_ask.len(), 0), cancel, tell);
    let told = looking.each(&to_ask, |file| {
        let path = found.path(file).ok_or(NO_PATH)?;
        let now = found.now(file, &path);
        looking.done_with(1, 0);
        now
    })?;
    let mut missed = HashSet::new();
    for (file, now) in told {
        match now {
            Ok(now) => found.files[file].take(now),
            Err(miss) => {
                missed.insert(file);
                found.miss(found.path(file), miss);
            }
        }
    }
    for group in &mut alike.groups {
        group.retain(|file| !missed.contains(file));
    }
    alike.once(found);
    Ok(())
}

/// Leaves together, of files of one size, those with the same bytes.
fn tell_by_content(
    alike: &mut Alike,
    found: &mut Gathered<'_>,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
) -> Result<(), Refused> {
    let to_read = alike.files();
    if to_read.is_empty() {
        return Ok(());
    }
    let bytes = |found: &Gathered<'_>, files: &[usize], from: u64| -> u64 {
        let sizes = files.iter().map(|&file| found.files[file].size - from);
        sizes.fold(0, u64::saturating_add)
    };
    let of = (to_read.len(), bytes(found, &to_read, 0));
    let looking = Looking::new(found, of, cancel, tell);
    let heads = looking.each(&to_read, |file| looking.head(found, file))?;
    let mut hashes = Vec::with_capacity(heads.len());
    for (file, head) in heads {
        hashes.push((
            file,
            head.map(|(hash, now)| {
                if let Some(now) = now {
                    found.files[file].take(now);
                }
                hash
            }),
        ));
    }
    alike.groups = by_hash(found, hashes);
    // By now the numbers are known that the lists had not.
    alike.once(found);
    let is_read = |group: &Vec<usize>| found.files[group[0]].size <= HEAD;
    let (read, longer) = std::mem::take(&mut alike.groups)
        .into_iter()
        .partition(is_read);
    alike.groups = longer;
    let to_read = alike.files();
    looking.left_are(to_read.len(), bytes(found, &to_read, HEAD));
    let hashes = looking.each(&to_read, |file| looking.whole(found, file))?;
    alike.groups = by_hash(found, hashes);
    alike.groups.extend(read);
    Ok(())
}

/// The groups that the `hashes` tell. What has none is counted for it, and in no group.
fn by_hash(
    found: &mut Gathered<'_>,
    hashes: Vec<(usize, Result<Digest, Miss>)>,
) -> Vec<Vec<usize>> {
    let mut read = Vec::with_capacity(hashes.len());
    for (file, hash) in hashes {
        match hash {
            Ok(hash) => read.push(((found.files[file].size, hash), file)),
            Err(miss) => found.miss(found.path(file), miss),
        }
    }
    by_key(read.into_iter())
}

const NO_PATH: Miss = Miss::Unread(ErrorKind::InvalidPath);

/// Looking at files one by one, and telling how far that is.
struct Looking<'a> {
    cancel: &'a CancelToken,
    tell: &'a (dyn Fn(Stage) + Sync),
    /// How many files are looked at at the same time.
    at_once: usize,
    /// All the files and their bytes.
    of: (u64, u64),
    files: AtomicU64,
    bytes: AtomicU64,
    told: Mutex<Instant>,
}

fn many(files: usize) -> u64 {
    u64::try_from(files).unwrap_or(u64::MAX)
}

impl<'a> Looking<'a> {
    fn new(
        found: &Gathered<'_>,
        (files, bytes): (usize, u64),
        cancel: &'a CancelToken,
        tell: &'a (dyn Fn(Stage) + Sync),
    ) -> Looking<'a> {
        let looking = Looking {
            cancel,
            tell,
            at_once: at_once(&found.media),
            of: (many(files), bytes),
            files: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            told: Mutex::new(Instant::now()),
        };
        looking.say();
        looking
    }

    fn say(&self) {
        (self.tell)(Stage::Comparing {
            files: self.files.load(Ordering::Relaxed),
            of: self.of.0,
            bytes: self.bytes.load(Ordering::Relaxed),
            of_bytes: self.of.1,
        });
    }

    fn done_with(&self, files: u64, bytes: u64) {
        self.files.fetch_add(files, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        // Another reader is just telling it: one of them is enough.
        let Ok(mut told) = self.told.try_lock() else {
            return;
        };
        if told.elapsed() >= TOLD_EVERY {
            *told = Instant::now();
            self.say();
        }
    }

    /// Only so much is left: the rest need not be read.
    fn left_are(&self, files: usize, bytes: u64) {
        let (of, of_bytes) = self.of;
        let (files, bytes) = (
            of.saturating_sub(many(files)),
            of_bytes.saturating_sub(bytes),
        );
        self.files.store(files, Ordering::Relaxed);
        self.bytes.store(bytes, Ordering::Relaxed);
    }

    /// What `look` tells of each of `files`.
    fn each<T: Send>(
        &self,
        files: &[usize],
        look: impl Fn(usize) -> T + Sync,
    ) -> Result<Vec<(usize, T)>, Refused> {
        let next = AtomicUsize::new(0);
        let run = || {
            let mut told = Vec::new();
            while let Some(&file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                if self.cancel.is_cancelled() {
                    break;
                }
                told.push((file, look(file)));
            }
            told
        };
        let told = std::thread::scope(|scope| {
            let threads = self.at_once.min(files.len());
            let lookers: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
            let ends = lookers.into_iter().map(|looker| {
                looker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            });
            ends.flatten().collect()
        });
        if self.cancel.is_cancelled() {
            return Err(Refused::Cancelled);
        }
        Ok(told)
    }

    /// The hash of the first bytes of a file, and what the disk says of it now when the list had no
    /// number for it.
    fn head(&self, found: &Gathered<'_>, at: usize) -> Result<(Digest, Option<Now>), Miss> {
        let file = &found.files[at];
        let read = || {
            let path = found.path(at).ok_or(NO_PATH)?;
            let now = match file.identity {
                Some(_) => None,
                None => Some(found.now(at, &path)?),
            };
            let modified = now.map_or(file.modified, |now| now.modified);
            let hash = self.read(found, &path, (file.size, modified), HEAD, &mut |_| {})?;
            Ok((hash, now))
        };
        let head = read();
        self.done_with(u64::from(file.size <= HEAD), file.size.min(HEAD));
        head
    }

    /// The hash of all of a file whose first bytes were read before.
    fn whole(&self, found: &Gathered<'_>, at: usize) -> Result<Digest, Miss> {
        let file = &found.files[at];
        let mut before = HEAD;
        let mut passed = |so_far: u64| {
            self.done_with(0, so_far.saturating_sub(before));
            before = before.max(so_far);
        };
        let path = found.path(at).ok_or(NO_PATH);
        let hash = path.and_then(|path| {
            let is = (file.size, file.modified);
            self.read(found, &path, is, u64::MAX, &mut passed)
        });
        // One that could not be read to its end is done with too.
        passed(file.size);
        self.done_with(1, 0);
        hash
    }

    /// The hash of the first `most` bytes of the file at `path`, or of all when it has no more. It is of
    /// the file that `is` tells the size and the time of, and of no other.
    fn read(
        &self,
        found: &Gathered<'_>,
        path: &VPath,
        is: (u64, Option<SystemTime>),
        most: u64,
        passed: &mut dyn FnMut(u64),
    ) -> Result<Digest, Miss> {
        let unread = |error: Error| Miss::Unread(error.kind());
        let mut stream = found.disk.open_read(path).map_err(unread)?;
        let mut hasher = blake3::Hasher::new();
        let mut block = vec![0; BLOCK.min(usize::try_from(most).unwrap_or(BLOCK))];
        let mut read = 0;
        // To the end of the file, and not only as far as it should go.
        while read < most && read <= is.0 {
            if self.cancel.is_cancelled() {
                return Err(Miss::Unread(ErrorKind::Cancelled));
            }
            let room = usize::try_from(most - read)
                .unwrap_or(BLOCK)
                .min(block.len());
            match stream.read(&mut block[..room]) {
                Ok(0) => break,
                Ok(new) => {
                    hasher.update(&block[..new]);
                    read += many(new);
                    passed(read.min(is.0));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(unread(Error::io("read", path.clone(), error))),
            }
        }
        let now = if let Some(now) = stream.size_and_time().map_err(unread)? {
            now
        } else {
            let now = found.disk.stat(path).map_err(unread)?;
            (now.size, now.modified)
        };
        if now != is || read != is.0.min(most) {
            return Err(Miss::Changing);
        }
        Ok(*hasher.finalize().as_bytes())
    }
}
