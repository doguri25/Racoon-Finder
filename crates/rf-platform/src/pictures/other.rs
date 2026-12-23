//! No codecs to ask: Linux is for development.

use super::{Bounds, Start, SystemPicture};

pub(super) fn read(_bytes: &[u8], _start: Start, _bounds: Bounds) -> SystemPicture {
    SystemPicture::NoCodec
}
