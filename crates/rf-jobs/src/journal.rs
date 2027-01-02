//! The job journal (REL-02): what the journaled jobs were asked to do and how far they got, so
//! that a job cut off by a crash or a power loss is found again on the next start and the
//! temporary files it left behind are removed.
//!
//! The journal is the file [`JOURNAL_FILE`] in the folder the engine is given (the app's data
//! folder). One thread writes it, in the order the records reach it, and only ever appends:
//! each record opens the file, writes its whole line with one `write_all` and closes the file
//! again, so no handle stays open between records. A durable record is also flushed to the
//! disk before its writer goes on. On the next start, recovery reads the file, finds the jobs
//! that were submitted and never finished, and replaces the file with only their records
//! (compaction).
//!
//! # Format
//!
//! Each line is `{"v":1,"rec":<record>}` and a `\n`: the format number and the serde JSON of
//! one record, with the job's [`JobSpec`] and everything in it, the undo records of undo jobs
//! ([`UndoRecord`](crate::UndoRecord)) included. A line that does not parse, as the torn last
//! line of a crash, and a line of another format number are skipped, so a crash costs at most
//! the record it cut off; the next record written after a torn line starts a line of its own.
//!
//! Every type in a record is part of the format, and the test `format_1_is_pinned` holds it
//! byte for byte. A new field gets `#[serde(default)]`, with a default that means what builds
//! without the field did, so that older lines still parse; a build that does not know the
//! field ignores it when it reads the line, and its compaction keeps the line as it was
//! written. A new enum variant needs no new format number. A build that does not know it skips
//! the line, except a `Finished` line, which still ends its job whatever its outcome says, so
//! that a new outcome does not bring a finished job back. Its compaction keeps only the lines
//! it can read, so it drops a line with an unknown variant even of a job it knows (a new kind
//! of record, or a `TempDir` with a new kind of path): a newer build that comes back to the
//! journal does not find that line again. A build that cannot read a job's `Submitted` line
//! does not know the job: its compaction drops every line of that job, the `TempDir` lines
//! included. That is safe, but the temporary files those lines point to are then never
//! removed. Any other change of shape (a field or a variant renamed or removed, a field's type
//! changed, a new field that a job must not run without) takes a new format number, so that
//! builds skip the lines of the other number instead of misreading them.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::SystemTime;

use rf_core::{EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{CancelToken, Vfs};
use serde::{Deserialize, Serialize};

use crate::engine::spawn_thread;
use crate::exec::{ROOM_DEPTH, clear_room, taken_back};
use crate::id::JobId;
use crate::naming::temp_job;
use crate::report::Outcome;
use crate::spec::{
    FolderNames, JobSpec, KnownVolume, NewName, Partial, Resumes, Ring, TransferItem, Unswept,
};
use crate::undo::UndoRecord;

/// The name of the journal file in the folder it is kept in.
pub const JOURNAL_FILE: &str = "jobs.journal";

/// The name compaction writes the new journal under, next to the old one, before the rename.
pub(crate) const COMPACTED_FILE: &str = "jobs.journal.tmp";

/// The format number every line carries as `v`; see the module doc for when it changes.
const FORMAT: u32 = 1;

#[cfg(test)]
thread_local! {
    /// In tests, a hold for the journal thread that [`JournalHandle::spawn`] starts next on
    /// this thread, as for a disk slow to answer: each record it is sent waits for a message
    /// here, or for the sender to be dropped, before it is written.
    pub(crate) static HELD_RECORDS: std::cell::Cell<Option<mpsc::Receiver<()>>> =
        const { std::cell::Cell::new(None) };
}

/// A job the journal says was submitted and never finished: the app ended, or crashed, while
/// the job was queued or running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncompleteJob {
    /// The job's ID, as it was submitted. Its temporary files carry it in their names.
    pub id: JobId,
    /// What the job was asked to do.
    pub spec: JobSpec,
    /// When the job was submitted.
    pub submitted: SystemTime,
    /// Whether a worker had taken the job up. One that had not has changed nothing.
    pub started: bool,
    /// The folders the job made temporary files in, in the order it first did.
    pub temp_dirs: Vec<VPath>,
    /// The numbered names a transfer chose, each with the source it was for; or the sources of which
    /// files of another kind were made, each with the last of those.
    pub named: Vec<TransferItem>,
    /// The large files a transfer was in the middle of, as they were noted last; those of the runs
    /// before it that it had not got to are among them.
    pub partials: Vec<Partial>,
    /// The volumes a transfer worked on.
    pub places: Vec<KnownVolume>,
    /// The names that a job that joins their letters was about to give, in that order.
    pub given: Vec<FolderNames>,
    /// The rings of a job that gives many names, as they were noted last.
    pub rings: Vec<Ring>,
    /// The items that a job that gives many names did not find.
    pub gone: Vec<VPath>,
    /// The folders of `temp_dirs` that could not be cleared of what the job left there: their drive is not
    /// there, or something holds a file.
    pub unswept: Vec<VPath>,
}

impl IncompleteJob {
    /// The job `id` of `spec`, of which nothing more is known.
    fn submitted(id: JobId, spec: &JobSpec, submitted: SystemTime) -> IncompleteJob {
        IncompleteJob {
            id,
            spec: spec.clone(),
            submitted,
            started: false,
            temp_dirs: Vec::new(),
            named: Vec::new(),
            partials: spec.left(),
            places: Vec::new(),
            given: Vec::new(),
            rings: Vec::new(),
            gone: Vec::new(),
            unswept: Vec::new(),
        }
    }

    /// Takes what `record` says of the job. `noted` has where each ring that a record named is among those
    /// of its job.
    fn note(&mut self, record: &Record, noted: &mut HashMap<(JobId, String), usize>) {
        match record {
            Record::Started { .. } => self.started = true,
            Record::Gone { items, .. } => self.gone.extend(items.iter().cloned()),
            Record::TempDir { dir, .. } if !self.temp_dirs.contains(dir) => {
                self.temp_dirs.push(dir.clone());
            }
            Record::Named { source, target, .. } => self.named.push(TransferItem {
                source: source.clone(),
                target: target.clone(),
            }),
            Record::Partial { partial, .. } => {
                self.partials.retain(|noted| noted.temp != partial.temp);
                self.partials.push(partial.clone());
            }
            Record::Places { places, .. } => self.places.clone_from(places),
            Record::Names { names, .. } => self.given.clone_from(names),
            Record::Rings { rings, .. } => {
                for ring in rings {
                    let known = noted
                        .entry((self.id, ring.aside.clone()))
                        .or_insert(self.rings.len());
                    if let Some(noted) = self.rings.get_mut(*known) {
                        noted.clone_from(ring);
                    } else {
                        self.rings.push(ring.clone());
                    }
                }
            }
            _ => {}
        }
    }

    /// The rings of this run and of the ones before it.
    pub(crate) fn all_rings(&self) -> Vec<Ring> {
        let mut rings = self.spec.rings_left();
        rings.extend(self.rings.iter().cloned());
        rings
    }

    /// Whether the job had done all it was asked to when it was cut off, as far as the journal tells: there
    /// is nothing to run it again for.
    pub(crate) fn has_done_all(&self) -> bool {
        matches!(self.clone().rest(), JobSpec::Convert(rest) if rest.sources.is_empty())
    }

    /// What to submit to do the rest of the job: what it was asked to do, with what is known of this
    /// run and of the ones before it. A job that no worker had taken up is only asked for again.
    pub fn rest(self) -> JobSpec {
        if !self.started {
            return self.spec;
        }
        match self.spec.resumed() {
            JobSpec::Transfer(mut spec) => {
                let mut before = spec.resumes.take().unwrap_or_else(|| {
                    Box::new(Resumes {
                        since: self.submitted,
                        named: Vec::new(),
                        partials: Vec::new(),
                        places: Vec::new(),
                        unswept: Vec::new(),
                    })
                });
                before.named.extend(self.named);
                before.partials = self.partials;
                for place in self.places {
                    if !before.places.contains(&place) {
                        before.places.push(place);
                    }
                }
                if !self.unswept.is_empty() {
                    before.unswept.push(Unswept {
                        job: self.id,
                        folders: self.unswept,
                    });
                }
                spec.resumes = Some(before);
                JobSpec::Transfer(spec)
            }
            JobSpec::ComposeNames {
                items,
                inside,
                mut given,
            } => {
                given.extend(self.given);
                JobSpec::ComposeNames {
                    items,
                    inside,
                    given,
                }
            }
            JobSpec::RenameMany { items, before } => {
                many_names(items, before.unwrap_or_default(), self.rings, &self.gone)
            }
            JobSpec::Convert(mut spec) => {
                let made: HashSet<_> = self.named.iter().map(|item| &item.source).collect();
                let is_whole = spec.together && !made.is_empty();
                spec.sources
                    .retain(|source| !is_whole && !made.contains(source));
                JobSpec::Convert(spec)
            }
            // An undo has no place for them, nor does it look for what is done already.
            JobSpec::Undo(UndoRecord::RenamedMany { items }) => {
                many_names(taken_back(&items), Vec::new(), self.rings, &self.gone)
            }
            other => other,
        }
    }
}

/// What gives `items` their names once runs of the job were cut off that left the rings `before` and
/// `rings`. Those that were `gone` are left out: what has the name of one now is another item.
fn many_names(
    items: Vec<NewName>,
    mut before: Vec<Ring>,
    rings: Vec<Ring>,
    gone: &[VPath],
) -> JobSpec {
    let gone: HashSet<_> = gone.iter().collect();
    let there = items.into_iter().filter(|item| !gone.contains(&item.path));
    before.extend(rings);
    JobSpec::RenameMany {
        items: there.collect(),
        before: Some(before),
    }
}

/// One record of the journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Record {
    /// The job was queued.
    Submitted {
        job: JobId,
        spec: JobSpec,
        at: SystemTime,
    },
    /// A worker took the job up.
    Started { job: JobId },
    /// The job is about to make its first temporary file in the folder `dir`. It is written
    /// durably before that file is made.
    TempDir { job: JobId, dir: VPath },
    /// The transfer is about to put `source` at `target`, a numbered name it chose; or what was made of
    /// `source` as a file of another kind has its place, the last of it at `target`.
    Named {
        job: JobId,
        source: VPath,
        target: VPath,
    },
    /// The transfer is in the middle of a large file and has got as far as `partial` says. A later
    /// note of the same temporary file takes the place of an earlier one.
    Partial { job: JobId, partial: Partial },
    /// The transfer works on `places`, as far as they will still be known by that later.
    Places {
        job: JobId,
        places: Vec<KnownVolume>,
    },
    /// The job is about to join the letters of `names`, in that order. It is written durably before
    /// the first of them.
    Names { job: JobId, names: Vec<FolderNames> },
    /// The first items of `rings` are about to step aside, or have done so, or their names are about to be
    /// given back: each ring says which way it goes. A later note of a ring takes the place of an earlier
    /// one. It is written durably before anything goes that way.
    Rings { job: JobId, rings: Vec<Ring> },
    /// The job did not find `items`, which were to get names. It is written durably before any other gets
    /// one, for that may be the name of one of these.
    Gone { job: JobId, items: Vec<VPath> },
    /// The job is not to run again, but the first items of its rings may still be aside, or a file of its
    /// own under a temporary name: it is over once each item has a name of its own and those files are
    /// gone.
    LetGo { job: JobId },
    /// The job ended with `outcome`, or with `None` when the user dismissed it from the list of
    /// recovered jobs.
    Finished {
        job: JobId,
        outcome: Option<Outcome>,
    },
}

impl Record {
    /// The job the record is about.
    fn job(&self) -> JobId {
        match self {
            Record::Submitted { job, .. }
            | Record::Started { job }
            | Record::TempDir { job, .. }
            | Record::Named { job, .. }
            | Record::Partial { job, .. }
            | Record::Places { job, .. }
            | Record::Names { job, .. }
            | Record::Rings { job, .. }
            | Record::Gone { job, .. }
            | Record::LetGo { job }
            | Record::Finished { job, .. } => *job,
        }
    }
}

/// One line of the journal: the format number and the record.
#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    rec: Record,
}

/// The line of `record`, `\n` included.
fn encode(record: Record) -> serde_json::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(&Line {
        v: FORMAT,
        rec: record,
    })?;
    line.push(b'\n');
    Ok(line)
}

/// The record of one line (without its `\n`), or `None` for a line that does not parse or is
/// of another format.
fn decode(line: &[u8]) -> Option<Record> {
    let line: Line = serde_json::from_slice(line).ok()?;
    (line.v == FORMAT).then_some(line.rec)
}

/// The job of a `Finished` line of this format that [`decode`] cannot read, such as one with an
/// outcome a newer build added: whatever the outcome, the job ended. `None` for any other line.
fn finished_job(line: &[u8]) -> Option<JobId> {
    /// A line read for its `Finished` record's job only; other fields are ignored.
    #[derive(Deserialize)]
    struct FinishedLine {
        v: u32,
        rec: FinishedRecord,
    }
    #[derive(Deserialize)]
    enum FinishedRecord {
        Finished { job: JobId },
    }
    let line: FinishedLine = serde_json::from_slice(line).ok()?;
    let FinishedRecord::Finished { job } = line.rec;
    (line.v == FORMAT).then_some(job)
}

/// The error of a journal step that failed with `error` on `path`.
fn journal_error(path: &Path, error: io::Error) -> Error {
    match VPath::local(path) {
        Ok(path) => Error::io("journal", path, error),
        Err(error) => error.into(),
    }
}

/// What [`recover`] found in the journal.
#[derive(Debug)]
pub(crate) struct Recovered {
    /// The jobs that were submitted and never finished, in the order they were submitted.
    pub jobs: Vec<IncompleteJob>,
    /// Those of them that are not to run again ([`Record::LetGo`]).
    pub let_go: Vec<IncompleteJob>,
    /// Why the journal could not be compacted, if it could not, or why a compacted file put in
    /// its place could not be made durable. The jobs are found all the same, and the journal
    /// on the disk still holds every record of them: the old journal stays until the compacted
    /// one is renamed over it, and when only the flush after that rename fails, the old and the
    /// new journal both hold them, whichever a crash leaves.
    pub compaction: Option<Error>,
}

/// The jobs the journal in the folder `dir` holds that were submitted and never finished, in
/// the order they were submitted. The journal then keeps only their records.
///
/// No journal file is no job, and nothing is made then. A line that does not parse (the torn
/// last line of a crash) or is of another format is skipped; a `Finished` line this build
/// cannot read in full still ends its job. The lines of the jobs found are written, as they
/// were, to `jobs.journal.tmp`, flushed to the disk and renamed over the journal, and the
/// rename is made durable too, so that a crash leaves the old journal or the new one, never a
/// mix; with no job left the journal is empty. A journal that would not change is left as it
/// is.
///
/// Only a journal that cannot be read fails it. A compaction that fails (a full disk, a file
/// another program holds, something in the way of `jobs.journal.tmp`) gives the jobs all the
/// same, with the error in [`Recovered::compaction`], so that their temporary files can still
/// be removed.
///
/// A record appended while this runs can be lost with the old file, so it runs before the
/// journal thread writes anything: the engine runs it as that thread's `on_start`.
pub(crate) fn recover(dir: &Path) -> rf_core::Result<Recovered> {
    let path = dir.join(JOURNAL_FILE);
    let Some((content, promoted)) = read_journal(dir, &path)? else {
        return Ok(Recovered {
            jobs: Vec::new(),
            let_go: Vec::new(),
            compaction: None,
        });
    };
    let mut records: Vec<(&[u8], Record)> = Vec::new();
    let mut finished = HashSet::new();
    // Split at bytes, not as text: a line torn inside a character is not UTF-8.
    for line in content.split(|&byte| byte == b'\n') {
        match decode(line) {
            Some(record) => {
                if let Record::Finished { job, .. } = record {
                    finished.insert(job);
                }
                records.push((line, record));
            }
            None => finished.extend(finished_job(line)),
        }
    }
    let mut jobs = Vec::new();
    let mut index = HashMap::new();
    for (_, record) in &records {
        let Record::Submitted { job, spec, at } = record else {
            continue;
        };
        if finished.contains(job) || index.contains_key(job) {
            continue;
        }
        index.insert(*job, jobs.len());
        jobs.push(IncompleteJob::submitted(*job, spec, *at));
    }
    let mut let_go = HashSet::new();
    let last = last_notes(&records);
    let mut kept = Vec::new();
    let mut noted = HashMap::new();
    for (number, (line, record)) in records.iter().enumerate() {
        let Some(&at) = index.get(&record.job()) else {
            continue;
        };
        match record {
            Record::Partial { partial, .. } if last.get(&partial.temp) != Some(&number) => continue,
            Record::LetGo { job } => {
                let_go.insert(*job);
            }
            _ => jobs[at].note(record, &mut noted),
        }
        kept.extend_from_slice(line);
        kept.push(b'\n');
    }
    let compaction = if kept != content {
        // Its flush after the rename makes a promoted journal's rename durable too.
        compact(dir, &path, &kept).err()
    } else if promoted {
        // Durable before the journal thread appends to it under its new name.
        sync_entry(dir, &path)
            .map_err(|error| journal_error(&path, error))
            .err()
    } else {
        None
    };
    let (let_go, jobs) = jobs.into_iter().partition(|job| let_go.contains(&job.id));
    Ok(Recovered {
        jobs,
        let_go,
        compaction,
    })
}

/// The number of the last of `records` that notes how far each temporary file is.
fn last_notes<'a>(records: &'a [(&[u8], Record)]) -> HashMap<&'a VPath, usize> {
    let mut last = HashMap::new();
    for (number, (_, record)) in records.iter().enumerate() {
        if let Record::Partial { partial, .. } = record {
            last.insert(&partial.temp, number);
        }
    }
    last
}

/// The content of the journal `path` in the folder `dir`, or `None` when there is none, and
/// whether it was a compacted file this call renamed into place (its rename is not durable
/// yet).
///
/// A file system whose rename over a file deletes the old file before it renames the new one
/// (FAT, exFAT) can lose the journal to a crash in the middle of a compaction and leave only
/// the compacted file. That file is complete, since it is renamed only after it is flushed, so
/// a compacted file found without a journal is renamed into place first and read. A folder or
/// a link of that name is not.
fn read_journal(dir: &Path, path: &Path) -> rf_core::Result<Option<(Vec<u8>, bool)>> {
    match fs::read(path) {
        Ok(content) => return Ok(Some((content, false))),
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(journal_error(path, error));
        }
        Err(_) => {}
    }
    let compacted = dir.join(COMPACTED_FILE);
    if !fs::symlink_metadata(&compacted).is_ok_and(|meta| meta.is_file()) {
        return Ok(None);
    }
    // A crash before this rename is on the disk leaves the same state, which the next recovery
    // puts right in the same way; `recover` makes it durable before anything is appended.
    fs::rename(&compacted, path).map_err(|error| journal_error(path, error))?;
    fs::read(path)
        .map(|content| Some((content, true)))
        .map_err(|error| journal_error(path, error))
}

/// Replaces the journal `path` in the folder `dir` with `content`, as [`recover`] describes.
fn compact(dir: &Path, path: &Path, content: &[u8]) -> rf_core::Result<()> {
    let tmp = dir.join(COMPACTED_FILE);
    let written = File::create(&tmp).and_then(|mut file| {
        file.write_all(content)?;
        rf_platform::sync_file(&file)
    });
    if let Err(error) = written {
        // `remove_file` never removes a folder that might be in the way.
        let _ = fs::remove_file(&tmp);
        return Err(journal_error(&tmp, error));
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(journal_error(path, error));
    }
    sync_entry(dir, path).map_err(|error| journal_error(path, error))
}

/// Makes the entry of the file `file` in its folder `dir` durable, after the file was renamed
/// into the folder or made there.
///
/// On Unix that is a flush of the folder (`rf_platform::sync_dir`, which takes a file system
/// that cannot flush a folder as being as durable as it gets).
#[cfg(unix)]
fn sync_entry(dir: &Path, file: &Path) -> io::Result<()> {
    let _ = file;
    rf_platform::sync_dir(dir)
}

/// Makes the entry of the file `file` in its folder `dir` durable, after the file was renamed
/// into the folder or made there.
///
/// On Windows NTFS writes its log of the change lazily, so a power loss soon after could undo
/// it. Flushing the file itself (`FlushFileBuffers`, which needs write access) commits that
/// log, the change included.
#[cfg(windows)]
fn sync_entry(dir: &Path, file: &Path) -> io::Result<()> {
    let _ = dir;
    rf_platform::sync_file(&OpenOptions::new().write(true).open(file)?)
}

/// Removes what `job` left in the folders `dirs`: each file or link there whose name is a
/// temporary name of this job ([`temp_job`]), with `Provider::delete_leaf`, and nothing else.
/// A folder stays whatever its name, but for one of a job that works in folders of its own (`rooms`),
/// which goes with what is in it; and so does every item of another job or of the user.
/// Returns how many items it removed, and the folders that could not be listed or in which an item could
/// not be removed. One on a server that nobody is connected to is among these without being asked
/// about: this connects to nothing. A large file the job was in the middle of (one of `partials`) is
/// skipped: it is gone on with, or goes when the job is dismissed.
pub(crate) fn remove_orphans(
    vfs: &Vfs,
    job: JobId,
    dirs: &[VPath],
    partials: &[Partial],
    rooms: bool,
) -> (usize, Vec<VPath>) {
    let mut removed = 0;
    let mut unswept = Vec::new();
    for dir in dirs {
        let Ok(provider) = vfs.provider(dir) else {
            unswept.push(dir.clone());
            continue;
        };
        if !provider.is_at_hand(dir) {
            unswept.push(dir.clone());
            continue;
        }
        let mut stays = false;
        let mut entries = Vec::new();
        let listed = provider.list(dir, &CancelToken::new(), &mut |batch| {
            entries.extend(batch);
        });
        if listed.is_err() {
            unswept.push(dir.clone());
            continue;
        }
        for entry in entries {
            let is_dir = entry.kind == EntryKind::Dir;
            if (is_dir && !rooms) || temp_job(&entry.name) != Some(job) {
                continue;
            }
            let Ok(path) = dir.join(&entry.name) else {
                continue;
            };
            if partials.iter().any(|partial| partial.temp == path) {
                continue;
            }
            let gone = if is_dir {
                clear_room(&*provider, &path, ROOM_DEPTH)
            } else {
                provider.delete_leaf(&path)
            };
            match gone {
                Ok(()) => removed += 1,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => stays = true,
            }
            // The next one would only wait for the server again.
            if stays && !provider.is_at_hand(dir) {
                break;
            }
        }
        if stays {
            unswept.push(dir.clone());
        }
    }
    (removed, unswept)
}

/// A way to the journal thread. Clones share the thread.
#[derive(Clone, Debug)]
pub(crate) struct JournalHandle {
    /// `None` for a handle that writes nothing.
    queue: Option<Queue>,
}

/// The queue of a journal thread, the thread, and the file it writes.
#[derive(Clone, Debug)]
struct Queue {
    sender: Sender<Message>,
    thread: ThreadId,
    file: PathBuf,
}

/// What the journal thread is asked to do.
enum Message {
    /// Writes `record`. With `done`, flushes it to the disk and sends there how that went.
    Write {
        record: Record,
        done: Option<Sender<rf_core::Result<()>>>,
    },
    /// Ends the thread once everything queued before is written.
    Stop,
}

impl JournalHandle {
    /// A handle whose records all go nowhere, for a job or an engine without a journal.
    pub(crate) fn disabled() -> JournalHandle {
        JournalHandle { queue: None }
    }

    /// Starts the `rf-jobs-journal` thread for the journal in the folder `dir`. The thread runs
    /// `on_start` first (the engine's recovery) and then writes the records it is sent, in the
    /// order they were sent, until [`shutdown`](Self::shutdown). The folder is made with the
    /// first record that finds it missing. Every record that cannot be written is passed to
    /// `on_error`, on the thread; a failure is `Error::io("journal", file, …)`.
    ///
    /// Records sent while `on_start` runs wait for it, and so do the writers of durable ones.
    /// `on_start` and `on_error` may [`append`](Self::append), but a durable record from them
    /// would have the thread wait for itself, so [`append_durable`](Self::append_durable)
    /// refuses it there.
    ///
    /// Fails with `Error::io("journal", file, …)` when the system cannot start the thread;
    /// `on_start` and `on_error` are then dropped without being called.
    ///
    /// A relative `dir` is made absolute first ([`absolute_dir`]), so that the thread never
    /// depends on the working folder.
    pub(crate) fn spawn(
        dir: PathBuf,
        on_start: Box<dyn FnOnce() + Send>,
        on_error: Box<dyn Fn(&Error) + Send>,
    ) -> rf_core::Result<(JournalHandle, JoinHandle<()>)> {
        let dir = absolute_dir(dir);
        let file = dir.join(JOURNAL_FILE);
        let mut writer = Writer::new(dir);
        let (sender, messages) = mpsc::channel();
        #[cfg(test)]
        let held = HELD_RECORDS.take();
        let thread = spawn_thread("rf-jobs-journal".to_owned(), move || {
            on_start();
            for message in messages {
                let Message::Write { record, done } = message else {
                    break;
                };
                #[cfg(test)]
                if let Some(held) = &held {
                    // A dropped sender lets this record and every later one go.
                    let _ = held.recv();
                }
                let written = writer.write(record, done.is_some());
                if let Err(error) = &written {
                    on_error(error);
                }
                if let Some(done) = done {
                    // A writer that stopped waiting needs no answer.
                    let _ = done.send(written);
                }
            }
        });
        let thread = thread.map_err(|error| {
            let text = format!("the journal thread could not be started: {error}");
            journal_error(&file, io::Error::new(error.kind(), text))
        })?;
        let queue = Queue {
            sender,
            thread: thread.thread().id(),
            file,
        };
        Ok((JournalHandle { queue: Some(queue) }, thread))
    }

    /// Queues `record` and returns at once. A failure to write it goes to the thread's
    /// `on_error`. After [`shutdown`](Self::shutdown) the record is dropped.
    pub(crate) fn append(&self, record: Record) {
        if let Some(queue) = &self.queue {
            // A thread that has ended takes nothing more.
            let _ = queue.sender.send(Message::Write { record, done: None });
        }
    }

    /// Writes `record` and waits until it is flushed to the disk. A failure is returned, and
    /// passed to the thread's `on_error` as well; after [`shutdown`](Self::shutdown) the record
    /// fails without being written. A disabled handle writes nothing and returns `Ok`.
    ///
    /// On the journal thread itself (in `on_start` or `on_error`) the record would wait for
    /// the thread that waits for it: it is not written, and the error's I/O kind is
    /// `io::ErrorKind::Deadlock`. `on_error` is not called for it.
    pub(crate) fn append_durable(&self, record: Record) -> rf_core::Result<()> {
        let Some(queue) = &self.queue else {
            return Ok(());
        };
        if thread::current().id() == queue.thread {
            let deadlock = io::Error::new(
                io::ErrorKind::Deadlock,
                "the journal thread cannot wait for its own durable record",
            );
            return Err(journal_error(&queue.file, deadlock));
        }
        let (done, answer) = mpsc::channel();
        let message = Message::Write {
            record,
            done: Some(done),
        };
        let written = queue
            .sender
            .send(message)
            .ok()
            .and_then(|()| answer.recv().ok());
        written.unwrap_or_else(|| {
            let ended = io::Error::other("the journal thread has ended");
            Err(journal_error(&queue.file, ended))
        })
    }

    /// Lets the journal thread write everything queued so far and end. It does not wait for
    /// that; join the thread to.
    pub(crate) fn shutdown(&self) {
        if let Some(queue) = &self.queue {
            let _ = queue.sender.send(Message::Stop);
        }
    }
}

/// `dir` as an absolute path (`std::path::absolute`), or as it is when it cannot be made one
/// (the working folder is gone). A journal folder given relative to the working folder is
/// taken in the working folder of the time the journal starts: every folder its writer makes
/// and syncs has a real path then, and every error names the file by its full path, where a
/// relative one cannot be named at all (`VPath::local` refuses it).
pub(crate) fn absolute_dir(dir: PathBuf) -> PathBuf {
    std::path::absolute(&dir).unwrap_or(dir)
}

/// The folders whose entries the making of the folder `dir` changes: the folder each missing
/// folder of `dir` (it included) is made in, the lowest first. A relative `dir` (one
/// [`absolute_dir`] could not make absolute) has the empty path as the folder of its first
/// folder, and that path names no folder to sync: it is left out.
fn unsynced_parents(dir: &Path) -> Vec<PathBuf> {
    dir.ancestors()
        .take_while(|folder| !folder.exists())
        .filter_map(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .collect()
}

/// How the journal file ends, as the journal thread finds it before a record.
enum Tail {
    /// There is no file.
    Missing,
    /// The file is empty or its last line is whole.
    Whole,
    /// The last line was cut off, as a crash or a failed write leaves it.
    Torn,
}

/// The journal file as its thread writes it.
struct Writer {
    dir: PathBuf,
    file: PathBuf,
    /// Whether the next record looks at the end of the file first: at the start, and after a
    /// failed write, which may have left a torn line.
    look: bool,
    /// Whether this writer made the file and its entry in the folder is not flushed yet.
    entry_unsynced: bool,
    /// The folders this writer made the journal's folder in, or a missing folder above it:
    /// the entries of the new folders in them are not flushed yet.
    dirs_unsynced: Vec<PathBuf>,
}

impl Writer {
    fn new(dir: PathBuf) -> Writer {
        Writer {
            file: dir.join(JOURNAL_FILE),
            dir,
            look: true,
            entry_unsynced: false,
            dirs_unsynced: Vec::new(),
        }
    }

    /// Makes the journal's folder and the missing folders above it, and notes the folders they
    /// were made in, and the journal file to be made in the new folder, so that the next
    /// durable record makes their entries durable too.
    fn create_dirs(&mut self) -> io::Result<()> {
        let parents = unsynced_parents(&self.dir);
        fs::create_dir_all(&self.dir)?;
        self.dirs_unsynced.extend(parents);
        self.entry_unsynced = true;
        Ok(())
    }

    /// Makes the entries of the folders this writer made durable, after the journal file's
    /// own: each folder they were made in is flushed.
    #[cfg(unix)]
    fn sync_dirs(&mut self) -> io::Result<()> {
        while let Some(parent) = self.dirs_unsynced.last() {
            rf_platform::sync_dir(parent)?;
            self.dirs_unsynced.pop();
        }
        Ok(())
    }

    /// Makes the entries of the folders this writer made durable, after the journal file's
    /// own: the flush of the journal file, made in the newest of them, has committed the log
    /// of NTFS up to it, their entries included.
    #[cfg(windows)]
    fn sync_dirs(&mut self) {
        self.dirs_unsynced.clear();
    }

    /// Appends the line of `record`, and with `durable` flushes it to the disk.
    fn write(&mut self, record: Record, durable: bool) -> rf_core::Result<()> {
        let line = encode(record).map_err(|error| journal_error(&self.file, error.into()))?;
        let written = self.append(&line, durable);
        self.look = written.is_err();
        written.map_err(|error| journal_error(&self.file, error))
    }

    fn append(&mut self, line: &[u8], durable: bool) -> io::Result<()> {
        let mut torn = false;
        if self.look {
            match tail(&self.file)? {
                Tail::Missing => self.entry_unsynced = true,
                Tail::Whole => {}
                Tail::Torn => torn = true,
            }
        }
        let open = |file: &Path| OpenOptions::new().create(true).append(true).open(file);
        let mut file = match open(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.create_dirs()?;
                open(&self.file)?
            }
            opened => opened?,
        };
        if torn {
            // The record starts a line of its own, so that the torn one costs only itself.
            let mut whole = Vec::with_capacity(line.len() + 1);
            whole.push(b'\n');
            whole.extend_from_slice(line);
            file.write_all(&whole)?;
        } else {
            file.write_all(line)?;
        }
        if durable {
            // The whole file, not only its data: on macOS only `F_FULLFSYNC` gets past the
            // drive's own cache.
            rf_platform::sync_file(&file)?;
            drop(file);
            if self.entry_unsynced {
                sync_entry(&self.dir, &self.file)?;
                self.entry_unsynced = false;
            }
            #[cfg(unix)]
            self.sync_dirs()?;
            #[cfg(windows)]
            self.sync_dirs();
        }
        Ok(())
    }
}

/// How the file `path` ends.
fn tail(path: &Path) -> io::Result<Tail> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Tail::Missing),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() == 0 {
        return Ok(Tail::Whole);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(if last[0] == b'\n' {
        Tail::Whole
    } else {
        Tail::Torn
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::naming::temp_name;
    use crate::{DeleteMethod, DeleteSpec, ErrorPolicy};
    use std::ffi::OsString;
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use rf_core::{Error, Scheme};

    use crate::exec::{ExecEnv, execute};
    use crate::resolver::NonInteractive;
    use crate::spec::{
        Alike, ConflictPolicy, CopyOf, CreateKind, DedupeAct, DedupeSpec, DeleteCopiesSpec,
        NewName, SymlinkMode, SyncSpec, TransferItem, TransferMode, TransferOptions, TransferSpec,
        Verify,
    };
    use crate::testkit::{Fault, FaultyProvider, temp_files};
    use crate::undo::{CopiedBy, CreatedItem, MovedItem, SyncedBy, TrashedItem, UndoRecord};
    use rf_platform::LinkKind;
    use rf_sync::{Copy, Delete, Folder, Seen, Work};

    const A: JobId = JobId(1);
    const B: JobId = JobId(2);
    const C: JobId = JobId(3);
    const WAIT: Duration = Duration::from_secs(10);

    fn spec_for(p: &Path) -> JobSpec {
        JobSpec::Delete(DeleteSpec {
            paths: vec![VPath::local(p).unwrap()],
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        })
    }

    fn write(dir: &Path, records: Vec<Record>) {
        let (h, t) = JournalHandle::spawn(
            dir.to_path_buf(),
            Box::new(|| {}),
            Box::new(|e| panic!("{e}")),
        )
        .unwrap();
        for r in records {
            h.append_durable(r).unwrap();
        }
        h.shutdown();
        t.join().unwrap();
    }

    fn lines(dir: &Path) -> usize {
        fs::read_to_string(dir.join(JOURNAL_FILE))
            .unwrap()
            .lines()
            .count()
    }

    fn append_raw(dir: &Path, text: impl AsRef<[u8]>) {
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.join(JOURNAL_FILE))
            .unwrap();
        file.write_all(text.as_ref()).unwrap();
    }

    /// A finished; B started and made a temp file in the journal folder itself.
    fn a_done_b_running() -> (tempfile::TempDir, VPath, SystemTime) {
        let t = tempfile::tempdir().unwrap();
        let d = VPath::local(t.path()).unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        write(
            t.path(),
            vec![
                Record::Submitted {
                    job: A,
                    spec: spec_for(t.path()),
                    at,
                },
                Record::Started { job: A },
                Record::Finished {
                    job: A,
                    outcome: Some(Outcome::Completed),
                },
                Record::Submitted {
                    job: B,
                    spec: spec_for(t.path()),
                    at,
                },
                Record::Started { job: B },
                Record::TempDir {
                    job: B,
                    dir: d.clone(),
                },
            ],
        );
        (t, d, at)
    }

    /// The jobs `recover` finds in `dir`, after a compaction that worked.
    fn jobs(dir: &Path) -> Vec<IncompleteJob> {
        let recovered = recover(dir).unwrap();
        assert!(recovered.compaction.is_none(), "{:?}", recovered.compaction);
        recovered.jobs
    }

    fn ids(dir: &Path) -> Vec<JobId> {
        jobs(dir).iter().map(|j| j.id).collect()
    }

    #[test]
    fn finished_jobs_are_not_recovered() {
        let (t, d, at) = a_done_b_running();
        let want = IncompleteJob {
            id: B,
            spec: spec_for(t.path()),
            submitted: at,
            started: true,
            temp_dirs: vec![d],
            named: Vec::new(),
            partials: Vec::new(),
            places: Vec::new(),
            given: Vec::new(),
            rings: Vec::new(),
            gone: Vec::new(),
            unswept: Vec::new(),
        };
        assert_eq!(jobs(t.path()), [want]);
    }

    #[test]
    fn recovery_compacts_the_file() {
        let (t, _, _) = a_done_b_running();
        let first = jobs(t.path());
        assert_eq!(lines(t.path()), 3);
        assert_eq!(jobs(t.path()), first);
    }

    #[test]
    fn a_torn_last_line_is_ignored() {
        let (t, _, _) = a_done_b_running();
        append_raw(t.path(), r#"{"v":1,"rec":{"Star"#);
        assert_eq!(ids(t.path()), [B]);
    }

    #[test]
    fn a_torn_finished_line_does_not_end_its_job() {
        let (t, _, _) = a_done_b_running();
        // A crash in the middle of B's `Finished`: the job did not end as far as the disk knows.
        append_raw(t.path(), r#"{"v":1,"rec":{"Finished":{"job":2,"outc"#);
        assert_eq!(ids(t.path()), [B]);
        let (t, _, _) = a_done_b_running();
        append_raw(t.path(), r#"{"v":1,"rec":{"Finished":{"job":2"#);
        assert_eq!(ids(t.path()), [B]);
    }

    #[test]
    fn a_durable_record_in_folders_the_journal_made_is_written() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("a").join("b").join("state");
        let (h, thread) =
            JournalHandle::spawn(state.clone(), Box::new(|| {}), Box::new(|e| panic!("{e}")))
                .unwrap();
        h.append_durable(Record::Started { job: A }).unwrap();
        h.append_durable(Record::Started { job: B }).unwrap();
        h.shutdown();
        thread.join().unwrap();
        let want = [Record::Started { job: A }, Record::Started { job: B }];
        assert_eq!(records(&state), want);
    }

    /// Set for [`a_relative_journal_folder_in_the_working_folder`], which this test process
    /// runs in a working folder of its own.
    const IN_OWN_WORKING_FOLDER: &str = "RF_JOBS_TEST_IN_OWN_WORKING_FOLDER";

    /// A journal folder given relative to the working folder, `a/b/state` with no `a`, is made
    /// there, and its durable records are written without an error: no folder of an empty
    /// path is ever synced. The test runs [`a_relative_journal_folder_in_the_working_folder`]
    /// in a new process with a temporary working folder, because the working folder is the
    /// whole process's and the other tests run in parallel.
    #[test]
    fn a_relative_journal_folder_is_made_in_the_working_folder() {
        let t = tempfile::tempdir().unwrap();
        let test = "journal::tests::a_relative_journal_folder_in_the_working_folder";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--include-ignored", "--test-threads=1"])
            .env(IN_OWN_WORKING_FOLDER, "1")
            .current_dir(t.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}");
        let state = t.path().join("a").join("b").join("state");
        let want = [Record::Started { job: A }, Record::Started { job: B }];
        assert_eq!(records(&state), want);
    }

    /// The folders to sync after making a journal folder are those the missing folders are
    /// made in, and never the empty path, even for a relative folder whose first folder is
    /// missing too.
    #[test]
    fn the_folders_to_sync_are_real_ones() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("a").join("b"));
        assert_eq!(
            unsynced_parents(&b.join("state")),
            [b.clone(), a, t.path().to_path_buf()]
        );
        let first = PathBuf::from(format!("rf-jobs-no-such-folder-{}", std::process::id()));
        let relative = first.join("b");
        assert_eq!(unsynced_parents(&relative.join("state")), [relative, first]);
        assert_eq!(unsynced_parents(Path::new("")), Vec::<PathBuf>::new());
        assert_eq!(
            unsynced_parents(&b),
            [t.path().join("a"), t.path().to_path_buf()]
        );
        // A relative journal folder is made absolute, in the working folder.
        let state = std::env::current_dir().unwrap().join("state");
        assert_eq!(absolute_dir(PathBuf::from("state")), state);
        assert_eq!(absolute_dir(state.clone()), state);
    }

    /// Run by [`a_relative_journal_folder_is_made_in_the_working_folder`] only, in a working
    /// folder of its own; anywhere else it does nothing.
    #[test]
    #[ignore = "run by a_relative_journal_folder_is_made_in_the_working_folder"]
    fn a_relative_journal_folder_in_the_working_folder() {
        if std::env::var_os(IN_OWN_WORKING_FOLDER).is_none() {
            return;
        }
        let state = PathBuf::from("a").join("b").join("state");
        let (h, thread) =
            JournalHandle::spawn(state, Box::new(|| {}), Box::new(|e| panic!("{e}"))).unwrap();
        h.append_durable(Record::Started { job: A }).unwrap();
        h.append_durable(Record::Started { job: B }).unwrap();
        h.shutdown();
        thread.join().unwrap();
    }

    #[test]
    fn unknown_versions_are_skipped() {
        let (t, _, _) = a_done_b_running();
        append_raw(t.path(), "{\"v\":2,\"rec\":{}}\n");
        assert_eq!(ids(t.path()), [B]);
    }

    /// A link job a crash cut off is found again with its links, and a build that does not know
    /// the kind of job skips its line and keeps the others (the module doc: a new variant
    /// needs no new format number).
    #[test]
    fn a_link_job_is_recovered_and_a_build_without_it_skips_its_line() {
        let t = tempfile::tempdir().unwrap();
        let d = VPath::local(t.path()).unwrap();
        let spec = JobSpec::MakeLink {
            links: vec![(
                d.join("target").unwrap(),
                d.join("link").unwrap(),
                LinkKind::Symlink,
            )],
        };
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        write(
            t.path(),
            vec![
                Record::Submitted {
                    job: A,
                    spec: spec.clone(),
                    at,
                },
                Record::Started { job: A },
            ],
        );
        let found = jobs(t.path());
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].id, &found[0].spec, found[0].started),
            (A, &spec, true)
        );
        // The line of a kind of job this build does not know is skipped as a torn one is.
        append_raw(
            t.path(),
            "{\"v\":1,\"rec\":{\"Submitted\":{\"job\":9,\"spec\":{\"Teleport\":{}},\"at\":{\"secs_since_epoch\":1,\"nanos_since_epoch\":0}}}}\n",
        );
        assert_eq!(ids(t.path()), [A]);
    }

    /// A job that makes folders is found again as it was asked for, and so is an undo of one, cut off or
    /// not begun: what is done of them they see on the disk.
    #[test]
    fn the_record_reads_back() {
        let t = tempfile::tempdir().unwrap();
        let d = VPath::local(t.path()).unwrap();
        let job = JobSpec::MakeFolders {
            parent: d.clone(),
            names: vec!["01 가은".into(), "a b".into()],
        };
        let at = vec![d.join("01 가은").unwrap(), d.join("a b").unwrap()];
        let undo = JobSpec::Undo(UndoRecord::FoldersMade { at: at.clone() });
        let redo = JobSpec::Undo(UndoRecord::FoldersRemoved { at });
        for spec in [job, undo, redo] {
            let t = tempfile::tempdir().unwrap();
            let submitted = Record::Submitted {
                job: A,
                spec: spec.clone(),
                at: golden_time(),
            };
            write(t.path(), vec![submitted, Record::Started { job: A }]);
            let mut found = jobs(t.path());
            assert_eq!(found.len(), 1);
            let found = found.remove(0);
            assert_eq!((&found.spec, found.started), (&spec, true));
            assert_eq!(found.rest(), spec);
            assert!(spec.can_run_again());
        }
    }

    #[test]
    fn dismissed_jobs_are_gone() {
        let (t, _, _) = a_done_b_running();
        write(
            t.path(),
            vec![Record::Finished {
                job: B,
                outcome: None,
            }],
        );
        assert_eq!(ids(t.path()), Vec::<JobId>::new());
    }

    #[test]
    fn nothing_is_created_before_the_first_record() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        assert_eq!(jobs(&state), Vec::<IncompleteJob>::new());
        assert!(!state.exists());
        let (h, j) =
            JournalHandle::spawn(state.clone(), Box::new(|| {}), Box::new(|e| panic!("{e}")))
                .unwrap();
        h.append(Record::Started { job: A });
        h.shutdown();
        j.join().unwrap();
        assert!(state.join(JOURNAL_FILE).is_file());
    }

    #[test]
    fn orphan_cleanup_removes_only_this_jobs_temps() {
        let t = tempfile::tempdir().unwrap();
        let names: [OsString; 4] = [
            temp_name(B, 0),
            temp_name(B, 1),
            temp_name(A, 0),
            "keep.txt".into(),
        ];
        for name in &names {
            fs::write(t.path().join(name), b"x").unwrap();
        }
        let dir = VPath::local(t.path()).unwrap();
        let job = IncompleteJob {
            id: B,
            spec: spec_for(t.path()),
            submitted: SystemTime::now(),
            started: true,
            temp_dirs: vec![dir],
            named: Vec::new(),
            partials: Vec::new(),
            places: Vec::new(),
            given: Vec::new(),
            rings: Vec::new(),
            gone: Vec::new(),
            unswept: Vec::new(),
        };
        assert_eq!(swept(&job), 2);
        let mut left: Vec<OsString> = fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        left.sort();
        let mut want = vec![names[2].clone(), names[3].clone()];
        want.sort();
        assert_eq!(left, want);
    }

    // Beyond the plan: the shape on disk, robustness of reading and writing, and the
    // executor's records.

    fn v(path: &Path) -> VPath {
        VPath::local(path).unwrap()
    }

    /// The records in the journal in `dir`, every line of format 1.
    fn records(dir: &Path) -> Vec<Record> {
        fs::read(dir.join(JOURNAL_FILE))
            .unwrap()
            .split(|&byte| byte == b'\n')
            .filter_map(decode)
            .collect()
    }

    /// How many items of `job` are removed from its folders.
    fn swept(job: &IncompleteJob) -> usize {
        remove_orphans(
            &Vfs::with_local(),
            job.id,
            &job.temp_dirs,
            &job.partials,
            false,
        )
        .0
    }

    fn incomplete(id: JobId, dir: &Path) -> IncompleteJob {
        IncompleteJob {
            id,
            spec: spec_for(dir),
            submitted: SystemTime::now(),
            started: true,
            temp_dirs: vec![v(dir)],
            named: Vec::new(),
            partials: Vec::new(),
            places: Vec::new(),
            given: Vec::new(),
            rings: Vec::new(),
            gone: Vec::new(),
            unswept: Vec::new(),
        }
    }

    /// A journal thread whose write failures are counted.
    fn counting(dir: PathBuf) -> (JournalHandle, JoinHandle<()>, Arc<AtomicUsize>) {
        let errors = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&errors);
        let (h, t) = JournalHandle::spawn(
            dir,
            Box::new(|| {}),
            Box::new(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .unwrap();
        (h, t, errors)
    }

    fn is_journal_error(error: &Error) -> bool {
        matches!(error, Error::Io { op: "journal", .. })
    }

    /// A source folder `src` with the files `names`, an empty target folder `dst`, and a
    /// copy of the files into `dst`.
    fn copy_fixture(names: &[&str], size: usize) -> (tempfile::TempDir, PathBuf, JobSpec) {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let mut sources = Vec::new();
        for name in names {
            fs::write(src.join(name), vec![7; size]).unwrap();
            sources.push(v(&src.join(name)));
        }
        let spec = TransferSpec::into_dir(
            TransferMode::Copy,
            &sources,
            &v(&dst),
            TransferOptions::default(),
        )
        .unwrap();
        (t, dst, JobSpec::Transfer(spec))
    }

    fn remote(segments: &[&str]) -> VPath {
        VPath::new(Scheme::Remote, "p", segments).unwrap()
    }

    fn golden_time() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::new(1_000_000_000, 500)
    }

    #[cfg(unix)]
    const CREATE_LINE: &str = r#"{"v":1,"rec":{"Submitted":{"job":4,"spec":{"Create":{"parent":"remote://p/d","name":{"Unix":[110,101,119]},"kind":"Dir"}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#;
    #[cfg(windows)]
    const CREATE_LINE: &str = r#"{"v":1,"rec":{"Submitted":{"job":4,"spec":{"Create":{"parent":"remote://p/d","name":{"Windows":[110,101,119]},"kind":"Dir"}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#;

    #[cfg(unix)]
    const MAKE_FOLDERS_LINE: &str = r#"{"v":1,"rec":{"Submitted":{"job":7,"spec":{"MakeFolders":{"parent":"remote://p/d","names":[{"Unix":[97]},{"Unix":[98]}]}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#;
    #[cfg(windows)]
    const MAKE_FOLDERS_LINE: &str = r#"{"v":1,"rec":{"Submitted":{"job":7,"spec":{"MakeFolders":{"parent":"remote://p/d","names":[{"Windows":[97]},{"Windows":[98]}]}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#;

    fn make_folders_golden() -> JobSpec {
        JobSpec::MakeFolders {
            parent: remote(&["d"]),
            names: vec!["a".into(), "b".into()],
        }
    }

    /// The delete of copies of [`golden`], with every field set.
    fn delete_copies_golden() -> JobSpec {
        JobSpec::DeleteCopies(DeleteCopiesSpec {
            copies: vec![CopyOf {
                made: CreatedItem {
                    path: remote(&["d", "a.txt"]),
                    is_dir: false,
                    size: 3,
                    modified: Some(golden_time()),
                    identity: Some((1, 7)),
                },
                original: remote(&["a.txt"]),
            }],
            at: Some(golden_time()),
            resumed: true,
        })
    }

    /// A move with every option set.
    fn transfer_golden() -> JobSpec {
        JobSpec::Transfer(TransferSpec {
            mode: TransferMode::Move,
            items: vec![TransferItem {
                source: remote(&["a.txt"]),
                target: remote(&["d", "a.txt"]),
            }],
            options: TransferOptions {
                conflict: ConflictPolicy::AutoRename,
                errors: ErrorPolicy::Ask,
                symlinks: SymlinkMode::Follow,
                verify: Verify::No,
                compose: false,
            },
            retried: false,
            to_open: false,
            resumes: None,
        })
    }

    /// A link job with a link of the kind that has a name of its own.
    fn make_link_golden() -> JobSpec {
        JobSpec::MakeLink {
            links: vec![(
                remote(&["a.txt"]),
                remote(&["d", "a.txt - 바로 가기.lnk"]),
                LinkKind::Shortcut,
            )],
        }
    }

    /// One record of every kind, one submitted spec of every kind, and the line format 1
    /// writes for each. A file name is stored as the OS gives it (bytes on Unix, UTF-16 units
    /// on Windows), so the lines of what makes an item differ by OS.
    /// A large file that was cut off after `end` bytes.
    fn partial_golden(end: u64) -> Partial {
        Partial {
            source: remote(&["a.txt"]),
            size: 9,
            modified: golden_time(),
            temp: remote(&["d", ".rf-0000000000000001-0.rfpart"]),
            end,
            xxh3: u64::MAX,
        }
    }

    fn place(folder: &str) -> KnownVolume {
        KnownVolume {
            root: remote(&[folder]),
            id: format!("id of {folder}"),
        }
    }

    fn names(folder: &str) -> FolderNames {
        FolderNames {
            folder: remote(&[folder]),
            names: ["a", "b"].map(str::to_owned).to_vec(),
        }
    }

    /// What is written of a transfer that goes on, and that it says nothing of one that does not is
    /// pinned in `format_1_is_pinned`.
    #[test]
    fn what_a_transfer_goes_on_with_is_pinned() {
        pinned(
            &Resumes {
                since: golden_time(),
                named: vec![TransferItem {
                    source: remote(&["a.txt"]),
                    target: remote(&["d", "a (2).txt"]),
                }],
                partials: vec![partial_golden(7)],
                places: vec![place("d")],
                unswept: vec![Unswept {
                    job: JobId(9),
                    folders: vec![remote(&["d"])],
                }],
            },
            r#"{"since":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"named":[{"source":"remote://p/a.txt","target":"remote://p/d/a (2).txt"}],"partials":[{"source":"remote://p/a.txt","size":9,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"temp":"remote://p/d/.rf-0000000000000001-0.rfpart","end":7,"xxh3":18446744073709551615}],"places":[{"root":"remote://p/d","id":"id of d"}],"unswept":[{"job":9,"folders":["remote://p/d"]}]}"#,
        );
    }

    /// The job that joins the letters of names, and a transfer that does. That one that does not says
    /// nothing of it is pinned in `format_1_is_pinned`.
    #[test]
    fn what_joins_the_letters_of_names_is_pinned() {
        pinned(
            &JobSpec::ComposeNames {
                items: vec![remote(&["d"])],
                inside: true,
                given: Vec::new(),
            },
            r#"{"ComposeNames":{"items":["remote://p/d"],"inside":true}}"#,
        );
        pinned(
            &JobSpec::ComposeNames {
                items: vec![remote(&["d"])],
                inside: true,
                given: vec![names("d")],
            },
            r#"{"ComposeNames":{"items":["remote://p/d"],"inside":true,"given":[{"folder":"remote://p/d","names":["a","b"]}]}}"#,
        );
        pinned(
            &TransferOptions {
                compose: true,
                ..TransferOptions::default()
            },
            r#"{"conflict":"Ask","errors":"Continue","symlinks":"CopyLink","compose":true}"#,
        );
    }

    fn ring(aside: &str, forth: bool) -> Ring {
        let names = [("a", "b"), ("b", "a")];
        Ring {
            folder: remote(&["d"]),
            at: remote(&["e"]),
            names: names
                .map(|(old, new)| (old.to_owned(), new.to_owned()))
                .to_vec(),
            aside: aside.to_owned(),
            forth,
        }
    }

    fn many(before: Option<Vec<Ring>>) -> JobSpec {
        JobSpec::RenameMany {
            items: vec![NewName {
                path: remote(&["d", "a"]),
                name: "b".to_owned(),
            }],
            before,
        }
    }

    /// The job that makes two folders alike, and what it knows of each item.
    #[test]
    fn a_sync_is_pinned() {
        let (a, b) = (remote(&["l", "a"]), remote(&["r", "a"]));
        let file = Seen::File {
            size: 3,
            modified: Some(golden_time()),
        };
        let folder = Seen::Folder { items: 2, marks: 3 };
        let deletes = [("b", folder), ("c", Seen::Link { modified: None })];
        let job = JobSpec::Sync(Box::new(SyncSpec {
            left: remote(&["l"]),
            right: remote(&["r"]),
            work: Work {
                folders: vec![Folder {
                    from: remote(&["l", "d"]),
                    to: remote(&["r", "d"]),
                }],
                copies: vec![Copy {
                    from: a,
                    to: b,
                    over: Some(file),
                }],
                deletes: deletes
                    .map(|(name, seen)| Delete {
                        path: remote(&["r", name]),
                        seen,
                    })
                    .to_vec(),
            },
            trash: [false, true],
            errors: ErrorPolicy::Continue,
            verify: Verify::default(),
        }));
        pinned(
            &job,
            r#"{"Sync":{"left":"remote://p/l","right":"remote://p/r","work":{"folders":[{"from":"remote://p/l/d","to":"remote://p/r/d"}],"copies":[{"from":"remote://p/l/a","to":"remote://p/r/a","over":{"File":{"size":3,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}],"deletes":[{"path":"remote://p/r/b","seen":{"Folder":{"items":2,"marks":3}}},{"path":"remote://p/r/c","seen":{"Link":{"modified":null}}}]},"trash":[false,true],"errors":"Continue","verify":"No"}}"#,
        );
    }

    /// The job that leaves one of the files alike, one that goes on with it, and both that it does.
    #[test]
    fn a_job_of_files_alike_is_pinned() {
        let found = |name: &str, identity| CreatedItem {
            path: remote(&["d", name]),
            is_dir: false,
            size: 3,
            modified: Some(golden_time()),
            identity,
        };
        let spec = DedupeSpec {
            alike: vec![Alike {
                keep: found("a", Some((7, 9))),
                go: vec![found("b", None)],
            }],
            act: DedupeAct::Trash,
            errors: ErrorPolicy::Ask,
            resumed: false,
        };
        let json = |act: &str, resumed: &str| {
            let alike = r#"[{"keep":{"path":"remote://p/d/a","is_dir":false,"size":3,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"identity":[7,9]},"go":[{"path":"remote://p/d/b","is_dir":false,"size":3,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"identity":null}]}]"#;
            format!(r#"{{"Dedupe":{{"alike":{alike},"act":"{act}","errors":"Ask"{resumed}}}}}"#)
        };
        let job = JobSpec::Dedupe(Box::new(spec.clone()));
        pinned(&job, &json("Trash", ""));
        pinned(&job.resumed(), &json("Trash", r#","resumed":true"#));
        let links = DedupeSpec {
            act: DedupeAct::Link,
            ..spec
        };
        pinned(&JobSpec::Dedupe(Box::new(links)), &json("Link", ""));
    }

    /// The job that gives many names, one that goes on with it, and what it notes.
    #[test]
    fn what_gives_many_names_is_pinned() {
        pinned(
            &many(None),
            r#"{"RenameMany":{"items":[{"path":"remote://p/d/a","name":"b"}]}}"#,
        );
        pinned(
            &many(Some(Vec::new())),
            r#"{"RenameMany":{"items":[{"path":"remote://p/d/a","name":"b"}],"before":[]}}"#,
        );
        pinned(
            &Record::Rings {
                job: JobId(1),
                rings: vec![ring("x", true)],
            },
            r#"{"Rings":{"job":1,"rings":[{"folder":"remote://p/d","at":"remote://p/e","names":[["a","b"],["b","a"]],"aside":"x","forth":true}]}}"#,
        );
        pinned(
            &Record::Gone {
                job: JobId(1),
                items: vec![remote(&["d", "a"])],
            },
            r#"{"Gone":{"job":1,"items":["remote://p/d/a"]}}"#,
        );
        pinned(&Record::LetGo { job: JobId(1) }, r#"{"LetGo":{"job":1}}"#);
    }

    /// A job that is not to run again is not among the others, and stays in the journal until it is over.
    /// What a run did not find is not looked for once more.
    #[test]
    fn a_job_that_is_let_go_stays_until_it_is_over() {
        let t = tempfile::tempdir().unwrap();
        let job = JobId(1);
        let submitted = Record::Submitted {
            job,
            at: golden_time(),
            spec: many(None),
        };
        let gone = Record::Gone {
            job,
            items: vec![remote(&["d", "a"])],
        };
        write(t.path(), vec![submitted, Record::Started { job }, gone]);
        let mut found = recover(t.path()).unwrap();
        assert_eq!((found.jobs.len(), found.let_go.len()), (1, 0));
        let rest = JobSpec::RenameMany {
            items: Vec::new(),
            before: Some(Vec::new()),
        };
        assert_eq!(found.jobs.remove(0).rest(), rest);
        write(t.path(), vec![Record::LetGo { job }]);
        for _ in 0..2 {
            let found = recover(t.path()).unwrap();
            assert_eq!((found.jobs.len(), found.let_go.len()), (0, 1));
        }
        write(t.path(), vec![Record::Finished { job, outcome: None }]);
        let found = recover(t.path()).unwrap();
        assert_eq!((found.jobs.len(), found.let_go.len()), (0, 0));
    }

    /// Of the notes of one ring the last holds. A job that goes on has them behind those of the runs before,
    /// and an undo of many names becomes the job that gives the names back.
    #[test]
    fn the_last_note_of_a_ring_holds() {
        let left = |spec: JobSpec| {
            let t = tempfile::tempdir().unwrap();
            let records = vec![
                Record::Submitted {
                    job: JobId(1),
                    at: golden_time(),
                    spec,
                },
                Record::Started { job: JobId(1) },
                Record::Rings {
                    job: JobId(1),
                    rings: vec![ring("x", false), ring("y", false)],
                },
                Record::Rings {
                    job: JobId(1),
                    rings: vec![ring("x", true)],
                },
            ];
            write(t.path(), records);
            let mut jobs = recover(t.path()).unwrap().jobs;
            assert_eq!(jobs.len(), 1);
            jobs.remove(0)
        };
        let job = left(many(Some(vec![ring("w", true)])));
        assert_eq!(job.rings, [ring("x", true), ring("y", false)]);
        let all = vec![ring("w", true), ring("x", true), ring("y", false)];
        assert_eq!(job.rest(), many(Some(all)));
        let undo = JobSpec::Undo(UndoRecord::RenamedMany {
            items: vec![MovedItem {
                from: remote(&["d", "b"]),
                to: remote(&["d", "a"]),
            }],
        });
        let rings = vec![ring("x", true), ring("y", false)];
        assert_eq!(left(undo).rest(), many(Some(rings)));
    }

    /// Of the notes of one temporary file the last holds, and only that is kept; what is left of a
    /// job goes on with it, and so with what the runs before had said.
    #[test]
    fn the_rest_of_a_transfer_knows_of_every_run_before() {
        let t = tempfile::tempdir().unwrap();
        let named = |name: &str| TransferItem {
            source: remote(&["a.txt"]),
            target: remote(&["d", name]),
        };
        let mut earlier = partial_golden(3);
        earlier.temp = remote(&["d", ".rf-0000000000000009-0.rfpart"]);
        let JobSpec::Transfer(mut spec) = transfer_golden() else {
            unreachable!()
        };
        spec.resumes = Some(Box::new(Resumes {
            since: SystemTime::UNIX_EPOCH,
            named: vec![named("a (2).txt")],
            partials: vec![earlier.clone()],
            places: vec![place("d"), place("e")],
            unswept: Vec::new(),
        }));
        let note = |end| Record::Partial {
            job: JobId(1),
            partial: partial_golden(end),
        };
        let TransferItem { source, target } = named("a (3).txt");
        write(
            t.path(),
            vec![
                Record::Submitted {
                    job: JobId(1),
                    spec: JobSpec::Transfer(spec),
                    at: golden_time(),
                },
                Record::Started { job: JobId(1) },
                note(1),
                Record::Named {
                    job: JobId(1),
                    source,
                    target,
                },
                note(2),
                note(7),
                Record::Places {
                    job: JobId(1),
                    places: vec![place("d"), place("f")],
                },
            ],
        );
        let mut jobs = recover(t.path()).unwrap().jobs;
        assert_eq!(jobs.len(), 1);
        let kept = fs::read_to_string(t.path().join(JOURNAL_FILE)).unwrap();
        assert_eq!(kept.matches("{\"Partial\":").count(), 1, "{kept}");
        assert_eq!(recover(t.path()).unwrap().jobs, jobs);
        // The engine finds that one of its folders cannot be looked through.
        let mut job = jobs.remove(0);
        job.unswept = vec![remote(&["d"])];
        let JobSpec::Transfer(rest) = job.rest() else {
            unreachable!()
        };
        assert_eq!(
            rest.resumes.as_deref(),
            Some(&Resumes {
                since: SystemTime::UNIX_EPOCH,
                named: vec![named("a (2).txt"), named("a (3).txt")],
                partials: vec![earlier, partial_golden(7)],
                places: vec![place("d"), place("e"), place("f")],
                unswept: vec![Unswept {
                    job: JobId(1),
                    folders: vec![remote(&["d"])],
                }],
            })
        );
    }

    fn golden() -> Vec<(Record, &'static str)> {
        let at = golden_time();
        let delete = JobSpec::Delete(DeleteSpec {
            paths: vec![remote(&["a.txt"])],
            method: DeleteMethod::Permanent,
            errors: ErrorPolicy::Abort,
            retried: false,
        });
        let rename = JobSpec::Rename {
            from: remote(&["a.txt"]),
            to: remote(&["b.txt"]),
        };
        let create = JobSpec::Create {
            parent: remote(&["d"]),
            name: "new".into(),
            kind: CreateKind::Dir,
        };
        vec![
            (
                Record::Submitted {
                    job: JobId(1),
                    spec: transfer_golden(),
                    at,
                },
                r#"{"v":1,"rec":{"Submitted":{"job":1,"spec":{"Transfer":{"mode":"Move","items":[{"source":"remote://p/a.txt","target":"remote://p/d/a.txt"}],"options":{"conflict":"AutoRename","errors":"Ask","symlinks":"Follow"}}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#,
            ),
            (
                Record::Submitted {
                    job: JobId(2),
                    spec: delete,
                    at,
                },
                r#"{"v":1,"rec":{"Submitted":{"job":2,"spec":{"Delete":{"paths":["remote://p/a.txt"],"method":"Permanent","errors":"Abort"}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#,
            ),
            (
                Record::Submitted {
                    job: JobId(3),
                    spec: rename,
                    at,
                },
                r#"{"v":1,"rec":{"Submitted":{"job":3,"spec":{"Rename":{"from":"remote://p/a.txt","to":"remote://p/b.txt"}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#,
            ),
            (
                Record::Submitted {
                    job: JobId(4),
                    spec: create,
                    at,
                },
                CREATE_LINE,
            ),
            (
                Record::Submitted {
                    job: JobId(5),
                    spec: delete_copies_golden(),
                    at,
                },
                r#"{"v":1,"rec":{"Submitted":{"job":5,"spec":{"DeleteCopies":{"copies":[{"made":{"path":"remote://p/d/a.txt","is_dir":false,"size":3,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"identity":[1,7]},"original":"remote://p/a.txt"}],"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"resumed":true}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#,
            ),
            (
                Record::Submitted {
                    job: JobId(6),
                    spec: make_link_golden(),
                    at,
                },
                r#"{"v":1,"rec":{"Submitted":{"job":6,"spec":{"MakeLink":{"links":[["remote://p/a.txt","remote://p/d/a.txt - 바로 가기.lnk","Shortcut"]]}},"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}}"#,
            ),
            (
                Record::Submitted {
                    job: JobId(7),
                    spec: make_folders_golden(),
                    at,
                },
                MAKE_FOLDERS_LINE,
            ),
            (
                Record::Finished {
                    job: JobId(1),
                    outcome: Some(Outcome::CompletedWithErrors),
                },
                r#"{"v":1,"rec":{"Finished":{"job":1,"outcome":"CompletedWithErrors"}}}"#,
            ),
            (
                Record::Finished {
                    job: JobId(2),
                    outcome: None,
                },
                r#"{"v":1,"rec":{"Finished":{"job":2,"outcome":null}}}"#,
            ),
        ]
        .into_iter()
        .chain(golden_notes())
        .collect()
    }

    /// What is noted of a job as it runs.
    fn golden_notes() -> Vec<(Record, &'static str)> {
        vec![
            (
                Record::Started { job: JobId(1) },
                r#"{"v":1,"rec":{"Started":{"job":1}}}"#,
            ),
            (
                Record::TempDir {
                    job: JobId(1),
                    dir: remote(&["d"]),
                },
                r#"{"v":1,"rec":{"TempDir":{"job":1,"dir":"remote://p/d"}}}"#,
            ),
            (
                Record::Named {
                    job: JobId(1),
                    source: remote(&["a.txt"]),
                    target: remote(&["d", "a (2).txt"]),
                },
                r#"{"v":1,"rec":{"Named":{"job":1,"source":"remote://p/a.txt","target":"remote://p/d/a (2).txt"}}}"#,
            ),
            (
                Record::Partial {
                    job: JobId(1),
                    partial: partial_golden(7),
                },
                r#"{"v":1,"rec":{"Partial":{"job":1,"partial":{"source":"remote://p/a.txt","size":9,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"temp":"remote://p/d/.rf-0000000000000001-0.rfpart","end":7,"xxh3":18446744073709551615}}}}"#,
            ),
            (
                Record::Places {
                    job: JobId(1),
                    places: vec![place("d")],
                },
                r#"{"v":1,"rec":{"Places":{"job":1,"places":[{"root":"remote://p/d","id":"id of d"}]}}}"#,
            ),
            (
                Record::Names {
                    job: JobId(1),
                    names: vec![names("d")],
                },
                r#"{"v":1,"rec":{"Names":{"job":1,"names":[{"folder":"remote://p/d","names":["a","b"]}]}}}"#,
            ),
        ]
    }

    /// Format 1 byte for byte. A field or variant renamed by accident fails here; one changed
    /// on purpose follows the rule of the module doc (a default, or a new format number).
    #[test]
    fn format_1_is_pinned() {
        let t = tempfile::tempdir().unwrap();
        let (want, lines): (Vec<Record>, Vec<&str>) = golden().into_iter().unzip();
        write(t.path(), want.clone());
        let text = fs::read_to_string(t.path().join(JOURNAL_FILE)).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
        assert!(text.ends_with('\n'));
        let read: Vec<Option<Record>> = lines.iter().map(|line| decode(line.as_bytes())).collect();
        assert_eq!(read, want.into_iter().map(Some).collect::<Vec<_>>());
    }

    /// An undo record written before a field of it was kept still reads, with the field's
    /// default. The shape of today of every record is pinned in `every_undo_record_is_pinned`.
    #[test]
    fn older_undo_records_still_read() {
        // A copy's record from before `at` was kept.
        let older = r#"{"Copied":{"created":[{"path":"remote://p/d/a.txt","is_dir":false,"size":3,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"identity":[1,7]}],"overwritten":2}}"#;
        let without = UndoRecord::Copied {
            created: vec![CreatedItem {
                path: remote(&["d", "a.txt"]),
                is_dir: false,
                size: 3,
                modified: Some(golden_time()),
                identity: Some((1, 7)),
            }],
            overwritten: 2,
            at: None,
            by: CopiedBy::Copy,
        };
        assert_eq!(serde_json::from_str::<UndoRecord>(older).unwrap(), without);
        // A move's record from before the files it replaced and the folders it made for the
        // folders it moved across volumes were kept.
        let older = r#"{"Moved":{"moves":[{"from":"remote://p/a.txt","to":"remote://p/d/a.txt"}],"created_dirs":["remote://p/d/f"],"removed_dirs":["remote://p/f"]}}"#;
        let without = UndoRecord::Moved {
            moves: vec![MovedItem {
                from: remote(&["a.txt"]),
                to: remote(&["d", "a.txt"]),
            }],
            created_dirs: vec![remote(&["d", "f"])],
            removed_dirs: vec![remote(&["f"])],
            overwritten: 0,
            copied_dirs: Vec::new(),
        };
        assert_eq!(serde_json::from_str::<UndoRecord>(older).unwrap(), without);
        // A delete of copies from before `resumed` was kept: not resumed.
        let older = r#"{"DeleteCopies":{"copies":[],"at":null}}"#;
        let without = JobSpec::DeleteCopies(DeleteCopiesSpec {
            copies: Vec::new(),
            at: None,
            resumed: false,
        });
        assert_eq!(serde_json::from_str::<JobSpec>(older).unwrap(), without);
    }

    /// A delete and a transfer as 0.5.0 wrote them, before `retried` was kept, read as specs
    /// that are no retries; and one that is no retry is still written that way, the flag only
    /// when it is set.
    #[test]
    fn specs_from_before_retried_are_no_retries() {
        let older =
            r#"{"Delete":{"paths":["remote://p/a.txt"],"method":"Permanent","errors":"Abort"}}"#;
        let delete = DeleteSpec {
            paths: vec![remote(&["a.txt"])],
            method: DeleteMethod::Permanent,
            errors: ErrorPolicy::Abort,
            retried: false,
        };
        pinned(&JobSpec::Delete(delete.clone()), older);
        let retry = r#"{"Delete":{"paths":["remote://p/a.txt"],"method":"Permanent","errors":"Abort","retried":true}}"#;
        let delete = DeleteSpec {
            retried: true,
            ..delete
        };
        pinned(&JobSpec::Delete(delete), retry);

        let older = r#"{"Transfer":{"mode":"Move","items":[{"source":"remote://p/a.txt","target":"remote://p/d/a.txt"}],"options":{"conflict":"AutoRename","errors":"Ask","symlinks":"Follow"}}}"#;
        pinned(&transfer_golden(), older);
        let retry = r#"{"Transfer":{"mode":"Move","items":[{"source":"remote://p/a.txt","target":"remote://p/d/a.txt"}],"options":{"conflict":"AutoRename","errors":"Ask","symlinks":"Follow"},"retried":true}}"#;
        let JobSpec::Transfer(transfer) = transfer_golden() else {
            unreachable!("a transfer");
        };
        let transfer = TransferSpec {
            retried: true,
            ..transfer
        };
        pinned(&JobSpec::Transfer(transfer), retry);
    }

    /// `value` is written as `want`, and `want` reads back as `value`.
    fn pinned<T>(value: &T, want: &str)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        assert_eq!(serde_json::to_string(value).unwrap(), want);
        assert_eq!(&serde_json::from_str::<T>(want).unwrap(), value);
    }

    /// Every name of a variant that a record can hold, once. The matches make a new variant a
    /// compile error here until it is pinned too.
    #[test]
    fn every_variant_name_is_pinned() {
        use ConflictPolicy as P;
        use Outcome as O;
        for p in [
            P::Ask,
            P::Overwrite,
            P::Skip,
            P::OverwriteIfNewer,
            P::OverwriteIfSizeDiffers,
            P::AutoRename,
        ] {
            let name = match p {
                P::Ask => "Ask",
                P::Overwrite => "Overwrite",
                P::Skip => "Skip",
                P::OverwriteIfNewer => "OverwriteIfNewer",
                P::OverwriteIfSizeDiffers => "OverwriteIfSizeDiffers",
                P::AutoRename => "AutoRename",
            };
            pinned(&p, &format!("\"{name}\""));
        }
        for e in [ErrorPolicy::Continue, ErrorPolicy::Ask, ErrorPolicy::Abort] {
            let name = match e {
                ErrorPolicy::Continue => "Continue",
                ErrorPolicy::Ask => "Ask",
                ErrorPolicy::Abort => "Abort",
            };
            pinned(&e, &format!("\"{name}\""));
        }
        for s in [SymlinkMode::CopyLink, SymlinkMode::Follow] {
            let name = match s {
                SymlinkMode::CopyLink => "CopyLink",
                SymlinkMode::Follow => "Follow",
            };
            pinned(&s, &format!("\"{name}\""));
        }
        for v in [Verify::No, Verify::Xxh3, Verify::Blake3, Verify::Sha256] {
            let name = match v {
                Verify::No => "No",
                Verify::Xxh3 => "Xxh3",
                Verify::Blake3 => "Blake3",
                Verify::Sha256 => "Sha256",
            };
            pinned(&v, &format!("\"{name}\""));
        }
        // `Verify::No` is not written, so options from before it was kept read as they are.
        let mut options = TransferOptions::default();
        let plain = r#"{"conflict":"Ask","errors":"Continue","symlinks":"CopyLink"}"#;
        pinned(&options, plain);
        options.verify = Verify::Xxh3;
        let checked =
            r#"{"conflict":"Ask","errors":"Continue","symlinks":"CopyLink","verify":"Xxh3"}"#;
        pinned(&options, checked);
        for m in [DeleteMethod::Trash, DeleteMethod::Permanent] {
            let name = match m {
                DeleteMethod::Trash => "Trash",
                DeleteMethod::Permanent => "Permanent",
            };
            pinned(&m, &format!("\"{name}\""));
        }
        for k in [CreateKind::Dir, CreateKind::File] {
            let name = match k {
                CreateKind::Dir => "Dir",
                CreateKind::File => "File",
            };
            pinned(&k, &format!("\"{name}\""));
        }
        for m in [TransferMode::Copy, TransferMode::Move] {
            let name = match m {
                TransferMode::Copy => "Copy",
                TransferMode::Move => "Move",
            };
            pinned(&m, &format!("\"{name}\""));
        }
        for k in [LinkKind::Shortcut, LinkKind::Symlink, LinkKind::Junction] {
            let name = match k {
                LinkKind::Shortcut => "Shortcut",
                LinkKind::Symlink => "Symlink",
                LinkKind::Junction => "Junction",
            };
            pinned(&k, &format!("\"{name}\""));
        }
        for o in [
            O::Completed,
            O::CompletedWithErrors,
            O::Cancelled,
            O::Aborted,
        ] {
            let name = match o {
                O::Completed => "Completed",
                O::CompletedWithErrors => "CompletedWithErrors",
                O::Cancelled => "Cancelled",
                O::Aborted => "Aborted",
            };
            pinned(&o, &format!("\"{name}\""));
        }
    }

    /// A file with every field set, and a folder without the ones it may lack.
    fn copied_golden() -> Vec<CreatedItem> {
        vec![
            CreatedItem {
                path: remote(&["d", "a.txt"]),
                is_dir: false,
                size: 3,
                modified: Some(golden_time()),
                identity: Some((1, 7)),
            },
            CreatedItem {
                path: remote(&["d"]),
                is_dir: true,
                size: 0,
                modified: None,
                identity: None,
            },
        ]
    }

    /// One undo record of every kind with every field it has, as the specs of undo jobs hold
    /// them: the one pinned literal of each kind.
    fn undo_golden() -> Vec<(UndoRecord, &'static str)> {
        let (a, b, d) = (remote(&["a.txt"]), remote(&["d", "a.txt"]), remote(&["d"]));
        let trashed = vec![
            TrashedItem {
                original: a.clone(),
                location: Some(remote(&["bin", "a.txt"])),
                stamp: None,
            },
            TrashedItem {
                original: b.clone(),
                location: None,
                stamp: None,
            },
        ];
        let (f, d_f) = (remote(&["f"]), remote(&["d", "f"]));
        let link_at = remote(&["d", "link"]);
        vec![
            (
                UndoRecord::Copied {
                    created: copied_golden(),
                    overwritten: 2,
                    at: Some(golden_time()),
                    by: CopiedBy::Copy,
                },
                r#"{"Copied":{"created":[{"path":"remote://p/d/a.txt","is_dir":false,"size":3,"modified":{"secs_since_epoch":1000000000,"nanos_since_epoch":500},"identity":[1,7]},{"path":"remote://p/d","is_dir":true,"size":0,"modified":null,"identity":null}],"overwritten":2,"at":{"secs_since_epoch":1000000000,"nanos_since_epoch":500}}}"#,
            ),
            (
                UndoRecord::Moved {
                    moves: vec![MovedItem {
                        from: a.clone(),
                        to: b.clone(),
                    }],
                    created_dirs: vec![d_f.clone()],
                    removed_dirs: vec![f.clone()],
                    overwritten: 1,
                    copied_dirs: vec![MovedItem { from: f, to: d_f }],
                },
                r#"{"Moved":{"moves":[{"from":"remote://p/a.txt","to":"remote://p/d/a.txt"}],"created_dirs":["remote://p/d/f"],"removed_dirs":["remote://p/f"],"overwritten":1,"copied_dirs":[{"from":"remote://p/f","to":"remote://p/d/f"}]}}"#,
            ),
            (
                UndoRecord::Renamed {
                    from: a.clone(),
                    to: b.clone(),
                },
                r#"{"Renamed":{"from":"remote://p/a.txt","to":"remote://p/d/a.txt"}}"#,
            ),
            (
                UndoRecord::RenamedMany {
                    items: vec![MovedItem {
                        from: b.clone(),
                        to: remote(&["d", "b.txt"]),
                    }],
                },
                r#"{"RenamedMany":{"items":[{"from":"remote://p/d/a.txt","to":"remote://p/d/b.txt"}]}}"#,
            ),
            (
                UndoRecord::Created {
                    path: d.clone(),
                    kind: CreateKind::Dir,
                },
                r#"{"Created":{"path":"remote://p/d","kind":"Dir"}}"#,
            ),
            (
                UndoRecord::Removed {
                    path: a,
                    kind: CreateKind::File,
                },
                r#"{"Removed":{"path":"remote://p/a.txt","kind":"File"}}"#,
            ),
            (
                UndoRecord::Trashed {
                    items: trashed.clone(),
                },
                r#"{"Trashed":{"items":[{"original":"remote://p/a.txt","location":"remote://p/bin/a.txt"},{"original":"remote://p/d/a.txt","location":null}]}}"#,
            ),
            (
                UndoRecord::Restored { items: trashed },
                r#"{"Restored":{"items":[{"original":"remote://p/a.txt","location":"remote://p/bin/a.txt"},{"original":"remote://p/d/a.txt","location":null}]}}"#,
            ),
            (
                UndoRecord::LinksMade {
                    at: vec![(link_at.clone(), LinkKind::Symlink, remote(&["a.txt"]))],
                },
                r#"{"LinksMade":{"at":[["remote://p/d/link","Symlink","remote://p/a.txt"]]}}"#,
            ),
            (
                UndoRecord::LinksRemoved {
                    links: vec![(link_at, LinkKind::Junction, d)],
                },
                r#"{"LinksRemoved":{"links":[["remote://p/d/link","Junction","remote://p/d"]]}}"#,
            ),
            synced_golden(b),
        ]
        .into_iter()
        .chain(folders_golden())
        .collect()
    }

    /// The records of many folders, for [`undo_golden`].
    fn folders_golden() -> [(UndoRecord, &'static str); 2] {
        [
            (
                UndoRecord::FoldersMade {
                    at: vec![remote(&["d", "a"]), remote(&["d", "b"])],
                },
                r#"{"FoldersMade":{"at":["remote://p/d/a","remote://p/d/b"]}}"#,
            ),
            (
                UndoRecord::FoldersRemoved {
                    at: vec![remote(&["d", "a"])],
                },
                r#"{"FoldersRemoved":{"at":["remote://p/d/a"]}}"#,
            ),
        ]
    }

    fn synced_golden(original: VPath) -> (UndoRecord, &'static str) {
        (
            UndoRecord::Synced {
                items: 1,
                steps: vec![
                    UndoRecord::Trashed {
                        items: vec![TrashedItem {
                            original,
                            location: None,
                            stamp: None,
                        }],
                    },
                    UndoRecord::Copied {
                        created: Vec::new(),
                        overwritten: 1,
                        at: None,
                        by: CopiedBy::Copy,
                    },
                ],
                by: SyncedBy::Sync,
            },
            r#"{"Synced":{"items":1,"steps":[{"Trashed":{"items":[{"original":"remote://p/d/a.txt","location":null}]}},{"Copied":{"created":[],"overwritten":1,"at":null}}]}}"#,
        )
    }

    /// The record of a job that made hard links is one of a sync that says so.
    #[test]
    fn a_record_of_links_is_pinned() {
        let links = UndoRecord::Synced {
            items: 0,
            steps: Vec::new(),
            by: SyncedBy::Links,
        };
        let named = r#"{"Synced":{"items":0,"steps":[],"by":"Links"}}"#;
        pinned(&links, named);
    }

    #[test]
    fn every_undo_record_is_pinned() {
        let golden = undo_golden();
        for (record, want) in &golden {
            pinned(record, want);
            // An undo job's spec holds its record as it is.
            pinned(
                &JobSpec::Undo(record.clone()),
                &format!(r#"{{"Undo":{want}}}"#),
            );
        }
        // One of every kind, which the match keeps true when a kind is added.
        let kind = |record: &UndoRecord| match record {
            UndoRecord::Copied { .. } => 0,
            UndoRecord::Moved { .. } => 1,
            UndoRecord::Renamed { .. } => 2,
            UndoRecord::RenamedMany { .. } => 3,
            UndoRecord::Created { .. } => 4,
            UndoRecord::Removed { .. } => 5,
            UndoRecord::Trashed { .. } => 6,
            UndoRecord::Restored { .. } => 7,
            UndoRecord::LinksMade { .. } => 8,
            UndoRecord::LinksRemoved { .. } => 9,
            UndoRecord::Synced { .. } => 10,
            UndoRecord::FoldersMade { .. } => 11,
            UndoRecord::FoldersRemoved { .. } => 12,
        };
        let kinds: Vec<_> = golden.iter().map(|(record, _)| kind(record)).collect();
        assert_eq!(kinds, (0..13).collect::<Vec<_>>());
    }

    /// The stamp of an item a trash sent is kept through the journal: a recovered undo of that
    /// trash still checks it. A line written before stamps were kept reads with none.
    #[test]
    fn a_stamped_trash_record_is_recovered_with_its_stamp() {
        let t = tempfile::tempdir().unwrap();
        let stamp = rf_platform::TrashStamp {
            identity: Some((1, u128::from(u64::MAX) + 7)),
            changed: Some((1_700_000_000, 123)),
            size: Some(5),
            record: Some(0xfeed),
        };
        let record = UndoRecord::Trashed {
            items: vec![TrashedItem {
                original: remote(&["a.txt"]),
                location: Some(remote(&["bin", "a.txt"])),
                stamp: Some(stamp),
            }],
        };
        let spec = JobSpec::Undo(record);
        pinned(
            &spec,
            r#"{"Undo":{"Trashed":{"items":[{"original":"remote://p/a.txt","location":"remote://p/bin/a.txt","stamp":{"identity":[1,18446744073709551622],"changed":[1700000000,123],"size":5,"record":65261}}]}}}"#,
        );
        let (h, thread) = JournalHandle::spawn(
            t.path().to_path_buf(),
            Box::new(|| {}),
            Box::new(|e| panic!("{e}")),
        )
        .unwrap();
        h.append(Record::Submitted {
            job: A,
            spec: spec.clone(),
            at: golden_time(),
        });
        h.shutdown();
        thread.join().unwrap();
        let [found] = jobs(t.path()).try_into().unwrap();
        assert_eq!(found.spec, spec);
        // An old line, without the field, is a record without a stamp.
        let old = r#"{"Undo":{"Trashed":{"items":[{"original":"remote://p/a.txt","location":"remote://p/bin/a.txt"}]}}}"#;
        let JobSpec::Undo(UndoRecord::Trashed { items }) =
            serde_json::from_str::<JobSpec>(old).unwrap()
        else {
            panic!("an undo of a trash");
        };
        assert_eq!(items[0].stamp, None);
    }

    #[test]
    fn a_folder_with_this_jobs_temp_name_is_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let folder = t.path().join(temp_name(B, 0));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inside.txt"), b"x").unwrap();
        fs::write(t.path().join(temp_name(A, 0)), b"x").unwrap();
        fs::write(t.path().join("keep.txt"), b"x").unwrap();
        assert_eq!(swept(&incomplete(B, t.path())), 0);
        assert!(folder.join("inside.txt").is_file());
        assert!(t.path().join(temp_name(A, 0)).is_file());
        assert!(t.path().join("keep.txt").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_with_this_jobs_temp_name_goes_but_not_what_it_leads_to() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("inside.txt"), b"x").unwrap();
        let link = t.path().join(temp_name(B, 0));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(swept(&incomplete(B, t.path())), 1);
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.join("inside.txt").is_file());
    }

    #[test]
    fn a_missing_temp_folder_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join(temp_name(B, 0)), b"x").unwrap();
        let mut job = incomplete(B, t.path());
        job.temp_dirs.insert(0, v(&t.path().join("gone")));
        assert_eq!(swept(&job), 1);
    }

    #[test]
    fn a_record_after_a_torn_line_starts_a_line_of_its_own() {
        let (t, _, _) = a_done_b_running();
        append_raw(t.path(), r#"{"v":1,"rec":{"Star"#);
        write(
            t.path(),
            vec![Record::Finished {
                job: B,
                outcome: Some(Outcome::Cancelled),
            }],
        );
        assert_eq!(ids(t.path()), Vec::<JobId>::new());
    }

    #[test]
    fn a_line_torn_inside_a_character_is_ignored() {
        let (t, _, _) = a_done_b_running();
        // The first of the three UTF-8 bytes of a Hangul syllable, and nothing after it.
        let mut torn = br#"{"v":1,"rec":{"TempDir":{"job":2,"dir":"remote://p/"#.to_vec();
        torn.push("\u{d55c}".as_bytes()[0]);
        append_raw(t.path(), torn);
        assert_eq!(ids(t.path()), [B]);
    }

    #[test]
    fn a_failed_compaction_keeps_every_record() {
        let (t, _, _) = a_done_b_running();
        let file = t.path().join(JOURNAL_FILE);
        let before = fs::read(&file).unwrap();
        // A folder where the compacted copy is written makes the compaction fail.
        let blocker = t.path().join(COMPACTED_FILE);
        fs::create_dir(&blocker).unwrap();
        let recovered = recover(t.path()).unwrap();
        // The jobs are found all the same, and the failure is not hidden.
        let found: Vec<JobId> = recovered.jobs.iter().map(|j| j.id).collect();
        assert_eq!(found, [B]);
        let error = recovered.compaction.expect("the compaction failed");
        assert!(is_journal_error(&error), "{error}");
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(blocker.is_dir());
        fs::remove_dir(&blocker).unwrap();
        assert_eq!(ids(t.path()), [B]);
        assert_eq!(lines(t.path()), 3);
    }

    #[test]
    fn a_job_records_each_folder_of_its_temporary_files_once() {
        let (t, dst, spec) = copy_fixture(&["a.txt", "b.txt"], 3);
        let state = t.path().join("state");
        let (h, thread) =
            JournalHandle::spawn(state.clone(), Box::new(|| {}), Box::new(|e| panic!("{e}")))
                .unwrap();
        let vfs = Vfs::with_local();
        let report = execute(C, &spec, &ExecEnv::new(&vfs, &NonInteractive).journal(&h));
        assert_eq!((report.outcome, report.done.files), (Outcome::Completed, 2));
        h.shutdown();
        thread.join().unwrap();
        // Where the disk has a name of its own, that is noted too.
        let mut noted = records(&state);
        noted.retain(|record| !matches!(record, Record::Places { .. }));
        assert_eq!(
            noted,
            [Record::TempDir {
                job: C,
                dir: v(&dst)
            }]
        );
    }

    #[test]
    fn a_journal_that_cannot_be_written_does_not_stop_the_job() {
        let (t, dst, spec) = copy_fixture(&["a.txt"], 3);
        // A folder cannot be made under a file.
        let blocker = t.path().join("file");
        fs::write(&blocker, b"x").unwrap();
        let (h, thread, errors) = counting(blocker.join("state"));
        let vfs = Vfs::with_local();
        let report = execute(C, &spec, &ExecEnv::new(&vfs, &NonInteractive).journal(&h));
        assert_eq!(report.outcome, Outcome::Completed);
        assert_eq!(fs::read(dst.join("a.txt")).unwrap(), [7; 3]);
        h.shutdown();
        thread.join().unwrap();
        // One for the folder, and one for the disk where that has a name of its own.
        let errors = errors.load(Ordering::SeqCst);
        assert!((1..=2).contains(&errors), "{errors}");
    }

    #[test]
    fn the_temporary_file_of_a_crashed_job_is_found_and_removed() {
        let (t, dst, spec) = copy_fixture(&["a.bin"], 2 << 20);
        let state = t.path().join("state");
        let (h, thread) =
            JournalHandle::spawn(state.clone(), Box::new(|| {}), Box::new(|e| panic!("{e}")))
                .unwrap();
        let at = golden_time();
        h.append(Record::Submitted {
            job: C,
            spec: spec.clone(),
            at,
        });
        h.append_durable(Record::Started { job: C }).unwrap();
        let p = FaultyProvider::local(vec![Fault::Crash {
            file: 0,
            after: 1 << 20,
        }]);
        // The crashed thread never returns, like a killed process.
        let _crashed = {
            let (p, h, spec) = (Arc::clone(&p), h.clone(), spec.clone());
            thread::spawn(move || {
                let vfs = p.vfs();
                execute(C, &spec, &ExecEnv::new(&vfs, &NonInteractive).journal(&h))
            })
        };
        assert!(p.wait_crashed(WAIT));
        h.shutdown();
        thread.join().unwrap();
        let found = jobs(&state);
        let want = IncompleteJob {
            id: C,
            spec,
            submitted: at,
            started: true,
            temp_dirs: vec![v(&dst)],
            named: Vec::new(),
            partials: Vec::new(),
            // As the disk of this machine has it.
            places: found[0].places.clone(),
            given: Vec::new(),
            rings: Vec::new(),
            gone: Vec::new(),
            unswept: Vec::new(),
        };
        assert_eq!(found, std::slice::from_ref(&want));
        assert_eq!(temp_files(&dst).len(), 1);
        assert_eq!(swept(&want), 1);
        assert_eq!(temp_files(&dst), Vec::<String>::new());
        assert_eq!(
            fs::read(t.path().join("src/a.bin")).unwrap(),
            vec![7; 2 << 20]
        );
    }

    #[test]
    fn a_disabled_or_stopped_journal_writes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let off = JournalHandle::disabled();
        off.append(Record::Started { job: A });
        off.append_durable(Record::Started { job: A }).unwrap();
        off.shutdown();
        let (h, thread) = JournalHandle::spawn(
            t.path().to_path_buf(),
            Box::new(|| {}),
            Box::new(|e| panic!("{e}")),
        )
        .unwrap();
        h.shutdown();
        thread.join().unwrap();
        h.append(Record::Started { job: A });
        let error = h.append_durable(Record::Started { job: B }).unwrap_err();
        assert!(is_journal_error(&error), "{error}");
        assert!(!t.path().join(JOURNAL_FILE).exists());
    }

    #[test]
    fn the_start_step_runs_before_any_record() {
        let t = tempfile::tempdir().unwrap();
        let (dir, seen) = (
            t.path().to_path_buf(),
            Arc::new(AtomicUsize::new(usize::MAX)),
        );
        let lines_at_start = Arc::clone(&seen);
        let (h, thread) = JournalHandle::spawn(
            dir.clone(),
            Box::new(move || {
                let found = fs::read_to_string(dir.join(JOURNAL_FILE))
                    .map_or(0, |text| text.lines().count());
                lines_at_start.store(found, Ordering::SeqCst);
            }),
            Box::new(|e| panic!("{e}")),
        )
        .unwrap();
        h.append(Record::Started { job: A });
        h.shutdown();
        thread.join().unwrap();
        assert_eq!((seen.load(Ordering::SeqCst), lines(t.path())), (0, 1));
    }

    #[test]
    fn a_record_that_cannot_be_encoded_fails_without_writing() {
        let t = tempfile::tempdir().unwrap();
        let (h, thread, errors) = counting(t.path().to_path_buf());
        // Serde cannot store a time before 1970.
        let at = SystemTime::UNIX_EPOCH - Duration::from_secs(1);
        let error = h
            .append_durable(Record::Submitted {
                job: A,
                spec: spec_for(t.path()),
                at,
            })
            .unwrap_err();
        assert!(is_journal_error(&error), "{error}");
        h.shutdown();
        thread.join().unwrap();
        assert_eq!(errors.load(Ordering::SeqCst), 1);
        assert!(!t.path().join(JOURNAL_FILE).exists());
    }

    #[test]
    fn a_finished_line_with_an_unknown_outcome_still_ends_its_job() {
        let (t, _, _) = a_done_b_running();
        // Another format number is not read, whatever it says.
        append_raw(
            t.path(),
            "{\"v\":2,\"rec\":{\"Finished\":{\"job\":2,\"outcome\":\"Later\"}}}\n",
        );
        assert_eq!(ids(t.path()), [B]);
        // An outcome a newer build added.
        append_raw(
            t.path(),
            "{\"v\":1,\"rec\":{\"Finished\":{\"job\":2,\"outcome\":\"Later\"}}}\n",
        );
        assert_eq!(ids(t.path()), Vec::<JobId>::new());
    }

    #[test]
    fn a_compaction_cut_off_between_its_delete_and_rename_is_completed() {
        let (t, _, _) = a_done_b_running();
        assert_eq!(ids(t.path()), [B]);
        // A rename over a file on FAT or exFAT deletes the old file first; the crash came
        // between the two.
        fs::rename(t.path().join(JOURNAL_FILE), t.path().join(COMPACTED_FILE)).unwrap();
        assert_eq!(ids(t.path()), [B]);
        assert!(t.path().join(JOURNAL_FILE).is_file());
        assert!(!t.path().join(COMPACTED_FILE).exists());
        assert_eq!(lines(t.path()), 3);
    }

    #[test]
    fn a_compaction_folder_without_a_journal_is_no_journal() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join(COMPACTED_FILE)).unwrap();
        assert_eq!(ids(t.path()), Vec::<JobId>::new());
        assert!(t.path().join(COMPACTED_FILE).is_dir());
        assert!(!t.path().join(JOURNAL_FILE).exists());
    }

    #[test]
    fn a_durable_record_from_the_journal_thread_fails_instead_of_waiting() {
        let t = tempfile::tempdir().unwrap();
        let (give, take) = mpsc::channel::<JournalHandle>();
        let (tell, told) = mpsc::channel();
        let (h, thread) = JournalHandle::spawn(
            t.path().to_path_buf(),
            Box::new(move || {
                let h = take.recv().unwrap();
                let refused = h.append_durable(Record::Started { job: A });
                // A record that is not waited for is fine; it is queued before the test
                // hears back, so before its shutdown.
                h.append(Record::Started { job: B });
                tell.send(refused).unwrap();
            }),
            Box::new(|e| panic!("{e}")),
        )
        .unwrap();
        give.send(h.clone()).unwrap();
        let error = told
            .recv_timeout(WAIT)
            .expect("the journal thread waits for itself")
            .unwrap_err();
        assert!(
            matches!(&error, Error::Io { op: "journal", source, .. } if source.kind() == io::ErrorKind::Deadlock),
            "{error}"
        );
        h.shutdown();
        thread.join().unwrap();
        assert_eq!(records(t.path()), [Record::Started { job: B }]);
    }

    #[test]
    fn compaction_keeps_a_line_as_it_was_written() {
        let (t, _, _) = a_done_b_running();
        // A field this build does not know, as a newer build may add.
        let line = r#"{"v":1,"rec":{"Started":{"job":2,"later":1}}}"#;
        append_raw(t.path(), format!("{line}\n"));
        assert_eq!(ids(t.path()), [B]);
        let text = fs::read_to_string(t.path().join(JOURNAL_FILE)).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert_eq!(text.lines().skip(3).collect::<Vec<_>>(), [line]);
    }
}
