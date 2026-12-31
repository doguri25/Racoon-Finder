//! Files with fewer bytes: first by packing what is in them, then by drawing their pictures smaller.

use std::io::{self, Write};

use lopdf::{Document, Object, ObjectId, Stream};

use super::lock::Lock;
use super::open;
use super::scan::{Drawn, Scan};
use super::{New, anew, tree};
use crate::work::{Work, share};
use crate::{NotMade, whole};

/// How the pictures are drawn, from step to step: how many pixels an inch of the page has at most,
/// and how well JPEG keeps them.
const STEPS: [(f64, u8); 6] = [
    (200.0, 82),
    (150.0, 75),
    (120.0, 66),
    (96.0, 56),
    (72.0, 46),
    (50.0, 36),
];
/// The one when no size is given: a page of it still prints well.
const PLAIN: usize = 1;
/// The most that a stream is unpacked to for being packed better.
const UNPACKED: usize = 256 * 1024 * 1024;
/// The sides that pages are taken to have at least and at most, in inches: a scan may say that it is
/// as large as a wall.
const PAGE: (f64, f64) = (8.0, 17.0);

/// The source of `work` with no more than `at_most` bytes, or with fewer than it has. The lock that was on
/// it is still to be put on.
pub(super) fn made(
    work: &mut Work<'_>,
    at_most: Option<u64>,
) -> Result<(New, Option<Lock>), NotMade> {
    let mut left = open::LARGEST;
    let mut opened = open::source(work, 0, &mut left)?;
    let before = open::LARGEST - left;
    // It is so small already.
    if at_most.is_some_and(|most| before <= most) {
        return Err(NotMade::NotSmaller);
    }
    let side = longest(&opened.document, &opened.pages);
    leave_out(&mut opened.document);
    let lock = opened.lock.take();
    let mut new = anew(work, opened)?;
    let document = &mut new.document;
    pack(document, work)?;
    let limit = at_most.unwrap_or(u64::MAX).min(before.saturating_sub(1));
    let packed = measured(document, lock.as_ref());
    if at_most.is_some() && packed <= limit {
        return Ok((new, lock));
    }
    (work.tell)(0.3);

    let steps = if at_most.is_some() {
        &STEPS[..]
    } else {
        &STEPS[PLAIN..=PLAIN]
    };
    let mut pictures = pictures(document, steps, side, work)?;
    for step in 0..steps.len() {
        whole::checkpoint(work)?;
        for (id, drawn) in &mut pictures {
            if let Some(drawn) = drawn[step].take() {
                put(document, *id, drawn);
            }
        }
        if measured(document, lock.as_ref()) <= limit {
            return Ok((new, lock));
        }
    }
    Err(NotMade::NotSmaller)
}

/// The long side of the largest page, in inches.
fn longest(document: &Document, pages: &[tree::Page]) -> f64 {
    let sides = pages.iter().map(|page| {
        let sheet = open::list(document, &page.dict, b"MediaBox");
        let at = |index: usize| {
            let edge = sheet.get(index).map(|edge| open::found(document, edge));
            edge.and_then(|edge| edge.as_float().ok()).unwrap_or(0.0)
        };
        let unit = open::entry(document, &page.dict, b"UserUnit").as_float();
        let (across, down) = (at(2) - at(0), at(3) - at(1));
        f64::from(across.abs().max(down.abs()) * unit.unwrap_or(1.0)) / 72.0
    });
    sides.fold(PAGE.0, f64::max).min(PAGE.1)
}

/// Takes out what no reader shows: small pictures of the pages, and what the program that made the file
/// keeps for itself.
fn leave_out(document: &mut Document) {
    for object in document.objects.values_mut() {
        let dict = match object {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &mut stream.dict,
            _ => continue,
        };
        dict.remove(b"PieceInfo");
        if dict.has_type(b"Page") {
            dict.remove(b"Thumb");
        }
    }
}

/// Packs each stream that is not, or is packed in one of the ways of old.
fn pack(document: &mut Document, work: &Work<'_>) -> Result<(), NotMade> {
    for object in document.objects.values_mut() {
        whole::checkpoint(work)?;
        let Object::Stream(stream) = object else {
            continue;
        };
        // What is in another file is none of this one.
        if stream.dict.has(b"F") {
            continue;
        }
        let _ = rf_preview::guarded(|| repack(stream));
    }
    Ok(())
}

fn repack(stream: &mut Stream) {
    let filters = stream.filters().unwrap_or_default();
    let old = |filter: &&[u8]| {
        matches!(
            *filter,
            b"LZWDecode" | b"ASCII85Decode" | b"ASCIIHexDecode" | b"RunLengthDecode"
        )
    };
    let known = filters
        .iter()
        .all(|filter| old(filter) || *filter == b"FlateDecode");
    if known && filters.iter().any(old) {
        let before = stream.content.len();
        let Ok(plain) = stream.decompressed_content_with_limit(UNPACKED) else {
            return;
        };
        let mut new = Stream::new(stream.dict.clone(), Vec::new());
        new.set_plain_content(plain);
        if new.compress().is_ok() && new.content.len() < before {
            *stream = new;
        }
    } else if !stream.dict.has(b"Filter") {
        let _ = stream.compress();
    }
}

/// A picture, by its number, and what it is at each step, where that is worth it.
type Steps = (ObjectId, Vec<Option<Drawn>>);

/// The pictures that can be drawn smaller, as they are at each of `steps`.
fn pictures(
    document: &Document,
    steps: &[(f64, u8)],
    side: f64,
    work: &mut Work<'_>,
) -> Result<Vec<Steps>, NotMade> {
    let all: Vec<(ObjectId, Scan<'_>)> = document
        .objects
        .iter()
        .filter_map(|(id, object)| Some((*id, Scan::of(document, object.as_stream().ok()?)?)))
        .collect();
    let mut pictures = Vec::new();
    let count = all.len();
    for (index, (id, scan)) in all.into_iter().enumerate() {
        whole::checkpoint(work)?;
        let drawn = rf_preview::guarded(|| scan.drawn(steps, side));
        if let Some(drawn) = drawn.flatten() {
            pictures.push((id, drawn));
        }
        (work.tell)(0.3 + 0.6 * share(index + 1, count));
    }
    Ok(pictures)
}

/// Puts `drawn` in the place of the picture `id`.
fn put(document: &mut Document, id: ObjectId, drawn: Drawn) {
    let Some(Object::Stream(picture)) = document.objects.get_mut(&id) else {
        return;
    };
    picture.set_plain_content(drawn.jpeg);
    picture.dict.set("Filter", "DCTDecode");
    picture.dict.set("Width", drawn.width);
    picture.dict.set("Height", drawn.height);
    picture.dict.set("BitsPerComponent", 8);
}

/// How long the file of `document` is, with `lock` on it.
fn measured(document: &mut Document, lock: Option<&Lock>) -> u64 {
    if let Some(lock) = lock {
        return lock.measured(document);
    }
    let mut counted = Counted(0);
    let written = open::write(document, &mut counted);
    written.map_or(u64::MAX, |()| counted.0)
}

/// Counts what is written, and keeps none of it.
pub(super) struct Counted(pub u64);

impl Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
