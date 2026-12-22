//! ISO 9660, with the longer names of Joliet (Windows) or Rock Ridge (Unix, with links and modes)
//! when it has them.

use std::collections::HashSet;
use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use jiff::civil;
use jiff::tz::Offset;
use rf_core::{Attributes, EntryKind};

use super::{Area, Disc, List, SECTOR, broken};
use crate::fields::Fields;
use crate::index::{Item, RawName};
use crate::times::system_time;

/// [`SECTOR`], for what is in memory.
const SECTOR_LEN: usize = 2048;
/// The first sector that says what is on the disc, and how many can.
const FIRST: u64 = 16;
const MAX_SAID: u64 = 64;
/// How often what is said of a file can go on elsewhere.
const MAX_HOPS: usize = 64;

/// The least a record of a file has, with a name of one letter.
const SHORTEST: usize = 34;

/// How the names are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// Short ones in capitals.
    Plain,
    Joliet,
    /// What it says is this far behind the name of each file.
    RockRidge(usize),
}

#[derive(Clone, Copy)]
struct Volume {
    block: u64,
    root: Folder,
}

#[derive(Clone, Copy)]
struct Folder {
    at: u64,
    len: u64,
}

impl Volume {
    fn of(said: &[u8]) -> Volume {
        let block = u64::from(Fields::at(said, 128).u16());
        let root = Record::of(&said[156..156 + SHORTEST]);
        Volume {
            block,
            root: Folder {
                at: u64::from(root.block) * block,
                len: root.len,
            },
        }
    }
}

/// What is on the disc; `None` when it has none of this.
pub(super) fn list(disc: &mut Disc) -> io::Result<Option<List>> {
    let mut plain = None;
    let mut joliet = None;
    for sector in FIRST..FIRST + MAX_SAID {
        let Ok(said) = disc.bytes(sector * SECTOR, SECTOR) else {
            break;
        };
        if said[1..6] != *b"CD001" {
            break;
        }
        match said[0] {
            1 if plain.is_none() => plain = Some(Volume::of(&said)),
            2 if joliet.is_none()
                && [b"%/@", b"%/C", b"%/E"].contains(&&[said[88], said[89], said[90]]) =>
            {
                joliet = Some(Volume::of(&said));
            }
            255 => break,
            _ => {}
        }
    }
    let Some(plain) = plain else {
        return Ok(None);
    };
    let (volume, names) = match (rock_ridge(disc, plain)?, joliet) {
        (Some(names), _) => (plain, names),
        (None, Some(joliet)) => (joliet, Names::Joliet),
        (None, None) => (plain, Names::Plain),
    };
    let mut walk = Walk {
        disc,
        block: volume.block,
        names,
        seen: HashSet::from([volume.root.at]),
        ahead: vec![(Vec::new(), volume.root)],
        list: List::default(),
    };
    while let Some((path, folder)) = walk.ahead.pop() {
        walk.folder(&path, folder)?;
    }
    Ok(Some(walk.list))
}

/// Whether the first folder says that the names are ones of Rock Ridge.
fn rock_ridge(disc: &mut Disc, volume: Volume) -> io::Result<Option<Names>> {
    let sector = disc.bytes(volume.root.at, volume.root.len.min(SECTOR))?;
    let Some(record) = Records::of(&sector).next() else {
        return Ok(None);
    };
    // At once, or behind what a disc of several kinds (XA) says of each file.
    for from in [0, 14] {
        let more = record.more.get(from..).unwrap_or_default();
        if let [b'S', b'P', 7, 1, 0xbe, 0xef, skip, ..] = *more {
            let said = Said::of(disc, volume.block, more)?;
            return Ok(said.mode.map(|_| Names::RockRidge(skip.into())));
        }
    }
    Ok(None)
}

/// What a folder says of one file, or of one piece of it.
struct Record<'a> {
    /// The block it starts at.
    block: u32,
    len: u64,
    time: [u8; 7],
    flags: u8,
    /// Whether other bytes lie between its own.
    mixed: bool,
    name: &'a [u8],
    /// What is behind that.
    more: &'a [u8],
}

const HIDDEN: u8 = 0x01;
const FOLDER: u8 = 0x02;
/// What a Mac keeps of a file besides it, under the same name.
const BESIDE: u8 = 0x04;
/// Another piece follows.
const GOES_ON: u8 = 0x80;

impl Record<'_> {
    /// `bytes` has [`SHORTEST`] of them at least.
    fn of(bytes: &[u8]) -> Record<'_> {
        let extra = u32::from(bytes[1]);
        let name_end = (33 + usize::from(bytes[32])).min(bytes.len());
        Record {
            block: Fields::at(bytes, 2).u32().saturating_add(extra),
            len: Fields::at(bytes, 10).u32().into(),
            time: Fields::at(bytes, 18).take(),
            flags: bytes[25],
            mixed: bytes[27] != 0,
            name: &bytes[33..name_end],
            more: bytes
                .get(name_end.next_multiple_of(2)..)
                .unwrap_or_default(),
        }
    }
}

/// The records of a folder. None goes over the end of a sector.
struct Records<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Records<'a> {
    fn of(bytes: &'a [u8]) -> Records<'a> {
        Records { bytes, at: 0 }
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Record<'a>;

    fn next(&mut self) -> Option<Record<'a>> {
        loop {
            let len = usize::from(*self.bytes.get(self.at)?);
            let end = (self.at + 1).next_multiple_of(SECTOR_LEN);
            let record = self.bytes.get(self.at..self.at + len);
            match record.filter(|_| len >= SHORTEST && self.at + len <= end) {
                Some(record) => {
                    self.at += len;
                    return Some(Record::of(record));
                }
                None => self.at = end,
            }
        }
    }
}

struct Walk<'a> {
    disc: &'a mut Disc,
    block: u64,
    names: Names,
    /// Where the folders are that it was in: one that is in itself would have no end.
    seen: HashSet<u64>,
    ahead: Vec<(Vec<u8>, Folder)>,
    list: List,
}

impl Walk<'_> {
    fn folder(&mut self, path: &[u8], folder: Folder) -> io::Result<()> {
        let bytes = self.disc.bytes(folder.at, folder.len)?;
        let first = self.ahead.len();
        let mut areas = Vec::new();
        for record in Records::of(&bytes) {
            // The folder itself, and the one it is in.
            if matches!(record.name, [0 | 1]) || record.flags & BESIDE != 0 {
                continue;
            }
            areas.push(if record.mixed {
                Area::Unread
            } else {
                Area::Stored {
                    at: u64::from(record.block) * self.block,
                    len: record.len,
                }
            });
            if record.flags & GOES_ON == 0 {
                self.item(path, &record, &areas)?;
                areas.clear();
            }
        }
        // The one that is taken next is the first of them.
        self.ahead[first..].reverse();
        Ok(())
    }

    fn item(&mut self, path: &[u8], record: &Record<'_>, areas: &[Area]) -> io::Result<()> {
        let said = match self.names {
            Names::RockRidge(skip) => {
                let more = record.more.get(skip..).unwrap_or_default();
                Said::of(self.disc, self.block, more)?
            }
            _ => Said::default(),
        };
        if said.was_moved {
            return Ok(());
        }
        let mut name = path.to_vec();
        if !name.is_empty() {
            name.push(b'/');
        }
        match self.names {
            _ if !said.name.is_empty() => name.extend_from_slice(&said.name),
            Names::Joliet => name.extend_from_slice(joliet(record.name).as_bytes()),
            _ => name.extend_from_slice(short(record.name)),
        }
        let mut folder = (record.flags & FOLDER != 0).then_some(Folder {
            at: u64::from(record.block) * self.block,
            len: record.len,
        });
        if let Some(block) = said.moved_to {
            folder = Some(self.moved(block)?);
        }
        let raw = match self.names {
            Names::Joliet => RawName::Text(String::from_utf8_lossy(&name).into()),
            _ => RawName::Bytes(name.clone().into()),
        };
        let kind = match said.mode.map_or(0, |mode| mode & 0o170_000) {
            _ if folder.is_some() => EntryKind::Dir,
            0o120_000 => EntryKind::Symlink,
            0 | 0o100_000 => EntryKind::File,
            _ => EntryKind::Other,
        };
        let mut item = Item::new(raw, kind);
        // Nothing on a disc can be written to; what is copied off it can.
        item.set_unix_mode(said.mode.map(|mode| mode | 0o222));
        item.attributes
            .set(Attributes::HIDDEN, record.flags & HIDDEN != 0);
        item.modified = said.modified.or_else(|| short_time(&record.time));
        item.created = said.created;
        item.accessed = said.accessed;
        item.link = (kind == EntryKind::Symlink)
            .then(|| Arc::new(RawName::Bytes(said.link.as_slice().into())));
        if let Some(folder) = folder {
            // Where Rock Ridge puts the folders that are too deep: they are shown where they were.
            let store = path.is_empty() && name.eq_ignore_ascii_case(b"rr_moved");
            if !(store && said.mode.is_some()) {
                self.list.push(item, &[])?;
            }
            if self.seen.insert(folder.at) {
                self.ahead.push((name, folder));
            }
            return Ok(());
        }
        if kind == EntryKind::File {
            let stored = areas.iter().map(|area| match area {
                Area::Stored { len, .. } => *len,
                _ => record.len,
            });
            item.size = said.size.unwrap_or_else(|| stored.sum());
        }
        self.list.push(
            item,
            if said.size.is_some() {
                &[Area::Unread]
            } else {
                areas
            },
        )
    }

    /// The folder at `block`, which only its own first record says the length of.
    fn moved(&mut self, block: u32) -> io::Result<Folder> {
        let at = u64::from(block) * self.block;
        let sector = self.disc.bytes(at, SECTOR)?;
        let record = Records::of(&sector).next().ok_or_else(broken)?;
        Ok(Folder {
            at,
            len: record.len,
        })
    }
}

/// A plain name without its version, and without the dot of a name that has no extension.
fn short(name: &[u8]) -> &[u8] {
    let name = match name.iter().rposition(|&byte| byte == b';') {
        Some(at) => &name[..at],
        None => name,
    };
    name.strip_suffix(b".").unwrap_or(name)
}

fn joliet(name: &[u8]) -> String {
    let units = name
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&unit| u16::from_be_bytes(unit));
    let name: String = char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    match name.rsplit_once(';') {
        Some((name, version)) if version.bytes().all(|b| b.is_ascii_digit()) => name.to_owned(),
        _ => name,
    }
}

/// What Rock Ridge says of a file.
#[derive(Default)]
struct Said {
    name: Vec<u8>,
    mode: Option<u32>,
    link: Vec<u8>,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    accessed: Option<SystemTime>,
    /// The folder is there, too deep for the disc to have it here.
    moved_to: Option<u32>,
    /// It is such a folder.
    was_moved: bool,
    /// How long the file is when its bytes are packed (`zisofs`).
    size: Option<u64>,
}

impl Said {
    fn of(disc: &mut Disc, block: u64, more: &[u8]) -> io::Result<Said> {
        let mut said = Said::default();
        let mut elsewhere = Vec::new();
        let mut open = false;
        for _ in 0..=MAX_HOPS {
            let mut fields = if elsewhere.is_empty() {
                more
            } else {
                elsewhere.as_slice()
            };
            let mut next = None;
            while let [a, b, len, _, ..] = *fields {
                let len = usize::from(len);
                if len < 4 || len > fields.len() {
                    break;
                }
                let (field, rest) = fields.split_at(len);
                fields = rest;
                match [a, b] {
                    [b'C', b'E'] => {
                        let at = |at| u64::from(Fields::at(field, at).u32());
                        next = Some((at(4) * block + at(12), at(20)));
                    }
                    [b'S', b'T'] => break,
                    kind => said.take(kind, &field[4..], &mut open),
                }
            }
            let Some((at, len)) = next else {
                break;
            };
            elsewhere = disc.bytes(at, len)?;
            if elsewhere.is_empty() {
                break;
            }
        }
        Ok(said)
    }

    /// `open` is whether the last part of the link goes on.
    fn take(&mut self, kind: [u8; 2], body: &[u8], open: &mut bool) {
        match &kind {
            b"NM" => self
                .name
                .extend_from_slice(body.get(1..).unwrap_or_default()),
            b"PX" => self.mode = Some(Fields(body).u32()),
            b"SL" => self.take_link(body.get(1..).unwrap_or_default(), open),
            b"TF" => self.take_times(body),
            b"CL" => self.moved_to = Some(Fields(body).u32()),
            b"RE" => self.was_moved = true,
            b"ZF" => self.size = Some(Fields::at(body, 4).u32().into()),
            _ => {}
        }
    }

    fn take_link(&mut self, mut parts: &[u8], open: &mut bool) {
        while let [flags, len, rest @ ..] = parts {
            let (text, rest) = rest.split_at(usize::from(*len).min(rest.len()));
            parts = rest;
            if !*open && !self.link.is_empty() && !self.link.ends_with(b"/") {
                self.link.push(b'/');
            }
            *open = flags & 1 != 0;
            self.link.extend_from_slice(match flags & 0b1110 {
                2 => b".",
                4 => b"..",
                8 => b"/",
                _ => text,
            });
        }
    }

    fn take_times(&mut self, body: &[u8]) {
        let [flags, times @ ..] = body else {
            return;
        };
        let long = flags & 0x80 != 0;
        let mut times = times.chunks_exact(if long { 17 } else { 7 });
        for (bit, to) in [
            (1, &mut self.created),
            (2, &mut self.modified),
            (4, &mut self.accessed),
        ] {
            if flags & bit != 0 {
                *to = times
                    .next()
                    .and_then(if long { long_time } else { short_time });
            }
        }
    }
}

/// Seven bytes: the year since 1900 down to the second, and the quarters of an hour from UTC.
fn short_time(time: &[u8]) -> Option<SystemTime> {
    let [year, month, day, hour, minute, second, east] = *time else {
        return None;
    };
    let [month, day, hour, minute, second] =
        [month, day, hour, minute, second].map(u8::cast_signed);
    at(
        [
            1900 + i16::from(year),
            month.into(),
            day.into(),
            hour.into(),
            minute.into(),
            second.into(),
        ],
        0,
        east,
    )
}

/// The same in digits, with hundredths.
fn long_time(time: &[u8]) -> Option<SystemTime> {
    let (&east, digits) = time.split_last()?;
    let number = |from: usize, len: usize| -> Option<i16> {
        std::str::from_utf8(digits.get(from..from + len)?)
            .ok()?
            .parse()
            .ok()
    };
    let when = [
        number(0, 4)?,
        number(4, 2)?,
        number(6, 2)?,
        number(8, 2)?,
        number(10, 2)?,
        number(12, 2)?,
    ];
    at(when, number(14, 2)?, east)
}

fn at(when: [i16; 6], hundredths: i16, east: u8) -> Option<SystemTime> {
    let [year, month, day, hour, minute, second] = when;
    let small = |number: i16| i8::try_from(number).ok();
    let date = civil::Date::new(year, small(month)?, small(day)?).ok()?;
    let time = civil::Time::new(small(hour)?, small(minute)?, small(second)?, 0).ok()?;
    let offset = Offset::from_seconds(i32::from(east.cast_signed()) * 15 * 60).ok()?;
    let time = system_time(offset.to_timestamp(date.to_datetime(time)).ok()?)?;
    time.checked_add(Duration::from_millis(u64::try_from(hundredths).ok()? * 10))
}
