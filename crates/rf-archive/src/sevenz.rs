//! 7z: the list and the items are read by `sevenz-rust2`.
//!
//! Its files are packed in blocks, each block as one stream: a [`Run`] of ours. The crate hands out
//! what is in a block by itself, so a [`Relay`] goes between.

use std::fmt;
use std::io::{self, Read};
use std::sync::Arc;

use rf_core::{ArchiveProblem, Attributes, EntryKind};
use rf_vfs::{CancelToken, MakeStream, Packing, Password};
use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Error, NtTime};

use crate::index::{Item, Items, RawName};
use crate::pass::{Run, Way};
use crate::relay::Relay;
use crate::source::Parts;
use crate::stream::{Backend, Stoppable, damaged, unlocked};
use crate::times::windows_time;
use crate::write::{self, Anew};

/// What a file starts with.
pub(crate) const START: [u8; 6] = *b"7z\xbc\xaf\x27\x1c";

/// The most memory unpacking takes for what came before, in KiB. An archive says how much it needs,
/// true or not; the presets of 7-Zip ask for far less than this.
const MEMORY: usize = 2 << 20;
/// The most memory the list takes, in KiB.
const LIST_MEMORY: usize = 1 << 20;

/// The list of the 7z in `parts`, and what opens its items. `passwords` are for a list that is
/// locked itself.
pub(crate) fn open(
    parts: Parts,
    passwords: &[Password],
    cancel: &CancelToken,
) -> io::Result<(Items, Arc<dyn Backend>)> {
    let read = |password: &sevenz_rust2::Password| {
        let mut source = Stoppable(parts.reader(), cancel.clone());
        Archive::read_with_memory_limit(&mut source, password, LIST_MEMORY)
    };
    let (mut archive, names) = match read(&sevenz_rust2::Password::empty()) {
        Err(Error::PasswordRequired) => unlocked(passwords, |password| {
            let archive = read(&password.text().into()).map_err(|error| problem(error, true))?;
            Ok((archive, Some(password.clone())))
        })?,
        read => (read.map_err(|error| problem(error, false))?, None),
    };
    let mut items = Items::default();
    let mut locked = vec![false; archive.blocks.len()];
    for (at, file) in archive.files.iter().enumerate() {
        let mut item = item_of(file);
        if archive.is_file_encrypted(at) {
            item.attributes |= Attributes::ENCRYPTED;
            if let Some(block) = block_of(&archive, at) {
                locked[block] = true;
            }
        }
        items.push(item)?;
    }
    // The library ends a block at the first wrong sum. What is packed there after that item is
    // right all the same, so the sums are looked at here.
    let sum_of = |file: &mut ArchiveEntry| {
        let has_one = std::mem::take(&mut file.has_crc);
        u32::try_from(file.crc).ok().filter(|_| has_one)
    };
    let sums = archive.files.iter_mut().map(sum_of).collect();
    let archive = Arc::new(archive);
    Ok((
        items,
        Arc::new(SevenZ {
            parts,
            archive,
            sums,
            locked,
            names,
        }),
    ))
}

/// The block with the bytes of the file `at`; `None` for a file without any.
pub(crate) fn block_of(archive: &Archive, at: usize) -> Option<usize> {
    archive.stream_map.file_block_index.get(at).copied()?
}

fn item_of(file: &ArchiveEntry) -> Item {
    let bits = if file.has_windows_attributes {
        file.windows_attributes
    } else {
        0
    };
    // With this bit the mode of a Unix system is above the ones of Windows.
    let mode = (bits & 0x8000 != 0).then_some(bits >> 16);
    let kind = match mode.map_or(0, |mode| mode & 0o170_000) {
        _ if file.is_directory => EntryKind::Dir,
        // One that says what an update takes away.
        _ if file.is_anti_item => EntryKind::Other,
        0 | 0o040_000 | 0o100_000 => EntryKind::File,
        0o120_000 => EntryKind::Symlink,
        _ => EntryKind::Other,
    };
    let time = |has: bool, time: NtTime| windows_time(time.into()).filter(|_| has);
    let mut item = Item::new(RawName::Text(file.name.as_str().into()), kind);
    item.size = file.size;
    item.modified = time(file.has_last_modified_date, file.last_modified_date);
    item.created = time(file.has_creation_date, file.creation_date);
    item.accessed = time(file.has_access_date, file.access_date);
    item.set_dos_attributes(bits);
    if mode.is_some() {
        item.set_unix_mode(mode);
    }
    item
}

/// What `error` says of the archive. While nothing of a `locked` one was right yet, bytes that make
/// no sense are ones of another password: nothing else tells that it is wrong.
fn problem(error: Error, locked: bool) -> io::Error {
    let error = match error {
        Error::PasswordRequired => ArchiveProblem::PasswordNeeded.into(),
        Error::UnsupportedVersion { .. }
        | Error::UnsupportedCompressionMethod(_)
        | Error::Unsupported(_)
        | Error::ExternalUnsupported => io::ErrorKind::Unsupported.into(),
        Error::MaxMemLimited { .. } | Error::EntryLimitExceeded { .. } => {
            io::ErrorKind::OutOfMemory.into()
        }
        Error::Io(error, _) | Error::FileOpen(error, _) | Error::MaybeBadPassword(error) => {
            damaged(error)
        }
        _ => ArchiveProblem::Damaged.into(),
    };
    if locked && ArchiveProblem::of(&error) == Some(ArchiveProblem::Damaged) {
        return ArchiveProblem::PasswordWrong.into();
    }
    error
}

pub(crate) struct SevenZ {
    pub(crate) parts: Parts,
    pub(crate) archive: Arc<Archive>,
    /// The sum of the bytes of each file that has one.
    pub(crate) sums: Arc<[Option<u32>]>,
    /// The blocks that need a password.
    pub(crate) locked: Vec<bool>,
    /// The password of the list, when that is locked.
    pub(crate) names: Option<Password>,
}

impl fmt::Debug for SevenZ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SevenZ")
            .field("parts", &self.parts)
            .field("blocks", &self.locked.len())
            .finish_non_exhaustive()
    }
}

impl SevenZ {
    /// How many bytes of the file the block `block` takes.
    pub(crate) fn packed_size(&self, block: usize) -> u64 {
        let first = self.archive.stream_map.block_first_pack_stream_index()[block];
        let count = self.archive.blocks[block].packed_streams().len();
        let streams = self.archive.pack_sizes().iter().skip(first).take(count);
        streams.fold(0, |all, &size| all.saturating_add(size))
    }

    /// Starts to unpack the block `block`.
    pub(crate) fn go(&self, block: usize, password: sevenz_rust2::Password) -> io::Result<Relay> {
        let mut source = self.parts.reader();
        let archive = Arc::clone(&self.archive);
        let sums = Arc::clone(&self.sums);
        let locked = self.locked[block];
        Relay::start(move |feed| {
            let mut next = archive.stream_map.block_first_file_index[block];
            // Whether the bytes of an item were the ones that were packed, by their sum.
            let mut right = false;
            let done = BlockDecoder::new_with_memory_limit(
                1,
                MEMORY,
                block,
                &archive,
                &password,
                &mut source,
            )
            .for_each_entries(&mut |file, bytes| {
                feed.item(next)?;
                let sum = sums[next].filter(|_| file.has_stream);
                next += 1;
                let mut found = crc32fast::Hasher::new();
                let mut left = file.size;
                let whole = feed.all_right(bytes, |piece| {
                    found.update(piece);
                    left = left.saturating_sub(u64::try_from(piece.len()).unwrap_or(0));
                    left > 0 || sum.is_none_or(|sum| sum == found.clone().finalize())
                })?;
                if whole {
                    right |= sum.is_some();
                } else if locked && !right {
                    return Err(io::Error::from(ArchiveProblem::Damaged).into());
                } else {
                    feed.bad()?;
                }
                Ok(true)
            });
            done.map(drop)
                .map_err(|error| problem(error, locked && !right))
        })
    }
}

impl Backend for SevenZ {
    fn open(&self, _: usize, _: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        // Only what has no bytes is not in a block.
        Ok(Box::new(io::empty()))
    }

    fn way(&self, at: usize) -> Way {
        match block_of(&self.archive, at) {
            Some(run) => Way::In { run, at },
            None => Way::Alone,
        }
    }

    fn start(&self, run: usize, passwords: &[Password]) -> io::Result<Box<dyn Run>> {
        let relay = if self.locked[run] {
            unlocked(passwords, |password| self.go(run, password.text().into()))?
        } else {
            self.go(run, sevenz_rust2::Password::empty())?
        };
        Ok(Box::new(relay))
    }

    fn repacks(&self) -> bool {
        true
    }

    fn repack(
        &self,
        into: Box<dyn MakeStream>,
        anew: &mut Anew<'_>,
    ) -> io::Result<Box<dyn Packing>> {
        write::again_as_7z(self, into, anew)
    }
}
