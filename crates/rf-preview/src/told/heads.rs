//! How large a picture is and when it was taken, from the part of the file that says it. Its pixels
//! are not looked at.

use std::io::{BufReader, Read, Seek, SeekFrom};

use rf_core::{Facts, Moment};

use crate::PictureKind;
use crate::bounded::{Bounded, big, little, little_short};
use crate::boxes::Boxes;
use crate::facts::{self, tag};
use crate::tags::{Entry, PANASONIC, Tags};

use super::{jxl, raw};

/// The most parts of a file that are looked at on the way to what is looked for.
const MOST_PARTS: usize = 4096;
/// The largest block of what a camera wrote. A JPEG has room for no larger one.
pub(super) const LARGEST_BLOCK: u64 = 256 * 1024;

/// What is known of a picture so far: a file that ends early tells what came before.
#[derive(Default)]
pub(super) struct Head {
    pub(super) size: Option<(u32, u32)>,
    /// Whether it shows turned by a quarter.
    pub(super) turned: bool,
    pub(super) taken: Option<Moment>,
    pub(super) camera: Option<String>,
}

/// What the picture says, which is called one of `kind`.
pub(super) fn read<R: Read + Seek>(from: &mut Bounded<'_, R>, kind: PictureKind) -> Facts {
    let first = from.first(64);
    let mut head = Head::default();
    // What was found before something was missing stays.
    let _ = match kind.inside(&first) {
        PictureKind::Jpeg => head.jpeg(from, 0),
        PictureKind::Png => head.png(from),
        PictureKind::WebP => head.webp(from, &first),
        PictureKind::Gif => head.gif(&first),
        PictureKind::Bmp => head.bmp(&first),
        PictureKind::Ico => head.ico(from),
        PictureKind::Psd => head.psd(&first),
        PictureKind::Tiff => head.tiff(from, false),
        PictureKind::System if Tags::of(&first).is_some() => head.tiff(from, true),
        PictureKind::System if raw::is_of_fujifilm(&first) => head.fujifilm(from),
        PictureKind::System if raw::is_of_canon(&first) => head.canon(from),
        PictureKind::System if jxl::is_one(&first) => head.jxl(from, &first),
        PictureKind::System => head.heif(from),
        PictureKind::Svg => None,
    };
    let size = head
        .size
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map(|(width, height)| {
            if head.turned {
                (height, width)
            } else {
                (width, height)
            }
        });
    Facts {
        size,
        taken: head.taken,
        camera: head.camera.map(Into::into),
        ..Facts::default()
    }
}

/// The number in the two bytes of `from` that begin at `at`, the largest first.
pub(super) fn big_short(from: &[u8], at: usize) -> Option<u32> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u16::from_be_bytes(*bytes).into())
}

fn small(from: &[u8], at: usize) -> Option<u32> {
    little_short(from, at).map(u32::from)
}

fn area((width, height): (u32, u32)) -> u64 {
    u64::from(width) * u64::from(height)
}

/// The directory at `at` of the TIFF that `tags` are of: how many entries it has, and those.
fn directory<R: Read + Seek>(
    from: &mut Bounded<'_, R>,
    tags: Tags<'_>,
    at: u32,
) -> Option<Vec<u8>> {
    const LARGEST: u64 = 64 * 1024;
    from.go_to(at.into());
    let count = from.next(2, 2)?;
    let entries = u64::from(tags.with(&count).short(0)?) * 12;
    from.go_to(at.into());
    from.next(2 + entries, LARGEST)
}

/// The width and the height that the directory at `at` says under these numbers.
pub(super) fn size(tags: Tags<'_>, at: u32, (width, height): (u16, u16)) -> Option<(u32, u32)> {
    let side = |tag| tags.entry(at, tag)?.number();
    Some((side(width)?, side(height)?))
}

/// The text that `entry` of a file leads to, up to its end or to the first NUL. One of four bytes or
/// fewer, which stands in the entry itself, is no name of a camera.
fn text<R: Read + Seek>(from: &mut Bounded<'_, R>, entry: Entry<'_>) -> Option<Vec<u8>> {
    const LONGEST: u32 = 256;
    let count = Some(entry.count).filter(|count| *count > 4)?;
    from.go_to(entry.place()?.into());
    let count = u64::from(count.min(LONGEST));
    let mut text = from.next(count, count)?;
    let end = text.iter().position(|byte| *byte == 0);
    text.truncate(end.unwrap_or(text.len()));
    Some(text)
}

impl Head {
    /// Takes what a camera wrote into `block`.
    pub(super) fn camera(&mut self, block: &[u8]) {
        let Some(tags) = Tags::of(block) else { return };
        let turn = tags
            .first()
            .and_then(|first| tags.entry(first, tag::TURN)?.number());
        self.turned = turn.is_some_and(facts::is_quarter);
        self.note(tags);
    }

    /// Takes from `tags` when a photo was taken, and by what.
    fn note(&mut self, tags: Tags<'_>) {
        self.taken = facts::when(tags);
        self.camera = tags.first().and_then(|first| facts::camera_of(tags, first));
    }

    /// The JPEG that begins at `begin`.
    pub(super) fn jpeg<R: Read + Seek>(
        &mut self,
        from: &mut Bounded<'_, R>,
        begin: u64,
    ) -> Option<()> {
        let mut at = begin + 2;
        for _ in 0..MOST_PARTS {
            from.go_to(at);
            let mark = from.next(2, 2)?;
            match (mark[0], mark[1]) {
                // Any number of these may stand before a mark.
                (0xff, 0xff) => at += 1,
                // Those that hold nothing.
                (0xff, 0x01 | 0xd0..=0xd8) => at += 2,
                // The picture itself, or the end of it.
                (0xff, 0xd9 | 0xda) => return None,
                (0xff, kind) => {
                    let length = u64::from(big_short(&from.next(2, 2)?, 0)?);
                    match kind {
                        0xe1 => {
                            let part = from.next(length.checked_sub(2)?, LARGEST_BLOCK)?;
                            if let Some(block) = part.strip_prefix(b"Exif\0\0") {
                                self.camera(block);
                            }
                        }
                        // How the picture is made; the three left out are tables.
                        0xc0..=0xcf if !matches!(kind, 0xc4 | 0xc8 | 0xcc) => {
                            let frame = from.next(5, 5)?;
                            self.size = Some((big_short(&frame, 3)?, big_short(&frame, 1)?));
                            return Some(());
                        }
                        _ => {}
                    }
                    at += 2 + length;
                }
                _ => return None,
            }
        }
        None
    }

    fn png<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>) -> Option<()> {
        let mut at = 8;
        for _ in 0..MOST_PARTS {
            from.go_to(at);
            let part = from.next(8, 8)?;
            let length = u64::from(big(&part, 0)?);
            match &part[4..] {
                // The first one, but in the pictures of an iPhone app.
                b"IHDR" => {
                    let sides = from.next(8, 8)?;
                    self.size = Some((big(&sides, 0)?, big(&sides, 4)?));
                }
                b"eXIf" => {
                    self.camera(&from.next(length, LARGEST_BLOCK)?);
                    break;
                }
                // What comes after the pixels is not looked for.
                b"IDAT" | b"IEND" => break,
                _ => {}
            }
            // Its length, its name and its checksum besides.
            at += length + 12;
        }
        Some(())
    }

    fn webp<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>, first: &[u8]) -> Option<()> {
        /// The numbers that are kept less one, in three bytes.
        fn less_one(from: &[u8], at: usize) -> Option<u32> {
            let [low, middle, high] = *from.get(at..)?.first_chunk()?;
            Some(u32::from_le_bytes([low, middle, high, 0]) + 1)
        }
        const HAS_FACTS: u8 = 8;
        match first.get(12..16)? {
            b"VP8 " => {
                // The two bits above say how it could be shown larger.
                self.size = Some((small(first, 26)? & 0x3fff, small(first, 28)? & 0x3fff));
            }
            b"VP8L" => {
                let bits = little(first, 21)?;
                self.size = Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1));
            }
            b"VP8X" => {
                self.size = Some((less_one(first, 24)?, less_one(first, 27)?));
                if first.get(20)? & HAS_FACTS == 0 {
                    return Some(());
                }
                let mut at = 12;
                for _ in 0..MOST_PARTS {
                    from.go_to(at);
                    let part = from.next(8, 8)?;
                    let length = u64::from(little(&part, 4)?);
                    if &part[..4] == b"EXIF" {
                        let block = from.next(length, LARGEST_BLOCK)?;
                        // As a JPEG carries it, which some programs do here too.
                        self.camera(block.strip_prefix(b"Exif\0\0").unwrap_or(&block));
                        break;
                    }
                    at += 8 + length.next_multiple_of(2);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn gif(&mut self, first: &[u8]) -> Option<()> {
        self.size = Some((small(first, 6)?, small(first, 8)?));
        Some(())
    }

    fn bmp(&mut self, first: &[u8]) -> Option<()> {
        const OLDEST: u32 = 12;
        self.size = Some(if little(first, 14)? == OLDEST {
            (small(first, 18)?, small(first, 20)?)
        } else {
            // Below zero when its rows go down.
            let side = |at| Some(little(first, at)?.cast_signed().unsigned_abs());
            (side(18)?, side(22)?)
        });
        Some(())
    }

    /// Of an icon, the largest of its pictures.
    fn ico<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>) -> Option<()> {
        from.go_to(4);
        let count = u64::from(little_short(&from.next(2, 2)?, 0)?);
        let entries = from.next(count.min(256) * 16, 4096)?;
        // 256 has no room in a byte: it is written as nothing.
        let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
        self.size = entries
            .as_chunks::<16>()
            .0
            .iter()
            .map(|entry| (side(entry[0]), side(entry[1])))
            .max_by_key(|(width, height)| width * height);
        Some(())
    }

    fn psd(&mut self, first: &[u8]) -> Option<()> {
        self.size = Some((big(first, 18)?, big(first, 14)?));
        Some(())
    }

    /// A TIFF, or a `raw` file of a camera that is one: that holds smaller pictures too, and the
    /// largest is the one.
    fn tiff<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>, raw: bool) -> Option<()> {
        const INNER: u16 = 330;
        const MOST_INNER: u32 = 16;
        const SIDES: (u16, u16) = (256, 257);
        const PIXELS: (u16, u16) = (0xa002, 0xa003);
        from.go_to(0);
        let begin = from.next(8, 8)?;
        let tags = Tags::of(&begin)?;
        let first = directory(from, tags, tags.first()?)?;
        let first = tags.with(&first);
        self.size = if begin.starts_with(PANASONIC) {
            raw::size_of_panasonic(first)
        } else {
            size(first, 0, SIDES)
        };
        self.turned = first
            .entry(0, tag::TURN)
            .and_then(Entry::number)
            .is_some_and(facts::is_quarter);
        let mut named = |tag| text(from, first.entry(0, tag).filter(|entry| entry.kind == 2)?);
        let (maker, model) = (named(tag::MAKER), named(tag::MODEL));
        self.camera = facts::camera(maker.as_deref(), model.as_deref());
        let mut larger = |size: Option<(u32, u32)>| {
            if raw && size.map_or(0, area) > self.size.map_or(0, area) {
                self.size = size;
            }
        };
        let how = first.entry(0, tag::HOW).and_then(Entry::number);
        if let Some(how) = how.and_then(|how| directory(from, tags, how)) {
            let how = tags.with(&how);
            larger(size(how, 0, PIXELS));
            let mut told = |tag| {
                // `2024:05:06 07:08:09` and its end.
                let entry = how.entry(0, tag).filter(|entry| entry.count >= 19)?;
                from.go_to(entry.place()?.into());
                facts::moment(&from.next(19, 19)?)
            };
            self.taken = told(tag::TAKEN).or_else(|| told(tag::DIGITIZED));
        }
        if let Some(inner) = first.entry(0, INNER).filter(|_| raw) {
            let places = if let Some(place) = inner.number() {
                vec![place]
            } else {
                from.go_to(inner.place()?.into());
                let places = from.next(u64::from(inner.count.min(MOST_INNER)) * 4, 64)?;
                let places = tags.with(&places);
                (0..16).map_while(|at| places.long(at * 4)).collect()
            };
            for place in places {
                if let Some(found) = directory(from, tags, place) {
                    larger(size(tags.with(&found), 0, SIDES));
                }
            }
        }
        Some(())
    }

    /// HEIF and AVIF: the largest picture in it, whose tiles and small pictures say their sizes too.
    fn heif<R: Read + Seek>(&mut self, from: &mut Bounded<'_, R>) -> Option<()> {
        {
            let mut boxes = Boxes::new(&mut *from);
            let meta = boxes.outermost(*b"meta")?;
            // Its version comes first.
            let kinds = boxes.find(meta.after(4)?, *b"iprp")?;
            let kinds = boxes.find(kinds, *b"ipco")?;
            boxes.each(kinds, |boxes, part| {
                let said = match &part.kind {
                    b"ispe" | b"irot" => boxes.bytes(part).unwrap_or_default(),
                    _ => return false,
                };
                if &part.kind == b"irot" {
                    self.turned = said.first().is_some_and(|turn| turn % 2 == 1);
                } else if let Some(size) = big(&said, 4).zip(big(&said, 8))
                    && self.size.is_none_or(|known| area(size) > area(known))
                {
                    self.size = Some(size);
                }
                false
            });
        }
        from.seek(SeekFrom::Start(0)).ok()?;
        // How it shows is said above: what the camera wrote of it does not count here.
        let block = facts::of_heif(&mut BufReader::new(from))?;
        self.note(Tags::of(&block)?);
        Some(())
    }
}
