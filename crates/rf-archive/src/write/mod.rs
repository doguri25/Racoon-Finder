//! Archives being made: what [`rf_vfs::Packing`] is for each format.

use std::io::{self, Read, Write};
use std::num::NonZeroUsize;

use rf_core::{ArchiveProblem, Attributes, Entry};
use rf_vfs::{
    CancelToken, LinkTarget, Lock, MakeStream, PackError, PackFormat, PackHow, Packing, Password,
    Strength,
};
use unicode_normalization::UnicodeNormalization;

use crate::changes::Fates;
use crate::index::Item;
use crate::sevenz::SevenZ;
use crate::zip::Zip;

mod packed;
mod re7z;
mod rezip;
mod sevenz;
mod tar;
mod zip;

/// How many bytes go from a file into an archive at a time.
const CHUNK: usize = 128 << 10;
/// A file up to this size is read before anything of it is written, where a format cannot take back
/// what it has written, or says the size in front.
const SMALL: usize = 4 << 20;

/// How LZMA2 packs, for 7z and xz.
struct Lzma {
    /// The setting of `xz` that the rest is taken from.
    level: u32,
    /// How far it looks back.
    dict: u32,
    /// How much one thread packs at a time.
    piece: u64,
    threads: u32,
}

impl Lzma {
    /// The settings for `strength`, on as many threads as there are within about 1 GB of memory:
    /// one takes up to 11 times what it looks back, and two pieces.
    ///
    /// 400 MB of source texts and programs, on four processors: 48 MB in 7 seconds, 43 MB in 18,
    /// and 35 MB in 150. The setting 6 of `xz`, which is its usual one, makes 39 MB in 98.
    fn of(strength: Strength) -> Lzma {
        let (level, dict, piece, most) = match strength {
            Strength::Store => (0, 1, 4, 8),
            Strength::Fast => (1, 1, 4, 8),
            Strength::Normal => (3, 8, 16, 8),
            Strength::Best => (9, 32, 32, 3),
        };
        let threads = u32::try_from(threads()).unwrap_or(most);
        Lzma {
            level,
            dict: dict << 20,
            piece: piece << 20,
            threads: threads.min(most),
        }
    }
}

/// How many threads can run at once.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

/// An archive made in `into` as `how` says.
pub(crate) fn start(
    into: Box<dyn MakeStream>,
    how: &PackHow,
    cancel: &CancelToken,
) -> io::Result<Box<dyn Packing>> {
    // It would be an open archive that was asked to be a locked one.
    let forgotten = how.lock == Lock::Forgotten;
    if forgotten || how.lock.is_locked() && !how.format.takes_password() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(match how.format {
        PackFormat::Zip => Box::new(zip::ZipPacking::new(into, how)),
        PackFormat::SevenZ => Box::new(sevenz::SevenZPacking::new(into, how, cancel)?),
        PackFormat::Tar | PackFormat::TarGz | PackFormat::TarXz | PackFormat::TarZst => {
            Box::new(tar::TarPacking::new(into, how)?)
        }
    })
}

/// How an archive that is there is made again.
pub(crate) struct Anew<'a> {
    pub(crate) items: &'a [Item],
    pub(crate) fates: &'a Fates,
    /// The passwords that were right, the likeliest first.
    pub(crate) passwords: &'a [Password],
    /// Whether new items come.
    pub(crate) adds: bool,
    pub(crate) cancel: &'a CancelToken,
    /// Told of the bytes that are done with.
    pub(crate) moved: &'a mut dyn FnMut(u64),
}

impl Anew<'_> {
    /// The lock for new items: the one the archive has on others.
    fn lock(&self) -> io::Result<Lock> {
        let locked = |item: &Item| item.attributes.contains(Attributes::ENCRYPTED);
        if !self.adds || !self.items.iter().any(locked) {
            return Ok(Lock::None);
        }
        let password = self.passwords.first().cloned();
        let password = password.ok_or(ArchiveProblem::PasswordNeeded)?;
        Ok(Lock::With {
            password,
            names: false,
        })
    }
}

/// The zip `zip` made again in `into`.
pub(crate) fn again_as_zip(
    zip: &Zip,
    into: Box<dyn MakeStream>,
    anew: &mut Anew<'_>,
) -> io::Result<Box<dyn Packing>> {
    let how = PackHow {
        lock: anew.lock()?,
        ..PackHow::default()
    };
    let (into, kept) = rezip::start(zip, into, anew)?;
    Ok(Box::new(zip::ZipPacking::behind(kept, into, &how)))
}

/// The 7z `old` made again in `into`.
pub(crate) fn again_as_7z(
    old: &SevenZ,
    into: Box<dyn MakeStream>,
    anew: &mut Anew<'_>,
) -> io::Result<Box<dyn Packing>> {
    Ok(Box::new(re7z::start(old, into, anew)?))
}

/// What was read of a file before anything of it is written.
enum Held {
    /// All of it.
    All(Vec<u8>),
    /// Its start: it has more than [`SMALL`] bytes.
    Start(Vec<u8>),
}

/// Reads a file up to its end, or up to the first byte over [`SMALL`].
fn held(entry: &Entry, from: &mut dyn Read) -> Result<Held, PackError> {
    let expected = usize::try_from(entry.size).map_or(SMALL, |size| size.min(SMALL));
    let mut bytes = Vec::with_capacity(expected + 1);
    let most = SMALL as u64 + 1;
    from.take(most)
        .read_to_end(&mut bytes)
        .map_err(PackError::Item)?;
    Ok(if bytes.len() > SMALL {
        Held::Start(bytes)
    } else {
        Held::All(bytes)
    })
}

/// Keeps the error a file gave while it was read, which a library mixes with its own.
struct Caught<'a> {
    from: &'a mut dyn Read,
    error: Option<io::Error>,
}

impl<'a> Caught<'a> {
    fn new(from: &'a mut dyn Read) -> Caught<'a> {
        Caught { from, error: None }
    }
}

impl Read for Caught<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.from.read(buf) {
                Ok(len) => return Ok(len),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    let told = error.kind().into();
                    self.error = Some(error);
                    return Err(told);
                }
            }
        }
    }
}

/// The path of an item as it is written: its names, composed (macOS decomposes them, and another
/// system shows such a name in pieces), with `/` between them.
fn path_of(name: &[String]) -> String {
    let mut path = String::new();
    for part in name {
        if !path.is_empty() {
            path.push('/');
        }
        path.extend(part.nfc());
    }
    path
}

/// Where a link leads, as it is written: composed as the names are, and with `/` between them.
fn target_of(link: &LinkTarget) -> Result<String, PackError> {
    let Some(target) = link.target.to_str() else {
        return Err(refused("the link leads to a name that is not text"));
    };
    let target: String = target.nfc().collect();
    Ok(if cfg!(windows) {
        target.replace('\\', "/")
    } else {
        target
    })
}

/// Puts everything `from` gives into `to`. An error of `from` is the item's, one of `to` the
/// archive's.
fn pour(from: &mut dyn Read, to: &mut impl Write) -> Result<u64, PackError> {
    let mut bytes = vec![0; CHUNK];
    let mut poured = 0;
    loop {
        let len = match from.read(&mut bytes) {
            Ok(0) => return Ok(poured),
            Ok(len) => len,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(PackError::Item(error)),
        };
        to.write_all(&bytes[..len]).map_err(PackError::Archive)?;
        poured += len as u64;
    }
}

/// The error of an item that the format cannot hold.
fn refused(why: impl Into<String>) -> PackError {
    PackError::Item(io::Error::new(io::ErrorKind::InvalidInput, why.into()))
}

/// Whether a file of the name `name` holds bytes that no packing makes smaller, so that trying is
/// only time spent.
fn is_packed_already(name: &str) -> bool {
    /// Pictures, sound, films, archives, and documents that are archives inside.
    const PACKED: [&str; 38] = [
        "7z", "aac", "apk", "avif", "br", "bz2", "cab", "docx", "epub", "flac", "gif", "gz",
        "heic", "heif", "hwpx", "jar", "jpeg", "jpg", "lz4", "m4a", "m4v", "mkv", "mov", "mp3",
        "mp4", "odt", "ogg", "opus", "png", "pptx", "rar", "tgz", "webm", "webp", "xlsx", "xz",
        "zip", "zst",
    ];
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    PACKED.contains(&&*extension.to_ascii_lowercase())
}
