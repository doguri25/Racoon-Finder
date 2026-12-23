//! What pictures show, and what keeps a bad one from doing harm.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::time::{Duration, Instant};

use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};
use image::codecs::gif::GifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::{Delay, DynamicImage, ImageEncoder as _, ImageFormat, Rgba, RgbaImage};
use rf_preview::{
    Facts, Limits, PictureKind, Pixels, Refused, Taken, facts, levels, motion, read, read_small,
};
use rf_vfs::CancelToken;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn shown(bytes: &[u8], kind: PictureKind) -> Result<rf_preview::Picture, Refused> {
    read(bytes, kind, Limits::PREVIEW, &CancelToken::new())
}

fn encoded(image: &RgbaImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    let image = DynamicImage::ImageRgba8(image.clone());
    let image = match format {
        ImageFormat::Jpeg => DynamicImage::ImageRgb8(image.into_rgb8()),
        _ => image,
    };
    image
        .write_to(&mut Cursor::new(&mut bytes), format)
        .expect("a picture");
    bytes
}

/// Red on the left half, blue on the right.
fn two_halves(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, _| {
        Rgba(if x < width / 2 { RED } else { BLUE })
    })
}

fn pixel(pixels: &Pixels, x: u32, y: u32) -> [u8; 4] {
    let at = (y as usize * pixels.width as usize + x as usize) * 4;
    pixels.rgba[at..at + 4].try_into().expect("a pixel")
}

fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 12)
}

/// A photo with `fields` in it, red on the left and blue on the right.
fn photo(width: u32, height: u32, fields: &[Field]) -> Vec<u8> {
    let mut writer = Writer::new();
    for field in fields {
        writer.push_field(field);
    }
    let mut exif = Cursor::new(Vec::new());
    writer.write(&mut exif, false).expect("camera facts");
    photo_with(width, height, exif.into_inner())
}

fn photo_with(width: u32, height: u32, exif: Vec<u8>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 95);
    encoder.set_exif_metadata(exif).expect("a place for facts");
    encoder
        .encode_image(&DynamicImage::ImageRgba8(two_halves(width, height)).into_rgb8())
        .expect("a photo");
    bytes
}

fn field(tag: Tag, value: Value) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    }
}

fn words(tag: Tag, text: &str) -> Field {
    field(tag, Value::Ascii(vec![text.as_bytes().to_vec()]))
}

fn ratios(tag: Tag, values: &[(u32, u32)]) -> Field {
    let values = values.iter().map(|(num, denom)| Rational {
        num: *num,
        denom: *denom,
    });
    field(tag, Value::Rational(values.collect()))
}

/// How a layered picture is made up.
#[derive(Clone, Copy)]
struct Layered {
    large: bool,
    channels: u16,
    width: u32,
    height: u32,
    depth: u16,
    mode: u16,
    packed: bool,
}

const LAYERED: Layered = Layered {
    large: false,
    channels: 3,
    width: 6,
    height: 2,
    depth: 8,
    mode: 3,
    packed: false,
};

/// The file of `how`, whose merged picture has `value(channel, x)` in every row.
fn layered(how: Layered, value: impl Fn(u16, u32) -> u8) -> Vec<u8> {
    let mut bytes = b"8BPS".to_vec();
    bytes.extend_from_slice(&[0, if how.large { 2 } else { 1 }]);
    bytes.extend_from_slice(&[0; 6]);
    bytes.extend_from_slice(&how.channels.to_be_bytes());
    bytes.extend_from_slice(&how.height.to_be_bytes());
    bytes.extend_from_slice(&how.width.to_be_bytes());
    bytes.extend_from_slice(&how.depth.to_be_bytes());
    bytes.extend_from_slice(&how.mode.to_be_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 3, 9, 9, 9]);
    if how.large {
        bytes.extend_from_slice(&[0, 0, 0, 0]);
    }
    bytes.extend_from_slice(&[0, 0, 0, 2, 7, 7]);
    bytes.extend_from_slice(&[0, u8::from(how.packed)]);
    let row = |channel: u16| {
        let mut row = Vec::new();
        for x in 0..how.width {
            row.push(value(channel, x));
            if how.depth == 16 {
                row.push(0x55);
            }
        }
        row
    };
    if how.packed {
        let packed = |channel: u16| {
            let row = row(channel);
            // The first three as a run when they are one, the rest as they are.
            assert_eq!(row[..3], [row[0]; 3]);
            let mut packed = vec![254, row[0], 128];
            packed.push(u8::try_from(row.len() - 4).expect("a short row"));
            packed.extend_from_slice(&row[3..]);
            packed
        };
        for channel in 0..how.channels {
            for _ in 0..how.height {
                let length = u16::try_from(packed(channel).len()).expect("a short row");
                if how.large {
                    bytes.extend_from_slice(&[0, 0]);
                }
                bytes.extend_from_slice(&length.to_be_bytes());
            }
        }
        for channel in 0..how.channels {
            for _ in 0..how.height {
                bytes.extend_from_slice(&packed(channel));
            }
        }
    } else {
        for channel in 0..how.channels {
            for _ in 0..how.height {
                bytes.extend_from_slice(&row(channel));
            }
        }
    }
    bytes
}

#[test]
fn each_kind_reads_to_its_pixels() {
    let picture = two_halves(40, 20);
    for (format, kind) in [
        (ImageFormat::Png, PictureKind::Png),
        (ImageFormat::Jpeg, PictureKind::Jpeg),
        (ImageFormat::Gif, PictureKind::Gif),
        (ImageFormat::WebP, PictureKind::WebP),
        (ImageFormat::Bmp, PictureKind::Bmp),
        (ImageFormat::Ico, PictureKind::Ico),
        (ImageFormat::Tiff, PictureKind::Tiff),
    ] {
        let read = shown(&encoded(&picture, format), kind).expect("a picture");
        assert_eq!((read.width, read.height), (40, 20), "{kind:?}");
        assert_eq!((read.pixels.width, read.pixels.height), (40, 20));
        assert!(close(pixel(&read.pixels, 3, 10), RED), "{kind:?}");
        assert!(close(pixel(&read.pixels, 36, 10), BLUE), "{kind:?}");
    }
}

#[test]
fn a_name_says_the_kind_of_a_picture() {
    let of = |name: &str| PictureKind::of_name(OsStr::new(name));
    assert_eq!(of("a.PNG"), Some(PictureKind::Png));
    assert_eq!(of("a.b.jpeg"), Some(PictureKind::Jpeg));
    assert_eq!(of("로고.svgz"), Some(PictureKind::Svg));
    assert_eq!(of("a.psd"), Some(PictureKind::Psd));
    assert_eq!(of("IMG_1.HEIC"), Some(PictureKind::System));
    assert_eq!(of("a.cr3"), Some(PictureKind::System));
    for none in [".png", "png", "a.txt", "a.", "a.pngx"] {
        assert_eq!(of(none), None, "{none}");
    }
    // The extensions are each there once, as a file's name has them.
    let mut known = PictureKind::EXTENSIONS.to_vec();
    known.sort_unstable();
    known.dedup();
    assert_eq!(known.len(), PictureKind::EXTENSIONS.len());
    for extension in known {
        assert_eq!(extension, extension.to_lowercase());
        assert!(of(&format!("a.{extension}")).is_some(), "{extension}");
    }
}

#[test]
fn a_name_that_lies_about_its_kind_still_reads() {
    let png = encoded(&two_halves(8, 8), ImageFormat::Png);
    for kind in [
        PictureKind::Jpeg,
        PictureKind::System,
        PictureKind::Svg,
        PictureKind::Psd,
    ] {
        assert!(shown(&png, kind).is_ok(), "{kind:?}");
    }
    let psd = layered(LAYERED, |_, _| 9);
    assert!(shown(&psd, PictureKind::Jpeg).is_ok());
}

#[test]
fn a_photo_the_system_must_read_goes_to_it_whatever_it_is_called() {
    let codecs = cfg!(any(windows, target_os = "macos"));
    // Raw files begin as a TIFF does, and are not taken for the small preview in them.
    let raw = encoded(&two_halves(8, 8), ImageFormat::Tiff);
    let read = shown(&raw, PictureKind::System);
    if codecs {
        assert!(read.is_ok(), "{read:?}");
    } else {
        assert_eq!(read, Err(Refused::NoCodec));
    }

    // Stored 128 × 64, and turned by a quarter to show.
    let heic = include_bytes!("../../rf-platform/src/pictures/turned.heic");
    for kind in [PictureKind::System, PictureKind::Jpeg] {
        match read_small(heic, kind, Limits::PREVIEW, 32, &CancelToken::new()) {
            Ok(photo) => {
                assert_eq!((photo.width, photo.height), (64, 128));
                assert_eq!((photo.pixels.width, photo.pixels.height), (16, 32));
                // The upper left is blue.
                assert!(matches!(photo.pixels.rgba[..], [r, g, b, 255, ..] if b > r && b > g));
            }
            Err(Refused::NoCodec) if !cfg!(target_os = "macos") => {}
            Err(refused) => panic!("{refused:?}"),
        }
    }
}

#[test]
fn a_picture_is_turned_as_its_file_says() {
    // Where the red half (the left one, as the camera stored it) shows for each value.
    let red_at = [
        (1, (40, 20), (3, 10)),
        (2, (40, 20), (36, 10)),
        (3, (40, 20), (36, 10)),
        (4, (40, 20), (3, 10)),
        (5, (20, 40), (10, 3)),
        (6, (20, 40), (10, 3)),
        (7, (20, 40), (10, 36)),
        (8, (20, 40), (10, 36)),
    ];
    for (turn, size, at) in red_at {
        let bytes = photo(40, 20, &[field(Tag::Orientation, Value::Short(vec![turn]))]);
        let read = shown(&bytes, PictureKind::Jpeg).expect("a photo");
        assert_eq!((read.width, read.height), size, "turn {turn}");
        assert!(close(pixel(&read.pixels, at.0, at.1), RED), "turn {turn}");
    }
    // A turn there is none of.
    let bytes = photo(40, 20, &[field(Tag::Orientation, Value::Short(vec![9]))]);
    let read = shown(&bytes, PictureKind::Jpeg).expect("a photo");
    assert_eq!((read.width, read.height), (40, 20));
}

#[test]
fn a_small_file_that_declares_a_huge_picture_is_refused() {
    let started = Instant::now();
    let mut png = encoded(&two_halves(8, 8), ImageFormat::Png);
    png[16..20].copy_from_slice(&30_000_u32.to_be_bytes());
    png[20..24].copy_from_slice(&30_000_u32.to_be_bytes());
    let sum = crc(&png[12..29]);
    png[29..33].copy_from_slice(&sum.to_be_bytes());
    assert_eq!(shown(&png, PictureKind::Png), Err(Refused::TooLarge));

    let mut bmp = encoded(&two_halves(8, 8), ImageFormat::Bmp);
    bmp[18..22].copy_from_slice(&30_000_i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&30_000_i32.to_le_bytes());
    assert_eq!(shown(&bmp, PictureKind::Bmp), Err(Refused::TooLarge));

    let huge = Layered {
        width: 30_000,
        height: 30_000,
        ..LAYERED
    };
    let mut psd = layered(LAYERED, |_, _| 0);
    psd[14..18].copy_from_slice(&huge.height.to_be_bytes());
    psd[18..22].copy_from_slice(&huge.width.to_be_bytes());
    assert_eq!(shown(&psd, PictureKind::Psd), Err(Refused::TooLarge));
    // Within the bounds, but not there: refused before its pixels are made.
    psd[14..18].copy_from_slice(&8_000_u32.to_be_bytes());
    psd[18..22].copy_from_slice(&8_000_u32.to_be_bytes());
    assert_eq!(shown(&psd, PictureKind::Psd), Err(Refused::Broken));

    // A drawing has no pixels of its own: a huge one is drawn at a size that fits.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="900000" height="900000"/>"#;
    let read = shown(svg, PictureKind::Svg).expect("a drawing");
    assert_eq!((read.width, read.height), (900_000, 900_000));
    assert_eq!((read.pixels.width, read.pixels.height), (4096, 4096));
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// The checksum of a PNG's part.
fn crc(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

/// The header of a 32-bit BMP that declares `width` × `height` pixels and holds none of them.
fn declared_bmp(width: i32, height: i32) -> Vec<u8> {
    let mut bytes = b"BM".to_vec();
    bytes.extend_from_slice(&54_u32.to_le_bytes()); // the size of the file: the header alone
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54_u32.to_le_bytes()); // where the pixels start
    bytes.extend_from_slice(&40_u32.to_le_bytes()); // BITMAPINFOHEADER
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes()); // planes
    bytes.extend_from_slice(&32_u16.to_le_bytes()); // bits for a pixel
    bytes.extend_from_slice(&[0; 24]); // no compression, sizes and colours left to the reader
    bytes
}

#[test]
fn a_picture_that_declares_too_much_is_refused_before_it_is_decoded() {
    // 20,000 × 20,000 is within a side but 400 megapixels in all; 40,000 is past a side (a
    // negative height is a BMP drawn from the top).
    for (width, height) in [(20_000, 20_000), (40_000, 10), (10, -40_000)] {
        let read = shown(&declared_bmp(width, height), PictureKind::Bmp);
        assert_eq!(read, Err(Refused::TooLarge), "{width} × {height}");
    }
    // Past 65,535 a side the decoder refuses it itself.
    assert!(shown(&declared_bmp(100_000, 10), PictureKind::Bmp).is_err());
    // A small one with nothing in it is only broken.
    let empty = shown(&declared_bmp(10, 10), PictureKind::Bmp);
    assert_eq!(empty, Err(Refused::Broken));
}

#[test]
fn the_bytes_of_the_pixels_are_bounded_on_their_own() {
    // 40 × 24 pixels take 3,840 bytes: within every bound but a byte bound under that.
    let png = encoded(&two_halves(40, 24), ImageFormat::Png);
    let of = |bytes: u64| {
        let limits = Limits {
            bytes,
            ..Limits::PREVIEW
        };
        read(&png, PictureKind::Png, limits, &CancelToken::new())
    };
    assert_eq!(of(3_839), Err(Refused::TooLarge));
    assert!(of(3_840).is_ok());
}

#[test]
fn a_broken_picture_is_refused_without_a_panic() {
    let noise = RgbaImage::from_fn(64, 64, |x, y| {
        let byte = |value: u32| value.to_le_bytes()[0];
        Rgba([byte(x * 37 + y * 11), byte(x * y), byte(x ^ y), 255])
    });
    let whole = encoded(&noise, ImageFormat::Png);
    let broken = |bytes: &[u8]| assert_eq!(shown(bytes, PictureKind::Png), Err(Refused::Broken));
    // Cut off in its pixels.
    broken(&whole[..whole.len() / 2]);
    // How a PNG begins, then garbage.
    let mut garbage = whole[..8].to_vec();
    garbage.extend(std::iter::repeat_n(0xA5, 200));
    broken(&garbage);
    // Pixels that were changed after the header.
    let mut changed = whole.clone();
    let middle = changed.len() / 2;
    for byte in &mut changed[middle..middle + 64] {
        *byte ^= 0x5A;
    }
    broken(&changed);
    broken(&[]);
}

#[test]
fn a_small_view_gets_no_more_pixels_than_it_shows() {
    let small = |bytes: &[u8], kind| {
        read_small(bytes, kind, Limits::PREVIEW, 300, &CancelToken::new()).expect("a picture")
    };
    // Turned a quarter: the red (left) half is on top.
    let turned = [field(Tag::Orientation, Value::Short(vec![6]))];
    let read = small(&photo(1200, 400, &turned), PictureKind::Jpeg);
    assert_eq!((read.width, read.height), (400, 1200));
    assert_eq!((read.pixels.width, read.pixels.height), (100, 300));
    assert!(close(pixel(&read.pixels, 50, 20), RED));
    assert!(close(pixel(&read.pixels, 50, 280), BLUE));
    // One that fits is left as it is.
    let read = small(&photo(120, 40, &turned), PictureKind::Jpeg);
    assert_eq!((read.pixels.width, read.pixels.height), (40, 120));
    let read = small(&drawing(""), PictureKind::Svg);
    assert_eq!((read.width, read.height), (100, 50));
    assert_eq!((read.pixels.width, read.pixels.height), (300, 150));
    let wide = Layered {
        width: 900,
        ..LAYERED
    };
    let read = small(&layered(wide, |_, _| 7), PictureKind::Psd);
    assert_eq!((read.width, read.height), (900, 2));
    assert_eq!((read.pixels.width, read.pixels.height), (300, 1));
}

#[test]
fn a_file_past_the_limit_is_refused_by_its_size() {
    let png = encoded(&two_halves(8, 8), ImageFormat::Png);
    let small = Limits {
        file: 10,
        ..Limits::PREVIEW
    };
    let cancel = CancelToken::new();
    assert_eq!(
        read(&png, PictureKind::Png, small, &cancel),
        Err(Refused::TooLarge)
    );
    let loaded = rf_preview::load(&mut &png[..], small, &cancel).expect("no error of the disk");
    assert_eq!(loaded, Err(Refused::TooLarge));
    let loaded = rf_preview::load(&mut &png[..], Limits::PREVIEW, &cancel);
    assert_eq!(loaded.expect("no error of the disk"), Ok(png));
}

#[test]
fn a_stopped_picture_is_not_read() {
    let png = encoded(&two_halves(8, 8), ImageFormat::Png);
    let cancel = CancelToken::new();
    cancel.cancel();
    let stopped = Err(Refused::Stopped);
    assert_eq!(
        read(&png, PictureKind::Png, Limits::PREVIEW, &cancel),
        stopped
    );
    let loaded = rf_preview::load(&mut &png[..], Limits::PREVIEW, &cancel);
    assert_eq!(loaded.expect("no error of the disk"), Err(Refused::Stopped));
    let whole = Pixels {
        width: 8,
        height: 8,
        rgba: vec![0; 256],
    };
    assert_eq!(levels(whole, 8192, &cancel), Err(Refused::Stopped));
}

#[test]
fn each_level_is_half_of_the_one_above() {
    let picture = two_halves(2001, 1000);
    let whole = Pixels {
        width: 2001,
        height: 1000,
        rgba: picture.into_raw(),
    };
    let sizes = |largest: u32| -> Vec<(u32, u32)> {
        levels(whole.clone(), largest, &CancelToken::new())
            .expect("levels")
            .iter()
            .map(|level| (level.width, level.height))
            .collect()
    };
    assert_eq!(
        sizes(8192),
        [(2001, 1000), (1001, 500), (501, 250)],
        "down to 512"
    );
    assert_eq!(sizes(1500), [(1001, 500), (501, 250)]);
    // There is always one.
    assert_eq!(sizes(0), [(501, 250)]);

    let all = levels(whole, 8192, &CancelToken::new()).expect("levels");
    for level in &all {
        assert_eq!(level.rgba.len(), (level.width * level.height * 4) as usize);
        assert_eq!(pixel(level, 0, 0), RED);
        assert_eq!(pixel(level, level.width - 1, level.height - 1), BLUE);
    }
}

#[test]
fn a_level_is_the_mean_of_what_it_stands_for() {
    // A pattern of one pixel in two: it must become grey, not stripes.
    let checks = RgbaImage::from_fn(1024, 1024, |x, y| {
        let light = if (x + y) % 2 == 0 { 255 } else { 0 };
        Rgba([light, light, light, 255])
    });
    let whole = Pixels {
        width: 1024,
        height: 1024,
        rgba: checks.into_raw(),
    };
    let all = levels(whole, 8192, &CancelToken::new()).expect("levels");
    assert_eq!(all[1].width, 512);
    let grey = [128, 128, 128, 255];
    assert!(all[1].rgba.as_chunks::<4>().0.iter().all(|p| *p == grey));
}

#[test]
fn levels_keep_the_colour_of_a_see_through_edge() {
    // Red beside nothing: the nothing is stored as black, which must not show.
    let edge = RgbaImage::from_fn(1024, 2, |x, _| Rgba(if x % 2 == 0 { RED } else { [0; 4] }));
    let whole = Pixels {
        width: 1024,
        height: 2,
        rgba: edge.into_raw(),
    };
    let all = levels(whole, 8192, &CancelToken::new()).expect("levels");
    assert_eq!(pixel(&all[1], 5, 0), [255, 0, 0, 128]);
}

#[test]
fn the_facts_of_a_photo() {
    let bytes = photo(
        8,
        8,
        &[
            words(Tag::Make, "Canon"),
            words(Tag::Model, "Canon EOS R5  "),
            words(Tag::LensModel, "RF24-70mm F2.8 L IS USM"),
            words(Tag::DateTimeOriginal, "2025:10:03 14:22:07"),
            ratios(Tag::ExposureTime, &[(1, 250)]),
            ratios(Tag::FNumber, &[(28, 10)]),
            ratios(Tag::FocalLength, &[(35, 1)]),
            field(Tag::PhotographicSensitivity, Value::Short(vec![400])),
            words(Tag::GPSLatitudeRef, "N"),
            ratios(Tag::GPSLatitude, &[(37, 1), (30, 1), (36, 1)]),
            words(Tag::GPSLongitudeRef, "W"),
            ratios(Tag::GPSLongitude, &[(122, 1), (15, 1), (0, 1)]),
        ],
    );
    let read = facts(&bytes, PictureKind::Jpeg);
    assert_eq!(read.camera.as_deref(), Some("Canon EOS R5"));
    assert_eq!(read.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
    assert_eq!(
        read.taken,
        Some(Taken {
            year: 2025,
            month: 10,
            day: 3,
            hour: 14,
            minute: 22,
            second: 7
        })
    );
    assert_eq!(read.exposure, Some((1, 250)));
    assert_eq!(read.iso, Some(400));
    let near = |value: Option<f64>, wanted: f64| (value.expect("a number") - wanted).abs() < 1e-6;
    assert!(near(read.aperture, 2.8));
    assert!(near(read.focal, 35.0));
    let (north, east) = read.place.expect("a place");
    assert!(near(Some(north), 37.51));
    assert!(near(Some(east), -122.25));

    let other = photo(
        8,
        8,
        &[words(Tag::Make, "SONY"), words(Tag::Model, "ILCE-7M4")],
    );
    let read = facts(&other, PictureKind::Jpeg);
    assert_eq!(read.camera.as_deref(), Some("SONY ILCE-7M4"));
}

#[test]
fn broken_facts_leave_what_could_be_read() {
    let bytes = photo(
        8,
        8,
        &[
            words(Tag::Model, "Pixel\n9\u{7}"),
            words(Tag::DateTimeOriginal, "2025:19:03 14:22:07"),
            ratios(Tag::ExposureTime, &[(1, 0)]),
            ratios(Tag::FNumber, &[(0, 10)]),
            words(Tag::FocalLength, "long"),
            field(Tag::PhotographicSensitivity, Value::Short(vec![0])),
            words(Tag::GPSLatitudeRef, "N"),
            ratios(Tag::GPSLatitude, &[(400, 1), (30, 1), (36, 1)]),
            words(Tag::GPSLongitudeRef, "E"),
            ratios(Tag::GPSLongitude, &[(122, 0)]),
        ],
    );
    let read = facts(&bytes, PictureKind::Jpeg);
    let left = Facts {
        camera: Some("Pixel 9".to_owned()),
        ..Facts::default()
    };
    assert_eq!(read, left);
    assert!(shown(&bytes, PictureKind::Jpeg).is_ok());

    // Facts that are no facts at all.
    for exif in [vec![], vec![0xff; 40], b"II*\0\xff\xff\xff\xff".to_vec()] {
        let bytes = photo_with(8, 8, exif);
        assert_eq!(facts(&bytes, PictureKind::Jpeg), Facts::default());
        assert!(shown(&bytes, PictureKind::Jpeg).is_ok());
    }
    assert_eq!(facts(b"", PictureKind::Jpeg), Facts::default());
}

fn moving(frames: u32, side: u32, delay: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = GifEncoder::new(&mut bytes);
    for at in 0..frames {
        let colour = if at % 2 == 0 { RED } else { BLUE };
        let frame = image::Frame::from_parts(
            RgbaImage::from_pixel(side, side, Rgba(colour)),
            0,
            0,
            Delay::from_numer_denom_ms(delay, 1),
        );
        encoder.encode_frame(frame).expect("a frame");
    }
    drop(encoder);
    bytes
}

#[test]
fn an_animation_gives_its_frames() {
    let bytes = moving(3, 10, 200);
    let cancel = CancelToken::new();
    let budget = 1024 * 1024;
    let of = |bytes: &[u8]| motion(bytes, PictureKind::Gif, Limits::VIEWER, budget, &cancel);
    let frames = of(&bytes).expect("frames");
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].shows, Duration::from_millis(200));
    assert!(close(pixel(&frames[0].pixels, 5, 5), RED));
    assert!(close(pixel(&frames[1].pixels, 5, 5), BLUE));

    // Too quick to be meant: as browsers show it.
    let frames = of(&moving(2, 10, 0)).expect("frames");
    assert_eq!(frames[0].shows, Duration::from_millis(100));
    // One frame does not move, and neither do a photo and rubbish.
    assert_eq!(of(&moving(1, 10, 100)), None);
    assert_eq!(of(&encoded(&two_halves(8, 8), ImageFormat::Png)), None);
    assert_eq!(of(&encoded(&two_halves(8, 8), ImageFormat::WebP)), None);
    assert_eq!(of(b"GIF89a"), None);
}

#[test]
fn an_animation_past_its_budget_shows_its_first_frame() {
    let bytes = moving(40, 100, 50);
    let cancel = CancelToken::new();
    let one = 100 * 100 * 4;
    assert_eq!(
        motion(&bytes, PictureKind::Gif, Limits::VIEWER, 39 * one, &cancel),
        None
    );
    assert!(motion(&bytes, PictureKind::Gif, Limits::VIEWER, 40 * one, &cancel).is_some());
    let first = shown(&bytes, PictureKind::Gif).expect("a picture");
    assert!(close(pixel(&first.pixels, 5, 5), RED));
    cancel.cancel();
    assert_eq!(
        motion(&bytes, PictureKind::Gif, Limits::VIEWER, 40 * one, &cancel),
        None
    );
}

fn drawing(inside: &str) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
            width="100" height="50">{inside}</svg>"#
    )
    .into_bytes()
}

#[test]
fn a_drawing_is_drawn_large_enough_to_look_at() {
    let bytes = drawing(r##"<rect width="50" height="50" fill="#ff0000"/>"##);
    let read = shown(&bytes, PictureKind::Svg).expect("a drawing");
    assert_eq!((read.width, read.height), (100, 50));
    assert_eq!((read.pixels.width, read.pixels.height), (1024, 512));
    assert_eq!(pixel(&read.pixels, 100, 100), RED);
    assert_eq!(pixel(&read.pixels, 900, 100), [0; 4]);

    // Packed.
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&bytes).expect("packed");
    let packed = packed.finish().expect("packed");
    assert_eq!(shown(&packed, PictureKind::Svg), Ok(read));
    assert_eq!(shown(b"<svg", PictureKind::Svg), Err(Refused::Broken));
    assert_eq!(shown(b"", PictureKind::Svg), Err(Refused::Broken));
}

#[test]
fn a_packed_drawing_is_unpacked_to_a_bound() {
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&drawing("")).expect("packed");
    for _ in 0..40 {
        packed.write_all(&vec![b' '; 1024 * 1024]).expect("packed");
    }
    let packed = packed.finish().expect("packed");
    assert!(packed.len() < 1024 * 1024);
    assert_eq!(shown(&packed, PictureKind::Svg), Err(Refused::TooLarge));
}

#[test]
fn a_drawing_reads_nothing_outside_itself() {
    let dir = tempfile::tempdir().expect("a folder");
    let file = dir.path().join("secret.png");
    std::fs::write(&file, encoded(&two_halves(8, 8), ImageFormat::Png)).expect("a file");
    let name = file.to_str().expect("a name").to_owned();
    for href in [
        name.clone(),
        format!("file://{name}"),
        "http://127.0.0.1:9/a.png".into(),
    ] {
        let bytes = drawing(&format!(
            r#"<image width="100" height="50" xlink:href="{href}"/>"#
        ));
        let read = shown(&bytes, PictureKind::Svg).expect("a drawing");
        assert!(read.pixels.rgba.iter().all(|byte| *byte == 0));
    }
    // The text of a file does not come in either.
    let bytes = format!(
        r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "{name}">]>
        <svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><title>&x;</title></svg>"#
    );
    assert!(shown(bytes.as_bytes(), PictureKind::Svg).is_err());
}

#[test]
fn a_drawing_that_calls_itself_ends() {
    let started = Instant::now();
    let itself = r##"<g id="a"><use xlink:href="#a"/></g>"##;
    let _ = shown(&drawing(itself), PictureKind::Svg);
    // Each of these is ten of the one before it.
    let mut many = r#"<defs><rect id="u0" width="1" height="1"/>"#.to_owned();
    for step in 1..12 {
        let uses = format!(r##"<use xlink:href="#u{}"/>"##, step - 1).repeat(10);
        let _ = write!(many, r#"<g id="u{step}">{uses}</g>"#);
    }
    many.push_str(r##"</defs><use xlink:href="#u11"/>"##);
    let _ = shown(&drawing(&many), PictureKind::Svg);
    let mut words = "<!DOCTYPE svg [<!ENTITY e0 \"lol\">".to_owned();
    for step in 1..12 {
        let uses = format!("&e{};", step - 1).repeat(10);
        let _ = write!(words, "<!ENTITY e{step} \"{uses}\">");
    }
    words.push_str("]><svg xmlns=\"http://www.w3.org/2000/svg\"><title>&e11;</title></svg>");
    let _ = shown(words.as_bytes(), PictureKind::Svg);
    assert!(started.elapsed() < Duration::from_secs(30));
}

/// `deep` groups with `how` in each other, around a square as large as the drawing.
fn nested(deep: usize, how: &str) -> Vec<u8> {
    let open = format!("<g {how}>").repeat(deep);
    let close = "</g>".repeat(deep);
    drawing(&format!(r#"{open}<rect width="100" height="50"/>{close}"#))
}

#[test]
fn a_drawing_deep_inside_itself_does_not_end_the_program() {
    for deep in [500, 1000, 1100, 5000, 100_000] {
        let _ = shown(&nested(deep, r#"class="a""#), PictureKind::Svg);
    }
    assert!(shown(&nested(20, r#"opacity="0.9""#), PictureKind::Svg).is_ok());
}

#[test]
fn a_drawing_that_asks_for_much_memory_is_drawn_smaller_or_not_at_all() {
    let wide = |bytes: &[u8]| shown(bytes, PictureKind::Svg).map(|read| read.pixels.width);
    let see_through = r#"opacity="0.9""#;
    assert_eq!(wide(&nested(3, see_through)), Ok(1024));
    // Two megabytes for each layer.
    let little = Limits {
        bytes: 20 * 1024 * 1024,
        ..Limits::PREVIEW
    };
    let cancel = CancelToken::new();
    let read = read(&nested(30, see_through), PictureKind::Svg, little, &cancel);
    assert_eq!(read.expect("a drawing").pixels.width, 512);
    let read = rf_preview::read(&nested(900, see_through), PictureKind::Svg, little, &cancel);
    assert_eq!(read, Err(Refused::TooLarge));
    let grown = r#"<filter id="f"><feMorphology operator="dilate" radius="40"/></filter>
        <rect width="90" height="50" filter="url(#f)"/>"#;
    assert_eq!(wide(&drawing(grown)), Err(Refused::TooLarge));
    let tile = r#"<pattern id="p" width="90000" height="90000" patternUnits="userSpaceOnUse">
        <rect width="5" height="5"/></pattern><rect width="90" height="50" fill="url(#p)"/>"#;
    assert_eq!(wide(&drawing(tile)), Err(Refused::TooLarge));
    let many = r#"<rect width="100" height="50"/>"#.repeat(200_000);
    assert_eq!(wide(&drawing(&many)), Err(Refused::TooLarge));
}

#[test]
fn a_picture_carried_in_a_drawing_shows() {
    let png = encoded(&two_halves(8, 8), ImageFormat::Png);
    let carried = |mime: &str, bytes: &[u8]| {
        let text = base64(bytes);
        let image = format!(
            r#"<image width="100" height="50" preserveAspectRatio="none"
                xlink:href="data:{mime};base64,{text}"/>"#
        );
        drawing(&image)
    };
    let one = carried("image/png", &png);
    let read = shown(&one, PictureKind::Svg).expect("a drawing");
    assert!(close(pixel(&read.pixels, 100, 256), RED));
    assert!(close(pixel(&read.pixels, 900, 256), BLUE));
    // A drawing in a drawing in a drawing, and no deeper.
    let mut inside = one;
    for deep in 1..4 {
        inside = carried("image/svg+xml", &inside);
        let read = shown(&inside, PictureKind::Svg).expect("a drawing");
        let shows = close(pixel(&read.pixels, 100, 256), RED);
        assert_eq!(shows, deep <= 2, "{deep}");
    }
}

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for part in bytes.chunks(3) {
        let at = |index: usize| part.get(index).map_or(0, |byte| u32::from(*byte));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for index in 0..4_usize {
            let sign = SIGNS[(bits >> (18 - 6 * index) & 63) as usize];
            text.push(if index <= part.len() {
                sign.into()
            } else {
                '='
            });
        }
    }
    text
}

#[test]
fn a_layered_picture_shows_its_merged_one() {
    let value = |channel: u16, x: u32| match (channel, x < 3) {
        (0, true) | (2, false) => 255,
        _ => 0,
    };
    for large in [false, true] {
        for packed in [false, true] {
            for (channels, depth) in [(3, 8), (4, 8), (3, 16)] {
                let how = Layered {
                    large,
                    packed: packed && depth == 8,
                    channels,
                    depth,
                    ..LAYERED
                };
                let read = shown(&layered(how, value), PictureKind::Psd).expect("a picture");
                assert_eq!((read.width, read.height), (6, 2));
                assert_eq!(pixel(&read.pixels, 1, 1), RED);
                assert_eq!(pixel(&read.pixels, 4, 0), BLUE);
            }
        }
    }
    let grey = Layered {
        mode: 1,
        channels: 1,
        ..LAYERED
    };
    let read = shown(&layered(grey, |_, _| 77), PictureKind::Psd).expect("a picture");
    assert_eq!(pixel(&read.pixels, 4, 1), [77, 77, 77, 255]);
}

#[test]
fn a_layered_picture_of_another_kind_or_cut_short_is_broken() {
    let cmyk = Layered {
        mode: 4,
        channels: 4,
        ..LAYERED
    };
    let bits = Layered {
        depth: 32,
        ..LAYERED
    };
    for how in [cmyk, bits] {
        let read = shown(&layered(how, |_, _| 0), PictureKind::Psd);
        assert_eq!(read, Err(Refused::Broken));
    }
    for packed in [false, true] {
        let whole = layered(Layered { packed, ..LAYERED }, |_, _| 5);
        for length in 0..whole.len() {
            let read = shown(&whole[..length], PictureKind::Psd);
            assert_eq!(read, Err(Refused::Broken), "{length}");
        }
    }
}

/// Numbers that look random, the same ones each time.
struct Dice(u64);

impl Dice {
    /// One below `end`.
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % end as u64).expect("below a usize")
    }
}

/// `bytes` with some of them changed, taken out or cut off.
fn damaged(bytes: &[u8], dice: &mut Dice) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    for _ in 0..=dice.below(4) {
        // More of the damage goes to the front, where the sizes are.
        let end = if dice.below(2) == 0 { 64 } else { usize::MAX };
        let at = dice.below(bytes.len().min(end));
        match dice.below(8) {
            0 => bytes[at] = 0xFF,
            1 => bytes[at] = 0,
            2 => bytes[at] ^= 1 << dice.below(8),
            3 => bytes.insert(at, 0x7F),
            4 if bytes.len() > 64 => {
                let end = bytes.len().min(at + 1 + dice.below(16));
                bytes.drain(at..end);
            }
            5 if dice.below(4) == 0 => bytes.truncate(at + 1),
            _ => bytes[at] = u8::try_from(dice.below(256)).expect("a byte"),
        }
    }
    bytes
}

/// The PNG `bytes` with the sums of its parts made right, so that a damaged one is read on.
fn summed(mut bytes: Vec<u8>) -> Vec<u8> {
    let mut at = 8;
    while let Some(length) = bytes.get(at..at + 4) {
        let length = u32::from_be_bytes(length.try_into().expect("four bytes")) as usize;
        let end = at + 8 + length;
        if end + 4 > bytes.len() {
            break;
        }
        let sum = crc(&bytes[at + 4..end]).to_be_bytes();
        bytes[end..end + 4].copy_from_slice(&sum);
        at = end + 4;
    }
    bytes
}

/// Every kind of picture there is a sample of, each small.
fn samples() -> Vec<(PictureKind, Vec<u8>)> {
    let picture = two_halves(24, 16);
    let facts = [
        field(Tag::Orientation, Value::Short(vec![6])),
        words(Tag::Model, "X-T5"),
        ratios(Tag::ExposureTime, &[(1, 250)]),
    ];
    let packed = Layered {
        packed: true,
        ..LAYERED
    };
    let shapes = r##"<defs><linearGradient id="a"><stop offset="0" stop-color="#f00"/>
        <stop offset="1" stop-color="#00f"/></linearGradient><g id="b"><circle r="9"/></g></defs>
        <rect width="50" height="50" fill="url(#a)" opacity=".5"/>
        <use xlink:href="#b" transform="translate(20 20) scale(2)"/>
        <path d="M10 10 L90 10 Q50 40 10 10 z" stroke="#0f0" stroke-width="3"/>"##;
    let mut samples = vec![
        (PictureKind::Jpeg, photo(24, 16, &facts)),
        (PictureKind::Gif, moving(4, 12, 50)),
        (PictureKind::Psd, layered(LAYERED, |_, _| 9)),
        (PictureKind::Psd, layered(packed, |_, _| 9)),
        (PictureKind::Svg, drawing(shapes)),
    ];
    for (format, kind) in [
        (ImageFormat::Png, PictureKind::Png),
        (ImageFormat::WebP, PictureKind::WebP),
        (ImageFormat::Bmp, PictureKind::Bmp),
        (ImageFormat::Ico, PictureKind::Ico),
        (ImageFormat::Tiff, PictureKind::Tiff),
    ] {
        samples.push((kind, encoded(&picture, format)));
    }
    samples
}

/// Thousands of damaged pictures: each reads within its bounds or is refused, and none takes long
/// or ends the program.
#[test]
fn damaged_pictures_do_no_harm() {
    let limits = Limits {
        file: 1024 * 1024,
        side: 4096,
        pixels: 1024 * 1024,
        bytes: 16 * 1024 * 1024,
    };
    let cancel = CancelToken::new();
    let (mut read, mut refused) = (0, 0);
    for (at, (kind, sample)) in samples().into_iter().enumerate() {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15 + at as u64);
        for round in 0..400 {
            let mut bytes = damaged(&sample, &mut dice);
            if kind == PictureKind::Png {
                bytes = summed(bytes);
            }
            let began = Instant::now();
            match read_small(&bytes, kind, limits, 256, &cancel) {
                Ok(picture) => {
                    let Pixels {
                        width,
                        height,
                        rgba,
                    } = &picture.pixels;
                    assert!(*width <= 256 && *height <= 256, "{kind:?} {round}");
                    assert_eq!(rgba.len(), *width as usize * *height as usize * 4);
                    read += 1;
                }
                Err(_) => refused += 1,
            }
            let frames = motion(&bytes, kind, limits, 4 * 1024 * 1024, &cancel);
            let held: usize = frames
                .iter()
                .flatten()
                .map(|frame| frame.pixels.rgba.len())
                .sum();
            assert!(held <= 4 * 1024 * 1024, "{kind:?} {round}");
            let _ = facts(&bytes, kind);
            let took = began.elapsed();
            assert!(took < Duration::from_secs(10), "{kind:?} {round}: {took:?}");
        }
    }
    // Both happen often, so the damage is neither too small nor too large to say anything.
    assert!(
        read > 500 && refused > 500,
        "{read} read, {refused} refused"
    );
}
