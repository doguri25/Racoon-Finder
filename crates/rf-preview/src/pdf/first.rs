//! The first page of a file, for a small view of it.

use std::sync::Arc;
use std::time::Duration;

use rf_vfs::CancelToken;

use super::{NoPage, NoPdf, PageSize, STACK, read};
use crate::Pixels;
use crate::aside::{GivenUp, aside};

/// The first page of a file, and how many it has.
#[derive(Clone, Debug, PartialEq)]
pub struct First {
    pub pages: usize,
    pub size: PageSize,
    pub pixels: Result<Pixels, NoPage>,
}

/// The first page of the file in `bytes`, with `side` pixels on its long side. It is drawn on a
/// thread of its own, which nobody waits for longer than `latest`. `None` when `cancel` stopped it.
pub fn first(
    bytes: Vec<u8>,
    side: u16,
    latest: Duration,
    cancel: &CancelToken,
) -> Option<Result<First, NoPdf>> {
    let within = cancel.clone();
    let made = aside(STACK, latest, cancel, move || {
        let document = read(Arc::new(bytes), None)?;
        let size = document.sizes[0];
        let scale = f32::from(side) / size.width.max(size.height);
        let pixels = document.painter().page(0, scale, None, &within);
        Ok(First {
            pages: document.sizes.len(),
            size,
            pixels,
        })
    });
    match made {
        Ok(Ok(First {
            pixels: Err(NoPage::Stopped),
            ..
        }))
        | Err(GivenUp::Stopped) => None,
        Ok(first) => Some(first),
        Err(GivenUp::Late) => Some(Err(NoPdf::TooLarge)),
        Err(GivenUp::Failed) => Some(Err(NoPdf::Broken)),
    }
}
