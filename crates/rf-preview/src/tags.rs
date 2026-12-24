//! The tagged values of a TIFF, which is also how a camera writes what it knows into a photo of
//! another kind (EXIF).
//!
//! Read here and not by a library: the one that finds them copies a text for every NUL in it, which
//! makes a gigabyte of eight megabytes. Here a value is only looked at where it stands.

/// How a raw file of Panasonic begins.
pub const PANASONIC: &[u8; 4] = b"IIU\0";

/// The block that holds the values: a whole TIFF, or what a photo of another kind carries.
#[derive(Clone, Copy)]
pub struct Tags<'a> {
    bytes: &'a [u8],
    /// Whether the lowest byte of a number comes first.
    little: bool,
}

/// What a directory says of a value: its kind, how many of it there are, and the last four bytes,
/// which are the value when it fits, or else tell where it is.
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub kind: u16,
    pub count: u32,
    last: Tags<'a>,
}

impl<'a> Entry<'a> {
    /// The bytes of the value, one for each of its `count`, when it stands here: of up to four.
    pub fn here(self) -> Option<&'a [u8]> {
        let count = usize::try_from(self.count).ok()?;
        self.last.bytes.get(..4)?.get(..count)
    }

    /// Where the value is, when it does not stand here.
    pub fn place(self) -> Option<u32> {
        self.last.long(0)
    }

    /// The one whole number that it is.
    pub fn number(self) -> Option<u32> {
        match (self.count, self.kind) {
            (1, 3) => self.last.short(0).map(u32::from),
            (1, 4 | 13) => self.last.long(0),
            _ => None,
        }
    }
}

/// A value: `count` of a kind, one after the other.
#[derive(Clone, Copy)]
pub struct Value<'a> {
    from: Tags<'a>,
    kind: u16,
}

impl<'a> Tags<'a> {
    /// `None` when `bytes` do not begin as such a block does. Two makers of cameras write a mark of
    /// their own into their raw files, which are the same for the rest: Olympus and
    /// [Panasonic](PANASONIC).
    pub fn of(bytes: &'a [u8]) -> Option<Tags<'a>> {
        let little = match bytes.first_chunk()? {
            b"II*\0" | b"IIRO" | b"IIRS" | PANASONIC => true,
            b"MM\0*" | b"MMOR" => false,
            _ => return None,
        };
        Some(Tags { bytes, little })
    }

    /// `bytes` of the block that `self` is of.
    pub fn with(self, bytes: &[u8]) -> Tags<'_> {
        Tags {
            bytes,
            little: self.little,
        }
    }

    /// Where the first directory is: of the picture itself, and of what leads to the others.
    pub fn first(self) -> Option<u32> {
        self.long(4)
    }

    /// What the directory at `directory` says of `tag`.
    pub fn entry(self, directory: u32, tag: u16) -> Option<Entry<'a>> {
        let directory = usize::try_from(directory).ok()?;
        let count = usize::from(self.short(directory)?);
        let entries = self.bytes.get(directory.checked_add(2)?..)?;
        let (entries, _) = entries.as_chunks::<12>();
        let entry = entries.iter().take(count).find(|entry| {
            self.within(*entry)
                .short(0)
                .is_some_and(|found| found == tag)
        })?;
        let entry = self.within(entry);
        Some(Entry {
            kind: entry.short(2)?,
            count: entry.long(4)?,
            last: self.within(entry.bytes.get(8..)?),
        })
    }

    /// The value of `tag` in the directory at `directory`, when all of it is there.
    pub fn value(self, directory: u32, tag: u16) -> Option<Value<'a>> {
        let Entry { kind, count, last } = self.entry(directory, tag)?;
        let size = match kind {
            1 | 2 | 7 => 1,
            3 => 2,
            4 => 4,
            5 => 8,
            _ => return None,
        };
        let length = usize::try_from(count).ok()?.checked_mul(size)?;
        // One of four bytes or fewer stands in the entry itself.
        let bytes = if length <= 4 {
            last.bytes
        } else {
            self.bytes.get(usize::try_from(last.long(0)?).ok()?..)?
        };
        Some(Value {
            from: self.within(bytes.get(..length)?),
            kind,
        })
    }

    fn within(self, bytes: &'a [u8]) -> Tags<'a> {
        Tags { bytes, ..self }
    }

    pub fn short(self, at: usize) -> Option<u16> {
        let bytes = self.bytes.get(at..)?.first_chunk()?;
        Some(if self.little {
            u16::from_le_bytes(*bytes)
        } else {
            u16::from_be_bytes(*bytes)
        })
    }

    pub fn long(self, at: usize) -> Option<u32> {
        let bytes = self.bytes.get(at..)?.first_chunk()?;
        Some(if self.little {
            u32::from_le_bytes(*bytes)
        } else {
            u32::from_be_bytes(*bytes)
        })
    }
}

impl<'a> Value<'a> {
    /// The first of its whole numbers.
    pub fn number(self) -> Option<u32> {
        match self.kind {
            1 => self.from.bytes.first().map(|byte| u32::from(*byte)),
            3 => self.from.short(0).map(u32::from),
            4 => self.from.long(0),
            _ => None,
        }
    }

    /// The fraction at `index`: what is above the line and what is below.
    pub fn fraction(self, index: usize) -> Option<(u32, u32)> {
        let at = index.checked_mul(8).filter(|_| self.kind == 5)?;
        Some((self.from.long(at)?, self.from.long(at + 4)?))
    }

    /// The text, up to its end or to the first NUL.
    pub fn text(self) -> Option<&'a [u8]> {
        if self.kind != 2 {
            return None;
        }
        self.from.bytes.split(|byte| *byte == 0).next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with one directory of `entries` (tag, kind, count, value), and `rest` after it.
    fn block(entries: &[(u16, u16, u32, [u8; 4])], rest: &[u8]) -> Vec<u8> {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        bytes.extend(u16::try_from(entries.len()).expect("few").to_le_bytes());
        for (tag, kind, count, value) in entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            bytes.extend(value);
        }
        bytes.extend([0; 4]);
        bytes.extend(rest);
        bytes
    }

    #[test]
    fn a_value_is_read_where_it_stands() {
        // The rest begins after a header of 8 bytes, 5 entries of 12, their count and what is next.
        let far = 8 + 2 + 5 * 12 + 4;
        let entries = [
            (1, 3, 1, [7, 0, 0, 0]),
            (2, 2, 3, *b"ab\0\0"),
            (3, 2, 6, [far, 0, 0, 0]),
            (4, 5, 1, [far + 6, 0, 0, 0]),
            (5, 2, 7000, [far, 0, 0, 0]),
        ];
        let bytes = block(&entries, b"cd\0ef\0\x01\0\0\0\x02\0\0\0");
        let tags = Tags::of(&bytes).expect("a block");
        let first = tags.first().expect("a directory");
        let value = |tag| tags.value(first, tag);
        assert_eq!(value(1).and_then(Value::number), Some(7));
        assert_eq!(value(1).and_then(Value::text), None);
        assert_eq!(value(2).and_then(Value::text), Some(&b"ab"[..]));
        assert_eq!(value(3).and_then(Value::text), Some(&b"cd"[..]));
        assert_eq!(value(4).and_then(|value| value.fraction(0)), Some((1, 2)));
        assert_eq!(value(4).and_then(|value| value.fraction(1)), None);
        // One that goes past the end, and one that is not there.
        assert!(value(5).is_none());
        assert!(value(6).is_none());
        assert!(tags.value(u32::MAX, 1).is_none());
        assert!(Tags::of(b"II").is_none());
    }
}
