//! A file that is packed as a whole: a tar, or one file alone.

use std::io::{self, Cursor, Read};
use std::sync::Arc;

use rf_core::EntryKind;
use rf_vfs::{CancelToken, Password};

use crate::codec::Codec;
use crate::format::packed_name;
use crate::index::{Item, Items, RawName};
use crate::source::Parts;
use crate::stream::{Backend, Bounded, Stoppable, damaged};
use crate::tar;

/// The list of what is in `parts`, which `codec` packed, and what opens it. `name` is the name of
/// the file.
///
/// It is unpacked to its end: only then is known what is in it, and how long one file alone is.
pub(crate) fn open(
    parts: Parts,
    codec: Codec,
    name: &str,
    cancel: &CancelToken,
) -> io::Result<(Items, Arc<dyn Backend>)> {
    let mut unpacked = Bounded::new(codec.reader(parts.reader()), parts.len());
    let mut first = Vec::new();
    (&mut unpacked)
        .take(512)
        .read_to_end(&mut first)
        .map_err(damaged)?;
    let (inside, says_tar) = packed_name(name);
    let is_tar = first
        .first_chunk()
        .is_some_and(|block| tar::is_header(block) || (says_tar && *block == [0; 512]));
    let len = u64::try_from(first.len()).unwrap_or(0);
    let mut unpacked = Stoppable(unpacked, cancel.clone());
    if is_tar {
        let whole = Box::new(Cursor::new(first).chain(unpacked));
        return tar::open_packed(parts, codec, whole, cancel);
    }
    let mut item = Item::new(RawName::Text(inside.into()), EntryKind::File);
    item.size = len + io::copy(&mut unpacked, &mut io::sink()).map_err(damaged)?;
    item.set_unix_mode(None);
    let mut items = Items::default();
    items.push(item)?;
    Ok((items, Arc::new(Alone { parts, codec })))
}

/// One file that is packed for itself.
#[derive(Debug)]
struct Alone {
    parts: Parts,
    codec: Codec,
}

impl Backend for Alone {
    fn open(&self, _: usize, _: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        Ok(self.codec.reader(self.parts.reader()))
    }
}
