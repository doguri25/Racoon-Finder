//! A picture at halves of its size.
//!
//! A screen that shows a large photo small picks one pixel in many, and the photo flickers and
//! shows patterns that are not in it. The mean of what a pixel stands for does not: each level is
//! the one above at half its size, and a view takes the smallest that is not below what it shows.

use rf_vfs::CancelToken;

use crate::{Pixels, Refused, checkpoint};

/// The long side of the last level: a view smaller than this asks for no better one.
const SMALLEST: u32 = 512;

/// `pixels` and its halves, the largest first, without those over `largest` on their long side
/// (what a graphics card holds). The last has a long side of 512 at most.
pub fn levels(pixels: Pixels, largest: u32, cancel: &CancelToken) -> Result<Vec<Pixels>, Refused> {
    let mut levels = Vec::new();
    let mut level = pixels;
    loop {
        checkpoint(cancel)?;
        let long = level.width.max(level.height);
        let next = (long > SMALLEST).then(|| half(&level));
        if long <= largest.max(1) || next.is_none() {
            levels.push(level);
        }
        match next {
            Some(next) => level = next,
            None => return Ok(levels),
        }
    }
}

/// `pixels` at half its size: each pixel is the mean of the up to four it stands for, by how much
/// each of them covers (its alpha), so that what is see-through gives no colour to its edge.
fn half(pixels: &Pixels) -> Pixels {
    let (from_width, from_height) = (pixels.width as usize, pixels.height as usize);
    let (width, height) = (from_width.div_ceil(2), from_height.div_ceil(2));
    let mut rgba = Vec::with_capacity(width * height * 4);
    let stride = from_width * 4;
    for y in 0..height {
        let upper = &pixels.rgba[y * 2 * stride..][..stride];
        // The last row of an odd height stands for itself twice.
        let lower = &pixels.rgba[(y * 2 + 1).min(from_height - 1) * stride..][..stride];
        for (upper, lower) in upper.chunks(8).zip(lower.chunks(8)) {
            let right = upper.len() - 4;
            let four = [&upper[..4], &upper[right..], &lower[..4], &lower[right..]];
            rgba.extend_from_slice(&mean(four));
        }
    }
    Pixels {
        width: u32::try_from(width).unwrap_or(u32::MAX),
        height: u32::try_from(height).unwrap_or(u32::MAX),
        rgba,
    }
}

/// The `from.0` × `from.1` pixels of `rgba` at `to.0` × `to.1`, neither side of which is longer nor
/// 0: each pixel is the mean of what it stands for, by how much of it each covers and by its alpha,
/// so that what is see-through gives no colour to its edge.
pub fn smaller(rgba: &[u8], from: (u32, u32), to: (u32, u32)) -> Vec<u8> {
    let (width, height) = (from.0 as usize, from.1 as usize);
    let (across, down) = (to.0 as usize, to.1 as usize);
    let all = u64::from(from.0) * u64::from(from.1);
    let byte = |value: u64| u8::try_from(value).unwrap_or(u8::MAX);
    let mut made = Vec::with_capacity(across * down * 4);
    let mut row = vec![[0_u64; 4]; across];
    let mut sums = row.clone();
    for (y, line) in rgba.chunks_exact(width * 4).take(height).enumerate() {
        row.fill([0; 4]);
        for (x, pixel) in line.as_chunks::<4>().0.iter().enumerate() {
            let alpha = u64::from(pixel[3]);
            for (at, part) in parts(x, width, across) {
                let sum = &mut row[at];
                for channel in 0..3 {
                    sum[channel] += u64::from(pixel[channel]) * alpha * part;
                }
                sum[3] += alpha * part;
            }
        }
        for (_, part) in parts(y, height, down) {
            for (sum, more) in sums.iter_mut().zip(&row) {
                for channel in 0..4 {
                    sum[channel] += more[channel] * part;
                }
            }
            // The last row that this one stands for a part of.
            if (y + 1) * down >= (made.len() / 4 / across + 1) * height {
                for [red, green, blue, alpha] in &mut sums {
                    let colour = |sum: u64| byte((sum + *alpha / 2) / (*alpha).max(1));
                    made.extend([colour(*red), colour(*green), colour(*blue)]);
                    made.push(byte((*alpha + all / 2) / all));
                }
                sums.fill([0; 4]);
            }
        }
    }
    made
}

/// Which of `to` pixels the one at `at` of `from` is a part of, and how much of it is, in parts of
/// `from`: two at most when there are no more of them.
fn parts(at: usize, from: usize, to: usize) -> impl Iterator<Item = (usize, u64)> {
    let (start, end) = (at * to, (at + 1) * to);
    (start / from..end.div_ceil(from)).map(move |place| {
        let part = end.min((place + 1) * from) - start.max(place * from);
        (place, part as u64)
    })
}

/// The mean of four pixels, each weighed by its alpha.
fn mean(four: [&[u8]; 4]) -> [u8; 4] {
    let sum = |channel: usize| four.iter().map(|p| u32::from(p[channel])).sum::<u32>();
    let byte = |value: u32| u8::try_from(value).unwrap_or(u8::MAX);
    let alpha = sum(3);
    if alpha == 4 * 255 {
        return [
            byte((sum(0) + 2) / 4),
            byte((sum(1) + 2) / 4),
            byte((sum(2) + 2) / 4),
            255,
        ];
    }
    if alpha == 0 {
        return [0; 4];
    }
    let weighed = |channel: usize| {
        let sum: u32 = four
            .iter()
            .map(|p| u32::from(p[channel]) * u32::from(p[3]))
            .sum();
        byte((sum + alpha / 2) / alpha)
    };
    [weighed(0), weighed(1), weighed(2), byte((alpha + 2) / 4)]
}
