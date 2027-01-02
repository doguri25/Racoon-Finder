//! The walk over a tree of folders: a real one, and one that answers as it is told to (folders
//! that cannot be read, files kept online).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use rf_core::{Attributes, Entry, EntryKind, Error, ErrorKind, Os, Result, Scheme, VPath};
use rf_search::{
    ContentPattern, Kinds, KnownPlaces, NamePattern, PatternSyntax, Places, Query, Scope,
    SizeRange, Step, TimeBy, TimeRange, Walked, item_path, look_again, walk,
};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, LocalProvider, Provider, ReadStream,
    RenameMode, WatchHandle, WatchSink, WriteMode, WriteStream,
};

fn write(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
    std::fs::write(path, bytes).expect("written");
}

/// `a.txt`, `사진/b.jpg`, `사진/여름/c.JPG`, `사진/여름/바다/d.jpg`, `node_modules/x/e.jpg`, and an
/// empty folder `빈 폴더`.
fn tree() -> (tempfile::TempDir, VPath) {
    let dir = tempfile::tempdir().expect("a temp dir");
    for path in [
        "a.txt",
        "사진/b.jpg",
        "사진/여름/c.JPG",
        "사진/여름/바다/d.jpg",
        "node_modules/x/e.jpg",
    ] {
        write(dir.path(), path, path.as_bytes());
    }
    std::fs::create_dir(dir.path().join("빈 폴더")).expect("made");
    let root = VPath::local(dir.path()).expect("a path");
    (dir, root)
}

fn pattern(text: &str, syntax: PatternSyntax) -> Option<NamePattern> {
    NamePattern::new(text, syntax, true, Os::CURRENT).expect("a pattern")
}

fn named(text: &str) -> Query {
    Query {
        name: pattern(text, PatternSyntax::Loose),
        ..Query::default()
    }
}

/// What a walk found, and what it did.
fn find(
    provider: &dyn Provider,
    root: &VPath,
    query: &Query,
    scope: &Scope,
) -> (Vec<Entry>, Walked) {
    let mut found = Vec::new();
    let walked = walk(
        provider,
        root,
        query,
        scope,
        1_000,
        &CancelToken::new(),
        &mut |step| {
            if let Step::Found(entries) = step {
                assert_ne!(entries, [], "a step without rows");
                found.extend(entries);
            }
        },
    )
    .expect("walked");
    (found, walked)
}

/// The names found, with `/` between their folders.
fn names(found: &[Entry]) -> BTreeSet<String> {
    let names: BTreeSet<String> = found
        .iter()
        .map(|entry| {
            entry
                .name
                .to_str()
                .expect("text")
                .replace(std::path::MAIN_SEPARATOR, "/")
        })
        .collect();
    assert_eq!(names.len(), found.len(), "each item once");
    names
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(ToString::to_string).collect()
}

#[test]
fn every_item_below_is_found_under_its_path_from_the_root() {
    let (_dir, root) = tree();
    let (found, walked) = find(
        &LocalProvider::new(),
        &root,
        &Query::default(),
        &Scope::default(),
    );
    assert_eq!(
        names(&found),
        set(&[
            "a.txt",
            "node_modules",
            "node_modules/x",
            "node_modules/x/e.jpg",
            "빈 폴더",
            "사진",
            "사진/b.jpg",
            "사진/여름",
            "사진/여름/c.JPG",
            "사진/여름/바다",
            "사진/여름/바다/d.jpg",
        ])
    );
    assert_eq!(
        walked,
        Walked {
            folders: 7,
            ..Walked::default()
        }
    );
    for entry in &found {
        // Each shows its own name, and its name leads to it.
        let path = item_path(&root, &entry.name).expect("a path below");
        assert_eq!(path.file_name(), Some(entry.shown_name()));
        assert_eq!(
            path.as_local().expect("local").is_dir(),
            entry.kind == EntryKind::Dir
        );
        if entry.kind == EntryKind::File {
            assert!(entry.size > 0 && entry.modified.is_some());
        }
    }
    let top = found.iter().find(|entry| entry.name == "a.txt");
    assert_eq!(top.expect("found").label, None);
}

#[test]
fn a_name_that_does_not_lead_down_is_no_item() {
    let root = VPath::local(std::env::temp_dir()).expect("a path");
    for name in ["", "..", "../a", "a/../b", "/etc", "a/../../b"] {
        assert_eq!(item_path(&root, OsStr::new(name)), None, "{name}");
    }
    let deep = item_path(&root, OsStr::new("a/b c/d")).expect("a path");
    assert_eq!(deep.file_name(), Some(OsStr::new("d")));
    assert_eq!(
        deep.parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent()),
        Some(root)
    );
}

#[test]
fn conditions_and_the_scope_leave_items_out() {
    let (_dir, root) = tree();
    let local = LocalProvider::new();
    let found = |query: &Query, scope: &Scope| names(&find(&local, &root, query, scope).0);
    let everywhere = Scope::default();
    assert_eq!(
        found(&named("*.jpg"), &everywhere),
        set(&[
            "node_modules/x/e.jpg",
            "사진/b.jpg",
            "사진/여름/c.JPG",
            "사진/여름/바다/d.jpg"
        ])
    );
    // A folder is an item too, and is entered whether it matches or not.
    assert_eq!(found(&named("바다"), &everywhere), set(&["사진/여름/바다"]));
    let folders = Query {
        kinds: Kinds::Folders,
        ..named("*사*;*름*")
    };
    assert_eq!(found(&folders, &everywhere), set(&["사진", "사진/여름"]));
    // The depth: 0 is the folder alone.
    let depth = |depth| Scope {
        depth: Some(depth),
        ..Scope::default()
    };
    assert_eq!(found(&named("*.jpg"), &depth(0)), set(&[]));
    assert_eq!(found(&named("*.jpg"), &depth(1)), set(&["사진/b.jpg"]));
    assert_eq!(
        found(&named("*.jpg"), &depth(2)),
        set(&["node_modules/x/e.jpg", "사진/b.jpg", "사진/여름/c.JPG"])
    );
    // A folder left out is left out itself, and all of it.
    let without = Scope {
        excluded: pattern("NODE_modules;바다", PatternSyntax::Wildcard),
        ..Scope::default()
    };
    assert_eq!(
        found(&Query::default(), &without),
        set(&[
            "a.txt",
            "빈 폴더",
            "사진",
            "사진/b.jpg",
            "사진/여름",
            "사진/여름/c.JPG"
        ])
    );
}

#[cfg(unix)]
#[test]
fn hidden_folders_are_entered_only_when_hidden_items_show() {
    let dir = tempfile::tempdir().expect("a temp dir");
    write(dir.path(), ".git/config", b"x");
    write(dir.path(), "src/.env", b"x");
    write(dir.path(), "src/main.rs", b"x");
    let root = VPath::local(dir.path()).expect("a path");
    let local = LocalProvider::new();
    let hidden = find(&local, &root, &Query::default(), &Scope::default()).0;
    assert_eq!(names(&hidden), set(&["src", "src/main.rs"]));
    let all = Scope {
        visibility: rf_vfs::VisibilityFilter {
            show_hidden: true,
            show_system: false,
        },
        ..Scope::default()
    };
    let shown = find(&local, &root, &Query::default(), &all).0;
    assert_eq!(
        names(&shown),
        set(&[".git", ".git/config", "src", "src/.env", "src/main.rs"])
    );
}

#[cfg(unix)]
#[test]
fn a_link_is_an_item_and_no_way_in() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let outside = tempfile::tempdir().expect("a temp dir");
    write(outside.path(), "secret.txt", b"x");
    write(dir.path(), "sub/a.txt", b"x");
    let link = |to: &Path, at: &str| {
        std::os::unix::fs::symlink(to, dir.path().join(at)).expect("linked");
    };
    link(dir.path(), "sub/loop");
    link(outside.path(), "out");
    link(Path::new("nowhere"), "dead.txt");
    let root = VPath::local(dir.path()).expect("a path");
    let (found, walked) = find(
        &LocalProvider::new(),
        &root,
        &Query::default(),
        &Scope::default(),
    );
    assert_eq!(
        names(&found),
        set(&["dead.txt", "out", "sub", "sub/a.txt", "sub/loop"])
    );
    assert_eq!((walked.folders, walked.unread_folders), (2, 0));
}

#[test]
fn content_is_looked_for_in_files_alone() {
    let dir = tempfile::tempdir().expect("a temp dir");
    write(dir.path(), "a.txt", "첫 줄\n설계안을 봅니다\n".as_bytes());
    write(dir.path(), "sub/b.md", "설계안".as_bytes());
    write(dir.path(), "sub/c.md", b"nothing");
    write(dir.path(), "sub/d.bin", b"\x00\x01\x02");
    std::fs::create_dir(dir.path().join("설계안")).expect("made");
    let root = VPath::local(dir.path()).expect("a path");
    let query = Query {
        content: ContentPattern::new("설계안", false, true).expect("a pattern"),
        ..Query::default()
    };
    let local = LocalProvider::new();
    let (found, walked) = find(&local, &root, &query, &Scope::default());
    assert_eq!(names(&found), set(&["a.txt", "sub/b.md"]));
    assert_eq!(walked.unread_files, 0);
    // Another condition is looked at first.
    let both = Query {
        name: pattern("*.md", PatternSyntax::Loose),
        ..query
    };
    let (found, _) = find(&local, &root, &both, &Scope::default());
    assert_eq!(names(&found), set(&["sub/b.md"]));
}

#[test]
fn a_root_that_is_not_there_is_an_error() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let gone = VPath::local(dir.path().join("gone")).expect("a path");
    let error = walk(
        &LocalProvider::new(),
        &gone,
        &Query::default(),
        &Scope::default(),
        10,
        &CancelToken::new(),
        &mut |_| {},
    )
    .expect_err("no folder");
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

/// A tree in memory: the items of each folder (by its path from `root`, `/` between), the
/// folders that cannot be read, and the files opened so far.
#[derive(Debug, Default)]
struct Fake {
    folders: HashMap<String, Vec<Entry>>,
    broken: HashSet<String>,
    opened: std::sync::Mutex<Vec<String>>,
    /// The folders listed so far, and the items looked at one by one.
    listed: std::sync::Mutex<Vec<String>>,
    looked: std::sync::Mutex<Vec<String>>,
    /// Cancelled once this folder is listed.
    stop_at: Option<(String, CancelToken)>,
    /// The look at this item takes at least so long.
    slow: Option<(&'static str, Duration)>,
}

impl Fake {
    fn key(path: &VPath) -> String {
        path.segments().expect("not local").join("/")
    }
}

fn no<T>(path: &VPath) -> Result<T> {
    Err(Error::Unsupported(path.to_string()))
}

impl Provider for Fake {
    fn scheme(&self) -> Scheme {
        Scheme::Remote
    }
    fn capabilities(&self, _: &VPath) -> Capabilities {
        Capabilities::empty()
    }
    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        let key = Fake::key(dir);
        self.listed.lock().expect("no panic").push(key.clone());
        if let Some((at, token)) = &self.stop_at
            && *at == key
        {
            token.cancel();
        }
        for batch in self
            .folders
            .get(&key)
            .into_iter()
            .flat_map(|all| all.chunks(100))
        {
            cancel.check()?;
            sink(batch.to_vec());
        }
        if self.broken.contains(&key) {
            return no(dir);
        }
        Ok(())
    }
    fn stat(&self, path: &VPath) -> Result<Entry> {
        self.looked.lock().expect("no panic").push(Fake::key(path));
        if let Some((at, long)) = self.slow
            && at == Fake::key(path)
        {
            std::thread::sleep(long);
        }
        if *path == far_root() {
            return Ok(dir("root"));
        }
        if self.broken.contains(&Fake::key(path)) {
            return no(path);
        }
        let siblings = path
            .parent()
            .and_then(|dir| self.folders.get(&Fake::key(&dir)));
        let mut found = siblings.into_iter().flatten();
        let entry = found.find(|entry| path.file_name() == Some(&entry.name));
        let gone = || {
            let gone = std::io::Error::from(std::io::ErrorKind::NotFound);
            Err(Error::io("stat", path.clone(), gone))
        };
        entry.map_or_else(gone, |entry| Ok(entry.clone()))
    }
    fn create_dir(&self, path: &VPath) -> Result<()> {
        no(path)
    }
    fn create_file(&self, path: &VPath) -> Result<()> {
        no(path)
    }
    fn rename(&self, from: &VPath, _: &VPath, _: RenameMode) -> Result<()> {
        no(from)
    }
    fn delete(&self, path: &VPath, _: DeleteMode) -> Result<Deleted> {
        no(path)
    }
    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
        let key = Fake::key(path);
        self.opened.lock().expect("no panic").push(key.clone());
        if key.contains("locked") {
            return no(path);
        }
        Ok(Box::new(Cursor::new(b"needle".to_vec())))
    }
    fn open_write(&self, path: &VPath, _: WriteMode) -> Result<Box<dyn WriteStream>> {
        no(path)
    }
    fn space(&self, _: &VPath) -> Result<Option<DiskSpace>> {
        Ok(None)
    }
    fn watch(&self, dir: &VPath, _: WatchSink) -> Result<WatchHandle> {
        no(dir)
    }
}

fn far_root() -> VPath {
    VPath::new(Scheme::Remote, "host", &["root"]).expect("a path")
}

fn dir(name: &str) -> Entry {
    Entry::new(name, EntryKind::Dir)
}

fn file(name: &str) -> Entry {
    Entry::new(name, EntryKind::File)
}

#[test]
fn a_folder_that_cannot_be_read_is_counted_and_passed_by() {
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("bad"), dir("good")]),
            ("root/bad".to_owned(), vec![file("seen")]),
            ("root/good".to_owned(), vec![file("a")]),
        ]),
        broken: HashSet::from(["root/bad".to_owned()]),
        ..Fake::default()
    };
    let (found, walked) = find(&fake, &far_root(), &Query::default(), &Scope::default());
    // What it gave before it failed is found.
    assert_eq!(names(&found), set(&["bad", "bad/seen", "good", "good/a"]));
    assert_eq!((walked.folders, walked.unread_folders), (3, 1));
}

#[test]
fn a_file_kept_online_is_counted_and_not_opened() {
    let mut online = file("online");
    online.attributes = Attributes::OFFLINE;
    let fake = Fake {
        folders: HashMap::from([(
            "root".to_owned(),
            vec![online, file("locked"), file("here")],
        )]),
        ..Fake::default()
    };
    let query = Query {
        content: ContentPattern::new("needle", false, true).expect("a pattern"),
        ..Query::default()
    };
    let (found, walked) = find(&fake, &far_root(), &query, &Scope::default());
    assert_eq!(names(&found), set(&["here"]));
    assert_eq!(walked.unread_files, 2);
    let opened = fake.opened.lock().expect("no panic").clone();
    assert_eq!(opened, ["root/locked", "root/here"]);
    // Without a content to look for it is an item like any other.
    let (found, walked) = find(&fake, &far_root(), &named("online"), &Scope::default());
    assert_eq!((found.len(), walked.unread_files), (1, 0));
}

#[test]
fn a_walk_stops_at_its_limit_and_says_so() {
    let many: Vec<Entry> = (0..250).map(|i| file(&i.to_string())).collect();
    let fake = Fake {
        folders: HashMap::from([("root".to_owned(), many)]),
        ..Fake::default()
    };
    let mut query = Query::default();
    for content in [
        None,
        ContentPattern::new("needle", false, true).expect("fine"),
    ] {
        query.content = content;
        let run = |limit| {
            let mut found = 0;
            let walked = walk(
                &fake,
                &far_root(),
                &query,
                &Scope::default(),
                limit,
                &CancelToken::new(),
                &mut |step| {
                    if let Step::Found(entries) = step {
                        found += entries.len();
                    }
                },
            )
            .expect("walked");
            (found, walked.limited)
        };
        assert_eq!(run(120), (120, true));
        assert_eq!(run(250), (250, false));
    }
}

#[test]
fn a_walk_that_is_stopped_ends_at_once() {
    let cancel = CancelToken::new();
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("a"), dir("b")]),
            ("root/a".to_owned(), vec![dir("deep")]),
            ("root/b".to_owned(), vec![file("x")]),
        ]),
        stop_at: Some(("root/a".to_owned(), cancel.clone())),
        ..Fake::default()
    };
    let result = walk(
        &fake,
        &far_root(),
        &Query::default(),
        &Scope::default(),
        10,
        &cancel,
        &mut |_| {},
    );
    assert!(matches!(result, Err(Error::Cancelled)));
}

/// What a walk of `root` finds now at its item `name` (with `/` between the folders).
fn again(root: &VPath, name: &str, keep: bool, query: &Query, scope: &Scope) -> BTreeSet<String> {
    let name: PathBuf = name.split('/').collect();
    let found = look_again(
        &LocalProvider::new(),
        root,
        name.as_os_str(),
        keep,
        query,
        scope,
        1_000,
        &CancelToken::new(),
    )
    .expect("looked at");
    assert_eq!(found.unread, [] as [PathBuf; 0]);
    names(&found.found)
}

/// What cannot be read below the item is named: whoever has a list of what was there cannot tell
/// from the look that it is gone.
#[test]
fn a_look_again_names_what_it_could_not_read() {
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("top")]),
            (
                "root/top".to_owned(),
                vec![dir("bad"), dir("good"), file("locked")],
            ),
            ("root/top/good".to_owned(), vec![file("a")]),
        ]),
        broken: HashSet::from(["root/top/bad".to_owned()]),
        ..Fake::default()
    };
    let look = |query: &Query| {
        look_again(
            &fake,
            &far_root(),
            "top".as_ref(),
            false,
            query,
            &Scope::default(),
            1_000,
            &CancelToken::new(),
        )
        .expect("looked at")
    };
    let below = |name: &str| Path::new("top").join(name);
    let all = look(&Query::default());
    assert_eq!(
        names(&all.found),
        set(&["top", "top/bad", "top/good", "top/good/a", "top/locked"])
    );
    assert_eq!(all.unread, [below("bad")]);
    let holding = look(&Query {
        content: ContentPattern::new("needle", false, true).expect("a pattern"),
        ..Query::default()
    });
    assert_eq!(names(&holding.found), set(&["top/good/a"]));
    assert_eq!(holding.unread, [below("locked"), below("bad")]);
}

#[test]
fn an_item_is_looked_at_again_as_the_walk_would_find_it() {
    let (dir, root) = tree();
    let all = Query::default();
    let deep = Scope::default();
    assert_eq!(
        again(&root, "사진/b.jpg", false, &all, &deep),
        set(&["사진/b.jpg"])
    );
    assert_eq!(again(&root, "a.txt", false, &all, &deep), set(&["a.txt"]));
    // A folder with everything below it, and only what is looked for.
    assert_eq!(
        again(&root, "사진/여름", false, &all, &deep),
        set(&[
            "사진/여름",
            "사진/여름/c.JPG",
            "사진/여름/바다",
            "사진/여름/바다/d.jpg"
        ])
    );
    assert_eq!(
        again(&root, "사진", false, &named("*.jpg"), &deep),
        set(&["사진/b.jpg", "사진/여름/c.JPG", "사진/여름/바다/d.jpg"])
    );
    // One that is gone, and one below a file.
    assert_eq!(again(&root, "사진/없음", true, &all, &deep), set(&[]));
    assert_eq!(again(&root, "a.txt/b", true, &all, &deep), set(&[]));
    // It keeps an item that does not meet the query when it is told to, but looks no further.
    assert_eq!(
        again(&root, "a.txt", false, &named("*.jpg"), &deep),
        set(&[])
    );
    assert_eq!(
        again(&root, "a.txt", true, &named("*.jpg"), &deep),
        set(&["a.txt"])
    );
    // The text in a file is looked for again.
    let holding = |text: &str| Query {
        content: ContentPattern::new(text, false, false).expect("a pattern"),
        ..Query::default()
    };
    write(dir.path(), "a.txt", b"apple");
    assert_eq!(
        again(&root, "a.txt", false, &holding("apple"), &deep),
        set(&["a.txt"])
    );
    assert_eq!(
        again(&root, "a.txt", false, &holding("pear"), &deep),
        set(&[])
    );
}

#[test]
fn an_item_the_walk_does_not_come_to_is_not_found_again() {
    let (dir, root) = tree();
    write(dir.path(), ".숨김/f.txt", b"f");
    let all = Query::default();
    let shallow = Scope {
        depth: Some(1),
        ..Scope::default()
    };
    assert_eq!(
        again(&root, "사진", false, &all, &shallow),
        set(&["사진", "사진/b.jpg", "사진/여름"])
    );
    assert_eq!(
        again(&root, "사진/여름/c.JPG", true, &all, &shallow),
        set(&[])
    );
    let without = Scope {
        excluded: pattern("node_modules", PatternSyntax::Wildcard),
        ..Scope::default()
    };
    assert_eq!(
        again(&root, "node_modules/x/e.jpg", true, &all, &without),
        set(&[])
    );
    assert_eq!(again(&root, "node_modules", true, &all, &without), set(&[]));
    // On Windows a name with a dot in front is not hidden.
    if cfg!(unix) {
        assert_eq!(
            again(&root, ".숨김/f.txt", true, &all, &Scope::default()),
            set(&[])
        );
    }
}

/// Places that are known: those at `ways` below `root`, with `/` between their folders. Those of `others`
/// are on a disk that is not there.
#[derive(Debug)]
struct Known {
    root: VPath,
    ways: Vec<&'static str>,
    others: Vec<&'static str>,
}

fn way(name: &str) -> PathBuf {
    name.split('/').collect()
}

impl Places for Known {
    fn has(&self, path: &VPath) -> bool {
        let mut ways = self.ways.iter().filter(|way| !self.others.contains(way));
        ways.any(|name| item_path(&self.root, way(name).as_os_str()).as_ref() == Some(path))
    }

    fn below(&self, root: &VPath) -> Vec<OsString> {
        let deep = |path: &VPath| std::iter::successors(path.parent(), VPath::parent).count();
        let ways = self.ways.iter().map(|name| way(name));
        ways.filter(|way| {
            item_path(&self.root, way.as_os_str())
                .is_some_and(|path| path != *root && path.starts_with(root))
        })
        .map(|way| {
            let from = deep(root) - deep(&self.root);
            way.components().skip(from).collect::<PathBuf>().into()
        })
        .collect()
    }
}

/// `query`, for what is known at `ways` below `root` alone.
fn at_places(root: &VPath, ways: &[&'static str], query: Query) -> Query {
    Query {
        places: Some(KnownPlaces(Arc::new(Known {
            root: root.clone(),
            ways: ways.to_vec(),
            others: Vec::new(),
        }))),
        ..query
    }
}

/// The names in `list`, each with how often it is there.
fn times(list: &std::sync::Mutex<Vec<String>>) -> std::collections::BTreeMap<String, usize> {
    let mut times = std::collections::BTreeMap::new();
    for name in list.lock().expect("no panic").iter() {
        *times.entry(name.clone()).or_default() += 1;
    }
    times
}

#[test]
fn known_places_are_looked_at_and_no_folder_is_walked() {
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("a"), dir("b"), file("top")]),
            (
                "root/a".to_owned(),
                vec![file("1"), file("2"), file("3"), dir("full")],
            ),
            ("root/a/full".to_owned(), vec![file("4")]),
            ("root/b".to_owned(), vec![file("5")]),
        ]),
        ..Fake::default()
    };
    // A folder is found itself, not what is in it. One of them is named twice, one is gone, and so is
    // the folder of another.
    let ways = ["top", "a/1", "a/2", "a/full", "a/1", "b/gone", "no/6"];
    let query = at_places(&far_root(), &ways, Query::default());
    let (found, walked) = find(&fake, &far_root(), &query, &Scope::default());
    assert_eq!(names(&found), set(&["top", "a/1", "a/2", "a/full"]));
    assert_eq!(times(&fake.listed).len(), 0, "no folder was listed");
    let looked = times(&fake.looked);
    assert!(looked.values().all(|times| *times == 1), "{looked:?}");
    assert!(!looked.contains_key("root/a/3") && !looked.contains_key("root/no/6"));
    // The root, `a`, `b` and `no`.
    assert_eq!(walked.folders, 4);
    assert_eq!((walked.unread_folders, walked.limited), (0, false));
    // The root itself has to be there.
    let dir = tempfile::tempdir().expect("a temp dir");
    let gone = VPath::local(dir.path().join("gone")).expect("a path");
    let error = walk(
        &LocalProvider::new(),
        &gone,
        &at_places(&gone, &["a"], Query::default()),
        &Scope::default(),
        10,
        &CancelToken::new(),
        &mut |_| {},
    )
    .expect_err("no folder");
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

/// Another disk may have the place of the one that an item was on: it is not looked at there.
#[test]
fn a_place_that_is_none_by_now_is_not_looked_at() {
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("a"), dir("b")]),
            ("root/a".to_owned(), vec![file("1"), file("2")]),
            ("root/b".to_owned(), vec![file("3")]),
        ]),
        ..Fake::default()
    };
    let root = far_root();
    let query = Query {
        places: Some(KnownPlaces(Arc::new(Known {
            root: root.clone(),
            ways: vec!["a/1", "a/2", "b/3"],
            others: vec!["a/2", "b/3"],
        }))),
        ..Query::default()
    };
    let (found, walked) = find(&fake, &root, &query, &Scope::default());
    assert_eq!(names(&found), set(&["a/1"]));
    assert!(!times(&fake.looked).contains_key("root/a/2"));
    assert_eq!((walked.unread_folders, walked.unread_files), (0, 0));
    let again = |name: &str| {
        let (keep, cancel) = (true, CancelToken::new());
        let scope = Scope::default();
        let name = OsStr::new(name);
        look_again(&fake, &root, name, keep, &query, &scope, 10, &cancel).expect("looked at")
    };
    assert_eq!(names(&again("a").found), set(&["a/1"]));
    assert_eq!(names(&again("b/3").found), set(&[]));
}

#[test]
fn a_search_for_no_known_place_finds_nothing() {
    let (_dir, root) = tree();
    let query = at_places(&root, &[], Query::default());
    let (found, _) = find(&LocalProvider::new(), &root, &query, &Scope::default());
    assert_eq!(found, []);
    // It is another search than one for everything, and the same as itself alone.
    assert_ne!(query, Query::default());
    assert_eq!(query, query.clone());
    assert_ne!(query, at_places(&root, &[], Query::default()));
}

#[test]
fn the_other_conditions_hold_too() {
    let dir = tempfile::tempdir().expect("a temp dir");
    write(dir.path(), "sub/small.txt", b"needle");
    write(dir.path(), "sub/large.txt", &[b'x'; 2_000]);
    write(dir.path(), "sub/needle.md", b"needle");
    write(dir.path(), "sub/unknown.txt", b"needle");
    let root = VPath::local(dir.path()).expect("a path");
    let ways = ["sub", "sub/small.txt", "sub/large.txt", "sub/needle.md"];
    let found = |query: Query| {
        let query = at_places(&root, &ways, query);
        names(&find(&LocalProvider::new(), &root, &query, &Scope::default()).0)
    };
    assert_eq!(found(Query::default()), set(&ways));
    assert_eq!(
        found(named("*.txt")),
        set(&["sub/small.txt", "sub/large.txt"])
    );
    let of_kind = |kinds| Query {
        kinds,
        ..Query::default()
    };
    assert_eq!(found(of_kind(Kinds::Folders)), set(&["sub"]));
    assert_eq!(
        found(of_kind(Kinds::Extensions(&["md"]))),
        set(&["sub/needle.md"])
    );
    let size = SizeRange {
        min: Some(1_000),
        max: None,
    };
    let large = Query {
        size,
        ..Query::default()
    };
    assert_eq!(found(large), set(&["sub/large.txt"]));
    let before = |seconds| Query {
        time: TimeRange {
            by: TimeBy::Modified,
            from: None,
            until: Some(UNIX_EPOCH + Duration::from_secs(seconds)),
        },
        ..Query::default()
    };
    assert_eq!(found(before(1)), set(&[]));
    assert_eq!(found(before(u64::from(u32::MAX))), set(&ways));
    let holding = Query {
        content: ContentPattern::new("needle", false, true).expect("a pattern"),
        ..named("*.txt")
    };
    assert_eq!(found(holding), set(&["sub/small.txt"]));
}

#[test]
fn known_files_that_cannot_be_read_are_counted() {
    let mut online = file("online");
    online.attributes = Attributes::OFFLINE;
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("a")]),
            (
                "root/a".to_owned(),
                vec![online, file("locked"), file("here"), file("unknown")],
            ),
        ]),
        ..Fake::default()
    };
    let query = Query {
        content: ContentPattern::new("needle", false, true).expect("a pattern"),
        ..Query::default()
    };
    let ways = ["a/online", "a/locked", "a/here"];
    let query = at_places(&far_root(), &ways, query);
    let (found, walked) = find(&fake, &far_root(), &query, &Scope::default());
    assert_eq!(names(&found), set(&["a/here"]));
    assert_eq!((walked.unread_files, walked.unread_folders), (2, 0));
    let opened: Vec<String> = times(&fake.opened).into_keys().collect();
    assert_eq!(opened, ["root/a/here", "root/a/locked"]);
}

/// A place that cannot be looked at may be there: its folder is counted as one that could not be read,
/// once.
#[test]
fn places_that_cannot_be_looked_at_are_counted_by_their_folders() {
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("bad"), dir("shut"), file("a")]),
            ("root/bad".to_owned(), vec![file("1"), file("2")]),
            ("root/shut".to_owned(), vec![file("3")]),
        ]),
        broken: HashSet::from([
            "root/bad/1".to_owned(),
            "root/bad/2".to_owned(),
            "root/shut".to_owned(),
        ]),
        ..Fake::default()
    };
    let ways = ["bad/1", "bad/2", "shut/3", "shut/4", "a"];
    let query = at_places(&far_root(), &ways, Query::default());
    let (found, walked) = find(&fake, &far_root(), &query, &Scope::default());
    assert_eq!(names(&found), set(&["a"]));
    assert_eq!((walked.unread_files, walked.unread_folders), (0, 2));
}

#[test]
fn the_depth_and_the_excluded_folders_hold() {
    let (_dir, root) = tree();
    let ways = [
        "a.txt",
        "사진",
        "사진/b.jpg",
        "사진/여름/c.JPG",
        "사진/여름/바다/d.jpg",
        "node_modules",
        "node_modules/x/e.jpg",
    ];
    let query = at_places(&root, &ways, Query::default());
    let found = |scope: &Scope| names(&find(&LocalProvider::new(), &root, &query, scope).0);
    assert_eq!(found(&Scope::default()), set(&ways));
    let depth = |depth| Scope {
        depth: Some(depth),
        ..Scope::default()
    };
    assert_eq!(found(&depth(0)), set(&["a.txt", "사진", "node_modules"]));
    assert_eq!(
        found(&depth(1)),
        set(&["a.txt", "사진", "node_modules", "사진/b.jpg"])
    );
    let without = Scope {
        excluded: pattern("NODE_modules;바다", PatternSyntax::Wildcard),
        ..Scope::default()
    };
    assert_eq!(
        found(&without),
        set(&["a.txt", "사진", "사진/b.jpg", "사진/여름/c.JPG"])
    );
}

#[test]
fn a_hidden_folder_on_the_way_hides_it() {
    let mut hidden = dir("hidden");
    hidden.attributes = Attributes::HIDDEN;
    let mut secret = file("secret");
    secret.attributes = Attributes::HIDDEN;
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![hidden, dir("a")]),
            ("root/hidden".to_owned(), vec![dir("sub")]),
            ("root/hidden/sub".to_owned(), vec![file("1")]),
            ("root/a".to_owned(), vec![secret, file("2")]),
        ]),
        ..Fake::default()
    };
    let ways = ["hidden/sub/1", "a/secret", "a/2"];
    let query = at_places(&far_root(), &ways, Query::default());
    let (found, _) = find(&fake, &far_root(), &query, &Scope::default());
    assert_eq!(names(&found), set(&["a/2"]));
    assert!(!times(&fake.looked).contains_key("root/hidden/sub"));
    let all = Scope {
        visibility: rf_vfs::VisibilityFilter {
            show_hidden: true,
            show_system: false,
        },
        ..Scope::default()
    };
    let (found, _) = find(&fake, &far_root(), &query, &all);
    assert_eq!(names(&found), set(&ways));
}

/// A walk does not go through a link, so that what is known behind one is not found there.
#[cfg(unix)]
#[test]
fn a_known_place_behind_a_link_is_not_found() {
    let dir = tempfile::tempdir().expect("a temp dir");
    write(dir.path(), "real/a.txt", b"x");
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).expect("linked");
    let root = VPath::local(dir.path()).expect("a path");
    let query = at_places(
        &root,
        &["real/a.txt", "link", "link/a.txt"],
        Query::default(),
    );
    let (found, _) = find(&LocalProvider::new(), &root, &query, &Scope::default());
    assert_eq!(names(&found), set(&["link", "real/a.txt"]));
}

#[test]
fn a_look_at_known_places_stops_at_its_limit_and_when_it_is_told() {
    let many = ["1", "2", "3", "4"];
    let fake = Fake {
        folders: HashMap::from([(
            "root".to_owned(),
            many.iter().map(|name| file(name)).collect(),
        )]),
        ..Fake::default()
    };
    let run = |limit, cancel: &CancelToken| {
        let mut found = 0;
        walk(
            &fake,
            &far_root(),
            &at_places(&far_root(), &many, Query::default()),
            &Scope::default(),
            limit,
            cancel,
            &mut |step| {
                if let Step::Found(entries) = step {
                    found += entries.len();
                }
            },
        )
        .map(|walked| (found, walked.limited))
    };
    assert_eq!(run(3, &CancelToken::new()).expect("walked"), (3, true));
    assert_eq!(run(4, &CancelToken::new()).expect("walked"), (4, false));
    let stopped = CancelToken::new();
    stopped.cancel();
    assert!(matches!(run(4, &stopped), Err(Error::Cancelled)));
}

/// Each folder that is gone costs a question to the disk, which may be a slow one: what was found before
/// does not wait for the last of them.
#[test]
fn what_was_found_shows_while_folders_are_asked_for_that_are_gone() {
    let fake = Fake {
        folders: HashMap::from([
            ("root".to_owned(), vec![dir("a")]),
            ("root/a".to_owned(), vec![file("1")]),
        ]),
        // Longer than anything waits to be told.
        slow: Some(("root/b", Duration::from_millis(250))),
        ..Fake::default()
    };
    let mut before = Vec::new();
    walk(
        &fake,
        &far_root(),
        &at_places(&far_root(), &["a/1", "b/2", "c/3"], Query::default()),
        &Scope::default(),
        10,
        &CancelToken::new(),
        &mut |step| {
            if !times(&fake.looked).contains_key("root/c") {
                before.push(step);
            }
        },
    )
    .expect("walked");
    assert!(times(&fake.looked).contains_key("root/c"));
    let found = before.iter().filter_map(|step| match step {
        Step::Found(entries) => Some(names(entries)),
        Step::Progress { .. } => None,
    });
    assert_eq!(found.collect::<Vec<_>>(), [set(&["a/1"])]);
    // The root, `a` and `b`.
    assert_eq!(before.last(), Some(&Step::Progress { folders: 3 }));
}

#[test]
fn a_known_place_is_looked_at_again_as_long_as_it_is_known() {
    let (_dir, root) = tree();
    let ways = ["사진/b.jpg", "사진/여름", "사진/여름/c.JPG"];
    let query = at_places(&root, &ways, Query::default());
    let deep = Scope::default();
    for keep in [false, true] {
        assert_eq!(
            again(&root, "사진/b.jpg", keep, &query, &deep),
            set(&["사진/b.jpg"])
        );
        // It is there, but is none of those that are known: also a row that was kept goes then.
        assert_eq!(again(&root, "a.txt", keep, &query, &deep), set(&[]));
        // Of a folder those below it that are known, and itself when it is one.
        assert_eq!(again(&root, "사진", keep, &query, &deep), set(&ways));
        assert_eq!(
            again(&root, "사진/여름", keep, &query, &deep),
            set(&["사진/여름", "사진/여름/c.JPG"])
        );
    }
    // A known one that has another name now than the one that is looked for stays when it is to be kept.
    let named = at_places(&root, &ways, named("*.png"));
    assert_eq!(again(&root, "사진/b.jpg", false, &named, &deep), set(&[]));
    assert_eq!(
        again(&root, "사진/b.jpg", true, &named, &deep),
        set(&["사진/b.jpg"])
    );
    let shallow = Scope {
        depth: Some(1),
        ..Scope::default()
    };
    assert_eq!(
        again(&root, "사진", false, &query, &shallow),
        set(&["사진/b.jpg", "사진/여름"])
    );
}
