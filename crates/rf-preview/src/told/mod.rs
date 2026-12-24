//! The little that a row of a list shows of what is in a file (NAV-07): how large a picture is and
//! when it was taken, how long a song plays and who plays it, how many pages a document has. The names
//! that rules give (REN-03) are made of it too.
//!
//! Many files are asked, so of each no more is read than says it: the head of a picture, the tags of
//! a sound or a video. Only a PDF file is read whole, by the program that reads such files, and one
//! longer than [`LONGEST_PDF`] is left alone. What a file does not say, or what is damaged, is `None`.

use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use rf_core::Facts;
use rf_vfs::CancelToken;

use crate::apart::Bounds;
use crate::bounded::{Bounded, Limit};
use crate::media::{self, MediaKind};
use crate::pdf::{self, Reader};
use crate::{Limits, PictureKind, guarded, load};

mod heads;
mod jxl;
mod raw;

/// How much of a picture is read.
const MOST_OF_A_PICTURE: u64 = 4 * 1024 * 1024;
/// For how long a file is read.
const LATEST: Duration = Duration::from_secs(1);
/// The longest PDF file whose pages are counted.
pub const LONGEST_PDF: u64 = 50 * 1024 * 1024;

/// Whether a file called `name` has something to tell. A drawing has no pixels of its own to count.
pub fn tells(name: &OsStr) -> bool {
    PictureKind::of_name(name).is_some_and(|kind| kind != PictureKind::Svg)
        || MediaKind::of_name(name).is_some()
        || pdf::is_named(name)
}

/// What the file called `name` tells, which is `length` bytes long.
pub fn told(
    from: &mut (impl Read + Seek),
    length: u64,
    name: &OsStr,
    cancel: &CancelToken,
) -> Facts {
    if let Some(kind) = PictureKind::of_name(name) {
        let mut from = Bounded::new(from, length, limit(MOST_OF_A_PICTURE), cancel);
        return guarded(|| heads::read(&mut from, kind)).unwrap_or_default();
    }
    if MediaKind::of_name(name).is_some() {
        let mut from = Bounded::new(from, length, limit(media::MOST_READ), cancel);
        let media = media::said(&mut from, name, false);
        return Facts {
            size: media.size,
            length: media.length,
            title: media.title.map(Into::into),
            artist: media.artist.map(Into::into),
            album: media.album.map(Into::into),
            track: media.track,
            ..Facts::default()
        };
    }
    Facts {
        pages: (pdf::is_named(name) && length <= LONGEST_PDF)
            .then(|| pages(from, cancel))
            .flatten(),
        ..Facts::default()
    }
}

/// So many bytes, wherever they are.
fn limit(most: u64) -> Limit {
    Limit {
        most,
        latest: LATEST,
        reach: u64::MAX,
    }
}

/// How many pages the PDF file has; `None` for one that is locked.
fn pages(from: &mut (impl Read + Seek), cancel: &CancelToken) -> Option<u32> {
    let limits = Limits {
        file: LONGEST_PDF,
        ..Limits::PREVIEW
    };
    from.seek(SeekFrom::Start(0)).ok()?;
    let bytes = load(from, limits, cancel).ok()?.ok()?;
    let (_, opened) = Reader::open(Arc::new(bytes), None, Bounds::PAGES, cancel).ok()?;
    u32::try_from(opened.sizes.len()).ok()
}
