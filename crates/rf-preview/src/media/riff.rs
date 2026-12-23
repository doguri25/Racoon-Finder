//! AVI and WAV: chunks in chunks, each with four letters and its size.

use std::io::{Read, Seek};
use std::time::Duration;

use super::bounded::{Bounded, little};
use super::{Media, words};

/// The most chunks that are looked at.
const MOST_CHUNKS: u32 = 20_000;
/// The longest text, or head of a stream, that is read.
const LARGEST: u64 = 4096;

#[derive(Clone, Copy)]
struct Chunk {
    kind: [u8; 4],
    begins: u64,
    ends: u64,
}

struct Reader<'f, 'a, R> {
    from: &'f mut Bounded<'a, R>,
    left: u32,
    media: Media,
    /// How many bytes a second of the sound takes, in a WAV file.
    rate: Option<u32>,
    /// How long a picture stays, in millionths of a second, and how many there are.
    pictures: (u32, u32),
}

/// How long it is, how large its pictures are, and what its list of words says.
pub(super) fn read<R: Read + Seek>(from: &mut Bounded<'_, R>) -> Media {
    let whole = Chunk {
        kind: *b"RIFF",
        // After the size and the four letters of what it is.
        begins: 12,
        ends: from.length(),
    };
    let mut reader = Reader {
        from,
        left: MOST_CHUNKS,
        media: Media::default(),
        rate: None,
        pictures: (0, 0),
    };
    reader.within(whole, 0);
    let (stays, count) = reader.pictures;
    let long = Duration::from_micros(u64::from(stays) * u64::from(count));
    let mut media = reader.media;
    media.length = media.length.or((!long.is_zero()).then_some(long));
    media
}

impl<R: Read + Seek> Reader<'_, '_, R> {
    fn chunk(&mut self, at: u64, end: u64) -> Option<Chunk> {
        self.left = self.left.checked_sub(1)?;
        self.from.go_to(at);
        let head = self.from.next(8, 8)?;
        let begins = at + 8;
        // The size of one that is longer than the number can say is all of them.
        let ends = match little(&head, 4)? {
            u32::MAX => end,
            size => begins.checked_add(u64::from(size))?.min(end),
        };
        // Its head may be all there is room for, or not even that.
        (ends >= begins).then_some(Chunk {
            kind: *head.first_chunk()?,
            begins,
            ends,
        })
    }

    fn bytes(&mut self, chunk: Chunk) -> Option<Vec<u8>> {
        self.from.go_to(chunk.begins);
        self.from
            .next((chunk.ends - chunk.begins).min(LARGEST), LARGEST)
    }

    fn within(&mut self, outer: Chunk, depth: u8) {
        let mut at = outer.begins;
        while at < outer.ends
            && let Some(chunk) = self.chunk(at, outer.ends)
        {
            if self.one(chunk, depth).is_none() {
                return;
            }
            // They begin at even places.
            at = chunk.ends + chunk.ends % 2;
        }
    }

    /// Looks at `chunk`; `None` when what comes after it is no more to be looked at.
    fn one(&mut self, chunk: Chunk, depth: u8) -> Option<()> {
        match &chunk.kind {
            b"LIST" => {
                let list = *self.bytes(chunk)?.first_chunk::<4>()?;
                let inner = Chunk {
                    kind: list,
                    begins: chunk.begins + 4,
                    ends: chunk.ends,
                };
                match &list {
                    b"hdrl" | b"strl" | b"odml" if depth < 4 => self.within(inner, depth + 1),
                    b"INFO" => self.words(inner),
                    _ => {}
                }
            }
            b"avih" => {
                let head = self.bytes(chunk)?;
                self.pictures = (little(&head, 0)?, little(&head, 16)?);
                self.media.size = Some((little(&head, 32)?, little(&head, 36)?));
            }
            // The count of a film that is longer than one list of its pictures.
            b"dmlh" => {
                let count = little(&self.bytes(chunk)?, 0)?;
                self.pictures.1 = self.pictures.1.max(count);
            }
            b"fmt " => {
                self.rate = little(&self.bytes(chunk)?, 8);
                self.media.bitrate = self.rate.map(|rate| rate / 125);
            }
            b"data" => {
                if let Some(rate) = self.rate.filter(|rate| *rate > 0) {
                    let thousandths = (chunk.ends - chunk.begins).checked_mul(1000)?;
                    let length = Duration::from_millis(thousandths / u64::from(rate));
                    self.media.length = Some(length);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn words(&mut self, list: Chunk) {
        let mut at = list.begins;
        while at < list.ends
            && let Some(chunk) = self.chunk(at, list.ends)
        {
            let text = words::of_bytes(&self.bytes(chunk).unwrap_or_default());
            let line = words::line(&text);
            let media = &mut self.media;
            match &chunk.kind {
                b"INAM" => media.title = line,
                b"IART" => media.artist = line,
                b"IPRD" => media.album = line,
                b"IGNR" => media.genre = line,
                b"ICRD" => media.year = words::year(&text),
                b"IPRT" | b"ITRK" => media.track = words::track(&text),
                _ => {}
            }
            at = chunk.ends + chunk.ends % 2;
        }
    }
}
