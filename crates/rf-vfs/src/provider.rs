//! The `Provider` trait every kind of location implements, and the types its methods use.

use std::fmt::{self, Debug};
use std::io::{self, Read, Seek, Write};
use std::ops::{ControlFlow, Range};
use std::path::PathBuf;
use std::time::SystemTime;

use rf_core::{Attributes, Entry, EntryKind, Error, Result, Scheme, VPath};
pub use rf_platform::{
    DataRanges, DiskId, DiskSpace, Medium, Mount, Shortcut, TrashItem, TrashStamp,
};

use crate::cancel::CancelToken;
use crate::pack::{Changes, MakeMode, MakeStream, PackHow, Packing};
use crate::watch::{WatchHandle, WatchSink};

/// How many entries `Provider::list` hands to its sink at most per call.
pub const LIST_BATCH_SIZE: usize = 2_000;

bitflags::bitflags! {
    /// What a location allows. The bit values may be stored or sent over IPC, so they must
    /// never change.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Capabilities: u32 {
        /// Items can be created, renamed, written and deleted permanently here. A read-only
        /// volume does not have it.
        const WRITE = 1 << 0;
        /// Items can be moved to the trash from here (`DeleteMode::Trash`).
        ///
        /// It is a guess for the whole volume (a fixed drive on Windows, a volume with a trash
        /// folder on macOS), not a promise for each item: the trash can still refuse one item,
        /// for example a Windows path longer than the recycle bin takes, and `delete` then
        /// fails with `ErrorKind::Unsupported` and leaves the item alone.
        const TRASH = 1 << 1;
        /// The folder can be watched for changes (`Provider::watch`).
        const WATCH = 1 << 2;
        /// Items can be put back from here, to the place they came from or another
        /// (`Provider::restore_from_trash`): the trash.
        const RESTORE = 1 << 3;
        /// Items can be deleted for good from here (`Provider::delete_from_trash`; emptying
        /// the trash deletes the items it lists, one by one): the trash. Without
        /// [`WRITE`](Self::WRITE) nothing can be made, renamed or moved in.
        const DELETE_FOREVER = 1 << 4;
    }
}

/// What `Provider::rename` does when the target name is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenameMode {
    /// Never overwrites: an existing target is an `AlreadyExists` error.
    NoReplace,
    /// Atomically replaces an existing file.
    Replace,
}

/// How `Provider::delete` removes an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeleteMode {
    /// Moves the item to the trash. If that is impossible it fails; it never turns into a
    /// permanent delete.
    Trash,
    /// Removes the item for good: a folder with everything in it, and for a symlink only the
    /// link.
    Permanent,
}

/// The drive of a folder, as it is now: it can tell later whether it has been there ever since (see
/// [`Provider::presence`]).
pub trait Presence: Send + Debug {
    /// The same number for all folders of a volume.
    fn volume(&self) -> u64;

    /// Fails when the drive was gone in the meantime, though it may be back, or when nobody can say.
    fn confirm(&self) -> Result<()>;
}

/// What `Provider::delete` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleted {
    /// The item is gone for good.
    Permanently,
    /// The item is in the trash. `location` is where it is now, when the system tells.
    Trashed { location: Option<VPath> },
}

/// What `Provider::open_write` does with an existing file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WriteMode {
    /// Creates the file; `AlreadyExists` if anything is there.
    CreateNew,
    /// Creates the file, or empties it if it exists.
    Truncate,
    /// Creates the file, or continues at its end if it exists.
    Append,
}

/// A file opened for reading. `std::fs::File` and `std::io::Cursor` are streams as they are,
/// without data ranges.
pub trait ReadStream: Read + Seek + Send + Debug {
    /// How long the open file is now and when it was last changed, as `Provider::stat` gives both
    /// for its path. They are taken from the open file itself, so that a reader that finds them the
    /// same after a read knows that no other program had changed the bytes it read. The default
    /// implementation gives `None`: the stream cannot tell.
    fn size_and_time(&self) -> Result<Option<(u64, Option<SystemTime>)>> {
        Ok(None)
    }

    /// The length of the open file and its ranges that hold data, in ascending order and not
    /// overlapping, so that a copy can leave the gaps between them as holes
    /// (`WriteStream::write_hole`, XFER-11). They are taken from the open file itself, so they
    /// describe the bytes this stream reads even when its path names another file by now (an
    /// app that saves by replacing the file). For the local provider it is what
    /// `rf_platform::file_data_ranges` gives.
    ///
    /// `None` means that the file has no holes to keep, or that the stream cannot tell or
    /// cannot be trusted to; the file is then copied whole, which gives the same content. The
    /// ranges describe the file as it was when it was looked at, so a reader must check them
    /// against the length and that it gets every byte of them.
    ///
    /// With `Ok(None)` or an error the stream is where it was, so a reader that goes on from
    /// there loses nothing, and a stream that cannot seek can still be read through. After
    /// `Ok(Some(_))` its position is unspecified: seek before reading. The default
    /// implementation gives `Ok(None)`.
    fn data_ranges(&mut self) -> Result<Option<DataRanges>> {
        Ok(None)
    }

    /// Reads on from the disk itself, and not through the memory the system keeps of files (XFER-03),
    /// for as long as it is read a whole [`Block`](rf_platform::Block) at a time. A stream that cannot,
    /// or that is not where a sector begins, says `false` and is read as before; so is any stream once
    /// something else is asked of it. What is read is the same. The default implementation says
    /// `false`.
    fn go_direct(&mut self) -> bool {
        false
    }
}

impl ReadStream for std::fs::File {}

impl<T: AsRef<[u8]> + Send + Debug> ReadStream for io::Cursor<T> {}

/// A file opened for writing.
pub trait WriteStream: Write + Send + Debug {
    /// Flushes and closes the stream. Only after this returns `Ok` is the data durable;
    /// dropping the stream without it promises nothing.
    fn finish(self: Box<Self>) -> Result<()>;

    /// Closes the stream like [`finish`](Self::finish), but leaves it to
    /// [`Provider::write_out`] to make the file durable: that of many files goes faster once all of
    /// them are written. The default implementation is `finish`.
    fn leave(self: Box<Self>) -> Result<()> {
        self.finish()
    }

    /// Leaves the next `len` bytes of the file as a hole, which reads as zeros and takes no
    /// space, and moves on past it, as a copy of a sparse file does with the gaps between its
    /// `ReadStream::data_ranges` (XFER-11). A hole at the end still counts: the finished file
    /// is as long as its last write or hole reaches.
    ///
    /// `Ok(false)` means that this stream cannot make holes and has written nothing: the
    /// caller writes the zeros itself, so the content is the same either way. The default
    /// implementation always says so.
    fn write_hole(&mut self, len: u64) -> Result<bool> {
        let _ = len;
        Ok(false)
    }

    /// Makes what was written so far durable, and goes on: whatever ends the app now, the file is at
    /// least that long and holds it (XFER-10).
    ///
    /// `Ok(false)` means that this stream cannot do it. The default implementation always says so.
    fn checkpoint(&mut self) -> Result<bool> {
        Ok(false)
    }

    /// Writes on to the disk itself, as [`ReadStream::go_direct`] reads. The last piece of the file may
    /// be shorter than a block. The file still has to be finished to be there for sure.
    fn go_direct(&mut self) -> bool {
        false
    }
}

/// What a symbolic link leads to, as `Provider::read_link` reads it and
/// `Provider::create_symlink` makes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkTarget {
    /// The target exactly as the link stores it. A relative target stays relative to the
    /// folder that holds the link, so a copied tree keeps its links pointing inside itself.
    pub target: PathBuf,
    /// Whether the link leads to a folder. Windows makes a folder link and a file link in
    /// different ways, so a copy of a link needs it there; elsewhere it is only information.
    pub is_dir: bool,
}

/// What a person typed to open something that is locked, for `Provider::unlock`. No log and no
/// error shows it: its `Debug` leaves the text out.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn new(text: impl Into<String>) -> Password {
        Password(text.into())
    }

    pub fn text(&self) -> &str {
        &self.0
    }
}

impl Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

/// Times and attributes for `Provider::set_metadata` to put on an item. A field that is `None`
/// is left as it is.
///
/// The struct is `non_exhaustive`, so other crates start from `MetadataPatch::default()`,
/// `times_of` or `attributes_of` and set fields. Adding a field later does not break them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MetadataPatch {
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    /// Kept on Windows and macOS only; the local provider ignores it elsewhere.
    pub created: Option<SystemTime>,
    /// The read-only, hidden, system and archive state the item gets, exactly. Other bits are
    /// ignored.
    pub attributes: Option<Attributes>,
}

/// What an item has that neither its content nor a [`MetadataPatch`] says, for a copy of it to
/// another kind of location; [`Provider::copy_extras`] is for a copy within one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Extras {
    /// Who may read, write and run it, as Unix keeps it: the bits `rwxrwxrwx`.
    pub mode: Option<u32>,
    /// The system's mark of what came from the internet (`rf_platform::origin_mark`), of the file
    /// the item came in.
    pub origin: Option<Vec<u8>>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        *self == Extras::default()
    }
}

/// The attribute bits that `set_metadata` sets, and so the ones `attributes_of` takes.
const SETTABLE: Attributes = Attributes::READONLY
    .union(Attributes::HIDDEN)
    .union(Attributes::SYSTEM)
    .union(Attributes::ARCHIVE);

/// What a job that is going to read many files holds while it does (`Provider::reading`).
/// Dropping it lets go of what was made ready for that.
pub trait Reading: Send + Debug {}

impl MetadataPatch {
    /// The modification, access and creation times of `entry`, to put them on a copy; no
    /// attributes.
    pub fn times_of(entry: &Entry) -> MetadataPatch {
        MetadataPatch {
            modified: entry.modified,
            accessed: entry.accessed,
            created: entry.created,
            attributes: None,
        }
    }

    /// The read-only, hidden, system and archive bits of `entry`, to put them on a copy; no
    /// times. The other bits (compressed, sparse, reparse point, ...) tell how the item is
    /// stored, not what a copy should be, so they are left out.
    ///
    /// Off Windows a leading dot hides an item by its name, and the entry reports that as
    /// `HIDDEN` too, which cannot be told apart from a hidden flag. For a name that starts with
    /// a dot `HIDDEN` is therefore left out, so that the dot never turns into the macOS
    /// `UF_HIDDEN` flag. A copy of the same name is hidden by its dot, and a real `UF_HIDDEN`
    /// goes with `Provider::copy_extras`.
    pub fn attributes_of(entry: &Entry) -> MetadataPatch {
        let mut attributes = entry.attributes & SETTABLE;
        if cfg!(not(windows)) && rf_platform::is_dot_file(&entry.name) {
            attributes.remove(Attributes::HIDDEN);
        }
        MetadataPatch {
            attributes: Some(attributes),
            ..MetadataPatch::default()
        }
    }

    /// Whether the patch changes nothing.
    pub fn is_empty(&self) -> bool {
        *self == MetadataPatch::default()
    }
}

/// The error of a `Provider` method that the provider does not implement.
fn unsupported(op: &str, path: &VPath) -> Error {
    Error::Unsupported(format!("{op} is not supported for {path}"))
}

/// One kind of location (local disk, archive, remote server, ...). `Vfs` picks the provider
/// by the scheme of a `VPath`.
///
/// Every method blocks, so none of them is called on the UI thread. A provider is shared
/// between threads (`Send + Sync`) and is used as `dyn Provider`.
///
/// The methods after `watch` have default implementations, so that a provider without links,
/// metadata or a trash to restore from, delete from or empty needs none of them: they fail with
/// `Error::Unsupported`, except `copy_extras`, `extras`, `packed_size`, `fs_name` and
/// `data_ranges`, which have nothing to give, `forget` and `sync_dir`, which have nothing to do, and
/// `delete_leaf`, which uses `stat` and `delete`. What only servers need (`open_write_sized`,
/// `steps_back`, `is_at_hand`) is by default as it is on a disk.
pub trait Provider: Send + Sync + Debug {
    /// The scheme this provider serves; `Vfs` routes by it.
    fn scheme(&self) -> Scheme;
    /// What the location allows; errors yield `Capabilities::empty()`.
    fn capabilities(&self, path: &VPath) -> Capabilities;
    /// Streams the direct children of `dir` in batches of at most `LIST_BATCH_SIZE`
    /// (never empty); checks `cancel` at least between batches and then returns
    /// `Err(Error::Cancelled)`. Order is unspecified. An empty folder calls `sink` zero times.
    ///
    /// Each entry describes the child itself, as `stat` does, without following links: a link
    /// is `EntryKind::Symlink` with the link's own times, a link to a folder (a Windows
    /// junction too) included, and never the item it leads to. The move and delete walks rely
    /// on this: they enter only an entry of kind `EntryKind::Dir`, so they never walk into
    /// another folder through a link.
    ///
    /// `Entry::identity()` may be `None`, as for `stat`. The local provider leaves it empty on
    /// Windows for every listed entry, because the IDs need an open handle per file.
    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()>;
    /// Metadata of `path` itself, without following a final symlink.
    ///
    /// `Entry::identity()` (the volume and file ID) may be `None`: a file system without file
    /// IDs, one that reports an ID of 0, or a remote provider that cannot tell. A caller that
    /// needs the identity handles `None`, and never takes two entries without one for the
    /// same item.
    fn stat(&self, path: &VPath) -> Result<Entry>;
    /// Creates one folder; `AlreadyExists` if anything is there, `NotFound` without a parent.
    fn create_dir(&self, path: &VPath) -> Result<()>;
    /// Creates one empty file with the same error rules as `create_dir`.
    fn create_file(&self, path: &VPath) -> Result<()>;
    /// Renames or moves inside one provider. `NoReplace` never overwrites; `Replace`
    /// atomically replaces an existing file. Moving a folder into itself is refused with
    /// `ErrorKind::Unsupported`.
    ///
    /// A target on another volume gives `ErrorKind::CrossesDevices`; the caller copies and
    /// deletes instead. A rename that only changes the letter case of a name works on a volume
    /// that ignores case, but one that only changes its Unicode normalization (NFC to NFD or
    /// back, I18N-04) can fail with `AlreadyExists` on APFS, which takes both spellings for
    /// one name.
    ///
    /// A target inside a subfolder of `from` that is reached through a link
    /// (`link-to-a-subfolder/x`) is not caught as a move into itself: the OS refuses it with an
    /// error of its own kind (`ErrorKind::Other` on Linux). That error comes back on every try,
    /// so a caller must not retry it automatically.
    fn rename(&self, from: &VPath, to: &VPath, mode: RenameMode) -> Result<()>;
    /// Moves `path` to the trash or removes it for good.
    ///
    /// `Trash` never turns into a permanent delete; it fails instead, and every error leaves
    /// the item untouched (principle 1). `ErrorKind::Unsupported` means that the trash cannot
    /// take this item (no trash here, or the trash refuses it): the caller may offer a
    /// permanent delete, after asking the user. Other kinds come from the trash itself (the
    /// Windows shell may fail to read a very long path, for example).
    ///
    /// `Permanent` removes a folder tree, and for a symlink removes only the link, never what
    /// it leads to. An error names `path`, not the item inside the tree that failed, and a tree
    /// may then be partly removed.
    fn delete(&self, path: &VPath, mode: DeleteMode) -> Result<Deleted>;
    /// Opens the file at `path` for reading and seeking. An item that is no regular file (a
    /// FIFO, a socket, a device, a folder) is refused with `ErrorKind::Unsupported`, at once: an
    /// open never waits for the writer of a FIFO, which another program can put where a file
    /// was found. The I/O error of that refusal is `rf_platform::not_a_regular_file`, which
    /// `rf_platform::is_not_a_regular_file` tells from any other `Unsupported`, such as that of
    /// a provider that cannot read at all.
    ///
    /// A file another program holds a lease on (on Linux, Samba with kernel oplocks or the NFS
    /// server's delegations) cannot be opened until that program lets go of it: the local
    /// provider waits about 2 s for that, and then fails with `ErrorKind::Busy`.
    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>>;
    /// Opens the finished file at `path` to be read once from start to end and compared with what
    /// was written to it (XFER-08), from what keeps it rather than from a cache where the location
    /// can tell the two apart. The default implementation is `open_read`.
    fn open_read_back(&self, path: &VPath) -> Result<Box<dyn Read + Send>> {
        let stream: Box<dyn Read + Send> = self.open_read(path)?;
        Ok(stream)
    }
    /// The data is durable only after `WriteStream::finish` returns `Ok`.
    fn open_write(&self, path: &VPath, mode: WriteMode) -> Result<Box<dyn WriteStream>>;

    /// As [`open_write`](Self::open_write), for content of `len` bytes: some servers have to hear the
    /// length before the first of them. Another number of bytes than that may fail the stream. The
    /// default implementation is `open_write`.
    fn open_write_sized(
        &self,
        path: &VPath,
        mode: WriteMode,
        len: u64,
    ) -> Result<Box<dyn WriteStream>> {
        let _ = len;
        self.open_write(path, mode)
    }

    /// Makes `to` a file with the content of `from`, both of this provider, without copying it: the two
    /// share it until one is written to. What else `to` has is not to be relied on, and like after
    /// [`WriteStream::leave`] it is durable only after [`write_out`](Self::write_out).
    ///
    /// Nothing is replaced, and nothing was made unless the answer is `Taken` or an error: after an error,
    /// what is at `to` was made by this. The default implementation is `NotHere`.
    fn clone_file(&self, from: &VPath, to: &VPath) -> Result<Shortcut> {
        let _ = (from, to);
        Ok(Shortcut::NotHere)
    }

    /// Has the server that keeps both `from` and the folder of `to` make `to`, as
    /// [`clone_file`](Self::clone_file) does, so that the content of `from` does not go to this computer and
    /// back. `passed` hears from time to time how many bytes of it are done, and says whether to go on: when
    /// not, this fails with `Error::Cancelled`. The default implementation is `NotHere`.
    fn copy_on_server(
        &self,
        from: &VPath,
        to: &VPath,
        passed: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> Result<Shortcut> {
        let _ = (from, to, passed);
        Ok(Shortcut::NotHere)
    }

    /// Writes the file at `path`, which `WriteStream::leave` has closed, out to its drive. `Some` when
    /// the drive may still have some of it in its own cache: it is durable once
    /// [`flush_drive`](Self::flush_drive) was called, after this, for any file for which this gave the
    /// same number. The default implementation goes with that of `leave`, after which there is nothing
    /// to write out.
    fn write_out(&self, path: &VPath) -> Result<Option<u64>> {
        let _ = path;
        Ok(None)
    }

    /// Has the drive of the file at `path` write what it holds in its cache (see
    /// [`write_out`](Self::write_out)). The default implementation has nothing to do.
    fn flush_drive(&self, path: &VPath) -> Result<()> {
        let _ = path;
        Ok(())
    }

    /// Takes note of the drive of the folder `folder`. A drive that is pulled out loses what it was not
    /// given yet, and once it is back [`write_out`](Self::write_out) finds nothing wrong with the file
    /// there. So whoever leaves files to that asks for this before the first of them is written, and
    /// whether the drive was there all the while after the last was written out and the drive flushed.
    ///
    /// `None` when nothing waits there for that, which is what the default implementation gives, as it goes
    /// with that of `leave`.
    fn presence(&self, folder: &VPath) -> Result<Option<Box<dyn Presence>>> {
        let _ = folder;
        Ok(None)
    }

    /// Opens the file `path`, which is there, to be written on from byte `at`: what it holds after
    /// that goes. A copy that was cut off goes on in the file it was writing (XFER-10).
    /// The default implementation is `Unsupported`.
    fn open_resumed(&self, path: &VPath, at: u64) -> Result<Box<dyn WriteStream>> {
        let _ = at;
        Err(unsupported("open_resumed", path))
    }

    /// How a begun file at `path` is looked at before it is gone on with ([`open_resumed`](Self::open_resumed)).
    ///
    /// `None`, as by default: all that was noted of it is read again first, as on a disk. `Some`: that
    /// would fetch it from a server, so the last 2 MiB before the join have to do, and the join is
    /// so many bytes before the noted place, as what was on its way when the connection broke may have
    /// left a gap. More than the file has means that it cannot be gone on with.
    fn steps_back(&self, path: &VPath) -> Option<u64> {
        let _ = path;
        None
    }

    /// Opens the file `path` to be written, read again and gone back in: what an archive is made
    /// in. With [`MakeMode::New`] and [`MakeMode::Private`], something that is there already fails it
    /// with `AlreadyExists`.
    /// The default implementation is `Unsupported`.
    fn open_make(&self, path: &VPath, mode: MakeMode) -> Result<Box<dyn MakeStream>> {
        let _ = mode;
        Err(unsupported("open_make", path))
    }

    /// Starts a new archive in `into`, which is empty. What takes long without a byte being asked
    /// for stops once `cancel` is cancelled, with an error of the archive. The provider of archives
    /// does; the default implementation is `Unsupported`. The errors are plain ones: the caller
    /// knows what the file is called.
    fn pack(
        &self,
        into: Box<dyn MakeStream>,
        how: &PackHow,
        cancel: &CancelToken,
    ) -> io::Result<Box<dyn Packing>> {
        let _ = (into, how, cancel);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Whether the archive with the root `archive` can be changed: its format is one this app makes,
    /// and it is one file of a disk. Whether that file may be written is for the caller to see. The
    /// default implementation says no.
    fn repacks(&self, archive: &VPath) -> bool {
        let _ = archive;
        false
    }

    /// Starts in `into`, which is empty, what the archive with the root `archive` is after
    /// `changes`: what stays is there when this returns, as it was packed, and what comes back takes
    /// the new items. `moved` is told how many bytes of the archive are done with, each time some
    /// are. An archive that is not the one that was listed any more is an error, and so is one that
    /// is locked when it `adds` something and its password is not known (`ErrorKind::PasswordNeeded`).
    ///
    /// The archive itself is only read: the caller puts the new one in its place. The default
    /// implementation is `Unsupported`.
    fn repack(
        &self,
        archive: &VPath,
        into: Box<dyn MakeStream>,
        changes: &Changes,
        cancel: &CancelToken,
        moved: &mut dyn FnMut(u64),
    ) -> Result<Box<dyn Packing>> {
        let _ = (into, changes, cancel, moved);
        Err(unsupported("repack", archive))
    }

    /// Whether no listing would show an item of the kind `kind` that is put at `path`, for it is taken
    /// for something only another system has a use for. `beside` tells whether an item of a name is in
    /// the same folder. The default implementation shows everything.
    fn leaves_out(&self, path: &VPath, kind: EntryKind, beside: &dyn Fn(&str) -> bool) -> bool {
        let _ = (path, kind, beside);
        false
    }

    /// Says that the caller has put another file in the place of the one with the root `archive`,
    /// which it made with [`repack`](Self::repack): what is known of the old one is of no use. The
    /// default implementation knows nothing.
    fn repacked(&self, archive: &VPath) {
        let _ = archive;
    }

    /// Space on the volume holding `path`; `None` when the provider cannot tell.
    fn space(&self, path: &VPath) -> Result<Option<DiskSpace>>;

    /// The volume `path` is on, for [`is_mounted`](Self::is_mounted) to look for later; of a path that
    /// is not there, the volume of the nearest folder above it. `None` when the provider cannot tell,
    /// as by default, or the volume does not answer. It asks the volume, so it may take a while.
    fn mount(&self, path: &VPath) -> Option<Mount> {
        let _ = path;
        None
    }

    /// The physical disk `path` is on, or the server of a network folder; of a path that is not there,
    /// that of the nearest folder above it. `None` when the provider cannot tell, as by default. It
    /// asks the volume, so it may take a while.
    fn disk(&self, path: &VPath) -> Option<DiskId> {
        let _ = path;
        None
    }

    /// What kind of disk `path` is on, which says how many files can be written to it at the same time;
    /// of a path that is not there, that of the nearest folder above it. The default implementation
    /// does not know. It asks the volume, so it may take a while.
    fn medium(&self, path: &VPath) -> Medium {
        let _ = path;
        Medium::Unknown
    }

    /// Whether `mount`, which [`mount`](Self::mount) gave, is where it was. It may take long to tell
    /// that it is not.
    fn is_mounted(&self, mount: &Mount) -> bool {
        let _ = mount;
        true
    }

    /// Whether `path` can be asked about without connecting to anything first. It does not wait and
    /// connects to nothing itself. By default it can.
    fn is_at_hand(&self, path: &VPath) -> bool {
        let _ = path;
        true
    }

    /// When the system last saw the item at `path` change (a link itself), which nobody can set: later
    /// than the time it was modified when that was taken over from another file. `None` when the
    /// provider cannot tell, as by default.
    fn changed(&self, path: &VPath) -> Option<SystemTime> {
        let _ = path;
        None
    }

    /// `path` without a link in it, of something that is there: the one path two that lead to the same
    /// item by way of links have in common. `None` when nothing is there or the provider cannot tell,
    /// as by default.
    fn resolved(&self, path: &VPath) -> Option<VPath> {
        let _ = path;
        None
    }

    /// Starts watching `dir` (not its subfolders). `sink` runs on a background thread and
    /// is never called after the returned handle is dropped. Dropping the handle waits for a
    /// sink call in progress, so never drop it while holding a lock (or anything else) the sink
    /// may wait on.
    ///
    /// Start the watch before listing the folder, so that no change between the two is lost;
    /// a change that the listing already shows may then also arrive as an event.
    fn watch(&self, dir: &VPath, sink: WatchSink) -> Result<WatchHandle>;

    /// Metadata of what `path` leads to, following links all the way, a final one too: the
    /// kind, size, times, attributes and identity of the target, under the name of `path`. For
    /// an item that is no link it is what `stat` gives.
    ///
    /// The kind is never `EntryKind::Symlink`, and a target of `EntryKind::Other` (FIFO,
    /// socket, device) is never opened for data. A link whose target is missing gives
    /// `ErrorKind::NotFound`, and a loop of links an error too. The default implementation
    /// gives `Error::Unsupported`: the provider cannot follow links, so a caller that wanted to
    /// skips the link and reports it.
    ///
    /// `Entry::identity()` may be `None`, as for `stat`. Two entries are the same item only when
    /// both identities are `Some` and equal; a caller never takes two `None` for one item.
    fn stat_target(&self, path: &VPath) -> Result<Entry> {
        Err(unsupported("stat_target", path))
    }

    /// Tries `password` on what is locked at `path` (an item of an archive, a folder in one, the
    /// archive itself), and remembers it for that archive when it is right.
    ///
    /// An error of kind `ErrorKind::PasswordWrong` means that it is not. The default
    /// implementation gives `Error::Unsupported`: nothing is locked here.
    fn unlock(&self, path: &VPath, password: &Password) -> Result<()> {
        let _ = password;
        Err(unsupported("unlock", path))
    }

    /// Says that the thread that calls is about to read the files at and below `items`: one after
    /// the other as `list` gives them, what is in a folder before what comes after it. It may
    /// leave out some. With `follow` it reads what a link leads to in the place of the link. It
    /// holds what comes back until it is done.
    ///
    /// An archive that packs its files as one stream then goes through it once, and keeps for a
    /// while what comes before it is asked for; and one that changes meanwhile is no longer read,
    /// rather than half of the old and half of the new. `cancel` ends what the calls of this thread
    /// do until then: they fail with `Error::Cancelled`. The default implementation gives `None`:
    /// each file opens as fast by itself.
    fn reading(
        &self,
        items: &[&VPath],
        follow: bool,
        cancel: &CancelToken,
    ) -> Option<Box<dyn Reading>> {
        let _ = (items, follow, cancel);
        None
    }

    /// What the link at `path` leads to, exactly as it is stored; a relative target stays
    /// relative. `LinkTarget::is_dir` tells whether it is a folder link: on Windows a folder
    /// symlink or a junction, elsewhere a link whose target is a folder now (so `false` for a
    /// link to nothing).
    ///
    /// An item that is no link is an error, never `ErrorKind::NotFound`, which means that
    /// nothing is at `path`: for the local provider `ErrorKind::Other`, from the OS's `EINVAL`
    /// (Unix) or `ERROR_NOT_A_REPARSE_POINT` (Windows). The default implementation gives
    /// `Error::Unsupported`.
    fn read_link(&self, path: &VPath) -> Result<LinkTarget> {
        Err(unsupported("read_link", path))
    }

    /// Makes a symbolic link at `link` that leads to `target.target`, stored as given, so a
    /// relative target stays relative to the folder of `link`. The target need not exist. On
    /// Windows `target.is_dir` makes a folder link instead of a file link; elsewhere it is not
    /// needed.
    ///
    /// Never replaces anything: if `link` is taken, by a link too, the result is
    /// `ErrorKind::AlreadyExists` and the item there stays as it is. Windows lets a user make
    /// links only with Developer Mode on or the privilege for it, and refuses them otherwise.
    fn create_symlink(&self, link: &VPath, target: &LinkTarget) -> Result<()> {
        let _ = target;
        Err(unsupported("create_symlink", link))
    }

    /// Gives the file `existing` another name, `link`, on the same volume: a hard link. Both names
    /// are the same file then, with one content, one set of times and one identity, and the file
    /// is there until the last of its names is deleted.
    ///
    /// Never replaces anything: if something is at `link`, the result is
    /// `ErrorKind::AlreadyExists` and it stays as it is. A symbolic link at `existing` is not
    /// followed. Another volume gives `ErrorKind::CrossesDevices`, and a disk that keeps no hard
    /// links (FAT, exFAT) or a system that gives this item none `ErrorKind::Unsupported`, as the
    /// default implementation does.
    fn hard_link(&self, existing: &VPath, link: &VPath) -> Result<()> {
        let _ = existing;
        Err(unsupported("hard_link", link))
    }

    /// Puts the times and attributes in `patch` on the item at `path`, a file or a folder. A
    /// field that is `None` stays as it is, so an empty patch changes nothing. The attributes
    /// become exactly `patch.attributes` for the read-only, hidden, system and archive state,
    /// as far as the location keeps it; other bits are ignored.
    ///
    /// The times are set before the attributes, so that an item the patch makes read-only
    /// still gets its times. Off Windows a leading dot hides an item by its name: for such a
    /// name `HIDDEN` is neither set nor cleared (the local provider leaves the macOS
    /// `UF_HIDDEN` flag of a dot name as it is). Links are not meant to get metadata: the local
    /// provider sets the times of a link itself, but on Unix leaves its mode alone, because
    /// changing it would change what the link leads to.
    fn set_metadata(&self, path: &VPath, patch: &MetadataPatch) -> Result<()> {
        let _ = patch;
        Err(unsupported("set_metadata", path))
    }

    /// Copies the data of `from` that neither the content nor `set_metadata` carries onto
    /// `to`, which must exist; both are paths of this provider. For the local provider that is
    /// what `rf_platform::copy_extras` copies: the Unix permission bits and extended
    /// attributes, the macOS hidden flag, and the Windows alternate data streams. The default
    /// implementation has nothing to copy and returns `Ok(())`.
    ///
    /// Links: nothing is ever written through a `to` that is a link. On Unix the local provider
    /// follows no final link on either side: it reads and writes the extended attributes of a
    /// link itself, and leaves the mode alone when either side is a link (changing it would
    /// change the item the link leads to). On Windows a `to` that is a reparse point (a link, a
    /// junction) keeps its streams as they are, while the streams of a `from` that is one are
    /// read through it, from the item it leads to. A transfer never passes a link: it copies a
    /// link as a link without extras, and a copy in Follow mode passes the item the link leads
    /// to as `from`.
    fn copy_extras(&self, from: &VPath, to: &VPath) -> Result<()> {
        let _ = (from, to);
        Ok(())
    }

    /// What the item at `path` has besides its content, times and attributes, for a copy to another
    /// kind of location. What cannot be read is left out. The default implementation has nothing
    /// to give.
    fn extras(&self, path: &VPath) -> Extras {
        let _ = path;
        Extras::default()
    }

    /// Puts `extras` on the item at `path`, which the caller has just made and which is no link.
    ///
    /// They come from someone else's archive, and give an item nothing the system would not give a
    /// new one, but for the right to run it: never the bits `setuid`, `setgid` and `sticky`. The
    /// default implementation gives `Error::Unsupported`.
    fn put_extras(&self, path: &VPath, extras: &Extras) -> Result<()> {
        let _ = extras;
        Err(unsupported("put_extras", path))
    }

    /// How many bytes hold what is at `path`, when it is packed in a file: all of that file, or of
    /// its parts. What comes out of it can be many times as much. `None` where nothing is packed,
    /// as the default implementation.
    fn packed_size(&self, path: &VPath) -> Option<u64> {
        let _ = path;
        None
    }

    /// Whether the links here are someone else's, who may have made them to lead a reader or a
    /// writer astray: a copy makes only those of them that lead to a place within what is copied.
    fn keeps_links_inside(&self) -> bool {
        false
    }

    /// Forgets the passwords `unlock` has remembered for the archive `path` is in. The default
    /// implementation has none.
    fn forget(&self, path: &VPath) {
        let _ = path;
    }

    /// Removes the folder at `path` only if it is empty. A move removes the folders it moved
    /// from this way, so it never deletes anything it did not move (DND-06).
    ///
    /// A folder with anything in it gives `ErrorKind::DirectoryNotEmpty` and stays as it is,
    /// and a file is never removed. A link is never followed: on Unix `remove_dir` of a link
    /// fails, and on Windows a folder link or junction is removed itself, like an empty folder,
    /// while what it leads to stays.
    fn remove_dir(&self, path: &VPath) -> Result<()> {
        Err(unsupported("remove_dir", path))
    }

    /// Removes the file, link or other item (FIFO, socket, device) at `path` for good, and
    /// never a folder tree. A walk that deletes item by item removes its leaves this way, so
    /// that an item that turned into a folder since it was found is never removed with
    /// everything in it.
    ///
    /// A real folder gives `ErrorKind::IsADirectory` and stays as it is, an empty one too. A
    /// link is removed itself, never what it leads to; a folder link or a Windows junction too.
    /// A missing item gives `ErrorKind::NotFound`.
    ///
    /// The default implementation `stat`s `path` and refuses a folder, else calls `delete` with
    /// `DeleteMode::Permanent`. An item that turns into a folder between the two would still go
    /// with everything in it, so a provider that can delete a folder tree in one call (a
    /// `delete` that removes a folder with everything in it, as `DeleteMode::Permanent` does)
    /// must override this with a removal of one item that never takes a folder along, as the
    /// local provider does. Only a provider whose `delete` cannot remove a folder tree may keep
    /// the default.
    fn delete_leaf(&self, path: &VPath) -> Result<()> {
        if self.stat(path)?.kind == EntryKind::Dir {
            let error = io::Error::from(io::ErrorKind::IsADirectory);
            return Err(Error::io("delete", path.clone(), error));
        }
        self.delete(path, DeleteMode::Permanent).map(drop)
    }

    /// Makes the changes to the entries of the folder `path` durable: the items made in it and
    /// the renames into and out of it, such as the commit that gave a copy its final name. The
    /// content of a file is made durable by `WriteStream::finish`; its name in its folder is
    /// made durable by this. A move calls it before it deletes a source it copied, so that a
    /// power loss cannot keep the delete and lose the copy.
    ///
    /// It is a no-op where the provider cannot or need not do it, as the default
    /// implementation is.
    fn sync_dir(&self, path: &VPath) -> Result<()> {
        let _ = path;
        Ok(())
    }

    /// The name of the file system that holds `path` (`NTFS`, `FAT32`, `exFAT`, `apfs`, ...)
    /// for the checks that depend on it (XFER-12), or `None` when the provider cannot tell, as
    /// the local provider on Linux.
    fn fs_name(&self, path: &VPath) -> Option<String> {
        let _ = path;
        None
    }

    /// The ranges of the file at `path` that hold data, in ascending order and not overlapping,
    /// so that a copy can leave the gaps between them as holes (`WriteStream::write_hole`,
    /// XFER-11). For the local provider it is what `rf_platform::data_ranges` gives.
    ///
    /// A copy asks the stream it reads instead (`ReadStream::data_ranges`): the path can name
    /// another file by the time it is read. `None` means that the file has no holes to keep,
    /// or that the provider cannot tell; the file is then copied whole, which gives the same
    /// content. The default implementation gives `Ok(None)`.
    fn data_ranges(&self, path: &VPath) -> Result<Option<Vec<Range<u64>>>> {
        let _ = path;
        Ok(None)
    }

    /// Puts an item back from the trash: moves it from `location`, where `Deleted::Trashed`
    /// said it went, to `original`, the place it was trashed from.
    ///
    /// Never replaces anything: if `original` is taken, the result is
    /// `ErrorKind::AlreadyExists` and both items stay as they are. If the folder of `original`
    /// is gone, or the trash no longer holds the item, the result is `ErrorKind::NotFound`; a
    /// trash on another volume than `original` gives `ErrorKind::CrossesDevices` (nothing is
    /// copied across). An error names `location`, the place in the trash, as its path, never
    /// `original`. For the local provider it is `rf_platform::restore_from_trash`.
    fn restore_trashed(&self, location: &VPath, original: &VPath) -> Result<()> {
        let _ = original;
        Err(unsupported("restore_trashed", location))
    }

    /// The stamp of the item at `location`, the place in the trash where
    /// [`delete`](Self::delete) with `DeleteMode::Trash` said an item went
    /// (`rf_platform::trash::stamp_at` for the local provider): what a job that sent an item to the
    /// trash keeps, and what the undo of that job checks before it puts the item back, so that it
    /// never puts back another item that took the same name since. `Ok(None)` when the provider
    /// cannot tell, as the default implementation; such a record is undone by place, as before
    /// stamps were kept.
    fn trash_stamp(&self, location: &VPath) -> Result<Option<TrashStamp>> {
        let _ = location;
        Ok(None)
    }

    /// Puts `item`, an item of the trash this provider shows, back at `to`: its original place
    /// or one the user chose, a local path.
    ///
    /// Never replaces anything: a taken `to` is `ErrorKind::AlreadyExists` and both items stay,
    /// for the job's conflict rule; a missing folder is `ErrorKind::NotFound` and another volume
    /// `ErrorKind::CrossesDevices` (nothing is copied across). An item that is not in a trash
    /// folder is refused with `Error::Unsupported` and nothing is done. For the shell provider it
    /// is `rf_platform::trash::restore`; the default implementation gives `Error::Unsupported`.
    fn restore_from_trash(&self, item: &TrashItem, to: &VPath) -> Result<()> {
        let _ = item;
        Err(unsupported("restore_from_trash", to))
    }

    /// Deletes `item`, an item of the trash this provider shows, for good, with the trash's
    /// record of it. An item that is not in a trash folder is refused with `Error::Unsupported`
    /// and nothing is done. For the shell provider it is `rf_platform::trash::delete_forever`;
    /// the default implementation gives `Error::Unsupported`.
    fn delete_from_trash(&self, item: &TrashItem) -> Result<()> {
        Err(Error::Unsupported(format!(
            "delete_from_trash is not supported for {}",
            item.location.display()
        )))
    }

    /// Every item of the trash this provider shows, each with the stamp that
    /// [`delete_from_trash`](Self::delete_from_trash) and
    /// [`restore_from_trash`](Self::restore_from_trash) check: what the question before the trash
    /// is emptied counts, and what the delete it asks for then deletes, item by item. For the shell
    /// provider it is `rf_platform::trash::list`; the default implementation gives
    /// `Error::Unsupported`.
    fn trash_items(&self) -> Result<Vec<TrashItem>> {
        Err(Error::Unsupported(format!(
            "trash_items is not supported for {} paths",
            self.scheme()
        )))
    }

    /// Tells the system that items left the trash this provider shows, so that what shows the
    /// trash (the desktop of Windows) follows: what a job that took items out of it calls once,
    /// after the last one. For the shell provider it is `TrashSource::changed`; the default
    /// implementation does nothing.
    fn trash_changed(&self) {}
}
