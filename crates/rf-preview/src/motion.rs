//! The frames of an animation.

use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder as _, Frames, ImageDecoder, ImageResult};
use rf_vfs::CancelToken;

use crate::picture::decoder_limits;
use crate::{Limits, PictureKind, Pixels, guarded};

/// One frame of an animation, and how long it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub pixels: Pixels,
    pub shows: Duration,
}

/// What a frame shows for when its file says nothing, or less than a screen can: what browsers do.
const USUAL: Duration = Duration::from_millis(100);
const SHORTEST: Duration = Duration::from_millis(20);
/// What a frame takes besides its pixels, here and where it is shown: a file can hold a million of
/// one pixel each.
const BESIDES: u64 = 256;

/// The frames of the animation `bytes` hold, called one of `kind`. `None` when it does not move,
/// when its frames take more than `budget` bytes together, when it is damaged, or once `cancel`
/// stopped it: [`read`](crate::read) shows its first frame then.
pub fn motion(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    budget: u64,
    cancel: &CancelToken,
) -> Option<Vec<Frame>> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limits.file {
        return None;
    }
    let frames = guarded(|| {
        let frames = open(bytes, kind.inside(bytes), limits)?;
        all(frames, budget, cancel)
    })??;
    (frames.len() > 1).then_some(frames)
}

/// The frames of `bytes`, not yet read; `None` when it does not move.
fn open(bytes: &[u8], kind: PictureKind, limits: Limits) -> Option<Frames<'_>> {
    let from = Cursor::new(bytes);
    let opened = || -> ImageResult<Option<Frames<'_>>> {
        Ok(match kind {
            PictureKind::Gif => {
                let mut decoder = GifDecoder::new(from)?;
                decoder.set_limits(decoder_limits(limits))?;
                held(&decoder, limits).then(|| decoder.into_frames())
            }
            PictureKind::WebP => {
                let mut decoder = WebPDecoder::new(from)?;
                decoder.set_limits(decoder_limits(limits))?;
                (decoder.has_animation() && held(&decoder, limits)).then(|| decoder.into_frames())
            }
            PictureKind::Png => {
                let mut decoder = PngDecoder::with_limits(from, decoder_limits(limits))?;
                decoder.set_limits(decoder_limits(limits))?;
                if decoder.is_apng()? && held(&decoder, limits) {
                    Some(decoder.apng()?.into_frames())
                } else {
                    None
                }
            }
            _ => None,
        })
    };
    opened().ok().flatten()
}

fn held(decoder: &impl ImageDecoder, limits: Limits) -> bool {
    let (width, height) = decoder.dimensions();
    limits.hold(width, height)
}

/// Every one of `frames`; `None` once they take more than `budget` bytes.
fn all(frames: Frames<'_>, budget: u64, cancel: &CancelToken) -> Option<Vec<Frame>> {
    let mut all = Vec::new();
    let mut taken = 0_u64;
    for frame in frames {
        if cancel.is_cancelled() {
            return None;
        }
        // A file cut short shows the frames it has.
        let Ok(frame) = frame else { break };
        let shows = Duration::from(frame.delay());
        let buffer = frame.into_buffer();
        taken += u64::try_from(buffer.as_raw().len()).unwrap_or(u64::MAX) + BESIDES;
        if taken > budget {
            return None;
        }
        all.push(Frame {
            pixels: Pixels {
                width: buffer.width(),
                height: buffer.height(),
                rgba: buffer.into_raw(),
            },
            shows: if shows < SHORTEST { USUAL } else { shows },
        });
    }
    Some(all)
}
