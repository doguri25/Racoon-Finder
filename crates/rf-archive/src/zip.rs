//! ZIP: the list is read here, the items are unpacked by the `zip` crate.
//!
//! The list is the central directory at the end of the file. It is read here because its names are
//! needed as they are (their encoding is told by all of them together, see
//! [`NameEncoding`](crate::NameEncoding)), and so that a zip split into parts reads as well: each
//! item there names the part it starts in.
//!
//! An item is given to the crate with a header made from the list, never the one in front of the
//! item: that one is often incomplete (its sizes follow the item), and a trick zip says there what
//! its list does not.

use std::io::{self, Chain, Cursor, Read, Seek, SeekFrom, Take};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use encoding_rs::EUC_KR;
use jiff::civil;
use jiff::tz::TimeZone;
use rf_core::{ArchiveProblem, Attributes, EntryKind};
use rf_vfs::{CancelToken, Password};
use self_cell::{MutBorrow, self_cell};
use zip::ZipReadOptions;
use zip::read::{ZipFile, read_zipfile_from_stream_with_options};
use zip::result::ZipError;

use crate::codec::Zstd;
use crate::index::{Item, Items, RawName};
use crate::source::{Parts, Source};
use crate::stream::{Backend, damaged};

const ITEM: [u8; 4] = *b"PK\x03\x04";
const LISTED: [u8; 4] = *b"PK\x01\x02";
const END: [u8; 4] = *b"PK\x05\x06";
const END_64: [u8; 4] = *b"PK\x06\x06";
const END_64_AT: [u8; 4] = *b"PK\x06\x07";

/// How long the end of the list is, without the comment after it.
const END_LEN: u64 = 22;
const END_64_AT_LEN: u64 = 20;
const END_64_LEN: u64 = 56;

/// The method that says that an item is locked with AES, and its extra field how it is packed.
const AES: u16 = 99;

/// Zstandard, by its number and by the one it had first.
const ZSTD: [u16; 2] = [93, 20];

const ENCRYPTED: u16 = 1;
const SIZES_FOLLOW: u16 = 1 << 3;
/// Locked by `PKWARE`'s own way, which nothing but its programs reads.
const STRONGLY_ENCRYPTED: u16 = 1 << 6;
const NAME_IS_UTF8: u16 = 1 << 11;

/// Reads the numbers of a record one after the other. Past its end each is 0.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (taken, rest) = self.0.split_first_chunk().unwrap_or((&[0; N], &[]));
        self.0 = rest;
        *taken
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }

    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }

    fn bytes(&mut self, len: usize) -> &'a [u8] {
        let (taken, rest) = self.0.split_at(len.min(self.0.len()));
        self.0 = rest;
        taken
    }
}

/// Where the list is.
#[derive(Debug)]
struct Directory {
    entries: u64,
    /// Its first and last byte in the whole file.
    at: u64,
    end: u64,
    /// How far everything is from where it says it is: something was put in front of the zip, as
    /// in a program that unpacks itself.
    shift: u64,
}

/// What unpacks an item.
#[derive(Clone, Debug)]
struct Body {
    /// Where its header is in the whole file.
    at: u64,
    packed: u64,
    size: u64,
    sum: u32,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    aes: Option<[u8; 7]>,
}

#[derive(Debug)]
struct Zip {
    parts: Parts,
    items: Vec<Body>,
}

fn broken() -> io::Error {
    ArchiveProblem::Damaged.into()
}

fn read_at<const N: usize>(source: &mut Source, at: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    source.seek(SeekFrom::Start(at))?;
    source.read_exact(&mut bytes).map_err(damaged)?;
    Ok(bytes)
}

/// The list of the zip in `parts`, and what opens its items.
pub(crate) fn open(parts: Parts, cancel: &CancelToken) -> io::Result<(Items, Arc<dyn Backend>)> {
    let mut source = parts.reader();
    let starts = parts.starts();
    let directory = find_directory(&mut source, parts.len(), &starts)?;
    let mut list = Items::default();
    let mut items = Vec::new();
    let mut at = directory.at;
    source.seek(SeekFrom::Start(at))?;
    let mut varying = Vec::new();
    while at + 46 <= directory.end {
        if items.len() % 1024 == 0 && cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut head = [0; 46];
        source.read_exact(&mut head).map_err(damaged)?;
        let mut head = Fields(&head);
        if head.take() != LISTED {
            break;
        }
        let made_by = head.u16();
        head.u16();
        let mut packed = Body {
            at: 0,
            packed: 0,
            size: 0,
            flags: head.u16(),
            method: head.u16(),
            time: head.u16(),
            date: head.u16(),
            sum: head.u32(),
            aes: None,
        };
        packed.packed = head.u32().into();
        packed.size = head.u32().into();
        let lengths = [head.u16(), head.u16(), head.u16()].map(usize::from);
        let mut part = u32::from(head.u16());
        head.u16();
        let attributes = head.u32();
        let mut from = u64::from(head.u32());
        varying.resize(lengths.iter().sum(), 0);
        source.read_exact(&mut varying).map_err(damaged)?;
        at += 46 + u64::try_from(varying.len()).unwrap_or(0);
        let (name, rest) = varying.split_at(lengths[0]);
        let extra = Extra::of(&rest[..lengths[1]], name, &mut packed, &mut from, &mut part);
        packed.at = starts
            .get(usize::try_from(part).unwrap_or(usize::MAX))
            .and_then(|start| start.checked_add(from)?.checked_add(directory.shift))
            .ok_or(ArchiveProblem::PartMissing)?;
        list.push(item_of(name, made_by, attributes, &packed, extra))?;
        items.push(packed);
    }
    if u64::try_from(items.len()).unwrap_or(0) < directory.entries {
        return Err(broken());
    }
    Ok((list, Arc::new(Zip { parts, items })))
}

/// Finds the list by the record at the end of the file.
fn find_directory(source: &mut Source, len: u64, starts: &[u64]) -> io::Result<Directory> {
    let tail_at = len.saturating_sub(END_LEN + u64::from(u16::MAX));
    let mut tail = Vec::new();
    source.seek(SeekFrom::Start(tail_at))?;
    source.read_to_end(&mut tail).map_err(damaged)?;
    // From the back, and first the one whose comment ends the file: a comment can have the bytes
    // of such a record in it.
    let comment = |at: usize| Fields(tail.get(at + 20..).unwrap_or_default()).u16();
    let ends = || {
        (0..=tail.len().saturating_sub(22))
            .rev()
            .filter(|&at| tail[at..].starts_with(&END) && at + 22 <= tail.len())
    };
    let end = ends()
        .find(|&at| at + 22 + usize::from(comment(at)) == tail.len())
        .or_else(|| ends().find(|&at| at + 22 + usize::from(comment(at)) < tail.len()))
        .ok_or_else(broken)?;
    let mut record = Fields(&tail[end + 4..]);
    let this_part = record.u16();
    let mut part = u32::from(record.u16());
    record.u16();
    let mut entries = u64::from(record.u16());
    let mut size = u64::from(record.u32());
    let mut from = u64::from(record.u32());
    let mut end = tail_at + u64::try_from(end).unwrap_or(0);
    let start_of = |part: u32| {
        starts
            .get(usize::try_from(part).unwrap_or(usize::MAX))
            .copied()
            .ok_or_else(|| io::Error::from(ArchiveProblem::PartMissing))
    };
    if let Some((at, record)) = find_end_64(source, end, start_of)? {
        let mut record = Fields(&record[20..]);
        part = record.u32();
        record.u64();
        entries = record.u64();
        size = record.u64();
        from = record.u64();
        end = at;
    } else if this_part != u16::MAX {
        start_of(this_part.into())?;
    }
    if entries == 0 {
        return Ok(Directory {
            entries,
            at: end,
            end,
            shift: 0,
        });
    }
    let said = start_of(part)?.checked_add(from);
    let before_end = end.checked_sub(size);
    for (at, shift) in [
        (said, Some(0)),
        (
            before_end,
            before_end
                .zip(said)
                .and_then(|(at, said)| at.checked_sub(said)),
        ),
    ] {
        let (Some(at), Some(shift)) = (at, shift) else {
            continue;
        };
        if at + 46 <= end && read_at::<4>(source, at)? == LISTED {
            return Ok(Directory {
                entries,
                at,
                end,
                shift,
            });
        }
    }
    Err(broken())
}

/// The larger record of a zip whose numbers do not fit in the one at `end`, and where it is.
fn find_end_64(
    source: &mut Source,
    end: u64,
    start_of: impl Fn(u32) -> io::Result<u64>,
) -> io::Result<Option<(u64, [u8; 56])>> {
    let Some(pointer_at) = end.checked_sub(END_64_AT_LEN) else {
        return Ok(None);
    };
    let pointer: [u8; 20] = read_at(source, pointer_at)?;
    let mut pointer = Fields(&pointer);
    if pointer.take() != END_64_AT {
        return Ok(None);
    }
    let part = pointer.u32();
    let from = pointer.u64();
    // Where it says it is, or right here when something is in front of the zip.
    let said = start_of(part)?.checked_add(from);
    for at in [said, pointer_at.checked_sub(END_64_LEN)]
        .into_iter()
        .flatten()
    {
        if at
            .checked_add(END_64_LEN)
            .is_none_or(|end| end > pointer_at)
        {
            continue;
        }
        let record: [u8; 56] = read_at(source, at)?;
        if record.starts_with(&END_64) {
            return Ok(Some((at, record)));
        }
    }
    Err(broken())
}

/// What the extra fields of an item tell of it.
#[derive(Default)]
struct Extra {
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    accessed: Option<SystemTime>,
    /// Its name in UTF-8, next to one in some other encoding.
    name: Option<Box<str>>,
}

impl Extra {
    /// Reads `fields`, and puts the numbers that did not fit where they belong.
    fn of(
        mut fields: &[u8],
        name: &[u8],
        packed: &mut Body,
        from: &mut u64,
        part: &mut u32,
    ) -> Extra {
        let mut extra = Extra::default();
        while fields.len() >= 4 {
            let mut head = Fields(fields);
            let (id, len) = (head.u16(), head.u16());
            let mut field = Fields(head.bytes(len.into()));
            fields = head.0;
            match id {
                0x0001 => {
                    for number in [&mut packed.size, &mut packed.packed, &mut *from] {
                        if *number == u32::MAX.into() && field.0.len() >= 8 {
                            *number = field.u64();
                        }
                    }
                    if *part == u16::MAX.into() && field.0.len() >= 4 {
                        *part = field.u32();
                    }
                }
                // The times of NTFS, to 100 ns.
                0x000a => {
                    field.u32();
                    while field.0.len() >= 4 {
                        let (tag, len) = (field.u16(), field.u16());
                        let mut times = Fields(field.bytes(len.into()));
                        if tag == 1 {
                            extra.modified = windows_time(times.u64());
                            extra.accessed = windows_time(times.u64());
                            extra.created = windows_time(times.u64());
                        }
                    }
                }
                // The time of Unix, in seconds.
                0x5455 if extra.modified.is_none() => {
                    if field.take::<1>()[0] & 1 != 0 && field.0.len() >= 4 {
                        extra.modified = unix_time(i32::from_le_bytes(field.take()).into());
                    }
                }
                0x7075 => {
                    field.take::<1>();
                    // Of the name it stands for: a program that renamed the item may not have
                    // known this one.
                    if field.u32() == crc32fast::hash(name) {
                        extra.name = std::str::from_utf8(field.0).ok().map(Into::into);
                    }
                }
                0x9901 => packed.aes = field.0.first_chunk().copied(),
                _ => {}
            }
        }
        extra
    }
}

fn unix_time(seconds: i64) -> Option<SystemTime> {
    let by = Duration::from_secs(seconds.unsigned_abs());
    if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(by)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(by)
    }
}

/// `ticks` of 100 ns since 1601; `None` for none.
fn windows_time(ticks: u64) -> Option<SystemTime> {
    const TO_1970: u64 = 11_644_473_600;
    if ticks == 0 {
        return None;
    }
    let seconds = i64::try_from(ticks / 10_000_000).ok()? - i64::try_from(TO_1970).ok()?;
    let rest = u32::try_from(ticks % 10_000_000).ok()? * 100;
    unix_time(seconds)?.checked_add(Duration::from_nanos(rest.into()))
}

/// The time of the system of a zip: the wall clock where it was made, taken for the one here.
fn dos_time(date: u16, time: u16) -> Option<SystemTime> {
    let part =
        |number: u16, shift: u32, bits: u32| i8::try_from(number >> shift & ((1 << bits) - 1));
    let year = i16::try_from(1980 + (date >> 9)).ok()?;
    let when = civil::DateTime::new(
        year,
        part(date, 5, 4).ok()?,
        part(date, 0, 5).ok()?,
        part(time, 11, 5).ok()?,
        part(time, 5, 6).ok()?,
        (part(time, 0, 5).ok()? * 2).min(59),
        0,
    )
    .ok()?;
    Some(when.to_zoned(TimeZone::system()).ok()?.timestamp().into())
}

/// The systems whose programs write a Unix mode: Unix and macOS.
const UNIX_MADE: [u16; 2] = [3, 19];

fn item_of(name: &[u8], made_by: u16, attributes: u32, packed: &Body, extra: Extra) -> Item {
    let unix = UNIX_MADE.contains(&(made_by >> 8));
    // A program of Windows can write a mode as well, and says so with this bit.
    let mode = (unix || attributes & 0x8000 != 0).then_some(attributes >> 16);
    let dos = if unix { 0 } else { attributes & 0xff };
    let name = match extra.name {
        Some(name) => RawName::Text(name),
        None if packed.flags & NAME_IS_UTF8 != 0 => match std::str::from_utf8(name) {
            Ok(name) => RawName::Text(name.into()),
            Err(_) => RawName::Bytes(name.into()),
        },
        None => RawName::Bytes(name.into()),
    };
    let backslash = !unix;
    let last = match &name {
        RawName::Bytes(bytes) => bytes.last().copied(),
        RawName::Text(text) => text.as_bytes().last().copied(),
    };
    let kind = match mode.map_or(0, |mode| mode & 0o170_000) {
        _ if last == Some(b'/') || (backslash && last == Some(b'\\')) => EntryKind::Dir,
        // With bytes it is a file, whatever it says.
        0o040_000 if packed.size == 0 => EntryKind::Dir,
        0 | 0o100_000 if dos & 0x10 != 0 && packed.size == 0 => EntryKind::Dir,
        0 | 0o040_000 | 0o100_000 => EntryKind::File,
        0o120_000 => EntryKind::Symlink,
        _ => EntryKind::Other,
    };
    let mut item = Item::new(name, kind);
    item.backslash = backslash;
    item.size = packed.size;
    item.modified = extra
        .modified
        .or_else(|| dos_time(packed.date, packed.time));
    item.created = extra.created;
    item.accessed = extra.accessed;
    for (bit, attribute) in [
        (0x01, Attributes::READONLY),
        (0x02, Attributes::HIDDEN),
        (0x04, Attributes::SYSTEM),
        (0x20, Attributes::ARCHIVE),
    ] {
        item.attributes.set(attribute, dos & bit != 0);
    }
    if unix && kind == EntryKind::File {
        // What a new file has on Windows; Unix knows no such bit.
        item.attributes |= Attributes::ARCHIVE;
        if mode.is_some_and(|mode| mode != 0 && mode & 0o222 == 0) {
            item.attributes |= Attributes::READONLY;
        }
    }
    if packed.flags & ENCRYPTED != 0 {
        item.attributes |= Attributes::ENCRYPTED;
    }
    item
}

impl Body {
    /// The bytes of the item with a header in front that says what the list says.
    fn reader(&self, parts: &Parts) -> io::Result<Valve> {
        let mut source = parts.reader();
        let head: [u8; 30] = read_at(&mut source, self.at)?;
        let mut head = Fields(&head);
        if head.take() != ITEM {
            return Err(broken());
        }
        head.bytes(22);
        let names = u64::from(head.u16()) + u64::from(head.u16());
        source.seek(SeekFrom::Start(self.at + 30 + names))?;

        let large = self.packed.max(self.size) >= u32::MAX.into();
        let short = |size: u64| {
            u32::try_from(size)
                .ok()
                .filter(|_| !large)
                .unwrap_or(u32::MAX)
        };
        let mut extra = Vec::new();
        if large {
            extra.extend([0x0001_u16.to_le_bytes(), 16_u16.to_le_bytes()].concat());
            extra.extend([self.size.to_le_bytes(), self.packed.to_le_bytes()].concat());
        }
        if let Some(aes) = self.aes {
            extra.extend([0x9901_u16.to_le_bytes(), 7_u16.to_le_bytes()].concat());
            extra.extend(aes);
        }
        let mut header = Vec::from(ITEM);
        for number in [51, self.flags, self.method, self.time, self.date] {
            header.extend(number.to_le_bytes());
        }
        for number in [self.sum, short(self.packed), short(self.size)] {
            header.extend(number.to_le_bytes());
        }
        header.extend(1_u16.to_le_bytes());
        header.extend(u16::try_from(extra.len()).unwrap_or(0).to_le_bytes());
        header.push(b'-');
        header.extend(extra);
        Ok(Valve {
            bytes: Cursor::new(header).chain(source.take(self.packed)),
            shut: Arc::default(),
        })
    }

    /// How the item is packed, under its lock.
    fn method(&self) -> u16 {
        self.aes
            .map_or(self.method, |aes| u16::from_le_bytes([aes[5], aes[6]]))
    }

    /// The item unpacked, with `password` when it is locked.
    fn unpacked(
        &self,
        parts: &Parts,
        password: Option<Vec<u8>>,
    ) -> io::Result<Box<dyn Read + Send>> {
        if !ZSTD.contains(&self.method()) {
            return Ok(Box::new(self.by_the_crate(parts, password, true)?));
        }
        // The crate gives the packed bytes, unlocked: an item that is only stored.
        let mut stored = self.clone();
        stored.size = self.packed;
        match &mut stored.aes {
            Some(aes) => aes[5..].fill(0),
            None => stored.method = 0,
        }
        let packed = stored.by_the_crate(parts, password, false)?;
        Ok(Box::new(Summed {
            guessed: packed.guessed,
            from: Zstd::new(packed),
            sum: crc32fast::Hasher::new(),
            // The second way AES locks an item has no sum: it checks the locked bytes.
            said: (self.aes.is_none_or(|aes| aes[0] != 2)).then_some(self.sum),
        }))
    }

    /// The item as the crate unpacks it, which checks its sum when `summed`.
    fn by_the_crate(
        &self,
        parts: &Parts,
        password: Option<Vec<u8>>,
        summed: bool,
    ) -> io::Result<Unpacked> {
        let valve = self.reader(parts)?;
        let shut = Arc::clone(&valve.shut);
        let mut options = ZipReadOptions::new()
            .ignore_crc32(!summed)
            .override_compressed_size(self.packed)
            .override_uncompressed_size(self.size);
        if self.flags & SIZES_FOLLOW != 0 {
            options = options.override_crc(self.sum);
        }
        // The old way to lock an item tells one wrong password of 256 only by its bytes.
        let guessed = password.is_some() && self.aes.is_none();
        let owner = Locked {
            valve: MutBorrow::new(valve),
            password,
        };
        let file = Opened::try_new(owner, |owner| {
            let options = options.password(owner.password.as_deref());
            read_zipfile_from_stream_with_options(owner.valve.borrow_mut(), options)
                .map_err(zip_error)?
                .ok_or_else(broken)
        })?;
        Ok(Unpacked {
            file,
            shut,
            guessed,
        })
    }
}

fn zip_error(error: ZipError) -> io::Error {
    match error {
        ZipError::Io(error) => damaged(error),
        ZipError::InvalidPassword => ArchiveProblem::PasswordWrong.into(),
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => {
            io::Error::new(io::ErrorKind::Unsupported, error)
        }
        _ => broken(),
    }
}

/// The packed bytes of an item, which end when they are shut: the crate reads an item it is done
/// with to its end, for the one that follows, and nothing follows here.
struct Valve {
    bytes: Chain<Cursor<Vec<u8>>, Take<Source>>,
    shut: Arc<AtomicBool>,
}

impl Read for Valve {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.shut.load(Ordering::Relaxed) {
            return Ok(0);
        }
        self.bytes.read(buf)
    }
}

/// What an unpacked item reads: its packed bytes, and the password for them.
struct Locked {
    valve: MutBorrow<Valve>,
    password: Option<Vec<u8>>,
}

type File<'a> = ZipFile<'a, Valve>;

self_cell!(
    struct Opened {
        owner: Locked,

        #[not_covariant]
        dependent: File,
    }
);

struct Unpacked {
    file: Opened,
    shut: Arc<AtomicBool>,
    guessed: bool,
}

impl Read for Unpacked {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file
            .with_dependent_mut(|_, file| file.read(buf))
            .map_err(|error| judged(error, self.guessed))
    }
}

/// What an error of an item's bytes tells. When its password was only `guessed` to be right, it was
/// not.
fn judged(error: io::Error, guessed: bool) -> io::Error {
    let error = damaged(error);
    match ArchiveProblem::of(&error) {
        Some(ArchiveProblem::Damaged) if guessed => ArchiveProblem::PasswordWrong.into(),
        _ => error,
    }
}

/// Bytes whose sum is checked at their end.
struct Summed<R> {
    from: R,
    sum: crc32fast::Hasher,
    said: Option<u32>,
    guessed: bool,
}

impl<R: Read> Read for Summed<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self
            .from
            .read(buf)
            .map_err(|error| judged(error, self.guessed))?;
        self.sum.update(&buf[..read]);
        let wrong = |said| said != self.sum.clone().finalize();
        if read == 0 && !buf.is_empty() && self.said.is_some_and(wrong) {
            return Err(judged(broken(), self.guessed));
        }
        Ok(read)
    }
}

impl Drop for Unpacked {
    fn drop(&mut self) {
        self.shut.store(true, Ordering::Relaxed);
    }
}

impl Backend for Zip {
    fn open(&self, at: usize, passwords: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        let item = self.items.get(at).ok_or_else(broken)?;
        if item.flags & STRONGLY_ENCRYPTED != 0 || (item.method == AES && item.aes.is_none()) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if item.flags & ENCRYPTED == 0 {
            return item.unpacked(&self.parts, None);
        }
        let mut problem = ArchiveProblem::PasswordNeeded;
        for password in passwords {
            for bytes in spellings(password) {
                match item.unpacked(&self.parts, Some(bytes)) {
                    Ok(unpacked) => return Ok(unpacked),
                    Err(error)
                        if ArchiveProblem::of(&error) == Some(ArchiveProblem::PasswordWrong) =>
                    {
                        problem = ArchiveProblem::PasswordWrong;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Err(problem.into())
    }
}

/// The bytes a password can have been typed as: a zip keeps none of what it was in, and programs
/// of Korean Windows take CP949.
fn spellings(password: &Password) -> Vec<Vec<u8>> {
    let text = password.text();
    let mut spellings = vec![text.as_bytes().to_vec()];
    let (korean, _, lost) = EUC_KR.encode(text);
    if !text.is_ascii() && !lost {
        spellings.push(korean.into_owned());
    }
    spellings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_what_they_were() {
        assert_eq!(unix_time(0), Some(SystemTime::UNIX_EPOCH));
        assert_eq!(
            unix_time(-1),
            SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(1))
        );
        assert_eq!(windows_time(0), None);
        assert_eq!(
            windows_time(116_444_736_000_000_010),
            SystemTime::UNIX_EPOCH.checked_add(Duration::from_micros(1))
        );
        // 2024-03-05 13:14:16
        let (date, time) = ((44 << 9) | (3 << 5) | 5, (13 << 11) | (14 << 5) | 8);
        let when = civil::date(2024, 3, 5)
            .at(13, 14, 16, 0)
            .to_zoned(TimeZone::system())
            .expect("a time");
        assert_eq!(dos_time(date, time), Some(when.timestamp().into()));
        assert_eq!(dos_time(0, 0), None, "no month 0");
        assert_eq!(dos_time(u16::MAX, u16::MAX), None);
    }

    #[test]
    fn a_korean_password_has_two_spellings() {
        assert_eq!(spellings(&Password::new("abc")), [b"abc".to_vec()]);
        assert_eq!(
            spellings(&Password::new("가")),
            ["가".as_bytes().to_vec(), vec![0xb0, 0xa1]]
        );
    }
}
