//! Pictures that only a codec of the system reads (PRD VIEW-03): HEIF and HEIC, AVIF, JPEG XL and
//! the raw files of cameras.
//!
//! - **Windows:** the Windows Imaging Component. A PC without the HEIF, HEVC or AV1 extension of the
//!   Microsoft Store has no codec for those ([`SystemPicture::NoCodec`]).
//! - **macOS:** Image I/O, which reads all of them.
//! - **Elsewhere** (Linux, which is for development): always [`SystemPicture::NoCodec`].
//!
//! [`read`] blocks: call it on a worker thread. The size a file declares is looked at before its
//! pixels are asked for.

use std::fmt;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;
use crate::thumbs::fit_within;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(windows)]
mod windows;

/// The pixels a codec of the system gave: `width` × `height` of straight (not premultiplied) RGBA,
/// 4 bytes each, row by row from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct SystemPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The size of the whole picture, of which fewer pixels may have been asked for; before the
    /// turn, as `width` and `height` are.
    pub whole: (u32, u32),
    /// How the pixels have to be turned to show them, as Exif numbers it (1 to 8). 1 when they are
    /// upright already.
    pub turn: u8,
}

impl fmt::Debug for SystemPixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemPixels")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("whole", &self.whole)
            .field("turn", &self.turn)
            .finish_non_exhaustive()
    }
}

/// What the system made of a picture's bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemPicture {
    Made(SystemPixels),
    /// The bytes begin as such a picture does, and the system has no codec for it.
    NoCodec,
    /// The size it declares is past what was allowed.
    TooLarge,
    /// It is damaged, or no such picture at all.
    Broken,
}

/// How much of a picture is wanted, and how large a one may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The longest side a picture may have.
    pub side: u32,
    /// The most pixels it may have.
    pub pixels: u64,
    /// The long side the pixels are made smaller to, when the picture is larger; `None` for all of
    /// them.
    pub shown: Option<u32>,
}

#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(
        dead_code,
        reason = "used where the system has codecs; tested on every OS"
    )
)]
impl Bounds {
    /// Whether a picture of `width` × `height` may be read. Its pixels, 4 bytes each, are counted
    /// in 32 bits by Windows, so there are never more than that.
    fn hold(self, width: u32, height: u32) -> bool {
        let pixels = u64::from(width) * u64::from(height);
        width.max(height) <= self.side && pixels <= self.pixels.min(u64::from(u32::MAX) / 4)
    }

    /// The size the pixels of a `width` × `height` picture are asked for in.
    fn size(self, width: u32, height: u32) -> (u32, u32) {
        self.shown.map_or((width, height), |side| {
            fit_within(width, height, side.max(1))
        })
    }
}

/// Reads the picture `bytes` hold with a codec of the system, within `bounds`.
pub fn read(bytes: &[u8], bounds: Bounds) -> SystemPicture {
    // Windows answers "no codec" for rubbish as well: what does not begin as such a picture is not
    // shown to it.
    match Start::of(bytes) {
        Some(start) => imp::read(bytes, start, bounds),
        None => SystemPicture::Broken,
    }
}

/// [`read`] for a TIFF that keeps its pixels in a way this app does not read itself. A camera's raw
/// file begins the same, and its codec gives it turned already where the one for a TIFF does not.
pub fn read_tiff(bytes: &[u8], bounds: Bounds) -> SystemPicture {
    match Start::of(bytes) {
        Some(Start::Raw) => imp::read(bytes, Start::Tiff, bounds),
        _ => SystemPicture::Broken,
    }
}

/// What `read` makes of a picture, when "broken" may be the codec's fault and not the picture's:
/// Windows' codec for HEVC, on the same PC, at times reads nothing (seen in CI on Windows on ARM),
/// and not always with an error that says so. `codec_reads` says whether the codec reads a picture
/// that is known to be whole. If it does not, there is no codec to ask now; if it does, the picture
/// is read once more.
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "only a codec of Windows comes and goes; tested on every OS"
    )
)]
fn surely(read: impl Fn() -> SystemPicture, codec_reads: impl FnOnce() -> bool) -> SystemPicture {
    match read() {
        SystemPicture::Broken if codec_reads() => read(),
        SystemPicture::Broken => SystemPicture::NoCodec,
        picture => picture,
    }
}

/// What a file that a codec of the system reads begins as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// HEIF with pictures packed by HEVC (HEIC), or one that does not say with what.
    Heif,
    /// HEIF with pictures packed by AV1.
    Avif,
    JpegXl,
    /// The raw file of a camera. Many begin as a TIFF does.
    Raw,
    /// A plain TIFF, known by its name.
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "only Windows does not turn it itself")
    )]
    Tiff,
}

impl Start {
    fn of(bytes: &[u8]) -> Option<Start> {
        const RAW: [&[u8]; 7] = [
            b"II*\0",
            b"MM\0*",
            b"IIU\0",
            b"IIRO",
            b"IIRS",
            b"MMOR",
            b"FUJIFILMCCD-RAW",
        ];
        const JPEG_XL: [&[u8]; 2] = [b"\xff\x0a", b"\0\0\0\x0cJXL \r\n\x87\n"];
        if bytes.get(4..8) == Some(b"ftyp") {
            return match bytes.get(8..12)? {
                b"avif" | b"avis" => Some(Start::Avif),
                b"crx " => Some(Start::Raw),
                _ => Some(Start::Heif),
            };
        }
        let begins = |starts: &[&[u8]]| starts.iter().any(|start| bytes.starts_with(start));
        if begins(&JPEG_XL) {
            Some(Start::JpegXl)
        } else {
            begins(&RAW).then_some(Start::Raw)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::slice;

    use super::*;

    #[test]
    fn a_picture_is_known_by_its_first_bytes() {
        for (bytes, start) in [
            (&b"\0\0\0\x18ftypheic\0\0"[..], Some(Start::Heif)),
            (b"\0\0\0\x18ftypmif1\0\0", Some(Start::Heif)),
            (b"\0\0\0\x18ftypavif\0\0", Some(Start::Avif)),
            (b"\0\0\0\x18ftypcrx \0\0", Some(Start::Raw)),
            (b"\xff\x0a\0\0", Some(Start::JpegXl)),
            (b"\0\0\0\x0cJXL \r\n\x87\n", Some(Start::JpegXl)),
            (b"II*\0\x08\0", Some(Start::Raw)),
            (b"MM\0*\0\0", Some(Start::Raw)),
            (b"FUJIFILMCCD-RAW 0201", Some(Start::Raw)),
            (b"\0\0\0\x18ftyp", None),
            (b"II", None),
            (b"hello", None),
            (b"", None),
        ] {
            assert_eq!(Start::of(bytes), start, "{bytes:?}");
        }
    }

    /// What [`surely`] says when the picture reads as `answers`, one after another, and how often it
    /// was read and the codec was tried.
    fn said(answers: &[SystemPicture], codec: bool) -> (SystemPicture, usize, usize) {
        let (reads, tries) = (Cell::new(0), Cell::new(0));
        let said = surely(
            || {
                let answer = answers[reads.get()].clone();
                reads.set(reads.get() + 1);
                answer
            },
            || {
                tries.set(tries.get() + 1);
                codec
            },
        );
        (said, reads.get(), tries.get())
    }

    #[test]
    fn a_codec_that_does_not_answer_makes_no_picture_a_broken_one() {
        use SystemPicture::{Broken, Made, NoCodec, TooLarge};
        let made = Made(SystemPixels {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
            whole: (1, 1),
            turn: 1,
        });
        // The codec reads nothing at all.
        assert_eq!(said(&[Broken], false), (NoCodec, 1, 1));
        // It was away for a moment.
        assert_eq!(said(&[Broken, made.clone()], true), (made.clone(), 2, 1));
        // It is the picture, which is not read for ever.
        assert_eq!(said(&[Broken, Broken], true), (Broken, 2, 1));
        // Nothing else is asked about.
        for answer in [made, NoCodec, TooLarge] {
            assert_eq!(said(slice::from_ref(&answer), false), (answer, 1, 0));
        }
    }

    #[test]
    fn bounds_are_kept_on_both_counts() {
        let bounds = Bounds {
            side: 100,
            pixels: 5_000,
            shown: None,
        };
        assert!(bounds.hold(100, 50));
        assert!(!bounds.hold(101, 1));
        assert!(!bounds.hold(1, 101));
        assert!(!bounds.hold(100, 51));
        let endless = Bounds {
            side: u32::MAX,
            pixels: u64::MAX,
            shown: Some(10),
        };
        // 4 GB of pixels cannot be counted in 32 bits.
        assert!(endless.hold(32_768, 32_767));
        assert!(!endless.hold(32_768, 32_768));
        assert!(!endless.hold(u32::MAX, u32::MAX));
        assert_eq!(bounds.size(80, 40), (80, 40));
        assert_eq!(endless.size(80, 40), (10, 5));
        assert_eq!(endless.size(8, 4), (8, 4));
    }
}
