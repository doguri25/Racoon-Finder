//! WMA and WMV: objects, each with a number of sixteen bytes and its size, in a head of its own.

use std::io::{Read, Seek};
use std::time::Duration;

use super::bounded::{Bounded, little, little_long, little_short};
use super::{LARGEST_COVER, Media, words};

pub(super) const HEADER: [u8; 16] = guid(0x3026_b275_8e66_cf11_a6d9_00aa_0062_ce6c);
const FILE: [u8; 16] = guid(0xa1dc_ab8c_47a9_cf11_8ee4_00c0_0c20_5365);
const STREAM: [u8; 16] = guid(0x9107_dcb7_b7a9_cf11_8ee6_00c0_0c20_5365);
const VIDEO: [u8; 16] = guid(0xc0ef_19bc_4d5b_cf11_a8fd_0080_5f5c_442b);
const WORDS: [u8; 16] = guid(0x3326_b275_8e66_cf11_a6d9_00aa_0062_ce6c);
const MORE_WORDS: [u8; 16] = guid(0x40a4_d0d2_07e3_d211_97f0_00a0_c95e_a850);
const MORE: [u8; 16] = guid(0xb503_bf5f_2ea9_cf11_8ee3_00c0_0c20_5365);
const LIBRARY: [u8; 16] = guid(0x941c_2344_9894_d149_a141_1d13_4e45_7054);

/// The most objects, and the most words of one, that are looked at.
const MOST_OBJECTS: u32 = 2000;
/// The largest object that is read: a picture is in it.
const LARGEST: u64 = LARGEST_COVER + 1024 * 1024;

/// The sixteen bytes as they stand in the file.
const fn guid(bytes: u128) -> [u8; 16] {
    bytes.to_be_bytes()
}

pub(super) fn read<R: Read + Seek>(from: &mut Bounded<'_, R>) -> Media {
    let mut media = Media::default();
    from.go_to(0);
    let Some(head) = from.next(30, 30) else {
        return media;
    };
    let ends = little_long(&head, 16).unwrap_or(0).min(from.length());
    let mut left = MOST_OBJECTS;
    objects(from, (30, ends), &mut left, &mut media, 0);
    media
}

/// Reads the objects in `within`, which begins and ends there.
fn objects<R: Read + Seek>(
    from: &mut Bounded<'_, R>,
    within: (u64, u64),
    left: &mut u32,
    media: &mut Media,
    depth: u8,
) {
    let (mut at, ends) = within;
    while at < ends && *left > 0 {
        *left -= 1;
        from.go_to(at);
        let Some(head) = from.next(24, 24) else {
            return;
        };
        let Some(next) = little_long(&head, 16)
            .filter(|size| *size >= 24)
            .and_then(|size| at.checked_add(size))
            .map(|next| next.min(ends))
        else {
            return;
        };
        if head.starts_with(&MORE) && depth == 0 {
            objects(from, (at + 46, next), left, media, 1);
        } else if [FILE, STREAM, WORDS, MORE_WORDS, LIBRARY]
            .iter()
            .any(|kind| head.starts_with(kind))
            && let Some(body) = next
                .checked_sub(at + 24)
                .and_then(|size| from.next(size, LARGEST))
        {
            // One that is cut short says what it does until then.
            let _ = object(&head[..16], &body, media);
        }
        at = next;
    }
}

fn object(kind: &[u8], body: &[u8], media: &mut Media) -> Option<()> {
    if *kind == FILE {
        let long = Duration::from_micros(little_long(body, 40)? / 10);
        let before = Duration::from_millis(little_long(body, 56)?);
        media.length = Some(long.saturating_sub(before));
        media.bitrate = little(body, 76).map(|rate| rate / 1000);
    } else if *kind == STREAM {
        if body.starts_with(&VIDEO) && media.size.is_none() {
            media.size = Some((little(body, 54)?, little(body, 58)?));
        }
    } else if *kind == WORDS {
        let title = usize::from(little_short(body, 0)?);
        let author = usize::from(little_short(body, 2)?);
        let line =
            |from: usize, long: usize| words::line(&words::of_wide(body.get(from..from + long)?));
        media.title = media.title.take().or(line(10, title));
        media.artist = media.artist.take().or(line(10 + title, author));
    } else if *kind == MORE_WORDS {
        let mut rest = body.get(2..)?;
        for _ in 0..little_short(body, 0)? {
            let name = piece(&mut rest, 0)?;
            let kind = little_short(rest, 0)?;
            let value = piece(&mut rest, 2)?;
            word(&words::of_wide(name), kind, value, media);
        }
    } else if *kind == LIBRARY {
        let mut rest = body.get(2..)?;
        for _ in 0..little_short(body, 0)? {
            // Its language and stream, then the lengths of its name and of what it says.
            let (name, kind) = (little_short(rest, 4)?, little_short(rest, 6)?);
            let value = usize::try_from(little(rest, 8)?).ok()?;
            let after = rest.get(12..)?;
            let (name, after) = after.split_at_checked(usize::from(name))?;
            let (value, after) = after.split_at_checked(value)?;
            word(&words::of_wide(name), kind, value, media);
            rest = after;
        }
    }
    Some(())
}

/// The bytes at the front of `rest`, after `skip` others, whose length stands before them.
fn piece<'a>(rest: &mut &'a [u8], skip: usize) -> Option<&'a [u8]> {
    let length = usize::from(little_short(rest, skip)?);
    let (piece, after) = rest.get(skip + 2..)?.split_at_checked(length)?;
    *rest = after;
    Some(piece)
}

/// Takes what is called `name`, whose value is of `kind`.
fn word(name: &str, kind: u16, value: &[u8], media: &mut Media) {
    let text = || (kind == 0).then(|| words::of_wide(value));
    let line = || words::line(&text()?);
    let number = || match kind {
        3 => little(value, 0),
        5 => little_short(value, 0).map(u32::from),
        _ => words::track(&text()?),
    };
    match name {
        "WM/AlbumTitle" => media.album = line(),
        "WM/Genre" => media.genre = line(),
        // The second is what `ffmpeg` writes.
        "WM/Year" | "date" => {
            media.year = match text() {
                Some(text) => words::year(&text),
                None => number().and_then(|year| u16::try_from(year).ok()),
            };
        }
        "WM/TrackNumber" => media.track = number(),
        "WM/Picture" if kind == 1 && media.cover.is_none() => media.cover = picture(value),
        _ => {}
    }
}

/// The picture in `value`: a byte for what it shows, its size, two texts, and its bytes.
fn picture(value: &[u8]) -> Option<Vec<u8>> {
    let size = usize::try_from(little(value, 1)?).ok()?;
    let mut rest = value.get(5..)?;
    for _ in 0..2 {
        let end = rest
            .as_chunks::<2>()
            .0
            .iter()
            .position(|letter| *letter == [0, 0])?;
        rest = &rest[end * 2 + 2..];
    }
    rest.get(..size).map(<[u8]>::to_vec)
}
