//! Files that are there whole, or not at all.

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use rf_core::VPath;
use rf_vfs::CancelToken;

use crate::work::{STILL, Work, share};
use crate::{Made, NotMade, picture};

/// The most that is written to a disk at once, as much as is read at once.
const AT_ONCE: usize = 1 << 20;
/// How often it is told that this one is at work while a disk takes its time.
const OFTEN: Duration = Duration::from_secs(1);

/// The files that are being made. They go again when this does, unless it was told to keep them: what
/// fails, or falls, leaves nothing of its own behind.
#[derive(Default)]
pub(crate) struct Files {
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
}

impl Files {
    /// Makes the folder the files go into.
    pub fn folder(&mut self, place: PathBuf) -> Result<(), NotMade> {
        fs::create_dir(&place)?;
        self.folder = Some(place);
        Ok(())
    }

    /// Makes the file at `place`, where nothing is yet, of what `write` puts into it. It tells all the
    /// while that `work` goes on: a large file takes longer to reach a slow disk than the app waits for a
    /// word.
    pub fn file(
        &mut self,
        work: &mut Work<'_>,
        place: PathBuf,
        write: impl FnOnce(&mut Work<'_>, &mut New<'_>) -> Result<(), NotMade>,
    ) -> Result<(), NotMade> {
        let file = File::create_new(&place)?;
        self.files.push(place);
        // Both tell: who writes the file, and the file.
        let tell = RefCell::new(&mut *work.tell);
        let still: &dyn Fn() = &|| (*tell.borrow_mut())(STILL);
        let mut file = BufWriter::with_capacity(256 * 1024, Heard { file, tell: still });
        let mut work = Work {
            tell: &mut |share| (*tell.borrow_mut())(share),
            ..*work
        };
        write(&mut work, &mut file)?;
        Ok(written(file)?)
    }

    /// Lets them stay.
    pub fn keep(mut self) {
        self.folder = None;
        self.files.clear();
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = fs::remove_file(file);
        }
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// Sees to it that all of `file` is written before it is closed. A disk that is far away, or is a program,
/// may find out late that it has no room, and tells it only to who wrote the file: after this it is too
/// late to hear of it.
fn written(mut file: New<'_>) -> io::Result<()> {
    file.flush()?;
    let Heard { file, tell } = file.get_ref();
    if rf_platform::outlives_close(file) {
        Ok(())
    } else {
        // It is there that a slow disk takes its time, for all that was written.
        waited(|| rf_platform::sync_file(file), tell, OFTEN)
    }
}

/// Does `act`, and calls `tell` every now and then, as `often` says, for as long as that takes.
fn waited(
    act: impl FnOnce() -> io::Result<()> + Send,
    tell: &dyn Fn(),
    often: Duration,
) -> io::Result<()> {
    let (says, said) = mpsc::channel();
    thread::scope(|scope| {
        thread::Builder::new().spawn_scoped(scope, move || {
            let _ = says.send(act());
        })?;
        loop {
            match said.recv_timeout(often) {
                Ok(came) => return came,
                Err(RecvTimeoutError::Timeout) => tell(),
                // It fell, which the end of the scope says too.
                Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::Other.into()),
            }
        }
    })
}

/// The one file that `work` makes, which is to be called `name`.
pub(crate) fn one(
    work: &mut Work<'_>,
    name: OsString,
    write: impl FnOnce(&mut New<'_>) -> Result<(), NotMade>,
) -> Result<Vec<Made>, NotMade> {
    let mut files = Files::default();
    let path = work.place(&name);
    files.file(work, path.clone(), |_, file| write(file))?;
    files.keep();
    Ok(vec![Made::new(path, name)])
}

/// What stays free of a disk, however much is made: a system without any room does not work.
const FREE: u64 = 256 * 1024 * 1024;

/// How many bytes what `work` makes may take. Where nobody can tell, the disk says when it is full.
pub(crate) fn room(work: &Work<'_>) -> u64 {
    let into = VPath::local(work.into).ok();
    let space = into.and_then(|into| rf_platform::disk_space(&into).ok());
    space.map_or(u64::MAX, |space| space.available.saturating_sub(FREE))
}

/// [`NotMade::Cancelled`] once the task is.
pub(crate) fn checkpoint(work: &Work<'_>) -> Result<(), NotMade> {
    going(work.cancel)
}

/// The same for who has no more of the task than what cancels it.
pub(crate) fn going(cancel: &CancelToken) -> Result<(), NotMade> {
    if cancel.is_cancelled() {
        Err(NotMade::Cancelled)
    } else {
        Ok(())
    }
}

/// A file that `tell` is told of each time some of it was read or written.
pub(crate) struct Heard<F> {
    file: File,
    tell: F,
}

/// A file that is being made.
pub(crate) type New<'a> = BufWriter<Heard<&'a dyn Fn()>>;

impl<F: FnMut()> Read for Heard<F> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(to);
        (self.tell)();
        read
    }
}

impl<F: FnMut()> Write for Heard<F> {
    fn write(&mut self, from: &[u8]) -> io::Result<usize> {
        let written = self.file.write(&from[..from.len().min(AT_ONCE)]);
        (self.tell)();
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl<F> Seek for Heard<F> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

/// The bytes of the source `index`, no more than `most`. It tells all the while that this one is at work:
/// a large file on a slow disk takes longer than the app waits for a word.
pub(crate) fn bytes(work: &mut Work<'_>, index: usize, most: u64) -> Result<Vec<u8>, NotMade> {
    let file = rf_platform::open_regular_file(&work.sources[index])?;
    // Its size is looked at first: what is too long is not read up to there.
    if file.metadata()?.len() > most {
        return Err(NotMade::TooLarge);
    }
    let limits = rf_preview::Limits {
        file: most,
        ..rf_preview::Limits::VIEWER
    };
    let begun = share(index, work.sources.len());
    let tell = || (work.tell)(begun);
    let mut file = Heard { file, tell };
    rf_preview::load(&mut file, limits, work.cancel)?.map_err(picture::unread)
}

/// What the tests of this crate ask with.
#[cfg(test)]
pub(crate) mod trial {
    use std::path::Path;

    use tempfile::TempDir;

    use super::*;
    use crate::{Kind, Password, What};

    /// What a task made, in its folder, which goes with this.
    pub struct Trial {
        folder: TempDir,
        pub made: Vec<Made>,
    }

    impl Trial {
        /// The names its files are to have, in their order.
        pub fn names(&self) -> Vec<String> {
            let name = |made: &Made| made.name.to_string_lossy().into_owned();
            self.made.iter().map(name).collect()
        }

        pub fn bytes(&self, index: usize) -> Vec<u8> {
            fs::read(&self.made[index].path).expect("it is there")
        }

        /// The one file that was made.
        pub fn only(&self) -> Vec<u8> {
            assert_eq!(self.made.len(), 1);
            self.bytes(0)
        }

        /// The names of all that is in the folder at `place`, which is in that of the task.
        pub fn listed(&self, place: &str) -> Vec<String> {
            listed(&self.folder.path().join("into").join(place))
        }
    }

    fn listed(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).expect("a folder");
        let name = |entry: io::Result<fs::DirEntry>| entry.expect("an entry").file_name();
        let mut names: Vec<_> = entries
            .map(|entry| name(entry).to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Three gigabytes of `byte`, packed by `pack` behind what is in it. They are packed once, and
    /// then repeated, since packing all of them takes minutes; there is no end to them.
    pub fn repeated<W: Write>(mut pack: W, byte: u8, packed: fn(&W) -> &Vec<u8>) -> Vec<u8> {
        let part = vec![byte; 1 << 20];
        let mut length = 0;
        for _ in 0..2 {
            length = packed(&pack).len();
            pack.write_all(&part).expect("memory");
            // What comes behind this does not need what is before it to be read.
            pack.flush().expect("memory");
        }
        let mut all = packed(&pack).clone();
        let again = all.split_off(length);
        for _ in 0..3 << 10 {
            all.extend(&again);
        }
        all
    }

    pub fn password(text: &str) -> Password {
        Password::new(text.to_owned())
    }

    /// Asks `make` for `what` of files that are called and hold what `sources` says. When it makes
    /// nothing, it is seen to that nothing is left.
    pub fn ask(
        make: impl FnOnce(&mut Work<'_>) -> Result<Vec<Made>, NotMade>,
        what: &What,
        kind: Kind,
        sources: &[(&str, &[u8])],
        key: Option<&str>,
    ) -> Result<Trial, NotMade> {
        let cancel = CancelToken::new();
        ask_until(make, what, kind, sources, key, &cancel, |_| {})
    }

    /// The same, which `cancel` ends, and which tells `hear` how far it is.
    pub fn ask_until(
        make: impl FnOnce(&mut Work<'_>) -> Result<Vec<Made>, NotMade>,
        what: &What,
        kind: Kind,
        sources: &[(&str, &[u8])],
        key: Option<&str>,
        cancel: &CancelToken,
        mut hear: impl FnMut(f32),
    ) -> Result<Trial, NotMade> {
        let folder = tempfile::tempdir().expect("a folder");
        let put = |(index, (name, bytes)): (usize, &(&str, &[u8]))| {
            let place = folder.path().join(format!("from{index}"));
            fs::create_dir(&place).expect("a folder");
            let place = place.join(name);
            fs::write(&place, bytes).expect("it is written");
            place
        };
        let sources: Vec<PathBuf> = sources.iter().enumerate().map(put).collect();
        let into = folder.path().join("into");
        fs::create_dir(&into).expect("a folder");
        let key: Vec<Password> = key.map(password).into_iter().collect();
        let mut told = 0.0;
        let mut tell = |share: f32| {
            if share > STILL {
                assert!((told..=1.0).contains(&share), "{share} after {told}");
                told = share;
            }
            hear(share);
        };
        let made = make(&mut Work {
            what,
            kind,
            sources: &sources,
            passwords: &key,
            into: &into,
            tell: &mut tell,
            cancel,
        });
        match made {
            Ok(made) => {
                for one in &made {
                    assert!(one.path.starts_with(&into) && one.path.exists());
                }
                Ok(Trial { folder, made })
            }
            Err(why) => {
                assert_eq!(listed(&into), [""; 0], "{why:?} left something");
                Err(why)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, What};

    fn new(file: File) -> New<'static> {
        BufWriter::new(Heard { file, tell: &|| {} })
    }

    #[test]
    fn a_file_that_does_not_take_all_is_not_made() {
        let folder = tempfile::tempdir().expect("a folder");
        let place = folder.path().join("a");
        fs::write(&place, b"").expect("a file");
        // It is open to be read only, and what was put into it was not written yet.
        let mut file = new(File::open(&place).expect("a file"));
        file.write_all(b"all").expect("it is in memory");
        let why = written(file).map_err(NotMade::from);
        assert!(matches!(why, Err(NotMade::Io { .. })), "{why:?}");
    }

    /// A pipe stands for a disk that is a program or is far away: nobody sees to it that what it took is
    /// written once it is closed. The system says no when it is asked to write that out, so it was asked.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_a_disk_says_late_is_heard() {
        use std::os::fd::OwnedFd;
        let (_from, to) = io::pipe().expect("a pipe");
        let mut file = new(File::from(OwnedFd::from(to)));
        file.write_all(b"all").expect("it is in memory");
        let why = written(file).map_err(NotMade::from);
        assert!(matches!(why, Err(NotMade::Io { .. })), "{why:?}");
    }

    #[test]
    fn a_file_is_read_up_to_a_size_only() {
        let read = |most| {
            let make = match most {
                9 => |work: &mut Work<'_>| bytes(work, 0, 9).map(|_| Vec::new()),
                _ => |work: &mut Work<'_>| bytes(work, 0, 10).map(|_| Vec::new()),
            };
            let trial = trial::ask(make, &What::Text, Kind::Pdf, &[("a", &[1; 10])], None);
            trial.map(|_| ())
        };
        assert_eq!(read(10), Ok(()));
        assert_eq!(read(9), Err(NotMade::TooLarge));
    }

    #[test]
    fn it_is_told_of_the_right_source_while_that_is_read() {
        let long = vec![7; 3 << 20];
        let mut told = Vec::new();
        let read = trial::ask_until(
            |work| {
                bytes(work, 1, 4 << 20)
                    .map(|read| assert_eq!(read.len(), 3 << 20))
                    .map(|()| Vec::new())
            },
            &What::Merged,
            Kind::Pdf,
            &[("a", b"1"), ("b", &long)],
            None,
            &CancelToken::new(),
            |share| told.push(share),
        );
        assert!(read.is_ok());
        // No more than a megabyte is read at once.
        assert!(told.len() >= 3, "{told:?}");
        assert!(
            told.iter().all(|share| (share - 0.5).abs() < 0.001),
            "{told:?}"
        );
    }

    #[test]
    fn it_is_told_that_it_is_at_work_while_a_file_is_written() {
        let long = vec![7; 3 << 20];
        let mut told = 0;
        let made = trial::ask_until(
            |work| one(work, "a".into(), |file| Ok(file.write_all(&long)?)),
            &What::Merged,
            Kind::Pdf,
            &[("a", b"1")],
            None,
            &CancelToken::new(),
            |_| told += 1,
        );
        assert_eq!(made.expect("a file").only(), long);
        // No more than a megabyte is written at once.
        assert!(told >= 3, "{told}");
    }

    #[test]
    fn it_is_told_that_it_is_at_work_while_a_disk_takes_its_time() {
        let (tell, told) = mpsc::channel();
        // It ends once it was told of three times. The limit is for when that never comes.
        let slow = move || {
            let mut words = (0..3).map(|_| told.recv_timeout(Duration::from_secs(20)));
            words.try_for_each(|word| word.map_err(io::Error::other))
        };
        let tell = || {
            let _ = tell.send(());
        };
        let often = Duration::from_millis(1);
        assert!(waited(slow, &tell, often).is_ok());
        // What it gives is heard, however soon it comes.
        let why = waited(|| Err(io::ErrorKind::StorageFull.into()), &tell, OFTEN);
        assert_eq!(
            why.map_err(|why| why.kind()),
            Err(io::ErrorKind::StorageFull)
        );
    }

    #[test]
    fn what_is_no_file_is_not_read() {
        let folder = tempfile::tempdir().expect("a folder");
        let sources = [folder.path().join("none"), folder.path().to_owned()];
        let mut work = Work {
            what: &What::Text,
            kind: Kind::Pdf,
            sources: &sources,
            passwords: &[],
            into: folder.path(),
            tell: &mut |_| {},
            cancel: &CancelToken::new(),
        };
        for index in 0..sources.len() {
            assert!(matches!(
                bytes(&mut work, index, 10),
                Err(NotMade::Io { .. })
            ));
        }
    }
}
