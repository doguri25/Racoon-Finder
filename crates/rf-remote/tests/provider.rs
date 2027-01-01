//! The provider on servers that are none: what it makes of their lists, their errors and their silence. No
//! network, and no time but what a test lets pass.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use rf_core::{Entry, EntryKind, Error, ErrorKind, Result, Scheme, Secret, VPath};
use rf_remote::profile::{Login, Names, Print, Profile, ProfileId, Service};
use rf_remote::provider::{Link, Question, RemoteProvider, left_aside};
use rf_remote::testkit::{
    Away, FalseServer, FalseServers, Habit, ITS_WORDS, PASSWORD, Shelf, profile_of,
};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, MetadataPatch, Password, Provider, RenameMode, Shortcut,
    WriteMode, working,
};

const SECOND: Duration = Duration::from_secs(1);

/// A provider with one server, `nas`.
struct Desk {
    servers: FalseServers,
    nas: FalseServer,
    shelf: Arc<Shelf>,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

impl Desk {
    fn new() -> Desk {
        let servers = FalseServers::default();
        let (shelf, id) = Shelf::with("nas");
        Desk {
            nas: servers.server("nas"),
            provider: servers.provider(Arc::clone(&shelf) as _),
            servers,
            shelf,
            id,
        }
    }

    /// One whose server takes so many connections.
    fn with_connections(most: usize) -> Desk {
        let desk = Desk::new();
        desk.nas.set_most_connections(most);
        desk
    }

    fn at(&self, path: &str) -> VPath {
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        VPath::new(Scheme::Remote, self.id.as_str(), &names).unwrap()
    }

    fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        let mut all = Vec::new();
        self.provider
            .list(&self.at(dir), &CancelToken::new(), &mut |batch| {
                all.extend(batch);
            })?;
        Ok(all)
    }

    fn names(&self, dir: &str) -> Vec<String> {
        let entries = self.list(dir).unwrap();
        let names = entries.iter().map(|entry| entry.name.to_str().unwrap());
        let sorted: BTreeSet<String> = names.map(str::to_owned).collect();
        sorted.into_iter().collect()
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        let path = self.at(path);
        let mut content = Vec::new();
        let mut reader = self.provider.open_read(&path)?;
        let read = reader.read_to_end(&mut content);
        read.map_err(|error| Error::io("read", path, error))?;
        Ok(content)
    }

    fn put(&self, path: &str, content: &[u8]) -> Result<()> {
        let path = self.at(path);
        let len = content.len() as u64;
        let mut writer = self
            .provider
            .open_write_sized(&path, WriteMode::CreateNew, len)?;
        let written = writer.write_all(content);
        written.map_err(|error| Error::io("write", path, error))?;
        writer.finish()
    }

    fn rename(&self, from: &str, to: &str, mode: RenameMode) -> Result<()> {
        self.provider.rename(&self.at(from), &self.at(to), mode)
    }

    fn is_mounted(&self) -> bool {
        let mount = self.provider.mount(&self.at("any/where")).unwrap();
        self.provider.is_mounted(&mount)
    }
}

fn kind<T>(result: Result<T>) -> ErrorKind {
    match result {
        Ok(_) => panic!("it worked"),
        Err(error) => error.kind(),
    }
}

/// Bytes that are all a little different.
fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|at| u8::try_from(at % 251).unwrap()).collect()
}

/// Waits for something that another thread brings about.
fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    for _ in 0..3_000 {
        if is_so() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("in vain: {what}");
}

/// Has the first `command` that comes to `nas` wait there. The first answer hears that it has come, and it
/// goes on once the second one is dropped.
fn hold(nas: &FalseServer, command: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let ((tell, came), (go, wait)) = (mpsc::channel(), mpsc::channel());
    let wait = Mutex::new(Some(wait));
    nas.watch(move |name| {
        let wait = (name == command).then(|| wait.lock().unwrap().take());
        if let Some(wait) = wait.flatten() {
            tell.send(()).unwrap();
            assert!(wait.recv().is_err());
        }
    });
    (came, go)
}

/// Lets six seconds pass while `waiter` waits for a connection of `desk`, and waits until he has looked at
/// the clock since.
fn let_him_look<T>(desk: &Desk, waiter: &thread::JoinHandle<T>) {
    desk.servers.let_pass(6 * SECOND);
    let before = desk.shelf.looked_up();
    wait_until("he looks", || {
        waiter.is_finished() || desk.shelf.looked_up() > before + 1
    });
}

// What a server says of its files.

#[test]
fn a_name_that_leaves_the_folder_is_left_out() {
    let desk = Desk::new();
    desk.nas.put("a/good.txt", "x");
    for name in [&b".."[..], b".", b"", b"b/c", b"../../etc/passwd", b"d\0e"] {
        desk.nas.put_name("a", name);
    }
    assert_eq!(desk.names("a"), ["good.txt"]);
    assert_eq!(desk.provider.left_out(&desk.at("a")), 6);
    desk.nas.put_folder("b");
    assert_eq!(desk.names("b"), [""; 0]);
    assert_eq!(desk.provider.left_out(&desk.at("b")), 0);
}

#[test]
fn a_folder_with_too_many_items_is_an_error() {
    let desk = Desk::new();
    desk.nas.put("a/x", "");
    desk.nas.take_up(Habit::ListsForEver);
    assert_eq!(kind(desk.list("a")), ErrorKind::Damaged);
    assert!(desk.provider.remembered(&desk.at("a")).is_none());
    // So is a name that is longer than any.
    desk.nas.leave_off(Habit::ListsForEver);
    desk.nas.put_name("b", &[b'n'; 1_025]);
    assert_eq!(kind(desk.list("b")), ErrorKind::Damaged);
    desk.nas.put_name("c", &[b'n'; 1_024]);
    assert_eq!(desk.list("c").unwrap().len(), 1);
}

#[test]
fn an_entry_says_what_is_known_and_no_more() {
    use EntryKind::{Dir, File, Symlink};

    let desk = Desk::new();
    desk.nas.put("a/b.txt", "abc");
    desk.nas.set_modified("a/b.txt", UNIX_EPOCH);
    desk.nas.put("a/.c", "");
    desk.nas.put_folder("a/d");
    desk.nas.put_link("a/e", "a/d");

    let mut listed = desk.list("a").unwrap();
    listed.sort_by(|a, b| a.name.cmp(&b.name));
    for entry in &listed {
        let path = desk.at("a").join(entry.name.to_str().unwrap()).unwrap();
        assert_eq!(desk.provider.stat(&path).unwrap(), *entry);
    }
    let file = &listed[1];
    assert_eq!((file.name.as_os_str(), file.size), (OsStr::new("b.txt"), 3));
    assert_eq!(file.modified, None, "nobody wrote it in 1970");
    assert!(listed[0].modified.is_some());
    let kinds: Vec<EntryKind> = listed.iter().map(|entry| entry.kind).collect();
    assert_eq!(kinds, [File, File, Dir, Symlink]);

    let target = desk.provider.stat_target(&desk.at("a/e")).unwrap();
    assert_eq!(
        (target.kind, target.name.as_os_str()),
        (Dir, OsStr::new("e"))
    );
    let link = desk.provider.read_link(&desk.at("a/e")).unwrap();
    assert!(link.is_dir);
    assert_ne!(
        kind(desk.provider.read_link(&desk.at("a/b.txt"))),
        ErrorKind::NotFound
    );
    assert_eq!(
        kind(desk.provider.read_link(&desk.at("a/no"))),
        ErrorKind::NotFound
    );
    assert_eq!(desk.provider.stat(&desk.at("")).unwrap().kind, Dir);
}

#[test]
fn korean_names_of_an_old_server_come_and_go() {
    let desk = Desk::new();
    // 국어, in CP949.
    let korean = b"\xB1\xB9\xBE\xEE";
    desk.nas.put_name("", korean);
    desk.nas.put("b", "");
    assert_eq!(desk.names(""), ["b", "국어"]);
    desk.rename("국어", "b2", RenameMode::NoReplace).unwrap();
    desk.rename("b2", "국어", RenameMode::NoReplace).unwrap();
    assert_eq!(desk.names(""), ["b", "국어"]);
    desk.provider
        .delete(&desk.at("국어"), DeleteMode::Permanent)
        .unwrap();
    assert_eq!(desk.nas.names(""), ["b"]);
    // What CP949 has no bytes for does not go there under another name.
    let refused = desk.put("🎈", b"x");
    assert_eq!(kind(refused), ErrorKind::InvalidPath);
    assert_eq!(desk.nas.names(""), ["b"]);
}

#[test]
fn a_korean_place_is_found_before_anything_was_listed() {
    let desk = Desk::new();
    desk.nas.put("lessons/b", "x");
    desk.nas.put_name("lessons", b"\xB1\xB9\xBE\xEE");
    // A tab of the last run, or a favourite: nobody has seen yet how this server writes.
    let place = desk.at("lessons/국어");
    assert_eq!(desk.provider.stat(&place).unwrap().kind, EntryKind::File);
    desk.provider.stat(&place).unwrap();
    let lists = |desk: &Desk| {
        let commands = desk.nas.commands();
        commands.iter().filter(|command| *command == "list").count()
    };
    assert_eq!(lists(&desk), 1);

    // Nor does a place that is not there cost a list each time.
    let desk = Desk::new();
    desk.nas.put("b", "x");
    for _ in 0..3 {
        let missing = desk.provider.stat(&desk.at("국어/a"));
        assert_eq!(kind(missing), ErrorKind::NotFound);
    }
    assert_eq!(lists(&desk), 1);
    // And what nothing tells of is UTF-8.
    desk.put("수업", b"x").unwrap();
    assert_eq!(desk.nas.names(""), ["b", "수업"]);
}

/// 국어 and 수학, in CP949.
const KOREAN: [&[u8]; 2] = [b"\xB1\xB9\xBE\xEE", b"\xBC\xF6\xC7\xD0"];

#[test]
fn a_korean_place_is_found_after_a_first_try_in_vain() {
    /// What it is called, what is in the way, and how that goes away.
    type Case<'a> = (&'a str, &'a dyn Fn(&Desk), fn(&Desk));
    const PRINT: Print = Print([1; 32]);

    let profile = |desk: &Desk| Profile {
        id: desk.id.clone(),
        ..profile_of("nas")
    };
    let cases: [Case<'_>; 6] = [
        (
            "no password",
            &|desk| desk.shelf.save(&profile(desk), None),
            |desk| {
                let password = Password::new(PASSWORD);
                desk.provider.unlock(&desk.at(""), &password).unwrap();
            },
        ),
        ("not trusted", &|desk| desk.nas.set_print(PRINT), |desk| {
            desk.shelf
                .edit(&desk.id, |profile| profile.trusted = Some(PRINT));
        }),
        ("away", &|desk| desk.nas.go_away(Away::NoPort), |desk| {
            desk.nas.come_back();
            desk.servers.let_pass(SECOND);
        }),
        ("lost", &|desk| desk.nas.cut_after(0, false), |desk| {
            desk.servers.let_pass(SECOND);
        }),
        // A disk that somebody plugs in again.
        ("no such folder", &|desk| desk.nas.take("lessons"), |desk| {
            desk.nas.put_name("lessons", KOREAN[0]);
        }),
        (
            "no such folder, in few words",
            &|desk| {
                desk.nas.take_up(Habit::GivesNoReasons);
                desk.nas.take("lessons");
            },
            |desk| desk.nas.put_name("lessons", KOREAN[0]),
        ),
    ];
    for (name, make, mend) in cases {
        let desk = Desk::new();
        desk.nas.put_name("lessons", KOREAN[0]);
        make(&desk);
        let place = desk.at("lessons/국어");
        assert!(desk.provider.stat(&place).is_err(), "{name}");
        mend(&desk);
        let found = desk.provider.stat(&place);
        let found = found.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(found.kind, EntryKind::File, "{name}");
        // What is made there is written as the others are.
        desk.provider.create_dir(&desk.at("lessons/수학")).unwrap();
        assert_eq!(desk.names("lessons"), ["국어", "수학"], "{name}");
    }

    // Nor does somebody who did not want to wait say how the names are written.
    let desk = Desk::new();
    desk.nas.put_name("lessons", KOREAN[0]);
    let place = desk.at("lessons/국어");
    let cancel = CancelToken::new();
    cancel.cancel();
    {
        let _working = working(&cancel);
        assert_eq!(kind(desk.provider.stat(&place)), ErrorKind::Cancelled);
    }
    desk.provider.stat(&place).unwrap();
}

#[test]
fn a_folder_that_tells_nothing_says_nothing_of_another() {
    let desk = Desk::new();
    desk.nas.put("a/b", "");
    desk.nas.put_name("lessons", KOREAN[0]);
    let missing = desk.provider.stat(&desk.at("a/국어"));
    assert_eq!(kind(missing), ErrorKind::NotFound);
    desk.provider.stat(&desk.at("lessons/국어")).unwrap();
}

#[test]
fn two_korean_places_are_found_at_once() {
    for most in 1..=3 {
        let desk = Arc::new(Desk::with_connections(most));
        for name in KOREAN {
            desk.nas.put_name("", name);
        }
        let look = |path: &'static str| {
            let desk = Arc::clone(&desk);
            thread::spawn(move || desk.provider.stat(&desk.at(path)).map(|entry| entry.kind))
        };
        // Two panels of the last run.
        let (came, go) = hold(&desk.nas, "list");
        let first = look("국어");
        came.recv().unwrap();
        let before = desk.shelf.looked_up();
        let second = look("수학");
        wait_until("the second one waits", || {
            desk.shelf.looked_up() > before + 3
        });
        drop(go);
        for panel in [first, second] {
            assert_eq!(panel.join().unwrap().unwrap(), EntryKind::File);
        }
    }
}

#[test]
fn a_folder_without_an_end_is_given_up() {
    let desk = Desk::new();
    let deep = vec!["a"; 1_100].join("/");
    desk.nas.put_folder(&deep);
    let deleted = desk.provider.delete(&desk.at("a"), DeleteMode::Permanent);
    assert_eq!(kind(deleted), ErrorKind::Damaged);
}

#[test]
fn what_was_seen_is_not_used_to_delete() {
    let desk = Desk::new();
    desk.nas.put("a/old", "");
    desk.nas.put("a/b/c", "");
    assert_eq!(desk.names("a"), ["b", "old"]);
    desk.nas.take("a/old");
    desk.nas.put("a/new", "");
    desk.nas.put("a/b/d", "");
    let deleted = desk.provider.delete(&desk.at("a"), DeleteMode::Permanent);
    deleted.unwrap();
    assert!(!desk.nas.is_there("a"));
}

#[test]
fn deleting_keeps_what_a_link_leads_to() {
    let desk = Desk::new();
    desk.nas.put("keep/this", "x");
    desk.nas.put_link("a/link", "keep");
    desk.nas.put("a/b/c/d", "");
    let delete = |path: &str| desk.provider.delete(&desk.at(path), DeleteMode::Permanent);
    delete("a").unwrap();
    assert!(!desk.nas.is_there("a") && desk.nas.is_there("keep/this"));

    desk.nas.put_link("link", "keep");
    desk.provider.delete_leaf(&desk.at("link")).unwrap();
    assert!(!desk.nas.is_there("link") && desk.nas.is_there("keep/this"));
    desk.nas.put_link("link", "keep");
    delete("link").unwrap();
    assert!(!desk.nas.is_there("link") && desk.nas.is_there("keep/this"));

    assert_eq!(kind(delete("no")), ErrorKind::NotFound);
    let trashed = desk.provider.delete(&desk.at("keep"), DeleteMode::Trash);
    assert_eq!(kind(trashed), ErrorKind::Unsupported);
    assert_eq!(
        kind(desk.provider.delete_leaf(&desk.at("keep"))),
        ErrorKind::IsADirectory
    );
    assert_eq!(
        kind(desk.provider.remove_dir(&desk.at("keep"))),
        ErrorKind::DirectoryNotEmpty
    );
    assert!(desk.nas.is_there("keep/this"));
    // Nor is all there is deleted.
    assert!(delete("").is_err());
    assert!(desk.nas.is_there("keep/this"));
}

#[test]
fn a_change_forgets_the_folder_it_was_in() {
    type Change<'a> = (&'a str, Box<dyn Fn() + 'a>, &'a [&'a str]);

    let desk = Desk::new();
    desk.nas.put("a/b/c", "x");
    desk.nas.put("other/d", "x");
    let remembered = |dir: &str| desk.provider.remembered(&desk.at(dir)).is_some();
    let look = || {
        for dir in ["", "a", "a/b", "other"] {
            desk.list(dir).unwrap();
            assert!(remembered(dir), "{dir}");
        }
    };
    let changes: [Change<'_>; 6] = [
        (
            "create_dir",
            Box::new(|| desk.provider.create_dir(&desk.at("a/new")).unwrap()),
            &["a"],
        ),
        (
            "write",
            Box::new(|| desk.put("a/file", b"x").unwrap()),
            &["a"],
        ),
        (
            "set_metadata",
            Box::new(|| {
                let mut patch = MetadataPatch::default();
                patch.modified = Some(UNIX_EPOCH + 9 * SECOND);
                desk.provider
                    .set_metadata(&desk.at("a/file"), &patch)
                    .unwrap();
            }),
            &["a"],
        ),
        (
            "rename",
            Box::new(|| {
                desk.rename("a/file", "other/file", RenameMode::NoReplace)
                    .unwrap();
            }),
            &["a", "other"],
        ),
        (
            "rename a folder",
            Box::new(|| {
                desk.rename("a/b", "b", RenameMode::NoReplace).unwrap();
                desk.nas.put("a/b/c", "x");
            }),
            &["", "a", "a/b"],
        ),
        (
            "delete",
            Box::new(|| {
                let deleted = desk.provider.delete(&desk.at("b"), DeleteMode::Permanent);
                deleted.unwrap();
            }),
            &[""],
        ),
    ];
    for (name, change, forgotten) in &changes {
        look();
        change();
        for dir in ["", "a", "a/b", "other"] {
            let is_forgotten = forgotten.contains(&dir);
            assert_eq!(!remembered(dir), is_forgotten, "{name}: {dir}");
        }
    }
}

#[test]
fn a_folder_seen_while_a_file_goes_up_is_forgotten_at_its_end() {
    for is_finished in [false, true] {
        let desk = Desk::new();
        desk.nas.put_folder("a");
        let writer = desk
            .provider
            .open_write(&desk.at("a/new"), WriteMode::CreateNew);
        let mut writer = writer.unwrap();
        writer.write_all(b"abc").unwrap();
        // It has half the size by now.
        desk.list("a").unwrap();
        assert!(desk.provider.remembered(&desk.at("a")).is_some());
        if is_finished {
            writer.finish().unwrap();
        } else {
            drop(writer);
        }
        assert!(desk.provider.remembered(&desk.at("a")).is_none());
    }
}

#[test]
fn a_folder_that_is_gone_is_not_remembered() {
    let desk = Desk::new();
    desk.nas.put("a/b/c", "");
    for dir in ["a", "a/b"] {
        desk.list(dir).unwrap();
    }
    // Somebody else has taken it away.
    desk.nas.take("a");
    assert_eq!(kind(desk.list("a")), ErrorKind::NotFound);
    for dir in ["a", "a/b"] {
        assert!(desk.provider.remembered(&desk.at(dir)).is_none(), "{dir}");
    }
}

// What is lost, and what is not.

#[test]
fn a_short_download_is_lost() {
    let content = bytes(100_000);
    for habits in [
        &[Habit::EndsEarly][..],
        &[Habit::BreaksOff],
        &[Habit::EndsEarly, Habit::TellsNoLength],
        &[Habit::BreaksOff, Habit::TellsNoLength],
    ] {
        let desk = Desk::new();
        desk.nas.put("a", content.clone());
        for habit in habits {
            desk.nas.take_up(*habit);
        }
        assert_eq!(kind(desk.get("a")), ErrorKind::Disconnected, "{habits:?}");
        for habit in [Habit::EndsEarly, Habit::BreaksOff] {
            desk.nas.leave_off(habit);
        }
        assert_eq!(desk.get("a").unwrap(), content);
    }
    // One that grew meanwhile is whole.
    let desk = Desk::new();
    desk.nas.put("a", content.clone());
    desk.nas.set_size("a", 1_000);
    assert_eq!(desk.get("a").unwrap(), content);
    desk.nas.set_size("a", 100_001);
    assert_eq!(kind(desk.get("a")), ErrorKind::Disconnected);
}

#[test]
fn an_upload_of_the_wrong_size_gets_no_name() {
    let desk = Desk::new();
    desk.nas.take_up(Habit::LosesTheLastByte);
    assert_eq!(kind(desk.put("a", b"abc")), ErrorKind::Disconnected);
    desk.nas.leave_off(Habit::LosesTheLastByte);
    desk.put("b", b"abc").unwrap();
    assert_eq!(desk.nas.content("b").unwrap(), b"abc");
    desk.put("empty", b"").unwrap();
    assert_eq!(desk.nas.content("empty").unwrap(), b"");

    // One that is dropped was never finished, and its connection is not used again.
    let writer = desk
        .provider
        .open_write(&desk.at("c"), WriteMode::CreateNew);
    let mut writer = writer.unwrap();
    writer.write_all(b"ab").unwrap();
    let before = desk.nas.connections();
    drop(writer);
    assert_eq!(desk.nas.connections(), before - 1);
}

#[test]
fn a_replaced_file_is_never_gone() {
    for habits in [
        &[][..],
        &[Habit::ReplacesNothing],
        &[Habit::ReplacesNothing, Habit::GivesNoReasons],
    ] {
        for commands in 0..12 {
            for is_done in [false, true] {
                let desk = Desk::new();
                desk.nas.put("d/a", "old");
                desk.nas.put("d/new", "new");
                for habit in habits {
                    desk.nas.take_up(*habit);
                }
                desk.list("d").unwrap();
                desk.nas.cut_after(commands, is_done);
                let place = format!("{habits:?}, cut after {commands}, done: {is_done}");

                let first = desk.rename("d/new", "d/a", RenameMode::Replace);
                let holds = |content: &[u8]| {
                    let names = desk.nas.names("d");
                    let mut all = names
                        .iter()
                        .map(|name| desk.nas.content(&format!("d/{name}")));
                    all.any(|found| found.as_deref() == Some(content))
                };
                assert!(holds(b"new"), "{place}");
                let has_old = desk.nas.content("d/a").as_deref() == Some(&b"old"[..])
                    || desk.nas.content("d/a.rf-old").as_deref() == Some(b"old");
                let has_new = desk.nas.content("d/a").as_deref() == Some(b"new");
                assert!(has_old || has_new, "{place}");

                // A job does the step again once the server is back.
                if first.is_err() {
                    desk.rename("d/new", "d/a", RenameMode::Replace)
                        .unwrap_or_else(|error| panic!("{place}: {error}"));
                }
                assert_eq!(desk.nas.content("d/a").unwrap(), b"new", "{place}");
                assert_eq!(desk.nas.names("d"), ["a"], "{place}");
            }
        }
    }
}

#[test]
fn a_rename_that_breaks_off_twice_comes_to_its_end() {
    use RenameMode::{NoReplace, Replace};

    let cases: [(&str, RenameMode, &[Habit]); 5] = [
        ("a", Replace, &[]),
        ("a", Replace, &[Habit::ReplacesNothing]),
        ("z", NoReplace, &[]),
        ("z", NoReplace, &[Habit::GivesNoReasons]),
        ("NEW", NoReplace, &[Habit::TakesAnyCase]),
    ];
    for (to, mode, habits) in cases {
        for cuts in 0..400 {
            let cut = |number: usize| (number % 10, number / 10 % 2 == 0);
            let desk = Desk::new();
            desk.nas.put("new", "new");
            if mode == Replace {
                desk.nas.put(to, "old");
            }
            for habit in habits {
                desk.nas.take_up(*habit);
            }
            desk.list("").unwrap();
            let mut ended = Ok(());
            for (commands, is_done) in [cut(cuts % 20), cut(cuts / 20), (99, true)] {
                desk.nas.cut_after(commands, is_done);
                ended = desk.rename("new", to, mode);
                if ended.is_ok() {
                    break;
                }
                desk.servers.let_pass(2 * SECOND);
            }
            let place = format!("{to}, {habits:?}, cut after {cuts}");
            ended.unwrap_or_else(|error| panic!("{place}: {error}"));
            assert_eq!(desk.nas.names(""), [to], "{place}");
            assert_eq!(desk.nas.content(to).unwrap(), b"new", "{place}");
        }
    }
}

#[test]
fn a_refused_second_rename_puts_the_old_one_back() {
    let desk = Desk::new();
    desk.nas.take_up(Habit::ReplacesNothing);
    desk.nas.put("a", "old");
    desk.nas.put("new", "new");
    let (nas, renames) = (desk.nas.clone(), AtomicUsize::new(0));
    desk.nas.watch(move |command| {
        if command == "rename" {
            // The third one is that of the new file.
            match renames.fetch_add(1, Ordering::Relaxed) {
                2 => nas.refuse_name("a"),
                _ => nas.accept_name("a"),
            }
        }
    });
    let refused = desk.rename("new", "a", RenameMode::Replace);
    assert_eq!(kind(refused), ErrorKind::PermissionDenied);
    assert_eq!(desk.nas.content("a").unwrap(), b"old");
    assert_eq!(desk.nas.content("new").unwrap(), b"new");
    assert_eq!(desk.nas.names(""), ["a", "new"]);
}

#[test]
fn a_strangers_rf_old_is_left_alone() {
    let desk = Desk::new();
    desk.nas.take_up(Habit::ReplacesNothing);
    desk.nas.put("a", "old");
    desk.nas.put("a.rf-old", "a stranger's");
    desk.nas.put("a.rf-old2", "another's");
    desk.nas.put("new", "new");
    desk.rename("new", "a", RenameMode::Replace).unwrap();
    assert_eq!(desk.nas.content("a").unwrap(), b"new");
    assert_eq!(desk.nas.content("a.rf-old").unwrap(), b"a stranger's");
    assert_eq!(desk.nas.content("a.rf-old2").unwrap(), b"another's");
    assert_eq!(desk.nas.names(""), ["a", "a.rf-old", "a.rf-old2"]);

    // Nor is one deleted that came there after the connection broke, when nobody knows whether the old
    // file had gone aside.
    for cut_after in 0..12 {
        let desk = Desk::new();
        desk.nas.take_up(Habit::ReplacesNothing);
        desk.nas.put("a", "old");
        desk.nas.put("new", "new");
        desk.nas.cut_after(cut_after, false);
        let broken = desk.rename("new", "a", RenameMode::Replace).is_err();
        let is_strangers = broken && !desk.nas.is_there("a.rf-old");
        if is_strangers {
            desk.nas.put("a.rf-old", "a stranger's");
        }
        desk.servers.let_pass(2 * SECOND);
        if broken {
            desk.rename("new", "a", RenameMode::Replace).unwrap();
        }
        assert_eq!(desk.nas.content("a").unwrap(), b"new", "{cut_after}");
        let there = desk.nas.content("a.rf-old");
        let wanted = is_strangers.then(|| b"a stranger's".to_vec());
        assert_eq!(there, wanted, "{cut_after}");
    }

    // Nor is a folder moved aside for a file.
    desk.nas.put("folder/x", "");
    desk.nas.put("new", "new");
    assert!(desk.rename("new", "folder", RenameMode::Replace).is_err());
    assert!(desk.nas.is_there("folder/x") && desk.nas.is_there("new"));
}

#[test]
fn what_was_left_aside_is_found() {
    let entries = |names: &[&str]| -> Vec<Entry> {
        let entry = |name: &&str| Entry::new(*name, EntryKind::File);
        names.iter().map(entry).collect()
    };
    let found = left_aside(&entries(&[
        "a.rf-old",
        "b",
        "b.rf-old",
        "c.txt.rf-old3",
        ".rf-old",
        "d.rf-older",
    ]));
    let found: BTreeSet<(&str, &str)> = found
        .iter()
        .map(|(now, was)| (now.to_str().unwrap(), was.to_str().unwrap()))
        .collect();
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [("a.rf-old", "a"), ("c.txt.rf-old3", "c.txt")]
    );
    assert_eq!(left_aside(&[]), []);
}

#[test]
fn no_replace_finds_what_is_there() {
    let desk = Desk::new();
    // A server that would replace it without a word.
    desk.nas.take_up(Habit::ReplacesAnything);
    desk.nas.put("a", "a");
    desk.nas.put("b", "b");
    let refused = desk.rename("a", "b", RenameMode::NoReplace);
    assert_eq!(kind(refused), ErrorKind::AlreadyExists);
    assert_eq!(kind(desk.put("b", b"c")), ErrorKind::AlreadyExists);
    assert_eq!(
        kind(desk.provider.create_dir(&desk.at("b"))),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        kind(desk.provider.create_file(&desk.at("b"))),
        ErrorKind::AlreadyExists
    );
    assert_eq!(desk.nas.content("a").unwrap(), b"a");
    assert_eq!(desk.nas.content("b").unwrap(), b"b");

    // Another case is another name, unless the server takes them for one.
    desk.nas.put("B", "B");
    let refused = desk.rename("b", "B", RenameMode::NoReplace);
    assert_eq!(kind(refused), ErrorKind::AlreadyExists);
    desk.nas.take("B");
    desk.nas.take_up(Habit::TakesAnyCase);
    desk.rename("b", "B", RenameMode::NoReplace).unwrap();
    assert_eq!(desk.nas.names(""), ["B", "a"]);
}

#[test]
fn a_rename_says_why_it_cannot() {
    let desk = Desk::new();
    desk.nas.take_up(Habit::GivesNoReasons);
    desk.nas.put("a/b/c", "");
    let rename = |from: &str, to: &str| desk.rename(from, to, RenameMode::NoReplace);
    assert_eq!(kind(rename("no", "x")), ErrorKind::NotFound);
    assert_eq!(kind(rename("a", "a/b/a")), ErrorKind::Unsupported);
    assert!(desk.nas.is_there("a/b/c"));
    desk.nas.refuse_name("x:y");
    assert_eq!(kind(rename("a", "x:y")), ErrorKind::PermissionDenied);

    // To another server it does not go, and is copied.
    let (other, id) = {
        let profile = profile_of("other");
        desk.shelf.save(&profile, Some(PASSWORD));
        (desk.servers.server("other"), profile.id)
    };
    other.put_folder("x");
    let to = VPath::new(Scheme::Remote, id.as_str(), &["x", "a"]).unwrap();
    let refused = desk
        .provider
        .rename(&desk.at("a"), &to, RenameMode::NoReplace);
    assert_eq!(kind(refused), ErrorKind::CrossesDevices);
    assert_ne!(desk.provider.disk(&to), desk.provider.disk(&desk.at("a")));
    assert_eq!(
        desk.provider.disk(&desk.at("b")),
        desk.provider.disk(&desk.at("a"))
    );
}

#[test]
fn a_full_server_says_so() {
    let desk = Desk::new();
    desk.nas.put("a", "");
    desk.nas.set_room(0);
    assert_eq!(kind(desk.put("b", b"x")), ErrorKind::StorageFull);
    let made = desk.provider.create_dir(&desk.at("c"));
    assert_eq!(kind(made), ErrorKind::StorageFull);
    let space = desk.provider.space(&desk.at("a")).unwrap().unwrap();
    assert_eq!(space.available, 0);
}

// Connections.

/// Copies `a` to `b` as a job does, then reads both again side by side.
fn copy(desk: &Desk, writes_first: bool) {
    let (a, b) = (desk.at("a"), desk.at("b"));
    let mut reader = desk.provider.open_read(&a).unwrap();
    let mut first = vec![0; 1_000];
    let n = if writes_first {
        0
    } else {
        reader.read(&mut first).unwrap()
    };
    first.truncate(n);
    let mut writer = desk.provider.open_write(&b, WriteMode::CreateNew).unwrap();
    writer.write_all(&first).unwrap();
    std::io::copy(&mut reader, &mut writer).unwrap();
    writer.finish().unwrap();

    let mut ours = desk.provider.open_read(&a).unwrap();
    let mut theirs = desk.provider.open_read_back(&b).unwrap();
    loop {
        let (mut one, mut two) = (vec![0; 50_000], vec![0; 50_000]);
        let n = ours.read(&mut one).unwrap();
        theirs.read_exact(&mut two[..n]).unwrap();
        assert!(one[..n] == two[..n]);
        if n == 0 {
            break;
        }
    }
    assert_eq!(theirs.read(&mut [0; 9]).unwrap(), 0);
}

#[test]
fn copying_within_a_server_with_one_connection_ends() {
    for most in 1..=3 {
        for calls_it_a_login in [false, true] {
            for len in [0, 10, 1_000_000] {
                for writes_first in [false, true] {
                    let desk = Desk::with_connections(most);
                    if calls_it_a_login {
                        desk.nas.take_up(Habit::CallsItALoginWhenFull);
                    }
                    desk.nas.put("a", bytes(len));
                    copy(&desk, writes_first);
                    assert!(desk.nas.content("b").unwrap() == bytes(len));
                    assert!(desk.nas.most_connections() <= most.min(3));
                    desk.provider
                        .delete(&desk.at("b"), DeleteMode::Permanent)
                        .unwrap();
                }
            }
        }
    }
}

#[test]
fn the_panel_lists_while_files_go_up() {
    for most in 1..=3 {
        let desk = Arc::new(Desk::with_connections(most));
        desk.nas.put_folder("up");
        desk.nas.put("here/a", "");
        desk.list("").unwrap();
        let is_done = Arc::new(AtomicBool::new(false));
        let job = thread::spawn({
            let (desk, is_done) = (Arc::clone(&desk), Arc::clone(&is_done));
            move || {
                for number in 0..50 {
                    desk.put(&format!("up/{number}"), &bytes(300_000)).unwrap();
                }
                is_done.store(true, Ordering::Release);
            }
        });
        // Two panels.
        let panel = thread::spawn({
            let (desk, is_done) = (Arc::clone(&desk), Arc::clone(&is_done));
            move || {
                while !is_done.load(Ordering::Acquire) {
                    desk.list("up").unwrap();
                }
            }
        });
        let mut lists = 0;
        while !is_done.load(Ordering::Acquire) {
            assert_eq!(desk.names("here"), ["a"]);
            lists += 1;
        }
        job.join().unwrap();
        panel.join().unwrap();
        assert!(lists > 0);
        assert_eq!(desk.nas.names("up").len(), 50);
        assert!(desk.nas.most_connections() <= most.min(3));
    }
    // In the middle of a file too, where there is a connection for it.
    for most in 2..=3 {
        let desk = Desk::with_connections(most);
        desk.nas.put("here/a", "");
        let mut writer = desk
            .provider
            .open_write(&desk.at("b"), WriteMode::CreateNew)
            .unwrap();
        writer.write_all(b"x").unwrap();
        assert_eq!(desk.names("here"), ["a"]);
        writer.finish().unwrap();
    }
}

#[test]
fn a_reader_that_rests_gives_its_connection_away() {
    for most in 1..=3 {
        let desk = Desk::with_connections(most);
        let content = bytes(500_000);
        for name in ["a", "b", "c", "d"] {
            desk.nas.put(name, content.clone());
        }
        // More files open at once than there are connections, on a thread that has to wait for itself.
        let mut readers: Vec<_> = ["a", "b", "c", "d"]
            .iter()
            .map(|name| desk.provider.open_read(&desk.at(name)).unwrap())
            .collect();
        let mut read = vec![Vec::new(); readers.len()];
        for _ in 0..60 {
            for (reader, read) in readers.iter_mut().zip(&mut read) {
                let mut piece = vec![0; 10_000];
                let n = reader.read(&mut piece).unwrap();
                read.extend_from_slice(&piece[..n]);
            }
        }
        assert!(read.iter().all(|read| *read == content));
    }
}

#[test]
fn a_reader_of_another_thread_gives_its_connection_away_after_a_while() {
    let desk = Arc::new(Desk::with_connections(1));
    desk.nas.put("a", bytes(500_000));
    desk.nas.put("b", "b");
    let mut left_open = desk.provider.open_read(&desk.at("a")).unwrap();
    let mut first = [0; 10];
    left_open.read_exact(&mut first).unwrap();
    // A viewer that shows its first page and waits for somebody to turn it.
    let (tell, told) = mpsc::channel();
    let other = Arc::clone(&desk);
    thread::spawn(move || tell.send(other.get("b").unwrap()));
    let read = loop {
        desk.servers.let_pass(SECOND);
        if let Ok(read) = told.recv_timeout(Duration::from_millis(20)) {
            break read;
        }
    };
    assert_eq!(read, b"b");
    let mut rest = Vec::new();
    left_open.read_to_end(&mut rest).unwrap();
    assert!([&first[..], &rest].concat() == bytes(500_000));
}

#[test]
fn a_reader_that_is_closed_keeps_nobody_waiting() {
    let desk = Arc::new(Desk::with_connections(1));
    desk.nas.put("a", bytes(500_000));
    let open = || {
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        reader.read_exact(&mut [0; 10]).unwrap();
        reader
    };
    // The first time it is found out that the server takes no second connection.
    let first = open();
    desk.list("").unwrap();
    drop(first);
    let reader = open();
    let tries = desk.nas.tries();
    desk.nas.fall_silent(false);
    desk.servers.let_pass(3 * SECOND);
    // This one fetches the rest of the file out of its way, which does not come.
    let other = Arc::clone(&desk);
    let panel = thread::spawn(move || other.names(""));
    wait_until("it fetches", || desk.nas.waiting() == 1);
    assert_eq!(desk.nas.tries(), tries);
    drop(reader);
    wait_until("it connects anew", || desk.nas.tries() > tries);
    desk.nas.speak_again();
    assert_eq!(panel.join().unwrap(), ["a"]);
}

#[test]
fn a_second_file_leaves_a_connection_to_the_panel() {
    let desk = Arc::new(Desk::with_connections(2));
    desk.nas.put("here/a", "");
    let writer = desk
        .provider
        .open_write(&desk.at("b"), WriteMode::CreateNew);
    let mut writer = writer.unwrap();
    writer.write_all(b"x").unwrap();
    let other = Arc::clone(&desk);
    let second = thread::spawn(move || other.put("c", b"y").unwrap());
    wait_until("it is found full", || desk.nas.tries() == 3);
    assert_eq!(desk.names("here"), ["a"]);
    assert!(!desk.nas.is_there("c"));
    writer.finish().unwrap();
    second.join().unwrap();
    assert_eq!(desk.nas.content("c").unwrap(), b"y");
}

#[test]
fn nobody_waits_for_ever_for_a_connection() {
    let desk = Arc::new(Desk::with_connections(1));
    desk.nas.put_folder("a");
    let writer = desk
        .provider
        .open_write(&desk.at("b"), WriteMode::CreateNew);
    let mut writer = writer.unwrap();
    for is_steady in [true, false] {
        let (tell, told) = mpsc::channel();
        let other = Arc::clone(&desk);
        thread::spawn(move || tell.send(other.list("a").map(|_| ())));
        let mut passed = 0;
        let ended = loop {
            if is_steady {
                writer.write_all(b"x").unwrap();
            }
            desk.servers.let_pass(SECOND);
            passed += 1;
            if let Ok(ended) = told.recv_timeout(Duration::from_millis(5)) {
                break Some(ended);
            }
            if passed == if is_steady { 100 } else { 4_000 } {
                break None;
            }
        };
        if is_steady {
            assert!(ended.is_none(), "it moves, and who waits is patient");
            writer.finish().unwrap();
            told.recv_timeout(20 * SECOND).unwrap().unwrap();
            let next = desk
                .provider
                .open_write(&desk.at("c"), WriteMode::CreateNew);
            writer = next.unwrap();
        } else {
            assert_eq!(kind(ended.unwrap()), ErrorKind::TimedOut);
            assert!(passed >= 30, "{passed}");
        }
    }
}

#[test]
fn nobody_gives_up_while_a_long_list_comes() {
    for most in 1..=3 {
        let desk = Arc::new(Desk::with_connections(most));
        desk.nas.put("here/a", "");
        for number in 0..20_000 {
            desk.nas.put(&format!("many/{number}"), "");
        }
        let (mut panel, mut batches) = (None, 0);
        let listed = desk
            .provider
            .list(&desk.at("many"), &CancelToken::new(), &mut |_| {
                let other = Arc::clone(&desk);
                let panel = panel.get_or_insert_with(|| thread::spawn(move || other.names("here")));
                let_him_look(&desk, panel);
                batches += 1;
            });
        listed.unwrap();
        assert!(
            batches > 7,
            "it takes longer than anybody waits for nothing"
        );
        assert_eq!(panel.unwrap().join().unwrap(), ["a"]);
    }
}

#[test]
fn the_panel_lists_while_the_server_copies() {
    for most in 1..=3 {
        let desk = Arc::new(Desk::with_connections(most));
        desk.nas.take_up(Habit::Copies);
        desk.nas.put("here/a", "x");
        desk.nas.put("large", "x");
        // So much that the server has more than a quarter of an hour for it.
        let size = 10_000_000_000;
        for name in ["large", "copy"] {
            desk.nas.set_size(name, size);
        }
        let (came, go) = hold(&desk.nas, "copy_here");
        let other = Arc::clone(&desk);
        let job = thread::spawn(move || {
            let (from, to) = (other.at("large"), other.at("copy"));
            let mut passed = |_| std::ops::ControlFlow::Continue(());
            other.provider.copy_on_server(&from, &to, &mut passed)
        });
        came.recv().unwrap();
        let other = Arc::clone(&desk);
        let panel = thread::spawn(move || other.names("here"));
        for _ in 0..10 {
            let_him_look(&desk, &panel);
        }
        if most > 1 {
            // There is a connection for it.
            wait_until("it lists", || panel.is_finished());
        }
        if most > 2 {
            // And one for a second file.
            assert_eq!(desk.get("here/a").unwrap(), b"x");
        }
        drop(go);
        assert_eq!(panel.join().unwrap(), ["a"]);
        assert_eq!(job.join().unwrap().unwrap(), Shortcut::Taken(size));
    }
}

#[test]
fn a_stale_connection_is_tried_once_more_for_reading_only() {
    let desk = Desk::new();
    desk.nas.put("a", "x");
    desk.list("").unwrap();
    assert_eq!(desk.nas.logins(), 1);
    for look in 0..3 {
        desk.nas.cut();
        match look {
            0 => drop(desk.list("").unwrap()),
            1 => drop(desk.provider.stat(&desk.at("a")).unwrap()),
            _ => drop(desk.get("a").unwrap()),
        }
    }
    let logins = desk.nas.logins();

    desk.nas.cut();
    desk.nas.commands();
    let made = desk.provider.create_dir(&desk.at("b"));
    assert_eq!(kind(made), ErrorKind::Disconnected);
    assert_eq!(desk.nas.logins(), logins);
    desk.provider.create_dir(&desk.at("b")).unwrap();
    assert_eq!(desk.nas.logins(), logins + 1);

    // One that lay idle for a while is asked whether it lives before anything is changed.
    desk.servers.let_pass(20 * SECOND);
    desk.nas.cut();
    desk.provider.create_dir(&desk.at("c")).unwrap();
    desk.servers.let_pass(20 * SECOND);
    desk.nas.cut();
    desk.put("d", b"d").unwrap();
}

#[test]
fn a_connection_that_died_without_a_word_is_left_for_another() {
    let uses: [(&str, DoIt); 4] = [
        ("list", |desk| desk.list("").map(drop)),
        ("read", |desk| desk.get("a").map(drop)),
        ("write", |desk| desk.put("new", b"x")),
        ("create_dir", |desk| {
            desk.provider.create_dir(&desk.at("folder"))
        }),
    ];
    for (name, use_it) in uses {
        let desk = Desk::new();
        desk.nas.put("a", "x");
        desk.list("").unwrap();
        desk.nas.forget_connections();
        desk.servers.let_pass(20 * SECOND);
        // Not after all the time that a server has for an answer, and with an error at that.
        use_it(&desk).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(desk.nas.logins(), 2, "{name}");
    }
}

#[test]
fn a_connection_that_breaks_in_the_middle_is_told() {
    let desk = Desk::new();
    desk.nas.put("a", bytes(500_000));
    desk.list("").unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 1_000]).unwrap();
    desk.nas.cut();
    let error = reader.read(&mut [0; 1_000]).unwrap_err();
    let error = Error::io("read", desk.at("a"), error);
    assert_eq!(error.kind(), ErrorKind::Disconnected);
    // The same file can be gone on with.
    reader.seek(SeekFrom::Start(1_000)).unwrap();
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).unwrap();
    assert!(rest == bytes(500_000)[1_000..]);

    let writer = desk
        .provider
        .open_write(&desk.at("b"), WriteMode::CreateNew);
    let mut writer = writer.unwrap();
    writer.write_all(b"abc").unwrap();
    desk.nas.cut();
    let error = writer.write_all(b"def").unwrap_err();
    let error = Error::io("write", desk.at("b"), error);
    assert_eq!(error.kind(), ErrorKind::Disconnected);
    assert!(writer.finish().is_err());
}

#[test]
fn a_list_that_breaks_in_the_middle_is_not_begun_again() {
    let desk = Desk::new();
    for number in 0..3_000 {
        desk.nas.put(&format!("a/{number}"), "");
    }
    // The connection has been lying there: one that breaks before it has given anything is tried again.
    desk.list("").unwrap();
    let mut seen = Vec::new();
    let listed = desk
        .provider
        .list(&desk.at("a"), &CancelToken::new(), &mut |batch| {
            seen.extend(batch);
            desk.nas.cut();
        });
    assert_eq!(kind(listed), ErrorKind::Disconnected);
    let names: BTreeSet<_> = seen.iter().map(|entry| &entry.name).collect();
    assert_eq!(names.len(), seen.len(), "no name comes twice");
    assert!(desk.provider.remembered(&desk.at("a")).is_none());
    assert_eq!(desk.list("a").unwrap().len(), 3_000);
}

#[test]
fn a_seek_opens_at_that_place() {
    let desk = Desk::new();
    let content = bytes(300_000);
    desk.nas.put("a", content.clone());
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    desk.nas.commands();
    let mut read = |at: SeekFrom, len: usize| {
        let place = reader.seek(at).unwrap();
        let mut piece = vec![0; len];
        let mut n = 0;
        while n < len {
            match reader.read(&mut piece[n..]).unwrap() {
                0 => break,
                more => n += more,
            }
        }
        piece.truncate(n);
        (place, piece)
    };
    assert_eq!(
        read(SeekFrom::Start(200_000), 10),
        (200_000, content[200_000..][..10].to_vec())
    );
    assert_eq!(
        read(SeekFrom::Current(0), 10),
        (200_010, content[200_010..][..10].to_vec())
    );
    let opened = desk
        .nas
        .commands()
        .iter()
        .filter(|name| *name == "read")
        .count();
    assert_eq!(opened, 1, "what comes next needs no other one");
    assert_eq!(
        read(SeekFrom::End(-5), 99),
        (299_995, content[299_995..].to_vec())
    );
    assert_eq!(read(SeekFrom::Start(0), 7), (0, content[..7].to_vec()));
    assert_eq!(read(SeekFrom::Start(400_000), 7), (400_000, Vec::new()));
    assert!(reader.seek(SeekFrom::Current(-400_001)).is_err());
}

#[test]
fn a_file_is_gone_on_with_where_it_was_cut_off() {
    let desk = Desk::new();
    desk.nas.put("a", "0123456789");
    let mut writer = desk.provider.open_resumed(&desk.at("a"), 4).unwrap();
    writer.write_all(b"abc").unwrap();
    assert!(writer.checkpoint().unwrap());
    writer.finish().unwrap();
    assert_eq!(desk.nas.content("a").unwrap(), b"0123abc");
    let mut writer = desk
        .provider
        .open_write(&desk.at("a"), WriteMode::Append)
        .unwrap();
    writer.write_all(b"def").unwrap();
    writer.finish().unwrap();
    assert_eq!(desk.nas.content("a").unwrap(), b"0123abcdef");
    assert!(desk.provider.steps_back(&desk.at("a")).unwrap() > 0);
    // Not behind the end of what is there: that would leave a hole.
    let resumed = desk.provider.open_resumed(&desk.at("a"), 11);
    assert_eq!(kind(resumed), ErrorKind::Disconnected);
    assert_eq!(desk.nas.content("a").unwrap(), b"0123abcdef");

    desk.nas.take_up(Habit::ResumesNothing);
    let desk = Desk {
        provider: desk.servers.provider(Arc::clone(&desk.shelf) as _),
        ..desk
    };
    let resumed = desk.provider.open_resumed(&desk.at("a"), 4);
    assert_eq!(kind(resumed), ErrorKind::Unsupported);
    assert_eq!(desk.provider.steps_back(&desk.at("a")), Some(u64::MAX));
}

#[test]
fn a_server_that_takes_one_connection_gets_one() {
    for habit in [None, Some(Habit::CallsItALoginWhenFull)] {
        let desk = Desk::with_connections(1);
        if let Some(habit) = habit {
            desk.nas.take_up(habit);
        }
        desk.nas.put("a", bytes(100_000));
        for number in 0..5 {
            assert_eq!(desk.get("a").unwrap().len(), 100_000);
            desk.put(&format!("b{number}"), b"x").unwrap();
            desk.list("").unwrap();
        }
        assert_eq!(desk.nas.most_connections(), 1);
        // It learns that at once, and does not ask for more every time.
        assert!(desk.nas.logins() <= 2, "{}", desk.nas.logins());
        assert_eq!(desk.provider.state(&desk.id), Link::On);
    }
}

#[test]
fn a_server_that_was_full_is_asked_again_after_a_while() {
    let desk = Desk::with_connections(1);
    desk.nas.put("a", bytes(500_000));
    desk.list("").unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 10]).unwrap();
    desk.list("").unwrap();
    let tries = desk.nas.tries();
    for _ in 0..20 {
        desk.get("a").unwrap();
        desk.list("").unwrap();
    }
    assert_eq!(desk.nas.tries(), tries, "not each time");

    // Others have gone meanwhile.
    desk.nas.set_most_connections(3);
    for _ in 0..8 {
        desk.servers.let_pass(9 * SECOND);
        desk.list("").unwrap();
    }
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 10]).unwrap();
    desk.list("").unwrap();
    assert_eq!(desk.nas.connections(), 2);
}

#[test]
fn a_connection_that_nobody_uses_is_closed() {
    let desk = Desk::new();
    desk.nas.put("a", "x");
    desk.list("").unwrap();
    assert_eq!(desk.nas.connections(), 1);
    assert!(desk.provider.is_at_hand(&desk.at("a")));
    assert!(desk.provider.is_at_work());
    desk.servers.let_pass(119 * SECOND);
    desk.list("").unwrap();
    assert_eq!(desk.nas.logins(), 1);
    desk.servers.let_pass(121 * SECOND);
    wait_until("it is closed", || desk.nas.connections() == 0);
    assert!(!desk.provider.is_at_hand(&desk.at("a")));
    // The thread that looked after it ends with it.
    wait_until("nothing is left", || !desk.provider.is_at_work());
    desk.list("").unwrap();
    assert_eq!(desk.nas.logins(), 2);
}

#[test]
fn nobody_who_connects_to_nothing_pays_for_it() {
    let desk = Desk::new();
    assert!(!desk.provider.is_at_work());
    for path in [desk.at(""), desk.at("a/b")] {
        assert!(!desk.provider.is_at_hand(&path));
        assert!(desk.provider.remembered(&path).is_none());
        assert!(desk.provider.mount(&path).is_some());
        assert!(desk.provider.disk(&path).is_some());
        assert!(desk.provider.extras(&path).is_empty());
        assert!(desk.provider.steps_back(&path).is_some());
        assert_eq!(desk.provider.question(&desk.id), None);
        let can = desk.provider.capabilities(&path);
        assert_eq!(can, Capabilities::WRITE | Capabilities::DELETE_FOREVER);
    }
    assert_eq!(desk.provider.state(&desk.id), Link::Off);
    desk.provider.disconnect(&desk.id);
    desk.provider.end();
    assert!(!desk.provider.is_at_work());
    assert_eq!((desk.nas.tries(), desk.shelf.asked()), (0, 0));
}

// Waiting for a server, and asking a person.

#[test]
fn the_waits_get_longer() {
    let desk = Desk::new();
    desk.nas.put("a", "");
    desk.list("").unwrap();
    desk.nas.go_away(Away::NoPort);
    let mut tries = desk.nas.tries();
    for pause in [1, 2, 4, 8, 16, 32, 60, 60] {
        // The one that looks each second does not reach the server.
        for _ in 0..3 {
            assert_eq!(kind(desk.list("")), ErrorKind::Disconnected);
            assert!(!desk.is_mounted());
        }
        tries += 1;
        assert_eq!(desk.nas.tries(), tries, "before {pause}");
        assert!(matches!(desk.provider.state(&desk.id), Link::Lost { .. }));
        desk.servers
            .let_pass(Duration::from_millis(pause * 1_000 - 1));
        assert!(!desk.is_mounted());
        assert_eq!(desk.nas.tries(), tries, "almost {pause}");
        desk.servers.let_pass(Duration::from_millis(1));
    }
    // A person who does not want to wait.
    desk.list("").unwrap_err();
    let tries = desk.nas.tries();
    desk.provider.try_now(&desk.id);
    desk.list("").unwrap_err();
    assert_eq!(desk.nas.tries(), tries + 1);

    desk.nas.come_back();
    desk.servers.let_pass(60 * SECOND);
    assert!(desk.is_mounted());
    assert_eq!(desk.provider.state(&desk.id), Link::On);
    // And then it starts from the beginning.
    desk.nas.go_away(Away::NoPort);
    desk.list("").unwrap_err();
    desk.servers.let_pass(SECOND);
    desk.nas.come_back();
    desk.list("").unwrap();
}

#[test]
fn a_server_that_hangs_up_at_once_is_left_alone() {
    let desk = Desk::new();
    for (number, pause) in [1, 2, 4, 8].into_iter().enumerate() {
        // It lets everybody in, and that is all.
        desk.nas.cut_after(0, false);
        assert_eq!(kind(desk.list("")), ErrorKind::Disconnected);
        assert_eq!(kind(desk.list("")), ErrorKind::Disconnected);
        assert!(!desk.is_mounted());
        assert_eq!(desk.nas.tries(), number + 1);
        desk.servers.let_pass(pause * SECOND);
    }
    desk.list("").unwrap();
}

#[test]
fn a_wrong_password_is_no_lost_server() {
    use ErrorKind as Kind;

    type Make = fn(&Desk);
    let cases: [(&str, Make, Kind, bool); 8] = [
        (
            "wrong",
            |desk| desk.nas.set_password("other"),
            Kind::PasswordWrong,
            true,
        ),
        (
            "none",
            |desk| {
                let profile = Profile {
                    id: desk.id.clone(),
                    ..profile_of("nas")
                };
                desk.shelf.save(&profile, None);
            },
            Kind::PasswordNeeded,
            true,
        ),
        (
            "unknown",
            |desk| desk.nas.set_print(Print([1; 32])),
            Kind::NotTrusted,
            true,
        ),
        (
            "old",
            |desk| desk.nas.go_away(Away::TooOld),
            Kind::TooOld,
            true,
        ),
        (
            "another service",
            |desk| desk.nas.go_away(Away::AnotherService),
            Kind::NotThatService,
            true,
        ),
        (
            "no port",
            |desk| desk.nas.go_away(Away::NoPort),
            Kind::NotThatService,
            false,
        ),
        (
            "no name",
            |desk| desk.nas.go_away(Away::NoName),
            Kind::NoHost,
            false,
        ),
        (
            "silent",
            |desk| desk.nas.fall_silent(true),
            Kind::TimedOut,
            false,
        ),
    ];
    for (name, make, want, is_mounted) in cases {
        let desk = Desk::new();
        make(&desk);
        assert_eq!(kind(desk.list("")), want, "{name}");
        assert_eq!(desk.is_mounted(), is_mounted, "{name}");
        assert_eq!(kind(desk.list("")), want, "{name}");
    }
    // A key file that was not chosen yet.
    let desk = Desk::new();
    desk.shelf.edit(&desk.id, |profile| {
        profile.login = Login::KeyFile("".into());
    });
    assert_eq!(kind(desk.list("")), Kind::PasswordWrong);
    assert!(desk.is_mounted());
    assert_eq!(desk.nas.tries(), 0);
}

#[test]
fn a_refused_password_is_sent_once() {
    let desk = Arc::new(Desk::new());
    desk.nas.put("a", "x");
    desk.nas.set_password("another");
    let callers: Vec<_> = (0..4)
        .map(|_| {
            let desk = Arc::clone(&desk);
            thread::spawn(move || {
                for _ in 0..25 {
                    assert_eq!(kind(desk.get("a")), ErrorKind::PasswordWrong);
                    desk.servers.let_pass(60 * SECOND);
                    desk.provider.try_now(&desk.id);
                }
            })
        })
        .collect();
    for caller in callers {
        caller.join().unwrap();
    }
    assert_eq!(desk.nas.refused(), 1);

    // A new one is sent once as well.
    let unlock = |text: &str| desk.provider.unlock(&desk.at("a"), &Password::new(text));
    assert_eq!(kind(unlock("guess")), ErrorKind::PasswordWrong);
    assert_eq!(kind(desk.list("")), ErrorKind::PasswordWrong);
    assert_eq!(desk.nas.refused(), 2);
    unlock("another").unwrap();
    assert_eq!(desk.get("a").unwrap(), b"x");
    // It is for this run, for every new connection, and for this server alone.
    desk.nas.cut();
    desk.list("").unwrap();
    desk.servers.server("elsewhere").put("b", "");
    desk.shelf
        .edit(&desk.id, |profile| profile.host = "elsewhere".to_owned());
    assert_eq!(kind(desk.list("")), ErrorKind::PasswordNeeded);
    assert_eq!(desk.servers.server("elsewhere").logins(), 0);
}

#[test]
fn a_changed_connection_is_tried_anew() {
    let desk = Desk::new();
    desk.nas.put("a", "");
    desk.nas.set_password("new");
    desk.list("").unwrap_err();
    // The password was changed in the window of the connection.
    let profile = Profile {
        id: desk.id.clone(),
        ..profile_of("nas")
    };
    desk.shelf.save(&profile, Some("new"));
    assert!(desk.list("").is_err());
    desk.provider.disconnect(&desk.id);
    desk.list("").unwrap();

    // Another user is another connection, and what the first one saw is not shown.
    desk.shelf
        .edit(&desk.id, |profile| profile.user = "pupil".to_owned());
    assert_eq!(kind(desk.list("")), ErrorKind::PasswordNeeded);
    assert!(desk.provider.remembered(&desk.at("")).is_none());
    assert_eq!(desk.nas.connections(), 0);
    // And one that was deleted is no more.
    let gone = VPath::parse("remote://ffffffffffffffff/a").unwrap();
    assert_eq!(kind(desk.provider.stat(&gone)), ErrorKind::NotFound);
    assert!(
        desk.provider
            .is_mounted(&desk.provider.mount(&gone).unwrap())
    );
}

#[test]
fn a_question_comes_before_any_secret() {
    let (first, second) = (Print([1; 32]), Print([2; 32]));
    let desk = Desk::new();
    desk.nas.put("a", "");
    desk.nas.set_print(first);
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(
        desk.provider.question(&desk.id),
        Some(Question::Unknown(first))
    );
    assert_eq!(desk.nas.logins(), 0);
    let tries = desk.nas.tries();
    desk.list("").unwrap_err();
    assert_eq!(desk.nas.tries(), tries, "nothing has changed");

    // The person agrees.
    desk.shelf
        .edit(&desk.id, |profile| profile.trusted = Some(first));
    desk.list("").unwrap();
    assert_eq!(desk.provider.question(&desk.id), None);
    assert_eq!(desk.provider.trusted(&desk.id), Some(first));

    let logins = desk.nas.logins();
    desk.nas.set_print(second);
    desk.nas.cut();
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    let question = desk.provider.question(&desk.id);
    assert_eq!(
        question,
        Some(Question::Changed {
            was: first,
            now: second
        })
    );
    assert_eq!(desk.nas.logins(), logins);

    // The question comes before that for a password too.
    let desk = Desk::new();
    desk.nas.set_print(first);
    let profile = Profile {
        id: desk.id.clone(),
        ..profile_of("nas")
    };
    desk.shelf.save(&profile, None);
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
}

#[test]
fn the_question_is_that_of_the_last_try() {
    let (first, second) = (Print([1; 32]), Print([2; 32]));
    let desk = Desk::new();
    desk.nas.put("a", "");
    desk.nas.set_print(first);
    let new = Profile {
        id: desk.id.clone(),
        ..profile_of("nas")
    };
    let test = |profile: &Profile| {
        let secret = Secret::new(PASSWORD.to_owned());
        desk.provider
            .test(profile, Some(&secret), &CancelToken::new())
    };
    let question = || desk.provider.question(&desk.id);

    assert_eq!(kind(test(&new)), ErrorKind::NotTrusted);
    assert_eq!(question(), Some(Question::Unknown(first)));
    // The person agrees, and it is saved.
    let saved = Profile {
        trusted: Some(first),
        ..new.clone()
    };
    desk.shelf.save(&saved, Some(PASSWORD));
    desk.list("").unwrap();
    assert_eq!(question(), None);

    // So is it when that try ends for another reason.
    assert_eq!(kind(test(&new)), ErrorKind::NotTrusted);
    assert_eq!(question(), Some(Question::Unknown(first)));
    desk.nas.set_password("another");
    desk.nas.cut();
    assert_eq!(kind(desk.list("")), ErrorKind::PasswordWrong);
    assert_eq!(question(), None);

    // A test of what is changed in the window is about another server than the one that is asked for.
    let desk = Desk::new();
    let question = || desk.provider.question(&desk.id);
    desk.nas.set_print(first);
    desk.servers.server("elsewhere").set_print(second);
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(question(), Some(Question::Unknown(first)));
    let changed = Profile {
        id: desk.id.clone(),
        ..profile_of("elsewhere")
    };
    let tested = desk.provider.test(&changed, None, &CancelToken::new());
    assert_eq!(kind(tested), ErrorKind::NotTrusted);
    assert_eq!(question(), Some(Question::Unknown(second)));
    let cancel = CancelToken::new();
    cancel.cancel();
    {
        // Who did not want to wait has asked nothing.
        let _working = working(&cancel);
        assert_eq!(kind(desk.list("")), ErrorKind::Cancelled);
    }
    assert_eq!(question(), Some(Question::Unknown(second)));
    let tries = desk.nas.tries();
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(desk.nas.tries(), tries, "it is not tried again so soon");
    assert_eq!(question(), Some(Question::Unknown(first)));
}

#[test]
fn a_connection_in_the_clear_is_asked_about_without_one() {
    for service in [Service::Ftp, Service::Dav { tls: false }] {
        let desk = Desk::new();
        let profile = Profile {
            id: desk.id.clone(),
            service,
            ..profile_of("nas")
        };
        desk.shelf.save(&profile, Some(PASSWORD));
        assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
        assert_eq!(desk.provider.question(&desk.id), Some(Question::Plain));
        assert_eq!((desk.nas.tries(), desk.shelf.asked()), (0, 0));
        desk.shelf
            .edit(&desk.id, |profile| profile.plain_agreed = true);
        desk.list("").unwrap();
    }
}

#[test]
fn a_server_known_here_is_lost_when_its_name_is_not_found() {
    for (away, at_first) in [
        (Away::NoName, ErrorKind::NoHost),
        (Away::NoPort, ErrorKind::NotThatService),
    ] {
        let desk = Desk::new();
        desk.nas.go_away(away);
        assert_eq!(kind(desk.list("")), at_first);
        desk.nas.come_back();
        desk.servers.let_pass(SECOND);
        desk.list("").unwrap();
        desk.nas.go_away(away);
        assert_eq!(kind(desk.list("")), ErrorKind::Disconnected);
        assert!(!desk.is_mounted());
    }
}

#[test]
fn a_test_keeps_nothing() {
    let desk = Desk::new();
    desk.nas.put("lessons/a", "");
    desk.nas.put("lessons/b", "");
    desk.nas.set_print(Print([3; 32]));
    let mut draft = Profile {
        start: vec!["lessons".to_owned()],
        ..profile_of("nas")
    };
    let secret = Secret::new(PASSWORD.to_owned());
    let none = CancelToken::new();
    let test = |draft: &Profile, secret| desk.provider.test(draft, secret, &none);

    assert_eq!(kind(test(&draft, Some(&secret))), ErrorKind::NotTrusted);
    let question = desk.provider.question(&draft.id);
    assert_eq!(question, Some(Question::Unknown(Print([3; 32]))));
    draft.trusted = Some(Print([3; 32]));
    assert_eq!(kind(test(&draft, None)), ErrorKind::PasswordNeeded);
    let wrong = Secret::new("wrong".to_owned());
    assert_eq!(kind(test(&draft, Some(&wrong))), ErrorKind::PasswordWrong);

    let tested = test(&draft, Some(&secret)).unwrap();
    assert_eq!((tested.items, tested.keeps_times), (2, true));
    assert_eq!(tested.trusted, draft.trusted);
    assert_eq!(desk.provider.question(&draft.id), None);
    assert_eq!(desk.nas.connections(), 0);
    assert_eq!(desk.provider.state(&draft.id), Link::Off);
    draft.start = vec!["no".to_owned()];
    assert_eq!(kind(test(&draft, Some(&secret))), ErrorKind::NotFound);
    // A test says what it sees, known or not.
    desk.nas.go_away(Away::NoName);
    assert_eq!(kind(test(&draft, Some(&secret))), ErrorKind::NoHost);
    desk.nas.go_away(Away::NoPort);
    assert_eq!(kind(test(&draft, Some(&secret))), ErrorKind::NotThatService);

    desk.nas.come_back();
    desk.nas.fall_silent(false);
    let cancel = CancelToken::new();
    let (other, draft, secret) = (Arc::clone(&desk.provider), draft.clone(), secret.clone());
    let token = cancel.clone();
    let testing = thread::spawn(move || kind(other.test(&draft, Some(&secret), &token)));
    wait_until("the test waits", || desk.nas.waiting() == 1);
    cancel.cancel();
    assert_eq!(testing.join().unwrap(), ErrorKind::Cancelled);
}

#[test]
fn whoever_shows_a_server_is_told_how_it_is() {
    let desk = Desk::new();
    desk.nas.put("a", "");
    let (tell, told) = mpsc::channel();
    let provider = Arc::downgrade(&desk.provider);
    desk.provider.on_change(Box::new(move |id| {
        // It may ask at once.
        let state = provider.upgrade().unwrap().state(id);
        tell.send((id.clone(), state)).unwrap();
    }));
    desk.list("").unwrap();
    desk.list("").unwrap();
    desk.nas.go_away(Away::NoPort);
    desk.list("").unwrap_err();
    desk.nas.come_back();
    desk.servers.let_pass(SECOND);
    desk.list("").unwrap();
    desk.provider.disconnect(&desk.id);
    let states: Vec<Link> = told.try_iter().map(|(_, state)| state).collect();
    assert!(matches!(states[0], Link::On));
    assert!(matches!(states[1], Link::Lost { .. }));
    assert!(
        matches!(states[states.len() - 2..], [Link::On, Link::Off]),
        "{states:?}"
    );
    assert_eq!(desk.nas.connections(), 0);
}

#[test]
fn a_dead_connection_is_told_of_when_there_is_no_other() {
    let desk = Desk::new();
    desk.nas.put("temp", "x");
    desk.list("").unwrap();
    let (tell, told) = mpsc::channel();
    desk.provider
        .on_change(Box::new(move |_| tell.send(()).unwrap()));
    let dies = || {
        desk.servers.let_pass(20 * SECOND);
        desk.nas.cut();
    };
    dies();
    desk.list("").unwrap();
    assert_eq!(told.try_iter().count(), 0, "another one is there at once");

    dies();
    let cancel = CancelToken::new();
    cancel.cancel();
    {
        // Who cleans up makes none.
        let _working = working(&cancel);
        let deleted = desk.provider.delete_leaf(&desk.at("temp"));
        assert_eq!(kind(deleted), ErrorKind::Cancelled);
    }
    assert!(!desk.provider.is_at_hand(&desk.at("")));
    assert_eq!(desk.provider.state(&desk.id), Link::Off);
    assert_eq!(told.try_iter().count(), 1);
    desk.list("").unwrap();
    assert_eq!(desk.provider.state(&desk.id), Link::On);
}

// Stopping.

type DoIt = fn(&Desk) -> Result<()>;

/// Every call that may wait for a server, by name.
fn calls() -> Vec<(&'static str, DoIt)> {
    vec![
        ("list", |desk| desk.list("").map(drop)),
        ("stat", |desk| desk.provider.stat(&desk.at("a")).map(drop)),
        ("stat_target", |desk| {
            desk.provider.stat_target(&desk.at("a")).map(drop)
        }),
        ("read_link", |desk| {
            desk.provider.read_link(&desk.at("link")).map(drop)
        }),
        ("create_dir", |desk| {
            desk.provider.create_dir(&desk.at("new"))
        }),
        ("create_file", |desk| {
            desk.provider.create_file(&desk.at("file"))
        }),
        ("rename", |desk| {
            desk.rename("a", "z", RenameMode::NoReplace)
        }),
        ("replace", |desk| desk.rename("a", "b", RenameMode::Replace)),
        ("delete", |desk| {
            let deleted = desk.provider.delete(&desk.at("a"), DeleteMode::Permanent);
            deleted.map(drop)
        }),
        ("delete_leaf", |desk| {
            desk.provider.delete_leaf(&desk.at("a"))
        }),
        ("remove_dir", |desk| {
            desk.provider.remove_dir(&desk.at("folder"))
        }),
        ("open_read", |desk| desk.get("a").map(drop)),
        ("open_write", |desk| desk.put("new", b"x")),
        ("open_resumed", |desk| {
            desk.provider.open_resumed(&desk.at("a"), 0).map(drop)
        }),
        ("set_metadata", |desk| {
            let mut patch = MetadataPatch::default();
            patch.modified = Some(UNIX_EPOCH + SECOND);
            desk.provider.set_metadata(&desk.at("a"), &patch)
        }),
        ("space", |desk| desk.provider.space(&desk.at("a")).map(drop)),
        ("unlock", |desk| {
            desk.provider
                .unlock(&desk.at("a"), &Password::new(PASSWORD))
        }),
    ]
}

#[test]
fn a_cancel_ends_every_call_that_waits() {
    for (name, call) in calls() {
        for is_connected in [false, true] {
            let desk = Arc::new(Desk::new());
            for path in ["a", "b"] {
                desk.nas.put(path, "x");
            }
            desk.nas.put_folder("folder");
            desk.nas.put_link("link", "a");
            if is_connected {
                desk.list("").unwrap();
            }
            desk.nas.fall_silent(false);
            let cancel = CancelToken::new();
            let (tell, told) = mpsc::channel();
            let (other, token) = (Arc::clone(&desk), cancel.clone());
            let caller = thread::spawn(move || {
                let _working = working(&token);
                tell.send(kind(call(&other))).unwrap();
            });
            // What begins only after the cancel is there to clean up, and has a time of its own.
            wait_until(name, || desk.nas.waiting() == 1);
            assert!(told.try_recv().is_err(), "{name}");
            cancel.cancel();
            let ended = told.recv_timeout(20 * SECOND);
            assert_eq!(ended, Ok(ErrorKind::Cancelled), "{name}");
            caller.join().unwrap();
            // Who cancelled it says nothing of the server.
            desk.nas.speak_again();
            desk.list("").unwrap();
        }
    }
}

#[test]
fn a_cancel_ends_what_waits_in_the_middle_of_a_file() {
    let desk = Arc::new(Desk::with_connections(1));
    desk.nas.put("a", bytes(500_000));
    for writes in [false, true] {
        let cancel = CancelToken::new();
        let (other, token) = (Arc::clone(&desk), cancel.clone());
        let caller = thread::spawn(move || {
            let _working = working(&token);
            let (provider, nas) = (&other.provider, &other.nas);
            let mut piece = [0; 1_000];
            if writes {
                let writer = provider.open_write(&other.at("b"), WriteMode::CreateNew);
                let mut writer = writer.unwrap();
                nas.fall_silent(false);
                writer.write_all(&piece).unwrap_err()
            } else {
                let mut reader = provider.open_read(&other.at("a")).unwrap();
                reader.read_exact(&mut piece).unwrap();
                nas.fall_silent(false);
                reader.read_exact(&mut piece).unwrap_err()
            }
        });
        // Somebody else waits for the connection, and is cancelled too.
        let waits = CancelToken::new();
        wait_until("the first one waits", || desk.nas.waiting() == 1);
        let before = desk.shelf.looked_up();
        let (other, token) = (Arc::clone(&desk), waits.clone());
        let waiter = thread::spawn(move || {
            let _working = working(&token);
            kind(other.list(""))
        });
        wait_until("the second one waits", || desk.shelf.looked_up() > before);
        waits.cancel();
        assert_eq!(waiter.join().unwrap(), ErrorKind::Cancelled);
        cancel.cancel();
        let error = caller.join().unwrap();
        let inner = error.get_ref().and_then(|error| error.downcast_ref());
        assert!(matches!(inner, Some(Error::Cancelled)), "{error:?}");
        desk.nas.speak_again();
    }
}

#[test]
fn what_is_cleaned_up_after_a_cancel_connects_to_nothing() {
    let desk = Desk::new();
    desk.nas.put("temp", "x");
    desk.nas.put("temp2", "x");
    let cancel = CancelToken::new();
    cancel.cancel();
    let _working = working(&cancel);
    let delete = |path: &str| desk.provider.delete_leaf(&desk.at(path));
    assert_eq!(kind(delete("temp")), ErrorKind::Cancelled);
    assert_eq!(desk.nas.tries(), 0);
    {
        let _working = working(&CancelToken::new());
        desk.list("").unwrap();
    }
    // On a connection that is there it goes.
    delete("temp").unwrap();
    assert!(!desk.nas.is_there("temp"));
    // But not for long, and not once more when that was too long.
    desk.nas.fall_silent(true);
    assert_eq!(kind(delete("temp2")), ErrorKind::Cancelled);
    desk.nas.speak_again();
    {
        let _working = working(&CancelToken::new());
        desk.list("").unwrap();
    }
    assert_eq!(kind(delete("temp2")), ErrorKind::Cancelled);
    assert!(desk.nas.is_there("temp2"));
}

#[test]
fn a_dripping_server_is_given_up() {
    let desk = Desk::new();
    desk.nas.put("a", bytes(5_000));
    for number in 0..100 {
        desk.nas.put(&format!("many/{number}"), "");
    }
    desk.nas.take_up(Habit::Drips);
    assert_eq!(kind(desk.get("a")), ErrorKind::TimedOut);
    assert_eq!(kind(desk.put("b", &bytes(5_000))), ErrorKind::TimedOut);
    assert_eq!(kind(desk.list("many")), ErrorKind::TimedOut);
}

#[test]
fn what_is_written_slowly_gets_there() {
    let desk = Desk::new();
    desk.nas.take_up(Habit::WritesSlowly);
    // All of it takes longer than any answer may, and it goes on all the time.
    let (path, content) = (desk.at("a"), bytes(5 * 4_096));
    let mut writer = desk
        .provider
        .open_write(&path, WriteMode::CreateNew)
        .unwrap();
    writer.write_all(&content).unwrap();
    assert!(writer.checkpoint().unwrap());
    writer.write_all(&content).unwrap();
    writer.finish().unwrap();
    assert!(desk.nas.content("a").unwrap() == content.repeat(2));
}

/// One that stands behind another one gets a file only when that has all of it.
#[test]
fn a_large_file_may_be_taken_in_after_it_has_come() {
    let desk = Arc::new(Desk::with_connections(1));
    desk.nas.put("here/a", "");
    let size = 20 * 1024 * 1024;
    let (came, go) = hold(&desk.nas, "end_of_write");
    let other = Arc::clone(&desk);
    let job = thread::spawn(move || other.put("new", &vec![b'x'; size]));
    came.recv().unwrap();
    // Who waits for the connection meanwhile knows that something goes on.
    let other = Arc::clone(&desk);
    let panel = thread::spawn(move || other.names("here"));
    let has_looked = || {
        let before = desk.shelf.looked_up();
        wait_until("he looks", || {
            panel.is_finished() || desk.shelf.looked_up() > before + 1
        });
    };
    has_looked();
    desk.servers.let_pass(31 * SECOND);
    has_looked();
    // So long that the connection would have been ended, if it was to be.
    thread::sleep(Duration::from_millis(500));
    drop(go);
    job.join().unwrap().unwrap();
    assert_eq!(desk.nas.content("new").unwrap().len(), size);
    assert_eq!(panel.join().unwrap(), ["a"]);
}

#[test]
fn a_silent_server_is_given_up() {
    for (name, call) in calls() {
        let desk = Desk::new();
        for path in ["a", "b"] {
            desk.nas.put(path, "x");
        }
        desk.nas.put_folder("folder");
        desk.nas.put_link("link", "a");
        desk.list("").unwrap();
        desk.nas.fall_silent(true);
        assert_eq!(kind(call(&desk)), ErrorKind::TimedOut, "{name}");
        assert!(!desk.is_mounted(), "{name}");
    }
}

#[test]
fn an_endless_listing_is_given_up() {
    let desk = Desk::new();
    desk.nas.take_up(Habit::ListsForEver);
    desk.nas.take_up(Habit::Drips);
    assert_eq!(kind(desk.list("")), ErrorKind::TimedOut);
    // Or cancelled, by the token of the list alone.
    desk.nas.leave_off(Habit::Drips);
    desk.servers.let_pass(SECOND);
    let cancel = CancelToken::new();
    let ended = desk
        .provider
        .list(&desk.at(""), &cancel.clone(), &mut |_| cancel.cancel());
    assert_eq!(kind(ended), ErrorKind::Cancelled);
}

#[test]
fn the_end_does_not_wait_for_a_silent_server() {
    let desk = Arc::new(Desk::new());
    desk.nas.put("a", bytes(500_000));
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 1_000]).unwrap();
    desk.nas.fall_silent(false);
    let other = Arc::clone(&desk);
    let waiting = thread::spawn(move || kind(other.list("")));
    wait_until("it waits", || desk.nas.waiting() == 1);
    let (tell, told) = mpsc::channel();
    let other = Arc::clone(&desk);
    thread::spawn(move || {
        other.provider.end();
        tell.send(()).unwrap();
    });
    told.recv_timeout(20 * SECOND).unwrap();
    assert_eq!(waiting.join().unwrap(), ErrorKind::Cancelled);
    // Nothing connects after that.
    let tries = desk.nas.tries();
    desk.nas.speak_again();
    assert_eq!(kind(desk.list("")), ErrorKind::Cancelled);
    assert!(reader.read(&mut [0; 1_000]).is_err());
    assert_eq!(desk.nas.tries(), tries);
    drop(reader);
    assert_eq!(desk.nas.connections(), 0);
    wait_until("nothing is left", || !desk.provider.is_at_work());
}

// What is told.

#[test]
fn no_error_says_what_the_server_wrote() {
    use std::fmt::Write as _;

    type Make = fn(&Desk);
    let makes: [Make; 9] = [
        |desk| desk.nas.cut(),
        |desk| desk.nas.go_away(Away::NoPort),
        |desk| desk.nas.go_away(Away::NoName),
        |desk| desk.nas.set_room(0),
        |desk| {
            desk.nas.cut();
            desk.nas.set_password("x");
        },
        |desk| {
            for path in ["a", "b", "folder", "link"] {
                desk.nas.take(path);
            }
        },
        |desk| desk.nas.take_up(Habit::GivesNoReasons),
        |desk| {
            for name in ["new", "file", "z"] {
                desk.nas.refuse_name(name);
                desk.nas.put(name, "");
            }
        },
        |desk| {
            desk.nas.take_up(Habit::BreaksOff);
            desk.nas.take_up(Habit::LosesTheLastByte);
        },
    ];
    let mut errors = 0;
    for make in makes {
        for (name, call) in calls() {
            let desk = Desk::new();
            for path in ["a", "b"] {
                desk.nas.put(path, "x");
            }
            desk.nas.put_folder("folder");
            desk.nas.put_link("link", "a");
            desk.list("").unwrap();
            make(&desk);
            let Err(error) = call(&desk) else {
                continue;
            };
            errors += 1;
            let mut told = format!("{error} {error:?} {error:#?}");
            let mut source = std::error::Error::source(&error);
            while let Some(inner) = source {
                write!(told, "{inner} {inner:?}").unwrap();
                source = inner.source();
            }
            for word in [ITS_WORDS, "secret", "nas", "teacher", PASSWORD] {
                assert!(!told.contains(word), "{name}: {told}");
            }
        }
    }
    assert!(errors > 60, "{errors}");
    let desk = Desk::new();
    let shown = format!("{:?} {:?}", desk.provider, desk.shelf);
    for word in ["nas", "teacher", PASSWORD] {
        assert!(!shown.contains(word), "{shown}");
    }
}

#[test]
fn a_file_of_a_public_address_gets_the_mark() {
    let marks = rf_platform_marks();
    for (address, is_public) in [
        ("192.168.0.10", false),
        ("::1", false),
        ("203.0.113.9", true),
        ("::ffff:8.8.8.8", true),
    ] {
        let desk = Desk::new();
        desk.nas.put("a", "x");
        desk.nas.set_address(address.parse::<IpAddr>().unwrap());
        desk.list("").unwrap();
        let extras = desk.provider.extras(&desk.at("a"));
        assert_eq!(extras.origin.is_some(), is_public && marks, "{address}");
        assert_eq!(extras.mode, None);
    }
}

/// Whether the system marks what comes from the internet.
fn rf_platform_marks() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

#[test]
fn a_server_copies_by_itself_where_it_can() {
    let desk = Desk::new();
    desk.nas.put("a", bytes(1_000));
    let copy = |to: &str| {
        let (from, to) = (desk.at("a"), desk.at(to));
        desk.provider
            .copy_on_server(&from, &to, &mut |_| std::ops::ControlFlow::Continue(()))
    };
    assert_eq!(copy("b").unwrap(), Shortcut::NotHere);
    assert!(!desk.nas.is_there("b"));
    desk.nas.take_up(Habit::Copies);
    // That is asked for once for each connection.
    desk.provider.disconnect(&desk.id);
    assert_eq!(copy("b").unwrap(), Shortcut::Taken(1_000));
    assert!(desk.nas.content("b").unwrap() == bytes(1_000));
    desk.nas.put("c", "c");
    assert_eq!(kind(copy("c")), ErrorKind::AlreadyExists);
    assert_eq!(desk.nas.content("c").unwrap(), b"c");
    desk.nas.take_up(Habit::LosesTheLastByte);
    assert_eq!(kind(copy("d")), ErrorKind::Disconnected);
}

#[test]
fn times_are_put_on_where_the_server_keeps_them() {
    let desk = Desk::new();
    desk.nas.put("a", "x");
    let time = UNIX_EPOCH + 1_234_567 * SECOND;
    let mut patch = MetadataPatch::default();
    patch.modified = Some(time);
    let put = || desk.provider.set_metadata(&desk.at("a"), &patch);
    put().unwrap();
    assert_eq!(desk.nas.modified("a"), Some(time));
    desk.nas.take_up(Habit::KeepsNoTimes);
    desk.nas.put("a", "x");
    // No word of it for each file.
    put().unwrap();
    assert_ne!(desk.nas.modified("a"), Some(time));
    desk.provider
        .set_metadata(&desk.at("a"), &MetadataPatch::default())
        .unwrap();
    desk.provider
        .put_extras(&desk.at("a"), &rf_vfs::Extras::default())
        .unwrap();
}

#[test]
fn only_files_are_read() {
    let desk = Desk::new();
    desk.nas.put("a/b", "x");
    desk.nas.put_link("link", "a/b");
    desk.nas.put_link("loop", "loop");
    assert_eq!(desk.get("link").unwrap(), b"x");
    assert!(desk.provider.open_read(&desk.at("a")).is_err());
    assert_eq!(kind(desk.get("no")), ErrorKind::NotFound);
    assert!(desk.get("loop").is_err());
    let listed = desk.list("a/b");
    assert_eq!(kind(listed), ErrorKind::NotADirectory);
    assert_eq!(kind(desk.list("no")), ErrorKind::NotFound);
}

#[test]
fn what_every_provider_does_this_one_does() {
    use rf_vfs::testkit as check;

    for habits in [
        &[][..],
        &[Habit::GivesNoReasons, Habit::ReplacesNothing],
        &[Habit::ReplacesAnything, Habit::SaysUtf8],
    ] {
        for most in 1..=3 {
            let desk = Desk::with_connections(most);
            for habit in habits {
                desk.nas.take_up(*habit);
            }
            let folder = |name: &str| {
                desk.nas.put_folder(name);
                desk.at(name)
            };
            let provider: &dyn Provider = &*desk.provider;
            check::check_create_and_stat(provider, &folder("create"));
            if habits.is_empty() {
                // Thousands of files, which is slow where each is looked for in a list.
                check::check_list_batches(provider, &folder("list"));
            }
            check::check_list_cancel(provider, &folder("cancel"));
            check::check_rename(provider, &folder("rename"));
            check::check_read_write(provider, &folder("read"));
            check::check_delete_permanent(provider, &folder("delete"));
            check::check_remove_dir(provider, &folder("remove"));
            check::check_unicode_names(provider, &folder("names"));
        }
    }
}

#[test]
fn names_can_be_told_for_good() {
    let desk = Desk::new();
    desk.nas.put_name("", b"\xB1\xB9\xBE\xEE");
    desk.shelf
        .edit(&desk.id, |profile| profile.names = Names::Utf8);
    let shown = desk.names("");
    assert!(shown[0].contains('\u{FFFD}'));
    let deleted = desk
        .provider
        .delete(&desk.at(&shown[0]), DeleteMode::Permanent);
    assert_eq!(kind(deleted), ErrorKind::InvalidPath);
    assert_eq!(desk.nas.names("").len(), 1);
    desk.shelf
        .edit(&desk.id, |profile| profile.names = Names::Cp949);
    assert_eq!(desk.names(""), ["국어"]);
}

#[test]
fn nothing_goes_wrong_when_many_use_one_server() {
    for most in 1..=3 {
        let desk = Arc::new(Desk::with_connections(most));
        for name in 0..4 {
            desk.nas.put(&format!("from/{name}"), bytes(70_000 * name));
            desk.nas.put_folder(&format!("to{name}"));
        }
        let users: Vec<_> = (0..4)
            .map(|user| {
                let desk = Arc::clone(&desk);
                thread::spawn(move || {
                    for round in 0..10 {
                        let content = desk.get(&format!("from/{user}")).unwrap();
                        assert!(content == bytes(70_000 * user));
                        let to = format!("to{user}/{round}");
                        desk.put(&to, &content).unwrap();
                        desk.list(&format!("to{user}")).unwrap();
                        desk.rename(&to, &format!("to{user}/x"), RenameMode::Replace)
                            .unwrap();
                    }
                })
            })
            .collect();
        for user in users {
            user.join().unwrap();
        }
        for user in 0..4 {
            assert_eq!(desk.nas.names(&format!("to{user}")), ["x"]);
            assert!(desk.nas.content(&format!("to{user}/x")).unwrap() == bytes(70_000 * user));
        }
        assert!(desk.nas.most_connections() <= most.min(3));
    }
}
