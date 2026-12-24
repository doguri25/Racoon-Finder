//! What is in a folder or an archive, for its preview: how much the folder holds
//! ([`size_of`]), and the first items of the archive ([`archive`]).
//!
//! Both go through everything there is, which takes as long as it takes: past a time they stop,
//! and what they found so far shows as that ([`within`]).

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rf_archive::Format;
use rf_core::{Entry, EntryKind, VPath};
use rf_vfs::{CancelToken, SortSpec, Vfs, VisibilityFilter, sort_entries};

use super::{ArchivePreview, FolderSize, PreviewContent};
use crate::format::file_icon;
use crate::loader::is_locked;
use crate::marks::{Item, Rows};
use crate::properties::{MeasureItem, MeasureNews, MeasureRequest, measure};

/// How long the size of a folder is counted.
const SIZE_LATEST: Duration = Duration::from_millis(1500);
/// How long an archive is looked through. One that is packed as a whole (`tar.gz`) is unpacked
/// for that.
const ARCHIVE_LATEST: Duration = Duration::from_secs(4);
/// How many items of an archive show.
pub const SHOWN_ITEMS: usize = 300;

/// What `work` returns, with a token that is cancelled once `cancel` is, or `latest` from now.
fn within<T>(latest: Duration, cancel: &CancelToken, work: impl FnOnce(&CancelToken) -> T) -> T {
    /// How often `cancel` is looked at.
    const LOOK: Duration = Duration::from_millis(20);
    let stop = CancelToken::new();
    let until = Instant::now() + latest;
    // Goes when the work is done, a panic in it too, and the watch ends.
    let (_working, worked) = mpsc::channel::<()>();
    let (asked, stops) = (cancel.clone(), stop.clone());
    let watch = move || {
        let waits = || worked.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout);
        while waits() && !asked.is_cancelled() && Instant::now() < until {}
        stops.cancel();
    };
    let watch = thread::Builder::new()
        .name("rf-ui-preview-watch".to_owned())
        .spawn(watch);
    if watch.is_err() {
        stop.cancel();
    }
    work(&stop)
}

/// How much is in the folder `dir`, counted as the properties window does ([`measure`]), but for
/// what is in folders stored online only: to ask for that is to download it. `None` when `cancel`
/// stopped it.
pub fn size_of(dir: &VPath, vfs: &Vfs, cancel: &CancelToken) -> Option<FolderSize> {
    let request = MeasureRequest {
        generation: 0,
        items: vec![MeasureItem {
            path: dir.clone(),
            entry: None,
        }],
        single: false,
        online: false,
    };
    let (mut so_far, mut there) = (0, true);
    let whole = within(SIZE_LATEST, cancel, |stop| {
        measure(
            &request,
            vfs,
            stop,
            Duration::ZERO,
            &mut |news| match news {
                MeasureNews::Counted { tally, .. } => so_far = tally.bytes,
                MeasureNews::Stated { result, .. } => there = result.is_ok(),
                MeasureNews::Linked { .. }
                | MeasureNews::Tagged { .. }
                | MeasureNews::Unlisted { .. } => {}
            },
        )
    });
    if cancel.is_cancelled() {
        return None;
    }
    Some(match whole {
        Some(tally) => FolderSize {
            bytes: tally.bytes,
            whole: there && tally.unreadable + tally.elsewhere == 0,
        },
        None => FolderSize {
            bytes: so_far,
            whole: false,
        },
    })
}

/// What is in the archive in the file `file`, the items `filter` shows; `None` when there is
/// nothing to say of it but that it is a file: it has another name than it is, or is damaged, or
/// `cancel` stopped it.
pub fn archive(
    file: &VPath,
    vfs: &Vfs,
    filter: VisibilityFilter,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    if !file.file_name().is_some_and(Format::is_archive_name) {
        return None;
    }
    let mut walk = Walk::new(filter);
    let root = VPath::archive(file);
    match within(ARCHIVE_LATEST, cancel, |stop| walk.all(root, vfs, stop)) {
        Ok(()) => Some(PreviewContent::Archive(walk.found)),
        Err(error) if is_locked(error.kind()) => Some(PreviewContent::Locked),
        Err(_) if cancel.is_cancelled() => None,
        // Its time was over.
        Err(rf_core::Error::Cancelled) if walk.found.files + walk.found.folders > 0 => {
            walk.found.whole = false;
            Some(PreviewContent::Archive(walk.found))
        }
        Err(rf_core::Error::Cancelled) => Some(PreviewContent::TooLarge),
        Err(_) => None,
    }
}

/// The way through an archive, each folder before what comes after it.
struct Walk {
    filter: VisibilityFilter,
    rows: Vec<Item>,
    found: ArchivePreview,
}

impl Walk {
    fn new(filter: VisibilityFilter) -> Walk {
        Walk {
            filter,
            rows: Vec::new(),
            found: ArchivePreview {
                rows: Rows::None,
                files: 0,
                folders: 0,
                bytes: 0,
                whole: true,
                more: false,
            },
        }
    }

    fn all(&mut self, root: VPath, vfs: &Vfs, stop: &CancelToken) -> rf_core::Result<()> {
        let provider = vfs.provider(&root)?;
        let list = |dir: &VPath| {
            let mut entries: Vec<Entry> = Vec::new();
            provider.list(dir, stop, &mut |batch| entries.extend(batch))?;
            // As the panes show them. The last one is taken first.
            sort_entries(&mut entries, &SortSpec::default());
            entries.reverse();
            Ok::<_, rf_core::Error>(entries)
        };
        let first = list(&root)?;
        // The folders under way: what is left of each, and whether it shows.
        let mut open = vec![(root, first, true)];
        let mut result = Ok(());
        while let Some((dir, entries, shows)) = open.last_mut() {
            let Some(entry) = entries.pop() else {
                open.pop();
                continue;
            };
            let shows = *shows && self.filter.is_visible(&entry);
            let inner = dir.join(&entry.name);
            let depth = open.len() - 1;
            self.take(&entry, depth, shows);
            if entry.kind != EntryKind::Dir {
                continue;
            }
            // A name that is no name of the disk has no address.
            let Ok(inner) = inner else {
                self.found.whole = false;
                continue;
            };
            match list(&inner) {
                Ok(entries) => open.push((inner, entries, shows)),
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        self.found.rows = Rows::Items(std::mem::take(&mut self.rows).into());
        result
    }

    fn take(&mut self, entry: &Entry, depth: usize, shows: bool) {
        let file = entry.kind == EntryKind::File;
        if entry.kind == EntryKind::Dir {
            self.found.folders += 1;
        } else {
            self.found.files += 1;
        }
        if file {
            self.found.bytes = self.found.bytes.saturating_add(entry.size);
        }
        if !shows {
            return;
        }
        if self.rows.len() >= SHOWN_ITEMS {
            self.found.more = true;
            return;
        }
        self.rows.push(Item {
            name: entry.shown_name().to_string_lossy().into_owned(),
            icon: file_icon(entry),
            depth: u8::try_from(depth).unwrap_or(u8::MAX),
            size: file.then_some(entry.size),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write as _};
    use std::path::Path;

    use super::*;
    use crate::files::Files;

    /// A ZIP file with `files`, each with as many bytes as said; a name that ends in `/` is a
    /// folder.
    fn zip(files: &[(&str, usize)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, size) in files {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            if name.ends_with('/') {
                zip.add_directory(*name, options).expect("a folder");
                continue;
            }
            zip.start_file(*name, options).expect("begun");
            zip.write_all(&vec![b'x'; *size]).expect("written");
        }
        zip.finish().expect("ended").into_inner()
    }

    /// What the archive `bytes`, called `name`, shows.
    fn shown(name: &str, bytes: &[u8]) -> Option<PreviewContent> {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let file = dir.path().join(name);
        std::fs::write(&file, bytes).expect("written");
        let files = Files::new(&dir.path().join("inside"));
        let file = VPath::local(&file).expect("a path");
        let filter = VisibilityFilter::default();
        archive(&file, &files.readable(), filter, &CancelToken::new())
    }

    fn found(name: &str, bytes: &[u8]) -> (ArchivePreview, Vec<Item>) {
        match shown(name, bytes) {
            Some(PreviewContent::Archive(archive)) => match archive.rows.clone() {
                Rows::Items(items) => (archive, items.to_vec()),
                rows => panic!("no items: {rows:?}"),
            },
            other => panic!("no archive: {other:?}"),
        }
    }

    #[test]
    fn an_archive_shows_what_is_in_it() {
        let bytes = zip(&[
            ("a10.txt", 10),
            ("문서/깊은 곳/c.txt", 2000),
            ("a9.txt", 9),
            ("문서/b.png", 100),
            ("빈 폴더/", 0),
        ]);
        let (archive, items) = found("모음.zip", &bytes);
        // As the panes list them: the folders first, each with what it holds after it.
        let rows: Vec<_> = items
            .iter()
            .map(|item| (item.depth, item.name.as_str(), item.icon, item.size))
            .collect();
        assert_eq!(
            rows,
            [
                (0, "문서", "folder", None),
                (1, "깊은 곳", "folder", None),
                (2, "c.txt", "document", Some(2000)),
                (1, "b.png", "image", Some(100)),
                (0, "빈 폴더", "folder", None),
                (0, "a9.txt", "document", Some(9)),
                (0, "a10.txt", "document", Some(10)),
            ]
        );
        assert_eq!((archive.files, archive.folders), (4, 3));
        assert_eq!((archive.bytes, archive.whole), (2119, true));
        assert!(!archive.more);
        // Not the name but the content counts for a file, and not for an archive of another name.
        assert_eq!(shown("모음.txt", &bytes), None);
        let (empty, items) = found("빈.zip", &zip(&[]));
        assert_eq!((empty.files, empty.folders, items.len()), (0, 0, 0));
    }

    #[test]
    fn only_the_first_items_of_a_large_archive_show() {
        let names: Vec<String> = (0..400).map(|at| format!("d/{at}.txt")).collect();
        let files: Vec<(&str, usize)> = names.iter().map(|name| (name.as_str(), 1)).collect();
        let (archive, items) = found("많음.zip", &zip(&files));
        assert_eq!((items.len(), archive.more), (SHOWN_ITEMS, true));
        assert_eq!(items[SHOWN_ITEMS - 1].name, "298.txt");
        // All of them count.
        assert_eq!((archive.files, archive.bytes), (400, 400));
        assert!(archive.whole);
    }

    #[test]
    fn what_the_panes_hide_counts_and_does_not_show() {
        let (archive, items) = found("a.zip", &zip(&[(".git/config", 5), ("b.txt", 1)]));
        let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
        // On Windows a dot hides nothing.
        let shown: &[&str] = if cfg!(windows) {
            &[".git", "config", "b.txt"]
        } else {
            &["b.txt"]
        };
        assert_eq!(names, shown);
        assert_eq!((archive.files, archive.folders, archive.bytes), (2, 1, 6));
        assert!(!archive.more);
    }

    #[test]
    fn a_locked_list_says_so() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rf-archive/tests/data/7z");
        let read = |name: &str| std::fs::read(data.join(name)).expect("a file");
        let locked = shown("a.7z", &read("hidden.7z"));
        assert_eq!(locked, Some(PreviewContent::Locked));
        // Of one that locks the content alone, the list can be read.
        assert_ne!(found("a.7z", &read("locked.7z")).1, []);
    }

    #[test]
    fn what_is_no_archive_shows_as_a_file() {
        assert_eq!(shown("a.zip", b"not an archive at all"), None);
        assert_eq!(shown("a.7z", b""), None);
    }

    #[test]
    fn a_folder_tells_how_much_it_holds() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let deep = dir.path().join("a/b/c");
        std::fs::create_dir_all(&deep).expect("folders");
        for (path, size) in [("x", 1000), ("a/.y", 200), ("a/b/c/z", 30)] {
            std::fs::write(dir.path().join(path), vec![0; size]).expect("written");
        }
        let vfs = Vfs::with_local();
        let size = |path: &Path| {
            let path = VPath::local(path).expect("a path");
            size_of(&path, &vfs, &CancelToken::new())
        };
        let whole = |bytes| Some(FolderSize { bytes, whole: true });
        assert_eq!(size(dir.path()), whole(1230));
        assert_eq!(size(&deep), whole(30));
        // One that is gone is not empty.
        let gone = FolderSize {
            bytes: 0,
            whole: false,
        };
        assert_eq!(size(&dir.path().join("없음")), Some(gone));
        let cancel = CancelToken::new();
        cancel.cancel();
        let path = VPath::local(dir.path()).expect("a path");
        assert_eq!(size_of(&path, &vfs, &cancel), None);
    }

    #[test]
    fn work_stops_when_its_time_is_over_or_it_is_told() {
        let endless = |stop: &CancelToken| {
            while !stop.is_cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
        };
        let begun = Instant::now();
        let time = Duration::from_millis(100);
        within(time, &CancelToken::new(), endless);
        assert!(begun.elapsed() >= time);
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let stopping = thread::spawn(move || stop.cancel());
        within(Duration::from_hours(1), &cancel, endless);
        stopping.join().expect("a thread");
        // Work that ends by itself is not waited for.
        assert_eq!(
            within(Duration::from_hours(1), &CancelToken::new(), |_| 7),
            7
        );
    }
}
