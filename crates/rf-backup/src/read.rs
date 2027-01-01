//! A backup taken apart. It may come from anybody: nothing that it says of itself is believed.
//!
//! - The end of the zip is looked at before the library is asked ([`ends_as_it_should`]): that reads the
//!   whole list into memory before it says how long it is, and looks for an earlier end when the last
//!   one is odd.
//! - The manifest is read first. A later version's backup is told by its numbers, whatever else is in it.
//! - Everything else is this format's or the whole file is refused: a name that is not one of five, one
//!   that is there twice, a folder, a link, what is locked, packed in another way or lies over another.
//! - No file unpacks to more than its limit ([`Inside`]), and no list is read beyond its own.
//!
//! What the texts mean is not looked at: the settings, the theme, the names and the places are asked as
//! the app takes them in.

use std::io::{self, Cursor, Read};
use std::path::Path;

use serde::Deserialize;
use zip::CompressionMethod;
use zip::ZipArchive;
use zip::read::{ArchiveOffset, Config, ZipFile};

use crate::FORMAT;
use crate::part::{Backup, Manifest, Part};
use crate::wire::{Numbers, WrittenCollections, WrittenLabels, WrittenManifest, is_too_many};

/// The most bytes a backup has: a larger one is not read, and none is written.
pub const MOST_BYTES: u64 = 16 << 20;
/// The most files of a zip whose list is read: more than this format has, so that the backup of a
/// later version is told from a damaged one.
const MOST_FILES: u16 = 32;

/// A file of the container.
pub(crate) struct Inside {
    pub(crate) name: &'static str,
    /// The most bytes it unpacks to.
    pub(crate) most: u64,
}

pub(crate) const MANIFEST: Inside = Inside {
    name: "manifest.json",
    most: 64 << 10,
};
pub(crate) const SETTINGS: Inside = Inside {
    name: "settings.toml",
    most: 4 << 20,
};
pub(crate) const THEME: Inside = Inside {
    name: "theme.toml",
    most: 64 << 10,
};
pub(crate) const COLLECTIONS: Inside = Inside {
    name: "collections.json",
    most: 32 << 20,
};
pub(crate) const LABELS: Inside = Inside {
    name: "labels.json",
    most: 32 << 20,
};
/// All that can be in a backup.
const INSIDE: [Inside; 5] = [MANIFEST, SETTINGS, THEME, COLLECTIONS, LABELS];

/// Why a file was not taken for a backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BadBackup {
    /// It is something else.
    #[error("the file is no backup")]
    NotOne,
    /// It was cut off or changed, or never was whole.
    #[error("the backup is damaged")]
    Damaged,
    /// A later version of the app made it, in a format or with settings this one does not know.
    #[error("a later version made the backup")]
    Newer,
    /// It is, or unpacks to, more than any backup does.
    #[error("the file is too large for a backup")]
    TooLarge,
    /// The disk did not give it.
    #[error("the backup could not be read: {0}")]
    Io(io::ErrorKind),
}

/// Reads the backup at `path` as [`read`] does, when that is a plain file: nobody waits for a pipe.
/// Blocks on the disk.
pub fn read_file(path: &Path, newest: u32) -> Result<Backup, BadBackup> {
    let failed = |error: io::Error| {
        if rf_platform::is_not_a_regular_file(&error) {
            BadBackup::NotOne
        } else {
            BadBackup::Io(error.kind())
        }
    };
    let file = rf_platform::open_regular_file(path).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() > MOST_BYTES {
        return Err(BadBackup::TooLarge);
    }
    let mut bytes = Vec::new();
    let mut file = file.take(MOST_BYTES + 1);
    file.read_to_end(&mut bytes).map_err(failed)?;
    read(&bytes, newest)
}

/// What the backup `bytes` holds: [`BadBackup::Newer`] when its format is later than [`FORMAT`], or its
/// settings have a later version than `newest`, whatever else there is to say of it.
pub fn read(bytes: &[u8], newest: u32) -> Result<Backup, BadBackup> {
    if bytes.len() as u64 > MOST_BYTES {
        return Err(BadBackup::TooLarge);
    }
    let odd = || {
        if starts_as_it_should(bytes) {
            BadBackup::Damaged
        } else {
            BadBackup::NotOne
        }
    };
    if !ends_as_it_should(bytes) {
        return Err(odd());
    }
    // Its places are counted from the start of the file: nothing is in front of it.
    let config = Config {
        archive_offset: ArchiveOffset::Known(0),
    };
    let mut zip = ZipArchive::with_config(config, Cursor::new(bytes)).map_err(|_| odd())?;
    let manifest = match zip.index_for_name_raw(MANIFEST.name.as_bytes()) {
        // Of two of a name, the library gives the last.
        Some(_) if zip.has_duplicate_names() => return Err(BadBackup::Damaged),
        Some(at) => manifest(&unpacked(&mut zip, at, MANIFEST.most)?, newest)?,
        None => return Err(BadBackup::NotOne),
    };
    for name in zip.file_names_raw() {
        if !INSIDE.iter().any(|inside| inside.name.as_bytes() == name) {
            return Err(BadBackup::Damaged);
        }
    }
    if !zip.has_overlapping_entries().is_ok_and(|over| !over) {
        return Err(BadBackup::Damaged);
    }
    contents(&mut zip, manifest)
}

/// The rest of the backup that `manifest` is of.
fn contents(zip: &mut ZipArchive<Cursor<&[u8]>>, manifest: Manifest) -> Result<Backup, BadBackup> {
    // One after the other, so that only one is there unpacked at a time. What no part needs is looked at
    // as well, as it is as much of the file as the rest, and dropped.
    let mut of = |inside: &Inside, wanted: bool| {
        let at = zip.index_for_name_raw(inside.name.as_bytes());
        let bytes = at.map(|at| unpacked(zip, at, inside.most)).transpose()?;
        Ok(bytes.filter(|_| wanted))
    };
    let has = |part: Part| manifest.parts.contains(&part);

    let wanted = manifest.parts.iter().any(|part| part.is_in_settings());
    let settings = of(&SETTINGS, wanted)?.map(text).transpose()?;
    // The user may have no theme, and has the choices of the look all the same.
    let theme = of(&THEME, has(Part::Look))?.map(text).transpose()?;
    let collections = match of(&COLLECTIONS, has(Part::Collections))? {
        Some(bytes) => Some(
            json::<WrittenCollections<'_>>(&bytes)?
                .read()
                .ok_or(BadBackup::Damaged)?,
        ),
        None => None,
    };
    let labels = match of(&LABELS, has(Part::Labels))? {
        Some(bytes) => Some(
            json::<WrittenLabels<'_>>(&bytes)?
                .read()
                .ok_or(BadBackup::Damaged)?,
        ),
        None => None,
    };
    // What the manifest says is there, is.
    if settings.is_some() != wanted
        || collections.is_some() != has(Part::Collections)
        || labels.is_some() != has(Part::Labels)
    {
        return Err(BadBackup::Damaged);
    }
    let collections = collections.unwrap_or_default();
    let labels = labels.unwrap_or_default();
    Ok(Backup {
        manifest,
        settings,
        theme,
        collections,
        labels,
    })
}

/// Whether `bytes` are, from the start on, what [`write`](crate::write) makes, so that a backup that
/// was cut off is told from what never was one.
fn starts_as_it_should(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        && bytes
            .get(30..)
            .is_some_and(|name| name.starts_with(MANIFEST.name.as_bytes()))
}

/// Whether the last 22 bytes are the end of a zip of a few files, with its list right in front of it,
/// no comment behind it, no other part of it elsewhere, and no numbers of 64 bits.
fn ends_as_it_should(bytes: &[u8]) -> bool {
    let Some((front, end)) = bytes.split_last_chunk::<22>() else {
        return false;
    };
    let short = |at: usize| u16::from_le_bytes([end[at], end[at + 1]]);
    let long = |at: usize| u64::from(short(at)) | u64::from(short(at + 2)) << 16;
    let (size, start) = (long(12), long(16));
    end.starts_with(b"PK\x05\x06")
        // The number of this part, and of the one that has the list.
        && (short(4), short(6)) == (0, 0)
        && short(8) == short(10)
        && (1..=MOST_FILES).contains(&short(10))
        // A list of 64 bits says so with these, and is no longer than a backup without them.
        && start + size == front.len() as u64
        && short(20) == 0
}

/// The file `at` of `zip`, when it is a plain one that unpacks to `most` bytes at most.
fn unpacked(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    at: usize,
    most: u64,
) -> Result<Vec<u8>, BadBackup> {
    // Also what is locked is an error here.
    let file = zip.by_index(at).map_err(|_| BadBackup::Damaged)?;
    if !is_plain(&file) {
        return Err(BadBackup::Damaged);
    }
    let size = file.size();
    if size > most {
        return Err(BadBackup::TooLarge);
    }
    // No more is unpacked than it says it is, and it has to be just that.
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or_default());
    match file.take(size + 1).read_to_end(&mut bytes) {
        Ok(len) if len as u64 == size => Ok(bytes),
        _ => Err(BadBackup::Damaged),
    }
}

/// Whether `file` is a file, neither locked nor packed in a way that no backup is.
fn is_plain<R: Read>(file: &ZipFile<'_, R>) -> bool {
    // The kind of a file is in the upper bits of its Unix mode, when it has one.
    let is_file = file
        .unix_mode()
        .is_none_or(|mode| matches!(mode & 0o170_000, 0 | 0o100_000));
    let method = file.compression();
    is_file
        && !file.encrypted()
        && matches!(
            method,
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
}

fn manifest(bytes: &[u8], newest: u32) -> Result<Manifest, BadBackup> {
    let numbers: Numbers = json(bytes)?;
    let format = numbers.format.ok_or(BadBackup::NotOne)?;
    if format > u64::from(FORMAT)
        || numbers
            .settings
            .is_some_and(|settings| settings > u64::from(newest))
    {
        return Err(BadBackup::Newer);
    }
    if format == 0 {
        return Err(BadBackup::Damaged);
    }
    json::<WrittenManifest<'_>>(bytes).map(WrittenManifest::read)
}

fn json<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, BadBackup> {
    serde_json::from_slice(bytes).map_err(|error| {
        if is_too_many(&error) {
            BadBackup::TooLarge
        } else {
            BadBackup::Damaged
        }
    })
}

fn text(bytes: Vec<u8>) -> Result<String, BadBackup> {
    String::from_utf8(bytes).map_err(|_| BadBackup::Damaged)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The end of a zip whose list of `count` files has `size` bytes and starts at `start`.
    fn end(count: u16, size: u32, start: u32) -> Vec<u8> {
        let mut end = b"PK\x05\x06\0\0\0\0".to_vec();
        end.extend([count.to_le_bytes(), count.to_le_bytes()].concat());
        end.extend([size.to_le_bytes(), start.to_le_bytes()].concat());
        end.extend([0, 0]);
        end
    }

    /// The library is not asked about a list that is too long: this alone says no.
    #[test]
    fn a_long_list_is_told_by_the_end_alone() {
        let ending = |count| [vec![0; 100], end(count, 60, 40)].concat();
        for count in [1, 5, MOST_FILES] {
            assert!(ends_as_it_should(&ending(count)), "{count}");
        }
        for count in [0, MOST_FILES + 1, 34_464, u16::MAX] {
            assert!(!ends_as_it_should(&ending(count)), "{count}");
        }
    }

    #[test]
    fn an_end_is_right_behind_its_list() {
        let ending = |size, start| [vec![0; 100], end(5, size, start)].concat();
        assert!(ends_as_it_should(&ending(100, 0)));
        for (size, start) in [
            (60, 39),
            (60, 41),
            (0, 0),
            (u32::MAX, u32::MAX),
            (101, u32::MAX),
        ] {
            assert!(
                !ends_as_it_should(&ending(size, start)),
                "{size} at {start}"
            );
        }
        for len in 0..22 {
            assert!(!ends_as_it_should(&end(5, 0, 0)[..len]));
        }
    }
}
