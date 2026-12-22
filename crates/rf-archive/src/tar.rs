//! TAR, plain or packed as a whole. Both are read here: its names are needed as they are, and so is
//! where each item lies.
//!
//! What it knows of the variants: the first ones, POSIX (`ustar` and its `pax` headers), GNU (long
//! names, large numbers), `star`, and the four ways GNU and `pax` leave out the holes of a file.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rf_core::{ArchiveProblem, EntryKind};
use rf_vfs::{CancelToken, Password};

use crate::codec::Codec;
use crate::index::{Item, Items, RawName};
use crate::pass::{Run, Way};
use crate::source::{Parts, Source};
use crate::stream::{Backend, damaged};

const BLOCK: usize = 512;
/// The longest header that is only names and notes. Some keep the resources of a Mac file in one.
const MAX_NOTE: u64 = 16 << 20;
/// How many pieces a file with holes can have.
const MAX_PIECES: usize = 1 << 20;

fn broken() -> io::Error {
    ArchiveProblem::Damaged.into()
}

/// Whether `block` is the header of an item: its sum is right.
pub(crate) fn is_header(block: &[u8; BLOCK]) -> bool {
    let said = number(&block[148..156]);
    let bytes = || {
        let sum = 148..156;
        block
            .iter()
            .enumerate()
            .map(move |(at, &byte)| if sum.contains(&at) { b' ' } else { byte })
    };
    let sum: i64 = bytes().map(i64::from).sum();
    // Some old programs took the bytes for signed ones.
    let signed: i64 = bytes().map(|byte| i64::from(byte.cast_signed())).sum();
    said.is_some_and(|said| said == sum || said == signed)
}

/// A number of a header: digits of base 8, or bytes when its first bit is set. `None` for what is
/// no number.
fn number(field: &[u8]) -> Option<i64> {
    let (&first, rest) = field.split_first()?;
    if first & 0x80 != 0 {
        // The sign is the bit after the mark.
        let first = i64::from((first << 1).cast_signed() >> 1);
        return rest.iter().try_fold(first, |number, &byte| {
            number.checked_mul(256)?.checked_add(byte.into())
        });
    }
    let text = field.trim_ascii_start();
    let end = text.iter().position(|&byte| byte == 0 || byte == b' ');
    let digits = &text[..end.unwrap_or(text.len())];
    digits.iter().try_fold(0_i64, |number, digit| {
        let digit = digit.checked_sub(b'0').filter(|&digit| digit < 8)?;
        number.checked_mul(8)?.checked_add(digit.into())
    })
}

fn size(field: &[u8]) -> io::Result<u64> {
    number(field)
        .and_then(|size| u64::try_from(size).ok())
        .ok_or_else(broken)
}

/// The text of a field, which ends at its first 0 or fills it.
fn text(field: &[u8]) -> &[u8] {
    let end = field.iter().position(|&byte| byte == 0);
    &field[..end.unwrap_or(field.len())]
}

fn decimal(text: &[u8]) -> Option<u64> {
    std::str::from_utf8(text).ok()?.trim().parse().ok()
}

/// A time as `pax` writes it: seconds, with a part after a point or without.
fn time(text: &[u8]) -> Option<SystemTime> {
    let text = std::str::from_utf8(text).ok()?;
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let seconds: i64 = whole.parse().ok()?;
    let digits: String = part.chars().chain("000000000".chars()).take(9).collect();
    let nanos = Duration::from_nanos(digits.parse().ok()?);
    let at = seconds_of(seconds)?;
    if whole.starts_with('-') {
        at.checked_sub(nanos)
    } else {
        at.checked_add(nanos)
    }
}

fn seconds_of(seconds: i64) -> Option<SystemTime> {
    let by = Duration::from_secs(seconds.unsigned_abs());
    if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(by)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(by)
    }
}

/// A piece of a file with holes: where it goes, and how long it is.
type Piece = (u64, u64);

fn pairs(numbers: &[u64]) -> Vec<Piece> {
    let (pairs, _) = numbers.as_chunks::<2>();
    pairs.iter().map(|&[at, len]| (at, len)).collect()
}

/// What the headers in front of an item say of it, in place of its own.
#[derive(Clone, Default)]
struct Notes {
    name: Option<RawName>,
    link: Option<RawName>,
    size: Option<u64>,
    modified: Option<SystemTime>,
    accessed: Option<SystemTime>,
    created: Option<SystemTime>,
    /// Whether the names are in no encoding it knows.
    binary: bool,
    /// Whether a `pax` header is in front of the item.
    pax: bool,
    holes: Holes,
}

/// What `pax` headers say of a file with holes.
#[derive(Clone, Default)]
struct Holes {
    name: Option<RawName>,
    size: Option<u64>,
    /// Whether the pieces are listed in front of the bytes of the file.
    in_front: bool,
    pieces: Option<Vec<Piece>>,
}

impl Notes {
    fn name(&self, value: &[u8]) -> Option<RawName> {
        if value.is_empty() {
            return None;
        }
        Some(match std::str::from_utf8(value) {
            Ok(value) if !self.binary => RawName::Text(value.into()),
            _ => RawName::Bytes(value.into()),
        })
    }

    /// Reads the lines of a `pax` header: `<length> <key>=<value>\n` each.
    fn read(&mut self, mut lines: &[u8]) -> io::Result<()> {
        self.pax = true;
        while !lines.is_empty() && lines[0] != 0 {
            let space = lines.iter().position(|&byte| byte == b' ');
            let space = space.ok_or_else(broken)?;
            let len = decimal(&lines[..space])
                .and_then(|len| usize::try_from(len).ok())
                .filter(|&len| len > space + 1 && len <= lines.len())
                .ok_or_else(broken)?;
            let line = &lines[space + 1..len];
            let line = line.strip_suffix(b"\n").ok_or_else(broken)?;
            let equals = line.iter().position(|&byte| byte == b'=');
            let (key, value) = line.split_at(equals.ok_or_else(broken)?);
            self.note(key, &value[1..])?;
            lines = &lines[len..];
        }
        Ok(())
    }

    fn note(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        match key {
            b"path" => self.name = self.name(value),
            b"linkpath" => self.link = self.name(value),
            b"size" => self.size = decimal(value),
            b"mtime" => self.modified = time(value),
            b"atime" => self.accessed = time(value),
            b"LIBARCHIVE.creationtime" => self.created = time(value),
            b"hdrcharset" => self.binary = value == b"BINARY",
            b"GNU.sparse.name" => self.holes.name = self.name(value),
            b"GNU.sparse.realsize" | b"GNU.sparse.size" => self.holes.size = decimal(value),
            b"GNU.sparse.major" => self.holes.in_front = value == b"1",
            b"GNU.sparse.map" => {
                let numbers: Option<Vec<u64>> =
                    value.split(|&byte| byte == b',').map(decimal).collect();
                let numbers = numbers.filter(|numbers| numbers.len() % 2 == 0);
                let numbers = numbers.ok_or_else(broken)?;
                self.holes.pieces = Some(pairs(&numbers));
            }
            b"GNU.sparse.offset" => {
                let from = decimal(value).ok_or_else(broken)?;
                self.holes.pieces.get_or_insert_default().push((from, 0));
            }
            b"GNU.sparse.numbytes" => {
                let pieces = self.holes.pieces.get_or_insert_default();
                pieces.last_mut().ok_or_else(broken)?.1 = decimal(value).ok_or_else(broken)?;
            }
            _ => {}
        }
        let pieces = self.holes.pieces.as_ref();
        if pieces.is_some_and(|pieces| pieces.len() > MAX_PIECES) {
            return Err(ArchiveProblem::Swells.into());
        }
        Ok(())
    }
}

/// The bytes of an item in the archive.
#[derive(Clone, Debug, Default)]
struct Body {
    /// Where the first of them is.
    at: u64,
    /// How many there are, without the holes.
    stored: u64,
    size: u64,
    /// The pieces of a file with holes, one after the other.
    pieces: Option<Arc<[Piece]>>,
}

/// An item with what its headers say.
struct Head {
    item: Item,
    body: Body,
    /// The item this is a second name of.
    same_as: Option<RawName>,
}

/// What a [`Walker`] goes over: it can pass over bytes without a look at them.
trait Skip: Read {
    fn skip(&mut self, len: u64) -> io::Result<()>;
}

impl Skip for Source {
    fn skip(&mut self, len: u64) -> io::Result<()> {
        let len = i64::try_from(len).map_err(|_| broken())?;
        // A seek goes past the end as well: a read there finds nothing.
        self.seek(SeekFrom::Current(len)).map(drop)
    }
}

impl Skip for Box<dyn Read + Send> {
    fn skip(&mut self, len: u64) -> io::Result<()> {
        let skipped = io::copy(&mut self.take(len), &mut io::sink())?;
        if skipped == len {
            Ok(())
        } else {
            Err(broken())
        }
    }
}

/// Goes over the items of a tar, one after the other.
struct Walker<R> {
    from: R,
    /// Where `from` is.
    at: u64,
    /// Where the next header is.
    next: u64,
    /// What holds for every item from here on.
    notes: Notes,
}

impl<R: Skip> Walker<R> {
    fn new(from: R) -> Walker<R> {
        Walker {
            from,
            at: 0,
            next: 0,
            notes: Notes::default(),
        }
    }

    /// The next block; `None` at the end of the file.
    fn block(&mut self) -> io::Result<Option<[u8; BLOCK]>> {
        let mut block = [0; BLOCK];
        let mut read = 0;
        while read < BLOCK {
            match self.from.read(&mut block[read..]) {
                Ok(0) if read == 0 => return Ok(None),
                Ok(0) => return Err(broken()),
                Ok(more) => read += more,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(damaged(error)),
            }
        }
        self.at += 512;
        Ok(Some(block))
    }

    /// The bytes of a header that is only a note, `len` of them, with what fills its last block.
    fn note(&mut self, len: u64) -> io::Result<Vec<u8>> {
        if len > MAX_NOTE {
            return Err(ArchiveProblem::Swells.into());
        }
        let mut note = Vec::new();
        while u64::try_from(note.len()).unwrap_or(u64::MAX) < len {
            note.extend(self.block()?.ok_or_else(broken)?);
        }
        note.truncate(usize::try_from(len).unwrap_or(usize::MAX));
        Ok(note)
    }

    /// The next item; `None` after the last. `from` is then at the first of its bytes.
    fn head(&mut self) -> io::Result<Option<Head>> {
        self.from.skip(self.next - self.at).map_err(damaged)?;
        self.at = self.next;
        let mut notes = self.notes.clone();
        let mut empty = false;
        loop {
            let Some(block) = self.block()? else {
                return Ok(None);
            };
            if block == [0; BLOCK] {
                // Two of them are the end.
                if empty {
                    return Ok(None);
                }
                empty = true;
                continue;
            }
            empty = false;
            if !is_header(&block) {
                return Err(broken());
            }
            let len = size(&block[124..136])?;
            match block[156] {
                b'x' | b'X' => notes.read(&self.note(len)?)?,
                b'g' => {
                    let note = self.note(len)?;
                    self.notes.read(&note)?;
                    self.notes.pax = false;
                    notes.read(&note)?;
                }
                b'L' => notes.name = notes.name(text(&self.note(len)?)),
                b'K' => notes.link = notes.name(text(&self.note(len)?)),
                // The name of the whole, and the rest of a file of the tape before.
                b'V' | b'M' => {
                    self.next = self.end_of(len)?;
                    self.from.skip(self.next - self.at).map_err(damaged)?;
                    self.at = self.next;
                }
                _ => return self.item(&block, notes, len).map(Some),
            }
        }
    }

    /// Where `len` bytes from here on end, with what fills the last block.
    fn end_of(&self, len: u64) -> io::Result<u64> {
        len.checked_next_multiple_of(512)
            .and_then(|len| self.at.checked_add(len))
            .filter(|&end| i64::try_from(end).is_ok())
            .ok_or_else(broken)
    }

    /// The item whose header is `block`; `len` is the size there.
    fn item(&mut self, block: &[u8; BLOCK], notes: Notes, len: u64) -> io::Result<Head> {
        let Notes { holes, .. } = notes;
        let name = holes.name.or(notes.name).unwrap_or_else(|| own_name(block));
        let kind = match block[156] {
            b'2' => EntryKind::Symlink,
            b'3' | b'4' | b'6' => EntryKind::Other,
            b'5' | b'D' => EntryKind::Dir,
            // The first tars know no folder.
            0 | b'0' | b'7' if name.as_bytes().ends_with(b"/") => EntryKind::Dir,
            // Another name of a file, one with holes, and whatever a later program made up.
            _ => EntryKind::File,
        };
        let mut stored = notes.size.unwrap_or(len);
        let link = notes
            .link
            .unwrap_or_else(|| RawName::Bytes(text(&block[157..257]).into()));
        // Some programs say the size of the file here as well, though its bytes are not here again;
        // only with a `pax` header they are.
        let second_name = block[156] == b'1' && !(notes.pax && stored > 0);
        if second_name || kind == EntryKind::Symlink {
            stored = 0;
        }
        let mut item = Item::new(name, kind);
        item.set_unix_mode(number(&block[100..108]).and_then(|mode| u32::try_from(mode).ok()));
        item.modified = notes
            .modified
            .or_else(|| seconds_of(number(&block[136..148])?));
        item.accessed = notes.accessed;
        item.created = notes.created;

        let gnu_holes = block[156] == b'S';
        let mut pieces = match holes.pieces {
            _ if gnu_holes => Some(self.pieces_of(block)?),
            pieces => pieces,
        };
        self.next = self.end_of(stored)?;
        if holes.in_front {
            let from = self.at;
            pieces = Some(self.pieces_in_front(stored)?);
            stored -= self.at - from;
        }
        let mut body = Body {
            at: self.at,
            stored,
            size: stored,
            pieces: None,
        };
        if let Some(mut pieces) = pieces {
            body.size = match holes.size {
                _ if gnu_holes => size(&block[483..495])?,
                size => size.ok_or_else(broken)?,
            };
            pieces.retain(|piece| piece.1 > 0);
            let mut end = 0;
            let mut sum = 0;
            for &(at, len) in &pieces {
                if at < end {
                    return Err(broken());
                }
                end = at.checked_add(len).ok_or_else(broken)?;
                sum += len;
            }
            if end > body.size || sum != stored {
                return Err(broken());
            }
            body.pieces = Some(pieces.into());
        }
        item.size = body.size;
        let same_as = if second_name {
            Some(link)
        } else {
            item.link = (kind == EntryKind::Symlink).then(|| Box::new(link));
            None
        };
        Ok(Head {
            item,
            body,
            same_as,
        })
    }

    /// The pieces GNU lists in the header of a file with holes and in the blocks after it.
    fn pieces_of(&mut self, block: &[u8; BLOCK]) -> io::Result<Vec<Piece>> {
        fn read(fields: &[u8], pieces: &mut Vec<Piece>) -> io::Result<()> {
            let (fields, _) = fields.as_chunks::<24>();
            for field in fields.iter().filter(|field| field[12] != 0) {
                pieces.push((size(&field[..12])?, size(&field[12..])?));
            }
            Ok(())
        }
        let mut pieces = Vec::new();
        read(&block[386..482], &mut pieces)?;
        let mut more = block[482] != 0;
        while more {
            let block = self.block()?.ok_or_else(broken)?;
            read(&block[..504], &mut pieces)?;
            more = block[504] != 0;
            if pieces.len() > MAX_PIECES {
                return Err(ArchiveProblem::Swells.into());
            }
        }
        Ok(pieces)
    }

    /// The pieces that are listed in the first blocks of the bytes of a file: how many there are,
    /// then where each starts and how long it is, a number to a line.
    fn pieces_in_front(&mut self, stored: u64) -> io::Result<Vec<Piece>> {
        let end = self.at + stored;
        let mut numbers: Vec<u64> = Vec::new();
        let mut number = None;
        loop {
            if self.at + 512 > end {
                return Err(broken());
            }
            for byte in self.block()?.ok_or_else(broken)? {
                match (byte, number) {
                    (b'0'..=b'9', _) => {
                        let sofar: u64 = number.unwrap_or(0);
                        let more = sofar
                            .checked_mul(10)
                            .and_then(|n| n.checked_add(u64::from(byte - b'0')));
                        number = Some(more.ok_or_else(broken)?);
                    }
                    (b'\n', Some(whole)) => {
                        numbers.push(whole);
                        number = None;
                    }
                    _ => return Err(broken()),
                }
                let count = usize::try_from(numbers.first().copied().unwrap_or(0));
                let count = count.ok().filter(|&count| count <= MAX_PIECES);
                let count = count.ok_or(ArchiveProblem::Swells)?;
                if numbers.len() == 1 + 2 * count {
                    return Ok(pairs(&numbers[1..]));
                }
            }
        }
    }
}

/// The bytes of the item it is at. What is left of them is passed over by the next `head`.
impl<R: Read> Read for Walker<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(buf)?;
        self.at += u64::try_from(read).unwrap_or(0);
        Ok(read)
    }
}

/// The name in the header itself.
fn own_name(block: &[u8; BLOCK]) -> RawName {
    let name = text(&block[..100]);
    // GNU has other things there.
    let prefix = match (&block[257..263], &block[508..]) {
        (b"ustar\0", b"tar\0") => text(&block[345..476]),
        (b"ustar\0", _) => text(&block[345..500]),
        _ => &[],
    };
    if prefix.is_empty() {
        RawName::Bytes(name.into())
    } else {
        RawName::Bytes([prefix, b"/", name].concat().into())
    }
}

/// Gives an item with its holes, from a reader that has only the bytes.
#[derive(Debug, Default)]
struct Filling {
    body: Body,
    given: u64,
    /// The piece it is at or in front of.
    piece: usize,
}

impl Filling {
    fn new(body: Body) -> Filling {
        Filling {
            body,
            given: 0,
            piece: 0,
        }
    }

    fn read(&mut self, from: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
        let Body { size, pieces, .. } = &self.body;
        let whole = [(0, *size)];
        let pieces = pieces.as_deref().unwrap_or(&whole);
        while pieces
            .get(self.piece)
            .is_some_and(|&(at, len)| at + len <= self.given)
        {
            self.piece += 1;
        }
        let (end, hole) = match pieces.get(self.piece) {
            Some(&(at, _)) if at > self.given => (at, true),
            Some(&(at, len)) => (at + len, false),
            None => (*size, true),
        };
        let left = end - self.given;
        let want = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        let buf = &mut buf[..want];
        if want == 0 {
            return Ok(0);
        }
        let read = if hole {
            buf.fill(0);
            want
        } else {
            from.read(buf)?
        };
        if read == 0 {
            return Err(broken());
        }
        self.given += u64::try_from(read).unwrap_or(0);
        Ok(read)
    }
}

/// The items of a tar.
struct Listed {
    items: Items,
    bodies: Vec<Body>,
    /// The items that are second names, and the one each has the bytes of.
    same: HashMap<usize, usize>,
}

fn list<R: Skip>(walker: &mut Walker<R>, cancel: &CancelToken) -> io::Result<Listed> {
    let mut items = Items::default();
    let mut bodies: Vec<Body> = Vec::new();
    let mut links: HashMap<usize, RawName> = HashMap::new();
    while let Some(Head {
        item,
        body,
        same_as,
    }) = walker.head()?
    {
        if bodies.len().is_multiple_of(1024) && cancel.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if let Some(target) = same_as {
            links.insert(bodies.len(), target);
        }
        items.push(item)?;
        bodies.push(body);
    }
    let same = second_names(&mut items, &links);
    Ok(Listed {
        items,
        bodies,
        same,
    })
}

/// Finds the item each of `links` is another name of, and makes it one: with its size, and as a
/// link when that is one.
fn second_names(items: &mut Items, links: &HashMap<usize, RawName>) -> HashMap<usize, usize> {
    fn plain(name: &RawName) -> &[u8] {
        let mut name = name.as_bytes();
        while let Some(rest) = name.strip_prefix(b"./") {
            name = rest;
        }
        name
    }
    let mut same = HashMap::new();
    if links.is_empty() {
        return same;
    }
    // Of two items with one name the last one in front of the link is meant.
    let mut named: HashMap<&[u8], usize> = HashMap::new();
    for (at, item) in items.as_slice().iter().enumerate() {
        let target = links.get(&at).and_then(|link| named.get(plain(link)));
        let first = target.map_or(at, |target| *same.get(target).unwrap_or(target));
        if first != at {
            same.insert(at, first);
        }
        named.insert(plain(&item.name), at);
    }
    for &at in links.keys() {
        let first = same.get(&at).map(|&first| items.as_slice()[first].clone());
        let item = items.get_mut(at);
        match first {
            Some(first) => {
                item.kind = first.kind;
                item.size = first.size;
                item.link = first.link;
            }
            // Of nothing that is in here: there are no bytes to give.
            None => item.kind = EntryKind::Other,
        }
    }
    same
}

/// A tar that is a file as it is: each item opens where it lies.
#[derive(Debug)]
struct Plain {
    parts: Parts,
    bodies: Vec<Body>,
}

/// The list of the tar in `parts`, and what opens its items.
pub(crate) fn open(parts: Parts, cancel: &CancelToken) -> io::Result<(Items, Arc<dyn Backend>)> {
    let mut walker = Walker::new(parts.reader());
    let Listed {
        items,
        mut bodies,
        same,
    } = list(&mut walker, cancel)?;
    if bodies
        .last()
        .is_some_and(|last| last.at + last.stored > parts.len())
    {
        return Err(broken());
    }
    for (at, first) in same {
        bodies[at] = bodies[first].clone();
    }
    Ok((items, Arc::new(Plain { parts, bodies })))
}

impl Backend for Plain {
    fn open(&self, at: usize, _: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        let body = self.bodies[at].clone();
        let mut source = self.parts.reader();
        source.seek(SeekFrom::Start(body.at))?;
        Ok(Box::new(Filled {
            source,
            filling: Filling::new(body),
        }))
    }
}

struct Filled {
    source: Source,
    filling: Filling,
}

impl Read for Filled {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.filling.read(&mut self.source, buf)
    }
}

/// A tar that is packed as a whole: an item is only there past all the ones before it.
#[derive(Debug)]
struct Packed {
    parts: Parts,
    codec: Codec,
    same: HashMap<usize, usize>,
}

/// The list of the tar in `parts` that `codec` packed, and what opens its items. `unpacked` reads
/// it from its first byte.
pub(crate) fn open_packed(
    parts: Parts,
    codec: Codec,
    unpacked: Box<dyn Read + Send>,
    cancel: &CancelToken,
) -> io::Result<(Items, Arc<dyn Backend>)> {
    let mut walker = Walker::new(unpacked);
    let Listed { items, same, .. } = list(&mut walker, cancel)?;
    // To its end, where the sum of the whole is.
    io::copy(&mut walker.from, &mut io::sink()).map_err(damaged)?;
    Ok((items, Arc::new(Packed { parts, codec, same })))
}

impl Backend for Packed {
    fn way(&self, at: usize) -> Way {
        Way::In {
            run: 0,
            at: self.same.get(&at).copied().unwrap_or(at),
        }
    }

    fn open(&self, at: usize, passwords: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        crate::pass::open(self, at, passwords)
    }

    fn start(&self, _: usize, _: &[Password]) -> io::Result<Box<dyn Run>> {
        Ok(Box::new(Going {
            walker: Walker::new(self.codec.reader(self.parts.reader())),
            next: 0,
            filling: Filling::default(),
        }))
    }
}

/// Going through a packed tar.
struct Going {
    walker: Walker<Box<dyn Read + Send>>,
    /// The place of the next item in the list.
    next: usize,
    filling: Filling,
}

impl Run for Going {
    fn advance(&mut self) -> io::Result<Option<usize>> {
        self.filling = Filling::default();
        let Some(head) = self.walker.head()? else {
            return Ok(None);
        };
        self.filling = Filling::new(head.body);
        self.next += 1;
        Ok(Some(self.next - 1))
    }
}

impl Read for Going {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.filling.read(&mut self.walker, buf)
    }
}
