//! The disk, but for what a test says of some names on it.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use rf_core::{Attributes, Entry, EntryKind, Error, FileId, Result, Scheme, VPath, VolumeId};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, LocalProvider, Medium, Mount,
    Provider, ReadStream, RenameMode, WatchHandle, WatchSink, WriteMode, WriteStream,
};

#[derive(Debug, Default)]
pub struct Odd {
    /// Cannot be read; of a folder one item comes before the error.
    pub closed: &'static [&'static str],
    /// Its content is with a cloud drive's server.
    pub online: &'static [&'static str],
    /// A list has nothing but its name.
    pub bare: &'static [&'static str],
    /// Another program writes more to it as it is read.
    pub written: &'static [&'static str],
    /// Another program writes over what was read of it, and it stays as long as it was.
    pub rewritten: &'static [&'static str],
    /// A list tells an older time of it than the disk does.
    pub late: &'static [&'static str],
    /// The same as a folder beside it with the second name, as by a bind mount.
    pub again: Option<(&'static str, &'static str)>,
    /// These folders and all that is in them are of a volume of their own each, whose files have the same
    /// numbers.
    pub other_volumes: &'static [&'static str],
    /// Folders that are a server's.
    pub on_a_server: &'static [&'static str],
    /// Two files at least that have one number, as on a disk and its copy.
    pub one_number: &'static [&'static str],
    /// The lists have no numbers for the items, as on Windows.
    pub no_numbers: bool,
    /// An item has another number whenever it is looked at, as Linux gives on a FAT disk.
    pub new_numbers: Option<AtomicU64>,
    /// What the file system is called.
    pub fs_name: Option<&'static str>,
    /// Someone stops the search as a file is read for the time of this number.
    pub stops: Option<(usize, CancelToken)>,
    /// How many times a file was read from.
    pub reads: Arc<AtomicUsize>,
    /// It has one byte more than its list says.
    pub longer: &'static [&'static str],
    /// The list took it for a file, and it is a folder.
    pub no_file: &'static [&'static str],
    /// The cloud drive took its content away after the list was read.
    pub fetched_back: &'static [&'static str],
    /// The drive goes as it is read.
    pub goes: bool,
    /// The names of all files that were opened.
    pub opened: Mutex<Vec<OsString>>,
}

fn is_one(names: &[&str], path: &VPath) -> bool {
    names
        .iter()
        .any(|&name| path.file_name().unwrap_or_default() == name)
}

impl Odd {
    fn fails(&self, path: &VPath) -> Result<()> {
        if is_one(self.closed, path) {
            let why = std::io::ErrorKind::PermissionDenied.into();
            return Err(Error::io("read", path.clone(), why));
        }
        Ok(())
    }

    /// Where it is in truth.
    fn at(&self, path: &VPath) -> VPath {
        let Some((again, first)) = self.again else {
            return path.clone();
        };
        let parts = path.as_local().unwrap().components();
        let parts = parts.map(|part| match part.as_os_str() {
            name if name == again => first.as_ref(),
            name => name,
        });
        VPath::local(parts.collect::<PathBuf>()).unwrap()
    }

    fn numbered(&self, mut entry: Entry, path: &VPath) -> Entry {
        let is_there = |name: &str| {
            let mut parts = path.as_local().unwrap().components();
            parts.any(|part| part.as_os_str() == name)
        };
        if let Some(at) = self.other_volumes.iter().position(|name| is_there(name)) {
            let more = at as u64 + 1;
            entry.volume_id = entry.volume_id.map(|VolumeId(id)| VolumeId(id + more));
        }
        if is_one(self.one_number, path) {
            entry.file_id = Some(FileId(1));
        }
        if let Some(next) = &self.new_numbers {
            let number = next.fetch_add(1, Ordering::Relaxed) + 1;
            entry.file_id = Some(FileId(number.into()));
        }
        entry
    }
}

impl Provider for Odd {
    fn scheme(&self) -> Scheme {
        Scheme::Local
    }
    fn capabilities(&self, path: &VPath) -> Capabilities {
        LocalProvider.capabilities(path)
    }
    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        let mut all = Vec::new();
        LocalProvider.list(&self.at(dir), cancel, &mut |batch| all.extend(batch))?;
        for entry in &mut all {
            let path = dir.join(&entry.name).unwrap();
            if self.again.is_some_and(|(again, _)| entry.name == again) {
                // The number is that of what is mounted there.
                let first = LocalProvider.stat(&self.at(&path))?;
                (entry.volume_id, entry.file_id) = (first.volume_id, first.file_id);
            }
            *entry = self.numbered(entry.clone(), &path);
            if self.no_numbers {
                (entry.volume_id, entry.file_id) = (None, None);
            }
            if is_one(self.online, &path) {
                entry.attributes |= Attributes::OFFLINE;
            }
            if is_one(self.late, &path) {
                entry.modified = Some(SystemTime::UNIX_EPOCH);
            }
            if is_one(self.longer, &path) {
                entry.size -= 1;
            }
            if is_one(self.bare, &path) {
                *entry = Entry::new(entry.name.clone(), entry.kind);
            }
        }
        if self.fails(dir).is_err() {
            all.truncate(1);
        }
        sink(all);
        self.fails(dir)
    }
    fn stat(&self, path: &VPath) -> Result<Entry> {
        self.fails(path)?;
        let mut entry = LocalProvider.stat(&self.at(path))?;
        if is_one(self.no_file, path) {
            entry.kind = EntryKind::Dir;
        }
        if is_one(self.fetched_back, path) {
            entry.attributes |= Attributes::OFFLINE;
        }
        Ok(self.numbered(entry, path))
    }
    fn stat_target(&self, path: &VPath) -> Result<Entry> {
        let entry = LocalProvider.stat_target(&self.at(path))?;
        Ok(self.numbered(entry, path))
    }
    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
        let name = path.file_name().unwrap().to_owned();
        self.opened.lock().unwrap().push(name);
        self.fails(path)?;
        let at = self.at(path);
        let native = || at.as_local().unwrap().to_owned();
        Ok(Box::new(Opened {
            stream: LocalProvider.open_read(&at)?,
            reads: self.reads.clone(),
            stops: self.stops.clone(),
            written: is_one(self.written, path).then(native),
            rewritten: is_one(self.rewritten, path).then(native),
        }))
    }
    fn resolved(&self, path: &VPath) -> Option<VPath> {
        // A folder that is mounted twice has two paths without a link in them.
        LocalProvider.resolved(path)
    }
    fn medium(&self, folder: &VPath) -> Medium {
        if is_one(self.on_a_server, folder) {
            Medium::Network
        } else {
            Medium::Solid
        }
    }
    fn mount(&self, path: &VPath) -> Option<Mount> {
        let mount = LocalProvider.mount(path)?;
        Some(match self.new_numbers {
            Some(_) => mount.of_passing_numbers(),
            None => mount,
        })
    }
    fn fs_name(&self, _: &VPath) -> Option<String> {
        self.fs_name.map(str::to_owned)
    }
    fn is_mounted(&self, mount: &Mount) -> bool {
        !self.goes && LocalProvider.is_mounted(mount)
    }
    fn space(&self, path: &VPath) -> Result<Option<DiskSpace>> {
        LocalProvider.space(path)
    }
    fn create_dir(&self, _: &VPath) -> Result<()> {
        unreachable!("a search writes nothing")
    }
    fn create_file(&self, _: &VPath) -> Result<()> {
        unreachable!("a search writes nothing")
    }
    fn rename(&self, _: &VPath, _: &VPath, _: RenameMode) -> Result<()> {
        unreachable!("a search writes nothing")
    }
    fn delete(&self, _: &VPath, _: DeleteMode) -> Result<Deleted> {
        unreachable!("a search writes nothing")
    }
    fn open_write(&self, _: &VPath, _: WriteMode) -> Result<Box<dyn WriteStream>> {
        unreachable!("a search writes nothing")
    }
    fn watch(&self, _: &VPath, _: WatchSink) -> Result<WatchHandle> {
        unreachable!("a search looks once")
    }
}

/// A file that is being read, and written to once it is.
#[derive(Debug)]
struct Opened {
    stream: Box<dyn ReadStream>,
    reads: Arc<AtomicUsize>,
    stops: Option<(usize, CancelToken)>,
    written: Option<PathBuf>,
    rewritten: Option<PathBuf>,
}

impl Read for Opened {
    fn read(&mut self, block: &mut [u8]) -> std::io::Result<usize> {
        let read = self.stream.read(block)?;
        let times = self.reads.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some((_, cancel)) = self.stops.as_ref().filter(|(at, _)| *at == times) {
            cancel.cancel();
        }
        if let Some(path) = self.written.take() {
            let mut file = File::options().append(true).open(path)?;
            file.write_all(b"more")?;
        }
        if let Some(path) = self.rewritten.take() {
            let mut file = File::options().write(true).open(path)?;
            file.write_all(b"!")?;
            // The clock of a disk may stand still for as long as this test takes.
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))?;
        }
        Ok(read)
    }
}

impl Seek for Opened {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.stream.seek(to)
    }
}

impl ReadStream for Opened {
    fn size_and_time(&self) -> Result<Option<(u64, Option<SystemTime>)>> {
        self.stream.size_and_time()
    }
}
