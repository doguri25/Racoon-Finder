//! Reads pictures (PRD VIEW-03, VIEW-04), texts (VIEW-06, module [`text`]) and PDF files (VIEW-05,
//! module [`pdf`]): what a file's bytes show, within bounds, with nothing of a screen in it.
//!
//! A picture file is not trusted. The size it declares is looked at before any memory is taken for
//! its pixels ([`Limits`]), and every decoder runs where its panic is caught. What cannot be shown
//! says why ([`Refused`]). A drawing (SVG), a PDF file and a font are read by a program of their own
//! ([`apart`]), and read nothing outside themselves.
//!
//! - [`read`] gives the pixels, turned as the file says to show them ([`Picture`]); [`read_small`]
//!   gives no more of them than a small view shows.
//! - [`levels`] gives the same picture at halves of its size, for a view that is zoomed out, and
//!   [`smaller`] at one size below its own.
//! - [`motion`] gives the frames of an animation, when they fit a budget.
//! - [`facts`] gives what the camera wrote into the file: when, with what, how and where; and
//!   [`camera_block`] all of it, for another file.
//! - [`profile`] tells what the colors are measured by, and [`draw`] draws a drawing with as many pixels as
//!   are asked for: both for a picture that is made of this one.
//!
//! A text is read a few rows at a time, however long it is, and a PDF file is drawn page by page.
//! What the parts of a text mean is told by the module [`shown`], and a font by [`font`]. What a sound
//! or a video says of itself is told by [`media`]; nothing here plays it. The little that a row of a
//! list shows of a file is told by [`told`], without reading all of it. What other programs wrote is
//! shown by those that are on the computer ([`document`]).
//!
//! All of it blocks: call it on a worker thread. A [`CancelToken`](rf_vfs::CancelToken) is looked
//! at between the steps.

use std::fmt;
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};

use rf_vfs::CancelToken;
use serde::{Deserialize, Serialize};

pub mod apart;
mod bounded;
mod boxes;
mod cost;
pub mod document;
mod drawing;
mod facts;
pub mod font;
mod kind;
mod layered;
mod levels;
mod limits;
pub mod media;
mod motion;
pub mod pdf;
mod picture;
mod profile;
pub mod shown;
mod tags;
pub mod text;
pub mod told;
mod weight;

pub use drawing::draw;
pub use facts::{Facts, camera_block, facts};
pub use kind::PictureKind;
pub use levels::{levels, smaller};
pub use limits::Limits;
pub use motion::{Frame, motion};
pub use picture::{Picture, read, read_small};
pub use profile::{Profile, profile};

/// `width` × `height` pixels of straight (not premultiplied) RGBA, 4 bytes each, row by row from
/// the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    /// What another program drew: `None` when `rgba` is no picture of this size.
    fn sized((width, height): (u32, u32), rgba: Vec<u8>) -> Option<Pixels> {
        let all = (u64::from(width) * u64::from(height)).checked_mul(4)?;
        (all > 0 && u64::try_from(rgba.len()) == Ok(all)).then_some(Pixels {
            width,
            height,
            rgba,
        })
    }
}

impl fmt::Debug for Pixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pixels")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}

/// Why a picture is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refused {
    /// The file, or the size it declares, is past the [`Limits`].
    TooLarge,
    /// It is no picture of a kind this crate reads, or it is damaged.
    Broken,
    /// Only a codec of the system could read it, and the system has none for it.
    NoCodec,
    /// The [`CancelToken`] stopped it.
    Stopped,
}

/// Reads `from` to its end, `limits.file` bytes at most, looking at `cancel` as it goes.
pub fn load(
    from: &mut dyn Read,
    limits: Limits,
    cancel: &CancelToken,
) -> io::Result<Result<Vec<u8>, Refused>> {
    const STEP: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    loop {
        if cancel.is_cancelled() {
            return Ok(Err(Refused::Stopped));
        }
        let read = Read::take(&mut *from, STEP).read_to_end(&mut bytes)?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limits.file {
            return Ok(Err(Refused::TooLarge));
        }
        if read == 0 {
            return Ok(Ok(bytes));
        }
    }
}

/// Runs `work`, and gives `None` if it panics: a decoder's bug, or a file it chokes on, never takes
/// the thread down.
pub fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

/// [`Refused::Stopped`] once `cancel` is cancelled.
fn checkpoint(cancel: &CancelToken) -> Result<(), Refused> {
    if cancel.is_cancelled() {
        Err(Refused::Stopped)
    } else {
        Ok(())
    }
}
