//! Tars being made, plain or packed as a whole: POSIX headers (`ustar`), with one of `pax` in front
//! where they have no room for what is to be said.
//!
//! A tar says the size of a file in front of it. What is small is read first, so that its size is
//! the right one; a large file that turns out to be shorter than it was is taken back.

use std::io::{self, Read, Write};
use std::time::UNIX_EPOCH;

use rf_core::Entry;
use rf_vfs::{LinkTarget, MakeStream, PackError, PackHow, Packing};

use super::packed::Packed;
use super::{Held, held, path_of, pour, target_of};

const BLOCK: usize = 512;
/// The largest number that the 11 digits of base 8 of a size or a time can say.
const MOST: u64 = (1 << 33) - 1;
/// How long a name in a header can be.
const NAME: usize = 100;

const FILE: u8 = b'0';
const LINK: u8 = b'2';
const DIR: u8 = b'5';
const PAX: u8 = b'x';

pub(super) struct TarPacking {
    to: Packed,
}

impl std::fmt::Debug for TarPacking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TarPacking").finish_non_exhaustive()
    }
}

/// What a header says.
struct Header<'a> {
    kind: u8,
    path: &'a str,
    target: &'a str,
    mode: u32,
    size: u64,
    /// Seconds since 1970.
    modified: i64,
}

impl Header<'_> {
    fn of<'a>(kind: u8, path: &'a str, entry: &Entry) -> Header<'a> {
        let seconds = |time: std::time::SystemTime| match time.duration_since(UNIX_EPOCH) {
            Ok(since) => i64::try_from(since.as_secs()).ok(),
            Err(before) => i64::try_from(before.duration().as_secs())
                .ok()
                .map(std::ops::Neg::neg),
        };
        Header {
            kind,
            path,
            target: "",
            mode: match kind {
                FILE => 0o644,
                LINK => 0o777,
                _ => 0o755,
            },
            size: 0,
            modified: entry.modified.and_then(seconds).unwrap_or(0),
        }
    }

    /// The header, after one of `pax` when it needs that.
    fn bytes(&self) -> Vec<u8> {
        let mut notes = Vec::new();
        for (key, text) in [("path", self.path), ("linkpath", self.target)] {
            if text.len() > NAME || !text.is_ascii() {
                note(&mut notes, key, text);
            }
        }
        if self.size > MOST {
            note(&mut notes, "size", &self.size.to_string());
        }
        let modified = u64::try_from(self.modified).ok().filter(|&at| at <= MOST);
        if modified.is_none() {
            note(&mut notes, "mtime", &self.modified.to_string());
        }
        let mut bytes = Vec::new();
        if !notes.is_empty() {
            let size = notes.len() as u64;
            bytes.extend(block(PAX, "PaxHeaders/item", "", 0o644, size, 0));
            bytes.extend(notes);
            bytes.resize(bytes.len().next_multiple_of(BLOCK), 0);
        }
        bytes.extend(block(
            self.kind,
            self.path,
            self.target,
            self.mode,
            if self.size > MOST { 0 } else { self.size },
            modified.unwrap_or(0),
        ));
        bytes
    }
}

/// A note of a `pax` header. The length in front of it counts itself.
fn note(notes: &mut Vec<u8>, key: &str, text: &str) {
    let rest = key.len() + text.len() + 3;
    let mut len = rest + 1;
    while len != rest + len.to_string().len() {
        len = rest + len.to_string().len();
    }
    notes.extend_from_slice(format!("{len} {key}={text}\n").as_bytes());
}

/// A header of the numbers and names given, which are cut to the room there is.
fn block(kind: u8, path: &str, target: &str, mode: u32, size: u64, modified: u64) -> [u8; BLOCK] {
    let mut block = [0; BLOCK];
    let mut put = |at: usize, bytes: &[u8]| block[at..at + bytes.len()].copy_from_slice(bytes);
    let cut = |text: &str| text.as_bytes()[..text.floor_char_boundary(NAME)].to_vec();
    put(0, &cut(path));
    put(100, format!("{:07o}\0", mode & 0o7777).as_bytes());
    // The user and the group: nobody knows on another machine who that is.
    put(108, b"0000000\0");
    put(116, b"0000000\0");
    put(124, format!("{size:011o}\0").as_bytes());
    put(136, format!("{modified:011o}\0").as_bytes());
    put(148, b"        ");
    put(156, &[kind]);
    put(157, &cut(target));
    put(257, b"ustar\x0000");
    let sum: u32 = block.iter().map(|&byte| u32::from(byte)).sum();
    block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    block
}

impl TarPacking {
    pub(super) fn new(into: Box<dyn MakeStream>, how: &PackHow) -> io::Result<TarPacking> {
        let to = Packed::new(into, how.format, how.strength)?;
        Ok(TarPacking { to })
    }

    fn put(&mut self, header: &Header<'_>) -> Result<(), PackError> {
        self.to
            .write_all(&header.bytes())
            .map_err(PackError::Archive)
    }

    /// Fills up the last block of a file of `size` bytes.
    fn fill(&mut self, size: u64) -> io::Result<()> {
        let over = size.next_multiple_of(BLOCK as u64) - size;
        io::copy(&mut io::repeat(0).take(over), &mut self.to).map(drop)
    }

    /// Writes a file that is `start` and what `from` gives after that, `size` bytes in all.
    fn put_large(
        &mut self,
        header: &Header<'_>,
        start: &[u8],
        from: &mut dyn Read,
    ) -> Result<(), PackError> {
        self.put(header)?;
        self.to.write_all(start).map_err(PackError::Archive)?;
        let rest = header.size - start.len() as u64;
        // What was added to it since its size was looked at is left out.
        if pour(&mut from.take(rest), &mut self.to)? < rest {
            return Err(PackError::Item(io::ErrorKind::UnexpectedEof.into()));
        }
        Ok(())
    }
}

impl Packing for TarPacking {
    fn dir(&mut self, name: &[String], entry: &Entry) -> Result<(), PackError> {
        let path = path_of(name) + "/";
        self.put(&Header::of(DIR, &path, entry))
    }

    fn link(
        &mut self,
        name: &[String],
        entry: &Entry,
        target: &LinkTarget,
    ) -> Result<(), PackError> {
        let target = target_of(target)?;
        let path = path_of(name);
        self.put(&Header {
            target: &target,
            ..Header::of(LINK, &path, entry)
        })
    }

    fn file(
        &mut self,
        name: &[String],
        entry: &Entry,
        mode: Option<u32>,
        from: &mut dyn Read,
    ) -> Result<(), PackError> {
        let path = path_of(name);
        let mut header = Header::of(FILE, &path, entry);
        header.mode = mode.unwrap_or(header.mode);
        match held(entry, from)? {
            Held::All(bytes) => {
                header.size = bytes.len() as u64;
                self.put(&header)?;
                self.to.write_all(&bytes).map_err(PackError::Archive)?;
            }
            Held::Start(start) => {
                header.size = entry.size.max(start.len() as u64);
                self.to.mark().map_err(PackError::Archive)?;
                if let Err(error) = self.put_large(&header, &start, from) {
                    self.to.back().map_err(PackError::Archive)?;
                    return Err(error);
                }
            }
        }
        self.fill(header.size).map_err(PackError::Archive)
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn MakeStream>> {
        // Two empty blocks end a tar.
        self.to.write_all(&[0; 2 * BLOCK])?;
        self.to.finish()
    }
}
