//! The walk over a tree of folders: a real one, and one that answers as it is told to (folders
//! that cannot be read, files kept online).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::io::Cursor;
use std::path::Path;

use rf_core::{Attributes, Entry, EntryKind, Error, ErrorKind, Os, Result, Scheme, VPath};
use rf_search::{
    ContentPattern, Kinds, NamePattern, PatternSyntax, Query, Scope, Step, Walked, item_path,
    look_again, walk,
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
    /// Cancelled once this folder is listed.
    stop_at: Option<(String, CancelToken)>,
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
        let siblings = path
            .parent()
            .and_then(|dir| self.folders.get(&Fake::key(&dir)));
        let mut found = siblings.into_iter().flatten();
        let entry = found.find(|entry| path.file_name() == Some(&entry.name));
        entry.map_or_else(|| no(path), |entry| Ok(entry.clone()))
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
    let name: std::path::PathBuf = name.split('/').collect();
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
    assert_eq!(found.unread, [] as [std::path::PathBuf; 0]);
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
