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

impl PictureKind {
    /// The kind of a file called `name`, by its extension; `None` when it is no picture. A dot file
    /// (`.png`) has no extension.
    pub fn of_name(name: &OsStr) -> Option<PictureKind> {
        let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "png" | "apng" => PictureKind::Png,
            "jpg" | "jpeg" | "jpe" | "jfif" => PictureKind::Jpeg,
            "gif" => PictureKind::Gif,
            "webp" => PictureKind::WebP,
            "bmp" | "dib" => PictureKind::Bmp,
            "ico" => PictureKind::Ico,
            "tif" | "tiff" => PictureKind::Tiff,
            "svg" | "svgz" => PictureKind::Svg,
            "psd" | "psb" => PictureKind::Psd,
            "heic" | "heif" | "hif" | "avif" | "jxl" | "dng" | "cr2" | "cr3" | "nef" | "arw"
            | "orf" | "rw2" | "raf" => PictureKind::System,
            _ => return None,
        })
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
