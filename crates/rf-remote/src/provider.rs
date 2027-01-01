//! The provider of `remote://`: every server that somebody has saved a connection to, as folders and files.
//!
//! The name of the connection is the authority of a path. Nothing is connected to before the first thing is
//! asked of it, and what is asked blocks until the server answers, somebody cancels it, or it takes too long.

use std::fmt::Debug;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use rf_core::{Entry, EntryKind, Error, RemoteProblem, Result, Scheme, Secret, VPath};
use rf_platform::{DiskId, Mount, internet_mark, not_a_regular_file};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, Extras, LinkTarget, MetadataPatch,
    Password, Provider, ReadStream, RenameMode, Shortcut, WatchHandle, WatchSink, WriteMode,
    WriteStream,
};

use crate::answers::Fault;
use crate::pool::{Pool, Way, lock, told};
use crate::profile::{Print, Profile, ProfileId, Service, id_of, root_of};
pub use crate::rename::left_aside;
use crate::rename::{blamed, can_be_renamed};
pub use crate::session::Question;
use crate::session::{At, Opens, Put, Session, Target, size_of};
use crate::stop::Stop;
use crate::streams::{Reader, Writer};
use crate::wait::{Clock, whole_file};
use crate::work::{Work, count_start};

/// How much of what was sent may be missing after a break, of a server that was not asked yet.
const MAYBE_MISSING: u64 = 1024 * 1024;

/// The connections that somebody has saved.
pub trait Book: Send + Sync + Debug {
    /// This is asked for with everything that is done on a server, and by several threads: it is to come
    /// from memory.
    fn profile(&self, id: &ProfileId) -> Option<Arc<Profile>>;

    /// The password or the passphrase that is kept for `profile`. It is asked for only when a connection is
    /// made, as the system may ask the person. What was kept for another server or another user is none:
    /// [`Profile::opened`] tells.
    fn secret(&self, profile: &Profile) -> Option<Secret>;
}

/// How a server is, as far as that is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Nobody is connected to it, and nobody has tried in vain.
    Off,
    On,
    /// It cannot be reached. Nobody tries again before then.
    Lost {
        again_at: Instant,
    },
}

/// What came of a test of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tested {
    /// How many items are in the folder that it begins with.
    pub items: usize,
    /// Whether the files there can have the times of those they are copies of.
    pub keeps_times: bool,
    /// The print of the server, where it has one: to be kept with the connection.
    pub trusted: Option<Print>,
}

/// Makes the connections of the protocols that are built in.
#[derive(Debug, Default)]
struct BuiltIn {
    #[cfg(feature = "ftp")]
    ftp: crate::ftp::Ftp,
    #[cfg(feature = "sftp")]
    sftp: crate::sftp::Sftp,
}

impl Opens for BuiltIn {
    fn open(&self, to: &Target<'_>, stop: &Stop) -> io::Result<Box<dyn Session>> {
        match to.profile.service {
            #[cfg(feature = "dav")]
            Service::Dav { tls } => crate::dav::open(to, tls, stop),
            #[cfg(feature = "ftp")]
            Service::Ftp | Service::Ftps => self.ftp.open(to, stop),
            #[cfg(feature = "sftp")]
            Service::Sftp => self.sftp.open(to, stop),
            #[cfg(not(all(feature = "dav", feature = "ftp", feature = "sftp")))]
            _ => {
                // Without any of them nobody else has a use for it.
                let _ = stop;
                Err(RemoteProblem::NotThatService.into())
            }
        }
    }

    #[cfg(feature = "sftp")]
    fn hang_up(&self, profile: Option<&Profile>) {
        self.sftp.hang_up(profile);
    }
}

/// See the [module](self).
#[derive(Debug)]
pub struct RemoteProvider {
    pool: Arc<Pool>,
}

impl RemoteProvider {
    pub fn new(book: Arc<dyn Book>) -> Arc<RemoteProvider> {
        Self::with(book, Box::<BuiltIn>::default(), Clock::default())
    }

    pub(crate) fn with(
        book: Arc<dyn Book>,
        opens: Box<dyn Opens>,
        clock: Clock,
    ) -> Arc<RemoteProvider> {
        Arc::new(RemoteProvider {
            pool: Pool::new(book, opens, clock),
        })
    }

    /// The services that are built in. No other is to be offered.
    pub fn services() -> &'static [Service] {
        &[
            #[cfg(feature = "sftp")]
            Service::Sftp,
            #[cfg(feature = "ftp")]
            Service::Ftps,
            #[cfg(feature = "dav")]
            Service::Dav { tls: true },
            #[cfg(feature = "ftp")]
            Service::Ftp,
            #[cfg(feature = "dav")]
            Service::Dav { tls: false },
        ]
    }

    /// Connects with what is in `profile`, signs in and lists the folder it begins with. Nothing of it is
    /// kept, but for the [`question`](Self::question).
    pub fn test(
        &self,
        profile: &Profile,
        secret: Option<&Secret>,
        cancel: &CancelToken,
    ) -> Result<Tested> {
        let tried = self.pool.try_out(profile, secret, cancel, |session| {
            let items = count_start(profile, session)?;
            Ok((items, session.can().keeps_times))
        });
        let ((items, keeps_times), trusted) = tried.map_err(told("test", &profile.root()))?;
        Ok(Tested {
            items,
            keeps_times,
            trusted,
        })
    }

    /// What a person has to decide before the connection `id` can be made, or tested. Nothing secret was
    /// sent yet.
    pub fn question(&self, id: &ProfileId) -> Option<Question> {
        self.pool.question(id)
    }

    /// The print of the server that is connected to, where it has one. It can be another than the profile
    /// has, when the system vouches for the new one: then it is to be kept.
    pub fn trusted(&self, id: &ProfileId) -> Option<Print> {
        self.pool.look_at(id, |server| server.trusted).flatten()
    }

    /// What the folder `dir` had in it when it was last listed, if nothing was changed in it since from
    /// here. For the eyes only: what is done to files asks the server.
    pub fn remembered(&self, dir: &VPath) -> Option<Arc<[Entry]>> {
        let folder = lock(&self.pool.seen).get(dir)?;
        Some(folder.entries)
    }

    /// How many items were left out of that list, for a name that leads out of the folder.
    pub fn left_out(&self, dir: &VPath) -> usize {
        let folder = lock(&self.pool.seen).get(dir);
        folder.map_or(0, |folder| folder.left_out)
    }

    /// The tag that the server has for the file `path` now: another one once somebody has changed the file,
    /// even when its size and its time are the same. None where it has none, as with FTP and SFTP.
    pub fn tag(&self, path: &VPath) -> Result<Option<String>> {
        self.on("stat", path, |work, way| {
            let tag = work.read(|session| session.tag(At(way)));
            tag.map_err(|fault| work.why_not(way, fault))
        })
    }

    /// Has the next rename that is to replace the file `path` do so only while it has this `tag`, and else
    /// fail with `AlreadyExists`. None takes that back.
    pub fn replaces_only(&self, path: &VPath, tag: Option<String>) {
        let mut tags = lock(&self.pool.tags);
        match tag {
            Some(tag) => drop(tags.insert(path.clone(), tag)),
            None => drop(tags.remove(path)),
        }
    }

    pub fn state(&self, id: &ProfileId) -> Link {
        self.pool.state_of(id)
    }

    /// Has `tell` called when the [`state`](Self::state) of a server is another, on the thread that has
    /// noticed it. It must not wait for anything.
    pub fn on_change(&self, tell: Box<dyn Fn(&ProfileId) + Send + Sync>) {
        self.pool.on_change(tell.into());
    }

    /// The server `id` is tried again with the next thing that is asked of it, and not after a while.
    pub fn try_now(&self, id: &ProfileId) {
        self.pool.try_now(id);
    }

    /// Hangs up, and forgets what was typed and seen. What waits for the server `id` fails.
    pub fn disconnect(&self, id: &ProfileId) {
        self.pool.disconnect(id);
    }

    /// Hangs up everywhere, and connects to nothing any more. It takes a second at most: a server that is
    /// silent is left to itself.
    pub fn end(&self) {
        self.pool.end();
    }

    /// Whether there is a thread for the connections. There is none before the first, nor after the last.
    pub fn is_at_work(&self) -> bool {
        self.pool.has_keeper()
    }

    /// Does `work` on the place `path`, and says what went wrong with `op`.
    fn on<T>(
        &self,
        op: &'static str,
        path: &VPath,
        work: impl FnOnce(&Work, &Way) -> std::result::Result<T, Fault>,
    ) -> Result<T> {
        let done = Work::on(&self.pool, path, None)
            .and_then(|asked| asked.way(path).and_then(|way| work(&asked, &way)));
        done.map_err(told(op, path))
    }

    /// As [`on`](Self::on), for what changes something there, or may have.
    fn change<T>(
        &self,
        op: &'static str,
        path: &VPath,
        work: impl FnOnce(&Work, &Way) -> std::result::Result<T, Fault>,
    ) -> Result<T> {
        let done = self.on(op, path, work);
        lock(&self.pool.seen).changed(path);
        done
    }

    /// As [`change`](Self::change), for what cannot be done with the top folder of a server.
    fn change_item<T>(
        &self,
        op: &'static str,
        path: &VPath,
        work: impl FnOnce(&Work, &Way) -> std::result::Result<T, Fault>,
    ) -> Result<T> {
        if path.segments().is_none_or(<[String]>::is_empty) {
            return Err(unsupported(op));
        }
        self.change(op, path, work)
    }

    fn write(
        &self,
        op: &'static str,
        path: &VPath,
        mode: WriteMode,
        len: Option<u64>,
    ) -> Result<Box<dyn WriteStream>> {
        let writer = self.change_item(op, path, |work, way| {
            let how = match mode {
                WriteMode::CreateNew if work.find(way)?.is_some() => {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                WriteMode::CreateNew => Put::New,
                WriteMode::Truncate => Put::Empty,
                WriteMode::Append => match work.find_following(way)? {
                    Some(there) if there.kind == EntryKind::Dir => {
                        return Err(io::ErrorKind::IsADirectory.into());
                    }
                    Some(there) if there.size > 0 => Put::From(there.size),
                    Some(_) => Put::Empty,
                    None => Put::New,
                },
            };
            let Put::From(from) = how else {
                return self.writer(work, path, way, how, len);
            };
            if !self.can_resume(path) {
                return Err(io::ErrorKind::Unsupported.into());
            }
            let len = len.map(|len| from.saturating_add(len));
            self.writer(work, path, way, how, len)
        })?;
        Ok(Box::new(writer))
    }

    fn writer(
        &self,
        work: &Work,
        path: &VPath,
        way: &Way,
        how: Put,
        len: Option<u64>,
    ) -> std::result::Result<Writer, Fault> {
        let opened = Writer::open(&self.pool, &work.call, path, way.clone(), how, len);
        opened.map_err(|fault| match how {
            Put::New => work.why_not_made(way, fault),
            Put::Empty | Put::From(_) => work.why_not_written(way, fault),
        })
    }

    /// Whether the server of `path`, which was asked something just now, goes on with a begun file.
    fn can_resume(&self, path: &VPath) -> bool {
        let can = id_of(path).and_then(|id| self.pool.look_at(&id, |server| server.can));
        can.flatten().is_some_and(|can| can.resumes.is_some())
    }
}

fn unsupported(op: &str) -> Error {
    Error::Unsupported(format!("{op} is not supported on a server"))
}

/// Whether `address` is one of the internet, and not of this house or this computer.
fn is_public(address: IpAddr) -> bool {
    let is_public_v4 = |address: Ipv4Addr| {
        // What a provider gives to many customers, as some mobile networks and VPNs do.
        let is_shared = address.octets()[0] == 100 && address.octets()[1] & 0xC0 == 64;
        !(address.is_private()
            || address.is_loopback()
            || address.is_link_local()
            || address.is_unspecified()
            || is_shared)
    };
    match address.to_canonical() {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => {
            !(address.is_loopback()
                || address.is_unspecified()
                || address.is_unique_local()
                || address.is_unicast_link_local())
        }
    }
}

impl Provider for RemoteProvider {
    fn scheme(&self) -> Scheme {
        Scheme::Remote
    }

    fn capabilities(&self, _: &VPath) -> Capabilities {
        Capabilities::WRITE | Capabilities::DELETE_FOREVER
    }

    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        let number = lock(&self.pool.seen).begun(dir);
        let listed = Work::on(&self.pool, dir, Some(cancel)).and_then(|work| work.list(dir, sink));
        let mut seen = lock(&self.pool.seen);
        seen.ended(number, listed.as_ref().ok().cloned());
        if matches!(listed, Err(Fault::Item(io::ErrorKind::NotFound))) {
            // It is gone, and so is what was known of it.
            seen.changed(dir);
        }
        drop(seen);
        listed.map(drop).map_err(told("list", dir))
    }

    fn stat(&self, path: &VPath) -> Result<Entry> {
        self.on("stat", path, |work, way| work.stat(path, way))
    }

    fn stat_target(&self, path: &VPath) -> Result<Entry> {
        self.on("stat_target", path, |work, way| {
            work.stat_following(path, way)
        })
    }

    fn create_dir(&self, path: &VPath) -> Result<()> {
        self.change_item("create_dir", path, |work, way| {
            let made = work.change(|session| session.make_dir(At(way)));
            made.map_err(|fault| work.why_not_made(way, fault))
        })
    }

    fn create_file(&self, path: &VPath) -> Result<()> {
        let writer = self.write("create_file", path, WriteMode::CreateNew, Some(0))?;
        writer.finish()
    }

    fn rename(&self, from: &VPath, to: &VPath, mode: RenameMode) -> Result<()> {
        if id_of(from) != id_of(to) {
            let other = io::ErrorKind::CrossesDevices.into();
            return Err(Error::io("rename", from.clone(), other));
        }
        if !can_be_renamed(from, to) {
            return Err(unsupported("rename"));
        }
        let work = Work::on(&self.pool, from, None).map_err(told("rename", from))?;
        let replaces = mode == RenameMode::Replace;
        let tag = lock(&self.pool.tags).get(to).cloned();
        let tag = tag.filter(|_| replaces);
        let renamed = work.way(from).and_then(|old| {
            let new = work.way(to)?;
            work.rename(&old, &new, replaces, tag.as_deref())
        });
        // After a break the same is tried again.
        if replaces && !matches!(renamed, Err(fault) if fault.ends_connection()) {
            self.replaces_only(to, None);
        }
        let mut seen = lock(&self.pool.seen);
        seen.changed(from);
        seen.changed(to);
        drop(seen);
        renamed.map_err(|fault| told("rename", blamed(&work, fault, from, to))(fault))
    }

    fn delete(&self, path: &VPath, mode: DeleteMode) -> Result<Deleted> {
        if mode != DeleteMode::Permanent {
            return Err(unsupported("delete to the trash"));
        }
        self.change_item("delete", path, |work, way| {
            match work.find(way)?.ok_or(io::ErrorKind::NotFound)?.kind {
                EntryKind::Dir => work.remove_all(way.clone()),
                _ => work.remove(way, false),
            }
        })?;
        Ok(Deleted::Permanently)
    }

    fn remove_dir(&self, path: &VPath) -> Result<()> {
        self.change_item("remove_dir", path, |work, way| {
            match work.find(way)?.ok_or(io::ErrorKind::NotFound)?.kind {
                EntryKind::Dir => work.remove(way, true),
                _ => Err(io::ErrorKind::NotADirectory.into()),
            }
        })
    }

    fn delete_leaf(&self, path: &VPath) -> Result<()> {
        self.change_item("delete", path, |work, way| {
            match work.find(way)?.ok_or(io::ErrorKind::NotFound)?.kind {
                EntryKind::Dir => Err(io::ErrorKind::IsADirectory.into()),
                _ => work.remove(way, false),
            }
        })
    }

    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
        let reader = self.on("open_read", path, |work, way| {
            let there = work.find_following(way)?.ok_or(io::ErrorKind::NotFound)?;
            let (is_file, size) = (there.kind == EntryKind::File, size_of(&there));
            Ok(is_file.then(|| Reader::open(&self.pool, &work.call, path, way.clone(), size)))
        })?;
        match reader {
            Some(reader) => Ok(Box::new(reader)),
            None => Err(Error::io("open_read", path.clone(), not_a_regular_file())),
        }
    }

    fn open_write(&self, path: &VPath, mode: WriteMode) -> Result<Box<dyn WriteStream>> {
        self.write("open_write", path, mode, None)
    }

    fn open_write_sized(
        &self,
        path: &VPath,
        mode: WriteMode,
        len: u64,
    ) -> Result<Box<dyn WriteStream>> {
        self.write("open_write", path, mode, Some(len))
    }

    fn open_resumed(&self, path: &VPath, at: u64) -> Result<Box<dyn WriteStream>> {
        let writer = self.change_item("open_resumed", path, |work, way| {
            let there = work.find_following(way)?.ok_or(io::ErrorKind::NotFound)?;
            if !self.can_resume(path) || there.kind != EntryKind::File {
                return Err(io::ErrorKind::Unsupported.into());
            }
            if there.size < at {
                // Less of it is there than somebody takes for sure.
                return Err(RemoteProblem::Lost.into());
            }
            self.writer(work, path, way, Put::From(at), None)
        })?;
        Ok(Box::new(writer))
    }

    fn steps_back(&self, path: &VPath) -> Option<u64> {
        let id = id_of(path)?;
        if let Some(can) = self.pool.look_at(&id, |server| server.can).flatten() {
            return Some(can.resumes.unwrap_or(u64::MAX));
        }
        // A part of a file cannot be written with WebDAV.
        let is_dav = matches!(self.pool.profile(&id)?.service, Service::Dav { .. });
        Some(if is_dav { u64::MAX } else { MAYBE_MISSING })
    }

    fn copy_on_server(
        &self,
        from: &VPath,
        to: &VPath,
        passed: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> Result<Shortcut> {
        let id = id_of(from);
        if id != id_of(to) {
            return Ok(Shortcut::NotHere);
        }
        let can = id.and_then(|id| self.pool.look_at(&id, |server| server.can));
        if can.flatten().is_some_and(|can| !can.copies) {
            return Ok(Shortcut::NotHere);
        }
        self.change_item("copy_on_server", to, |work, way| {
            let source = work.way(from)?;
            let there = work.find(&source)?.ok_or(io::ErrorKind::NotFound)?;
            if there.kind != EntryKind::File {
                return Ok(Shortcut::NotThis);
            }
            if work.find(way)?.is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if passed(0).is_break() {
                return Err(Fault::Cancelled);
            }
            let size = size_of(&there);
            let time = whole_file(size.unwrap_or(0));
            let copied = self.pool.copy(&work.call, time, |session| {
                session.copy_here(At(&source), At(way))
            });
            match copied.map_err(|fault| work.why_not_made(way, fault)) {
                Ok(true) => {}
                Ok(false) | Err(Fault::Item(io::ErrorKind::Unsupported)) => {
                    return Ok(Shortcut::NotHere);
                }
                Err(fault) => return Err(fault),
            }
            let made = work.find(way)?;
            if made.is_none_or(|made| size_of(&made) != size) {
                return Err(RemoteProblem::Lost.into());
            }
            Ok(Shortcut::Taken(size.unwrap_or(0)))
        })
    }

    fn space(&self, path: &VPath) -> Result<Option<DiskSpace>> {
        self.on("space", path, |work, way| {
            match work.read(|session| session.room(At(way))) {
                // Many do not know the question.
                Err(Fault::Item(io::ErrorKind::Unsupported) | Fault::Unclear(_)) => Ok(None),
                room => room,
            }
        })
    }

    fn mount(&self, path: &VPath) -> Option<Mount> {
        let id = id_of(path)?;
        let root = root_of(&id);
        Some(Mount::new(root.to_uri(), id.as_str()))
    }

    /// All of a server counts as one disk, so its jobs go one after another.
    fn disk(&self, path: &VPath) -> Option<DiskId> {
        Some(DiskId::new(id_of(path)?.as_str()))
    }

    /// Whether the server answers, or has an answer that waiting does not change, as that the password is
    /// wrong. Where that is not known, it is asked, unless it was in vain a moment ago.
    fn is_mounted(&self, mount: &Mount) -> bool {
        let root = mount.root().to_str().map(VPath::parse);
        let Some(Ok(root)) = root else {
            return false;
        };
        let Some(id) = id_of(&root) else {
            return false;
        };
        if let Some(is_ready) = self.pool.is_ready(&id) {
            return is_ready;
        }
        match self.prove(&root) {
            Ok(()) => true,
            Err(fault) => self.pool.is_ready(&id).unwrap_or(!matches!(
                fault,
                Fault::Cancelled
                    | Fault::Server(
                        RemoteProblem::Lost | RemoteProblem::Slow | RemoteProblem::NoHost
                    )
            )),
        }
    }

    fn is_at_hand(&self, path: &VPath) -> bool {
        id_of(path).is_some_and(|id| self.pool.lives(&id))
    }

    fn watch(&self, _: &VPath, _: WatchSink) -> Result<WatchHandle> {
        Err(unsupported("watch"))
    }

    /// Connects with `password`, which is remembered until the program ends, and not kept.
    fn unlock(&self, path: &VPath, password: &Password) -> Result<()> {
        let told = told("unlock", path);
        let id = id_of(path).ok_or_else(|| told(io::ErrorKind::NotFound.into()))?;
        if !self.pool.lives(&id) {
            let secret = Secret::new(password.text().to_owned());
            self.pool.type_in(&id, &secret).map_err(&told)?;
        }
        let proven = self.prove(&root_of(&id));
        if proven == Err(RemoteProblem::LoginRefused.into()) {
            self.pool.forget_typed(&id);
        }
        proven.map_err(told)
    }

    fn forget(&self, path: &VPath) {
        if let Some(id) = id_of(path) {
            self.pool.forget_typed(&id);
        }
    }

    fn read_link(&self, path: &VPath) -> Result<LinkTarget> {
        self.on("read_link", path, |work, way| {
            let there = work.find(way)?.ok_or(io::ErrorKind::NotFound)?;
            if there.kind != EntryKind::Symlink {
                return Err(Fault::Item(io::ErrorKind::Unsupported));
            }
            let target = work.read(|session| session.read_link(At(way)));
            let target = target.map_err(|fault| work.why_not(way, fault))?;
            let is_dir = match work.find_following(way) {
                Ok(there) => there.is_some_and(|there| there.kind == EntryKind::Dir),
                Err(fault) if fault.ends_connection() => return Err(fault),
                Err(_) => false,
            };
            let names = path.segments().unwrap_or_default();
            let folder = names.split_last().map_or(&[][..], |(_, above)| above);
            let target = lock(&*self.pool.spelling(&work.call.id)?).show(folder, &target);
            Ok(LinkTarget {
                target: as_here(target),
                is_dir,
            })
        })
    }

    /// Only the time of the last change: no protocol has all the others, and what a server is told of
    /// rights is its own matter. Where it takes no times, that is no error of each file.
    fn set_metadata(&self, path: &VPath, patch: &MetadataPatch) -> Result<()> {
        let Some(time) = patch.modified else {
            return Ok(());
        };
        self.change("set_metadata", path, |work, way| {
            let set = work.change(|session| session.set_modified(At(way), time));
            match set.map_err(|fault| work.why_not(way, fault)) {
                Ok(_) | Err(Fault::Item(io::ErrorKind::Unsupported)) => Ok(()),
                Err(fault) => Err(fault),
            }
        })
    }

    fn extras(&self, path: &VPath) -> Extras {
        let address = id_of(path).and_then(|id| self.pool.address(&id));
        let mut extras = Extras::default();
        if address.is_some_and(is_public) {
            extras.origin = internet_mark();
        }
        extras
    }

    /// A server keeps none of them.
    fn put_extras(&self, _: &VPath, _: &Extras) -> Result<()> {
        Ok(())
    }

    fn keeps_links_inside(&self) -> bool {
        true
    }
}

impl RemoteProvider {
    /// Asks whether the server of `root` is there and lets somebody in.
    fn prove(&self, root: &VPath) -> std::result::Result<(), Fault> {
        let work = Work::on(&self.pool, root, None)?;
        match work.read(|session| session.greet()) {
            Err(fault) if fault.ends_connection() => Err(fault),
            Err(Fault::Item(io::ErrorKind::NotFound))
                if self.pool.profile(&work.call.id).is_none() =>
            {
                Err(io::ErrorKind::NotFound.into())
            }
            // Not every server tells of its top folder.
            _ => Ok(()),
        }
    }
}

/// The target of a link of a server as one of this system.
fn as_here(target: String) -> PathBuf {
    if cfg!(windows) {
        target.replace('/', "\\").into()
    } else {
        target.into()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::testkit::{FalseServers, Shelf};

    #[test]
    fn nothing_is_left_of_a_file_that_was_read() {
        let (servers, (shelf, id)) = (FalseServers::default(), Shelf::with("nas"));
        servers.server("nas").put("a", "x");
        let (provider, path) = (servers.provider(shelf), root_of(&id).join("a").unwrap());
        let known = || provider.pool.look_at(&id, |server| server.readers.len());
        let mut left_open = provider.open_read(&path).unwrap();
        for _ in 0..50 {
            let mut reader = provider.open_read(&path).unwrap();
            reader.read_to_end(&mut Vec::new()).unwrap();
        }
        assert!(known() <= Some(2), "{:?}", known());
        // One that is still open is known, for who waits for its connection.
        left_open.read_to_end(&mut Vec::new()).unwrap();
        assert!(known() >= Some(1));
    }

    /// What is above the first folder is often no folder at all, and that says nothing of the connection.
    #[cfg(feature = "dav")]
    #[test]
    fn a_connection_that_has_lain_idle_is_used_again() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        use crate::dav::httpd::{Httpd, Shape};
        use crate::testkit::{PASSWORD, profile_of};

        for (status, lives) in [
            ("500 Internal Server Error", true),
            ("401 Unauthorized", true),
            ("503 Service Unavailable", false),
        ] {
            let nas = Httpd::new(Shape::Apache);
            nas.put("dav/a", "x");
            let (shelf, clock) = (Arc::new(Shelf::default()), Clock::still());
            let profile = Profile {
                service: Service::Dav { tls: false },
                port: nas.port,
                start: vec!["dav".into()],
                plain_agreed: true,
                ..profile_of("127.0.0.1")
            };
            shelf.save(&profile, Some(PASSWORD));
            let opens = Box::<BuiltIn>::default();
            let provider = RemoteProvider::with(shelf, opens, clock.clone());
            let path = profile.root().join("dav").unwrap().join("a").unwrap();
            provider.stat(&path).unwrap();
            // Of its first folder one answer, and always another one of what is above it.
            let asked = AtomicBool::new(lives);
            nas.on_asked(move |it| {
                let is_first = it.target == "/dav/" && !asked.swap(true, Ordering::AcqRel);
                (is_first || it.target == "/")
                    .then(|| format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").into_bytes())
            });
            clock.let_pass(Duration::from_secs(30));
            assert_eq!(provider.stat(&path).unwrap().size, 1, "{status}");
            assert_eq!(nas.connections(), if lives { 1 } else { 2 }, "{status}");
        }
    }

    /// What became of the one he waits for, he has to hear first: a wrong password is not a slow server.
    #[test]
    fn nobody_gives_up_before_he_has_looked_again() {
        use crate::server::{Asked, Give, Refusal, Use};
        use crate::wait::QUEUE;

        let (servers, (shelf, id)) = (FalseServers::default(), Shelf::with("nas"));
        let provider = servers.provider(shelf);
        let pool = &provider.pool;
        let (number, told) = (u64::MAX, pool.clock.now());
        let asked = Asked {
            number,
            what_for: Use::Command,
            now: told,
            may_open: true,
        };
        let given = pool.with_server(&id, |server| server.give(asked, &mut Vec::new()));
        assert!(matches!(given, Ok((Give::Open { .. }, _))));
        let (call, mut since) = (pool.call(&root_of(&id), None).unwrap(), told);
        let refusal = Refusal::from(RemoteProblem::LoginRefused);
        pool.change(&id, |server| {
            server.refused(number, &refusal, None, told).unwrap_err()
        });
        servers.let_pass(2 * QUEUE);
        assert_eq!(pool.wait(&call, Use::Command, told, &mut since), Ok(()));
        // By then he knows all that there is.
        let now = pool.clock.now();
        let waited = pool.wait(&call, Use::Command, now, &mut since);
        assert_eq!(waited, Err(RemoteProblem::Slow.into()));
    }

    #[test]
    fn what_is_in_this_house_is_not_public() {
        for address in [
            "192.168.0.10",
            "10.1.2.3",
            "172.16.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "fe80::1",
            "fd00::1",
            "::1",
            "::ffff:192.168.0.10",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            "172.32.0.1",
            "100.128.0.1",
            "203.0.113.9",
            "2001:4860:4860::8888",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
    }
}
