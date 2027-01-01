//! Files taken apart, and written again.

use std::collections::HashSet;
use std::io::{self, Write};
use std::sync::Arc;

use lopdf::xref::{XrefEntry, XrefRecovery};
use lopdf::{
    DecompressError, Dictionary, Document, Error, LoadOptions, Object, ObjectId,
    ObjectStreamConfig, SaveOptions,
};
use rf_preview::guarded;

use super::lock::Lock;
use super::tree::{self, Page};
use crate::work::{Work, opened};
use crate::{NotMade, Password, whole};

/// The most bytes that the files of a task may have together.
pub(super) const LARGEST: u64 = 512 * 1024 * 1024;
/// The most that a stream with parts of the file in it may unpack to.
const UNPACKED: usize = 128 * 1024 * 1024;

/// A file, its pages, and the lock that was on it.
pub(super) struct Opened {
    pub document: Document,
    pub pages: Vec<Page>,
    pub lock: Option<Lock>,
    /// Whether something that its pages need is not there any more.
    pub is_partial: bool,
}

/// The source `index` of `work`, opened with one of the passwords. It may have no more than `left` bytes, which
/// it is taken from.
pub(super) fn source(work: &mut Work<'_>, index: usize, left: &mut u64) -> Result<Opened, NotMade> {
    let bytes = whole::bytes(work, index, *left)?;
    *left -= bytes.len() as u64;
    whole::checkpoint(work)?;
    let (mut found, password) = opened(work.passwords, |password| {
        Ok((Found::of(&bytes, password, None)?, password))
    })?;
    if (found.pages.is_err() || !found.lost.is_empty()) && !found.is_rebuilt() {
        // The file may say at the wrong place where its parts are, so they are looked for. There is no
        // room for it twice.
        let listed = found.listed;
        let (lost, had_pages) = (found.lost.len(), found.pages.is_ok());
        drop(found.document);
        whole::checkpoint(work)?;
        let again = Found::of(&bytes, password, Some(listed)).ok();
        let better = |again: &Found| again.pages.is_ok() && (!had_pages || again.lost.len() < lost);
        found = match again.filter(better) {
            Some(again) => again,
            None => Found::of(&bytes, password, None)?,
        };
    }
    whole::checkpoint(work)?;
    let pages = found.pages?;
    // Another reader looks for lost pages in its own way: it is not to find more of them.
    let other = rf_preview::pdf::read(Arc::new(bytes), password);
    if other.is_ok_and(|other| other.pages().len() > pages.len()) {
        return Err(NotMade::Broken);
    }
    let is_partial = !found.lost.is_empty();
    let (document, lock) = settled(found.document);
    Ok(Opened {
        document,
        pages,
        lock,
        is_partial,
    })
}

/// What there is in a file.
struct Found {
    document: Document,
    pages: Result<Vec<Page>, NotMade>,
    /// The numbers of all objects that the file says it has.
    listed: HashSet<u32>,
    /// Those of them that something needs, and that cannot be read.
    lost: Vec<ObjectId>,
}

impl Found {
    /// Takes the file in `bytes` apart. With the objects that are `listed` in it, it looks for all of
    /// them in the file, and does not believe what that says about their places.
    fn of(
        bytes: &[u8],
        password: Option<&Password>,
        listed: Option<HashSet<u32>>,
    ) -> Result<Found, NotMade> {
        let mut document = loaded(bytes, password, listed.is_some())?;
        let mut lost = missing(&document);
        // Where the file has no list that can be read, nothing says that they never were there.
        if listed.is_some() || !is_rebuilt(&document) {
            let listed = listed.unwrap_or_else(|| listed_in(&document));
            lost.retain(|id| listed.contains(&id.0));
            return Ok(Found {
                pages: tree::pages(&mut document),
                document,
                listed,
                lost,
            });
        }
        Ok(Found {
            pages: tree::pages(&mut document),
            document,
            listed: HashSet::new(),
            lost,
        })
    }

    fn is_rebuilt(&self) -> bool {
        is_rebuilt(&self.document)
    }
}

/// The file in `bytes` as it is. When it is to be `rebuilt`, what it says about the places of its objects is
/// not believed.
pub(super) fn loaded(
    bytes: &[u8],
    password: Option<&Password>,
    rebuilt: bool,
) -> Result<Document, NotMade> {
    let options = LoadOptions {
        password: password.map(|password| password.text().to_owned()),
        max_decompressed_size: Some(UNPACKED),
        force_reconstruct: rebuilt,
        ..LoadOptions::default()
    };
    let loaded = guarded(|| Document::load_mem_with_options(bytes, options));
    let document = loaded
        .ok_or(NotMade::Broken)?
        .map_err(|error| refused(&error))?;
    // Without a password, one that needs it opens too, but is empty.
    if document.trailer.has(b"Encrypt") {
        return Err(NotMade::Password);
    }
    Ok(document)
}

fn is_rebuilt(document: &Document) -> bool {
    document.xref_recovery == Some(XrefRecovery::Reconstructed)
}

/// The numbers of the objects that `document` says it has.
fn listed_in(document: &Document) -> HashSet<u32> {
    let all = document.reference_table.entries.iter();
    let there = all.filter(|(_, entry)| {
        matches!(
            entry,
            XrefEntry::Normal { .. } | XrefEntry::Compressed { .. }
        )
    });
    there.map(|(number, _)| *number).collect()
}

/// What the root of `document` leads to, and is not there.
fn missing(document: &Document) -> Vec<ObjectId> {
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    let mut waiting: Vec<&Object> = document.trailer.get(b"Root").into_iter().collect();
    while let Some(object) = waiting.pop() {
        match object {
            Object::Reference(id) => {
                if seen.insert(*id) {
                    match document.objects.get(id) {
                        Some(object) => waiting.push(object),
                        None => missing.push(*id),
                    }
                }
            }
            Object::Array(list) => waiting.extend(list),
            Object::Dictionary(dict) => waiting.extend(dict.iter().map(|(_, object)| object)),
            Object::Stream(stream) => {
                waiting.extend(stream.dict.iter().map(|(_, object)| object));
            }
            _ => {}
        }
    }
    missing
}

/// `document` with a version that is known, and the lock that was on it.
fn settled(mut document: Document) -> (Document, Option<Lock>) {
    // Its root may say that it is of a later version than its first line does.
    let root = document.catalog().ok();
    let newer = root.and_then(|root| root.get(b"Version").and_then(Object::as_name).ok());
    let newer = newer.and_then(|newer| std::str::from_utf8(newer).ok());
    if let Some(newer) = newer.filter(|newer| *newer > document.version.as_str()) {
        document.version = newer.to_owned();
    }
    let mut version = document.version.bytes();
    let known = matches!(
        [
            version.next(),
            version.next(),
            version.next(),
            version.next()
        ],
        [Some(b'1' | b'2'), Some(b'.'), Some(b'0'..=b'9'), None]
    );
    if !known {
        "1.7".clone_into(&mut document.version);
    }
    let state = document.encryption_state.take();
    let lock = state.map(|state| Lock::of(state, first_id(&document)));
    (document, lock)
}

fn refused(error: &Error) -> NotMade {
    match error {
        Error::InvalidPassword => NotMade::Password,
        Error::Decompress(DecompressError::MemoryLimitExceeded { .. }) => NotMade::TooLarge,
        _ => NotMade::Broken,
    }
}

/// The first half of what tells `document` from others.
pub(super) fn first_id(document: &Document) -> Option<Vec<u8>> {
    let id = entry(document, &document.trailer, b"ID").as_array().ok()?;
    let first = found(document, id.first()?).as_str().ok()?;
    Some(first.to_vec())
}

/// Writes `document` with all that can be packed packed.
pub(super) fn write(document: &mut Document, to: &mut impl Write) -> io::Result<()> {
    let options = SaveOptions {
        use_object_streams: true,
        use_xref_streams: true,
        object_stream_config: ObjectStreamConfig {
            max_objects_per_stream: 100,
            compression_level: 9,
        },
        ..SaveOptions::default()
    };
    document.save_with_options(to, options)
}

static NOTHING: Object = Object::Null;

/// What `object` is, or what it points at; null when that is not there.
pub(super) fn found<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    document
        .dereference(object)
        .map_or(&NOTHING, |(_, object)| object)
}

/// What `dict` has under `key`; null for nothing.
pub(super) fn entry<'a>(document: &'a Document, dict: &'a Dictionary, key: &[u8]) -> &'a Object {
    dict.get(key)
        .map_or(&NOTHING, |object| found(document, object))
}

/// The dictionary that `dict` has under `key`.
pub(super) fn part<'a>(
    document: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    entry(document, dict, key).as_dict().ok()
}

/// The list that `dict` has under `key`; an empty one for nothing.
pub(super) fn list<'a>(document: &'a Document, dict: &'a Dictionary, key: &[u8]) -> &'a [Object] {
    entry(document, dict, key)
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// What the dictionary `id` has under `key`, for others to have it too. When it is not small, it becomes
/// an object that all of them point at: a file of a few bytes may have thousands of these.
pub(super) fn shared(document: &mut Document, id: ObjectId, key: &[u8]) -> Option<Object> {
    let value = document.get_dictionary(id).ok()?.get(key).ok()?;
    if is_small(value) {
        return Some(value.clone());
    }
    let place = document.add_object(value.clone());
    document.get_dictionary_mut(id).ok()?.set(key, place);
    Some(place.into())
}

/// Whether `object` is so small that it may be there many times.
pub(super) fn is_small(object: &Object) -> bool {
    let is_bare = |object: &Object| match object {
        Object::Name(text) | Object::String(text, _) => text.len() <= 100,
        Object::Array(_) | Object::Dictionary(_) | Object::Stream(_) => false,
        _ => true,
    };
    match object {
        Object::Array(list) => list.len() <= 8 && list.iter().all(is_bare),
        object => is_bare(object),
    }
}
