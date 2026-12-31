//! What a camera wrote into a photo, written anew for the picture that is made of it.
//!
//! It is a block of directories (the first of a TIFF, and those of how and of where the photo was taken),
//! each of tagged values. The values are taken over as they are. Left out is what would be wrong in
//! another file: how the photo is to be turned, the small picture beside it, how large it was, and the
//! notes that only the maker of the camera reads, which name places in the old file.

/// How a photo shows that is not to be turned.
const UPRIGHT: u16 = 1;
/// The longest value that is taken over, in bytes.
const LONGEST: usize = 2048;
/// The most values of one directory that are looked at.
const MOST: usize = 256;
/// The longest block that a JPEG has room for, with some left for what comes with it.
const ROOM: usize = 60_000;

/// The kinds of values that are written here.
const SHORT: u16 = 3;
const LONG: u16 = 4;

mod tag {
    pub const TURN: u16 = 0x0112;
    /// Where the directory of how the photo was taken is, and the one of where.
    pub const HOW: u16 = 0x8769;
    pub const WHERE: u16 = 0x8825;
    /// In the directory of how: the notes of the maker, the space of the colors, and how large it is.
    pub const NOTES: u16 = 0x927c;
    pub const SPACE: u16 = 0xa001;
    pub const WIDTH: u16 = 0xa002;
    pub const HEIGHT: u16 = 0xa003;
    /// Another directory, which says how the file goes together with others.
    pub const OTHERS: u16 = 0xa005;
    /// Those of the first directory that tell of the photo and not of the file: what it shows, the
    /// maker and the model of the camera, its program, the date, who took it, and whose it is.
    pub const OF_THE_PHOTO: [u16; 7] = [0x010e, 0x010f, 0x0110, 0x0131, 0x0132, 0x013b, 0x8298];
}

/// A block, and which byte of a number comes first in it.
#[derive(Clone, Copy)]
struct Block<'a> {
    bytes: &'a [u8],
    little: bool,
}

/// A value of a directory: its tag, its kind, how many of it there are, and its bytes.
#[derive(Clone)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    bytes: Vec<u8>,
}

impl<'a> Block<'a> {
    fn of(bytes: &'a [u8]) -> Option<Block<'a>> {
        let little = match bytes.first_chunk()? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        Some(Block { bytes, little })
    }

    fn short(self, at: usize) -> Option<u16> {
        let bytes = *self.bytes.get(at..)?.first_chunk()?;
        Some(if self.little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn long(self, at: usize) -> Option<u32> {
        let bytes = *self.bytes.get(at..)?.first_chunk()?;
        Some(if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn place(self, at: usize) -> Option<usize> {
        usize::try_from(self.long(at)?).ok()
    }

    /// The values of the directory at `at` that are whole, and not too long.
    fn directory(self, at: usize) -> Vec<Entry> {
        let count = self.short(at).map_or(0, usize::from).min(MOST);
        let entry = |index: usize| {
            let at = at.checked_add(2 + index * 12)?;
            let (tag, kind, count) = (self.short(at)?, self.short(at + 2)?, self.long(at + 4)?);
            let size = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => return None,
            };
            let length = usize::try_from(count).ok()?.checked_mul(size)?;
            // One of four bytes or fewer stands in the entry itself.
            let from = if length <= 4 {
                at + 8
            } else {
                self.place(at + 8)?
            };
            let bytes = (length <= LONGEST).then(|| self.bytes.get(from..)?.get(..length))??;
            Some(Entry {
                tag,
                kind,
                count,
                bytes: bytes.to_vec(),
            })
        };
        (0..count).filter_map(entry).collect()
    }

    /// The directory that the one at `at` names by `tag`.
    fn inner(self, at: usize, tag: u16) -> Vec<Entry> {
        let first = self.directory(at);
        let named = first.iter().find(|entry| entry.tag == tag);
        let place = named.and_then(|entry| {
            let block = Block {
                bytes: &entry.bytes,
                ..self
            };
            block.place(0)
        });
        place.map_or_else(Vec::new, |place| self.directory(place))
    }

    fn number(self, number: u16) -> [u8; 2] {
        if self.little {
            number.to_le_bytes()
        } else {
            number.to_be_bytes()
        }
    }

    fn long_number(self, number: u32) -> [u8; 4] {
        if self.little {
            number.to_le_bytes()
        } else {
            number.to_be_bytes()
        }
    }

    fn short_entry(self, tag: u16, value: u16) -> Entry {
        Entry {
            tag,
            kind: SHORT,
            count: 1,
            bytes: self.number(value).to_vec(),
        }
    }

    fn long_entry(self, tag: u16, value: u32) -> Entry {
        Entry {
            tag,
            kind: LONG,
            count: 1,
            bytes: self.long_number(value).to_vec(),
        }
    }

    /// Writes `entries` to the end of `block`, those that are longer than four bytes after the rest.
    fn write(self, entries: &[Entry], block: &mut Vec<u8>) -> Option<()> {
        let mut far = block.len() + 2 + entries.len() * 12 + 4;
        let mut values = Vec::new();
        block.extend(self.number(u16::try_from(entries.len()).ok()?));
        for entry in entries {
            block.extend(self.number(entry.tag));
            block.extend(self.number(entry.kind));
            block.extend(self.long_number(entry.count));
            if entry.bytes.len() <= 4 {
                let mut here = [0; 4];
                here[..entry.bytes.len()].copy_from_slice(&entry.bytes);
                block.extend(here);
            } else {
                block.extend(self.long_number(u32::try_from(far).ok()?));
                values.extend(&entry.bytes);
                // Each begins at an even place.
                values.resize(values.len().next_multiple_of(2), 0);
                far += entry.bytes.len().next_multiple_of(2);
            }
        }
        // No other directory comes after it.
        block.extend([0; 4]);
        block.extend(values);
        Some(())
    }
}

/// The first of each tag, in their order, which is how they have to stand.
fn in_order(mut entries: Vec<Entry>) -> Vec<Entry> {
    entries.sort_by_key(|entry| entry.tag);
    entries.dedup_by_key(|entry| entry.tag);
    entries
}

/// What the camera wrote as `block`, for an upright picture of `width` × `height` pixels in sRGB that was
/// made of the photo; `None` when nothing in it is worth keeping.
pub(crate) fn anew(block: &[u8], (width, height): (u32, u32)) -> Option<Vec<u8>> {
    const SRGB: u16 = 1;
    let from = Block::of(block)?;
    let first = from.place(4)?;
    let mut photo = from.directory(first);
    photo.retain(|entry| tag::OF_THE_PHOTO.contains(&entry.tag));
    let mut how = from.inner(first, tag::HOW);
    how.retain(|entry| {
        let left_out = [tag::NOTES, tag::SPACE, tag::WIDTH, tag::HEIGHT, tag::OTHERS];
        !left_out.contains(&entry.tag)
    });
    let place = in_order(from.inner(first, tag::WHERE));
    if photo.is_empty() && how.is_empty() && place.is_empty() {
        return None;
    }
    how.push(from.short_entry(tag::SPACE, SRGB));
    how.push(from.long_entry(tag::WIDTH, width));
    how.push(from.long_entry(tag::HEIGHT, height));
    let how = in_order(how);

    photo.push(from.short_entry(tag::TURN, UPRIGHT));
    // Where the others will be is known once all are counted.
    photo.push(from.long_entry(tag::HOW, 0));
    if !place.is_empty() {
        photo.push(from.long_entry(tag::WHERE, 0));
    }
    let mut photo = in_order(photo);
    let mut others: Vec<u8> = Vec::new();
    let begin = [&block[..2], &from.number(42), &from.long_number(8)].concat();
    let mut anew = begin.clone();
    from.write(&photo, &mut anew)?;
    for (tag, entries) in [(tag::HOW, how), (tag::WHERE, place)] {
        let at = u32::try_from(anew.len() + others.len()).ok()?;
        if let Some(entry) = photo.iter_mut().find(|entry| entry.tag == tag) {
            entry.bytes = from.long_number(at).to_vec();
            // What it says of places counts from the beginning of the block.
            let mut so_far = vec![0; anew.len() + others.len()];
            from.write(&entries, &mut so_far)?;
            others.extend(&so_far[anew.len() + others.len()..]);
        }
    }
    anew = begin;
    from.write(&photo, &mut anew)?;
    anew.extend(others);
    (anew.len() <= ROOM).then_some(anew)
}

#[cfg(test)]
mod tests {
    use rf_preview::{PictureKind, facts};

    use super::*;

    /// A block with a directory of the photo, one of how it was taken and one of where.
    fn block(little: bool) -> Vec<u8> {
        let from = Block { bytes: &[], little };
        let words = |tag, text: &[u8]| Entry {
            tag,
            kind: 2,
            count: u32::try_from(text.len()).expect("short"),
            bytes: text.to_vec(),
        };
        let place = |tag, degrees: u32| Entry {
            tag,
            kind: 5,
            count: 3,
            bytes: [degrees, 1, 30, 1, 0, 1]
                .into_iter()
                .flat_map(|number| from.long_number(number))
                .collect(),
        };
        let how = [
            words(0x9003, b"2024:05:06 07:08:09\0"),
            words(tag::NOTES, &[7; 1000]),
            from.long_entry(tag::WIDTH, 9999),
        ];
        let far = [
            words(1, b"S\0"),
            place(2, 37),
            words(3, b"W\0"),
            place(4, 127),
        ];
        let begin: &[u8] = if little {
            b"II*\0\x08\0\0\0"
        } else {
            b"MM\0*\0\0\0\x08"
        };
        let mut whole = begin.to_vec();
        let mut first = vec![
            words(0x010f, b"Maker\0"),
            words(0x0110, b"M7\0"),
            from.long_entry(0x0111, 1234),
            from.short_entry(tag::TURN, 6),
            from.long_entry(tag::HOW, 0),
            from.long_entry(tag::WHERE, 0),
        ];
        from.write(&first, &mut whole).expect("written");
        first[4] = from.long_entry(tag::HOW, u32::try_from(whole.len()).expect("small"));
        from.write(&how, &mut whole).expect("written");
        first[5] = from.long_entry(tag::WHERE, u32::try_from(whole.len()).expect("small"));
        from.write(&far, &mut whole).expect("written");
        let mut head = begin.to_vec();
        from.write(&first, &mut head).expect("written");
        whole[..head.len()].copy_from_slice(&head);
        whole
    }

    #[test]
    fn what_tells_of_the_photo_stays() {
        for little in [true, false] {
            let old = block(little);
            let new = anew(&old, (300, 200)).expect("a block");
            // A block is a TIFF of its own, as far as this goes.
            assert_eq!(
                facts(&new, PictureKind::Tiff),
                facts(&old, PictureKind::Tiff)
            );
            let told = facts(&new, PictureKind::Tiff);
            assert_eq!(told.camera.as_deref(), Some("Maker M7"));
            assert_eq!(told.place, Some((-37.5, -127.5)));
            assert!(told.taken.is_some());
            let from = Block::of(&new).expect("a block");
            let first = from.directory(8);
            let tags: Vec<u16> = first.iter().map(|entry| entry.tag).collect();
            assert_eq!(tags, [0x010f, 0x0110, tag::TURN, tag::HOW, tag::WHERE]);
            assert_eq!(first[2].bytes, from.number(UPRIGHT));
            let how = from.inner(8, tag::HOW);
            let tags: Vec<u16> = how.iter().map(|entry| entry.tag).collect();
            assert_eq!(tags, [0x9003, tag::SPACE, tag::WIDTH, tag::HEIGHT]);
            assert_eq!(how[2].bytes, from.long_number(300));
            // Once more it stays as it is.
            assert_eq!(anew(&new, (300, 200)), Some(new.clone()));
        }
    }

    #[test]
    fn a_damaged_block_does_no_harm() {
        let whole = block(true);
        for length in 0..whole.len() {
            let _ = anew(&whole[..length], (1, 1));
        }
        for at in 0..whole.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut bytes = whole.clone();
                bytes[at] = value;
                let _ = anew(&bytes, (1, 1));
            }
        }
        assert_eq!(anew(b"II*\0\x08\0\0\0\0\0\0\0\0\0", (1, 1)), None);
        assert_eq!(anew(b"", (1, 1)), None);
    }

    #[test]
    fn a_block_that_is_too_long_is_left_out() {
        let from = Block {
            bytes: &[],
            little: true,
        };
        let long = |tag| Entry {
            tag,
            kind: 7,
            count: 2000,
            bytes: vec![1; 2000],
        };
        let mut whole = b"II*\0\x08\0\0\0".to_vec();
        let first = [from.long_entry(tag::HOW, 26)];
        from.write(&first, &mut whole).expect("written");
        let how: Vec<Entry> = (0..40).map(long).collect();
        from.write(&how, &mut whole).expect("written");
        assert_eq!(anew(&whole, (1, 1)), None);
    }
}
