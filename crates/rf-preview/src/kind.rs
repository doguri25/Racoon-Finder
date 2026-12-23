//! The kinds of pictures, by a file's name and by its first bytes.

use std::ffi::OsStr;
use std::path::Path;

use image::ImageFormat;

/// What reads a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureKind {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Ico,
    Tiff,
    /// A drawing, `svg` or `svgz`.
    Svg,
    /// A layered picture, of which the merged one shows.
    Psd,
    /// One that a codec of the system reads: HEIF, AVIF, JPEG XL and the raw files of cameras.
    System,
}

/// The extensions of pictures, and what reads each.
const KINDS: [(&str, PictureKind); 30] = [
    ("jpg", PictureKind::Jpeg),
    ("jpeg", PictureKind::Jpeg),
    ("jpe", PictureKind::Jpeg),
    ("jfif", PictureKind::Jpeg),
    ("png", PictureKind::Png),
    ("apng", PictureKind::Png),
    ("gif", PictureKind::Gif),
    ("webp", PictureKind::WebP),
    ("bmp", PictureKind::Bmp),
    ("dib", PictureKind::Bmp),
    ("ico", PictureKind::Ico),
    ("tif", PictureKind::Tiff),
    ("tiff", PictureKind::Tiff),
    ("svg", PictureKind::Svg),
    ("svgz", PictureKind::Svg),
    ("psd", PictureKind::Psd),
    ("psb", PictureKind::Psd),
    ("heic", PictureKind::System),
    ("heif", PictureKind::System),
    ("hif", PictureKind::System),
    ("avif", PictureKind::System),
    ("jxl", PictureKind::System),
    ("dng", PictureKind::System),
    ("cr2", PictureKind::System),
    ("cr3", PictureKind::System),
    ("nef", PictureKind::System),
    ("arw", PictureKind::System),
    ("orf", PictureKind::System),
    ("rw2", PictureKind::System),
    ("raf", PictureKind::System),
];

impl PictureKind {
    /// Every extension of a picture, in lower case.
    pub const EXTENSIONS: [&'static str; KINDS.len()] = {
        let mut extensions = [""; KINDS.len()];
        let mut at = 0;
        while at < KINDS.len() {
            extensions[at] = KINDS[at].0;
            at += 1;
        }
        extensions
    };

    /// The kind of a file called `name`, by its extension; `None` when it is no picture. A dot file
    /// (`.png`) has no extension.
    pub fn of_name(name: &OsStr) -> Option<PictureKind> {
        let extension = Path::new(name).extension()?;
        KINDS
            .iter()
            .find(|(known, _)| extension.eq_ignore_ascii_case(known))
            .map(|(_, kind)| *kind)
    }

    /// Whether a picture of this kind can be an animation ([`motion`](crate::motion)).
    pub fn may_move(self) -> bool {
        matches!(
            self,
            PictureKind::Gif | PictureKind::Png | PictureKind::WebP
        )
    }

    /// The kind of a file that begins with `bytes` and is called one of `self`: its first bytes
    /// count more than its name (a photo sent as `IMG_1.HEIC` is often a JPEG). The raw files of
    /// many cameras begin as a TIFF does and hold a small preview in it, so they stay what their
    /// name says.
    pub(crate) fn inside(self, bytes: &[u8]) -> PictureKind {
        if bytes.starts_with(b"8BPS") {
            return PictureKind::Psd;
        }
        if is_heif(bytes) {
            return PictureKind::System;
        }
        match image::guess_format(bytes)
            .ok()
            .and_then(PictureKind::of_format)
        {
            Some(PictureKind::Tiff) if self == PictureKind::System => self,
            Some(found) => found,
            None => self,
        }
    }

    fn of_format(format: ImageFormat) -> Option<PictureKind> {
        Some(match format {
            ImageFormat::Png => PictureKind::Png,
            ImageFormat::Jpeg => PictureKind::Jpeg,
            ImageFormat::Gif => PictureKind::Gif,
            ImageFormat::WebP => PictureKind::WebP,
            ImageFormat::Bmp => PictureKind::Bmp,
            ImageFormat::Ico => PictureKind::Ico,
            ImageFormat::Tiff => PictureKind::Tiff,
            _ => return None,
        })
    }

    /// The `image` crate's format of the kind, when that crate reads it.
    pub(crate) fn format(self) -> Option<ImageFormat> {
        Some(match self {
            PictureKind::Png => ImageFormat::Png,
            PictureKind::Jpeg => ImageFormat::Jpeg,
            PictureKind::Gif => ImageFormat::Gif,
            PictureKind::WebP => ImageFormat::WebP,
            PictureKind::Bmp => ImageFormat::Bmp,
            PictureKind::Ico => ImageFormat::Ico,
            PictureKind::Tiff => ImageFormat::Tiff,
            PictureKind::Svg | PictureKind::Psd | PictureKind::System => return None,
        })
    }
}

/// Whether `bytes` begin as an ISO media file of a still picture does (HEIF, HEIC, AVIF, CR3).
fn is_heif(bytes: &[u8]) -> bool {
    const BRANDS: [&[u8]; 9] = [
        b"heic", b"heix", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis", b"crx ",
    ];
    bytes.get(4..8) == Some(b"ftyp")
        && bytes
            .get(8..12)
            .is_some_and(|brand| BRANDS.contains(&brand))
}
