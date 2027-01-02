//! Checking a copy (XFER-08): what was read of the source is hashed while it is written, the
//! finished temporary file is read back from its disk, and only a copy that has the same hash gets
//! its name.

use std::io::{self, Read};

use rf_core::{Error, VPath};
use rf_vfs::Provider;
use sha2::Digest;

use super::desk::Desk;
use super::file::buffer_for;
use super::{At, COPY_CHUNK, Ctx, Failed};
use crate::report::{FailureReason, Stage};
use crate::spec::Verify;

/// How often a file is copied before the job gives up on a copy that reads back otherwise.
pub(super) const TRIES: u32 = 3;

/// The hash of some content, and how much it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Sum {
    bytes: u64,
    hash: [u8; 32],
}

/// Hashes content as it goes by.
#[derive(Clone)]
pub(super) struct Tally {
    bytes: u64,
    hasher: Hasher,
}

#[derive(Clone)]
enum Hasher {
    Xxh3(Box<xxhash_rust::xxh3::Xxh3>),
    Blake3(Box<blake3::Hasher>),
    Sha256(sha2::Sha256),
}

impl Tally {
    /// `None` when `verify` asks for no check.
    pub(super) fn new(verify: Verify) -> Option<Tally> {
        let hasher = match verify {
            Verify::No => return None,
            Verify::Xxh3 => Hasher::Xxh3(Box::default()),
            Verify::Blake3 => Hasher::Blake3(Box::default()),
            Verify::Sha256 => Hasher::Sha256(sha2::Sha256::new()),
        };
        Some(Tally { bytes: 0, hasher })
    }

    pub(super) fn add(&mut self, content: &[u8]) {
        self.bytes += content.len() as u64;
        match &mut self.hasher {
            Hasher::Xxh3(hasher) => hasher.update(content),
            Hasher::Blake3(hasher) => {
                hasher.update(content);
            }
            Hasher::Sha256(hasher) => hasher.update(content),
        }
    }

    /// How much has gone by.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(super) fn sum(self) -> Sum {
        let mut hash = [0; 32];
        match self.hasher {
            Hasher::Xxh3(hasher) => {
                hash[..16].copy_from_slice(&hasher.digest128().to_be_bytes());
            }
            Hasher::Blake3(hasher) => hash = *hasher.finalize().as_bytes(),
            Hasher::Sha256(hasher) => hash.copy_from_slice(&hasher.finalize()),
        }
        Sum {
            bytes: self.bytes,
            hash,
        }
    }
}

/// Hashes `content`, which was written to a copy, when the copy is checked, and gives how much of it
/// the job counts now (see [`written_half`]).
pub(super) fn written(tally: &mut Option<Tally>, content: &[u8]) -> u64 {
    let Some(tally) = tally else {
        return content.len() as u64;
    };
    let before = written_half(tally.bytes());
    tally.add(content);
    written_half(tally.bytes()) - before
}

/// What the job counts of `bytes` that a checked copy has written: half of them, the other half
/// when they are read back. So the job's bar goes on evenly, and its speed and the time that is left
/// are those of all of its work.
pub(super) fn written_half(bytes: u64) -> u64 {
    bytes / 2
}

/// Reads the finished file `tmp` of `dst` back from its disk and fails, as `Stage::Verify` with the
/// reason `NotTheSame`, when it is not what was `written`. The other half of its bytes is counted on
/// the way (see [`written_half`]), as work on `source`.
pub(super) fn read_back(
    ctx: &mut Ctx<'_>,
    dst: &dyn Provider,
    tmp: &VPath,
    source: &VPath,
    written: &Sum,
) -> Result<(), Failed> {
    let by = ctx.check.by;
    ctx.check.now = true;
    let same = compare(ctx, dst, tmp, source, written, by);
    ctx.check.now = false;
    same
}

/// [`read_back`] for a copy that is checked `by` a hash, whoever does it.
pub(super) fn compare(
    desk: &mut dyn Desk,
    dst: &dyn Provider,
    tmp: &VPath,
    source: &VPath,
    written: &Sum,
    by: Verify,
) -> Result<(), Failed> {
    let Some(tally) = Tally::new(by) else {
        return Ok(());
    };
    if read_through(desk, dst, tmp, source, written.bytes, tally)? == *written {
        return Ok(());
    }
    let error = Error::io(
        "verify",
        tmp.clone(),
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the copy does not read back as it was written",
        ),
    );
    Err(Failed::refused(
        Stage::Verify,
        error,
        FailureReason::NotTheSame,
    ))
}

/// Reads `tmp`, which should have `length` bytes, from its disk through `tally`.
fn read_through(
    desk: &mut dyn Desk,
    dst: &dyn Provider,
    tmp: &VPath,
    source: &VPath,
    length: u64,
    mut tally: Tally,
) -> Result<Sum, Failed> {
    let mut reader = dst.open_read_back(tmp).at(Stage::Verify)?;
    let mut buffer = vec![0; buffer_for(length)];
    loop {
        desk.check().at(Stage::Verify)?;
        let got = match reader.read(&mut buffer) {
            Ok(0) => return Ok(tally.sum()),
            Ok(got) => got,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let error = Error::io("verify", tmp.clone(), e);
                return Err(Failed::new(Stage::Verify, error));
            }
        };
        let before = tally.bytes();
        tally.add(&buffer[..got]);
        // A copy of an odd number of bytes counts the odd one here.
        let other_half = |bytes: u64| bytes - written_half(bytes);
        let more = other_half(tally.bytes()) - other_half(before);
        desk.count(more, source, before == 0 && got == COPY_CHUNK);
    }
}

#[cfg(test)]
mod tests {
    use super::{Tally, written_half};
    use crate::spec::Verify;

    const ALL: [Verify; 3] = [Verify::Xxh3, Verify::Blake3, Verify::Sha256];

    fn sum_of(verify: Verify, parts: &[&[u8]]) -> super::Sum {
        let mut tally = Tally::new(verify).expect("a hash");
        for part in parts {
            tally.add(part);
        }
        tally.sum()
    }

    #[test]
    fn a_hash_does_not_depend_on_the_parts_it_came_in() {
        for verify in ALL {
            let whole = sum_of(verify, &[b"one two three"]);
            assert_eq!(sum_of(verify, &[b"one", b"", b" two three"]), whole);
            assert_ne!(sum_of(verify, &[b"one two thred"]), whole);
            assert_ne!(sum_of(verify, &[b"one two thre"]), whole);
        }
        assert!(Tally::new(Verify::No).is_none());
    }

    #[test]
    fn the_hashes_are_the_known_ones() {
        let hex = |verify| {
            use std::fmt::Write;
            let sum = sum_of(verify, &[b"abc"]);
            sum.hash.iter().fold(String::new(), |mut text, byte| {
                write!(text, "{byte:02x}").expect("a String");
                text
            })
        };
        assert_eq!(
            hex(Verify::Sha256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(Verify::Blake3),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        assert!(hex(Verify::Xxh3).starts_with("06b05ab6733a618578af5f94892f3950"));
    }

    #[test]
    fn both_halves_are_the_whole() {
        for bytes in [0, 1, 2, 3, 1 << 20, (1 << 20) + 1] {
            let other = bytes - written_half(bytes);
            assert_eq!(written_half(bytes) + other, bytes);
        }
    }
}
