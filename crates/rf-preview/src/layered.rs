//! Layered pictures (PSD, PSB): the merged one that the file keeps beside its layers.
//!
//! Read here and not by a library, since only the last of the file's five sections matters: the
//! header says the size, three sections are skipped by their length, and the merged picture follows,
//! one channel after the other, as it is or packed by rows (`PackBits`). Grey and RGB of 8 and 16 bits
//! are read; other colours (CMYK, Lab) need a profile to look right and are refused. A file saved
//! without "maximize compatibility" keeps a white picture here.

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

    /// Goes past a section that says its length in `size` bytes.
    fn skip_section(&mut self, size: usize) -> Result<(), Refused> {
        let length = self.number(size)?;
        self.take(length).map(|_| ())
    }
}

pub fn read(bytes: &[u8], limits: Limits, cancel: &CancelToken) -> Result<Picture, Refused> {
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
    from.skip_section(4)?;
    from.skip_section(4)?;
    from.skip_section(if large { 8 } else { 4 })?;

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
    Ok(Picture {
        pixels: Pixels {
            width,
            height,
            rgba,
        },
        width,
        height,
    })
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
