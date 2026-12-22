//! A 7z that is there already, made again with changes.
//!
//! The files are packed in blocks. One that only stays is moved byte for byte, whatever it is
//! packed with and locked by: a new name is in the list alone. One of which something goes is
//! unpacked, and what stays of it is packed again and locked as it was. One that goes whole is left
//! out.

use std::cell::RefCell;
use std::io::{self, Read, Seek, SeekFrom};
use std::rc::Rc;

use rf_core::ArchiveProblem;
use rf_vfs::{CancelToken, Lock, MakeStream, PackError, PackFormat, PackHow, Password};
use sevenz_rust2::encoder_options::AesEncoderOptions;
use sevenz_rust2::{ArchiveEntry, Block, EncoderMethod, SourceReader};

use super::sevenz::{SevenZPacking, lock_of, plain};
use super::{Anew, path_of};
use crate::changes::Fate;
use crate::pass::Run;
use crate::relay::Relay;
use crate::sevenz::{SevenZ, block_of};
use crate::source::Source;
use crate::stream::{damaged, unlocked};

/// The 7z `old` made again in `into`, up to where new items go.
pub(super) fn start(
    old: &SevenZ,
    into: Box<dyn MakeStream>,
    anew: &mut Anew<'_>,
) -> io::Result<SevenZPacking> {
    let lock = match &old.names {
        // The names stay locked, and what is added is locked with them.
        Some(password) => Lock::With {
            password: password.clone(),
            names: true,
        },
        None => anew.lock()?,
    };
    let how = PackHow {
        format: PackFormat::SevenZ,
        lock,
        ..PackHow::default()
    };
    let mut again = Again {
        to: SevenZPacking::new(into, &how, anew.cancel)?,
        old,
        locks: Vec::new(),
        anew,
    };
    let files = &old.archive.files;
    let mut done = vec![false; old.archive.blocks.len()];
    for (at, file) in files.iter().enumerate() {
        if again.anew.cancel.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        match block_of(&old.archive, at).filter(|_| file.has_stream) {
            Some(block) if done[block] => {}
            Some(block) => {
                done[block] = true;
                // They are one behind the other in the list, with empty ones between them.
                let of_it = |at: &usize| block_of(&old.archive, *at) == Some(block);
                let its: Vec<_> = (at..files.len())
                    .take_while(of_it)
                    .filter(|&at| files[at].has_stream)
                    .collect();
                again.block(block, &its)?;
            }
            None => {
                if let Some(entry) = again.entry(at) {
                    again.to.put_empty(entry).map_err(of_the_archive)?;
                }
            }
        }
    }
    Ok(again.to)
}

struct Again<'a, 'b> {
    to: SevenZPacking,
    old: &'a SevenZ,
    /// The keys of blocks that were locked: each takes long to make.
    locks: Vec<(Password, AesEncoderOptions)>,
    anew: &'a mut Anew<'b>,
}

impl Again<'_, '_> {
    /// What the new list says of the file `at`; `None` when it goes.
    fn entry(&self, at: usize) -> Option<ArchiveEntry> {
        let mut entry = self.old.archive.files[at].clone();
        match &self.anew.fates.of[at] {
            Fate::Goes => return None,
            Fate::Stays => {}
            Fate::Moves(name) => entry.name = path_of(name),
        }
        Some(entry)
    }

    /// Puts in what stays of the block `block`, which holds the files `its`.
    fn block(&mut self, block: usize, its: &[usize]) -> io::Result<()> {
        let packed = self.old.packed_size(block);
        let stay: Vec<_> = its
            .iter()
            .filter_map(|&at| Some((at, self.entry(at)?)))
            .collect();
        if stay.is_empty() {
            (self.anew.moved)(packed);
            return Ok(());
        }
        // The library writes a sum for each, and takes none that is not there.
        let with_sums = its.iter().all(|&at| self.old.sums[at].is_some());
        if stay.len() < its.len() || !with_sums {
            return self.pick(block, its, stay, packed);
        }
        let mut names = stay.into_iter().map(|(_, entry)| entry.name);
        let mut from = Told {
            from: self.old.parts.reader(),
            cancel: self.anew.cancel,
            moved: &mut *self.anew.moved,
        };
        self.to
            .to
            .push_raw_block(&self.old.archive, block, &mut from, |entry| {
                names.next().unwrap_or_else(|| entry.name.clone())
            })
            .map(drop)
            .map_err(|error| damaged(plain(error)))
    }

    /// Unpacks the block `block`, and packs the files `stay` of it again.
    fn pick(
        &mut self,
        block: usize,
        its: &[usize],
        stay: Vec<(usize, ArchiveEntry)>,
        packed: u64,
    ) -> io::Result<()> {
        let old = self.old;
        let (run, lock) = if old.locked[block] {
            let (run, password) = unlocked(self.anew.passwords, |password| {
                Ok((old.go(block, password.text().into())?, password))
            })?;
            (run, Some(self.key(password)))
        } else {
            (old.go(block, sevenz_rust2::Password::empty())?, None)
        };
        self.to
            .prepare_with(is_stored(&old.archive.blocks[block]), lock.as_ref());
        let sizes = its.iter().map(|&at| old.archive.files[at].size);
        let picked = Rc::new(RefCell::new(Picked {
            run,
            old,
            cancel: self.anew.cancel,
            moved: &mut *self.anew.moved,
            size: sizes.fold(0, u64::saturating_add),
            read: 0,
            packed,
            told: 0,
        }));
        let (files, entries): (Vec<_>, Vec<_>) = stay.into_iter().unzip();
        let readers = files.into_iter().map(|at| {
            SourceReader::new(OneOf {
                of: Rc::clone(&picked),
                at,
                left: None,
            })
        });
        let readers = readers.collect();
        self.to
            .to
            .push_archive_entries(entries, readers)
            .map_err(plain)?;
        let mut picked = picked.borrow_mut();
        let left = packed - picked.told;
        (picked.moved)(left);
        Ok(())
    }

    /// What locks a block with `password`.
    fn key(&mut self, password: &Password) -> AesEncoderOptions {
        if let Some((_, key)) = self.locks.iter().find(|(known, _)| known == password) {
            return key.clone();
        }
        let key = lock_of(password);
        self.locks.push((password.clone(), key.clone()));
        key
    }
}

fn of_the_archive(error: PackError) -> io::Error {
    let (PackError::Item(error) | PackError::Archive(error)) = error;
    error
}

/// Whether the files of `block` are in it as they are.
fn is_stored(block: &Block) -> bool {
    let plain = [EncoderMethod::ID_COPY, EncoderMethod::ID_AES256_SHA256];
    let mut coders = block.coders.iter();
    coders.all(|coder| plain.contains(&coder.encoder_method_id()))
}

/// The bytes of the old file on their way into the new one.
struct Told<'a> {
    from: Source,
    cancel: &'a CancelToken,
    moved: &'a mut dyn FnMut(u64),
}

impl Read for Told<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let read = self.from.read(buf)?;
        (self.moved)(u64::try_from(read).unwrap_or(0));
        Ok(read)
    }
}

impl Seek for Told<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.from.seek(to)
    }
}

/// A block that is unpacked for a part of its files.
struct Picked<'a> {
    run: Relay,
    old: &'a SevenZ,
    cancel: &'a CancelToken,
    moved: &'a mut dyn FnMut(u64),
    /// How many bytes come out of it, and how many did.
    size: u64,
    read: u64,
    /// How many it is packed in, and how many of these were told as done.
    packed: u64,
    told: u64,
}

impl Picked<'_> {
    /// Goes on to the file `at`, and gives how long it is.
    fn go_to(&mut self, at: usize) -> io::Result<u64> {
        while let Some(now) = self.run.advance()? {
            let size = self.old.archive.files[now].size;
            if now == at {
                return Ok(size);
            }
            self.pass(size)?;
        }
        Err(ArchiveProblem::Damaged.into())
    }

    /// Says that `more` bytes came out.
    fn pass(&mut self, more: u64) -> io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        self.read = self.read.saturating_add(more).min(self.size);
        let done = u128::from(self.packed) * u128::from(self.read) / u128::from(self.size.max(1));
        let done = u64::try_from(done).unwrap_or(self.packed);
        (self.moved)(done - self.told);
        self.told = done;
        Ok(())
    }
}

/// One of the files of a block. They are read in the order they are in it.
struct OneOf<'a> {
    of: Rc<RefCell<Picked<'a>>>,
    at: usize,
    /// How much of it is still to come; `None` before the first byte.
    left: Option<u64>,
}

impl Read for OneOf<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut of = self.of.borrow_mut();
        let left = match self.left {
            Some(left) => left,
            None => of.go_to(self.at)?,
        };
        let read = of.run.read(buf)?;
        let more = u64::try_from(read).unwrap_or(0);
        of.pass(more)?;
        // One that ends early would be a shorter file with a sum of its own.
        let whole = left.checked_sub(more).filter(|&left| read > 0 || left == 0);
        self.left = Some(whole.ok_or(ArchiveProblem::Damaged)?);
        Ok(read)
    }
}
