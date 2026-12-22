//! UDF, up to the version the discs of Windows are in. The ones that find their blocks through a
//! table (discs that are written in steps, Blu-ray) are not read.

use std::collections::HashSet;
use std::io;
use std::time::{Duration, SystemTime};

use jiff::civil;
use jiff::tz::{Offset, TimeZone};
use rf_core::{Attributes, EntryKind};

use super::{Area, Disc, List, broken};
use crate::fields::Fields;
use crate::index::{Item, RawName};
use crate::times::system_time;

/// The sizes a block has, the one of discs first.
const BLOCKS: [u64; 4] = [2048, 512, 4096, 1024];
/// The block that says where the rest is.
const ANCHOR: u64 = 256;
/// How many blocks can say what the volume is.
const MAX_SAID: u64 = 256;
/// How often the pieces of a file can go on in another block.
const MAX_HOPS: usize = 4096;

/// What a block says, by the number it starts with.
const ANCHOR_TAG: u16 = 2;
const PARTITION: u16 = 5;
const VOLUME: u16 = 6;
const LAST: u16 = 8;
const FILE_SET: u16 = 256;
const NAME: u16 = 257;
const MORE_PIECES: u16 = 258;
const FILE: u16 = 261;
const LONG_FILE: u16 = 266;

/// The tag of what starts with `bytes`; `None` when it is none.
fn tag(bytes: &[u8]) -> Option<u16> {
    let head = bytes.get(..16)?;
    let sum = head
        .iter()
        .enumerate()
        .filter(|&(at, _)| at != 4)
        .fold(0_u8, |sum, (_, &byte)| sum.wrapping_add(byte));
    (sum == head[4]).then(|| Fields(head).u16())
}

/// What is on the disc; `None` when it has none of this.
pub(super) fn list(disc: &mut Disc) -> io::Result<Option<List>> {
    for block in BLOCKS {
        let anchor = match disc.bytes(ANCHOR * block, 512) {
            Ok(anchor) => anchor,
            Err(error) if super::is_damage(&error) => continue,
            Err(error) => return Err(error),
        };
        if tag(&anchor) == Some(ANCHOR_TAG) {
            let mut said = Fields(&anchor[16..]);
            let (len, at) = (said.u32(), said.u32());
            let volume = Volume::of(disc, block, at.into(), u64::from(len) / block)?;
            return volume.list(disc).map(Some);
        }
    }
    Ok(None)
}

#[derive(Clone, Copy)]
struct Volume {
    block: u64,
    /// The first byte of the partition everything is in.
    start: u64,
    /// The block in it that says what the first folder is.
    files: u32,
}

impl Volume {
    fn of(disc: &mut Disc, block: u64, at: u64, blocks: u64) -> io::Result<Volume> {
        let mut partitions = Vec::new();
        let mut volume = None;
        for nth in 0..blocks.min(MAX_SAID) {
            let said = disc.bytes((at + nth) * block, block)?;
            match tag(&said) {
                Some(PARTITION) => {
                    let number = Fields::at(&said, 22).u16();
                    partitions.push((number, Fields::at(&said, 188).u32()));
                }
                Some(VOLUME) => volume = Some(said),
                Some(LAST) => break,
                _ => {}
            }
        }
        let volume = volume.ok_or_else(broken)?;
        let same = u64::from(Fields::at(&volume, 212).u32()) == block;
        // One partition, which is a run of blocks and no table.
        let mut maps = Fields::at(&volume, 268);
        let one = maps.u32() == 1;
        if !same || !one || volume[440] != 1 {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let number = Fields::at(&volume, 444).u16();
        let start = partitions.iter().rev().find(|found| found.0 == number);
        Ok(Volume {
            block,
            start: u64::from(start.ok_or_else(broken)?.1) * block,
            files: Fields::at(&volume, 248 + 4).u32(),
        })
    }

    fn at(self, block: u32) -> u64 {
        self.start + u64::from(block) * self.block
    }

    fn list(self, disc: &mut Disc) -> io::Result<List> {
        let files = disc.bytes(self.at(self.files), self.block)?;
        if tag(&files) != Some(FILE_SET) {
            return Err(broken());
        }
        let root = Fields::at(&files, 400 + 4).u32();
        let mut list = List::default();
        let mut seen = HashSet::from([root]);
        let mut ahead = vec![(String::new(), root)];
        while let Some((path, block)) = ahead.pop() {
            let folder = self.file(disc, block)?;
            let bytes = disc.gathered(&folder.areas)?;
            let first = ahead.len();
            for name in Names(&bytes) {
                let mut path = path.clone();
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(&name.name);
                let file = self.file(disc, name.block)?;
                let mut item = Item::new(RawName::Text(path.as_str().into()), file.kind);
                item.size = file.size;
                item.set_unix_mode(None);
                item.attributes.set(Attributes::HIDDEN, name.hidden);
                [item.accessed, item.modified, item.created] = file.times;
                let is_folder = file.kind == EntryKind::Dir;
                list.push(item, if is_folder { &[] } else { &file.areas })?;
                if is_folder && seen.insert(name.block) {
                    ahead.push((path, name.block));
                }
            }
            ahead[first..].reverse();
        }
        Ok(list)
    }

    /// What the block says of its file.
    fn file(self, disc: &mut Disc, block: u32) -> io::Result<File> {
        let at = self.at(block);
        let said = disc.bytes(at, self.block)?;
        // How long the parts behind the numbers are, where they start, and where the times are.
        let (lengths, times) = match tag(&said) {
            Some(FILE) => (168, [Some(72), Some(84), None]),
            Some(LONG_FILE) => (208, [Some(80), Some(92), Some(104)]),
            _ => return Err(broken()),
        };
        let mut behind = Fields::at(&said, lengths);
        let notes = behind.u32() as usize;
        let len = behind.u32() as usize;
        let from = (lengths + 8).saturating_add(notes);
        let pieces = from
            .checked_add(len)
            .and_then(|end| said.get(from..end))
            .ok_or_else(broken)?;
        let size = Fields::at(&said, 56).u64();
        let kind = match said[27] {
            4 => EntryKind::Dir,
            // Some writers leave it out.
            0 | 5 => EntryKind::File,
            _ => EntryKind::Other,
        };
        let areas = match said[34] & 7 {
            // The bytes themselves are here.
            3 => vec![Area::Stored {
                at: at + u64::try_from(from).unwrap_or(0),
                len: u64::try_from(len).unwrap_or(0),
            }],
            0 => self.areas(disc, pieces, 8, size)?,
            1 => self.areas(disc, pieces, 16, size)?,
            _ => vec![Area::Unread],
        };
        Ok(File {
            kind,
            size,
            areas: cut(areas, size),
            times: times.map(|at| time(said.get(at?..)?)),
        })
    }

    /// The pieces of a file of `size` that `said` lists, each in `len` bytes.
    fn areas(self, disc: &mut Disc, said: &[u8], len: usize, size: u64) -> io::Result<Vec<Area>> {
        let mut areas = Vec::new();
        let mut found = 0;
        let mut said = said.to_vec();
        for _ in 0..MAX_HOPS {
            let mut next = None;
            for piece in said.chunks_exact(len) {
                let mut piece = Fields(piece);
                let raw = piece.u32();
                let at = self.at(piece.u32());
                let bytes = u64::from(raw & 0x3fff_ffff);
                if bytes == 0 || found >= size {
                    break;
                }
                match raw >> 30 {
                    0 => areas.push(Area::Stored { at, len: bytes }),
                    3 => {
                        next = Some(at);
                        break;
                    }
                    _ => areas.push(Area::Zeros(bytes)),
                }
                found += bytes;
            }
            let Some(at) = next else {
                break;
            };
            let more = disc.bytes(at, self.block)?;
            if tag(&more) != Some(MORE_PIECES) {
                return Err(broken());
            }
            let end = (Fields::at(&more, 20).u32() as usize).saturating_add(24);
            said = more.get(24..end).ok_or_else(broken)?.to_vec();
        }
        Ok(areas)
    }
}

/// `areas` without what is behind the end of a file of `size`: the last block is seldom full.
fn cut(mut areas: Vec<Area>, size: u64) -> Vec<Area> {
    let mut left = size;
    for area in &mut areas {
        if let Area::Stored { len, .. } | Area::Zeros(len) = area {
            *len = left.min(*len);
            left -= *len;
        }
    }
    areas
}

struct File {
    kind: EntryKind,
    size: u64,
    areas: Vec<Area>,
    /// When it was read, changed and made.
    times: [Option<SystemTime>; 3],
}

/// What a folder says of one file in it.
struct Listed {
    name: String,
    block: u32,
    hidden: bool,
}

struct Names<'a>(&'a [u8]);

const IS_HIDDEN: u8 = 0x01;
/// It was deleted, or is the folder above.
const NOT_IN_IT: u8 = 0x04 | 0x08;

impl Iterator for Names<'_> {
    type Item = Listed;

    fn next(&mut self) -> Option<Listed> {
        loop {
            if tag(self.0)? != NAME {
                return None;
            }
            let said = self.0;
            let (is, len) = (*said.get(18)?, usize::from(*said.get(19)?));
            let block = Fields::at(said, 24).u32();
            let from = 38 + usize::from(Fields::at(said, 36).u16());
            let name = said.get(from..from + len)?;
            self.0 = said
                .get((from + len).next_multiple_of(4)..)
                .unwrap_or_default();
            if is & NOT_IN_IT == 0 {
                return Some(Listed {
                    name: text(name),
                    block,
                    hidden: is & IS_HIDDEN != 0,
                });
            }
        }
    }
}

/// A name: the first byte says how many bits each letter has.
fn text(name: &[u8]) -> String {
    match name {
        [8, letters @ ..] => letters.iter().copied().map(char::from).collect(),
        [16, letters @ ..] => {
            let units = letters.as_chunks::<2>().0;
            char::decode_utf16(units.iter().map(|&unit| u16::from_be_bytes(unit)))
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        other => String::from_utf8_lossy(other).into_owned(),
    }
}

fn time(said: &[u8]) -> Option<SystemTime> {
    let mut said = Fields(said);
    let zone = said.u16();
    let year = said.u16().cast_signed();
    let [month, day, hour, minute, second] = [0; 5].map(|_: u8| said.u8().cast_signed());
    let small = [said.u8(), said.u8(), said.u8()].map(u64::from);
    let date = civil::Date::new(year, month, day).ok()?;
    let time = date.to_datetime(civil::Time::new(hour, minute, second, 0).ok()?);
    // Twelve bits with a sign: the minutes from UTC, or that nobody knows them.
    let minutes = i32::from((zone << 4).cast_signed() >> 4);
    let time = if zone >> 12 == 1 && minutes.abs() < 24 * 60 {
        let offset = Offset::from_seconds(minutes * 60).ok()?;
        offset.to_timestamp(time).ok()?
    } else {
        time.to_zoned(TimeZone::system()).ok()?.timestamp()
    };
    let rest = small[0] * 10_000 + small[1] * 100 + small[2];
    system_time(time)?.checked_add(Duration::from_micros(rest))
}
