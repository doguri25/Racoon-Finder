//! Archives in jobs: what is copied out of one.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use common::{at, gzip, noise, provider, put, read};
use rf_core::{ErrorKind, VPath};
use rf_jobs::{
    ExecEnv, JobId, JobReport, JobSpec, NonInteractive, Outcome, TransferMode, TransferOptions,
    TransferSpec, execute,
};
use rf_vfs::{CancelToken, Provider, Vfs};
use tar::{Builder, EntryType, Header};

/// Copies `items` into the folder `to`.
fn unpack(archives: Arc<dyn Provider>, items: &[VPath], to: &Path) -> JobReport {
    let to = VPath::local(to).expect("a path");
    let options = TransferOptions::default();
    let spec = TransferSpec::into_dir(TransferMode::Copy, items, &to, options).expect("a job");
    let mut vfs = Vfs::with_local();
    vfs.register(archives);
    let env = ExecEnv::new(&vfs, &NonInteractive);
    execute(JobId::generate(), &JobSpec::Transfer(spec), &env)
}

/// Every file below `dir` by its path from there, with what is in it.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(at) = dirs.pop() {
        for entry in std::fs::read_dir(at).expect("listed") {
            let path = entry.expect("listed").path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let name = path.strip_prefix(dir).expect("below").to_str();
                let name = name.expect("text").replace('\\', "/");
                files.insert(name, std::fs::read(&path).expect("read"));
            }
        }
    }
    files
}

/// Whether the files below `dir` are the ones of `expected`. It names the first that is not.
fn check(dir: &Path, expected: &BTreeMap<String, Vec<u8>>) {
    let files = files(dir);
    let names = |files: &BTreeMap<String, Vec<u8>>| files.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&files), names(expected));
    let other = files
        .iter()
        .find(|(name, bytes)| expected[*name] != **bytes);
    assert_eq!(other.map(|(name, _)| name), None);
}

/// Files of three folders in turn, so that none of the folders is in one piece.
fn mixed() -> (Vec<u8>, BTreeMap<String, Vec<u8>>) {
    let mut tar = Builder::new(Vec::new());
    let mut files = BTreeMap::new();
    let noise = noise(5 << 20);
    let mut add = |name: String, bytes: &[u8]| {
        let mut header = Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, &name, bytes).expect("added");
        files.insert(name, bytes.to_vec());
    };
    for n in 0..300 {
        add(format!("d/{}/{n}", n % 3), format!("text {n}").as_bytes());
        if n == 100 {
            add("d/2/large".to_owned(), &noise);
        }
    }
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Link);
    header.set_size(0);
    tar.append_link(&mut header, "d/again", "d/1/7")
        .expect("added");
    files.insert("d/again".to_owned(), b"text 7".to_vec());
    (tar.into_inner().expect("a tar"), files)
}

/// A job that is stopped while it goes to an item of a packed tar is a stopped job.
#[test]
fn an_open_in_a_stopped_job_is_cancelled() {
    let dir = tempfile::tempdir().expect("a folder");
    let root = put(dir.path(), "a.tgz", &gzip(&mixed().0));
    let p = provider(dir.path());
    let cancel = CancelToken::new();
    let reading = p.reading(&[&root], &cancel).expect("a packed tar");
    assert_eq!(read(&p, &at(&root, "d/0/0")).expect("read"), b"text 0");
    cancel.cancel();
    let stopped = p.open_read(&at(&root, "d/2/299")).map(drop);
    assert_eq!(stopped.expect_err("stopped").kind(), ErrorKind::Cancelled);
    drop(reading);
    let last = read(&p, &at(&root, "d/2/299")).expect("read");
    assert_eq!(last, b"text 299");
    // What opens as fast by itself needs none of that.
    let plain = put(dir.path(), "a.tar", &mixed().0);
    assert!(p.reading(&[&plain], &CancelToken::new()).is_none());
}

#[test]
fn a_copy_out_of_an_archive_has_all_of_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let (tar, expected) = mixed();
    for (name, bytes) in [("a.tgz", gzip(&tar)), ("a.tar", tar)] {
        let root = put(dir.path(), name, &bytes);
        let out = tempfile::tempdir().expect("a folder");
        let archives = Arc::new(provider(dir.path()));
        let report = unpack(archives, &[at(&root, "d")], out.path());
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        check(out.path(), &expected);
    }
}

/// How often a job goes through an archive. The archive is replaced while the job reads it, which
/// Windows does not let anybody do.
#[cfg(unix)]
mod once {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rf_archive::ArchiveProvider;
    use rf_core::{Entry, Result, Scheme};
    use rf_vfs::{
        Capabilities, DeleteMode, Deleted, DiskSpace, Extras, LinkTarget, ReadStream, Reading,
        RenameMode, WatchHandle, WatchSink, WriteMode, WriteStream,
    };

    use super::*;
    use crate::common::take;

    /// An [`ArchiveProvider`] that calls `opened` with the number of items opened so far.
    struct Watched<F> {
        inner: ArchiveProvider,
        count: AtomicUsize,
        opened: F,
    }

    impl<F> std::fmt::Debug for Watched<F> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_tuple("Watched").field(&self.inner).finish()
        }
    }

    impl<F: Fn(usize) + Send + Sync + 'static> Provider for Watched<F> {
        fn scheme(&self) -> Scheme {
            self.inner.scheme()
        }
        fn capabilities(&self, path: &VPath) -> Capabilities {
            self.inner.capabilities(path)
        }
        fn list(
            &self,
            dir: &VPath,
            cancel: &CancelToken,
            sink: &mut dyn FnMut(Vec<Entry>),
        ) -> Result<()> {
            self.inner.list(dir, cancel, sink)
        }
        fn stat(&self, path: &VPath) -> Result<Entry> {
            self.inner.stat(path)
        }
        fn stat_target(&self, path: &VPath) -> Result<Entry> {
            self.inner.stat_target(path)
        }
        fn read_link(&self, path: &VPath) -> Result<LinkTarget> {
            self.inner.read_link(path)
        }
        fn keeps_links_inside(&self) -> bool {
            self.inner.keeps_links_inside()
        }
        fn extras(&self, path: &VPath) -> Extras {
            self.inner.extras(path)
        }
        fn packed_size(&self, path: &VPath) -> Option<u64> {
            self.inner.packed_size(path)
        }
        fn reading(&self, items: &[&VPath], cancel: &CancelToken) -> Option<Box<dyn Reading>> {
            self.inner.reading(items, cancel)
        }
        fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
            let opened = self.inner.open_read(path);
            (self.opened)(self.count.fetch_add(1, Ordering::Relaxed) + 1);
            opened
        }
        fn create_dir(&self, path: &VPath) -> Result<()> {
            self.inner.create_dir(path)
        }
        fn create_file(&self, path: &VPath) -> Result<()> {
            self.inner.create_file(path)
        }
        fn rename(&self, from: &VPath, to: &VPath, mode: RenameMode) -> Result<()> {
            self.inner.rename(from, to, mode)
        }
        fn delete(&self, path: &VPath, mode: DeleteMode) -> Result<Deleted> {
            self.inner.delete(path, mode)
        }
        fn open_write(&self, path: &VPath, mode: WriteMode) -> Result<Box<dyn WriteStream>> {
            self.inner.open_write(path, mode)
        }
        fn space(&self, path: &VPath) -> Result<Option<DiskSpace>> {
            self.inner.space(path)
        }
        fn watch(&self, dir: &VPath, sink: WatchSink) -> Result<WatchHandle> {
            self.inner.watch(dir, sink)
        }
    }

    /// Copies `items` of the archive `name` in `dir`. After the first item the archive has other
    /// bytes, with the size and the time it had: whoever opens it again gets nothing.
    fn check_once(dir: &Path, name: &str, items: &[&str], expected: &BTreeMap<String, Vec<u8>>) {
        let archive = dir.join(name);
        let root = VPath::archive(&VPath::local(&archive).expect("a path"));
        let opened = move |count| {
            if count == 1 {
                let was = std::fs::metadata(&archive).expect("there");
                let new = archive.with_extension("new");
                let zeros = vec![0; usize::try_from(was.len()).expect("small")];
                std::fs::write(&new, zeros).expect("written");
                let file = std::fs::File::options().write(true).open(&new);
                file.and_then(|file| file.set_modified(was.modified()?))
                    .expect("its time");
                std::fs::rename(&new, &archive).expect("replaced");
            }
        };
        let kept = tempfile::tempdir().expect("a folder");
        let archives = Arc::new(Watched {
            inner: provider(kept.path()),
            count: AtomicUsize::new(0),
            opened,
        });
        let out = tempfile::tempdir().expect("a folder");
        let items: Vec<VPath> = items.iter().map(|item| at(&root, item)).collect();
        let report = unpack(archives.clone(), &items, out.path());
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        check(out.path(), expected);
        let links = expected
            .keys()
            .filter(|name| out.path().join(name).is_symlink());
        let read = expected.len() - links.count();
        assert_eq!(archives.count.load(Ordering::Relaxed), read);
        // Nothing is left of what was kept for its turn.
        assert_eq!(std::fs::read_dir(kept.path()).expect("there").count(), 0);
    }

    #[test]
    fn a_job_goes_through_a_packed_tar_once() {
        let dir = tempfile::tempdir().expect("a folder");
        let (tar, expected) = mixed();
        put(dir.path(), "a.tgz", &gzip(&tar));
        check_once(dir.path(), "a.tgz", &["d"], &expected);
    }

    /// What is in the archive that comes with the tests, read one by one.
    fn expected(root: &VPath, items: &[&str]) -> BTreeMap<String, Vec<u8>> {
        let kept = tempfile::tempdir().expect("a folder");
        let p = provider(kept.path());
        items
            .iter()
            .map(|&item| (item.to_owned(), read(&p, &at(root, item)).expect("read")))
            .collect()
    }

    #[test]
    fn a_solid_7z_is_unpacked_once() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = take(dir.path(), "7z/solid.7z");
        let mut files = expected(&root, &["calls.exe", "docs/text.txt", "one.txt"]);
        files.insert("docs/none.txt".to_owned(), Vec::new());
        // Not in the order they are packed in.
        let items = ["calls.exe", "one.txt", "docs"];
        check_once(dir.path(), "solid.7z", &items, &files);
    }

    /// Where a link leads is packed as what is in a file is.
    #[test]
    fn links_in_a_solid_7z_are_read_on_the_way() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = take(dir.path(), "7z/links.7z");
        let mut files = expected(&root, &["f1", "f2", "f3"]);
        for (link, file) in [("a1", "f1"), ("b2", "f2"), ("g3", "f3")] {
            files.insert(link.to_owned(), files[file].clone());
        }
        let items = ["f3", "g3", "a1", "f1", "b2", "f2"];
        check_once(dir.path(), "links.7z", &items, &files);
    }

    #[test]
    fn a_solid_rar_is_unpacked_once() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = take(dir.path(), "rar/rar5_solid.rar");
        let items = ["test5.bin", "test.bin", "test3.bin", "test2.bin"];
        let files = expected(&root, &items);
        check_once(dir.path(), "rar5_solid.rar", &items, &files);
    }
}
