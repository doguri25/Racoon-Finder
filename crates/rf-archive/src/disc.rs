//! Images of discs. The two file systems they have say of each file where its bytes lie: ISO 9660
//! with its additions ([`iso`]), and UDF ([`udf`]), which a disc can have besides. Discs of Windows
//! do, with only a note to read in the older one.

mod iso;
mod udf;

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::Arc;

use rf_core::ArchiveProblem;
use rf_vfs::{CancelToken, Password};

use crate::index::{Item, Items};
use crate::source::{Parts, Source};
use crate::stream::{Backend, damaged};

/// Where the first name of what is on a disc is, and the names.
const MARK_AT: u64 = 0x8001;
const MARKS: [&[u8; 5]; 2] = [b"CD001", b"BEA01"];

const SECTOR: u64 = 2048;
/// How many bytes of folders and heads of files a disc can have.
const MAX_LIST: u64 = 1 << 30;
/// How many bytes one folder can have.
const MAX_FOLDER: u64 = 64 << 20;
/// How many pieces all the files can be in.
const MAX_AREAS: usize = 4 << 20;

/// Whether `file` is an image of a disc.
pub(crate) fn is_disc(file: &mut (impl Read + Seek)) -> io::Result<bool> {
    file.seek(SeekFrom::Start(MARK_AT))?;
    let mut mark = Vec::new();
    file.take(5).read_to_end(&mut mark)?;
    Ok(MARKS.iter().any(|known| mark == *known))
}

/// The list of the disc in `parts`, and what opens its items.
pub(crate) fn open(parts: Parts, cancel: &CancelToken) -> io::Result<(Items, Arc<dyn Backend>)> {
    let mut disc = Disc {
        source: parts.reader(),
        cancel: cancel.clone(),
        left: MAX_LIST,
    };
    let newer = udf::list(&mut disc);
    let list = match newer {
        Ok(Some(list)) => list,
        Err(error) if !says_of_the_bytes(&error) => return Err(error),
        newer => match (iso::list(&mut disc)?, newer) {
            (Some(list), _) => list,
            (None, Err(error)) => return Err(error),
            (None, _) => return Err(broken()),
        },
    };
    let files = Files {
        parts,
        areas: list.areas,
        ends: list.ends,
    };
    Ok((list.items, Arc::new(files)))
}

fn broken() -> io::Error {
    ArchiveProblem::Damaged.into()
}

/// Whether `error` is about what the bytes say, and not about reading them.
fn says_of_the_bytes(error: &io::Error) -> bool {
    ArchiveProblem::of(error) == Some(ArchiveProblem::Damaged)
        || error.kind() == io::ErrorKind::Unsupported
}

/// Reads the list of a disc.
struct Disc {
    source: Source,
    cancel: CancelToken,
    /// How many bytes it may still have.
    left: u64,
}

impl Disc {
    /// The `len` bytes at `at`, which must be there.
    fn bytes(&mut self, at: u64, len: u64) -> io::Result<Vec<u8>> {
        if self.cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.left = self
            .left
            .checked_sub(len)
            .filter(|_| len <= MAX_FOLDER)
            .ok_or_else(broken)?;
        self.source.seek(SeekFrom::Start(at))?;
        let mut bytes = Vec::new();
        self.source
            .by_ref()
            .take(len)
            .read_to_end(&mut bytes)
            .map_err(damaged)?;
        if u64::try_from(bytes.len()).unwrap_or(0) < len {
            return Err(broken());
        }
        Ok(bytes)
    }

    /// The bytes of `areas`, one after the other.
    fn gathered(&mut self, areas: &[Area]) -> io::Result<Vec<u8>> {
        let mut all = Vec::new();
        for area in areas {
            match *area {
                Area::Stored { at, len } => all.append(&mut self.bytes(at, len)?),
                _ => return Err(broken()),
            }
            if u64::try_from(all.len()).unwrap_or(0) > MAX_FOLDER {
                return Err(broken());
            }
        }
        Ok(all)
    }
}

/// A piece of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Area {
    Stored {
        at: u64,
        len: u64,
    },
    /// Zeros that the disc does not have.
    Zeros(u64),
    /// Bytes that are kept in a way this app does not read.
    Unread,
}

/// What is on a disc.
#[derive(Default)]
struct List {
    items: Items,
    areas: Vec<Area>,
    /// For each item where its areas end in `areas`; they start where the ones before end.
    ends: Vec<usize>,
}

impl List {
    fn push(&mut self, item: Item, areas: &[Area]) -> io::Result<()> {
        if self.areas.len() + areas.len() > MAX_AREAS {
            return Err(broken());
        }
        self.items.push(item)?;
        self.areas.extend_from_slice(areas);
        self.ends.push(self.areas.len());
        Ok(())
    }
}

struct Files {
    parts: Parts,
    areas: Vec<Area>,
    ends: Vec<usize>,
}

impl fmt::Debug for Files {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Files")
            .field("parts", &self.parts)
            .field("files", &self.ends.len())
            .finish_non_exhaustive()
    }
}

impl Files {
    fn areas_of(&self, at: usize) -> Range<usize> {
        let start = at.checked_sub(1).map_or(0, |before| self.ends[before]);
        start..self.ends[at]
    }
}

impl Backend for Files {
    fn open(&self, at: usize, _: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        let mut areas = self.areas[self.areas_of(at)].to_vec();
        if areas.contains(&Area::Unread) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        areas.reverse();
        Ok(Box::new(Pieces {
            source: self.parts.reader(),
            areas,
        }))
    }
}

/// Reads the pieces of a file one after the other.
struct Pieces {
    source: Source,
    /// What is still to read: the next one is the last.
    areas: Vec<Area>,
}

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(area) = self.areas.last_mut() {
            let (from, left) = match area {
                Area::Stored { at, len } => (Some(at), len),
                Area::Zeros(len) => (None, len),
                Area::Unread => return Err(io::ErrorKind::Unsupported.into()),
            };
            if *left == 0 {
                self.areas.pop();
                continue;
            }
            let want = usize::try_from(*left).map_or(buf.len(), |left| left.min(buf.len()));
            let buf = &mut buf[..want];
            let read = if let Some(at) = from {
                self.source.seek(SeekFrom::Start(*at))?;
                let read = self.source.read(buf)?;
                if read == 0 && want > 0 {
                    return Err(broken());
                }
                *at += u64::try_from(read).unwrap_or(0);
                read
            } else {
                buf.fill(0);
                want
            };
            *left -= u64::try_from(read).unwrap_or(0);
            return Ok(read);
        }
        Ok(0)
    }
}
