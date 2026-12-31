//! Files made smaller.

use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::{ExtendedColorType, ImageDecoder as _};

use super::*;

/// The grain of a photo: colours that change slowly, with noise on them.
fn photo(width: u32, height: u32) -> Vec<u8> {
    let mut noise = 1_u32;
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let grain = noise >> 16 & 15;
            let part =
                |value: u32| u8::try_from(value * 200 / width.max(height) + grain).unwrap_or(255);
            pixels.extend([part(x), part(y), part(u32::midpoint(x, y))]);
        }
    }
    pixels
}

fn jpeg(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut file = Vec::new();
    let colour = ExtendedColorType::Rgb8;
    let made = JpegEncoder::new_with_quality(&mut file, 98).encode(pixels, width, height, colour);
    made.expect("a picture");
    file
}

fn picture(make: &mut Make, width: u32, height: u32, more: &str, data: &[u8]) -> usize {
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 {more}"
    );
    make.stream(&dict, data)
}

/// A page all of which the picture `number` covers.
fn cover(make: &mut Make, number: usize) {
    let of = format!("/XObject << /P {number} 0 R >>");
    make.page("600 0 0 800 0 0 cm /P Do", &of, "");
}

/// The picture of the page `index`.
fn picture_of(document: &Document, index: usize) -> &lopdf::Stream {
    let page = document.get_dictionary(leaves(document)[index]);
    let picture = at(
        document,
        page.expect("a page"),
        &["Resources", "XObject", "P"],
    );
    picture.as_stream().expect("a picture")
}

/// A scan of two pages: a JPEG, and the same pixels as they are.
fn scan(width: u32, height: u32) -> Vec<u8> {
    let pixels = photo(width, height);
    let mut make = Make::new();
    let colour = "/ColorSpace /DeviceRGB";
    let one = jpeg(&pixels, width, height);
    let one = picture(
        &mut make,
        width,
        height,
        &format!("{colour} /Filter /DCTDecode"),
        &one,
    );
    let two = picture(&mut make, width, height, colour, &pixels);
    cover(&mut make, one);
    cover(&mut make, two);
    make.done().to_vec()
}

fn smaller(file: &[u8], at_most: Option<u64>) -> Result<Vec<u8>, NotMade> {
    let made = ask(&What::Smaller { at_most }, &[("a.pdf", file)], None)?;
    assert_eq!(made.names(), ["a_smaller.pdf"]);
    let small = made.only();
    assert!(small.len() < file.len());
    assert!(small.len() as u64 <= at_most.unwrap_or(u64::MAX));
    Ok(small)
}

#[test]
fn a_scan_gets_as_small_as_it_is_asked() {
    let scan = scan(900, 1200);
    let mut before = usize::MAX;
    for at_most in [360_000, 120_000, 60_000] {
        let small = smaller(&scan, Some(at_most)).expect("it gets so small");
        assert!(small.len() < before);
        before = small.len();
        let document = rf_preview::pdf::read(Arc::new(small), None).expect("it opens");
        // It looks as it did.
        for page in 0..2 {
            let pixels = document
                .painter()
                .page(page, 0.25, None)
                .expect("it is drawn");
            let (across, down) = (pixels.width as usize, pixels.height as usize);
            let pixel = |x: usize, y: usize| &pixels.rgba[(y * across + x) * 4..][..3];
            let [near, far] = [pixel(3, 3), pixel(across - 4, down - 4)];
            assert!(near.iter().all(|part| *part < 30), "{near:?}");
            assert!(far[0] > 130 && far[1] > 180, "{far:?}");
        }
    }
    // It cannot get so small, and it is so small already.
    for at_most in [2_000, scan.len() as u64] {
        let why = smaller(&scan, Some(at_most)).err();
        assert_eq!(why, Some(NotMade::NotSmaller));
    }
}

#[test]
fn without_a_size_a_scan_stays_sharp() {
    let small = loaded(&smaller(&scan(1500, 2000), None).expect("it gets smaller"));
    for page in 0..2 {
        let picture = picture_of(&small, page);
        assert_eq!(picture.filters().expect("filters"), [b"DCTDecode"]);
        let read = JpegDecoder::new(std::io::Cursor::new(&picture.content));
        let (width, height) = read.expect("a picture").dimensions();
        let says = |key: &[u8]| {
            picture
                .dict
                .get(key)
                .and_then(Object::as_i64)
                .expect("a number")
        };
        assert_eq!(
            (says(b"Width"), says(b"Height")),
            (width.into(), height.into())
        );
        assert!(width >= 1200, "{width}");
    }
}

#[test]
fn the_pages_are_not_blurred_when_packing_does_it() {
    let (width, height) = (600, 800);
    let mut make = Make::new();
    let flat: Vec<u8> = [90, 120, 200].repeat(600 * 800);
    let one = picture(&mut make, width, height, "/ColorSpace /DeviceRGB", &flat);
    cover(&mut make, one);
    let small = loaded(&smaller(&make.done(), Some(100_000)).expect("it gets so small"));
    let picture = picture_of(&small, 0);
    assert_eq!(picture.decompressed_content().expect("its pixels"), flat);
}

#[test]
fn what_shows_through_stays_so() {
    let (width, height) = (800, 1000);
    let mut make = Make::new();
    let mask: Vec<u8> = (0..width * height).map(|at| (at * 7 % 251) as u8).collect();
    let mask = picture(&mut make, width, height, "/ColorSpace /DeviceGray", &mask);
    let pixels = photo(width, height);
    let more = format!("/ColorSpace /DeviceRGB /SMask {mask} 0 R");
    let one = picture(&mut make, width, height, &more, &pixels);
    cover(&mut make, one);
    let file = make.done();
    let small = loaded(&smaller(&file, Some(1_000_000)).expect("it gets so small"));
    let picture = picture_of(&small, 0);
    assert_eq!(picture.filters().expect("filters"), [b"DCTDecode"]);
    let mask = at(&small, &picture.dict, &["SMask"]).as_stream();
    let mask = mask.expect("the mask").decompressed_content();
    let before = loaded(&file);
    let was = at(&before, &picture_of(&before, 0).dict, &["SMask"]).as_stream();
    assert_eq!(mask.expect("it opens"), was.expect("the mask").content);
}

#[test]
fn pictures_of_kinds_it_does_not_know_stay_as_they_are() {
    // A JPEG for print says that it has four colours.
    let mut print = jpeg(&photo(400, 400), 400, 400);
    let start = print
        .windows(2)
        .position(|at| at == [0xff, 0xc0])
        .expect("its start");
    print[start + 9] = 4;
    let grain = photo(300, 400);
    let bits: Vec<u8> = grain.iter().map(|part| part.wrapping_mul(37)).collect();
    let rgb = "/ColorSpace /DeviceRGB";
    let kinds = [
        (
            "/ColorSpace /DeviceCMYK /Filter /DCTDecode".to_owned(),
            &print,
        ),
        (format!("{rgb} /Filter /DCTDecode"), &print),
        ("/ColorSpace /DeviceCMYK".to_owned(), &grain),
        (format!("{rgb} /Decode [1 0 1 0 1 0]"), &grain),
        (format!("{rgb} /Mask [0 9 0 9 0 9]"), &grain),
        (
            "/ColorSpace [/Indexed /DeviceRGB 1 <000000FFFFFF>]".to_owned(),
            &grain,
        ),
        (format!("{rgb} /SMaskInData 1 /Filter /JPXDecode"), &bits),
        ("/ImageMask true".to_owned(), &bits),
        // Too few pixels.
        (rgb.to_owned(), &bits[..999].to_vec()),
    ]
    .map(|(more, data)| (more, data.clone()));
    let mut make = Make::new();
    let scan = photo(1500, 1000);
    let scan = picture(&mut make, 1500, 1000, rgb, &scan);
    cover(&mut make, scan);
    for (more, data) in &kinds {
        let number = picture(&mut make, 300, 400, more, data);
        cover(&mut make, number);
    }
    let file = make.done();
    let small = loaded(&smaller(&file, Some(2_500_000)).expect("it gets so small"));
    let filters = picture_of(&small, 0).filters();
    assert_eq!(filters.expect("filters"), [b"DCTDecode"]);
    for (index, (more, data)) in kinds.iter().enumerate() {
        let picture = picture_of(&small, index + 1);
        let filters = picture.filters().unwrap_or_default();
        let same = if filters == [b"FlateDecode"] {
            picture.decompressed_content().expect("it opens")
        } else {
            picture.content.clone()
        };
        assert!(same == *data, "{more}");
    }
}

#[test]
fn what_nothing_needs_is_left_out() {
    let mut make = Make::new();
    let (font, write) = make.font("word", false);
    let text = format!("BT /F 10 Tf 50 700 Td {} Tj ET", write("word"));
    make.page(&text, &format!("/Font << /F {font} 0 R >>"), "");
    make.stream("", &photo(200, 200));
    let file = make.done();
    let small = smaller(&file, None).expect("it gets smaller");
    assert!(small.len() < 5_000, "{}", small.len());
    assert_eq!(said(&small, None), ["word"]);
    // There is no more to it.
    let again = smaller(&small, None).err();
    assert_eq!(again, Some(NotMade::NotSmaller));
}

#[test]
fn a_locked_file_gets_smaller_and_stays_locked() {
    let locked = made(&What::Locked, &[("a.pdf", &scan(900, 1200))], Some("a")).only();
    let what = What::Smaller {
        at_most: Some(500_000),
    };
    let why = ask(&what, &[("a.pdf", &locked)], None).err();
    assert_eq!(why, Some(NotMade::Password));
    let small = made(&what, &[("a.pdf", &locked)], Some("a")).only();
    assert!(small.len() <= 500_000);
    let open = |key| rf_preview::pdf::read(Arc::new(small.clone()), key);
    assert!(open(None).is_err());
    assert_eq!(
        open(Some(&password("a"))).expect("it opens").pages().len(),
        2
    );
}
