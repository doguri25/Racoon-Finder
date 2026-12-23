//! Layered pictures (PSD, PSB): the merged one that the file keeps beside its layers.
//!
//! Read here and not by a library, since only the last of the file's five sections matters: the
//! header says the size, three sections are skipped by their length, and the merged picture follows,
//! one channel after the other, as it is or packed by rows (`PackBits`). Grey and RGB of 8 and 16 bits
//! are read; other colours (CMYK, Lab) need a profile to look right and are refused. A file saved
//! without "maximize compatibility" says that it keeps a white picture here, and the small one it has
//! for lists of files shows in its place.

use rf_vfs::CancelToken;

use crate::{Limits, Picture, Pixels, Refused, checkpoint};

/// The bytes of a file, taken from the front.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Refused> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(Refused::Broken)?;
        self.0 = rest;
        Ok(taken)
    }

    /// A number of `size` bytes, the highest first.
    fn number(&mut self, size: usize) -> Result<usize, Refused> {
        self.take(size)?.iter().try_fold(0_usize, |value, byte| {
            value
                .checked_mul(256)
                .map(|value| value + usize::from(*byte))
                .ok_or(Refused::Broken)
        })
    }

    /// A section that says its length in `size` bytes.
    fn section(&mut self, size: usize) -> Result<&'a [u8], Refused> {
        let length = self.number(size)?;
        self.take(length)
    }
}

/// What is told about a picture besides its pixels: `None` for what is not there.
fn told(notes: &[u8], number: usize) -> Option<&[u8]> {
    let mut from = Bytes(notes);
    loop {
        from.take(4).ok()?;
        let found = from.number(2).ok()?;
        // Its name, whose length counts itself and is made even, as that of the rest is.
        let name = from.number(1).ok()?;
        from.take(name + (name + 1) % 2).ok()?;
        let length = from.number(4).ok()?;
        let note = from.take(length).ok()?;
        if found == number {
            return Some(note);
        }
        from.take(length % 2).ok()?;
    }
}

/// Whether `notes` say that the merged picture is none.
fn is_unmerged(notes: &[u8]) -> bool {
    const VERSION: usize = 1057;
    told(notes, VERSION).is_some_and(|note| note.get(4) == Some(&0))
}

/// The small picture `notes` hold, a JPEG.
fn small(notes: &[u8]) -> Option<&[u8]> {
    const SMALL: usize = 1036;
    let mut from = Bytes(told(notes, SMALL)?);
    let packed = from.number(4).ok()? == 1;
    // Its size in many ways.
    from.take(24).ok()?;
    packed.then_some(from.0)
}

/// What a file has to show.
pub enum Layered<'a> {
    Merged(Picture),
    /// Only a small picture, a JPEG, of one of this size.
    Small(&'a [u8], (u32, u32)),
}

pub fn read<'a>(
    bytes: &'a [u8],
    limits: Limits,
    cancel: &CancelToken,
) -> Result<Layered<'a>, Refused> {
    let mut from = Bytes(bytes);
    from.take(4)?;
    // Version 2 is the large document (PSB), whose lengths are longer.
    let large = match from.number(2)? {
        1 => false,
        2 => true,
        _ => return Err(Refused::Broken),
    };
    from.take(6)?;
    let channels = from.number(2)?;
    let side = |value: usize| u32::try_from(value).map_err(|_| Refused::TooLarge);
    let height = side(from.number(4)?)?;
    let width = side(from.number(4)?)?;
    let depth = from.number(2)?;
    let mode = from.number(2)?;
    if width == 0 || height == 0 {
        return Err(Refused::Broken);
    }
    if !limits.hold(width, height) {
        return Err(Refused::TooLarge);
    }
    let shown = match mode {
        1 => 1,
        3 => 3,
        _ => return Err(Refused::Broken),
    };
    if channels < shown || channels > 56 || !matches!(depth, 8 | 16) {
        return Err(Refused::Broken);
    }
    from.section(4)?;
    let notes = from.section(4)?;
    if is_unmerged(notes) {
        let small = small(notes).ok_or(Refused::Broken)?;
        return Ok(Layered::Small(small, (width, height)));
    }
    from.section(if large { 8 } else { 4 })?;
    let rgba = merged(
        from,
        (width, height),
        (channels, shown),
        depth,
        large,
        cancel,
    )?;
    Ok(Layered::Merged(Picture {
        pixels: Pixels {
            width,
            height,
            rgba,
        },
        width,
        height,
    }))
}

/// The pixels of the merged picture `from` holds: `width` × `height` of `channels`, the first
/// `shown` of which are its colours, with `depth` bits each, in a file with long lengths when it is
/// `large`.
fn merged(
    mut from: Bytes<'_>,
    (width, height): (u32, u32),
    (channels, shown): (usize, usize),
    depth: usize,
    large: bool,
    cancel: &CancelToken,
) -> Result<Vec<u8>, Refused> {
    let (columns, rows) = (width as usize, height as usize);
    let step = depth / 8;
    let row_bytes = columns * step;
    let packed = match from.number(2)? {
        0 => false,
        1 => true,
        _ => return Err(Refused::Broken),
    };
    // What is there is looked at before the pixels are made: a short file that declares a huge
    // picture costs nothing. A packed row takes a byte for every 64 it gives at the least.
    let least = if packed {
        row_bytes.div_ceil(64)
    } else {
        row_bytes
    };
    if from.0.len() < least.saturating_mul(rows).saturating_mul(shown) {
        return Err(Refused::Broken);
    }
    let mut lengths = Vec::new();
    if packed {
        let size = if large { 4 } else { 2 };
        for row in 0..rows * channels {
            let length = from.number(size)?;
            if row < rows * shown {
                lengths.push(length);
            }
        }
    }

    let mut rgba = vec![255; columns * rows * 4];
    let mut row = Vec::with_capacity(row_bytes);
    for channel in 0..shown {
        checkpoint(cancel)?;
        for y in 0..rows {
            let values = if packed {
                unpack(from.take(lengths[channel * rows + y])?, row_bytes, &mut row)?;
                &row[..]
            } else {
                from.take(row_bytes)?
            };
            let line = &mut rgba[y * columns * 4..][..columns * 4];
            // The high byte of a value of 16 bits comes first.
            for (pixel, value) in line
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(values.chunks_exact(step))
            {
                if shown == 1 {
                    pixel[..3].fill(value[0]);
                } else {
                    pixel[channel] = value[0];
                }
            }
        }
    }
    Ok(rgba)
}

/// Unpacks a row of `length` bytes (`PackBits`) into `row`.
fn unpack(packed: &[u8], length: usize, row: &mut Vec<u8>) -> Result<(), Refused> {
    row.clear();
    let mut from = Bytes(packed);
    while row.len() < length {
        let head = from.take(1)?[0];
        match head {
            0..=127 => row.extend_from_slice(from.take(usize::from(head) + 1)?),
            // Nothing: some programs fill a row with it.
            128 => {}
            129.. => {
                let value = from.take(1)?[0];
                row.resize(row.len() + 257 - usize::from(head), value);
            }
        }
    }
    row.truncate(length);
    Ok(())
}
