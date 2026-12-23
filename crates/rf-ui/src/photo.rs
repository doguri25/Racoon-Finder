//! What a worker reads of a photo for the photo viewer (VIEW-04): its pixels at several sizes,
//! the frames of an animation, and what the camera wrote ([`read_photo`]).
//!
//! Reading takes a while (a photo of 50 megapixels most of a second), so the UI thread never does:
//! [`PhotoReader`](crate::controller::PhotoReader) has a thread for it, and stops what is not
//! wanted any more. The pixels are handed over in the buffers the window shows, so the UI thread
//! copies nothing.

use std::io::{Seek, SeekFrom};

use rf_core::{Attributes, VPath};
use rf_preview::{Limits, PictureKind, Refused};
use rf_vfs::{CancelToken, Provider, Vfs};
use slint::SharedPixelBuffer;

use crate::loader::is_locked;
use crate::state::photo::{Loaded, NoPhoto, Pixels, Read};

/// The most pixels an image that shows has on a side: what every graphics card takes.
pub const LARGEST_SIDE: u32 = 8192;
/// The memory the frames of an animation take at most; a longer one shows its first frame.
pub const MOTION_BYTES: u64 = 256 * 1024 * 1024;

/// Reads the photo `path` within [`Limits::VIEWER`]; `None` once `cancel` stopped it. Blocks.
///
/// A file stored online only is not opened: that would download it.
pub fn read_photo(path: &VPath, vfs: &Vfs, cancel: &CancelToken) -> Option<Read> {
    if cancel.is_cancelled() {
        return None;
    }
    let kind = path.file_name().and_then(PictureKind::of_name);
    let (Some(kind), Ok(provider)) = (kind, vfs.provider(path)) else {
        return Some(Err(NoPhoto::Unavailable));
    };
    match bytes_of(provider.as_ref(), path, cancel) {
        Ok(bytes) => decode(&bytes, kind, cancel),
        Err(_) if cancel.is_cancelled() => None,
        Err(why) => Some(Err(why)),
    }
}

/// The bytes of the file `path`.
fn bytes_of(
    provider: &dyn Provider,
    path: &VPath,
    cancel: &CancelToken,
) -> Result<Vec<u8>, NoPhoto> {
    let online_only = provider
        .stat(path)
        .is_ok_and(|entry| entry.attributes.contains(Attributes::OFFLINE));
    if online_only {
        return Err(NoPhoto::OnlineOnly);
    }
    // In an archive the file may come after much that is unpacked first: that stops with `cancel`.
    let _reading = provider.reading(&[path], false, cancel);
    let mut stream = provider.open_read(path).map_err(|error| {
        if is_locked(error.kind()) {
            NoPhoto::Locked
        } else {
            NoPhoto::Unavailable
        }
    })?;
    // What is read could be less than the file says it has: nothing is read of one too large.
    let length = stream
        .seek(SeekFrom::End(0))
        .and_then(|length| stream.rewind().map(|()| length))
        .map_err(|_| NoPhoto::Unavailable)?;
    if length > Limits::VIEWER.file {
        return Err(NoPhoto::TooLarge);
    }
    rf_preview::load(&mut stream, Limits::VIEWER, cancel)
        .map_err(|_| NoPhoto::Unavailable)?
        .map_err(refusal)
}

/// Why a photo that was `refused` does not show.
fn refusal(refused: Refused) -> NoPhoto {
    match refused {
        Refused::TooLarge => NoPhoto::TooLarge,
        Refused::NoCodec => NoPhoto::NoCodec,
        Refused::Broken | Refused::Stopped => NoPhoto::Unavailable,
    }
}

/// The photo `bytes` hold, called one of `kind`; `None` once `cancel` stopped it.
fn decode(bytes: &[u8], kind: PictureKind, cancel: &CancelToken) -> Option<Read> {
    let file = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if let Some(frames) = rf_preview::motion(bytes, kind, Limits::VIEWER, MOTION_BYTES, cancel) {
        let frames: Vec<_> = frames
            .into_iter()
            .map(|frame| (shared(&frame.pixels), frame.shows))
            .collect();
        let (first, _) = frames.first()?;
        return Some(Ok(Loaded {
            width: first.width(),
            height: first.height(),
            file,
            see_through: frames.iter().any(|(frame, _)| see_through(frame)),
            levels: vec![first.clone()],
            facts: rf_preview::facts(bytes, kind),
            frames,
        }));
    }
    let read = rf_preview::read(bytes, kind, Limits::VIEWER, cancel).and_then(|picture| {
        let (width, height) = (picture.width, picture.height);
        let levels = rf_preview::levels(picture.pixels, LARGEST_SIDE, cancel)?;
        Ok((width, height, levels))
    });
    let (width, height, levels) = match read {
        Ok(read) => read,
        Err(_) if cancel.is_cancelled() => return None,
        Err(refused) => return Some(Err(refusal(refused))),
    };
    // Each size goes as its copy is made, so that no more than one is there twice.
    let levels: Vec<Pixels> = levels.into_iter().map(|level| shared(&level)).collect();
    Some(Ok(Loaded {
        width,
        height,
        file,
        // The smallest tells: what is see-through leaves its mark there.
        see_through: levels.last().is_some_and(see_through),
        levels,
        frames: Vec::new(),
        facts: rf_preview::facts(bytes, kind),
    }))
}

/// `pixels` in a buffer the window shows without a copy.
fn shared(pixels: &rf_preview::Pixels) -> Pixels {
    SharedPixelBuffer::clone_from_slice(&pixels.rgba, pixels.width, pixels.height)
}

/// Whether what is behind `pixels` shows through some of them.
fn see_through(pixels: &Pixels) -> bool {
    pixels.as_slice().iter().any(|pixel| pixel.a < u8::MAX)
}

/// `pixels` turned by `quarters` quarters of a circle, clockwise.
///
/// The window shows them as they are: Slint's own rotation does nothing where there is no graphics
/// card (a remote desktop, a virtual machine).
pub fn turned(pixels: &Pixels, quarters: u8) -> Pixels {
    // Squares of this side at a time, so that what is read next is near what was.
    const BLOCK: usize = 32;
    let quarters = quarters % 4;
    if quarters == 0 {
        return pixels.clone();
    }
    let (width, height) = (pixels.width() as usize, pixels.height() as usize);
    let from = pixels.as_slice();
    if quarters == 2 {
        let mut half = Pixels::new(pixels.width(), pixels.height());
        for (to, from) in half.make_mut_slice().iter_mut().zip(from.iter().rev()) {
            *to = *from;
        }
        return half;
    }
    let mut turned = Pixels::new(pixels.height(), pixels.width());
    let to = turned.make_mut_slice();
    for top in (0..height).step_by(BLOCK) {
        for left in (0..width).step_by(BLOCK) {
            for y in top..(top + BLOCK).min(height) {
                for x in left..(left + BLOCK).min(width) {
                    let (column, row) = if quarters == 1 {
                        (height - 1 - y, x)
                    } else {
                        (y, width - 1 - x)
                    };
                    to[row * height + column] = from[y * width + x];
                }
            }
        }
    }
    turned
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use rf_vfs::LocalProvider;
    use slint::Rgba8Pixel;

    use super::*;

    fn vfs() -> Vfs {
        let mut vfs = Vfs::new();
        vfs.register(std::sync::Arc::new(LocalProvider::new()));
        vfs
    }

    fn at(path: &Path) -> VPath {
        VPath::local(path).expect("a local path")
    }

    fn read(path: &Path) -> Read {
        read_photo(&at(path), &vfs(), &CancelToken::new()).expect("not stopped")
    }

    /// Writes a picture of `width` × `height` pixels, all of `color`, to `path`.
    fn write(path: &Path, (width, height): (u32, u32), color: [u8; 4], format: ImageFormat) {
        let picture = DynamicImage::from(RgbaImage::from_pixel(width, height, Rgba(color)));
        let picture = match format {
            ImageFormat::Jpeg => DynamicImage::from(picture.to_rgb8()),
            _ => picture,
        };
        picture.save_with_format(path, format).expect("written");
    }

    #[test]
    fn a_photo_is_read_at_its_sizes() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("a.jpg");
        write(&path, (3000, 2000), [200, 30, 30, 255], ImageFormat::Jpeg);
        let photo = read(&path).expect("a photo");
        assert_eq!((photo.width, photo.height), (3000, 2000));
        assert_eq!(photo.file, fs::metadata(&path).expect("there").len());
        let sizes: Vec<_> = photo
            .levels
            .iter()
            .map(|l| (l.width(), l.height()))
            .collect();
        assert_eq!(sizes, [(3000, 2000), (1500, 1000), (750, 500), (375, 250)]);
        assert!(photo.frames.is_empty() && !photo.see_through);
        let path = dir.path().join("b.png");
        write(&path, (8, 8), [0, 0, 0, 100], ImageFormat::Png);
        assert!(read(&path).expect("a photo").see_through);
    }

    #[test]
    fn an_animation_comes_with_its_frames() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("a.gif");
        let mut encoder =
            image::codecs::gif::GifEncoder::new(fs::File::create(&path).expect("made"));
        for shade in [0, 120, 240] {
            let frame = RgbaImage::from_pixel(20, 10, Rgba([shade, 0, 0, 255]));
            let delay = image::Delay::from_numer_denom_ms(70, 1);
            encoder
                .encode_frame(image::Frame::from_parts(frame, 0, 0, delay))
                .expect("encoded");
        }
        drop(encoder);
        let photo = read(&path).expect("a photo");
        assert_eq!((photo.width, photo.height), (20, 10));
        assert_eq!((photo.frames.len(), photo.levels.len()), (3, 1));
        assert_eq!(photo.frames[0].1.as_millis(), 70);
    }

    #[test]
    fn what_cannot_be_read_says_why() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(
            read(&dir.path().join("gone.jpg")),
            Err(NoPhoto::Unavailable)
        );
        let broken = dir.path().join("broken.jpg");
        fs::write(&broken, b"no picture").expect("written");
        assert_eq!(read(&broken), Err(NoPhoto::Unavailable));
        // A file that is far too large is told by its length alone.
        let large = dir.path().join("large.png");
        let file = fs::File::create(&large).expect("made");
        file.set_len(Limits::VIEWER.file + 1).expect("sized");
        assert_eq!(read(&large), Err(NoPhoto::TooLarge));
        // One that is not wanted any more gives nothing.
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(read_photo(&at(&broken), &vfs(), &cancel), None);
    }

    /// The pixels of a picture that says where each was: its column and its row.
    fn numbered(width: u32, height: u32) -> Pixels {
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x, y, 0, 255]))
            .map(|value| u8::try_from(value).expect("a small picture"))
            .collect();
        SharedPixelBuffer::clone_from_slice(&pixels, width, height)
    }

    fn pixel(pixels: &Pixels, x: usize, y: usize) -> (u8, u8) {
        let Rgba8Pixel { r, g, .. } = pixels.as_slice()[y * pixels.width() as usize + x];
        (r, g)
    }

    #[test]
    fn a_photo_turns_by_quarters() {
        let photo = numbered(70, 40);
        let right = turned(&photo, 1);
        assert_eq!((right.width(), right.height()), (40, 70));
        // What was at the bottom left is at the top left; the top left goes to the top right.
        assert_eq!(pixel(&right, 0, 0), (0, 39));
        assert_eq!(pixel(&right, 39, 0), (0, 0));
        assert_eq!(pixel(&right, 0, 69), (69, 39));
        let left = turned(&photo, 3);
        assert_eq!(pixel(&left, 0, 0), (69, 0));
        assert_eq!(pixel(&left, 39, 69), (0, 39));
        let half = turned(&photo, 2);
        assert_eq!(pixel(&half, 0, 0), (69, 39));
        assert_eq!(turned(&right, 1).as_slice(), half.as_slice());
        assert_eq!(turned(&right, 3).as_slice(), photo.as_slice());
        assert_eq!(turned(&photo, 0).as_slice(), photo.as_slice());
    }
}
