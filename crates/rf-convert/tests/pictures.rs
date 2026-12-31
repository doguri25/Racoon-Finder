//! Pictures and drawings made into others, and into one PDF file.

use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder as _, ImageEncoder as _, ImageFormat,
    ImageReader, Rgb, RgbImage, Rgba, RgbaImage,
};
use rf_convert::{
    CancelToken, Made, NotMade, Order, PictureFormat, Progress, Results, What, convert,
};
use rf_preview::PictureKind;

const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
const GREEN: Rgba<u8> = Rgba([0, 200, 0, 255]);
const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
const YELLOW: Rgba<u8> = Rgba([255, 220, 0, 255]);

/// `what` of `sources`: one PDF file of all of them, or a file of each.
fn order<'a>(what: &'a What, sources: &'a [PathBuf]) -> Order<'a> {
    Order {
        what,
        sources,
        together: *what == What::Pdf,
        passwords: &[],
    }
}

/// A folder with files, and an empty one for what is made of them.
struct Desk {
    folder: tempfile::TempDir,
}

impl Desk {
    fn new() -> Desk {
        let folder = tempfile::tempdir().expect("a folder");
        fs::create_dir(folder.path().join("made")).expect("a folder");
        Desk { folder }
    }

    fn made(&self) -> PathBuf {
        self.folder.path().join("made")
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        fs::write(&path, bytes).expect("a file");
        path
    }

    fn make(&self, what: &What, sources: &[PathBuf]) -> Results {
        let tell = &mut |_: Progress| {};
        convert(
            &order(what, sources),
            &self.made(),
            tell,
            &CancelToken::new(),
        )
    }

    /// The name and the bytes of the one file that `what` makes of a file called `name`.
    fn one(&self, what: &What, name: &str, bytes: &[u8]) -> Result<(String, Vec<u8>), NotMade> {
        let made = self.made_of(what, name, bytes)?;
        let bytes = fs::read(&made.path).expect("it was made");
        Ok((made.name.to_str().expect("a name").to_owned(), bytes))
    }

    /// Its bytes, and whether it is told that something is not in it.
    fn told(&self, what: &What, name: &str, bytes: &[u8]) -> Result<(Vec<u8>, bool), NotMade> {
        let made = self.made_of(what, name, bytes)?;
        let bytes = fs::read(&made.path).expect("it was made");
        Ok((bytes, made.is_partial))
    }

    fn made_of(&self, what: &What, name: &str, bytes: &[u8]) -> Result<Made, NotMade> {
        let source = self.put(name, bytes);
        let mut results = self.make(what, std::slice::from_ref(&source));
        assert_eq!(fs::read(&source).expect("it is still there"), bytes);
        assert_eq!(results.len(), 1);
        let mut made = results.remove(0)?;
        assert_eq!((made.len(), made[0].source), (1, 0));
        assert!(made[0].path.starts_with(self.made()));
        Ok(made.remove(0))
    }
}

fn files_in(folder: &Path) -> usize {
    let items = fs::read_dir(folder).expect("a folder");
    items
        .map(|item| {
            let path = item.expect("an item").path();
            if path.is_dir() { files_in(&path) } else { 1 }
        })
        .sum()
}

fn to(format: PictureFormat, long_side: Option<u32>) -> What {
    What::Pictures { format, long_side }
}

const JPG: PictureFormat = PictureFormat::Jpeg;

/// Red, green, blue and yellow in its four quarters, from the top left.
fn quarters(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        match (x < width / 2, y < height / 2) {
            (true, true) => RED,
            (false, true) => GREEN,
            (true, false) => BLUE,
            (false, false) => YELLOW,
        }
    })
}

/// What a camera would see: soft shapes, and a little of everything over them.
fn scene(width: u32, height: u32) -> RgbImage {
    let mut seed = 1_u32;
    RgbImage::from_fn(width, height, |x, y| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let grain = (seed >> 24) % 24;
        let wave = |at: u32, of: u32| (at * 200 / of) ^ ((at / 7) % 16);
        Rgb(
            [wave(x, width), wave(y, height), wave(x + y, width + height)]
                .map(|value| u8::try_from(value.min(230) + grain).expect("a byte")),
        )
    })
}

fn packed(image: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    let image = image.into();
    let image = match format {
        ImageFormat::Jpeg => image.into_rgb8().into(),
        _ => image,
    };
    let written = image.write_to(&mut Cursor::new(&mut bytes), format);
    written.expect("a picture");
    bytes
}

/// A block of what a camera writes: `turn`, its maker, when the photo was taken and where.
fn camera(turn: u16) -> Vec<u8> {
    use exif::experimental::Writer;
    use exif::{Field, In, Rational, Tag, Value};
    let words = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
    let degrees = |degrees: u32| {
        let part = |num| Rational { num, denom: 1 };
        Value::Rational(vec![part(degrees), part(30), part(0)])
    };
    let fields = [
        (Tag::Make, words("Maker")),
        (Tag::Model, words("Model 7")),
        (Tag::Orientation, Value::Short(vec![turn])),
        (Tag::DateTimeOriginal, words("2024:05:06 07:08:09")),
        (Tag::PixelXDimension, Value::Long(vec![4000])),
        (Tag::MakerNote, Value::Undefined(vec![7; 3000], 0)),
        (Tag::GPSLatitudeRef, words("N")),
        (Tag::GPSLatitude, degrees(37)),
        (Tag::GPSLongitudeRef, words("E")),
        (Tag::GPSLongitude, degrees(127)),
    ]
    .map(|(tag, value)| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    });
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut block = Cursor::new(Vec::new());
    writer.write(&mut block, false).expect("a block");
    block.into_inner()
}

/// A photo that is to be turned as `turn` says, in the colors of `profile`.
fn photo(image: &RgbImage, turn: Option<u16>, profile: Option<Vec<u8>>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 95);
    if let Some(turn) = turn {
        encoder.set_exif_metadata(camera(turn)).expect("a block");
    }
    if let Some(profile) = profile {
        encoder.set_icc_profile(profile).expect("a profile");
    }
    encoder.encode_image(image).expect("a photo");
    bytes
}

fn shown(bytes: &[u8]) -> RgbaImage {
    image::load_from_memory(bytes)
        .expect("a picture")
        .into_rgba8()
}

fn is_close(found: Rgba<u8>, wanted: Rgba<u8>) -> bool {
    let pairs = found.0.iter().zip(wanted.0);
    pairs.into_iter().all(|(a, b)| a.abs_diff(b) <= 14)
}

/// Whether the middles of the four quarters of `image` have these colors, from the top left.
fn are_quarters(image: &RgbaImage, colors: [Rgba<u8>; 4]) -> bool {
    let (width, height) = image.dimensions();
    let places = [(1, 1), (3, 1), (1, 3), (3, 3)];
    let pairs = places.into_iter().zip(colors);
    pairs
        .into_iter()
        .all(|((x, y), color)| is_close(*image.get_pixel(x * width / 4, y * height / 4), color))
}

#[test]
fn a_picture_becomes_each_format() {
    let desk = Desk::new();
    let source = packed(quarters(64, 48), ImageFormat::Png);
    for (format, name, begins) in [
        (PictureFormat::Jpeg, "그림.jpg", &b"\xff\xd8\xff"[..]),
        (PictureFormat::Png, "그림.png", b"\x89PNG"),
        (PictureFormat::WebP, "그림.webp", b"RIFF"),
    ] {
        let desk_of_one = Desk::new();
        let made = desk_of_one.one(&to(format, None), "그림.bmp", &source);
        let (called, bytes) = made.expect("it is made");
        assert_eq!(called, name);
        assert!(bytes.starts_with(begins), "{name}");
        let image = shown(&bytes);
        assert_eq!(image.dimensions(), (64, 48));
        assert!(are_quarters(&image, [RED, GREEN, BLUE, YELLOW]), "{name}");
    }
    // What a picture cannot become.
    assert_eq!(
        desk.one(&What::Xlsx, "a.png", &source),
        Err(NotMade::Nothing)
    );
}

#[test]
fn what_is_see_through_stays_so_or_is_white() {
    let half = Rgba([0, 0, 0, 128]);
    let clear = Rgba([10, 20, 30, 0]);
    let image = RgbaImage::from_fn(40, 40, |x, _| if x < 20 { half } else { clear });
    let source = packed(image, ImageFormat::Png);
    for format in [PictureFormat::Png, PictureFormat::WebP] {
        let (_, bytes) = Desk::new()
            .one(&to(format, None), "a.png", &source)
            .expect("it is made");
        let image = shown(&bytes);
        assert_eq!(image.get_pixel(10, 20).0[3], 128, "{format:?}");
        assert_eq!(image.get_pixel(30, 20).0[3], 0, "{format:?}");
    }
    let (_, bytes) = Desk::new()
        .one(&to(JPG, None), "a.png", &source)
        .expect("it is made");
    let image = shown(&bytes);
    assert!(is_close(
        *image.get_pixel(8, 20),
        Rgba([127, 127, 127, 255])
    ));
    assert!(is_close(*image.get_pixel(32, 20), Rgba([255; 4])));
}

#[test]
fn no_side_is_longer_than_asked_and_none_grows() {
    let source = packed(quarters(300, 200), ImageFormat::Png);
    for format in [PictureFormat::Jpeg, PictureFormat::Png, PictureFormat::WebP] {
        for (side, size) in [(150, (150, 100)), (300, (300, 200)), (4000, (300, 200))] {
            let (_, bytes) = Desk::new()
                .one(&to(format, Some(side)), "a.png", &source)
                .expect("it is made");
            assert_eq!(shown(&bytes).dimensions(), size, "{format:?} {side}");
        }
    }
}

#[test]
fn a_photo_is_turned_and_keeps_what_the_camera_wrote() {
    let image = DynamicImage::ImageRgba8(quarters(64, 48)).into_rgb8();
    // Its top is at the right: it shows turned by a quarter.
    let source = photo(&image, Some(6), None);
    let upright = [BLUE, RED, YELLOW, GREEN];
    for (format, side) in [
        (PictureFormat::Jpeg, None),
        (PictureFormat::Jpeg, Some(32)),
        (PictureFormat::WebP, None),
        (PictureFormat::Png, None),
    ] {
        let (_, bytes) = Desk::new()
            .one(&to(format, side), "a.jpg", &source)
            .expect("it is made");
        let image = shown(&bytes);
        let size = if side.is_some() { (24, 32) } else { (48, 64) };
        assert_eq!(image.dimensions(), size);
        assert!(are_quarters(&image, upright), "{format:?}");
        let mut decoder = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .expect("a format")
            .into_decoder()
            .expect("a picture");
        let turn = decoder.orientation().expect("a turn");
        assert_eq!(turn, image::metadata::Orientation::NoTransforms);
        if format != PictureFormat::Jpeg {
            continue;
        }
        let facts = rf_preview::facts(&bytes, PictureKind::Jpeg);
        assert_eq!(facts.camera.as_deref(), Some("Maker Model 7"));
        let taken = facts.taken.expect("a date");
        assert_eq!((taken.year, taken.month, taken.second), (2024, 5, 9));
        assert_eq!(facts.place, Some((37.5, 127.5)));
        // Its own notes, which only the maker reads, would be wrong where they stand now.
        let block = decoder.exif_metadata().expect("read").expect("a block");
        assert!(block.len() < 1000);
    }
}

#[test]
fn a_wide_photo_has_the_colors_that_others_show() {
    let wide = moxcms::ColorProfile::new_display_p3();
    // What red of every screen is in the wider space of a phone.
    let red = RgbImage::from_pixel(32, 32, Rgb([234, 51, 35]));
    let source = photo(&red, Some(1), Some(wide.encode().expect("a profile")));
    for format in [PictureFormat::Jpeg, PictureFormat::Png, PictureFormat::WebP] {
        let (_, bytes) = Desk::new()
            .one(&to(format, None), "a.jpg", &source)
            .expect("it is made");
        let color = *shown(&bytes).get_pixel(16, 16);
        assert!(is_close(color, RED), "{format:?}: {color:?}");
    }
}

#[test]
fn a_file_that_is_all_that_was_asked_for_stays_as_it_is() {
    let source = photo(&scene(64, 48), None, None);
    let (name, bytes) = Desk::new()
        .one(&to(JPG, Some(64)), "a.JPEG", &source)
        .expect("it is made");
    assert_eq!(name, "a.JPEG");
    assert_eq!(bytes, source);
    let (_, smaller) = Desk::new()
        .one(&to(JPG, Some(32)), "a.JPEG", &source)
        .expect("it is made");
    assert_eq!(shown(&smaller).dimensions(), (32, 24));
}

/// A photo of 8 by 8 pixels in the four colors of a printer, kept as `way` says: 0 for the colors
/// themselves, each as what it leaves of the paper, and 2 for those of a screen beside black.
fn printed(colors: [u8; 4], way: u8, profile: Option<&[u8]>) -> Vec<u8> {
    // How the tables below say of a number how long it is.
    const LENGTHS: [&str; 11] = [
        "00", "010", "011", "100", "101", "110", "1110", "11110", "111110", "1111110", "11111110",
    ];
    let gray = image::GrayImage::from_pixel(8, 8, [128].into());
    let gray = packed(gray, ImageFormat::Jpeg);
    let mut bytes = b"\xff\xd8\xff\xee\x00\x0eAdobe\x00\x64\x00\x00\x00\x00".to_vec();
    bytes.push(way);
    if let Some(profile) = profile {
        let length = u16::try_from(profile.len() + 16).expect("a small one");
        bytes.extend(b"\xff\xe2");
        bytes.extend(length.to_be_bytes());
        bytes.extend(b"ICC_PROFILE\0\x01\x01");
        bytes.extend(profile);
    }
    // The tables of the gray one do for each color.
    let mut at = 2;
    let mut step = 1;
    while gray[at + 1] != 0xda {
        let end = at + 2 + usize::from(u16::from_be_bytes([gray[at + 2], gray[at + 3]]));
        if gray[at + 1] == 0xdb {
            step = i32::from(gray[at + 5]);
        }
        if matches!(gray[at + 1], 0xc4 | 0xdb) {
            bytes.extend(&gray[at..end]);
        }
        at = end;
    }
    bytes.extend(b"\xff\xc0\x00\x14\x08\x00\x08\x00\x08\x04");
    bytes.extend((1..=4).flat_map(|color| [color, 0x11, 0]));
    bytes.extend(b"\xff\xda\x00\x0e\x04");
    bytes.extend((1..=4).flat_map(|color| [color, 0]));
    bytes.extend(b"\x00\x3f\x00");
    // How far each is from the middle, how long that number is before it, and that no more comes.
    let mut bits = String::new();
    for color in colors {
        let far = (i32::from(color) - 128) * 8 / step;
        let length = usize::try_from(32 - far.unsigned_abs().leading_zeros()).expect("small");
        bits.push_str(LENGTHS[length]);
        let number = if far < 0 {
            far + (1 << length) - 1
        } else {
            far
        };
        if length > 0 {
            bits.extend([format!("{number:0length$b}")]);
        }
        bits.push_str("1010");
    }
    while bits.len() % 8 != 0 {
        bits.push('1');
    }
    for byte in bits.as_bytes().chunks(8) {
        let byte = byte.iter().fold(0, |byte, bit| byte << 1 | (bit - b'0'));
        bytes.push(byte);
        if byte == 0xff {
            bytes.push(0);
        }
    }
    bytes.extend(b"\xff\xd9");
    bytes
}

#[test]
fn a_printed_photo_gets_the_colors_of_a_screen() {
    let (_, bytes) = Desk::new()
        .one(&to(JPG, None), "a.jpg", &printed([128; 4], 0, None))
        .expect("it is made");
    let frame = bytes.windows(2).position(|two| two == [0xff, 0xc0]);
    assert_eq!(bytes[frame.expect("a frame") + 9], 3);
    let found = *shown(&bytes).get_pixel(4, 4);
    assert!(is_close(found, Rgba([64, 64, 64, 255])), "{found:?}");
}

/// The profile of a printer whose four inks all are gray, each a quarter of black.
fn gray_inks() -> Vec<u8> {
    use moxcms::{ColorProfile, DataColorSpace, LutDataType, LutStore, LutType, LutWarehouse};
    let mut profile = ColorProfile::new_srgb();
    // Only a screen's has it; it is counted all the same, and then all places after it are wrong.
    profile.cicp = None;
    profile.color_space = DataColorSpace::Cmyk;
    profile.pcs = DataColorSpace::Lab;
    profile.profile_class = moxcms::ProfileClass::OutputDevice;
    // Nothing of an ink, and all of it.
    let inks = (0_u8..16).map(|inks| u16::try_from(inks.count_ones()).expect("small"));
    let colors = inks.flat_map(|inks| [0xff00 - inks * 0x3f00, 0x8000, 0x8000]);
    let table = |count: usize| {
        let even = (0..=255).map(|step| step * 257);
        LutStore::Store16(even.cycle().take(256 * count).collect())
    };
    let table = LutWarehouse::Lut(LutDataType {
        num_input_channels: 4,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: moxcms::Matrix3d::IDENTITY,
        num_input_table_entries: 256,
        num_output_table_entries: 256,
        input_table: table(4),
        clut_table: LutStore::Store16(colors.collect()),
        output_table: table(3),
        lut_type: LutType::Lut16,
    });
    profile.lut_a_to_b_perceptual = Some(table.clone());
    profile.lut_a_to_b_colorimetric = Some(table);
    profile.encode().expect("a profile")
}

/// A picture of 8 by 8 pixels with these inks on them, each of two bytes when it is `deep`.
fn printed_tiff(inks: [u8; 4], deep: bool, profile: Option<&[u8]>) -> Vec<u8> {
    let mut bytes = b"II*\0".to_vec();
    let mut pixels: Vec<u8> = inks.repeat(64);
    if deep {
        pixels = pixels.into_iter().flat_map(|ink| [ink, ink]).collect();
    }
    let profile = profile.unwrap_or_default();
    let word = |number: usize| u32::try_from(number).expect("small").to_le_bytes();
    let bits = 8 + pixels.len() + profile.len();
    bytes.extend(word(bits + 8));
    bytes.extend(&pixels);
    bytes.extend(profile);
    let depth: u8 = if deep { 16 } else { 8 };
    bytes.extend([depth, 0].repeat(4));
    let mut entries = vec![
        // Its sides, the bits of a color, how it is packed, that the colors are inks.
        (256_u16, 3_u16, 1, 8),
        (257, 3, 1, 8),
        (258, 3, 4, bits),
        (259, 3, 1, 1),
        (262, 3, 1, 5),
        // Where the pixels are, how many colors one has, and how many rows and bytes there are.
        (273, 4, 1, 8),
        (277, 3, 1, 4),
        (278, 3, 1, 8),
        (279, 4, 1, pixels.len()),
    ];
    if !profile.is_empty() {
        entries.push((34675, 7, profile.len(), 8 + pixels.len()));
    }
    bytes.extend(u16::try_from(entries.len()).expect("few").to_le_bytes());
    for (tag, kind, count, value) in entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(word(count));
        bytes.extend(word(value));
    }
    bytes.extend(word(0));
    bytes
}

#[test]
fn a_printed_photo_has_the_colors_that_its_profile_says() {
    let profile = gray_inks();
    let profile = Some(profile.as_slice());
    // One ink, all of it, is three quarters of white; reckoned without the profile it is a color.
    let gray = Rgba([186, 186, 186, 255]);
    let photos = [
        ("a.jpg", printed([0, 255, 255, 255], 0, profile)),
        ("b.jpg", printed([76, 85, 255, 255], 2, profile)),
        ("c.tif", printed_tiff([255, 0, 0, 0], false, profile)),
        ("d.tif", printed_tiff([255, 0, 0, 0], true, profile)),
    ];
    for (name, bytes) in &photos {
        for format in [JPG, PictureFormat::Png, PictureFormat::WebP] {
            let made = Desk::new().one(&to(format, None), name, bytes);
            let found = *shown(&made.expect("it is made").1).get_pixel(4, 4);
            assert!(is_close(found, gray), "{name} {format:?}: {found:?}");
        }
        let (_, pdf) = Desk::new()
            .one(&What::Pdf, name, bytes)
            .expect("it is made");
        let (_, page) = &pages(pdf)[0];
        let found = *page.get_pixel(page.width() / 2, page.height() / 2);
        assert!(is_close(found, gray), "{name} in a PDF: {found:?}");
    }
    // Without one, and with one of a screen, there is only the plain way.
    let screen = moxcms::ColorProfile::new_srgb().encode();
    let screen = screen.expect("a profile");
    for profile in [None, Some(screen.as_slice()), Some(&[7; 200])] {
        let bytes = printed_tiff([255, 0, 0, 0], false, profile);
        let made = Desk::new().one(&to(PictureFormat::Png, None), "a.tif", &bytes);
        let found = *shown(&made.expect("it is made").1).get_pixel(4, 4);
        assert!(is_close(found, Rgba([0, 255, 255, 255])), "{found:?}");
    }
}

#[test]
fn what_is_cut_off_is_not_made() {
    let scene = scene(256, 192);
    let all = [
        ("a.jpg", photo(&scene, Some(1), None)),
        ("a.png", packed(scene.clone(), ImageFormat::Png)),
        ("a.gif", packed(scene.clone(), ImageFormat::Gif)),
        ("a.bmp", packed(scene.clone(), ImageFormat::Bmp)),
        ("a.tif", packed(scene.clone(), ImageFormat::Tiff)),
        ("a.webp", packed(scene, ImageFormat::WebP)),
    ];
    let smaller = What::Smaller { at_most: None };
    let orders = [
        to(PictureFormat::Png, None),
        to(JPG, None),
        What::Pdf,
        smaller,
    ];
    for (name, bytes) in &all {
        for what in &orders {
            for length in [bytes.len() / 2, bytes.len() * 9 / 10] {
                let made = Desk::new().one(what, name, &bytes[..length]);
                assert_eq!(made.err(), Some(NotMade::Broken), "{name} {what:?}");
            }
        }
    }
    // What is behind the end of a photo is not missed: a camera may keep a video there.
    let mut long = all[0].1.clone();
    long.extend([7; 1000]);
    let made = Desk::new().one(&to(PictureFormat::Png, None), "a.jpg", &long);
    assert!(made.is_ok());
}

#[test]
fn a_drawing_gets_pixels_enough() {
    let drawing = |side: u32| {
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='{side}' height='{}'>\
             <rect width='{}' height='{side}' fill='red'/></svg>",
            side / 2,
            side / 2
        )
    };
    for (own, asked, wanted) in [
        (24, None, (2000, 1000)),
        (3000, None, (3000, 1500)),
        (20_000, None, (8000, 4000)),
        (24, Some(1280), (1280, 640)),
    ] {
        if own == 20_000 && cfg!(debug_assertions) {
            // Seconds without the optimizer.
            continue;
        }
        let (name, bytes) = Desk::new()
            .one(
                &to(PictureFormat::Png, asked),
                "a.svg",
                drawing(own).as_bytes(),
            )
            .expect("it is made");
        assert_eq!(name, "a.png");
        let image = shown(&bytes);
        assert_eq!(image.dimensions(), wanted, "{own}");
        assert_eq!(*image.get_pixel(5, 5), RED);
        assert_eq!(image.get_pixel(wanted.0 - 5, 5).0[3], 0);
    }
}

#[test]
fn what_is_no_picture_is_not_made() {
    let desk = Desk::new();
    let long = photo(&scene(64, 48), None, None);
    let bad = desk.put("bad.png", b"no picture at all");
    let empty = desk.put("empty.jpg", b"");
    let cut = desk.put("cut.png", &packed(quarters(64, 48), ImageFormat::Png)[..60]);
    let good = desk.put("good.jpg", &long);
    let gone = desk.folder.path().join("gone.png");
    let folder = desk.folder.path().join("folder.png");
    fs::create_dir(&folder).expect("a folder");
    let sources = [bad, empty, cut, good, gone, folder];
    let results = desk.make(&to(PictureFormat::Png, None), &sources);
    assert_eq!(results[0], Err(NotMade::Broken));
    assert_eq!(results[1], Err(NotMade::Broken));
    assert_eq!(results[2], Err(NotMade::Broken));
    let made = results[3].as_ref().expect("the good one");
    assert_eq!(made[0].source, 3);
    assert!(matches!(results[4], Err(NotMade::Io { .. })));
    assert!(results[5].is_err());
    assert_eq!(files_in(&desk.made()), 1);
}

#[test]
fn a_photo_gets_as_small_as_asked() {
    let source = photo(&scene(800, 600), Some(6), None);
    let length = u64::try_from(source.len()).expect("a size");
    for part in [2, 5, 20] {
        let most = length / part;
        let what = What::Smaller {
            at_most: Some(most),
        };
        let (name, bytes) = Desk::new()
            .one(&what, "a.jpeg", &source)
            .expect("it is made");
        assert_eq!(name, "a.jpeg");
        let made = u64::try_from(bytes.len()).expect("a size");
        assert!(made <= most, "{made} of {most}");
        // Nor much smaller than it need be.
        assert!(made > most / 3, "{made} of {most}");
        let (width, height) = shown(&bytes).dimensions();
        assert!(width < height && height <= 800);
        assert!(rf_preview::facts(&bytes, PictureKind::Jpeg).taken.is_some());
    }
    // Without a number, clearly fewer.
    let (_, bytes) = Desk::new()
        .one(&What::Smaller { at_most: None }, "a.jpg", &source)
        .expect("it is made");
    assert!(bytes.len() * 4 <= source.len() * 3);
    assert_eq!(shown(&bytes).dimensions(), (600, 800));

    let enough = What::Smaller {
        at_most: Some(length),
    };
    let none = Desk::new().one(&enough, "a.jpg", &source);
    assert_eq!(none, Err(NotMade::NotSmaller));
    let nothing = What::Smaller { at_most: Some(10) };
    let none = Desk::new().one(&nothing, "a.jpg", &source);
    assert_eq!(none, Err(NotMade::NotSmaller));
}

/// An opaque PNG with this many bytes to a pixel.
fn plain_png(image: &RgbImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    let encoder = PngEncoder::new(&mut bytes);
    let (width, height) = image.dimensions();
    encoder
        .write_image(image, width, height, ExtendedColorType::Rgb8)
        .expect("a picture");
    bytes
}

#[test]
fn a_png_becomes_a_smaller_png_or_a_photo() {
    // Few colors: a PNG again, with the very same pixels.
    let flat = RgbaImage::from_fn(300, 300, |x, y| {
        let value = u8::try_from((x * 7 + y * 13) % 11 * 20).expect("a byte");
        Rgba([value, 255 - value, 40, 255])
    });
    let source = packed(flat.clone(), ImageFormat::Png);
    let none = What::Smaller { at_most: None };
    let (name, bytes) = Desk::new()
        .one(&none, "a.png", &source)
        .expect("it is made");
    assert_eq!(name, "a.png");
    assert!(bytes.starts_with(b"\x89PNG") && bytes.len() < source.len() * 3 / 4);
    assert_eq!(shown(&bytes), flat);

    // A photo: as a JPG.
    let source = plain_png(&scene(400, 300));
    let (name, bytes) = Desk::new()
        .one(&none, "a.png", &source)
        .expect("it is made");
    assert_eq!(name, "a.jpg");
    assert!(bytes.starts_with(b"\xff\xd8") && bytes.len() * 4 <= source.len() * 3);

    // One that is see-through stays a PNG, whatever that takes.
    let image = scene(400, 300);
    let clear = RgbaImage::from_fn(400, 300, |x, y| {
        let Rgb([red, green, blue]) = *image.get_pixel(x, y);
        let alpha = if x < 100 { 0 } else { 255 };
        Rgba([red, green, blue, alpha])
    });
    let source = packed(clear, ImageFormat::Png);
    let most = u64::try_from(source.len() / 8).expect("a size");
    let what = What::Smaller {
        at_most: Some(most),
    };
    let (name, bytes) = Desk::new()
        .one(&what, "a.png", &source)
        .expect("it is made");
    assert_eq!(name, "a.png");
    assert!(u64::try_from(bytes.len()).expect("a size") <= most);
    let image = shown(&bytes);
    let (width, height) = image.dimensions();
    assert!(width < 400 && width > 50);
    assert_eq!(image.get_pixel(width / 10, height / 2).0[3], 0);
    assert_eq!(image.get_pixel(width / 2, height / 2).0[3], 255);
}

#[test]
fn a_webp_becomes_a_smaller_webp() {
    let source = packed(scene(400, 300), ImageFormat::WebP);
    let most = u64::try_from(source.len() / 10).expect("a size");
    let what = What::Smaller {
        at_most: Some(most),
    };
    let (name, bytes) = Desk::new()
        .one(&what, "a.webp", &source)
        .expect("it is made");
    assert_eq!(name, "a.webp");
    assert!(bytes.starts_with(b"RIFF"));
    assert!(u64::try_from(bytes.len()).expect("a size") <= most);
}

#[test]
fn an_animation_is_not_made_smaller_by_losing_it() {
    let source = moving_gif(3);
    let made = Desk::new().one(&What::Smaller { at_most: None }, "a.gif", &source);
    assert_eq!(made, Err(NotMade::NotSmaller));
}

/// A GIF of this many frames.
fn moving_gif(frames: usize) -> Vec<u8> {
    use image::codecs::gif::GifEncoder;
    let mut bytes = Vec::new();
    let mut encoder = GifEncoder::new(&mut bytes);
    for _ in 0..frames {
        let frame = image::Frame::new(quarters(80, 80));
        encoder.encode_frame(frame).expect("a frame");
    }
    drop(encoder);
    bytes
}

/// A PNG of two frames.
fn moving_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 80, 80);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_animated(2, 0).expect("two frames");
    let mut writer = encoder.write_header().expect("it begins");
    for _ in 0..2 {
        let frame = quarters(80, 80);
        writer.write_image_data(&frame).expect("a frame");
    }
    writer.finish().expect("it ends");
    bytes
}

#[test]
fn it_is_told_that_an_animation_stands_still() {
    for (name, bytes, is_moving) in [
        ("a.gif", moving_gif(2), true),
        ("a.png", moving_png(), true),
        ("a.gif", moving_gif(1), false),
        ("a.png", packed(quarters(80, 80), ImageFormat::Png), false),
    ] {
        for what in [
            to(JPG, None),
            to(PictureFormat::WebP, None),
            to(PictureFormat::Png, Some(40)),
            What::Pdf,
        ] {
            let (_, is_partial) = Desk::new().told(&what, name, &bytes).expect("it is made");
            assert_eq!(is_partial, is_moving, "{name} {what:?}");
        }
    }
    // One that is kept as it is goes on moving.
    let bytes = moving_png();
    let kept = Desk::new().told(&to(PictureFormat::Png, None), "a.png", &bytes);
    assert_eq!(kept, Ok((bytes, false)));

    // Of several that become one file, one is enough.
    let desk = Desk::new();
    let sources = [
        desk.put("a.gif", &moving_gif(2)),
        desk.put("b.jpg", &photo(&scene(64, 48), None, None)),
    ];
    let results = desk.make(&What::Pdf, &sources);
    assert!(results[0].as_ref().expect("the file")[0].is_partial);
}

/// A page of a scan: its color, and what the file says it is, when it says so.
type Page = (Rgba<u8>, Option<u32>);

/// One of a smaller size than another page, one of several pages, and what shows through one.
const REDUCED: Option<u32> = Some(1);
const OF_MANY: Option<u32> = Some(2);
const MASK: Option<u32> = Some(4);

/// A TIFF of `sheets`, one after the other: a `large` one is of the kind for more than four gigabytes.
fn scan(sheets: &[Page], large: bool) -> Vec<u8> {
    use tiff::encoder::{TiffEncoder, TiffKind, colortype};
    fn put<K: TiffKind>(mut to: TiffEncoder<&mut Cursor<Vec<u8>>, K>, sheets: &[Page]) {
        for (color, kind) in sheets {
            let mut page = to.new_image::<colortype::RGB8>(60, 40).expect("a page");
            if let Some(kind) = kind {
                let tag = tiff::tags::Tag::NewSubfileType;
                page.encoder().write_tag(tag, *kind).expect("its kind");
            }
            let pixels = color.0[..3].repeat(60 * 40);
            page.write_data(&pixels).expect("a page");
        }
    }
    let mut bytes = Cursor::new(Vec::new());
    if large {
        put(TiffEncoder::new_big(&mut bytes).expect("a file"), sheets);
    } else {
        put(TiffEncoder::new(&mut bytes).expect("a file"), sheets);
    }
    bytes.into_inner()
}

/// Where the TIFF `bytes` say where each of their lists is, and at last that there is no other.
fn links(bytes: &[u8]) -> Vec<usize> {
    let long = |at: usize| {
        let bytes = bytes[at..at + 4].try_into().expect("four bytes");
        usize::try_from(u32::from_ne_bytes(bytes)).expect("a place")
    };
    let mut links = vec![4];
    let mut list = long(4);
    while list != 0 {
        let count = u16::from_ne_bytes([bytes[list], bytes[list + 1]]);
        let link = list + 2 + usize::from(count) * 12;
        links.push(link);
        list = long(link);
    }
    links
}

/// The colors of the pages of the PDF file in `bytes`.
fn colors(bytes: Vec<u8>) -> Vec<Rgba<u8>> {
    let middle = |image: &RgbaImage| *image.get_pixel(image.width() / 2, image.height() / 2);
    pages(bytes).iter().map(|(_, page)| middle(page)).collect()
}

#[test]
fn all_pages_of_a_scan_are_in_the_pdf() {
    let sheets = [
        (RED, None),
        (YELLOW, REDUCED),
        (GREEN, None),
        (YELLOW, MASK),
        (BLUE, OF_MANY),
    ];
    for large in [false, true] {
        let (pdf, is_partial) = Desk::new()
            .told(&What::Pdf, "a.tif", &scan(&sheets, large))
            .expect("it is made");
        assert_eq!(colors(pdf), [RED, GREEN, BLUE], "{large}");
        assert!(!is_partial);
    }

    // They stand where the scan stands among the others.
    let desk = Desk::new();
    let sources = [
        desk.put("a.tif", &scan(&[(RED, None), (GREEN, None)], false)),
        desk.put("b.png", &packed(quarters(40, 40), ImageFormat::Png)),
        desk.put("c.tiff", &scan(&[(BLUE, None), (RED, None)], false)),
    ];
    let mut told = Vec::new();
    let results = convert(
        &order(&What::Pdf, &sources),
        &desk.made(),
        &mut |progress| told.push(progress),
        &CancelToken::new(),
    );
    let made = &results[0].as_ref().expect("the file")[0];
    let found = colors(fs::read(&made.path).expect("the file"));
    assert_eq!(found.len(), 5);
    assert_eq!(
        [found[0], found[1], found[3], found[4]],
        [RED, GREEN, BLUE, RED]
    );
    assert!(!made.is_partial);
    // Each page is told of as one of its own file.
    for (source, from, to) in [(0, 0.1, 0.33), (2, 0.7, 0.99)] {
        let is_within = |it: &Progress| it.source == source && (from..to).contains(&it.done);
        assert!(told.iter().any(is_within), "{told:?}");
    }
    assert!(told.windows(2).all(|two| two[0].source <= two[1].source));
}

#[test]
fn a_page_that_is_not_read_is_told_of() {
    // Its list says of the second page that it has no width.
    let mut bytes = scan(&[(RED, None), (GREEN, None), (BLUE, None)], false);
    let list = links(&bytes)[1];
    let second = u32::from_ne_bytes(bytes[list..list + 4].try_into().expect("four bytes"));
    let second = usize::try_from(second).expect("a place");
    let width = 256_u16.to_ne_bytes();
    let entries = second + 2..links(&bytes)[2];
    let at = entries.step_by(12).find(|at| bytes[*at..*at + 2] == width);
    let at = at.expect("its width");
    bytes[at..at + 2].copy_from_slice(&257_u16.to_ne_bytes());
    let made = Desk::new().told(&What::Pdf, "a.tif", &bytes);
    let (pdf, is_partial) = made.expect("it is made");
    assert_eq!((colors(pdf), is_partial), (vec![RED, BLUE], true));

    // A file with no page that can be read is what it always was.
    bytes.truncate(8);
    let made = Desk::new().told(&What::Pdf, "a.tif", &bytes);
    assert_eq!(made, Err(NotMade::Broken));
}

#[test]
fn a_list_of_pages_without_an_end_ends() {
    let whole = scan(&[(RED, None), (GREEN, None), (BLUE, None)], false);
    let last = *links(&whole).last().expect("the last one");
    let first: [u8; 4] = whole[4..8].try_into().expect("four bytes");
    // It leads back to the first, and to where nothing is.
    for next in [first, u32::MAX.to_ne_bytes()] {
        let mut bytes = whole.clone();
        bytes[last..last + 4].copy_from_slice(&next);
        let made = Desk::new().told(&What::Pdf, "a.tif", &bytes);
        let (pdf, is_partial) = made.expect("it is made");
        assert_eq!((colors(pdf), is_partial), (vec![RED, GREEN, BLUE], true));
    }
}

#[test]
fn a_picture_of_a_scan_shows_its_first_page() {
    let one = scan(&[(RED, None)], false);
    let many = scan(&[(RED, None), (GREEN, None)], false);
    // A small one for lists of files may come before the page.
    let small = scan(&[(YELLOW, REDUCED), (RED, None)], false);
    for format in [JPG, PictureFormat::Png, PictureFormat::WebP] {
        for (bytes, lacks_some) in [(&one, false), (&many, true), (&small, false)] {
            let made = Desk::new().told(&to(format, None), "a.tif", bytes);
            let (made, is_partial) = made.expect("it is made");
            assert!(is_close(*shown(&made).get_pixel(30, 20), RED), "{format:?}");
            assert_eq!(is_partial, lacks_some, "{format:?}");
        }
    }
    let smaller = What::Smaller { at_most: None };
    let made = Desk::new().one(&smaller, "a.tif", &many);
    assert_eq!(made, Err(NotMade::NotSmaller));
    assert!(Desk::new().one(&smaller, "a.tif", &one).is_ok());
}

/// A layered file of 200 by 100 blue pixels with `small` for lists of files. When it is not `merged` it
/// says that it was saved without the picture that its layers make.
fn layered(merged: bool, small: &[u8]) -> Vec<u8> {
    let long = |number: usize| u32::try_from(number).expect("small").to_be_bytes();
    let mut notes = Vec::new();
    let version = [0, 0, 0, 1, u8::from(merged)];
    let small = [&long(1)[..], &[0; 24], small].concat();
    for (number, note) in [(1057_u16, &version[..]), (1036, &small)] {
        notes.extend(b"8BIM");
        notes.extend(number.to_be_bytes());
        notes.extend([0, 0]);
        notes.extend(long(note.len()));
        notes.extend(note);
        notes.resize(notes.len().next_multiple_of(2), 0);
    }
    let mut bytes = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    bytes.extend([long(100), long(200)].concat());
    // Eight bits, of red, green and blue.
    bytes.extend([0, 8, 0, 3]);
    bytes.extend(long(0));
    bytes.extend(long(notes.len()));
    bytes.extend(notes);
    bytes.extend(long(0));
    // One color after the other, as they are.
    bytes.extend([0, 0]);
    let values = if merged { [0, 0, 255] } else { [255; 3] };
    for value in values {
        bytes.resize(bytes.len() + 200 * 100, value);
    }
    bytes
}

#[test]
fn a_layered_file_is_not_made_of_its_small_picture() {
    let small = packed(quarters(80, 40), ImageFormat::Jpeg);
    for what in [to(JPG, None), to(PictureFormat::Png, Some(40)), What::Pdf] {
        let made = Desk::new().one(&what, "a.psd", &layered(false, &small));
        let made = made.map(|(name, _)| name);
        assert_eq!(made, Err(NotMade::Nothing), "{what:?}");
    }
    let (_, png) = Desk::new()
        .one(
            &to(PictureFormat::Png, None),
            "a.psd",
            &layered(true, &small),
        )
        .expect("it is made");
    let image = shown(&png);
    assert_eq!(
        (image.dimensions(), *image.get_pixel(9, 9)),
        ((200, 100), BLUE)
    );
    // The small one is all of a picture that is no larger.
    let small = packed(quarters(200, 100), ImageFormat::Jpeg);
    let (_, png) = Desk::new()
        .one(
            &to(PictureFormat::Png, None),
            "a.psd",
            &layered(false, &small),
        )
        .expect("it is made");
    assert!(are_quarters(&shown(&png), [RED, GREEN, BLUE, YELLOW]));
}

/// The pages of the PDF file in `bytes`: how large each is in points, and how it looks.
fn pages(bytes: Vec<u8>) -> Vec<((f32, f32), RgbaImage)> {
    use rf_preview::apart::Bounds;
    use rf_preview::pdf::Reader;
    let cancel = CancelToken::new();
    let opened = Reader::open(bytes.into(), None, Bounds::PAGES, &cancel);
    let (mut reader, opened) = opened.expect("a PDF file");
    let sizes = opened.sizes.iter().enumerate();
    sizes
        .map(|(index, size)| {
            let page = reader.page(index, 1.0, None, &cancel).expect("a page");
            let image = RgbaImage::from_raw(page.width, page.height, page.rgba);
            ((size.width, size.height), image.expect("a picture"))
        })
        .collect()
}

#[test]
fn pictures_become_one_pdf() {
    let desk = Desk::new();
    let clear = RgbaImage::from_fn(
        300,
        150,
        |x, _| {
            if x < 150 { BLUE } else { Rgba([0, 0, 0, 0]) }
        },
    );
    let large = image::imageops::resize(
        &quarters(4, 2),
        3000,
        1500,
        image::imageops::FilterType::Nearest,
    );
    let sources = [
        desk.put("첫째.png", &packed(quarters(300, 600), ImageFormat::Png)),
        desk.put("둘째.jpg", &packed(large, ImageFormat::Jpeg)),
        desk.put("셋째.webp", &packed(clear, ImageFormat::WebP)),
        desk.put(
            "넷째.svg",
            b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='20'>\
              <rect width='10' height='20' fill='blue'/></svg>",
        ),
    ];
    let mut told = Vec::new();
    let results = convert(
        &order(&What::Pdf, &sources),
        &desk.made(),
        &mut |progress| told.push(progress),
        &CancelToken::new(),
    );
    assert_eq!(results.len(), 4);
    let made = results[0].as_ref().expect("the file");
    assert!(results[1..].iter().all(|result| *result == Ok(Vec::new())));
    assert_eq!((made.len(), made[0].source), (1, 0));
    assert_eq!(made[0].name, OsStr::new("첫째.pdf"));
    // Each is told of, and it only goes forward.
    let places: Vec<usize> = told.iter().map(|progress| progress.source).collect();
    assert!((0..4).all(|source| places.contains(&source)), "{places:?}");
    assert!(told.windows(2).all(|two| two[0].done <= two[1].done));

    let pages = pages(fs::read(&made[0].path).expect("the file"));
    assert_eq!(pages.len(), 4);
    let near = |found: (f32, f32), wanted: (f32, f32)| {
        (found.0 - wanted.0).abs() < 0.1 && (found.1 - wanted.1).abs() < 0.1
    };
    // 150 pixels to an inch, and no more than an A4 page.
    assert!(near(pages[0].0, (144.0, 288.0)), "{:?}", pages[0].0);
    assert!(near(pages[1].0, (841.89, 420.945)), "{:?}", pages[1].0);
    assert!(near(pages[2].0, (144.0, 72.0)), "{:?}", pages[2].0);
    assert!(near(pages[3].0, (420.945, 841.89)), "{:?}", pages[3].0);
    for page in &pages[..2] {
        assert!(are_quarters(&page.1, [RED, GREEN, BLUE, YELLOW]));
    }
    let white = Rgba([255; 4]);
    assert!(are_quarters(&pages[2].1, [BLUE, white, BLUE, white]));
    assert!(are_quarters(&pages[3].1, [BLUE; 4]));
}

#[test]
fn a_turned_photo_is_put_into_a_pdf_as_it_is() {
    let image = DynamicImage::ImageRgba8(quarters(160, 96)).into_rgb8();
    for turn in 1..=8 {
        let desk = Desk::new();
        let mut source = photo(&image, Some(turn), None);
        // As some phones put a video after a photo.
        source.extend(vec![b'v'; 100_000]);
        let upright = rf_preview::read(
            &source,
            PictureKind::Jpeg,
            rf_preview::Limits::VIEWER,
            &CancelToken::new(),
        )
        .expect("a photo");
        let (name, bytes) = desk.one(&What::Pdf, "a.jpg", &source).expect("it is made");
        assert_eq!(name, "a.pdf");
        // Only the picture: not the video, nor where the photo was taken.
        assert!(bytes.len() < source.len() - 100_000 + 1500);
        assert!(!bytes.windows(7).any(|part| part == b"Model 7"));
        assert!(bytes.windows(9).any(|part| part == b"DCTDecode"));
        let pages = pages(bytes);
        let wanted = shown_as(&upright.pixels);
        let page = &pages[0].1;
        assert_eq!(
            page.width() > page.height(),
            wanted.width() > wanted.height()
        );
        let colors = [(1, 1), (3, 1), (1, 3), (3, 3)]
            .map(|(x, y)| *wanted.get_pixel(x * wanted.width() / 4, y * wanted.height() / 4));
        assert!(are_quarters(page, colors), "{turn}");
    }
}

fn shown_as(pixels: &rf_preview::Pixels) -> RgbaImage {
    RgbaImage::from_raw(pixels.width, pixels.height, pixels.rgba.clone()).expect("a picture")
}

#[test]
fn a_pdf_is_made_of_all_or_not_at_all() {
    let desk = Desk::new();
    let good = photo(&scene(64, 48), None, None);
    let sources = [
        desk.put("a.jpg", &good),
        desk.put("b.jpg", b"no picture"),
        desk.put("c.jpg", &good),
    ];
    let results = desk.make(&What::Pdf, &sources);
    let nothing = || Ok(Vec::new());
    // It is told of the one that is to blame.
    assert_eq!(results, [nothing(), Err(NotMade::Broken), nothing()]);
    assert_eq!(files_in(&desk.made()), 0);
}

#[test]
fn two_of_one_name_do_not_meet() {
    let desk = Desk::new();
    let sources = [
        desk.put("a.bmp", &packed(quarters(20, 20), ImageFormat::Bmp)),
        desk.put("a.gif", &packed(quarters(30, 30), ImageFormat::Gif)),
    ];
    let results = desk.make(&to(PictureFormat::Png, None), &sources);
    for (at, (result, side)) in results.iter().zip([20, 30]).enumerate() {
        let made = &result.as_ref().expect("it is made")[0];
        assert_eq!(
            (made.name.as_os_str(), made.source),
            (OsStr::new("a.png"), at)
        );
        let bytes = fs::read(&made.path).expect("a file");
        assert_eq!(shown(&bytes).width(), side);
    }
}

#[test]
fn it_stops_when_it_is_told_to() {
    let desk = Desk::new();
    let bytes = photo(&scene(64, 48), None, None);
    let sources: Vec<PathBuf> = (0..5)
        .map(|at| desk.put(&format!("{at}.jpg"), &bytes))
        .collect();
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let tell = &mut |progress: Progress| {
        if progress.source == 2 {
            stop.cancel();
        }
    };
    let what = to(PictureFormat::Png, None);
    let results = convert(&order(&what, &sources), &desk.made(), tell, &cancel);
    assert!(results[0].is_ok() && results[1].is_ok());
    assert_eq!(results[4], Err(NotMade::Cancelled));
    let made = results.iter().filter(|result| result.is_ok()).count();
    assert_eq!(files_in(&desk.made()), made);

    let cancel = CancelToken::new();
    cancel.cancel();
    let desk = Desk::new();
    let results = convert(
        &order(&What::Pdf, &sources),
        &desk.made(),
        &mut |_| {},
        &cancel,
    );
    assert!(
        results
            .iter()
            .all(|result| *result == Err(NotMade::Cancelled))
    );
    let begun = std::time::Instant::now();
    assert!(begun.elapsed() < Duration::from_secs(1));
}
