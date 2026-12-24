//! Where the items of a macOS trash folder came from, which is what Finder's "Put Back" goes by:
//! Finder keeps it in the `.DS_Store` file of the trash folder, two records for each item (`ptbL`, the
//! folder, and `ptbN`, the name it had).
//!
//! The form of that file is not published. What is known of it, and followed here, is what others have
//! found by reading such files: blocks of a buddy allocator that begin with `Bud1`, a list of names of
//! blocks in which `DSDB` leads to a B-tree, and records in the order of their names. The bytes are
//! read only, and only whole: a file that is not in this form from its beginning to its end gives
//! nothing ([`read`] is `None`), because a wrong place would be worse than none.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use unicode_normalization::UnicodeNormalization;

/// How long the file may be. The one of a trash with 10,000 items has about 2 MB.
pub(crate) const MOST_BYTES: u64 = 16 << 20;

/// Where the items of a trash folder were.
pub(crate) struct Places {
    /// The top of the volume of the trash folder, from which Finder tells the places.
    volume: PathBuf,
    /// The places by the names that the items have in the trash, in composed letters.
    known: HashMap<String, PathBuf>,
    /// When Finder last wrote them down.
    written: SystemTime,
}

impl Places {
    /// The places that Finder has written down in `bytes`, at `written`; none when they are no file of
    /// its.
    pub(crate) fn new(volume: PathBuf, bytes: &[u8], written: SystemTime) -> Places {
        let known = read(bytes)
            .unwrap_or_default()
            .into_iter()
            .map(|(item, place)| (item.nfc().collect(), place))
            .collect();
        Places {
            volume,
            known,
            written,
        }
    }

    /// Where the item was that has the name `item` in the trash and came there at `trashed`. Only Finder
    /// takes its records away, so one can be left of an earlier item of the name; it cannot be of one
    /// that came after Finder last wrote.
    pub(crate) fn of(&self, item: &OsStr, trashed: SystemTime) -> Option<PathBuf> {
        if trashed > self.written {
            return None;
        }
        // Finder and the disk need not write a name with the same letters.
        let item: String = item.to_str()?.nfc().collect();
        let place = self.known.get(&item)?;
        // The volume that holds the user's folders shows them at the top, too.
        let shown = place.strip_prefix("System/Volumes/Data").unwrap_or(place);
        Some(self.volume.join(shown))
    }
}

/// The place of each item in the bytes of a trash folder's `.DS_Store`, from the top of the volume and
/// with the name it had, by the names the items have in the trash. An item with only one of its two
/// records, or with a place that is no plain path, is left out. `None` when the bytes are not in the
/// form of such a file.
fn read(bytes: &[u8]) -> Option<HashMap<String, PathBuf>> {
    let file = Store::open(bytes)?;
    let mut found: HashMap<String, Half> = HashMap::new();
    file.each_record(|record| {
        let Value::Text(text) = record.value else {
            return;
        };
        match record.id {
            b"ptbL" => found.entry(record.name).or_default().folder = Some(text),
            b"ptbN" => found.entry(record.name).or_default().name = Some(text),
            _ => {}
        }
    })?;
    Some(
        found
            .into_iter()
            .filter_map(|(item, half)| Some((item, half.whole()?)))
            .collect(),
    )
}

#[derive(Default)]
struct Half {
    folder: Option<String>,
    name: Option<String>,
}

impl Half {
    fn whole(self) -> Option<PathBuf> {
        let name = self.name?;
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
            return None;
        }
        let folder = self.folder?;
        if folder.contains('\0') {
            return None;
        }
        // It is written without the first `/` and with a last one.
        let folder: PathBuf = Path::new(folder.trim_matches('/')).components().collect();
        folder
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            .then(|| folder.join(name))
    }
}

/// The blocks of the file.
struct Store<'a> {
    bytes: &'a [u8],
    /// The place and the size of each block, in one number.
    blocks: Vec<u32>,
    /// The first node of the tree.
    top: u32,
}

struct Record<'a> {
    name: String,
    id: &'a [u8; 4],
    value: Value,
}

enum Value {
    Text(String),
    Other,
}

/// How deep the tree may be. A node has dozens of records, so that a real one has three levels at most.
const MOST_LEVELS: u32 = 16;

impl<'a> Store<'a> {
    fn open(bytes: &'a [u8]) -> Option<Store<'a>> {
        let mut head = Reader(bytes);
        if head.number()? != 1 || head.array::<4>()? != b"Bud1" {
            return None;
        }
        let (place, size, again) = (head.number()?, head.number()?, head.number()?);
        if place != again {
            return None;
        }
        let mut info = Reader(part(bytes, place, size)?);
        let count = usize::try_from(info.number()?).ok()?;
        info.number()?;
        // The list of the blocks takes up whole steps of 256.
        let room = count.checked_next_multiple_of(256)?;
        let mut list = Reader(info.take(room.checked_mul(4)?)?);
        let blocks: Vec<u32> = (0..count).map(|_| list.number()).collect::<Option<_>>()?;
        let mut store = Store {
            bytes,
            blocks,
            top: 0,
        };
        for _ in 0..info.number()? {
            let length = info.array::<1>()?[0];
            let name = info.take(usize::from(length))?;
            let block = info.number()?;
            if name == b"DSDB" {
                let mut tree = Reader(store.block(block)?);
                store.top = tree.number()?;
                return Some(store);
            }
        }
        None
    }

    fn block(&self, number: u32) -> Option<&'a [u8]> {
        let block = *self.blocks.get(usize::try_from(number).ok()?)?;
        part(self.bytes, block & !0x1F, 1_u32.checked_shl(block & 0x1F)?)
    }

    fn each_record(&self, mut on_record: impl FnMut(Record<'a>)) -> Option<()> {
        // Every node is met once in a tree and has bytes of its own, so that all of them together are
        // no longer than the file. More is a ring, or a node with several above it.
        let mut left = self.bytes.len();
        self.node(self.top, 0, &mut left, &mut on_record)
    }

    fn node(
        &self,
        number: u32,
        level: u32,
        left: &mut usize,
        on_record: &mut dyn FnMut(Record<'a>),
    ) -> Option<()> {
        if level > MOST_LEVELS {
            return None;
        }
        let block = self.block(number)?;
        *left = left.checked_sub(block.len())?;
        let mut node = Reader(block);
        let last = node.number()?;
        for _ in 0..node.number()? {
            if last != 0 {
                self.node(node.number()?, level + 1, left, on_record)?;
            }
            on_record(node.record()?);
        }
        if last != 0 {
            self.node(last, level + 1, left, on_record)?;
        }
        Some(())
    }
}

/// The bytes of a block. Places are told from the fifth byte of the file on.
fn part(bytes: &[u8], place: u32, size: u32) -> Option<&[u8]> {
    let from = usize::try_from(place).ok()?.checked_add(4)?;
    let to = from.checked_add(usize::try_from(size).ok()?)?;
    bytes.get(from..to)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<&'a [u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn number(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(*self.array()?))
    }

    /// A text of UTF-16 with its length before it.
    fn text(&mut self) -> Option<String> {
        let units = usize::try_from(self.number()?).ok()?;
        let (units, _) = self.take(units.checked_mul(2)?)?.as_chunks::<2>();
        char::decode_utf16(units.iter().map(|unit| u16::from_be_bytes(*unit)))
            .collect::<Result<_, _>>()
            .ok()
    }

    fn record(&mut self) -> Option<Record<'a>> {
        let name = self.text()?;
        let id = self.array()?;
        let value = match self.array::<4>()? {
            b"ustr" => Value::Text(self.text()?),
            kind => {
                let length = match kind {
                    b"bool" => 1,
                    b"long" | b"shor" | b"type" => 4,
                    b"comp" | b"dutc" => 8,
                    b"blob" => usize::try_from(self.number()?).ok()?,
                    // How long it is cannot be known, nor where the next record is.
                    _ => return None,
                };
                self.take(length)?;
                Value::Other
            }
        };
        Some(Record { name, id, value })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Made by `tests/data/trash-ds-store.py`, not by Finder.
    const SAMPLE: &[u8] = include_bytes!("../../tests/data/trash-ds-store");
    /// The same, with 300 items in a tree of three levels.
    const DEEP: &[u8] = include_bytes!("../../tests/data/trash-ds-store-deep");

    #[test]
    fn the_places_of_the_items_are_read() {
        let places = read(SAMPLE).unwrap();
        let expected = [
            ("a.txt", "Users/me/Desktop/a.txt"),
            // The second of its name has another one in the trash.
            ("a 12.34.56.txt", "Users/me/Documents/일/a.txt"),
            ("사진", "Users/me/사진 모음/사진"),
            // At the top of the volume.
            ("top.txt", "top.txt"),
        ];
        for (item, place) in expected {
            assert_eq!(places[item], Path::new(place));
        }
        // One that was moved here by hand has no place, nor has one with half of it, or a wrong one.
        for name in ["moved.txt", "half.txt", "up.txt", "slash.txt"] {
            assert!(!places.contains_key(name), "{name}");
        }
        assert_eq!(places.len(), expected.len());
    }

    #[test]
    fn every_level_of_the_tree_is_read() {
        let places = read(DEEP).unwrap();
        assert_eq!(places.len(), 300);
        for number in 0..300 {
            let name = format!("번호 {number:04}");
            assert_eq!(places[&name], Path::new("Volumes").join(&name));
        }
    }

    #[test]
    fn an_item_is_found_however_its_name_is_spelled() {
        let split: String = "사진".nfd().collect();
        assert_ne!(split, "사진");
        let now = SystemTime::now();
        let mut places = Places::new("/Volumes/USB".into(), SAMPLE, now);
        let expected = Path::new("/Volumes/USB/Users/me/사진 모음/사진");
        assert_eq!(places.of(OsStr::new(&split), now).unwrap(), expected);
        assert_eq!(places.of(OsStr::new("사진"), now).unwrap(), expected);
        assert_eq!(places.of(OsStr::new("moved.txt"), now), None);
        // It came after the record was written, which is of another one.
        let later = now + Duration::from_secs(1);
        assert_eq!(places.of(OsStr::new("사진"), later), None);
        // The folders of the user, by the way that leads there on every Mac.
        places.volume = "/".into();
        places
            .known
            .insert("b".into(), "System/Volumes/Data/Users/me/b".into());
        assert_eq!(
            places.of(OsStr::new("b"), now).unwrap(),
            Path::new("/Users/me/b")
        );
        let none = Places::new("/".into(), b"x", now);
        assert_eq!(none.of(OsStr::new("a.txt"), now), None);
    }

    #[test]
    fn what_is_no_such_file_gives_nothing() {
        assert_eq!(read(b""), None);
        assert_eq!(read(b"\0\0\0\x01Bud1"), None);
        for cut in [40, 2100, 5000, DEEP.len() / 2, DEEP.len() - 1] {
            assert_eq!(read(&DEEP[..cut]), None, "{cut}");
        }
        let mut other = SAMPLE.to_vec();
        other[4] = b'X';
        assert_eq!(read(&other), None);
    }

    /// Any change of its bytes is read to the end or given up: no panic, no endless walk.
    #[test]
    fn damaged_files_end() {
        let mut bytes = DEEP.to_vec();
        let mut dice = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..500 {
            let mut undo = Vec::new();
            for _ in 0..3 {
                dice ^= dice << 13;
                dice ^= dice >> 7;
                dice ^= dice << 17;
                let at = usize::try_from(dice >> 16).unwrap() % bytes.len();
                undo.push((at, bytes[at]));
                bytes[at] = dice.to_le_bytes()[0];
            }
            let _ = read(&bytes);
            for (at, byte) in undo.into_iter().rev() {
                bytes[at] = byte;
            }
        }
        assert!(read(&bytes).is_some());
    }

    #[test]
    fn a_ring_in_the_tree_is_given_up() {
        // The top node names its last child: let it name the top itself.
        let store = Store::open(DEEP).unwrap();
        let block = store.blocks[usize::try_from(store.top).unwrap()];
        let place = usize::try_from(block & !0x1F).unwrap() + 4;
        let mut bytes = DEEP.to_vec();
        assert_ne!(bytes[place..place + 4], [0; 4]);
        bytes[place..place + 4].copy_from_slice(&store.top.to_be_bytes());
        assert_eq!(read(&bytes), None);
    }

    /// Nodes that name the one below them many times over would be read for years, by no more than a
    /// few levels.
    #[test]
    fn a_node_with_many_above_it_is_given_up() {
        const SIZE: usize = 4096;
        let number = |value: usize| u32::try_from(value).unwrap().to_be_bytes();
        let mut bytes = vec![0; 4 + SIZE * 12];
        let mut put = |block: usize, at: usize, values: &[[u8; 4]]| {
            let from = 4 + block * SIZE + at;
            bytes[from..from + values.len() * 4].copy_from_slice(values.as_flattened());
        };
        put(0, 0, &[*b"Bud1", number(SIZE), number(SIZE), number(SIZE)]);
        // Eleven blocks of 4 KB: this list, the head of the tree, and nine nodes.
        let blocks: Vec<[u8; 4]> = (1..12).map(|block| number(block * SIZE + 12)).collect();
        put(1, 0, &[number(11), number(0)]);
        put(1, 8, &blocks);
        put(1, 8 + 256 * 4, &[number(1)]);
        let name = 8 + 256 * 4 + 4;
        put(2, 0, &[number(2)]);
        for node in 3..12 {
            // The last node has nothing below it and no records.
            let below = if node < 11 { node } else { 0 };
            let count = if below == 0 { 0 } else { 200 };
            put(node, 0, &[number(below), number(count)]);
            for child in 0..count {
                // The next node, and a record: a name of nothing, and a `bool`.
                put(
                    node,
                    8 + child * 17,
                    &[number(below), [0; 4], *b"aaaa", *b"bool"],
                );
            }
        }
        bytes[4 + SIZE + name] = 4;
        bytes[4 + SIZE + name + 1..][..4].copy_from_slice(b"DSDB");
        bytes[4 + SIZE + name + 5..][..4].copy_from_slice(&number(1));
        bytes[..4].copy_from_slice(&number(1));
        assert_eq!(Store::open(&bytes).unwrap().top, 2);

        let since = std::time::Instant::now();
        assert_eq!(read(&bytes), None);
        assert!(since.elapsed() < Duration::from_secs(5));
    }
}
