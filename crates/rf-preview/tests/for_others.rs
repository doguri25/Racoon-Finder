//! What a picture gives that another is made of: as many pixels of a drawing as are asked for, what its
//! colors are measured by, and what the camera wrote.

use image::codecs::jpeg::JpegEncoder;
use image::{ImageEncoder as _, Rgb, RgbImage};
use rf_preview::{Limits, PictureKind, Profile, camera_block, draw, profile, read};
use rf_vfs::CancelToken;

const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'>\
    <rect width='50' height='50' fill='red'/></svg>";

fn photo(block: Option<&[u8]>, icc: Option<&[u8]>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 90);
    if let Some(block) = block {
        encoder.set_exif_metadata(block.to_vec()).expect("a block");
    }
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc.to_vec()).expect("a profile");
    }
    let image = RgbImage::from_pixel(16, 8, Rgb([9, 9, 9]));
    encoder.encode_image(&image).expect("a photo");
    bytes
}

#[test]
fn a_drawing_gets_the_pixels_that_are_asked_for() {
    let cancel = CancelToken::new();
    for (sides, size) in [
        ((2000, 8000), (2000, 1000)),
        ((10, 200), (100, 50)),
        ((10, 50), (50, 25)),
        ((300, 200), (200, 100)),
    ] {
        let drawn = draw(SVG, PictureKind::Svg, Limits::VIEWER, sides, &cancel);
        let drawn = drawn.expect("a drawing");
        assert_eq!((drawn.pixels.width, drawn.pixels.height), size);
        assert_eq!((drawn.width, drawn.height), (100, 50));
        assert_eq!(drawn.pixels.rgba[..4], [255, 0, 0, 255]);
    }
    // One that is only called a drawing.
    let photo = photo(None, None);
    let found = draw(&photo, PictureKind::Svg, Limits::VIEWER, (99, 99), &cancel);
    let wanted = read(&photo, PictureKind::Jpeg, Limits::VIEWER, &cancel);
    assert!(wanted.is_ok());
    assert_eq!(found, wanted);
}

#[test]
fn a_photo_gives_its_profile_and_its_block() {
    let block = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
    // Longer than one part of a JPEG.
    let icc: Vec<u8> = (0..100_000_u32).map(|at| at.to_le_bytes()[0]).collect();
    let bytes = photo(Some(block), Some(&icc));
    let kind = PictureKind::Jpeg;
    assert_eq!(
        profile(&bytes, kind, Limits::VIEWER),
        Some(Profile::Icc(icc))
    );
    assert_eq!(camera_block(&bytes, kind).as_deref(), Some(&block[..]));

    let plain = photo(None, None);
    assert_eq!(profile(&plain, kind, Limits::VIEWER), None);
    assert_eq!(camera_block(&plain, kind), None);
    assert_eq!(camera_block(SVG, PictureKind::Svg), None);
    assert_eq!(camera_block(b"", kind), None);
}
