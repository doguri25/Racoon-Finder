//! Matroska and `WebM`: elements in elements, each with its number and its size.

use std::io::{Read, Seek};
use std::time::Duration;

use super::{LARGEST_COVER, Media, words};
use crate::bounded::Bounded;

pub(super) const MAGIC: [u8; 4] = [0x1a, 0x45, 0xdf, 0xa3];

const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114d_9b74;
const SEEK: u32 = 0x4dbb;
const SEEK_ID: u32 = 0x53ab;
const SEEK_POSITION: u32 = 0x53ac;
const INFO: u32 = 0x1549_a966;
const TIMESTAMP_SCALE: u32 = 0x2a_d7b1;
const DURATION: u32 = 0x4489;
const TITLE: u32 = 0x7ba9;
const TRACKS: u32 = 0x1654_ae6b;
const TRACK: u32 = 0xae;
const VIDEO: u32 = 0xe0;
const PIXEL_WIDTH: u32 = 0xb0;
const PIXEL_HEIGHT: u32 = 0xba;
const DISPLAY_WIDTH: u32 = 0x54b0;
const DISPLAY_HEIGHT: u32 = 0x54ba;
const DISPLAY_UNIT: u32 = 0x54b2;
const TAGS: u32 = 0x1254_c367;
const TAG: u32 = 0x7373;
const TARGETS: u32 = 0x63c0;
const TARGET_LEVEL: u32 = 0x68ca;
const SIMPLE_TAG: u32 = 0x67c8;
const TAG_NAME: u32 = 0x45a3;
const TAG_STRING: u32 = 0x4487;
const ATTACHMENTS: u32 = 0x1941_a469;
const FILE: u32 = 0x61a7;
const FILE_NAME: u32 = 0x466e;
const FILE_KIND: u32 = 0x4660;
const FILE_DATA: u32 = 0x465c;
const CLUSTER: u32 = 0x1f43_b675;

/// The most elements that are looked at.
const MOST_ELEMENTS: u32 = 50_000;
/// The longest text or number that is read.
const LARGEST: u64 = 4096;
/// What a tag is about: an album has this level, a song or a film a lower one.
const ALBUM: u64 = 50;

#[derive(Clone, Copy)]
struct Element {
    id: u32,
    begins: u64,
    ends: u64,
}

struct Reader<'f, 'a, R> {
    from: &'f mut Bounded<'a, R>,
    with_cover: bool,
    left: u32,
    media: Media,
    /// What the tags of the whole album say, which is less sure than those of the song.
    album: Media,
}

/// What it says of itself, with its title and tags, and `with_cover` with that.
pub(super) fn read<R: Read + Seek>(from: &mut Bounded<'_, R>, with_cover: bool) -> Media {
    let mut reader = Reader {
        from,
        with_cover,
        left: MOST_ELEMENTS,
        media: Media::default(),
        album: Media::default(),
    };
    reader.whole();
    let Reader {
        mut media, album, ..
    } = reader;
    // An album has a title of its own.
    media.album = media.album.or(album.title.clone());
    media.fill(Media {
        title: None,
        ..album
    });
    media
}

impl<R: Read + Seek> Reader<'_, '_, R> {
    /// A number whose length is told by the zeros it begins with, `mark` still in it or not.
    fn number(&mut self, longest: u32, mark: bool) -> Option<(u64, u32)> {
        let first = *self.from.next(1, 1)?.first()?;
        let length = first.leading_zeros() + 1;
        if length > longest {
            return None;
        }
        let kept = if mark {
            u64::from(first)
        } else {
            u64::from(first) & ((1 << (8 - length)) - 1)
        };
        let rest = self.from.next(u64::from(length) - 1, 8)?;
        let number = rest
            .iter()
            .fold(kept, |number, byte| (number << 8) | u64::from(*byte));
        Some((number, length))
    }

    /// The element at `at`, which is in one that ends at `end`. One that does not say how long it
    /// is goes on until then.
    fn element(&mut self, at: u64, end: u64) -> Option<Element> {
        self.left = self.left.checked_sub(1)?;
        self.from.go_to(at);
        let id = u32::try_from(self.number(4, true)?.0).ok()?;
        let (size, length) = self.number(8, false)?;
        let begins = self.from.at();
        let unknown = size == (1 << (7 * length)) - 1;
        let ends = if unknown {
            end
        } else {
            begins.checked_add(size)?.min(end)
        };
        (ends >= begins).then_some(Element { id, begins, ends })
    }

    /// Those in `outer` until `done` says so.
    fn each(&mut self, outer: Element, mut done: impl FnMut(&mut Self, Element) -> bool) {
        let mut at = outer.begins;
        while at < outer.ends
            && let Some(element) = self.element(at, outer.ends)
            && !done(self, element)
        {
            at = element.ends;
        }
    }

    fn bytes(&mut self, element: Element, most: u64) -> Option<Vec<u8>> {
        self.from.go_to(element.begins);
        self.from.next(element.ends - element.begins, most)
    }

    fn whole_number(&mut self, element: Element) -> Option<u64> {
        let bytes = self.bytes(element, 8)?;
        let add = |number: u64, byte: &u8| (number << 8) | u64::from(*byte);
        Some(bytes.iter().fold(0, add))
    }

    fn real_number(&mut self, element: Element) -> Option<f64> {
        let bytes = self.bytes(element, 8)?;
        match bytes.len() {
            4 => Some(f32::from_be_bytes(*bytes.first_chunk()?).into()),
            8 => Some(f64::from_be_bytes(*bytes.first_chunk()?)),
            _ => None,
        }
    }

    fn text(&mut self, element: Element) -> Option<String> {
        let bytes = self.bytes(element, LARGEST)?;
        Some(words::of_bytes(&bytes))
    }

    fn whole(&mut self) {
        let end = self.from.length();
        let file = Element {
            id: 0,
            begins: 0,
            ends: end,
        };
        let mut segment = None;
        self.each(file, |_, element| {
            if element.id == SEGMENT {
                segment = Some(element);
            }
            segment.is_some()
        });
        let Some(segment) = segment else {
            return;
        };
        // What says the most stands before the pictures and sounds, or is told there where it is.
        let mut seen = Vec::new();
        let mut places = Vec::new();
        self.each(segment, |reader, element| {
            if element.id == CLUSTER {
                return true;
            }
            seen.push(element.begins);
            if element.id == SEEK_HEAD {
                reader.places(element, &mut places);
            }
            reader.part(element);
            false
        });
        for place in places {
            if let Some(at) = segment.begins.checked_add(place)
                && let Some(element) = self.element(at, segment.ends)
                && !seen.contains(&element.begins)
            {
                seen.push(element.begins);
                self.part(element);
            }
        }
    }

    /// Where the parts are that are read here, as `head` tells.
    fn places(&mut self, head: Element, places: &mut Vec<u64>) {
        self.each(head, |reader, seek| {
            let (mut id, mut place) = (None, None);
            if seek.id == SEEK {
                reader.each(seek, |reader, it| {
                    match it.id {
                        SEEK_ID => id = reader.whole_number(it),
                        SEEK_POSITION => place = reader.whole_number(it),
                        _ => {}
                    }
                    false
                });
            }
            let wanted = [INFO, TRACKS, TAGS, ATTACHMENTS].map(u64::from);
            if id.is_some_and(|id| wanted.contains(&id)) {
                places.extend(place);
            }
            places.len() > 32
        });
    }

    fn part(&mut self, element: Element) {
        match element.id {
            INFO => self.info(element),
            TRACKS => self.tracks(element),
            TAGS => self.tags(element),
            ATTACHMENTS => self.attachments(element),
            _ => {}
        }
    }

    fn info(&mut self, info: Element) {
        let (mut scale, mut count) = (1_000_000, None);
        self.each(info, |reader, element| {
            match element.id {
                TIMESTAMP_SCALE => scale = reader.whole_number(element).unwrap_or(scale),
                DURATION => count = reader.real_number(element),
                TITLE => {
                    let title = reader.text(element);
                    reader.media.title = title.and_then(|title| words::line(&title));
                }
                _ => {}
            }
            false
        });
        #[expect(
            clippy::cast_precision_loss,
            reason = "how long it is, to a small part of a second"
        )]
        let seconds = count.map(|count| count * scale as f64 / 1e9);
        self.media.length = seconds.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    }

    /// The size of the first track that has pictures.
    fn tracks(&mut self, tracks: Element) {
        self.each(tracks, |reader, track| {
            if track.id == TRACK {
                reader.each(track, |reader, video| {
                    if video.id == VIDEO {
                        reader.media.size = reader.size(video);
                    }
                    reader.media.size.is_some()
                });
            }
            reader.media.size.is_some()
        });
    }

    fn size(&mut self, video: Element) -> Option<(u32, u32)> {
        let (mut pixels, mut shown, mut unit) = ((0, 0), (0, 0), 0);
        self.each(video, |reader, element| {
            let place = match element.id {
                PIXEL_WIDTH => &mut pixels.0,
                PIXEL_HEIGHT => &mut pixels.1,
                DISPLAY_WIDTH => &mut shown.0,
                DISPLAY_HEIGHT => &mut shown.1,
                DISPLAY_UNIT => &mut unit,
                _ => return false,
            };
            *place = reader.whole_number(element).unwrap_or(0);
            false
        });
        // In other units it is a shape and no size.
        let (width, height) = if unit == 0 && shown.0 > 0 && shown.1 > 0 {
            shown
        } else {
            pixels
        };
        let size = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
        (width > 0 && height > 0).then_some(size)
    }

    fn tags(&mut self, tags: Element) {
        self.each(tags, |reader, tag| {
            if tag.id == TAG {
                reader.tag(tag);
            }
            false
        });
    }

    fn tag(&mut self, tag: Element) {
        let mut level = ALBUM;
        let mut said = Media::default();
        let mut album = None;
        self.each(tag, |reader, element| {
            match element.id {
                TARGETS => reader.each(element, |reader, target| {
                    if target.id == TARGET_LEVEL {
                        level = reader.whole_number(target).unwrap_or(level);
                    }
                    false
                }),
                SIMPLE_TAG => {
                    if let Some((name, text)) = reader.simple(element) {
                        let line = words::line(&text);
                        match name.to_ascii_uppercase().as_str() {
                            "TITLE" => said.title = line,
                            "ARTIST" => said.artist = line,
                            "ALBUM" => album = line,
                            "GENRE" => said.genre = line,
                            "DATE_RELEASED" | "DATE_RECORDED" | "DATE" => {
                                said.year = said.year.or(words::year(&text));
                            }
                            "PART_NUMBER" | "TRACK" => said.track = words::track(&text),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            false
        });
        // Many programs write the tags of a song or a film without saying what they are about,
        // and the name of the album among them.
        if album.is_some() || level < ALBUM {
            said.album = album;
            self.media.fill(said);
        } else {
            self.album.fill(said);
        }
    }

    fn simple(&mut self, tag: Element) -> Option<(String, String)> {
        let (mut name, mut text) = (None, None);
        self.each(tag, |reader, element| {
            match element.id {
                TAG_NAME => name = reader.text(element),
                TAG_STRING => text = reader.text(element),
                _ => {}
            }
            false
        });
        name.zip(text)
    }

    /// The first picture that is attached; one called `cover` is the one that is meant.
    fn attachments(&mut self, files: Element) {
        if !self.with_cover {
            return;
        }
        let mut best: Option<(bool, Element)> = None;
        self.each(files, |reader, file| {
            let (mut name, mut kind, mut data) = (String::new(), String::new(), None);
            if file.id == FILE {
                reader.each(file, |reader, element| {
                    match element.id {
                        FILE_NAME => name = reader.text(element).unwrap_or_default(),
                        FILE_KIND => kind = reader.text(element).unwrap_or_default(),
                        FILE_DATA => data = Some(element),
                        _ => {}
                    }
                    false
                });
            }
            if let Some(data) = data
                && kind.starts_with("image/")
            {
                let meant = name.to_ascii_lowercase().starts_with("cover.");
                if best.is_none_or(|(is_it, _)| meant && !is_it) {
                    best = Some((meant, data));
                }
            }
            false
        });
        self.media.cover = best.and_then(|(_, data)| self.bytes(data, LARGEST_COVER));
    }
}
