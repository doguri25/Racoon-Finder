//! Going on with a large file that a copy was cut off in (XFER-10).
//!
//! While a large file is copied, the disk is made to write out what it has of the temporary file
//! every now and then, and the journal notes how much that is and what its hash is
//! ([`Notes`]). When the app ends in the middle, by itself or by a crash, the temporary file stays.
//! A later run of the job reads it back, and when it is what the journal says, and the source is what
//! it was, goes on where it ends ([`take_up`]). Anything else is copied anew. A run that waited for a
//! drive that went away goes on with its own temporary file in the same way.

use std::io::{self, Read, SeekFrom};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{Provider, WriteMode, WriteStream};
use xxhash_rust::xxh3::Xxh3;

use super::check::{self, Tally};
use super::desk::Desk;
use super::file::Source;
use super::{At, COPY_CHUNK, Ctx, Failed};
use crate::naming::temp_job;
use crate::report::Stage;
use crate::spec::Partial;

/// When the copy of a file notes in the journal how far it is, so that a later run can go on from
/// there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checkpoints {
    /// The size of the smallest file it is worth it for: a smaller one is copied again.
    pub from: u64,
    /// How much must have been written since the last note, and how long it must be ago. The disk
    /// writes out all it holds of the file for each, so they are not close together, on a fast disk
    /// nor on a slow one.
    pub bytes: u64,
    pub time: Duration,
}

impl Default for Checkpoints {
    fn default() -> Checkpoints {
        Checkpoints {
            from: 64 << 20,
            bytes: 64 << 20,
            time: Duration::from_secs(5),
        }
    }
}

/// How far the copy of one file is, for the notes of it.
pub(super) struct Notes {
    rule: Checkpoints,
    /// As it was noted last.
    noted: Partial,
    /// What has been written since the start of the file.
    written: u64,
    hasher: Box<Xxh3>,
    last: Instant,
}

/// What is true of the new file `temp` for the copy of `from`: nothing is in it. `None` when a later
/// look at `from` could not tell whether it is still what it was. (The journal cannot hold a time
/// before 1970.)
pub(super) fn begun(from: Source<'_>, temp: &VPath) -> Option<Partial> {
    let modified = from.entry.modified;
    Some(Partial {
        source: from.path.clone(),
        size: from.entry.size,
        modified: modified.filter(|time| *time >= SystemTime::UNIX_EPOCH)?,
        temp: temp.clone(),
        end: 0,
        xxh3: Xxh3::new().digest(),
    })
}

impl Notes {
    /// The notes of the copy of a file that `noted` is true of, which `hasher` has read. `None` when
    /// there are none to make: the job keeps none, or the file is small. What is in an archive is not
    /// gone on with, since it is unpacked from its start all the same.
    fn of(ctx: &Ctx<'_>, noted: Partial, hasher: Box<Xxh3>) -> Option<Notes> {
        let rule = ctx.env.checkpoints;
        if !ctx.runs.goes_on || noted.size < rule.from || noted.source.holder().is_some() {
            return None;
        }
        Some(Notes {
            rule,
            written: noted.end,
            noted,
            hasher,
            last: Instant::now(),
        })
    }

    /// Takes in what was written next.
    pub(super) fn add(&mut self, content: &[u8]) {
        self.written += content.len() as u64;
        self.hasher.update(content);
    }

    /// Whether it is time for a note. The last part of a file needs none: the file is about to be
    /// finished.
    fn due(&self) -> bool {
        self.written < self.noted.size
            && self.written - self.noted.end >= self.rule.bytes
            && self.last.elapsed() >= self.rule.time
    }

    /// When it is time, makes the disk write out what it has of `writer`'s file and notes how much
    /// that is. `false` when `writer` cannot do that: then there are no more notes to make.
    pub(super) fn keep(
        &mut self,
        desk: &mut dyn Desk,
        writer: &mut dyn WriteStream,
    ) -> Result<bool, Failed> {
        if !self.due() {
            return Ok(true);
        }
        if !writer.checkpoint().at(Stage::Write)? {
            return Ok(false);
        }
        self.note(desk);
        Ok(true)
    }

    /// Notes how much is written now. The disk may not have written out all of it yet; if it never
    /// does, the hash tells.
    fn note(&mut self, desk: &mut dyn Desk) {
        self.noted.end = self.written;
        self.noted.xxh3 = self.hasher.digest();
        self.last = Instant::now();
        desk.note_partial(&self.noted);
    }

    /// Notes how far the file got when `failed` is the app's end, which cut the copy off.
    pub(super) fn cut_off(&mut self, desk: &mut dyn Desk, failed: &Failed) {
        let ends = failed.cause.kind() == ErrorKind::Cancelled && desk.is_cut_off();
        if ends && self.written > self.noted.end {
            self.note(desk);
        }
    }
}

/// A temporary file that is being written.
pub(super) struct Begun {
    pub writer: Box<dyn WriteStream>,
    /// How much of it is there already.
    pub at: u64,
    /// What that has been hashed to, when the job checks its copies.
    pub tally: Option<Tally>,
    pub notes: Option<Notes>,
}

impl Begun {
    /// Makes the file `temp` of `dst` for the copy of `from`.
    pub(super) fn new(
        ctx: &Ctx<'_>,
        from: Source<'_>,
        dst: &dyn Provider,
        temp: &VPath,
    ) -> Result<Begun, Failed> {
        Ok(Begun {
            writer: dst
                .open_write(temp, WriteMode::CreateNew)
                .at(Stage::Write)?,
            at: 0,
            tally: Tally::new(ctx.check.by),
            notes: begun(from, temp).and_then(|noted| Notes::of(ctx, noted, Box::default())),
        })
    }
}

/// The temporary file an earlier run left of `from`, to be gone on with, when it is in the folder of
/// `target` and still holds what was noted of it, and the source has the size and the time it had.
///
/// It is read for that, which counts as work on the file: what it holds need not be copied. One that
/// is of no use is removed, and `None` given; so it is when anything goes wrong with it. Only a cancel
/// and a drive that is not there fail, and leave the file for the next try, or for the end of the job,
/// to deal with.
pub(super) fn take_up(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
) -> Result<Option<(VPath, Begun)>, Failed> {
    let folder = target.parent();
    // The last one that was noted is the one that got furthest.
    while let Some(at) = ctx
        .runs
        .left
        .iter()
        .rposition(|left| left.source == *from.path && left.temp.parent() == folder)
    {
        // What the plan found may be long ago.
        let now = from.provider.stat(from.path).at(Stage::Read)?;
        let left = ctx.runs.left.remove(at);
        let counted = ctx.counted();
        let is_as_it_was =
            |entry: &Entry| left.size == entry.size && entry.modified == Some(left.modified);
        let begun = if is_as_it_was(from.entry) && is_as_it_was(&now) {
            read_begun(ctx, from, dst, &left)
        } else {
            Ok(None)
        };
        match begun {
            Ok(Some(begun)) => {
                let temp = left.temp.clone();
                ctx.runs.noted = Some(left);
                return Ok(Some((temp, begun)));
            }
            Err(mut failed) => {
                if failed.cause.kind() == ErrorKind::Cancelled || ctx.judge(&mut failed) {
                    ctx.runs.left.push(left);
                    return Err(failed);
                }
            }
            Ok(None) => {}
        }
        ctx.take_back_to(counted);
        forget(ctx, &left);
    }
    Ok(None)
}

/// Reads what `left` says of its temporary file and opens the file to be gone on with after that;
/// `None` when it is not what was noted.
fn read_begun(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    left: &Partial,
) -> Result<Option<Begun>, Failed> {
    let found = dst.stat(&left.temp).at(Stage::Read)?;
    if temp_of(left).is_none() || found.kind != EntryKind::File || found.size < left.end {
        return Ok(None);
    }
    let mut reader = dst.open_read(&left.temp).at(Stage::Read)?.take(left.end);
    let mut tally = Tally::new(ctx.check.by);
    let mut hasher = Box::<Xxh3>::default();
    let mut buffer = vec![0; COPY_CHUNK];
    let mut at = 0;
    loop {
        ctx.check().at(Stage::Read)?;
        let got = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(got) => got,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let error = Error::io("read", left.temp.clone(), e);
                return Err(Failed::new(Stage::Read, error));
            }
        };
        hasher.update(&buffer[..got]);
        let counted = check::written(&mut tally, &buffer[..got]);
        ctx.add_bytes(counted, from.path, at == 0 && got == COPY_CHUNK);
        at += got as u64;
    }
    drop(reader);
    if at != left.end || hasher.digest() != left.xxh3 {
        return Ok(None);
    }
    let writer = dst.open_resumed(&left.temp, left.end).at(Stage::Write)?;
    Ok(Some(Begun {
        writer,
        at,
        tally,
        notes: Notes::of(ctx, left.clone(), hasher),
    }))
}

/// The temporary file of `left`, when its name is one a job gives: a path of the journal is deleted
/// and written to only then.
fn temp_of(left: &Partial) -> Option<&VPath> {
    let name = left.temp.file_name()?;
    temp_job(name).is_some().then_some(&left.temp)
}

/// Removes the temporary file of `left`. One that cannot be removed is a warning of the job.
pub(super) fn forget(ctx: &Ctx<'_>, left: &Partial) {
    let Some(temp) = temp_of(left) else {
        return;
    };
    let removed = ctx
        .provider(temp)
        .and_then(|provider| provider.delete_leaf(temp));
    if let Err(error) = removed {
        ctx.leftovers.note(error, Some(&left.source), temp);
    }
}

/// Removes the temporary files of `left`, of a job that is not to run again. It says of none that it
/// could not be removed: a drive that is not there keeps what is on it.
pub(crate) fn remove_left(vfs: &rf_vfs::Vfs, left: &[Partial]) {
    for temp in left.iter().filter_map(temp_of) {
        if let Ok(provider) = vfs.provider(temp) {
            let _ = provider.delete_leaf(temp);
        }
    }
}

/// Moves `reader`, which is at its start, to where the file that is gone on with ends.
pub(super) fn skip_to(
    reader: &mut dyn rf_vfs::ReadStream,
    at: u64,
    source: &VPath,
) -> Result<(), Failed> {
    reader
        .seek(SeekFrom::Start(at))
        .map(drop)
        .map_err(|e| Failed::new(Stage::Read, Error::io("read", source.clone(), e)))
}
