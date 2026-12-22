//! A zip that is there already, made again with changes.
//!
//! What stays is not unpacked: an item is moved with the header in front of it and the sizes behind
//! it, byte for byte, and its record in the list stays as it is but for the place it names. So
//! names in an old encoding, fields nobody knows and locks nobody has the password of all come
//! through. An item that gets another name gets it in both places, in UTF-8.
//!
//! The new items are written behind these by [`ZipPacking`](super::zip::ZipPacking), with a list of
//! their own, which is put together with the one that stays at the end.

use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};

use rf_core::{ArchiveProblem, EntryKind};
use rf_vfs::MakeStream;

use super::Anew;
use crate::changes::Fate;
use crate::fields::Fields;
use crate::names::NameEncoding;
use crate::source::Source;
use crate::zip::{
    Body, Directory, END, END_64, END_64_AT, ITEM, LISTED, NAME_IS_UTF8, SIZES_FOLLOW, Zip,
    find_directory,
};

/// How many bytes are moved at a time.
const PIECE: usize = 1 << 20;
/// How long a header is, and a record of the list, without the name and what else varies.
const HEADER: usize = 30;
const RECORD: usize = 46;
/// What the sizes behind an item can start with.
const SIZES: [u8; 4] = *b"PK\x07\x08";

/// Extra fields: the numbers that do not fit in 32 bits, and the comment and the name in UTF-8.
const LARGE: u16 = 0x0001;
const COMMENT: u16 = 0x6375;
const NAME: u16 = 0x7075;

/// The list of what stays, for the end of the file.
pub(super) struct Kept {
    records: Vec<u8>,
    count: u64,
    comment: Vec<u8>,
}

fn broken() -> io::Error {
    ArchiveProblem::Damaged.into()
}

/// What moves the bytes of a zip into a new one.
struct Mover<'a, 'b> {
    source: Source,
    to: BufWriter<Box<dyn MakeStream>>,
    /// How many bytes `to` has.
    len: u64,
    piece: Vec<u8>,
    anew: &'a mut Anew<'b>,
}

impl Mover<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.len += u64::try_from(bytes.len()).unwrap_or(0);
        self.to.write_all(bytes)
    }

    /// Moves the bytes from `at` up to `end`.
    fn take(&mut self, at: u64, end: u64) -> io::Result<()> {
        self.source.seek(SeekFrom::Start(at))?;
        let mut left = end - at;
        while left > 0 {
            if self.anew.cancel.is_cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let most = usize::try_from(left).map_or(PIECE, |left| left.min(PIECE));
            let read = self.source.read(&mut self.piece[..most])?;
            if read == 0 {
                return Err(broken());
            }
            self.to.write_all(&self.piece[..read])?;
            let read = u64::try_from(read).unwrap_or(0);
            self.len += read;
            left -= read;
            (self.anew.moved)(read);
        }
        Ok(())
    }

    /// Moves `item` with its header, under the name `name` when it gets one, and gives where it
    /// ended.
    fn item(&mut self, item: &Body, name: Option<&[u8]>, end: u64) -> io::Result<u64> {
        let mut head = [0; HEADER];
        self.source.seek(SeekFrom::Start(item.at))?;
        self.source.read_exact(&mut head)?;
        if !head.starts_with(&ITEM) {
            return Err(broken());
        }
        let mut lengths = Fields::at(&head, 26);
        let (named, more) = (usize::from(lengths.u16()), usize::from(lengths.u16()));
        let bytes = item.at + size_of(HEADER + named + more);
        let past = bytes
            .checked_add(item.packed)
            .filter(|&past| past <= end)
            .ok_or_else(broken)?;
        let past = past + self.sizes_at(item, past, end)?;
        let Some(name) = name else {
            self.take(item.at, past)?;
            return Ok(past);
        };
        let mut varying = vec![0; named + more];
        self.source
            .seek(SeekFrom::Start(item.at + size_of(HEADER)))?;
        self.source.read_exact(&mut varying)?;
        let mut extra = Vec::new();
        for (id, field) in fields(&varying[named..]) {
            if id != Some(NAME) {
                extra.extend(field);
            }
        }
        put(&mut head, 6, flags_for(name, item.flags).to_le_bytes());
        put(&mut head, 26, short(name.len())?);
        put(&mut head, 28, short(extra.len())?);
        self.write(&head)?;
        self.write(name)?;
        self.write(&extra)?;
        self.take(bytes, past)?;
        Ok(past)
    }

    /// How long the sum and the sizes are that follow `item`, at `at`: they were not known when its
    /// header was written.
    fn sizes_at(&mut self, item: &Body, at: u64, end: u64) -> io::Result<u64> {
        if item.flags & SIZES_FOLLOW == 0 {
            return Ok(0);
        }
        let mut bytes = Vec::new();
        self.source.seek(SeekFrom::Start(at))?;
        let most = (end - at).min(24);
        (&mut self.source).take(most).read_to_end(&mut bytes)?;
        let marked = bytes.starts_with(&SIZES);
        let sizes = |large: bool| {
            let mut sizes = Fields::at(&bytes, if marked { 4 } else { 0 });
            let sum = sizes.u32();
            let mut size = || {
                if large {
                    sizes.u64()
                } else {
                    sizes.u32().into()
                }
            };
            (sum, size(), size())
        };
        let said = (item.sum, item.packed, item.size);
        let len = match (marked, sizes(true) == said, sizes(false) == said) {
            // Whether they are large is told by nothing else.
            (true, true, false) => 24,
            (true, ..) => 16,
            (false, _, true) => 12,
            (false, true, false) => 20,
            (false, false, false) => 0,
        };
        Ok(len.min(size_of(bytes.len())))
    }
}

/// Moves what stays of `zip` into `into`, and leaves that behind it.
pub(super) fn start(
    zip: &Zip,
    into: Box<dyn MakeStream>,
    anew: &mut Anew<'_>,
) -> io::Result<(Box<dyn MakeStream>, Kept)> {
    let fates = &anew.fates.of;
    let items = anew.items;
    let names: Vec<Option<Vec<u8>>> = fates
        .iter()
        .zip(items)
        .map(|(fate, item)| match fate {
            Fate::Moves(to) => Some(name_of(to, item.kind == EntryKind::Dir)),
            Fate::Stays | Fate::Goes => None,
        })
        .collect();
    // In the order they are in the file, which is most often the one of the list.
    let mut order: Vec<usize> = (0..zip.items.len())
        .filter(|&at| fates[at] != Fate::Goes)
        .collect();
    order.sort_by_key(|&at| zip.items[at].at);

    let Directory { at: end, .. } = zip.directory;
    let mut mover = Mover {
        source: zip.parts.reader(),
        to: BufWriter::with_capacity(PIECE, into),
        len: 0,
        piece: vec![0; PIECE],
        anew,
    };
    // A program that unpacks what is behind it, most often nothing.
    let first = zip.items.iter().map(|item| item.at).min();
    let mut past = first.map_or(end, |first| first.min(end));
    mover.take(0, past)?;
    let mut places = vec![0; zip.items.len()];
    for at in order {
        let item = &zip.items[at];
        // Two items in the same bytes: a trick, which would grow with each change.
        if item.at < past {
            return Err(broken());
        }
        places[at] = mover.len;
        past = mover.item(item, names[at].as_deref(), end)?;
    }
    let Mover { mut source, to, .. } = mover;

    let mut kept = Kept {
        records: Vec::new(),
        count: 0,
        comment: zip.directory.comment.clone(),
    };
    source.seek(SeekFrom::Start(end))?;
    let mut varying = Vec::new();
    for (at, name) in names.iter().enumerate() {
        let mut head = [0; RECORD];
        source.read_exact(&mut head)?;
        let mut lengths = Fields::at(&head, 28);
        let lengths = [lengths.u16(), lengths.u16(), lengths.u16()].map(usize::from);
        varying.resize(lengths.iter().sum(), 0);
        source.read_exact(&mut varying)?;
        if !head.starts_with(&LISTED) {
            return Err(broken());
        }
        if fates[at] == Fate::Goes {
            continue;
        }
        let record = Record {
            head,
            name: &varying[..lengths[0]],
            extra: &varying[lengths[0]..][..lengths[1]],
            comment: &varying[lengths[0] + lengths[1]..],
        };
        record.moved(places[at], name.as_deref(), &mut kept.records)?;
        kept.count += 1;
    }
    Ok((
        to.into_inner().map_err(io::IntoInnerError::into_error)?,
        kept,
    ))
}

/// A record of the list.
struct Record<'a> {
    head: [u8; RECORD],
    name: &'a [u8],
    extra: &'a [u8],
    comment: &'a [u8],
}

impl Record<'_> {
    /// Adds the record to `to` as it is for the item at `at`, with the name `name` when it gets
    /// one.
    fn moved(mut self, at: u64, name: Option<&[u8]>, to: &mut Vec<u8>) -> io::Result<()> {
        let flags = Fields::at(&self.head, 8).u16();
        let mut comment = self.comment.to_vec();
        let mut dropped = Vec::new();
        if let Some(name) = name {
            let flags_now = flags_for(name, flags);
            put(&mut self.head, 8, flags_now.to_le_bytes());
            dropped.push(NAME);
            // The flag tells what the comment is in as well.
            if flags_now != flags && !comment.is_ascii() {
                let encoding = NameEncoding::guess(std::iter::once(&*comment));
                comment = encoding.read(&comment).into_bytes();
                dropped.push(COMMENT);
            }
        }
        let name = name.unwrap_or(self.name);

        let short_place = u32::try_from(at).ok().filter(|&at| at != u32::MAX);
        let mut sizes = Fields::at(&self.head, 20);
        let large = [sizes.u32(), sizes.u32()].map(|size| size == u32::MAX);
        put(
            &mut self.head,
            42,
            short_place.unwrap_or(u32::MAX).to_le_bytes(),
        );
        // Its one part.
        put(&mut self.head, 34, [0; 2]);
        let mut extra: Vec<u8> = Vec::new();
        let mut numbers = Vec::new();
        for (id, field) in fields(self.extra) {
            match id {
                // The size, the packed size, the place: each only when it is not in the record.
                Some(LARGE) => {
                    let sizes = 8 * large.iter().filter(|&&large| large).count();
                    numbers = field[4..].iter().copied().take(sizes).collect();
                }
                Some(id) if dropped.contains(&id) => {}
                _ => extra.extend(field),
            }
        }
        if short_place.is_none() {
            numbers.extend(at.to_le_bytes());
        }
        let mut all = Vec::new();
        if !numbers.is_empty() {
            all.extend(LARGE.to_le_bytes());
            all.extend(short(numbers.len())?);
            all.extend(numbers);
        }
        all.extend(extra);
        for (at, len) in [(28, name.len()), (30, all.len()), (32, comment.len())] {
            put(&mut self.head, at, short(len)?);
        }
        to.extend(self.head);
        to.extend(name);
        to.extend(all);
        to.extend(comment);
        Ok(())
    }
}

/// Puts the list of what stayed in front of the one of the zip in `made`, which has only what was
/// added.
pub(super) fn join(mut made: Box<dyn MakeStream>, kept: &Kept) -> io::Result<Box<dyn MakeStream>> {
    let len = made.seek(SeekFrom::End(0))?;
    let Directory {
        entries, at, end, ..
    } = find_directory(&mut made, len, &[0])?;
    made.seek(SeekFrom::Start(at))?;
    let mut added = Vec::new();
    (&mut made).take(end - at).read_to_end(&mut added)?;
    made.seek(SeekFrom::Start(at))?;

    let mut to = BufWriter::with_capacity(PIECE, made);
    to.write_all(&kept.records)?;
    to.write_all(&added)?;
    let size = size_of(kept.records.len() + added.len());
    let count = kept.count + entries;
    to.write_all(&end_of(at, size, count, &kept.comment)?)?;
    let mut made = to.into_inner().map_err(io::IntoInnerError::into_error)?;
    made.cut()?;
    Ok(made)
}

/// What ends a zip whose list of `count` items is at `at` and `size` bytes long.
fn end_of(at: u64, size: u64, count: u64, comment: &[u8]) -> io::Result<Vec<u8>> {
    let mut end = Vec::new();
    let short_count = u16::try_from(count).ok().filter(|&count| count != u16::MAX);
    let [short_size, short_at] = [size, at].map(|number| {
        u32::try_from(number)
            .ok()
            .filter(|&short| short != u32::MAX)
    });
    if short_count.is_none() || short_size.is_none() || short_at.is_none() {
        end.extend(END_64);
        end.extend(44_u64.to_le_bytes());
        end.extend([45_u16, 45].map(u16::to_le_bytes).concat());
        end.extend([0; 8]);
        end.extend([count, count, size, at].map(u64::to_le_bytes).concat());
        end.extend(END_64_AT);
        end.extend([0; 4]);
        end.extend((at + size).to_le_bytes());
        end.extend(1_u32.to_le_bytes());
    }
    end.extend(END);
    end.extend([0; 4]);
    let count = short_count.unwrap_or(u16::MAX);
    end.extend([count, count].map(u16::to_le_bytes).concat());
    for number in [short_size, short_at] {
        end.extend(number.unwrap_or(u32::MAX).to_le_bytes());
    }
    end.extend(short(comment.len())?);
    end.extend(comment);
    Ok(end)
}

/// The name of an item with these on the way to it.
fn name_of(way: &[String], dir: bool) -> Vec<u8> {
    let mut name = super::path_of(way);
    if dir {
        name.push('/');
    }
    name.into_bytes()
}

/// `flags` for an item with the name `name`.
fn flags_for(name: &[u8], flags: u16) -> u16 {
    if name.is_ascii() {
        flags & !NAME_IS_UTF8
    } else {
        flags | NAME_IS_UTF8
    }
}

/// The extra fields in `all`, each whole, with its number. What is no field at the end has none.
fn fields(mut all: &[u8]) -> impl Iterator<Item = (Option<u16>, &[u8])> {
    std::iter::from_fn(move || {
        if all.is_empty() {
            return None;
        }
        let mut head = Fields(all);
        let (id, len) = (head.u16(), usize::from(head.u16()));
        let whole = all.len() >= 4 + len;
        let (field, rest) = all.split_at(if whole { 4 + len } else { all.len() });
        all = rest;
        Some((whole.then_some(id), field))
    })
}

/// Writes `bytes` over what is at `at` in `head`.
fn put<const N: usize>(head: &mut [u8], at: usize, bytes: [u8; N]) {
    head[at..at + N].copy_from_slice(&bytes);
}

/// A length as a header has it.
fn short(len: usize) -> io::Result<[u8; 2]> {
    let len = u16::try_from(len).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidFilename,
            "the name is longer than a zip can have",
        )
    })?;
    Ok(len.to_le_bytes())
}

fn size_of(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(0)
}
