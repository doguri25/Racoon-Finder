//! The commands of SFTP. Each waits for its answer, and one answer is as good as another: the connection
//! goes on after what the server would not do.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rf_core::{Entry, EntryKind, RemoteProblem};
use rf_vfs::DiskSpace;
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error;
use russh_sftp::protocol::{FileAttributes, OpenFlags, SftpHandle};

use super::Line;
use super::brake::{Brake, Pulls};
use super::flow::{Inbox, Outbox, Reading, Writing};
use crate::answers::{self, Fault};
use crate::session::{At, Can, Download, Opened, Put, RawEntry, Session, Upload};
use crate::stop::{OnPull, Stop, Why};

/// What a piece of a file is long where the server says nothing: every server takes that.
pub(super) const USUAL: usize = 32 * 1024;

/// A longer one does not fit into a packet that every server takes, with what else is in it.
const LONGEST: usize = 255 * 1024;

/// How many pieces are under way at once at most.
pub(super) const OVERLAP: usize = 16;

/// A file is gone on with so far before the place where it broke off at least.
const STEPS_BACK: u64 = 1024 * 1024;

/// The number of a status that says that there is no more.
const END: u32 = 1;

/// What is known once a channel is there.
pub(super) struct Parts {
    pub(super) raw: Arc<RawSftpSession>,
    /// Whether it puts a file in the place of another in one go.
    pub(super) replaces: bool,
    pub(super) tells_room: bool,
    /// How much it gives and takes at once. 0 where it does not say.
    pub(super) most_read: u64,
    pub(super) most_written: u64,
}

/// A channel with files. What the fields are for when they are dropped, they are for in this order.
pub(super) struct Files {
    parts: Parts,
    brake: Brake,
    stop: Stop,
    /// Whether a file is on its way, and not all of it has come.
    is_at_file: bool,
    _ends: (OnPull, Pulls),
    line: Arc<Line>,
}

impl Drop for Files {
    fn drop(&mut self) {
        // One that lay idle is not wanted any more, nor is its connection.
        if self.is_at_file || self.stop.why() == Some(Why::Cancelled) {
            self.line.rest();
        }
    }
}

impl std::fmt::Debug for Files {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Files")
    }
}

/// Why something was not done, without a word of the server's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fail {
    Status(u32),
    Problem(RemoteProblem),
    /// Somebody has ended it.
    Stopped,
}

impl Fail {
    pub(super) const ODD: Fail = Fail::Problem(RemoteProblem::Odd);

    pub(super) fn is_end(self) -> bool {
        self == Fail::Status(END)
    }
}

impl From<Error> for Fail {
    fn from(error: Error) -> Fail {
        match error {
            Error::Status(status) => Fail::Status(status.status_code as u32),
            Error::Timeout => Fail::Problem(RemoteProblem::Slow),
            Error::UnexpectedPacket => Fail::ODD,
            Error::IO(_) | Error::Limited(_) | Error::UnexpectedBehavior(_) => {
                Fail::Problem(RemoteProblem::Lost)
            }
        }
    }
}

impl From<Fail> for io::Error {
    fn from(fail: Fail) -> io::Error {
        match fail {
            Fail::Status(number) => answers::sftp(number),
            Fail::Problem(problem) => problem.into(),
            Fail::Stopped => io::ErrorKind::ConnectionAborted.into(),
        }
    }
}

impl Files {
    pub(super) fn new(
        parts: Parts,
        line: Arc<Line>,
        brake: Brake,
        stop: Stop,
        ends: (OnPull, Pulls),
    ) -> Files {
        Files {
            parts,
            brake,
            stop,
            is_at_file: false,
            _ends: ends,
            line,
        }
    }

    pub(super) fn is_at_file(&mut self, is_at_file: bool) {
        self.is_at_file = is_at_file;
    }

    /// Waits for `work`.
    pub(super) fn ask<T, E>(&self, work: impl Future<Output = Result<T, E>>) -> Result<T, Fail>
    where
        Fail: From<E>,
    {
        let done = self
            .line
            .engine
            .wait(&self.brake, async { Ok(work.await.map_err(Fail::from)) });
        if self.stop.why() == Some(Why::Slow) {
            self.line.doubt();
        }
        done.unwrap_or(Err(Fail::Stopped))
    }

    /// Lets the server close `handle`. What comes of it is of no interest.
    pub(super) fn close(&self, handle: SftpHandle) {
        self.line.engine.post(self.parts.raw.close(handle));
    }

    fn open_file(&self, path: &[u8], flags: OpenFlags) -> Result<SftpHandle, Fail> {
        let opened = self
            .parts
            .raw
            .open(path.to_vec(), flags, FileAttributes::empty());
        Ok(self.ask(opened)?.handle)
    }

    /// The answer to a file that could not be opened: with this, when it is still of use.
    fn back<T>(self: Box<Self>, fail: Fail) -> Opened<T> {
        let error = io::Error::from(fail);
        let lives = !Fault::of(&error, self.stop.why()).ends_connection();
        Err((error, lives.then_some(self as Box<dyn Session>)))
    }

    /// Cuts the open file `handle` off at `len`, so that what comes next comes right behind that.
    fn cut(&self, handle: &SftpHandle, path: &[u8], len: u64) -> Result<(), Fail> {
        let raw = &self.parts.raw;
        let size = || Ok::<_, Fail>(self.ask(raw.fstat(handle.clone()))?.attrs.size);
        let there = size()?;
        if there == Some(len) {
            return Ok(());
        }
        // It would have a hole.
        if there.is_none_or(|there| there < len) {
            return Err(Fail::Status(4));
        }
        let to = || FileAttributes {
            size: Some(len),
            ..FileAttributes::empty()
        };
        if let Err(Fail::Status(_)) = self.ask(raw.fsetstat(handle.clone(), to())) {
            self.ask(raw.setstat(path.to_vec(), to()))?;
        }
        // Some say that they have done it. Behind the new end would be what was there before.
        if size()? == Some(len) {
            Ok(())
        } else {
            Err(Fail::Status(4))
        }
    }

    fn list_all(
        &self,
        dir: &SftpHandle,
        each: &mut dyn FnMut(RawEntry) -> io::Result<()>,
    ) -> io::Result<()> {
        loop {
            let batch = match self.ask(self.parts.raw.readdir(dir.clone())) {
                Ok(batch) => batch.files,
                Err(fail) if fail.is_end() => return Ok(()),
                Err(fail) => return Err(fail.into()),
            };
            // Nothing more is the end as well, or it would be asked for ever.
            if batch.is_empty() {
                return Ok(());
            }
            for file in batch {
                let name = file.filename.into_bytes();
                if name != b"." && name != b".." {
                    let entry = entry(&file.attrs, &file.longname);
                    each(RawEntry { name, entry })?;
                }
            }
        }
    }
}

impl Session for Files {
    fn list(
        &mut self,
        dir: At<'_>,
        each: &mut dyn FnMut(RawEntry) -> io::Result<()>,
    ) -> io::Result<()> {
        let dir = self.ask(self.parts.raw.opendir(path(dir)))?.handle;
        let listed = self.list_all(&dir, each);
        self.close(dir);
        listed
    }

    fn stat(&mut self, at: At<'_>) -> io::Result<Entry> {
        let found = self.ask(self.parts.raw.lstat(path(at)))?;
        Ok(entry(&found.attrs, ""))
    }

    fn stat_following(&mut self, at: At<'_>) -> io::Result<Entry> {
        let found = self.ask(self.parts.raw.stat(path(at)))?;
        Ok(entry(&found.attrs, ""))
    }

    fn read_link(&mut self, at: At<'_>) -> io::Result<Vec<u8>> {
        let mut names = self.ask(self.parts.raw.readlink(path(at)))?.files;
        match (names.pop(), names.is_empty()) {
            (Some(target), true) => Ok(target.filename.into_bytes()),
            _ => Err(Fail::ODD.into()),
        }
    }

    fn make_dir(&mut self, at: At<'_>) -> io::Result<()> {
        self.ask(self.parts.raw.mkdir(path(at), FileAttributes::empty()))?;
        Ok(())
    }

    fn rename(&mut self, from: At<'_>, to: At<'_>, replace: bool) -> io::Result<()> {
        let (from, to, raw) = (path(from), path(to), &self.parts.raw);
        if !replace {
            self.ask(raw.rename(from, to))?;
        } else if self.parts.replaces {
            self.ask(raw.posix_rename(from, to))?;
        } else {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(())
    }

    fn remove(&mut self, at: At<'_>, dir: bool) -> io::Result<()> {
        if dir {
            self.ask(self.parts.raw.rmdir(path(at)))?;
        } else {
            self.ask(self.parts.raw.remove(path(at)))?;
        }
        Ok(())
    }

    fn read(self: Box<Self>, at: At<'_>, from: u64) -> Opened<Box<dyn Download>> {
        let handle = match self.open_file(&path(at), OpenFlags::READ) {
            Ok(handle) => handle,
            Err(fail) => return self.back(fail),
        };
        let raw = Arc::clone(&self.parts.raw);
        let mut inbox = Inbox::new(raw, handle.clone(), from, piece(self.parts.most_read));
        let found = match self.ask(inbox.begin()) {
            Ok(found) if kind(&found, "") == EntryKind::Dir => Err(Fail::Status(4)),
            Ok(found) => Ok(found.size),
            // The file tells by itself where it ends.
            Err(Fail::Status(_)) => Ok(None),
            Err(fail) => Err(fail),
        };
        match found {
            Ok(len) => inbox.expect(len),
            Err(fail) => {
                // What is under way goes before the connection does.
                drop(inbox);
                self.close(handle);
                return self.back(fail);
            }
        }
        Ok(Box::new(Reading::new(self, inbox)))
    }

    fn write(self: Box<Self>, at: At<'_>, how: Put, _: Option<u64>) -> Opened<Box<dyn Upload>> {
        let (path, flags) = (path(at), OpenFlags::WRITE);
        let (flags, from) = match how {
            Put::New => (flags | OpenFlags::CREATE | OpenFlags::EXCLUDE, 0),
            Put::Empty => (flags | OpenFlags::CREATE | OpenFlags::TRUNCATE, 0),
            Put::From(from) => (flags, from),
        };
        let handle = match self.open_file(&path, flags) {
            Ok(handle) => handle,
            Err(fail) => return self.back(fail),
        };
        if matches!(how, Put::From(_))
            && let Err(fail) = self.cut(&handle, &path, from)
        {
            self.close(handle);
            return self.back(fail);
        }
        let raw = Arc::clone(&self.parts.raw);
        let outbox = Outbox::new(raw, handle, from, piece(self.parts.most_written));
        Ok(Box::new(Writing::new(self, outbox)))
    }

    /// Few servers can, and those only since a short time.
    fn copy_here(&mut self, _: At<'_>, _: At<'_>) -> io::Result<bool> {
        Ok(false)
    }

    fn set_modified(&mut self, at: At<'_>, time: SystemTime) -> io::Result<bool> {
        // It knows whole seconds, from 1970 until 2106.
        let seconds = time.duration_since(UNIX_EPOCH).ok();
        let Some(seconds) = seconds.and_then(|time| u32::try_from(time.as_secs()).ok()) else {
            return Ok(false);
        };
        let times = FileAttributes {
            // The one is not set without the other.
            atime: Some(seconds),
            mtime: Some(seconds),
            ..FileAttributes::empty()
        };
        self.ask(self.parts.raw.setstat(path(at), times))?;
        Ok(true)
    }

    fn room(&mut self, at: At<'_>) -> io::Result<Option<DiskSpace>> {
        if !self.parts.tells_room {
            return Ok(None);
        }
        let told = self.ask(self.parts.raw.statvfs(path(at)))?;
        let block = if told.fragment_size == 0 {
            told.block_size
        } else {
            told.fragment_size
        };
        Ok(Some(DiskSpace {
            total: told.blocks.saturating_mul(block),
            free: told.blocks_free.saturating_mul(block),
            available: told.blocks_avail.saturating_mul(block),
        }))
    }

    fn can(&self) -> Can {
        let under_way = piece(self.parts.most_written).saturating_mul(OVERLAP);
        Can {
            // This version says nothing of it.
            says_utf8: false,
            keeps_times: true,
            copies: false,
            resumes: Some(STEPS_BACK.max(under_way as u64)),
        }
    }
}

/// How long a piece of a file can be when the server says that it takes `most`.
fn piece(most: u64) -> usize {
    match usize::try_from(most) {
        Ok(0) => USUAL,
        Ok(most) => most.min(LONGEST),
        Err(_) => LONGEST,
    }
}

fn path(at: At<'_>) -> Vec<u8> {
    if at.0.is_empty() {
        return b"/".to_vec();
    }
    at.0.iter()
        .flat_map(|name| [b"/", &name[..]])
        .flatten()
        .copied()
        .collect()
}

/// What the server says of an item. `line` is what it shows to people, where it says that.
fn entry(found: &FileAttributes, line: &str) -> Entry {
    let mut entry = Entry::new("", kind(found, line));
    entry.size = found.size.unwrap_or_default();
    let seconds = found.mtime.map(|time| Duration::from_secs(time.into()));
    entry.modified = seconds.map(|time| UNIX_EPOCH + time);
    entry
}

/// The kind is in the mode, as on Unix. Where that is missing, the line for people begins with it.
fn kind(found: &FileAttributes, line: &str) -> EntryKind {
    const KIND: u32 = 0o170_000;

    match found.permissions.map(|mode| mode & KIND) {
        Some(0o040_000) => EntryKind::Dir,
        Some(0o100_000) => EntryKind::File,
        Some(0o120_000) => EntryKind::Symlink,
        None | Some(0) => match line.as_bytes().first() {
            Some(b'd') => EntryKind::Dir,
            Some(b'-') => EntryKind::File,
            Some(b'l') => EntryKind::Symlink,
            _ => EntryKind::Other,
        },
        Some(_) => EntryKind::Other,
    }
}
