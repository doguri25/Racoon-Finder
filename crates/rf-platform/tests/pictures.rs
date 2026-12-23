//! The system's own codecs, asked for small pictures of four quarters that have to be turned.

use std::io::Write as _;

use rf_platform::pictures::{Bounds, SystemPicture, SystemPixels, read};

const HEIC: &[u8] = include_bytes!("../src/pictures/turned.heic");
const AVIF: &[u8] = include_bytes!("../src/pictures/turned.avif");

const ALL: Bounds = Bounds {
    side: 1_000,
    pixels: 1_000_000,
    shown: None,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quarter {
    Red,
    Green,
    Blue,
    White,
}
use Quarter::{Blue, Green, Red, White};

/// The quarters as the pictures store them, row by row.
const STORED: [Quarter; 4] = [Red, Green, Blue, White];

impl Quarter {
    fn rgb(self) -> [u8; 3] {
        match self {
            Red => [220, 30, 30],
            Green => [30, 180, 40],
            Blue => [30, 50, 210],
            White => [240, 240, 240],
        }
    }

    /// The quarter whose color `rgba` is about.
    fn of(rgba: &[u8]) -> Option<Quarter> {
        STORED.into_iter().find(|quarter| {
            rgba.iter()
                .zip(quarter.rgb())
                .all(|(is, was)| is.abs_diff(was) < 40)
        })
    }
}

/// The four quarters of `pixels` once they are turned, row by row, and the size they show at.
fn upright(pixels: &SystemPixels) -> ([Option<Quarter>; 4], (u32, u32)) {
    let (width, height) = (pixels.width as usize, pixels.height as usize);
    assert_eq!(pixels.rgba.len(), width * height * 4, "{pixels:?}");
    let quarters = [(false, false), (true, false), (false, true), (true, true)].map(|(x, y)| {
        // Where the quarter at `x`, `y` is stored.
        let (x, y) = match pixels.turn {
            1 => (x, y),
            5 => (y, x),
            6 => (y, !x),
            turn => panic!("a turn no picture here has: {turn}"),
        };
        let place = |far: bool, side: usize| if far { side * 3 / 4 } else { side / 4 };
        let at = (place(y, height) * width + place(x, width)) * 4;
        assert_eq!(pixels.rgba[at + 3], 255);
        Quarter::of(&pixels.rgba[at..at + 3])
    });
    let (width, height) = pixels.whole;
    let size = if pixels.turn > 4 {
        (height, width)
    } else {
        (width, height)
    };
    (quarters, size)
}

/// A TIFF of the quarters, `width` × `height`, not packed, with the turn `turn`.
fn tiff(width: u16, height: u16, turn: u16) -> Vec<u8> {
    let (w, h) = (usize::from(width), usize::from(height));
    let mut pixels = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let quarter = STORED[usize::from(y >= h / 2) * 2 + usize::from(x >= w / 2)];
            pixels.extend_from_slice(&quarter.rgb());
        }
    }
    let length = u32::try_from(pixels.len()).unwrap();
    // Tag, type (3 a short, 4 a long), count, value.
    let entries: [(u16, u16, u32, u32); 10] = [
        (256, 3, 1, width.into()),
        (257, 3, 1, height.into()),
        (258, 3, 3, 134),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (273, 4, 1, 140),
        (274, 3, 1, turn.into()),
        (277, 3, 1, 3),
        (278, 3, 1, height.into()),
        (279, 4, 1, length),
    ];
    let mut file = b"II*\0\x08\0\0\0\x0a\0".to_vec();
    for (tag, kind, count, value) in entries {
        file.extend_from_slice(&tag.to_le_bytes());
        file.extend_from_slice(&kind.to_le_bytes());
        file.extend_from_slice(&count.to_le_bytes());
        file.extend_from_slice(&value.to_le_bytes());
    }
    file.extend_from_slice(&[0; 4]);
    assert_eq!(file.len(), 134);
    file.extend_from_slice(&[8, 0, 8, 0, 8, 0]);
    file.extend_from_slice(&pixels);
    file
}

/// Whether the system has codecs at all, and so one for a TIFF.
const CODECS: bool = cfg!(any(windows, target_os = "macos"));

fn made(picture: SystemPicture) -> SystemPixels {
    match picture {
        SystemPicture::Made(pixels) => pixels,
        refused => panic!("{refused:?}"),
    }
}

#[test]
fn a_turned_picture_comes_with_its_turn() {
    if !CODECS {
        return;
    }
    let plain = made(read(&tiff(64, 48, 1), ALL));
    assert_eq!(upright(&plain), (STORED.map(Some), (64, 48)));
    let turned = made(read(&tiff(64, 48, 6), ALL));
    assert_eq!(
        upright(&turned),
        ([Blue, Red, White, Green].map(Some), (48, 64))
    );
}

#[test]
fn fewer_pixels_come_when_fewer_are_asked_for() {
    if !CODECS {
        return;
    }
    let small = Bounds {
        shown: Some(16),
        ..ALL
    };
    let pixels = made(read(&tiff(64, 48, 1), small));
    assert_eq!((pixels.width, pixels.height), (16, 12));
    assert_eq!(upright(&pixels), (STORED.map(Some), (64, 48)));
    let larger = Bounds {
        shown: Some(500),
        ..ALL
    };
    let pixels = made(read(&tiff(64, 48, 1), larger));
    assert_eq!((pixels.width, pixels.height), (64, 48));
}

#[test]
fn a_picture_past_the_bounds_is_too_large() {
    if !CODECS {
        return;
    }
    let photo = tiff(64, 48, 1);
    for (side, pixels) in [(63, 1_000_000), (1_000, 64 * 48 - 1)] {
        let bounds = Bounds {
            side,
            pixels,
            shown: Some(16),
        };
        assert_eq!(read(&photo, bounds), SystemPicture::TooLarge);
    }
}

/// macOS reads both always. A Windows without the extensions of the Microsoft Store says that it has
/// no codec; which it was shows in the test's output, that of CI too.
#[test]
fn heic_and_avif_show_upright_or_have_no_codec() {
    for (name, bytes, quarters) in [
        ("heic", HEIC, [Blue, Red, White, Green]),
        ("avif", AVIF, [Red, Blue, Green, White]),
    ] {
        let picture = read(bytes, ALL);
        // Not `eprintln!`, which a test that passes keeps to itself.
        let _ = writeln!(std::io::stderr(), "{name}: {picture:?}");
        match picture {
            SystemPicture::Made(pixels) => {
                assert_eq!(upright(&pixels), (quarters.map(Some), (64, 128)), "{name}");
            }
            SystemPicture::NoCodec if !cfg!(target_os = "macos") => {}
            refused => panic!("{name}: {refused:?}"),
        }
    }
}

#[test]
fn what_is_no_such_picture_is_broken() {
    for bytes in [
        &b""[..],
        b"hello, world",
        b"\x89PNG\r\n\x1a\n",
        b"\0\0\0\x18ftyp",
    ] {
        assert_eq!(read(bytes, ALL), SystemPicture::Broken);
    }
}

/// Cut short anywhere, a picture gives no pixels or some, and never takes the program down.
#[test]
fn a_picture_cut_short_does_no_harm() {
    let photo = tiff(64, 48, 6);
    for whole in [HEIC, AVIF, &photo] {
        for length in (0..whole.len()).step_by(whole.len() / 40) {
            if let SystemPicture::Made(pixels) = read(&whole[..length], ALL) {
                assert_eq!(
                    pixels.rgba.len(),
                    pixels.width as usize * pixels.height as usize * 4
                );
            }
        }
    }
}

#[test]
fn elsewhere_there_is_no_codec() {
    if CODECS {
        return;
    }
    for bytes in [HEIC, AVIF, &tiff(64, 48, 1)] {
        assert_eq!(read(bytes, ALL), SystemPicture::NoCodec);
    }
}
