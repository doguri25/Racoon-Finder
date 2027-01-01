//! A small file of the app's config folder: `settings.toml` ([`crate::settings`]) and
//! `collections.toml` ([`crate::collections`]), and one of its data folder, the labels and tags
//! ([`crate::stickers`]). It is read whole, written atomically (to a temporary
//! file beside it, synced to the disk, then renamed over the old one), so that a crash leaves the old
//! file or the new one, never half of one; and one that cannot be used is moved out of the way, never
//! copied over.
//!
//! Everything here blocks on the disk. [`Saver`] does the writing on worker threads, one at a time.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError, mpsc};
use std::time::{Duration, Instant};

/// How many times a save tries to put its file in place. On Windows an antivirus, an indexer
/// or a sync tool that has the old file open makes the rename fail for a moment.
const RENAME_TRIES: u32 = if cfg!(windows) { 3 } else { 1 };
/// The pause between two tries of the rename.
const RENAME_PAUSE: Duration = Duration::from_millis(50);
/// How many names a file that is moved out of the way tries before it stays where it is.
const BACKUP_TRIES: u32 = 1000;

/// The way a file that cannot be used is moved: [`rename_retrying`], or what a test puts in its place.
pub(crate) type Rename<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// A file of the config folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    /// Its name there.
    pub name: &'static str,
    /// The most bytes it can have: a larger one is no file that this app wrote, and it writes none.
    pub limit: u64,
}

impl ConfigFile {
    /// Where the file is in `config_dir`.
    pub fn path(self, config_dir: &Path) -> PathBuf {
        config_dir.join(self.name)
    }

    /// The file a save writes before it takes the place of this one.
    pub fn temp_path(self, config_dir: &Path) -> PathBuf {
        config_dir.join(format!("{}.tmp", self.name))
    }

    /// The text of the file in `config_dir`; `InvalidData` for one that is too large or not UTF-8.
    pub fn read(self, config_dir: &Path) -> io::Result<String> {
        String::from_utf8(self.read_bytes(config_dir)?)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
    }

    /// The bytes of the file in `config_dir`, for one of which a part may be used although another is
    /// no text; `InvalidData` for one that is too large.
    pub(crate) fn read_bytes(self, config_dir: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(self.path(config_dir))?
            .take(self.limit + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > self.limit {
            return Err(too_large());
        }
        Ok(bytes)
    }

    /// Writes `text` as the file in `config_dir` (made if missing), atomically: to a temporary file
    /// there, synced to the disk with `rf_platform::sync_file`, then renamed over the old one (tried
    /// again a few times on Windows), and the folder synced. The temporary file is removed when a step
    /// fails.
    pub fn write(self, config_dir: &Path, text: &str) -> io::Result<()> {
        // The next start could not read it, and the one that is there would be lost.
        if text.len() as u64 > self.limit {
            return Err(too_large());
        }
        std::fs::create_dir_all(config_dir)?;
        let temp = self.temp_path(config_dir);
        let written = write_synced(&temp, text.as_bytes())
            .and_then(|()| rename_retrying(&temp, &self.path(config_dir)));
        if written.is_err() {
            let _ = std::fs::remove_file(&temp);
            return written;
        }
        // Makes the rename durable. A folder that cannot be synced leaves, after a power loss, the
        // old file at worst, never half a file: nothing more to do then.
        let _ = rf_platform::sync_dir(config_dir);
        Ok(())
    }

    /// Whether `text` can be written to `config_dir`, where there is no such file yet: only a file that
    /// goes at once is made.
    pub(crate) fn try_write(self, config_dir: &Path, text: &str) -> io::Result<()> {
        std::fs::create_dir_all(config_dir)?;
        let temp = self.temp_path(config_dir);
        let written = write_synced(&temp, text.as_bytes());
        written.and(std::fs::remove_file(&temp))
    }

    /// The name the file is moved to at `at`: `settings.toml.bak-20261106-143207`.
    pub fn backup_name(self, at: jiff::civil::DateTime) -> String {
        format!("{}.bak-{}", self.name, at.strftime("%Y%m%d-%H%M%S"))
    }

    /// Moves the file, which cannot be used, out of the way at `at` with `rename`: where it is now, or
    /// `None` when it could not be moved.
    pub(crate) fn set_aside(
        self,
        config_dir: &Path,
        at: jiff::civil::DateTime,
        rename: Rename<'_>,
    ) -> Option<PathBuf> {
        let to = backup_path(config_dir, &self.backup_name(at), BACKUP_TRIES)?;
        rename(&self.path(config_dir), &to).is_ok().then_some(to)
    }
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the file is too large")
}

/// The local time, as the name of a backup shows it.
pub(crate) fn local_now() -> jiff::civil::DateTime {
    jiff::Zoned::now().datetime()
}

/// The first of `name`, `name-2`, `name-3`, … (at most `tries` names) in `config_dir` that
/// nothing is at: a backup is never put over another file. `None` when every name is taken, so
/// the file cannot be backed up.
fn backup_path(config_dir: &Path, name: &str, tries: u32) -> Option<PathBuf> {
    (1..=tries)
        .map(|number| match number {
            1 => config_dir.join(name),
            _ => config_dir.join(format!("{name}-{number}")),
        })
        .find(|path| std::fs::symlink_metadata(path).is_err())
}

/// Writes `bytes` to a new file at `path` and makes it durable.
pub(crate) fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    rf_platform::sync_file(&file)
}

/// Renames `from` over `to`, [`RENAME_TRIES`] times at most.
pub(crate) fn rename_retrying(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = RENAME_TRIES;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => {
                tries -= 1;
                if tries == 0 {
                    return Err(error);
                }
                std::thread::sleep(RENAME_PAUSE);
            }
        }
    }
}

/// Writes a file of the config folder on worker threads, one write at a time. Every
/// write has a number in the order it was asked for, and a write whose number is below that of
/// one already written is skipped: what was asked for last is what stays, even
/// when an earlier write waited longer. Clones share the order.
///
/// A saver that may not write (the file there could not be read, nor moved away) writes nothing and
/// reports success.
#[derive(Clone, Debug)]
pub struct Saver {
    file: ConfigFile,
    config_dir: Arc<PathBuf>,
    writable: bool,
    /// The number of the last write done; held while a write runs.
    written: Arc<Mutex<u64>>,
    next: Arc<AtomicU64>,
}

impl Saver {
    /// One that writes the settings.
    pub fn new(config_dir: PathBuf, writable: bool) -> Saver {
        Saver::of(crate::settings::FILE, config_dir, writable)
    }

    /// One that writes `file`.
    pub fn of(file: ConfigFile, config_dir: PathBuf, writable: bool) -> Saver {
        Saver {
            file,
            config_dir: Arc::new(config_dir),
            writable,
            written: Arc::new(Mutex::new(0)),
            next: Arc::new(AtomicU64::new(1)),
        }
    }

    /// The folder the file goes to.
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Whether this saver writes at all.
    pub fn writable(&self) -> bool {
        self.writable
    }

    /// Writes `text` on a new worker thread and returns at once; `done`
    /// gets the result there, `Ok` too when a later write made this one needless. `Err` when
    /// the thread could not start: nothing was written then.
    pub fn save_in_background(
        &self,
        text: String,
        done: impl FnOnce(io::Result<()>) + Send + 'static,
    ) -> io::Result<()> {
        self.save_made_in_background(move || Ok(text), done)
    }

    /// [`Saver::save_in_background`] for a text that `make` makes on the worker thread, when it is
    /// still wanted by then.
    pub fn save_made_in_background(
        &self,
        make: impl FnOnce() -> io::Result<String> + Send + 'static,
        done: impl FnOnce(io::Result<()>) + Send + 'static,
    ) -> io::Result<()> {
        let number = self.next.fetch_add(1, Ordering::SeqCst);
        let saver = self.clone();
        std::thread::Builder::new()
            .name("rf-ui-settings".to_owned())
            .spawn(move || done(saver.write(number, make)))
            .map(drop)
    }

    /// Writes `text` on a worker thread, after any write in progress, and waits up to `wait`
    /// for it: its result, or `None` when it has not ended by then (a hung network home; the
    /// write goes on, and the file is the old one or the new one either way). For the app's
    /// end, which must not hang on a disk. Blocks: call it on a worker thread.
    pub fn save_within(&self, text: String, wait: Duration) -> Option<io::Result<()>> {
        self.save_made_within(move || Ok(text), wait)
    }

    /// [`Saver::save_within`] for a text that `make` makes on the worker thread: the wait is for that too.
    pub fn save_made_within(
        &self,
        make: impl FnOnce() -> io::Result<String> + Send + 'static,
        wait: Duration,
    ) -> Option<io::Result<()>> {
        let (sent, result) = mpsc::channel();
        let started = self.save_made_in_background(make, move |done| {
            let _ = sent.send(done);
        });
        if let Err(error) = started {
            return Some(Err(error));
        }
        result.recv_timeout(wait).ok()
    }

    /// Writes nothing from now on, however many saves are asked for: waits up to `wait` for a
    /// write under way to end (it has, when this returns `true`), and the saves after it are
    /// skipped. For the removal of the app, which must not find its folder written again. Blocks.
    pub fn stop_within(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            match self.written.try_lock() {
                Ok(mut written) => {
                    *written = u64::MAX;
                    return true;
                }
                Err(TryLockError::Poisoned(poisoned)) => {
                    *poisoned.into_inner() = u64::MAX;
                    return true;
                }
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => return false,
            }
        }
    }

    fn write(&self, number: u64, make: impl FnOnce() -> io::Result<String>) -> io::Result<()> {
        if !self.writable {
            return Ok(());
        }
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if *written > number {
            return Ok(());
        }
        let text = make()?;
        *written = number;
        self.file.write(&self.config_dir, &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: ConfigFile = ConfigFile {
        name: "some.toml",
        limit: 8,
    };

    #[test]
    fn a_backup_is_never_put_over_another() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let name = "some.toml.bak-20261106-143207";
        for taken in [name.to_owned(), format!("{name}-2")] {
            std::fs::write(dir.path().join(taken), "older").expect("written");
        }
        assert_eq!(
            backup_path(dir.path(), name, 3),
            Some(dir.path().join(format!("{name}-3")))
        );
        assert_eq!(backup_path(dir.path(), name, 2), None);
        assert_eq!(backup_path(dir.path(), name, 0), None);
    }

    #[test]
    fn a_file_is_read_up_to_its_limit() {
        let dir = tempfile::tempdir().expect("a temp dir");
        FILE.write(dir.path(), "12345678").expect("written");
        assert_eq!(FILE.read(dir.path()).expect("read"), "12345678");
        // No longer one is written: the next start could not read it.
        let error = FILE.write(dir.path(), "123456789").expect_err("too large");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(FILE.read(dir.path()).expect("read"), "12345678");
        std::fs::write(FILE.path(dir.path()), "123456789").expect("written");
        let error = FILE.read(dir.path()).expect_err("too large");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!FILE.temp_path(dir.path()).exists());
    }

    fn read(dir: &Path) -> String {
        FILE.read(dir).expect("read")
    }

    /// Whether the saver wrote `text`, or said so.
    fn saved(saver: &Saver, text: &str) -> bool {
        matches!(
            saver.save_within(text.to_owned(), Duration::from_secs(10)),
            Some(Ok(()))
        )
    }

    #[test]
    fn the_saver_keeps_what_was_asked_for_last() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let saver = Saver::of(FILE, dir.path().to_owned(), true);
        let (sent, received) = mpsc::channel();
        for text in ["1", "2", "3"] {
            let sent = sent.clone();
            saver
                .save_in_background(text.to_owned(), move |result| {
                    let _ = sent.send(result.is_ok());
                })
                .expect("the thread starts");
        }
        assert!(saved(&saver, "last"));
        for _ in 0..3 {
            assert!(received.recv().expect("each write reports"));
        }
        assert_eq!(read(dir.path()), "last");
    }

    #[test]
    fn a_stopped_saver_writes_nothing_more() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let saver = Saver::of(FILE, dir.path().to_owned(), true);
        assert!(saved(&saver, "first"));

        assert!(saver.stop_within(Duration::from_secs(10)));

        // A save asked for after that reports success and writes nothing, and a folder that was
        // deleted is not made again.
        assert!(saved(&saver, "later"));
        assert_eq!(read(dir.path()), "first");
        std::fs::remove_dir_all(dir.path()).expect("deleted");
        assert!(saved(&saver, "later"));
        assert!(!dir.path().exists());
        // The tempdir's own drop finds nothing to delete; that is fine.
    }

    #[test]
    fn a_saver_stops_once_a_write_under_way_ends_and_gives_up_on_a_hung_one() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let saver = Saver::of(FILE, dir.path().to_owned(), true);
        let hung = saver.written.lock().expect("not poisoned");

        let started = Instant::now();
        assert!(!saver.stop_within(Duration::from_millis(100)));
        assert!(started.elapsed() < Duration::from_secs(5));

        drop(hung);
        assert!(saver.stop_within(Duration::from_secs(10)));
    }

    #[test]
    fn the_last_save_does_not_wait_for_a_hung_write() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let saver = Saver::of(FILE, dir.path().to_owned(), true);
        // A write that hangs (a network home that stopped answering) holds the saver.
        let hung = saver.written.lock().expect("not poisoned");

        let started = Instant::now();
        let result = saver.save_within("text".to_owned(), Duration::from_millis(200));

        assert!(result.is_none(), "it does not wait for the write");
        assert!(started.elapsed() < Duration::from_secs(5));
        // The write goes on once the hung one ends.
        drop(hung);
        let deadline = Instant::now() + Duration::from_secs(10);
        while FILE.read(dir.path()).ok().as_deref() != Some("text") {
            assert!(Instant::now() < deadline, "the write ends");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_text_that_cannot_be_made_leaves_the_file() {
        let dir = tempfile::tempdir().expect("a temp dir");
        FILE.write(dir.path(), "old").expect("written");
        let saver = Saver::of(FILE, dir.path().to_owned(), true);
        let (sent, result) = mpsc::channel();
        saver
            .save_made_in_background(
                || Err(io::Error::other("no text")),
                move |done| sent.send(done).expect("the test waits"),
            )
            .expect("a thread");
        assert!(result.recv().expect("an end").is_err());
        assert_eq!(read(dir.path()), "old");
        assert!(saved(&saver, "new"));
        assert_eq!(read(dir.path()), "new");
    }
}
