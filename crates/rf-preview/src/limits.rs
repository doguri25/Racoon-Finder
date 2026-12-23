//! What a picture must keep to before it is read.

use serde::{Deserialize, Serialize};

/// The bounds of a picture: a file past one of them is refused before memory is taken for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// The most bytes the file has.
    pub file: u64,
    /// The most pixels on a side, as the file declares it.
    pub side: u32,
    /// The most pixels in all.
    pub pixels: u64,
    /// The most bytes the decoded pixels take, in the depth the file has them in.
    pub bytes: u64,
}

const MIB: u64 = 1024 * 1024;

impl Limits {
    /// The preview panel and quick look: a 64-megapixel photo.
    pub const PREVIEW: Limits = Limits {
        file: 50 * MIB,
        side: 32_768,
        pixels: 64 * MIB,
        bytes: 512 * MIB,
    };
    /// The source of a thumbnail: tighter, since several are read at once.
    pub const THUMBNAIL: Limits = Limits {
        file: 50 * MIB,
        side: 32_768,
        pixels: 40_000_000,
        bytes: 160_000_000,
    };
    /// The photo viewer, which reads one at a time: a 108-megapixel photo of a phone.
    pub const VIEWER: Limits = Limits {
        file: 256 * MIB,
        side: 32_768,
        pixels: 130_000_000,
        bytes: 768 * MIB,
    };

    /// Whether a picture of `width` × `height` pixels is within the bounds. One without area is not.
    pub(crate) fn hold(self, width: u32, height: u32) -> bool {
        width > 0
            && height > 0
            && width <= self.side
            && height <= self.side
            && u64::from(width) * u64::from(height) <= self.pixels
    }
}
