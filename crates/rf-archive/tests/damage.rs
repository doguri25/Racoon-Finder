//! Archives that somebody changed a few bytes of, on purpose or not: whatever they say then, reading
//! them ends, and ends in an answer or an error.
//!
//! What is changed follows from the number of the round, so that a round that fails here fails
//! everywhere. `DAMAGE_ROUNDS` sets how many rounds each format gets, for a longer look.

mod common;
mod make;

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{at, data, gzip, list, noise, provider, put, read};
use rf_archive::ArchiveProvider;
use rf_core::{EntryKind, VPath};
use rf_vfs::{
    CancelToken, Changes, LocalProvider, Lock, MakeMode, PackFormat, PackHow, Password, Provider,
    Strength,
};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

/// How much of an archive is looked at: what it says it holds may have no end.
const ITEMS: usize = 60;
const BYTES: u64 = 2 << 20;
/// How long one archive may take. None of the ones here has anything to do for a second.
const LONGEST: Duration = Duration::from_secs(20);
/// What the locked ones here are locked with.
const PASSWORDS: [&str; 3] = ["secret", "password", "12345678"];
/// The rounds of the locked ones: trying a password takes long, as it should.
const LOCKED: usize = 24;

/// Numbers that look random, the same each time.
struct Dice(u64);

impl Dice {
    /// A number below `end`.
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        let end = u64::try_from(end.max(1)).expect("small");
        usize::try_from((self.0 >> 11) % end).expect("small")
    }

    fn byte(&mut self) -> u8 {
        self.below(256).to_le_bytes()[0]
    }
}

/// Changes a few things in `bytes`. `telling` are the places of the bytes that are not 0: much of
/// some formats is empty room.
fn damage(bytes: &mut Vec<u8>, telling: &[usize], dice: &mut Dice) {
    for _ in 0..=dice.below(3) {
        let len = bytes.len();
        let at = match dice.below(4) {
            0 => dice.below(len),
            _ => telling[dice.below(telling.len())].min(len - 1),
        };
        let some = dice.below(8) + 1;
        let end = (at + some).min(len);
        match dice.below(12) {
            0..=3 => bytes[at] = dice.byte(),
            4 | 5 => bytes[at] ^= 1 << dice.below(8),
            6 => bytes[at..end].fill(0xff),
            7 => bytes[at..end].fill(0),
            8 => bytes[at] = bytes[at].wrapping_add(1),
            // What is said here is said there as well.
            9 => {
                let there = dice.below(len - some);
                bytes.copy_within(there..there + end - at, at);
            }
            10 => drop(bytes.drain(at..end)),
            _ => bytes.truncate(at.max(8)),
        }
        if bytes.len() < 16 {
            return;
        }
    }
}

/// Looks at everything in the archive `root` as the panes and the jobs do, as far as it goes.
fn look(p: &ArchiveProvider, root: &VPath) {
    let mut folders = vec![root.clone()];
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        let Ok(entries) = list(p, &folder) else {
            continue;
        };
        for entry in entries {
            let path = folder.join(&entry.name).expect("a listed name is a name");
            let _ = p.stat(&path).expect("what is listed is there");
            let _ = (p.stat_target(&path), p.packed_size(&path), p.extras(&path));
            match entry.kind {
                EntryKind::Dir => folders.push(path),
                EntryKind::Symlink => drop(p.read_link(&path)),
                _ => files.push(path),
            }
        }
        if files.len() + folders.len() > ITEMS {
            break;
        }
    }
    files.truncate(ITEMS);
    let all: Vec<&VPath> = files.iter().collect();
    let held = p.reading(&all, false, &CancelToken::new());
    for path in &files {
        some_of(p, path);
    }
    drop(held);
    for path in files.iter().rev().take(3) {
        some_of(p, path);
    }
}

fn some_of(p: &ArchiveProvider, path: &VPath) {
    if let Ok(file) = p.open_read(path) {
        let _ = std::io::copy(&mut file.take(BYTES), &mut std::io::sink());
    }
}

/// Changes the archive `root`, in the folder `dir`, as a job would: its first item goes, the next one
/// gets another name, and one comes in. That is refused, or what stays reads as it did.
fn change(p: &ArchiveProvider, dir: &Path, root: &VPath) {
    let Ok(entries) = list(p, root) else {
        return;
    };
    let mut items = entries.iter().map(|entry| {
        let path = root.join(&entry.name).expect("a listed name is a name");
        (path, entry.kind)
    });
    let mut next = || items.next().map(|(path, _)| path);
    let changes = Changes {
        gone: next().into_iter().collect(),
        renamed: next()
            .map(|from| (from, at(root, "renamed")))
            .into_iter()
            .collect(),
        adds: true,
        ..Changes::default()
    };
    // Their names may be others after it: two that were the same are told apart.
    let small = |bytes: &Vec<u8>| bytes.len() < usize::try_from(BYTES).expect("small");
    let read_all = |paths: Vec<VPath>| -> Vec<Vec<u8>> {
        let read = |path| {
            let mut bytes = Vec::new();
            let file = p.open_read(path).ok()?;
            file.take(BYTES).read_to_end(&mut bytes).ok()?;
            Some(bytes)
        };
        paths
            .iter()
            .take(ITEMS)
            .filter_map(read)
            .filter(small)
            .collect()
    };
    let is_file = |(path, kind): (VPath, EntryKind)| (kind == EntryKind::File).then_some(path);
    let stays = read_all(items.filter_map(is_file).collect());

    let new = dir.join("new");
    let _ = std::fs::remove_file(&new);
    let to = VPath::local(&new).expect("a path");
    let into = LocalProvider::new().open_make(&to, MakeMode::New);
    let into = into.expect("a new file");
    let Ok(mut packing) = p.repack(root, into, &changes, &CancelToken::new(), &mut |_| {}) else {
        return;
    };
    make::file(&mut *packing, "new.txt", b"it came in");
    make::end(packing);
    make::replace(p, dir, root);
    let entries = list(p, root).expect("what is made is whole");
    assert_eq!(read(p, &at(root, "new.txt")).expect("read"), b"it came in");
    let path = |entry: &rf_core::Entry| {
        let path = root.join(&entry.name).expect("a listed name is a name");
        (path, entry.kind)
    };
    let now = read_all(entries.iter().map(path).filter_map(is_file).collect());
    for bytes in &stays {
        assert!(now.contains(bytes), "{} bytes are gone", bytes.len());
    }
}

/// Archives of `format` as this app makes them, not locked and locked with one of [`PASSWORDS`].
fn made(format: PackFormat, end: &str) -> [Vec<(String, Vec<u8>)>; 2] {
    let dir = tempfile::tempdir().expect("a folder");
    let how = |strength, names: Option<bool>| PackHow {
        format,
        strength,
        lock: names.map_or(Lock::None, |names| Lock::With {
            password: Password::new(PASSWORDS[0]),
            names,
        }),
    };
    let pack = |name: &str, how: PackHow| {
        let name = format!("{name}.{end}");
        let (mut to, _) = make::begin(dir.path(), &name, &how);
        make::dir(&mut *to, "d");
        make::file(&mut *to, "d/one.txt", b"some text, some text, some text");
        make::file(&mut *to, "d/noise", &noise(700));
        make::file(&mut *to, "가나다.txt", &b"x".repeat(5000));
        make::file(&mut *to, "none", b"");
        make::file(&mut *to, "two.txt", &b"another text ".repeat(9));
        make::end(to);
        let bytes = std::fs::read(dir.path().join(&name)).expect("made");
        (name, bytes)
    };
    let open = Strength::ALL.map(|each| pack(&format!("made-{each:?}"), how(each, None)));
    let locked = match format {
        PackFormat::Zip => vec![pack("made-locked", how(Strength::Fast, Some(false)))],
        PackFormat::SevenZ => vec![
            pack("made-locked", how(Strength::Fast, Some(false))),
            pack("made-hidden", how(Strength::Fast, Some(true))),
        ],
        _ => Vec::new(),
    };
    [open.into(), locked]
}

/// Reads changed ones of `seeds`, which are named for what they are, in `rounds` rounds. `mend` puts the sums right that would only say that something was changed.
fn try_out(seeds: &[(&str, Vec<u8>)], rounds: usize, mend: fn(&mut [u8])) {
    let rounds = std::env::var("DAMAGE_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(rounds);
    let dir = tempfile::tempdir().expect("a folder");
    let telling: Vec<Vec<usize>> = seeds
        .iter()
        .map(|(_, bytes)| (0..bytes.len()).filter(|&at| bytes[at] != 0).collect())
        .collect();
    for round in 0..rounds {
        let seed = round % seeds.len();
        let (name, bytes) = &seeds[seed];
        let mut bytes = bytes.clone();
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ (round as u64 + 1).wrapping_mul(0x2545_f491));
        // The first look is at the archive as it is.
        if round >= seeds.len() {
            damage(&mut bytes, &telling[seed], &mut dice);
            if dice.below(4) > 0 {
                mend(&mut bytes);
            }
        }
        let p = provider(dir.path());
        let root = put(dir.path(), name, &bytes);
        let started = Instant::now();
        let looked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for word in PASSWORDS {
                if p.unlock(&root, &Password::new(word)).is_ok() {
                    break;
                }
            }
            if round < seeds.len() {
                assert_ne!(list(&p, &root).expect("it is whole"), []);
            }
            look(&p, &root);
            // It takes longer than the look.
            if p.repacks(&root) && (round < seeds.len() || dice.below(4) == 0) {
                change(&p, dir.path(), &root);
            }
        }));
        assert!(looked.is_ok(), "round {round} of {name}");
        let took = started.elapsed();
        assert!(took < LONGEST, "round {round} of {name} took {took:?}");
    }
}

fn nothing(_: &mut [u8]) {}

/// The files among the ones the tests come with that are in `folder` and end with `end`.
fn seeds(folder: &str, end: &str) -> Vec<(String, Vec<u8>)> {
    let mut seeds: Vec<_> = std::fs::read_dir(data(folder))
        .expect("listed")
        .map(|entry| entry.expect("an entry"))
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .filter(|(name, _)| name.ends_with(end))
        .map(|(name, path)| (name, std::fs::read(path).expect("read")))
        .collect();
    seeds.sort();
    seeds
}

fn named(seeds: &[(String, Vec<u8>)]) -> Vec<(&str, Vec<u8>)> {
    seeds
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.clone()))
        .collect()
}

#[test]
fn a_changed_zip() {
    let zipped = |options: SimpleFileOptions| {
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.add_directory("d/", SimpleFileOptions::default())
            .expect("added");
        for (name, bytes) in [
            ("d/one.txt", b"some text, some text, some text".to_vec()),
            ("d/noise", noise(700)),
            ("가나다.txt", b"x".repeat(5000)),
        ] {
            zip.start_file(name, options).expect("started");
            std::io::Write::write_all(&mut zip, &bytes).expect("written");
        }
        zip.add_symlink("link", "d/one.txt", SimpleFileOptions::default())
            .expect("added");
        zip.finish().expect("made").into_inner()
    };
    let plain = SimpleFileOptions::default();
    let by = |method| zipped(plain.compression_method(method));
    let aes = plain.with_aes_encryption(AesMode::Aes256, "secret");
    let seeds = [
        ("deflated.zip", by(CompressionMethod::Deflated)),
        ("stored.zip", by(CompressionMethod::Stored)),
        ("bzip2.zip", by(CompressionMethod::Bzip2)),
        ("xz.zip", by(CompressionMethod::Xz)),
        // With little memory: getting it takes longer than the rest.
        (
            "ppmd.zip",
            zipped(
                plain
                    .compression_method(CompressionMethod::Ppmd)
                    .compression_level(Some(1)),
            ),
        ),
        ("lzma.zip", std::fs::read(data("lzma.zip")).expect("read")),
    ];
    try_out(&seeds, 2000, nothing);
    try_out(&[("aes.zip", zipped(aes))], LOCKED, nothing);
    let [open, locked] = made(PackFormat::Zip, "zip");
    try_out(&named(&open), 500, nothing);
    try_out(&named(&locked), LOCKED, nothing);
}

#[test]
fn a_changed_7z() {
    /// Puts the sum of the list right, and the one of what says where the list is.
    fn mend(bytes: &mut [u8]) {
        if bytes.len() < 32 {
            return;
        }
        let number = |at: usize| {
            let bytes = bytes[at..at + 8].try_into().expect("eight");
            usize::try_from(u64::from_le_bytes(bytes)).unwrap_or(usize::MAX)
        };
        let from = number(12).saturating_add(32);
        let listed = bytes.get(from..from.saturating_add(number(20)));
        if let Some(sum) = listed.map(crc32fast::hash) {
            bytes[28..32].copy_from_slice(&sum.to_le_bytes());
        }
        let sum = crc32fast::hash(&bytes[12..32]);
        bytes[8..12].copy_from_slice(&sum.to_le_bytes());
    }
    let (locked, open): (Vec<_>, Vec<_>) = seeds("7z", ".7z")
        .into_iter()
        .partition(|(name, _)| ["locked.7z", "hidden.7z"].contains(&name.as_str()));
    try_out(&named(&open), 2000, mend);
    try_out(&named(&locked), LOCKED, mend);
    let [open, locked] = made(PackFormat::SevenZ, "7z");
    try_out(&named(&open), 500, mend);
    try_out(&named(&locked), LOCKED, mend);
}

/// Puts the sums of the headers of a RAR right, of either version.
fn mend_rar(bytes: &mut [u8]) {
    /// A number of RAR 5 at `at`, and where it ends.
    fn number(bytes: &[u8], at: usize) -> Option<(usize, usize)> {
        let mut value = 0;
        for (nth, &byte) in bytes.get(at..)?.iter().take(5).enumerate() {
            value |= usize::from(byte & 0x7f) << (7 * nth);
            if byte & 0x80 == 0 {
                return Some((value, at + nth + 1));
            }
        }
        None
    }
    fn block_of_5(bytes: &mut [u8], at: usize) -> Option<usize> {
        let (len, from) = number(bytes, at + 4)?;
        let end = from.checked_add(len)?;
        let sum = crc32fast::hash(bytes.get(at + 4..end)?);
        bytes[at..at + 4].copy_from_slice(&sum.to_le_bytes());
        let (_, at) = number(bytes, from)?;
        let (flags, at) = number(bytes, at)?;
        let (_, at) = if flags & 1 == 0 {
            (0, at)
        } else {
            number(bytes, at)?
        };
        let (data, _) = if flags & 2 == 0 {
            (0, at)
        } else {
            number(bytes, at)?
        };
        end.checked_add(data)
    }
    fn block_of_4(bytes: &mut [u8], at: usize) -> Option<usize> {
        let head = bytes.get(at..at + 11)?;
        let two = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
        let len = usize::from(two(5)).max(7);
        let data = if two(3) & 0x8000 == 0 {
            0
        } else {
            usize::from(two(7)) + (usize::from(two(9)) << 16)
        };
        let sum = crc32fast::hash(bytes.get(at + 2..at + len)?).to_le_bytes();
        bytes[at..at + 2].copy_from_slice(&sum[..2]);
        at.checked_add(len)?.checked_add(data)
    }
    let five = bytes.get(6) == Some(&1);
    let mut at = Some(if five { 8 } else { 7 });
    while let Some(block) = at {
        at = if five {
            block_of_5(bytes, block)
        } else {
            block_of_4(bytes, block)
        };
    }
}

#[test]
fn a_changed_rar() {
    let mut seeds = seeds("rar", ".rar");
    // The first of several volumes only says that the next one is missing.
    seeds.retain(|(name, _)| !name.contains(".part") && name != "old.rar");
    let (locked, open): (Vec<_>, Vec<_>) = seeds
        .into_iter()
        .partition(|(name, _)| name.contains("encrypt"));
    try_out(&named(&open), 1000, mend_rar);
    try_out(&named(&locked), LOCKED, mend_rar);
}

#[test]
fn a_changed_tar() {
    /// Puts the sum of each header right.
    fn mend(bytes: &mut [u8]) {
        for block in bytes.as_chunks_mut::<512>().0 {
            if &block[257..262] == b"ustar" {
                block[148..156].fill(b' ');
                let sum: u32 = block.iter().map(|&byte| u32::from(byte)).sum();
                block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            }
        }
    }
    let mut seeds: Vec<(String, Vec<u8>)> = seeds("", ".tar.gz")
        .into_iter()
        .map(|(name, packed)| {
            let mut bytes = Vec::new();
            let mut tar = flate2::read::GzDecoder::new(&packed[..]);
            tar.read_to_end(&mut bytes).expect("unpacked");
            (name.replace(".gz", ""), bytes)
        })
        .collect();
    let mut tar = tar::Builder::new(Vec::new());
    let long = format!("{}/{}", "folder".repeat(20), "name".repeat(30));
    for name in ["d/one.txt", long.as_str(), "d/two.txt"] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(700);
        tar.append_data(&mut header, name, &noise(700)[..])
            .expect("added");
    }
    let mut header = tar::Header::new_ustar();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    tar.append_link(&mut header, "link", "d/one.txt")
        .expect("added");
    seeds.push(("long.tar".into(), tar.into_inner().expect("a tar")));
    let [mut ours, _] = made(PackFormat::Tar, "tar");
    seeds.extend(ours.pop());
    try_out(&named(&seeds), 2000, mend);
}

/// What packs a tar or a single file, changed itself.
#[test]
fn a_changed_packed_file() {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(3000);
    tar.append_data(&mut header, "one.txt", &noise(1000).repeat(3)[..])
        .expect("added");
    let tar = tar.into_inner().expect("a tar");
    let mut xz = Vec::new();
    let options = lzma_rust2::XzOptions::with_preset(1);
    let mut to = lzma_rust2::XzWriter::new(&mut xz, options).expect("options");
    std::io::Write::write_all(&mut to, &tar).expect("packed");
    to.finish().expect("packed");
    let mut bzip2 = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    std::io::Write::write_all(&mut bzip2, &tar).expect("packed");
    let mut lz4 = lz4_flex::frame::FrameEncoder::new(Vec::new());
    std::io::Write::write_all(&mut lz4, &tar).expect("packed");
    let level = ruzstd::encoding::CompressionLevel::Fastest;
    let seeds = [
        ("a.tar.gz", gzip(&tar)),
        ("a.tar.xz", xz),
        ("a.tar.bz2", bzip2.finish().expect("packed")),
        ("a.tar.lz4", lz4.finish().expect("packed")),
        (
            "a.tar.zst",
            ruzstd::encoding::compress_to_vec(&tar[..], level),
        ),
        ("one.txt.gz", gzip(b"some text, some text, some text")),
    ];
    try_out(&seeds, 2000, nothing);
}

#[test]
fn a_changed_disc() {
    let seeds: Vec<(String, Vec<u8>)> = seeds("disc", ".iso.gz")
        .into_iter()
        .map(|(name, packed)| {
            let mut bytes = Vec::new();
            let mut image = flate2::read::GzDecoder::new(&packed[..]);
            image.read_to_end(&mut bytes).expect("unpacked");
            (name.replace(".gz", ""), bytes)
        })
        .collect();
    try_out(&named(&seeds), 1500, nothing);
}

#[test]
fn a_changed_cab() {
    let seeds = seeds("cab", ".cab");
    try_out(&named(&seeds), 2000, nothing);
}
