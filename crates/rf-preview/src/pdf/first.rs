//! The first page of a file, for a small view of it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_vfs::CancelToken;

use super::{NoPage, NoPdf, PageSize, Reader};
use crate::Pixels;
use crate::apart::Bounds;

/// How much memory a small view may take, beside the file: several are made at once.
const MEMORY: u64 = 768 * 1024 * 1024;

/// The first page of a file, and how many it has.
#[derive(Clone, Debug, PartialEq)]
pub struct First {
    pub pages: usize,
    pub size: PageSize,
    pub pixels: Result<Pixels, NoPage>,
}

/// The first page of the file in `bytes`, with `side` pixels on its long side. It takes no longer
/// than `latest`. `None` when `cancel` stopped it.
pub fn first(
    bytes: Vec<u8>,
    side: u16,
    latest: Duration,
    cancel: &CancelToken,
) -> Option<Result<First, NoPdf>> {
    let begun = Instant::now();
    let bounds = Bounds {
        latest,
        memory: MEMORY,
    };
    let opened = Reader::open(Arc::new(bytes), None, bounds, cancel);
    if cancel.is_cancelled() {
        return None;
    }
    let (mut reader, opened) = match opened {
        Ok(opened) => opened,
        Err(why) => return Some(Err(why)),
    };
    let size = *opened.sizes.first()?;
    let scale = f32::from(side) / size.width.max(size.height);
    reader.set_latest(latest.saturating_sub(begun.elapsed()));
    let pixels = reader.page(0, scale, None, cancel);
    (pixels != Err(NoPage::Stopped)).then_some(Ok(First {
        pages: opened.sizes.len(),
        size,
        pixels,
    }))
}
