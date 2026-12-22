//! RAR of every version: the lists and the items are read by `rars`.
//!
//! One that is in volumes has a list in each file; together they are one archive here, whichever of
//! the files is opened. In a solid archive the items are packed as one stream, a [`Run`] of ours.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use rars::read_session::ReadSession;
use rars::volume_name::{self, VolumeNaming};
use rars::volume_order::VolumeOrder;
use rars::{
    ArchiveFamily, ArchiveMember, ArchiveReadOptions, AttrSource, Error, ErrorKind, ExtractedLink,
    VolumeMembers,
};
use rf_core::{ArchiveProblem, Attributes, EntryKind};
use rf_vfs::{CancelToken, Password};

use crate::index::{Item, Items, MAX_ITEMS, RawName};
use crate::pass::{Run, Way};
use crate::relay::Relay;
use crate::source::{Parts, Source};
use crate::stream::{Backend, damaged, unlocked};

/// What a file starts with, one for all versions since 1.5 and one for those before.
pub(crate) const STARTS: [&[u8]; 2] = [b"Rar!\x1a\x07", b"RE~^"];

/// The most memory unpacking takes for what came before. An archive says how much it needs, true
/// or not.
const MEMORY: u64 = 2 << 30;
/// How many bytes the lists can have.
const LIST_BYTES: u64 = 1 << 30;
/// How much of a locked item is read to see whether a password is right.
const FIRST: u64 = 64 << 10;

/// Opens the file of this name that lies beside the archive; `None` when it is not there.
pub(crate) type Beside<'a> = dyn FnMut(&OsStr) -> io::Result<Option<Parts>> + 'a;

/// The list of the RAR in `parts` and in the other volumes `beside` it, and what opens its items.
/// `name` is the name of the file, and `passwords` are for a list that is locked itself.
pub(crate) fn open(
    parts: &Parts,
    name: &OsStr,
    beside: &mut Beside<'_>,
    passwords: &[Password],
    cancel: &CancelToken,
) -> io::Result<(Items, Arc<dyn Backend>)> {
    let set = match Set::read(parts, name, beside, None, cancel) {
        Err(error) if ArchiveProblem::of(&error) == Some(ArchiveProblem::PasswordNeeded) => {
            unlocked(passwords, |password| {
                let set = Set::read(parts, name, beside, Some(password), cancel);
                set.map_err(of_password)
            })?
        }
        set => set?,
    };
    set.volumes.rest();
    let mut items = Items::default();
    let mut members = Vec::with_capacity(set.members.members().len());
    let mut links = HashMap::new();
    for (member, place) in set.members.members().iter().zip(set.members.places()) {
        let (item, same_as) = item_of(member);
        if let Some(target) = same_as {
            links.insert(members.len(), target);
        }
        members.push(Member {
            name: sum(&member.meta.name),
            volume: place.first_volume,
            at: place.index_in_volume,
            last: place.last_volume.unwrap_or(place.first_volume),
            has_bytes: member.meta.has_payload(),
            locked: member.meta.is_encrypted,
        });
        items.push(item)?;
    }
    let same = items.second_names(&links);
    let backend = Rar {
        solid: set.archives.iter().any(rars::Archive::is_solid),
        archives: set.archives.into(),
        volumes: set.volumes,
        members: members.into(),
        same,
    };
    Ok((items, Arc::new(backend)))
}

fn options(password: Option<&str>) -> ArchiveReadOptions<'_> {
    ArchiveReadOptions::with_optional_password(password.map(str::as_bytes))
        .with_max_header_count(MAX_ITEMS.try_into().unwrap_or(u64::MAX))
        .with_max_header_bytes(LIST_BYTES)
        .with_max_rar50_dictionary_bytes(MEMORY)
}

/// A volume as `rars` has it.
struct Open {
    source: Source,
    /// Ends the reading of the list; nothing after it.
    cancel: Option<CancelToken>,
}

/// The file of a volume. `rars` holds on to it for as long as the archive is known, so it is closed
/// when nothing is read ([`Volumes::rest`]).
#[derive(Clone)]
struct Volume(Arc<Mutex<Open>>);

impl Volume {
    fn new(parts: &Parts, cancel: &CancelToken) -> Volume {
        Volume(Arc::new(Mutex::new(Open {
            source: parts.reader(),
            cancel: Some(cancel.clone()),
        })))
    }

    fn open(&self) -> MutexGuard<'_, Open> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Read for Volume {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut open = self.open();
        if open.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(io::Error::other("cancelled"));
        }
        open.source.read(buf)
    }
}

impl Seek for Volume {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.open().source.seek(to)
    }
}

/// The files of a set.
#[derive(Clone)]
struct Volumes(Arc<[Volume]>);

impl Volumes {
    /// Closes the files. One that is still read opens again by itself.
    fn rest(&self) {
        for volume in &*self.0 {
            let mut open = volume.open();
            open.cancel = None;
            open.source.close();
        }
    }
}

/// Closes the files when what reads them is done.
struct Rest(Volumes);

impl Drop for Rest {
    fn drop(&mut self) {
        self.0.rest();
    }
}

/// The volumes of an archive with their lists: one for an archive that is one file.
struct Set {
    volumes: Volumes,
    archives: Vec<rars::Archive>,
    members: VolumeMembers,
}

impl Set {
    fn read(
        parts: &Parts,
        name: &OsStr,
        beside: &mut Beside<'_>,
        password: Option<&Password>,
        cancel: &CancelToken,
    ) -> io::Result<Set> {
        let mut session = ReadSession::new(options(password.map(Password::text)));
        let mut read = |parts: &Parts| {
            let volume = Volume::new(parts, cancel);
            let archive = session.read_reader(volume.clone()).map_err(problem)?;
            Ok::<_, io::Error>((volume, archive))
        };
        let missing = || io::Error::from(ArchiveProblem::PartMissing);
        let mut name = PathBuf::from(name);
        let (mut volume, mut archive) = read(parts)?;
        if archive.is_volume() {
            if let Some(first) = first_volume(&name) {
                let parts = beside(&first)?.ok_or_else(missing)?;
                (volume, archive) = read(&parts)?;
                name = first.into();
            }
            if archive.is_first_volume() == Some(false) {
                return Err(missing());
            }
        }
        let mut order = VolumeOrder::after(&archive);
        let mut members = VolumeMembers::new();
        let mut volumes = Vec::new();
        let mut archives = Vec::new();
        loop {
            members.push(&archive).map_err(problem)?;
            // Old versions do not say whether there is more.
            let goes_on = archive.has_next_volume();
            volumes.push(volume);
            archives.push(archive);
            if goes_on == Some(false) {
                break;
            }
            let next = archives[0].volume_path(&name, archives.len());
            let next = match next.as_deref().and_then(Path::file_name) {
                Some(next) => beside(next)?,
                None => None,
            };
            let Some(parts) = next else {
                if goes_on == Some(true) || members.is_pending() {
                    return Err(missing());
                }
                break;
            };
            (volume, archive) = read(&parts)?;
            order.next(&archive).map_err(problem)?;
        }
        Ok(Set {
            volumes: Volumes(volumes.into()),
            archives,
            members,
        })
    }
}

/// The name of the first volume of the set that `name` is a later one of.
fn first_volume(name: &Path) -> Option<OsString> {
    let volume = volume_name::parse(name).filter(|volume| volume.index != Some(0))?;
    volume.index?;
    let first = match volume.naming {
        VolumeNaming::Part => volume_name::part_style(name, 0, volume.width)?,
        VolumeNaming::Old => {
            let extension = name.extension()?.as_encoded_bytes();
            let small = extension.first().is_some_and(u8::is_ascii_lowercase);
            name.with_extension(if small { "rar" } else { "RAR" })
        }
    };
    first.file_name().map(OsStr::to_owned)
}

/// `member` as an item, and the name of the one it is another name or a copy of.
fn item_of(member: &ArchiveMember) -> (Item, Option<RawName>) {
    let raw = |bytes: &[u8], is_text: bool| match std::str::from_utf8(bytes) {
        Ok(text) if is_text => RawName::Text(text.into()),
        _ => RawName::Bytes(bytes.into()),
    };
    let meta = &member.meta;
    let bits = u32::try_from(meta.file_attr).unwrap_or(0);
    let source = meta.attr_source();
    let mode = (source == AttrSource::Unix).then_some(bits);
    let mut link = None;
    let mut same_as = None;
    let mut kind = match mode.map_or(0, |mode| mode & 0o170_000) {
        _ if meta.is_directory => EntryKind::Dir,
        0o120_000 => EntryKind::Symlink,
        0 | 0o040_000 | 0o100_000 => EntryKind::File,
        _ => EntryKind::Other,
    };
    if let Some(leads) = member.readable_redirection() {
        let target = &leads.target_name;
        match leads.redirection_type {
            1 => (kind, link) = (EntryKind::Symlink, Some(raw(target, true))),
            // Of Windows: a link or a junction.
            2 | 3 => {
                let target: Vec<u8> = target
                    .iter()
                    .map(|&byte| if byte == b'\\' { b'/' } else { byte })
                    .collect();
                (kind, link) = (EntryKind::Symlink, Some(raw(&target, true)));
            }
            _ => same_as = Some(raw(target, true)),
        }
    } else if meta.is_redirection {
        kind = EntryKind::Other;
    }
    let mut item = Item::new(raw(&meta.name, member.name_is_unicode()), kind);
    item.backslash = meta.family != ArchiveFamily::Rar50Plus;
    item.link = link.map(Box::new);
    item.size = meta.unpacked_size;
    let times = member.times().unwrap_or_default();
    let time = |time: Option<rars::Timestamp>| SystemTime::try_from(time?).ok();
    item.modified = time(times.modified);
    item.created = time(times.created);
    item.accessed = time(times.accessed);
    match source {
        AttrSource::Dos => item.set_dos_attributes(bits),
        _ => item.set_unix_mode(mode),
    }
    if meta.is_encrypted {
        item.attributes |= Attributes::ENCRYPTED;
    }
    (item, same_as)
}

/// What `error` says of the archive.
#[allow(clippy::needless_pass_by_value, reason = "it maps errors")]
fn problem(error: Error) -> io::Error {
    match error.kind() {
        ErrorKind::PasswordRequired => ArchiveProblem::PasswordNeeded.into(),
        ErrorKind::BadPassword => ArchiveProblem::PasswordWrong.into(),
        ErrorKind::UnsupportedFeature | ErrorKind::UnsupportedFormat => {
            io::ErrorKind::Unsupported.into()
        }
        ErrorKind::ResourceLimit => io::ErrorKind::OutOfMemory.into(),
        _ => match of_the_file(&error) {
            Some(error) => error,
            None => ArchiveProblem::Damaged.into(),
        },
    }
}

/// The error of the archive's file that is behind `error`: the drive is gone, or the file is
/// another one.
fn of_the_file(error: &Error) -> Option<io::Error> {
    let mut behind: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = behind {
        if let Some(error) = error.downcast_ref::<io::Error>() {
            if let Some(problem) = ArchiveProblem::of(error) {
                return Some(problem.into());
            }
            if let Some(code) = error.raw_os_error() {
                return Some(io::Error::from_raw_os_error(code));
            }
        }
        behind = error.source();
    }
    None
}

/// An error in what a password opened: before anything was right it is one of the password.
fn of_password(error: io::Error) -> io::Error {
    match ArchiveProblem::of(&error) {
        Some(ArchiveProblem::Damaged) => ArchiveProblem::PasswordWrong.into(),
        _ => error,
    }
}

/// The name of a member as a number: a run finds its members by them.
fn sum(name: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

struct Member {
    name: u64,
    /// The volume it starts in, its place there, and the volume it ends in.
    volume: usize,
    at: usize,
    last: usize,
    has_bytes: bool,
    locked: bool,
}

struct Rar {
    volumes: Volumes,
    archives: Arc<[rars::Archive]>,
    members: Arc<[Member]>,
    solid: bool,
    /// The members that are other names of one, and that one.
    same: HashMap<usize, usize>,
}

impl fmt::Debug for Rar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rar")
            .field("volumes", &self.archives.len())
            .field("members", &self.members.len())
            .field("solid", &self.solid)
            .finish_non_exhaustive()
    }
}

impl Rar {
    /// The member with the bytes of the item `at`.
    fn first_name(&self, at: usize) -> usize {
        self.same.get(&at).copied().unwrap_or(at)
    }

    /// Goes through everything in these volumes that starts and ends in them.
    fn go(&self, of: RangeInclusive<usize>, password: Option<&Password>) -> io::Result<Relay> {
        let first = *of.start();
        let mut archives = self.archives[of].to_vec();
        rars::drop_incomplete_members(&mut archives);
        let members = Arc::clone(&self.members);
        let password = password.map(|password| password.text().to_owned());
        let rest = Rest(self.volumes.clone());
        Relay::start(move |feed| {
            let _rest = rest;
            let next = Cell::new(members.partition_point(|member| member.volume < first));
            // How many locked members it is past or at: past the first one the password is right.
            let locked = Cell::new(0);
            // `rars` knows a member by its name, and goes through them in the order of the list.
            let come_to = |name: &[u8]| {
                let name = sum(name);
                let ahead = members[next.get()..]
                    .iter()
                    .position(|member| member.name == name)
                    .ok_or(Error::InvalidHeader("a member the list does not have"))?;
                let at = next.get() + ahead;
                next.set(at + 1);
                locked.set(locked.get() + usize::from(members[at].locked));
                feed.item(at).map_err(Error::from)
            };
            let file = |meta: &rars::ExtractedEntryMeta| {
                come_to(&meta.name)?;
                Ok(Box::new(feed.writer()) as Box<dyn Write>)
            };
            let link = |meta: &rars::ExtractedEntryMeta, link: ExtractedLink<'_>| {
                come_to(&meta.name)?;
                Ok(feed.all_of(&mut link.target())?)
            };
            let options = options(password.as_deref());
            let done = match &*archives {
                [archive] => archive.extract_with_links(options, file, link),
                set => rars::extract_volumes_with_links(set, options, file, link),
            };
            done.map_err(|error| match problem(error) {
                error
                    if locked.get() > 1
                        && ArchiveProblem::of(&error) == Some(ArchiveProblem::PasswordWrong) =>
                {
                    ArchiveProblem::Damaged.into()
                }
                error => error,
            })
        })
    }

    /// Opens a member that can be read without the ones in front of it.
    fn alone(&self, at: usize, password: Option<&Password>) -> io::Result<Box<dyn Read + Send>> {
        let member = &self.members[at];
        if member.volume != member.last {
            let mut run = self.go(member.volume..=member.last, password)?;
            while let Some(now) = run.advance()? {
                if now == at {
                    return Ok(Box::new(run));
                }
            }
            return Err(ArchiveProblem::Damaged.into());
        }
        let options = options(password.map(Password::text));
        let opened = self.archives[member.volume].open_member(member.at, options);
        Ok(Box::new(Alone {
            from: opened.map_err(problem)?,
            _rest: Rest(self.volumes.clone()),
        }))
    }
}

/// A member that is read by itself.
struct Alone {
    from: rars::MemberReader,
    /// After the reader, which is still reading.
    _rest: Rest,
}

impl Read for Alone {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.from.read(buf).map_err(|error| {
            let told = error.get_ref().and_then(|error| error.downcast_ref());
            match told {
                Some(error) => problem(Error::clone(error)),
                None => damaged(error),
            }
        })
    }
}

impl Backend for Rar {
    fn open(&self, at: usize, passwords: &[Password]) -> io::Result<Box<dyn Read + Send>> {
        let at = self.first_name(at);
        let member = &self.members[at];
        if !member.has_bytes {
            return Ok(Box::new(io::empty()));
        }
        if !member.locked {
            return self.alone(at, None);
        }
        unlocked(passwords, |password| {
            let mut from = self.alone(at, Some(password))?;
            let mut first = Vec::new();
            from.by_ref().take(FIRST).read_to_end(&mut first)?;
            Ok(Box::new(Cursor::new(first).chain(from)) as Box<dyn Read + Send>)
        })
    }

    fn way(&self, at: usize) -> Way {
        let at = self.first_name(at);
        if self.solid && self.members[at].has_bytes {
            Way::In { run: 0, at }
        } else {
            Way::Alone
        }
    }

    fn start(&self, _: usize, passwords: &[Password]) -> io::Result<Box<dyn Run>> {
        let all = 0..=self.archives.len() - 1;
        let relay = if self.members.iter().any(|member| member.locked) {
            unlocked(passwords, |password| self.go(all.clone(), Some(password)))?
        } else {
            self.go(all, None)?
        };
        Ok(Box::new(relay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_volume_is_found_by_the_name_of_another() {
        for (name, first) in [
            ("a.part1.rar", None),
            ("a.part01.rar", None),
            ("a.rar", None),
            ("a.part3.rar", Some("a.part1.rar")),
            ("사진.part012.RAR", Some("사진.part001.RAR")),
            ("a.r00", Some("a.rar")),
            ("a.b.R17", Some("a.b.RAR")),
            ("a.s05", Some("a.rar")),
            ("a.part0.rar", None),
            ("a.txt", None),
        ] {
            let found = first_volume(Path::new(name));
            assert_eq!(found.as_deref(), first.map(OsStr::new), "{name}");
        }
    }
}
