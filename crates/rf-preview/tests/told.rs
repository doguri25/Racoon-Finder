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
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let fields = [
        field(Tag::Orientation, Value::Short(vec![6])),
        field(
            Tag::DateTimeOriginal,
            Value::Ascii(vec![b"2024:05:06 12:07:08".to_vec()]),
        ),
    ];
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
    encoder.set_exif_metadata(camera(little)).expect("facts");
    encoder
        .encode_image(&DynamicImage::ImageRgba8(image.clone()).into_rgb8())
        .expect("a photo");
    let (mut png, mut webp) = (Vec::new(), Vec::new());
    rgba(&mut || {
        let mut encoder = PngEncoder::new(&mut png);
        encoder.set_exif_metadata(camera(little)).expect("facts");
        encoder.write_image(&image, WIDE.0, WIDE.1, ExtendedColorType::Rgba8)
    });
    rgba(&mut || {
        let mut encoder = WebPEncoder::new_lossless(&mut webp);
        encoder.set_exif_metadata(camera(little)).expect("facts");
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
    // Six tags, then what they tell the place of.
    let after = BEGINS + 2 + 6 * 12 + 4;
    let (inner, how, date) = (after, after + 30, after + 30 + 18);
    bytes.extend(directory(&[
        (256, 4, 1, 160),
        (257, 3, 1, 120),
        (274, 3, 1, 8),
        (330, 4, 1, inner),
        (0x8769, 4, 1, how),
        (0x8825, 4, 1, u32::MAX),
    ]));
    bytes.extend(directory(&[(256, 4, 1, 6000), (257, 4, 1, 4000)]));
    bytes.extend(directory(&[(0x9003, 2, 20, date)]));
    bytes.extend(b"2024:05:06 12:07:08\0");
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

#[test]
fn a_raw_photo_tells_the_largest_size_in_it() {
    let bytes = raw();
    let facts = of(&bytes, "a.nef");
    assert_eq!(facts.size, Some((4000, 6000)));
    assert_eq!(facts.taken, Some(NOON));
    // The same as a TIFF is its first picture.
    assert_eq!(of(&bytes, "a.tif").size, Some((120, 160)));
    let begins = 5 * 1024 * 1024;
    for length in begins..bytes.len() {
        let _ = of(&bytes[..length], "a.nef");
    }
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
