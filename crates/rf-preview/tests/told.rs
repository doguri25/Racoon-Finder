//! What a row of a list shows of what is in a file.

#[path = "pdf/make.rs"]
mod make;

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use exif::experimental::Writer;
use exif::{Field, In, Tag, Value};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{DynamicImage, ExtendedColorType, ImageEncoder as _, ImageFormat, RgbaImage};
use make::Make;
use rf_core::{Facts, Moment};
use rf_preview::told::{tells, told};
use rf_preview::{Limits, PictureKind, read};
use rf_vfs::CancelToken;

const WIDE: (u32, u32) = (40, 24);
const TALL: (u32, u32) = (24, 40);
const NOON: Moment = Moment {
    year: 2024,
    month: 5,
    day: 6,
    hour: 12,
    minute: 7,
    second: 8,
};

fn of(bytes: &[u8], name: &str) -> Facts {
    let length = u64::try_from(bytes.len()).expect("a size");
    let mut from = Cursor::new(bytes);
    told(&mut from, length, OsStr::new(name), &CancelToken::new())
}

fn picture(format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    let image = DynamicImage::ImageRgba8(RgbaImage::new(WIDE.0, WIDE.1));
    let image = match format {
        ImageFormat::Jpeg => DynamicImage::ImageRgb8(image.into_rgb8()),
        _ => image,
    };
    image
        .write_to(&mut Cursor::new(&mut bytes), format)
        .expect("a picture");
    bytes
}

/// What a camera writes that was turned by a quarter, at noon.
fn camera(little: bool) -> Vec<u8> {
    written(little, &[])
}

/// The same, by a camera that says what it is.
fn named_camera(little: bool) -> Vec<u8> {
    written(
        little,
        &[(Tag::Make, "Canon"), (Tag::Model, "Canon EOS R5")],
    )
}

fn written(little: bool, texts: &[(Tag, &str)]) -> Vec<u8> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let mut fields = vec![
        field(Tag::Orientation, Value::Short(vec![6])),
        field(
            Tag::DateTimeOriginal,
            Value::Ascii(vec![b"2024:05:06 12:07:08".to_vec()]),
        ),
    ];
    for (tag, text) in texts {
        fields.push(field(*tag, Value::Ascii(vec![text.as_bytes().to_vec()])));
    }
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut bytes = Cursor::new(Vec::new());
    writer.write(&mut bytes, little).expect("facts");
    bytes.into_inner()
}

/// A picture of each kind that has a place for what a camera writes, with that.
fn photos(little: bool) -> [(Vec<u8>, &'static str); 3] {
    let image = RgbaImage::new(WIDE.0, WIDE.1);
    let rgba = |encoder: &mut dyn FnMut() -> image::ImageResult<()>| encoder().expect("a photo");
    let mut jpeg = Vec::new();
    let mut encoder = JpegEncoder::new(&mut jpeg);
    encoder
        .set_exif_metadata(named_camera(little))
        .expect("facts");
    encoder
        .encode_image(&DynamicImage::ImageRgba8(image.clone()).into_rgb8())
        .expect("a photo");
    let (mut png, mut webp) = (Vec::new(), Vec::new());
    rgba(&mut || {
        let mut encoder = PngEncoder::new(&mut png);
        encoder
            .set_exif_metadata(named_camera(little))
            .expect("facts");
        encoder.write_image(&image, WIDE.0, WIDE.1, ExtendedColorType::Rgba8)
    });
    rgba(&mut || {
        let mut encoder = WebPEncoder::new_lossless(&mut webp);
        encoder
            .set_exif_metadata(named_camera(little))
            .expect("facts");
        encoder.write_image(&image, WIDE.0, WIDE.1, ExtendedColorType::Rgba8)
    });
    [(jpeg, "a.jpg"), (png, "a.png"), (webp, "a.webp")]
}

/// The directory of a TIFF with `tags` (number, kind, count and value or place).
fn directory(tags: &[(u16, u16, u32, u32)]) -> Vec<u8> {
    let mut bytes = u16::try_from(tags.len())
        .expect("few")
        .to_le_bytes()
        .to_vec();
    for (tag, kind, count, value) in tags {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend([0; 4]);
    bytes
}

/// What a camera keeps of what it saw: a small picture, a larger one, and its facts, all of it
/// after five megabytes of pixels.
fn raw() -> Vec<u8> {
    const BEGINS: u32 = 5 * 1024 * 1024;
    let mut bytes = b"II*\0".to_vec();
    bytes.extend(BEGINS.to_le_bytes());
    bytes.resize(usize::try_from(BEGINS).expect("small"), 7);
    // Eight tags, then what they tell the place of.
    let after = BEGINS + 2 + 8 * 12 + 4;
    let (inner, how, date) = (after, after + 30, after + 30 + 18);
    let (maker, model) = (date + 20, date + 26);
    bytes.extend(directory(&[
        (256, 4, 1, 160),
        (257, 3, 1, 120),
        (271, 2, 6, maker),
        (272, 2, 8, model),
        (274, 3, 1, 8),
        (330, 4, 1, inner),
        (0x8769, 4, 1, how),
        (0x8825, 4, 1, u32::MAX),
    ]));
    bytes.extend(directory(&[(256, 4, 1, 6000), (257, 4, 1, 4000)]));
    bytes.extend(directory(&[(0x9003, 2, 20, date)]));
    bytes.extend(b"2024:05:06 12:07:08\0NIKON\0NIKON Z\0");
    bytes
}

#[test]
fn a_name_tells_whether_there_is_something_to_tell() {
    for name in ["a.JPG", "b.heic", "c.flac", "d.MP4", "e.pdf", "f.cr2"] {
        assert!(tells(OsStr::new(name)), "{name}");
    }
    for name in ["a.txt", "b.svg", ".pdf", "c", "d.zip"] {
        assert!(!tells(OsStr::new(name)), "{name}");
        assert_eq!(of(b"%PDF-1.7", name), Facts::default(), "{name}");
    }
}

#[test]
fn each_picture_tells_its_size() {
    for (format, name) in [
        (ImageFormat::Png, "a.png"),
        (ImageFormat::Jpeg, "a.jpg"),
        (ImageFormat::Gif, "a.gif"),
        (ImageFormat::Bmp, "a.bmp"),
        (ImageFormat::WebP, "a.webp"),
        (ImageFormat::Ico, "a.ico"),
        (ImageFormat::Tiff, "a.tif"),
    ] {
        let bytes = picture(format);
        let expected = Facts {
            size: Some(WIDE),
            ..Facts::default()
        };
        assert_eq!(of(&bytes, name), expected, "{name}");
        // Whatever it is called.
        assert_eq!(of(&bytes, "b.heic").size, Some(WIDE), "{name}");
        // Its pixels are not needed, but for a TIFF, which says it after them.
        if format != ImageFormat::Tiff {
            let head = &bytes[..bytes.len().min(800)];
            assert_eq!(of(head, name), expected, "{name}");
        }
        for length in 0..bytes.len().min(900) {
            let _ = of(&bytes[..length], name);
        }
    }
    // Those the library does not write.
    let mut layered = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    layered.extend(WIDE.1.to_be_bytes());
    layered.extend(WIDE.0.to_be_bytes());
    assert_eq!(of(&layered, "a.psd").size, Some(WIDE));
    let packed = b"RIFF\x20\0\0\0WEBPVP8 \x14\0\0\0\0\0\0\x9d\x01\x2a\x28\x40\x18\0";
    assert_eq!(of(packed, "a.webp").size, Some(WIDE));
}

#[test]
fn a_photo_that_is_turned_tells_the_size_it_shows_in_and_when_it_was_taken() {
    for little in [true, false] {
        for (bytes, name) in photos(little) {
            let facts = of(&bytes, name);
            assert_eq!(facts.size, Some(TALL), "{name}");
            assert_eq!(facts.taken, Some(NOON), "{name}");
            assert_eq!(facts.camera.as_deref(), Some("Canon EOS R5"), "{name}");
            // As the picture itself shows.
            let kind = PictureKind::of_name(OsStr::new(name)).expect("a kind");
            let shown =
                read(&bytes, kind, Limits::PREVIEW, &CancelToken::new()).expect("a picture");
            assert_eq!((shown.width, shown.height), TALL, "{name}");
            for length in 0..bytes.len().min(900) {
                let _ = of(&bytes[..length], name);
            }
        }
    }
}

/// A text of four bytes or fewer, its end among them, stands where others say where they are.
#[test]
fn a_camera_with_a_short_name_is_told_too() {
    for (maker, model, told) in [
        ("LGE", "LG-H930", "LGE LG-H930"),
        ("SONY", "DSC", "SONY DSC"),
        ("HP", "R7", "HP R7"),
    ] {
        for little in [true, false] {
            let texts = [(Tag::Make, maker), (Tag::Model, model)];
            let facts = of(&written(little, &texts), "a.dng");
            assert_eq!(facts.camera.as_deref(), Some(told));
        }
    }
}

#[test]
fn a_raw_photo_tells_the_largest_size_in_it() {
    let bytes = raw();
    let facts = of(&bytes, "a.nef");
    assert_eq!(facts.size, Some((4000, 6000)));
    assert_eq!(facts.taken, Some(NOON));
    assert_eq!(facts.camera.as_deref(), Some("NIKON Z"));
    // The same as a TIFF is its first picture.
    assert_eq!(of(&bytes, "a.tif").size, Some((120, 160)));
    let begins = 5 * 1024 * 1024;
    for length in begins..bytes.len() {
        let _ = of(&bytes[..length], "a.nef");
    }
}

/// Nothing in `bytes` that is cut short, or whose bytes are others, brings the reading down.
fn withstands(bytes: &[u8], name: &str) {
    for length in 0..bytes.len() {
        let _ = of(&bytes[..length], name);
    }
    let mut bytes = bytes.to_vec();
    for at in 0..bytes.len() {
        for other in [0, 0x7f, 0xff] {
            let was = std::mem::replace(&mut bytes[at], other);
            let _ = of(&bytes, name);
            bytes[at] = was;
        }
    }
}

#[test]
fn a_raw_photo_of_olympus_is_a_tiff_of_another_mark() {
    let mut bytes = raw();
    for mark in [b"IIRO", b"IIRS"] {
        bytes[..4].copy_from_slice(mark);
        let facts = of(&bytes, "a.orf");
        assert_eq!(
            (facts.size, facts.taken),
            (Some((4000, 6000)), Some(NOON)),
            "{mark:?}"
        );
    }
}

#[test]
fn a_raw_photo_of_panasonic_tells_how_much_of_the_sensor_it_is() {
    const TAGS: u32 = 8;
    let after = 8 + 2 + TAGS * 12 + 4;
    let mut bytes = b"IIU\0\x08\0\0\0".to_vec();
    bytes.extend(directory(&[
        (2, 3, 1, 3724),
        (3, 3, 1, 2754),
        (4, 3, 1, 6),
        (5, 3, 1, 8),
        (6, 3, 1, 2742),
        (7, 3, 1, 3656),
        (274, 3, 1, 1),
        (0x8769, 4, 1, after),
    ]));
    bytes.extend(directory(&[(0x9003, 2, 20, after + 18)]));
    bytes.extend(b"2024:05:06 12:07:08\0");
    let facts = of(&bytes, "a.rw2");
    assert_eq!((facts.size, facts.taken), (Some((3648, 2736)), Some(NOON)));
    withstands(&bytes, "a.rw2");
}

#[test]
fn a_raw_photo_of_fujifilm_tells_what_its_small_photo_and_its_list_do() {
    let [(photo, _), ..] = photos(true);
    let mut bytes = b"FUJIFILMCCD-RAW 0201".to_vec();
    bytes.resize(100, 0);
    let list = 100 + u32::try_from(photo.len()).expect("small");
    bytes[84..88].copy_from_slice(&100_u32.to_be_bytes());
    bytes[92..96].copy_from_slice(&list.to_be_bytes());
    bytes.extend(&photo);
    // One that is not looked for, and the height and the width.
    bytes.extend(b"\0\0\0\x02\x01\x00\0\x04\x10\x00\x18\x00\x01\x11\0\x04\x0f\xa0\x17\x70");
    let facts = of(&bytes, "a.raf");
    assert_eq!((facts.size, facts.taken), (Some((4000, 6000)), Some(NOON)));
    // The viewer reads the same of it.
    let shown = rf_preview::facts(&bytes, PictureKind::System);
    assert_eq!(shown.taken, Some(NOON));
    // Without the list it is as large as the small one.
    bytes.truncate(100 + photo.len());
    assert_eq!(of(&bytes, "a.raf").size, Some(TALL));
    withstands(&bytes, "a.raf");
}

/// A box of `kind` that holds `parts`.
fn boxed(kind: [u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let bytes = parts.concat();
    let size = u32::try_from(bytes.len() + 8).expect("small");
    [&size.to_be_bytes(), &kind[..], &bytes].concat()
}

/// A TIFF whose first directory has `tags`, and `rest` after it.
fn block(tags: &[(u16, u16, u32, u32)], rest: &[u8]) -> Vec<u8> {
    [b"II*\0\x08\0\0\0", &directory(tags)[..], rest].concat()
}

#[test]
fn a_raw_photo_of_canon_keeps_its_directories_in_boxes() {
    const MARK: &[u8] = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
    let first = block(
        &[
            (256, 3, 1, 6000),
            (257, 3, 1, 4000),
            (272, 2, 9, 8 + 2 + 4 * 12 + 4),
            (274, 3, 1, 8),
        ],
        b"EOS R100\0",
    );
    let how = block(&[(0x9003, 2, 20, 26)], b"2024:05:06 12:07:08\0");
    let camera = boxed(
        *b"uuid",
        &[
            MARK,
            &boxed(*b"CNCV", &[b"CanonCR3"]),
            &boxed(*b"CMT1", &[&first]),
            &boxed(*b"CMT2", &[&how]),
        ],
    );
    let other = boxed(*b"uuid", &[&[7; 16], &boxed(*b"CMT1", &[&how])]);
    let bytes = [
        boxed(*b"ftyp", &[b"crx \0\0\0\x01crx isom"]),
        boxed(*b"moov", &[&other, &camera]),
        boxed(*b"mdat", &[&[7; 100]]),
    ]
    .concat();
    let facts = of(&bytes, "a.cr3");
    assert_eq!((facts.size, facts.taken), (Some((4000, 6000)), Some(NOON)));
    assert_eq!(facts.camera.as_deref(), Some("EOS R100"));
    withstands(&bytes, "a.cr3");
}

/// The bytes of these numbers, each in so many bits, the lowest first.
fn bits(numbers: &[(u32, u32)]) -> Vec<u8> {
    let bits: Vec<bool> = numbers
        .iter()
        .flat_map(|(count, number)| (0..*count).map(move |place| (number >> place) & 1 == 1))
        .collect();
    let byte = |bits: &[bool]| {
        let ones = bits.iter().enumerate().filter(|(_, bit)| **bit);
        ones.fold(0_u8, |byte, (place, _)| byte | (1 << place))
    };
    bits.chunks(8).map(byte).collect()
}

/// `camera(false)`, packed as a JPEG XL keeps it.
const PACKED: &[u8] = b"\x1b\x43\x00\xf8\x87\x87\x6a\xf7\x6f\x11\x4c\x97\x24\xd9\x08\xeb\
    \xc6\x6f\x2e\xb4\x4b\x51\x4a\xaa\x92\x04\xa5\x20\xa0\x43\x6b\xab\x11\xe1\xfd\x06\x81\
    \x19\x10\xfa\xbf\x33\x61\x03\x94\x2c\x47\xcd\xb3\xe6\xb5\xec\xa5\xe6\xed\x01";

#[test]
fn a_jpeg_xl_tells_its_size_however_it_is_kept() {
    let picture = |numbers: &[(u32, u32)]| [b"\xff\x0a", &bits(numbers)[..], &[0; 8]].concat();
    // By eights, whole, and by its shape; the last is all plain and the others are turned or not.
    let short = picture(&[(1, 1), (5, 2), (3, 0), (5, 4), (1, 1)]);
    let turned = picture(&[
        (1, 0),
        (2, 0),
        (9, 76),
        (3, 0),
        (2, 0),
        (9, 332),
        (1, 0),
        (1, 1),
        (3, 5),
    ]);
    let wide = picture(&[(1, 0), (2, 1), (13, 1079), (3, 5), (1, 0), (1, 0)]);
    for (bytes, size) in [(&short, WIDE), (&turned, (77, 333)), (&wide, (1920, 1080))] {
        assert_eq!(of(bytes, "a.jxl").size, Some(size));
        withstands(bytes, "a.jxl");
    }

    // In boxes, with what a camera wrote: as it is, and packed.
    let begin = [
        boxed(*b"JXL ", &[b"\r\n\x87\n"]),
        boxed(*b"ftyp", &[b"jxl \0\0\0\0jxl "]),
    ]
    .concat();
    let whole = boxed(*b"jxlc", &[&short]);
    let parts = [
        boxed(*b"jxlp", &[&[0; 4], &short]),
        boxed(*b"jxlp", &[b"\x80\0\0\x01", &turned]),
    ]
    .concat();
    let plain = boxed(*b"Exif", &[&[0; 4], &camera(false)]);
    let packed = boxed(*b"brob", &[b"Exif", PACKED]);
    for (picture, facts) in [(&whole, &plain), (&parts, &packed)] {
        for bytes in [[&begin[..], picture, facts], [&begin[..], facts, picture]] {
            let bytes = bytes.concat();
            let facts = of(&bytes, "a.jxl");
            assert_eq!((facts.size, facts.taken), (Some(WIDE), Some(NOON)));
            withstands(&bytes, "a.jxl");
        }
    }
    // One that asks for a gigabyte to be unpacked in is left alone.
    let large = [&begin[..], &whole, &boxed(*b"brob", &[b"Exif\x11", PACKED])].concat();
    let facts = of(&large, "a.jxl");
    assert_eq!((facts.size, facts.taken), (Some(WIDE), None));
}

#[test]
fn a_png_of_an_iphone_app_tells_its_size() {
    let picture = picture(ImageFormat::Png);
    let (head, rest) = picture.split_at(8);
    let bytes = [head, b"\0\0\0\x04CgBI\x50\0\x20\x02\x2b\xd5\xb3\x7f", rest].concat();
    assert_eq!(of(&bytes, "a.png").size, Some(WIDE));
}

#[test]
fn what_only_the_system_shows_tells_its_size() {
    // 128 by 64 pixels are stored, and a quarter turn.
    const TURNED: (u32, u32) = (64, 128);
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rf-platform/src/pictures");
    for name in ["turned.heic", "turned.avif"] {
        let bytes = fs::read(folder.join(name)).expect("the file is read");
        assert_eq!(of(&bytes, name).size, Some(TURNED), "{name}");
        for length in 0..bytes.len() {
            let _ = of(&bytes[..length], name);
        }
    }
}

#[test]
fn songs_and_films_tell_theirs() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
    let of = |name: &str| {
        of(
            &fs::read(folder.join(name)).expect("the file is read"),
            name,
        )
    };
    let song = of("song.mp3");
    assert_eq!(song.title.as_deref(), Some("봄날"));
    assert_eq!(song.track, Some(3));
    assert_eq!(song.artist.as_deref(), Some("가수 하나"));
    assert_eq!(song.album.as_deref(), Some("첫 앨범"));
    assert_eq!(song.size, None);
    assert!(song.length.expect("a length") > Duration::from_millis(900));
    let film = of("film.mkv");
    assert!(film.size.is_some() && film.length.is_some());
    let (width, height) = of("turned.mp4").size.expect("a size");
    assert!(height > width);
}

#[test]
fn a_pdf_tells_its_pages_and_a_locked_one_nothing() {
    let mut make = Make::new();
    for _ in 0..3 {
        make.page("", "", "");
    }
    let bytes = make.done();
    assert_eq!(of(&bytes, "a.pdf").pages, Some(3));
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdf");
    let of_file = |name: &str| of(&fs::read(folder.join(name)).expect("it is read"), name);
    assert_eq!(of_file("aes256.pdf"), Facts::default());
    assert!(of_file("owner.pdf").pages.is_some());
    assert_eq!(of(b"no pdf at all", "a.pdf"), Facts::default());
}

/// A file of which is counted how much is read.
struct Counted<'a> {
    from: Cursor<&'a [u8]>,
    read: usize,
}

impl Read for Counted<'_> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(to)?;
        self.read += read;
        Ok(read)
    }
}

impl Seek for Counted<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.from.seek(to)
    }
}

/// What `name` tells, and how many bytes of it were read for that.
fn counted(bytes: &[u8], name: &str) -> (Facts, usize) {
    let mut from = Counted {
        from: Cursor::new(bytes),
        read: 0,
    };
    let length = u64::try_from(bytes.len()).expect("a size");
    let facts = told(&mut from, length, OsStr::new(name), &CancelToken::new());
    (facts, from.read)
}

#[test]
fn no_more_is_read_than_says_it() {
    // Ten megabytes of pixels after the head, and a small picture of 60 KB before it.
    let [(jpeg, _), (png, _), _] = photos(true);
    let mut large = jpeg[..2].to_vec();
    large.extend([0xff, 0xe2, 0xea, 0x62]);
    large.resize(large.len() + 60_000, 0);
    large.extend(&jpeg[2..]);
    for (mut bytes, name) in [(large, "a.jpg"), (png, "a.png"), (raw(), "a.arw")] {
        bytes.resize(10 * 1024 * 1024, 0);
        let (facts, read) = counted(&bytes, name);
        assert!(facts.size.is_some(), "{name}");
        assert_eq!(facts.taken, Some(NOON), "{name}");
        assert!(read <= 128 * 1024, "{name}: {read}");
    }
    // One that leads from one part to the next without an end is given up.
    let mut endless = b"\xff\xd8".to_vec();
    while endless.len() < 40 * 1024 * 1024 {
        endless.extend([0xff, 0xe3, 0xff, 0xff]);
        endless.resize(endless.len() + 0xfffd, 0);
    }
    let (facts, read) = counted(&endless, "a.jpg");
    assert_eq!(facts, Facts::default());
    assert!(read <= 4 * 1024 * 1024 + 64 * 1024, "{read}");
    let filled = vec![0xff; 8 * 1024 * 1024];
    let (_, read) = counted(&[b"\xff\xd8", &filled[..]].concat(), "a.jpg");
    assert!(read <= 64 * 1024, "{read}");
}
