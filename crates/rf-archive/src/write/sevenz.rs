//! 7z being made, by `sevenz-rust2`: LZMA2 and AES-256, with the names locked too when asked for.
//!
//! What is small goes into blocks of many files, since files that are alike pack well together. All
//! of a small file is read before anything of its block is written, so one that cannot be read
//! spoils nothing. A large file is a block of its own.

use std::io::{self, BufWriter, Cursor, Read, Seek, SeekFrom};

use rf_core::{Attributes, Entry, EntryKind};
use rf_vfs::{
    CancelToken, LinkTarget, Lock, MakeStream, PackError, PackHow, Packing, Password, Strength,
};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{
    ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, NtTime, SourceReader,
};

use super::{CHUNK, Caught, Held, Lzma, held, is_packed_already, path_of, target_of};

/// How much is packed as one block of small files. To read one of them, all in front of it in its
/// block is unpacked.
const BLOCK: usize = 64 << 20;
/// The times SHA-256 goes over a password to make the key, as a power of 2: what 7-Zip does. The
/// library would do 256 rounds, which stops nobody who tries out passwords.
const ROUNDS: u8 = 19;
/// How long the head of a 7z is, which says where its list lies.
const HEAD: usize = 32;

type Out = BufWriter<Box<dyn MakeStream>>;

pub(super) struct SevenZPacking {
    pub(super) to: ArchiveWriter<Out>,
    strength: Strength,
    lock: Option<AesEncoderOptions>,
    cancel: CancelToken,
    /// Small files that are read and wait for others: the ones to pack, and the ones to store.
    waiting: [Waiting; 2],
}

/// Small files that are to be one block.
#[derive(Default)]
struct Waiting {
    files: Vec<(ArchiveEntry, Vec<u8>)>,
    size: usize,
}

impl std::fmt::Debug for SevenZPacking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SevenZPacking")
            .field("strength", &self.strength)
            .field("locked", &self.lock.is_some())
            .finish_non_exhaustive()
    }
}

impl SevenZPacking {
    pub(super) fn new(
        into: Box<dyn MakeStream>,
        how: &PackHow,
        cancel: &CancelToken,
    ) -> io::Result<SevenZPacking> {
        let mut to = ArchiveWriter::new(BufWriter::with_capacity(CHUNK, into)).map_err(plain)?;
        let names = matches!(how.lock, Lock::With { names: true, .. });
        to.set_encrypt_header(names);
        let lock = how.lock.password().map(lock_of);
        Ok(SevenZPacking {
            to,
            strength: how.strength,
            lock,
            cancel: cancel.clone(),
            waiting: Default::default(),
        })
    }

    /// Says how the next block of new files is packed.
    fn prepare(&mut self, stored: bool) {
        let lock = self.lock.clone();
        self.prepare_with(stored, lock.as_ref());
    }

    /// Says how the next block is packed, and locked by `lock`. Each is locked from a start of its
    /// own, or two that begin alike would look alike; the key is the same, which takes long to make.
    pub(super) fn prepare_with(&mut self, stored: bool, lock: Option<&AesEncoderOptions>) {
        let mut methods = Vec::new();
        if let Some(lock) = lock {
            let mut lock = lock.clone();
            lock.iv = AesEncoderOptions::new(lock.password.clone()).iv;
            methods.push(
                EncoderConfiguration::new(EncoderMethod::AES256_SHA256).with_options(lock.into()),
            );
        }
        methods.push(if stored {
            EncoderConfiguration::new(EncoderMethod::COPY)
        } else {
            let packing = lzma2(self.strength, &self.cancel);
            EncoderConfiguration::new(EncoderMethod::LZMA2).with_options(packing.into())
        });
        self.to.set_content_methods(methods);
    }

    /// Whether the file `path` is put in as it is.
    fn is_stored(&self, path: &str) -> bool {
        self.strength == Strength::Store || is_packed_already(path)
    }

    /// Writes the small files that wait.
    fn flush(&mut self, stored: bool) -> Result<(), PackError> {
        let Waiting { files, .. } = std::mem::take(&mut self.waiting[usize::from(stored)]);
        if files.is_empty() {
            return Ok(());
        }
        self.prepare(stored);
        let (entries, bytes): (Vec<_>, Vec<_>) = files
            .into_iter()
            .map(|(entry, bytes)| (entry, SourceReader::new(Cursor::new(bytes))))
            .unzip();
        self.to
            .push_archive_entries(entries, bytes)
            .map(drop)
            .map_err(archive)
    }

    fn put(&mut self, entry: ArchiveEntry, bytes: Vec<u8>, stored: bool) -> Result<(), PackError> {
        if bytes.is_empty() {
            return self.put_empty(entry);
        }
        let waiting = &mut self.waiting[usize::from(stored)];
        waiting.size += bytes.len();
        waiting.files.push((entry, bytes));
        if waiting.size >= BLOCK {
            self.flush(stored)?;
        }
        Ok(())
    }

    pub(super) fn put_empty(&mut self, entry: ArchiveEntry) -> Result<(), PackError> {
        self.to
            .push_archive_entry(entry, None::<&[u8]>)
            .map(drop)
            .map_err(archive)
    }
}

/// What locks a block with `password`.
pub(super) fn lock_of(password: &Password) -> AesEncoderOptions {
    let mut options = AesEncoderOptions::new(password.text().into());
    options.num_cycles_power = ROUNDS;
    options
}

fn lzma2(strength: Strength, cancel: &CancelToken) -> Lzma2Options {
    let how = Lzma::of(strength);
    let mut options = Lzma2Options::from_level_mt(how.level, how.threads, how.piece);
    options.set_dictionary_size(how.dict);
    options.set_cancellation(cancel.flag());
    options
}

/// What is said of every item. The mode of a Unix system is above the marks of Windows, with a mark
/// that it is there.
fn entry_of(path: &str, entry: &Entry, mode: Option<u32>) -> ArchiveEntry {
    let mut item = if entry.kind == EntryKind::Dir {
        ArchiveEntry::new_directory(path)
    } else {
        ArchiveEntry::new_file(path)
    };
    if let Some(time) = entry.modified.and_then(|time| NtTime::try_from(time).ok()) {
        item.has_last_modified_date = true;
        item.last_modified_date = time;
    }
    let kind = match entry.kind {
        EntryKind::Dir => 0o040_000,
        EntryKind::Symlink => 0o120_000,
        _ => 0o100_000,
    };
    let mut bits = if entry.kind == EntryKind::Dir {
        0x10
    } else {
        0x20
    };
    if let Some(mode) = mode {
        bits |= 0x8000 | (kind | mode & 0o7777) << 16;
    } else {
        let marks = [
            (Attributes::READONLY, 1),
            (Attributes::HIDDEN, 2),
            (Attributes::SYSTEM, 4),
        ];
        for (mark, bit) in marks {
            if entry.attributes.contains(mark) {
                bits |= bit;
            }
        }
    }
    item.has_windows_attributes = true;
    item.windows_attributes = bits;
    item
}

fn archive(error: sevenz_rust2::Error) -> PackError {
    PackError::Archive(plain(error))
}

pub(super) fn plain(error: sevenz_rust2::Error) -> io::Error {
    match error {
        sevenz_rust2::Error::Io(error, _) | sevenz_rust2::Error::FileOpen(error, _) => error,
        other => io::Error::other(other.to_string()),
    }
}

impl Packing for SevenZPacking {
    fn dir(&mut self, name: &[String], entry: &Entry) -> Result<(), PackError> {
        let mode = (!cfg!(windows)).then_some(0o755);
        self.put_empty(entry_of(&path_of(name), entry, mode))
    }

    fn link(
        &mut self,
        name: &[String],
        entry: &Entry,
        target: &LinkTarget,
    ) -> Result<(), PackError> {
        let target = target_of(target)?;
        // Only the mode can say that it is a link.
        let item = entry_of(&path_of(name), entry, Some(0o777));
        self.put(item, target.into_bytes(), self.strength == Strength::Store)
    }

    fn file(
        &mut self,
        name: &[String],
        entry: &Entry,
        mode: Option<u32>,
        from: &mut dyn Read,
    ) -> Result<(), PackError> {
        let path = path_of(name);
        let stored = self.is_stored(&path);
        let item = entry_of(&path, entry, mode);
        let start = match held(entry, from)? {
            Held::All(bytes) => return self.put(item, bytes, stored),
            Held::Start(start) => start,
        };
        self.prepare(stored);
        let mut caught = Caught::new(from);
        let reader = Cursor::new(start).chain(&mut caught);
        let reader = io::BufReader::with_capacity(CHUNK, reader);
        let pushed = self.to.push_archive_entry(item, Some(reader)).map(drop);
        match caught.error {
            // The library has gone back to where the file began.
            Some(error) => Err(PackError::Item(error)),
            None => pushed.map_err(archive),
        }
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn MakeStream>> {
        for stored in [false, true] {
            self.flush(stored).map_err(|error| match error {
                PackError::Item(error) | PackError::Archive(error) => error,
            })?;
        }
        // The list is locked as the last block was, or not at all.
        self.prepare(false);
        let made = self.to.finish()?;
        let mut made = made.into_inner().map_err(io::IntoInnerError::into_error)?;
        // A file that was taken out can have reached further than the list does now. The end is the
        // one of the list, and the head says where that is.
        let mut head = [0; HEAD];
        made.seek(SeekFrom::Start(0))?;
        made.read_exact(&mut head)?;
        let number = |at: usize| {
            let bytes = head[at..at + 8].try_into().expect("eight bytes");
            u64::from_le_bytes(bytes)
        };
        made.seek(SeekFrom::Start(HEAD as u64 + number(12) + number(20)))?;
        made.cut()?;
        Ok(made)
    }
}
