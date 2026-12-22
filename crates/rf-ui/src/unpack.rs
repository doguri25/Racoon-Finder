//! What unpacking archives (ARC-05) is to a job: copies of what is in them. Which copies, and under
//! which names, takes a look into the archives and the folders ([`plan`]), which is a worker's.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};

use rf_archive::unpacked_name;
use rf_core::{Entry, EntryKind, Error, Os, Result, VPath};
use rf_jobs::{MAX_NUMBERED, TransferItem, numbered_name};
use rf_vfs::{CancelToken, Vfs};

use crate::loader::is_locked;

/// How an archive is unpacked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnpackWay {
    /// 여기에 풀기: what is at its top goes into the folder as it is.
    Here,
    /// ‘이름’ 폴더에 풀기: all of it goes into a new folder named for the archive.
    Named,
    /// 알아서 풀기: the one item at its top goes into the folder, and more than one into a new
    /// folder named for the archive. A name that is taken gets a number: nothing that was there
    /// is changed or asked about.
    Auto,
}

/// Archives to unpack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpack {
    /// The inside of each archive, and the folder it is unpacked in.
    pub archives: Vec<(VPath, VPath)>,
    pub way: UnpackWay,
    /// The pane it was asked for in.
    pub origin: usize,
}

/// What [`plan`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Planned {
    /// What to copy, and to where.
    Copies(Vec<TransferItem>),
    /// The list of an archive is locked: what its password unlocks (`Provider::unlock`).
    Locked(VPath),
}

/// The copies that unpack the archives of `asked`. An archive that cannot be read is among them,
/// for the job to say why. Blocks, and for as long as it takes to go through an archive that keeps
/// no list (a packed TAR): call it on a worker thread.
pub fn plan(vfs: &Vfs, asked: &Unpack, cancel: &CancelToken) -> Planned {
    let mut copies = Vec::new();
    let mut names = Names {
        vfs,
        given: HashSet::new(),
    };
    for (archive, to) in &asked.archives {
        let top = match asked.way {
            // The job itself asks for the password of a locked list.
            UnpackWay::Named => None,
            UnpackWay::Here | UnpackWay::Auto => match top_of(vfs, archive, cancel) {
                Ok(top) => Some(top),
                Err(error) => {
                    let locked = is_locked(error.kind());
                    if let Error::Io { path, .. } = error
                        && locked
                    {
                        return Planned::Locked(path);
                    }
                    None
                }
            },
        };
        let into = |source: Option<VPath>, target: Option<VPath>| {
            let (source, target) = source.zip(target)?;
            Some(TransferItem { source, target })
        };
        match (asked.way, top.as_deref()) {
            (UnpackWay::Here, Some(top)) => copies.extend(top.iter().filter_map(|entry| {
                into(archive.join(&entry.name).ok(), to.join(&entry.name).ok())
            })),
            (UnpackWay::Auto, Some([only])) => copies.extend(into(
                archive.join(&only.name).ok(),
                names.free(to, &only.name, only.kind == EntryKind::Dir),
            )),
            _ => copies.extend(into(
                Some(archive.clone()),
                names.free(to, &folder_name(archive), true),
            )),
        }
    }
    Planned::Copies(copies)
}

/// What is at the top of `archive`.
fn top_of(vfs: &Vfs, archive: &VPath, cancel: &CancelToken) -> Result<Vec<Entry>> {
    let mut top = Vec::new();
    vfs.provider(archive)?
        .list(archive, cancel, &mut |batch| top.extend(batch))?;
    Ok(top)
}

/// The name of the folder that `archive`, the inside of one, is unpacked into: its file's, without
/// what says that it is an archive (`사진.tar.gz` is `사진`).
pub fn folder_name(archive: &VPath) -> OsString {
    let file = archive.shown_name().unwrap_or_default();
    let name = file.to_string_lossy();
    // Windows takes no name that ends in a space or a dot (`사진 .zip`).
    let folder = unpacked_name(&name).trim_end_matches([' ', '.']);
    if folder.is_empty() {
        file
    } else {
        folder.into()
    }
}

/// The names for new items.
struct Names<'a> {
    vfs: &'a Vfs,
    /// The names given, which nothing has yet, in small letters: many file systems take `A` and `a`
    /// for one.
    given: HashSet<(VPath, String)>,
}

impl Names<'_> {
    /// `name` in `folder`, with the first number that leaves it free when it is taken. `None` for a
    /// name the folder cannot have.
    fn free(&mut self, folder: &VPath, name: &OsStr, is_dir: bool) -> Option<VPath> {
        let numbered = (2..=MAX_NUMBERED).map(|n| numbered_name(name, n, is_dir, Os::CURRENT));
        for name in std::iter::once(name.to_os_string()).chain(numbered) {
            let path = folder.join(&name).ok()?;
            let key = (folder.clone(), name.to_string_lossy().to_lowercase());
            if self.given.contains(&key) || self.is_there(&path) {
                continue;
            }
            self.given.insert(key);
            return Some(path);
        }
        // Every number is taken: the job asks what to do.
        folder.join(name).ok()
    }

    /// Whether something is at `path`, as far as can be told.
    fn is_there(&self, path: &VPath) -> bool {
        let provider = self.vfs.provider(path);
        provider.is_ok_and(|provider| provider.stat(path).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::Arc;

    use rf_archive::ArchiveProvider;

    use super::*;

    struct Bench {
        dir: tempfile::TempDir,
        vfs: Vfs,
    }

    impl Bench {
        fn new() -> Bench {
            let dir = tempfile::tempdir().expect("a folder");
            let mut vfs = Vfs::with_local();
            vfs.register(Arc::new(ArchiveProvider::new(dir.path().join("work"))));
            std::fs::create_dir(dir.path().join("a")).expect("made");
            Bench { dir, vfs }
        }

        /// The folder the archives are in and go into.
        fn folder(&self) -> VPath {
            VPath::local(self.dir.path().join("a")).expect("a path")
        }

        fn at(&self, name: &str) -> VPath {
            self.folder().join(name).expect("a name")
        }

        /// The inside of the ZIP file `name`, made with an empty file for each of `names`.
        fn zip(&self, name: &str, names: &[&str]) -> VPath {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for name in names {
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                zip.start_file(*name, options).expect("begun");
                zip.write_all(b"x").expect("written");
            }
            let bytes = zip.finish().expect("ended").into_inner();
            self.put(name, &bytes)
        }

        fn put(&self, name: &str, bytes: &[u8]) -> VPath {
            let file = self.at(name);
            std::fs::write(file.as_local().expect("a file"), bytes).expect("written");
            VPath::archive(&file)
        }

        /// What is copied, and the names it gets in the folder.
        fn plan(&self, archives: &[VPath], way: UnpackWay) -> Vec<(VPath, String)> {
            let folder = self.folder();
            let asked = Unpack {
                archives: archives
                    .iter()
                    .map(|one| (one.clone(), folder.clone()))
                    .collect(),
                way,
                origin: 0,
            };
            let Planned::Copies(copies) = plan(&self.vfs, &asked, &CancelToken::new()) else {
                panic!("nothing is locked");
            };
            copies
                .into_iter()
                .map(|copy| {
                    assert_eq!(copy.target.parent().as_ref(), Some(&folder));
                    let name = copy.target.file_name().expect("a name");
                    (copy.source, name.to_string_lossy().into_owned())
                })
                .collect()
        }
    }

    /// `name` with the number `n`, as the system writes it: `a (2).txt`, and `a 2.txt` on macOS.
    fn numbered(name: &str, n: u32, is_dir: bool) -> String {
        let name = numbered_name(OsStr::new(name), n, is_dir, Os::CURRENT);
        name.into_string().expect("text")
    }

    fn named(copies: &[(VPath, String)]) -> Vec<&str> {
        copies.iter().map(|(_, name)| name.as_str()).collect()
    }

    #[test]
    fn one_top_item_unpacks_here_and_many_into_a_folder() {
        let bench = Bench::new();
        let one = bench.zip("one.zip", &["여름/a.jpg", "여름/b.jpg"]);
        let many = bench.zip("many.zip", &["a.jpg", "여름/b.jpg"]);
        let summer = one.join("여름").expect("a name");
        let copies = bench.plan(std::slice::from_ref(&one), UnpackWay::Auto);
        assert_eq!(copies, [(summer, "여름".to_owned())]);
        let copies = bench.plan(std::slice::from_ref(&many), UnpackWay::Auto);
        assert_eq!(copies, [(many.clone(), "many".to_owned())]);

        // The ways that say where take no notice of how many there are.
        let copies = bench.plan(std::slice::from_ref(&many), UnpackWay::Here);
        assert_eq!(named(&copies), ["a.jpg", "여름"]);
        let copies = bench.plan(std::slice::from_ref(&one), UnpackWay::Named);
        assert_eq!(copies, [(one, "one".to_owned())]);
    }

    #[test]
    fn the_folder_is_named_for_the_archive() {
        let bench = Bench::new();
        for (file, folder) in [
            ("a.tar.gz", "a"),
            ("b.part01.rar", "b"),
            ("c.7z.001", "c"),
            ("사진 2025.zip", "사진 2025"),
            // Windows has no folder whose name ends in a space or a dot.
            ("d .zip", "d"),
            ("e..zip", "e"),
            // Nothing is left of it.
            (".zip", ".zip"),
        ] {
            let name = folder_name(&VPath::archive(&bench.at(file)));
            assert_eq!(name.to_string_lossy(), folder, "{file}");
        }
    }

    #[test]
    fn a_taken_folder_name_gets_a_number() {
        let bench = Bench::new();
        let many = bench.zip("many.zip", &["a.jpg", "b.jpg"]);
        let one = bench.zip("one.zip", &["c.txt"]);
        let taken = |name: &str| std::fs::write(bench.dir.path().join("a").join(name), b"");
        taken("many").expect("written");
        taken("c.txt").expect("written");
        assert_eq!(
            named(&bench.plan(&[many.clone(), one.clone()], UnpackWay::Auto)),
            [numbered("many", 2, true), numbered("c.txt", 2, false)]
        );
        assert_eq!(
            named(&bench.plan(&[many], UnpackWay::Named)),
            [numbered("many", 2, true)]
        );
        // What comes out as it is keeps its name: the job asks.
        assert_eq!(named(&bench.plan(&[one], UnpackWay::Here)), ["c.txt"]);
    }

    #[test]
    fn many_archives_unpack_one_after_the_other() {
        let bench = Bench::new();
        let zip = bench.zip("a.zip", &["1.txt", "2.txt"]);
        // Its folder would have the same name, on a disk that takes capitals for small letters too.
        let other = bench.zip("A.cbz", &["1.txt", "2.txt"]);
        let single = bench.zip("b.zip", &["a/3.txt"]);
        let copies = bench.plan(
            &[zip.clone(), other.clone(), single.clone()],
            UnpackWay::Auto,
        );
        let sources: Vec<&VPath> = copies.iter().map(|(source, _)| source).collect();
        let folder = single.join("a").expect("a name");
        assert_eq!(sources, [&zip, &other, &folder]);
        let names = [
            "a".to_owned(),
            numbered("A", 2, true),
            numbered("a", 3, true),
        ];
        assert_eq!(named(&copies), names);
    }

    /// The job says what is wrong with it, among the others.
    #[test]
    fn what_cannot_be_read_goes_to_the_job() {
        let bench = Bench::new();
        let bad = bench.put("bad.zip", b"no archive");
        for way in [UnpackWay::Here, UnpackWay::Named, UnpackWay::Auto] {
            let copies = bench.plan(std::slice::from_ref(&bad), way);
            assert_eq!(copies, [(bad.clone(), "bad".to_owned())], "{way:?}");
        }
        // An empty one has nothing to copy when no folder is asked for.
        let empty = bench.zip("empty.zip", &[]);
        let copies = bench.plan(std::slice::from_ref(&empty), UnpackWay::Here);
        assert_eq!(copies, []);
    }
}
