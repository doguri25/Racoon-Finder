//! `WebDAV` on a server that is none: what goes over the line, and what comes of the answers. The network is
//! this computer's own, and the only servers are those of the tests.

#![cfg(feature = "dav")]

#[allow(dead_code, reason = "what measures uses more of it")]
#[path = "common/httpd.rs"]
mod httpd;

use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use httpd::{Asked, FREE, Habit, Httpd, LOGIN, Shape};
use rf_core::{Entry, EntryKind, Error, ErrorKind, Result, Scheme, Secret, VPath};
use rf_remote::profile::{Login, Print, ProfileId, Service};
use rf_remote::provider::{Link, Question, RemoteProvider};
use rf_remote::testkit::{PASSWORD, Shelf, profile_of};
use rf_vfs::{
    CancelToken, DeleteMode, Password, Provider, RenameMode, Shortcut, WriteMode, working,
};
use sha2::{Digest, Sha256};

const SHAPES: [Shape; 3] = [Shape::Nextcloud, Shape::Apache, Shape::Iis];

/// A name with all that means something in an address, in XML or in a name of this computer's.
const NAME: &str = "중간 고사 & <1>#?%20;+[a]@=\u{1F4DA}.hwp";

/// A provider with one server.
struct Desk {
    nas: Httpd,
    shelf: Arc<Shelf>,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

impl Desk {
    fn new(shape: Shape) -> Desk {
        Desk::at_door(Httpd::new(shape), false)
    }

    /// One in front of `nas`.
    fn at_door(nas: Httpd, tls: bool) -> Desk {
        let shelf = Arc::new(Shelf::default());
        let mut profile = profile_of("127.0.0.1");
        profile.service = Service::Dav { tls };
        profile.port = nas.port;
        profile.plain_agreed = true;
        shelf.save(&profile, Some(PASSWORD));
        Desk {
            nas,
            provider: RemoteProvider::new(Arc::clone(&shelf) as _),
            shelf,
            id: profile.id,
        }
    }

    /// One whose certificate was agreed to, if it has one.
    fn known(tls: bool) -> Desk {
        if !tls {
            return Desk::new(Shape::Apache);
        }
        let desk = Desk::at_door(Httpd::with_tls(Shape::Apache, false), true);
        let [nas, _] = httpd::certificates().map(|it| Print(Sha256::digest(&it).into()));
        desk.shelf
            .edit(&desk.id, |profile| profile.trusted = Some(nas));
        desk
    }

    fn with(habit: Habit) -> Desk {
        let desk = Desk::new(Shape::Apache);
        desk.nas.has(habit);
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
        all.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(all)
    }

    fn names(&self, dir: &str) -> Vec<String> {
        let entries = self.list(dir).unwrap();
        let name = |entry: Entry| entry.name.into_string().unwrap();
        entries.into_iter().map(name).collect()
    }

    fn stat(&self, path: &str) -> Result<Entry> {
        self.provider.stat(&self.at(path))
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        let path = self.at(path);
        let mut content = Vec::new();
        let mut reader = self.provider.open_read(&path)?;
        let read = reader.read_to_end(&mut content);
        read.map_err(|error| Error::io("read", path, error))?;
        Ok(content)
    }

    fn put(&self, path: &str, content: &[u8], len: Option<u64>) -> Result<()> {
        let path = self.at(path);
        let mut writer = match len {
            Some(len) => self
                .provider
                .open_write_sized(&path, WriteMode::CreateNew, len)?,
            None => self.provider.open_write(&path, WriteMode::CreateNew)?,
        };
        let written = writer.write_all(content);
        written.map_err(|error| Error::io("write", path, error))?;
        writer.finish()
    }

    fn rename(&self, from: &str, to: &str, mode: RenameMode) -> Result<()> {
        self.provider.rename(&self.at(from), &self.at(to), mode)
    }

    fn copy(&self, from: &str, to: &str) -> Result<Shortcut> {
        self.provider
            .copy_on_server(&self.at(from), &self.at(to), &mut |_| {
                std::ops::ControlFlow::Continue(())
            })
    }

    fn unlock(&self, password: &str) -> Result<()> {
        self.provider.unlock(&self.at(""), &Password::new(password))
    }
}

fn kind<T>(result: Result<T>) -> ErrorKind {
    match result {
        Ok(_) => panic!("it worked"),
        Err(error) => error.kind(),
    }
}

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|at| u8::try_from(at % 251).unwrap()).collect()
}

/// A whole answer with what is told of the folder `/` and, in front of its end, `more`.
fn told(more: &str) -> Vec<u8> {
    let body = format!(
        "<multistatus xmlns=\"DAV:\"><response><href>/</href><propstat><prop><resourcetype>\
         <collection/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>\
         {more}</multistatus>"
    );
    answer("207 Multi-Status", "", &body)
}

fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    let len = body.len();
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {len}\r\n\r\n{body}").into_bytes()
}

/// Has lists answered with `raw` from now on.
fn lists_as(nas: &Httpd, raw: Vec<u8>) {
    nas.on_asked(move |asked| (asked.header("depth") == Some("1")).then(|| raw.clone()));
}

#[test]
fn every_shape_of_answer_is_read() {
    for shape in SHAPES {
        let desk = Desk::new(shape);
        desk.nas.put(&format!("lessons/{NAME}"), bytes(5_000));
        desk.nas.put_folder("lessons/a b");
        desk.nas.put("lessons/a b/deeper", "");
        desk.nas.put("beside", "");

        let entries = desk.list("lessons").unwrap();
        let (folder, file) = (&entries[0], &entries[1]);
        assert_eq!(entries.len(), 2, "{shape:?}: {entries:?}");
        assert_eq!(folder.name, OsStr::new("a b"));
        assert_eq!(folder.kind, EntryKind::Dir);
        assert_eq!(file.name, OsStr::new(NAME));
        assert_eq!((file.kind, file.size), (EntryKind::File, 5_000));
        let changed = UNIX_EPOCH + Duration::from_secs(884_597_156);
        assert_eq!(file.modified, Some(changed));
        assert_eq!(desk.provider.left_out(&desk.at("lessons")), 0);

        let path = format!("lessons/{NAME}");
        assert_eq!(desk.stat(&path).unwrap(), *file, "{shape:?}");
        assert_eq!(desk.stat("lessons/a b").unwrap().kind, EntryKind::Dir);
        assert_eq!(kind(desk.stat("lessons/c")), ErrorKind::NotFound);
        assert_eq!(kind(desk.list("lessons/c")), ErrorKind::NotFound);
        assert_eq!(kind(desk.list(&path)), ErrorKind::NotADirectory);
        assert_eq!(desk.get(&path).unwrap(), bytes(5_000));
        assert_eq!(desk.names(""), ["beside", "lessons"]);
        let room = desk.provider.space(&desk.at("lessons")).unwrap().unwrap();
        assert_eq!((room.available, room.total), (FREE, FREE + 70));
    }
}

#[test]
fn what_is_done_is_done_there() {
    for shape in SHAPES {
        let desk = Desk::new(shape);
        desk.provider.create_dir(&desk.at("a b")).unwrap();
        let again = desk.provider.create_dir(&desk.at("a b"));
        assert_eq!(kind(again), ErrorKind::AlreadyExists);
        let nowhere = desk.provider.create_dir(&desk.at("c/d"));
        assert_eq!(kind(nowhere), ErrorKind::NotFound);

        let path = format!("a b/{NAME}");
        desk.put(&path, b"one", Some(3)).unwrap();
        assert_eq!(desk.nas.get(&path).unwrap(), b"one");
        let again = desk.put(&path, b"two", Some(3));
        assert_eq!(kind(again), ErrorKind::AlreadyExists);

        let other = format!("{NAME} 2");
        desk.rename(&path, &other, RenameMode::NoReplace).unwrap();
        assert_eq!(desk.nas.paths(), ["a b/", &other]);
        let copied =
            desk.provider
                .copy_on_server(&desk.at(&other), &desk.at("a b/copy"), &mut |_| {
                    std::ops::ControlFlow::Continue(())
                });
        assert!(matches!(copied, Ok(Shortcut::Taken(3))), "{copied:?}");
        desk.rename("a b", "c & d", RenameMode::NoReplace).unwrap();
        assert_eq!(desk.nas.paths(), ["c & d/", "c & d/copy", &other]);

        // What is in a folder is never taken along unasked: the server would.
        let full = desk.provider.remove_dir(&desk.at("c & d"));
        assert_eq!(kind(full), ErrorKind::DirectoryNotEmpty);
        let leaf = desk.provider.delete_leaf(&desk.at("c & d"));
        assert_eq!(kind(leaf), ErrorKind::IsADirectory);
        assert_eq!(desk.nas.paths().len(), 3);
        let mode = DeleteMode::Permanent;
        desk.provider.delete(&desk.at("c & d"), mode).unwrap();
        desk.provider.delete(&desk.at(&other), mode).unwrap();
        assert_eq!(desk.nas.paths(), [""; 0]);
    }
}

/// The password goes with everything, and is asked for only where somebody wants it.
#[test]
fn only_who_has_the_password_gets_in() {
    let desk = Desk::new(Shape::Nextcloud);
    desk.nas.put("a", "x");
    assert_eq!(desk.names(""), ["a"]);
    let all = desk.nas.asked();
    let is_known = |asked: &Asked| asked.header("authorization") == Some(LOGIN);
    assert!(all.iter().all(is_known), "{all:?}");

    for (password, comes_to) in [
        (Some("guess"), ErrorKind::PasswordWrong),
        (None, ErrorKind::PasswordNeeded),
    ] {
        let desk = Desk::new(Shape::Nextcloud);
        let profile = desk.shelf_profile();
        desk.shelf.save(&profile, password);
        assert_eq!(kind(desk.list("")), comes_to);
    }
    // A guest sends none, and hears when that is not enough.
    let desk = Desk::new(Shape::Nextcloud);
    desk.shelf
        .edit(&desk.id, |profile| profile.login = Login::Guest);
    assert_eq!(kind(desk.list("")), ErrorKind::PasswordNeeded);
    let desk = Desk::with(Habit::AsksNobody);
    desk.shelf
        .edit(&desk.id, |profile| profile.login = Login::Guest);
    assert_eq!(desk.list("").unwrap(), []);
    let all = desk.nas.asked();
    assert!(
        all.iter()
            .all(|asked| asked.header("authorization").is_none())
    );
}

/// How often `method` was asked for since somebody last wanted to know.
fn count(nas: &Httpd, method: &str) -> usize {
    nas.methods().iter().filter(|it| *it == method).count()
}

/// Some servers have one answer for who is not known and for who may not have it.
#[test]
fn what_is_not_for_this_person_is_no_wrong_password() {
    let desk = Desk::with(Habit::KeepsAFolder);
    desk.nas.put("private/a", "x");
    desk.nas.put("b", "b");
    for _ in 0..3 {
        assert_eq!(kind(desk.list("private")), ErrorKind::PermissionDenied);
        assert_eq!(
            kind(desk.put("private/c", b"c", Some(1))),
            ErrorKind::PermissionDenied
        );
        let moved = desk.rename("b", "private/b", RenameMode::NoReplace);
        assert_eq!(kind(moved), ErrorKind::PermissionDenied);
        assert_eq!(desk.names(""), ["b", "private"]);
    }
    assert!(desk.nas.connections() <= 2, "{}", desk.nas.connections());
    // One that is offered first.
    let put = desk.put("private/c", &bytes(3_000_000), Some(3_000_000));
    assert_eq!(kind(put), ErrorKind::PermissionDenied);

    // A server that lets everybody read has shown that it knows somebody once it lets him change something.
    let desk = Desk::with(Habit::KeepsAFolder);
    desk.nas.has(Habit::AsksForChanges);
    desk.nas.put("private/a", "x");
    desk.provider.create_dir(&desk.at("b")).unwrap();
    let made = desk.provider.create_dir(&desk.at("private/b"));
    assert_eq!(kind(made), ErrorKind::PermissionDenied);
    assert_eq!(desk.names(""), ["b", "private"]);

    // A password that somebody has changed meanwhile is wrong all the same.
    let desk = Desk::with(Habit::KeepsAFolder);
    desk.nas.put("private/a", "x");
    assert_eq!(kind(desk.list("private")), ErrorKind::PermissionDenied);
    desk.nas.on_asked(|_| {
        let offers = "WWW-Authenticate: Basic realm=\"things\"\r\n";
        Some(answer("401 Unauthorized", offers, ""))
    });
    assert_eq!(kind(desk.list("private")), ErrorKind::PasswordWrong);
}

/// Where everybody may read, a wrong password shows only when something is changed.
#[test]
fn a_wrong_password_is_sent_with_one_change() {
    let desk = Desk::with(Habit::AsksForChanges);
    let content = bytes(3_000_000);
    desk.nas.put("a", content.clone());
    desk.shelf.save(&desk.shelf_profile(), Some("guess"));
    assert_eq!(desk.names(""), ["a"]);
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    let mut read = vec![0; 1_000];
    reader.read_exact(&mut read).unwrap();
    for number in 0..20 {
        let put = desk.put(&format!("new {number}"), b"new", Some(3));
        assert_eq!(kind(put), ErrorKind::PasswordWrong);
    }
    assert_eq!(count(&desk.nas, "PUT"), 1);
    assert!(!desk.provider.is_at_hand(&desk.at("")));
    // What was under way when it showed comes to its end. Nothing else is done with that password.
    reader.read_to_end(&mut read).unwrap();
    assert!(read == content);
    assert_eq!(kind(desk.list("")), ErrorKind::PasswordWrong);
    assert_eq!(desk.nas.asked().len(), 0);

    // Nor is another one that is typed.
    desk.unlock("another").unwrap();
    for _ in 0..3 {
        let made = desk.provider.create_dir(&desk.at("b"));
        assert_eq!(kind(made), ErrorKind::PasswordWrong);
    }
    assert_eq!(count(&desk.nas, "MKCOL"), 1);
    desk.unlock(PASSWORD).unwrap();
    for number in 0..5 {
        let path = format!("new {number}");
        desk.put(&path, b"new", Some(3)).unwrap();
        assert_eq!(desk.get(&path).unwrap(), b"new");
    }

    // A guest has none that could be wrong.
    let desk = Desk::with(Habit::AsksForChanges);
    desk.nas.put("a", "x");
    desk.shelf
        .edit(&desk.id, |profile| profile.login = Login::Guest);
    let put = desk.put("b", b"new", Some(3));
    assert_eq!(kind(put), ErrorKind::PermissionDenied);
    assert_eq!(desk.names(""), ["a"]);
}

/// What is above the folder that a connection begins with is often no folder at all.
#[test]
fn only_the_first_folder_is_asked_who_is_there() {
    for (status, headers) in [
        ("302 Found", "Location: /login\r\n"),
        ("200 OK", ""),
        ("500 Internal Server Error", ""),
        (
            "401 Unauthorized",
            "WWW-Authenticate: Basic realm=\"things\"\r\n",
        ),
    ] {
        let desk = Desk::new(Shape::Apache);
        desk.nas.put("dav/a", "x");
        desk.nas.on_asked(move |asked| {
            let is_top = asked.target == "/";
            is_top.then(|| answer(status, headers, "Sign in"))
        });
        let mut profile = desk.shelf_profile();
        profile.start = vec!["dav".into()];
        desk.shelf.save(&profile, None);
        assert_eq!(kind(desk.list("dav")), ErrorKind::PasswordNeeded);
        assert_eq!(kind(desk.unlock("guess")), ErrorKind::PasswordWrong);
        desk.unlock(PASSWORD)
            .unwrap_or_else(|error| panic!("{status}: {error}"));
        assert_eq!(desk.names("dav"), ["a"], "{status}");
        let mount = desk.provider.mount(&desk.at("dav")).unwrap();
        assert!(desk.provider.is_mounted(&mount), "{status}");
    }
}

#[test]
fn what_is_no_such_server_is_told_apart() {
    for habit in [Habit::OnlyDigest, Habit::HasNoFolders] {
        let desk = Desk::with(habit);
        assert_eq!(kind(desk.list("")), ErrorKind::NotThatService, "{habit:?}");
    }
    for raw in [
        &b"SSH-2.0-OpenSSH_9.9\r\n"[..],
        b"220 ready\r\n",
        b"\x15\x03\x01\x00\x02\x02\x0a",
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi",
        b"HTTP/1.1 302 Found\r\nLocation: /login\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 207 Multi-Status\r\nContent-Length: 6\r\n\r\n<html>",
    ] {
        let desk = Desk::new(Shape::Apache);
        desk.nas.on_asked(move |_| Some(raw.to_vec()));
        let came = desk.list("").map_err(|error| error.kind());
        let wanted = Err(ErrorKind::NotThatService);
        assert_eq!(came, wanted, "{}", raw.escape_ascii());
    }
    // One that is only out of order is not taken for another.
    let desk = Desk::new(Shape::Apache);
    desk.nas
        .on_asked(|_| Some(answer("503 Service Unavailable", "", "")));
    assert_eq!(kind(desk.list("")), ErrorKind::Disconnected);
}

/// A folder that is gone is no reason not to let somebody in.
#[test]
fn a_first_folder_that_is_gone_is_no_closed_door() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", "x");
    desk.shelf
        .edit(&desk.id, |profile| profile.start = vec!["gone".into()]);
    assert_eq!(kind(desk.list("gone")), ErrorKind::NotFound);
    assert_eq!(desk.names(""), ["a"]);
}

#[test]
fn plain_http_is_asked_about_first() {
    let desk = Desk::new(Shape::Apache);
    desk.shelf
        .edit(&desk.id, |profile| profile.plain_agreed = false);
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(desk.provider.question(&desk.id), Some(Question::Plain));
    assert_eq!(desk.nas.connections(), 0);

    desk.shelf
        .edit(&desk.id, |profile| profile.plain_agreed = true);
    assert_eq!(desk.list("").unwrap(), []);
    assert_eq!(desk.provider.question(&desk.id), None);
}

/// Some servers say that all went well when a file comes in pieces without its length, and keep nothing.
#[test]
fn an_upload_says_its_length() {
    let desk = Desk::with(Habit::EmptiesChunks);
    for (name, len) in [("empty", 0), ("small", 5_000), ("large", 3_000_000)] {
        for is_told in [true, false] {
            let (path, content) = (format!("{name} {is_told}"), bytes(len));
            let told = is_told.then_some(len as u64);
            desk.put(&path, &content, told).unwrap();
            assert!(desk.nas.get(&path).unwrap() == content, "{path}");
        }
    }
    let puts: Vec<Asked> = desk
        .nas
        .asked()
        .into_iter()
        .filter(|asked| asked.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 6);
    for put in puts {
        assert_eq!(put.header("content-length"), Some(&*put.sent.to_string()));
        assert_eq!(put.header("transfer-encoding"), None);
        assert_eq!(put.header("if-none-match"), Some("*"));
    }
}

#[test]
fn a_file_that_was_well_received_and_is_not_there_is_lost() {
    let desk = Desk::with(Habit::KeepsNothing);
    let put = desk.put("a", b"one", Some(3));
    assert!(matches!(
        kind(put),
        ErrorKind::NotFound | ErrorKind::Disconnected
    ));
}

/// A part of a file cannot be added to one that is there. Whoever asks is told so, connected or not.
#[test]
fn an_upload_begins_from_the_start() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", bytes(5_000));
    let path = desk.at("a");
    assert_eq!(desk.provider.steps_back(&path), Some(u64::MAX));
    desk.list("").unwrap();
    assert_eq!(desk.provider.steps_back(&path), Some(u64::MAX));
    let resumed = desk.provider.open_resumed(&path, 1_000);
    assert_eq!(kind(resumed), ErrorKind::Unsupported);
    assert_eq!(desk.nas.get("a").unwrap(), bytes(5_000));

    let new = desk.at("b");
    let writer = desk
        .provider
        .open_write_sized(&new, WriteMode::CreateNew, 6);
    let mut writer = writer.unwrap();
    writer.write_all(b"one").unwrap();
    assert!(!writer.checkpoint().unwrap());
    writer.write_all(b"two").unwrap();
    writer.finish().unwrap();
    assert_eq!(desk.nas.get("b").unwrap(), b"onetwo");
}

/// Who gives up, and who gives more or less than was said, leaves no file that looks whole.
#[test]
fn an_upload_that_is_cut_off_is_no_file() {
    let desk = Desk::new(Shape::Apache);
    for (len, sent) in [(3_000_000, 1_000_000), (3_000_000, 0), (9, 5)] {
        let path = desk.at("a");
        let open = || {
            desk.provider
                .open_write_sized(&path, WriteMode::CreateNew, len)
        };
        let mut writer = open().unwrap();
        writer.write_all(&bytes(sent)).unwrap();
        drop(writer);
        let mut writer = open().unwrap();
        writer.write_all(&bytes(sent)).unwrap();
        assert!(writer.finish().is_err());
    }
    // More than it was to be.
    let path = desk.at("a");
    let mut writer = desk
        .provider
        .open_write_sized(&path, WriteMode::CreateNew, 5)
        .unwrap();
    let too_much = writer
        .write_all(b"123456")
        .map_err(|error| Error::io("write", path, error))
        .and_then(|()| writer.finish());
    assert!(too_much.is_err());
    // The server has had the time to do with it what it does.
    desk.put("b", b"x", Some(1)).unwrap();
    assert_eq!(desk.nas.paths(), ["b"]);
}

/// That says nothing of the server: to try the same again after a while is no help.
#[test]
fn a_file_that_changes_on_its_way_is_no_lost_server() {
    let desk = Desk::new(Shape::Apache);
    for (len, sent) in [(9, 5), (5, 9), (3_000_000, 2_000_000), (1, 0)] {
        let put = desk.put("a", &bytes(sent), Some(len));
        assert_eq!(kind(put), ErrorKind::Busy, "{sent} of {len}");
        let state = desk.provider.state(&desk.id);
        assert!(matches!(state, Link::On | Link::Off), "{state:?}");
        // What had begun there is no file, and no beginning of the next one.
        desk.put("b", b"new", Some(3)).unwrap();
        assert_eq!(desk.nas.paths(), ["b"]);
        let mode = DeleteMode::Permanent;
        desk.provider.delete(&desk.at("b"), mode).unwrap();
    }
}

/// What the server will not have is said before it has all gone there.
#[test]
fn a_file_that_is_not_wanted_is_not_sent() {
    for (habit, comes_to) in [
        (Habit::WantsNoFiles, ErrorKind::PermissionDenied),
        (Habit::IsFull, ErrorKind::StorageFull),
    ] {
        for len in [5_000, 50_000_000] {
            let desk = Desk::with(habit);
            let content = bytes(len);
            let put = desk.put("a", &content, Some(len as u64));
            assert_eq!(kind(put), comes_to, "{habit:?} {len}");
            let asked = desk.nas.asked();
            let put = asked.iter().find(|asked| asked.method == "PUT").unwrap();
            assert!(put.sent <= 5_000, "{}", put.sent);
            // And the connection, or another one, goes on.
            assert_eq!(desk.list("").unwrap(), []);
        }
    }
}

/// Before it has all gone there, too. And those that do not know what an offer is get the file all the same.
#[test]
fn a_server_may_answer_whenever_it_likes() {
    for tls in [false, true] {
        let desk = Desk::known(tls);
        desk.nas.has(Habit::AnswersEarly);
        for len in [Some(100_000_000), None] {
            let put = desk.put("a", &vec![7; 100_000_000], len);
            assert_eq!(kind(put), ErrorKind::StorageFull);
            // No more was sent than what was on its way by then.
            let is_put = |asked: &Asked| asked.method == "PUT";
            wait_for(|| desk.nas.asked().into_iter().find(is_put))
                .filter(|asked| asked.sent < 50_000_000)
                .unwrap();
        }
    }
    let content = bytes(3_000_000);
    for habit in [Habit::KnowsNoOffers, Habit::HearsNoOffers] {
        let desk = Desk::with(habit);
        desk.put("a", &content, Some(3_000_000)).unwrap();
        assert!(desk.nas.get("a").unwrap() == content, "{habit:?}");
    }
}

/// A file counts as sent when it was sent, whatever a server says.
#[test]
fn a_file_that_nobody_took_is_not_there() {
    for habit in [Habit::TakesOffersForFiles, Habit::RefusesOffersLate] {
        for len in [Some(3_000_000), None] {
            let desk = Desk::with(habit);
            let begun = Instant::now();
            desk.put("a", &bytes(3_000_000), len).unwrap_err();
            assert!(begun.elapsed() < Duration::from_secs(20), "{habit:?}");
            assert!(desk.nas.get("a").is_none());
        }
    }
}

/// An answer is over where it says so. What follows it is not that of the next request.
#[test]
fn what_follows_an_answer_is_no_answer() {
    let desk = Desk::new(Shape::Apache);
    let made = "HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\nok";
    let refused = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
    let both = format!("{made}{made}");
    desk.nas.on_asked(move |asked| match &*asked.target {
        "/a/" => Some(both.clone().into()),
        "/b/" => Some(refused.into()),
        _ => None,
    });
    desk.provider.create_dir(&desk.at("a")).unwrap();
    let made = desk.provider.create_dir(&desk.at("b"));
    assert_eq!(kind(made), ErrorKind::PermissionDenied);
}

/// "Accepted" means that it may be done one day.
#[test]
fn what_is_only_promised_is_not_done() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", "a");
    desk.nas.on_asked(|asked| {
        let promises = ["MKCOL", "MOVE", "DELETE", "PUT"].contains(&&*asked.method);
        promises.then(|| b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n".to_vec())
    });
    desk.provider.create_dir(&desk.at("b")).unwrap_err();
    desk.rename("a", "b", RenameMode::NoReplace).unwrap_err();
    desk.put("b", b"b", Some(1)).unwrap_err();
    let deleted = desk.provider.delete(&desk.at("a"), DeleteMode::Permanent);
    deleted.unwrap_err();
}

#[test]
fn an_answer_that_says_wait_is_not_the_answer() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.on_asked(|asked| {
        let waits = "HTTP/1.1 102 Processing\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\n";
        let answer = "HTTP/1.1 507 Full\r\nContent-Length: 0\r\n\r\n";
        (asked.method == "MKCOL").then(|| format!("{waits}{answer}").into())
    });
    let made = desk.provider.create_dir(&desk.at("a"));
    assert_eq!(kind(made), ErrorKind::StorageFull);
    assert_eq!(desk.nas.connections(), 1);
}

/// Nobody is told a name or a password who has not shown the certificate that was agreed to.
#[test]
fn a_certificate_that_nobody_knows_is_asked_about() {
    let [nas, other] = httpd::certificates().map(|it| Print(Sha256::digest(&it).into()));
    for shape in SHAPES {
        let desk = Desk::at_door(Httpd::with_tls(shape, false), true);
        desk.nas.put("a", bytes(700_000));
        assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
        let question = desk.provider.question(&desk.id);
        assert_eq!(question, Some(Question::Unverified(nas)));
        assert!(desk.nas.asked().is_empty());

        desk.shelf
            .edit(&desk.id, |profile| profile.trusted = Some(nas));
        assert_eq!(desk.names(""), ["a"]);
        assert_eq!(desk.provider.question(&desk.id), None);
        assert_eq!(desk.get("a").unwrap(), bytes(700_000));
        for (name, len) in [("small", 5_000), ("large", 3_000_000)] {
            desk.put(name, &bytes(len), Some(len as u64)).unwrap();
            assert!(desk.nas.get(name).unwrap() == bytes(len));
        }
        let moved = desk.rename("small", "b", RenameMode::NoReplace);
        moved.unwrap();
        // The address that it is moved to is one of HTTPS.
        let asked = desk.nas.asked();
        let moved = asked.iter().find(|asked| asked.method == "MOVE").unwrap();
        let to = format!("https://127.0.0.1:{}/b", desk.nas.port);
        assert_eq!(moved.header("destination"), Some(&*to));
        // A connection that was closed is made anew in the same way.
        desk.nas.hangs_up();
        thread::sleep(Duration::from_millis(50));
        desk.provider.create_dir(&desk.at("c")).unwrap();
        assert!(desk.nas.connections() <= 7, "{}", desk.nas.connections());
    }

    let desk = Desk::at_door(Httpd::with_tls(Shape::Apache, true), true);
    desk.shelf
        .edit(&desk.id, |profile| profile.trusted = Some(nas));
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    let (was, now) = (nas, other);
    let question = desk.provider.question(&desk.id);
    assert_eq!(question, Some(Question::Changed { was, now }));
    assert!(desk.nas.asked().is_empty());
}

#[test]
fn who_speaks_only_one_of_http_and_https_is_told_apart() {
    let desk = Desk::at_door(Httpd::new(Shape::Apache), true);
    assert_eq!(kind(desk.list("")), ErrorKind::NotThatService);
    let desk = Desk::at_door(Httpd::with_tls(Shape::Apache, false), false);
    assert_eq!(kind(desk.list("")), ErrorKind::NotThatService);
}

/// The button in the window for connections.
#[test]
fn a_connection_can_be_tried_out() {
    let desk = Desk::new(Shape::Nextcloud);
    desk.nas.put("lessons/a", "");
    desk.nas.put_folder("lessons/b");
    let mut profile = desk.shelf_profile();
    profile.start = vec!["lessons".into()];
    assert!(RemoteProvider::services().contains(&profile.service));
    let secret = Secret::new(PASSWORD.to_owned());
    let tried = desk
        .provider
        .test(&profile, Some(&secret), &CancelToken::new())
        .unwrap();
    assert_eq!((tried.items, tried.keeps_times), (2, false));
}

#[test]
fn a_redirect_is_not_followed() {
    let elsewhere = Httpd::new(Shape::Apache);
    elsewhere.put("a", "not mine");
    let to = format!(
        "Location: http://127.0.0.1:{}/a\r\nConnection: close\r\n",
        elsewhere.port
    );
    for status in ["301 Moved", "302 Found", "307 Temporary", "308 Permanent"] {
        let desk = Desk::new(Shape::Apache);
        desk.nas.put("a", "mine");
        assert_eq!(desk.names(""), ["a"]);
        let raw = answer(status, &to, "");
        desk.nas.on_asked(move |_| Some(raw.clone()));
        assert!(desk.stat("a").is_err());
        assert!(desk.list("").is_err());
        assert!(desk.get("a").is_err());
        assert!(desk.put("b", b"x", Some(1)).is_err());
        assert!(desk.rename("a", "b", RenameMode::NoReplace).is_err());

        let raw = answer(status, &to, "");
        let desk = Desk::new(Shape::Apache);
        desk.nas.on_asked(move |_| Some(raw.clone()));
        assert_eq!(kind(desk.list("")), ErrorKind::NotThatService);
    }
    assert_eq!(elsewhere.connections(), 0);
}

/// Folders want a slash at the end, and servers say so in many ways.
#[test]
fn a_folder_is_found_with_and_without_its_slash() {
    for habit in [Habit::SendsToSlash, Habit::WantsSlashes] {
        let desk = Desk::with(habit);
        desk.nas.put("a/b/c", "x");
        assert_eq!(desk.stat("a/b").unwrap().kind, EntryKind::Dir, "{habit:?}");
        assert_eq!(desk.stat("a/b/c").unwrap().kind, EntryKind::File);
        desk.provider.create_dir(&desk.at("a/d")).unwrap();
        desk.rename("a/b", "a/e", RenameMode::NoReplace).unwrap();
        desk.provider.remove_dir(&desk.at("a/d")).unwrap();
        assert_eq!(desk.nas.paths(), ["a/", "a/e/", "a/e/c"], "{habit:?}");
    }
    let desk = Desk::with(Habit::WantsPaths);
    desk.nas.put("a", "x");
    desk.rename("a", "b", RenameMode::NoReplace).unwrap();
    desk.nas.asked();
    desk.rename("b", "c", RenameMode::NoReplace).unwrap();
    assert_eq!(desk.nas.paths(), ["c"]);
    let tries = desk.nas.methods();
    let tries = tries.iter().filter(|method| *method == "MOVE").count();
    assert_eq!(tries, 1, "it is known by now");
}

#[test]
fn an_entity_bomb_is_refused() {
    let desk = Desk::new(Shape::Apache);
    let mut bomb = String::from("<?xml version=\"1.0\"?><!DOCTYPE bomb [<!ENTITY a0 \"ha\">");
    for (number, before) in (1..30).zip(0..) {
        let ten = format!("&a{before};").repeat(10);
        bomb.push_str(&["<!ENTITY a", &number.to_string(), " \"", &ten, "\">"].concat());
    }
    bomb += "]><multistatus xmlns=\"DAV:\"><response><href>/&a29;</href></response></multistatus>";
    lists_as(&desk.nas, answer("207 Multi-Status", "", &bomb));
    assert_eq!(kind(desk.list("")), ErrorKind::Damaged);
}

#[test]
fn an_href_elsewhere_is_left_out() {
    let desk = Desk::new(Shape::Apache);
    let item = |href: &str| {
        format!(
            "<response><href>{href}</href><propstat><prop><resourcetype/></prop>\
             <status>HTTP/1.1 200 OK</status></propstat></response>"
        )
    };
    let all = [
        "/good",
        "http://127.0.0.1/good%20too",
        "http://elsewhere.example.com/a",
        "/a/b",
        "/%2e%2e",
        "/a%2Fb",
        "/a%00b",
        "../b",
    ];
    lists_as(&desk.nas, told(&all.map(item).concat()));
    assert_eq!(desk.names(""), ["good", "good too"]);
    assert_eq!(desk.provider.left_out(&desk.at("")), 6);

    // Of a folder of which nothing is said at all, nobody says that it is empty.
    let others = format!(
        "<multistatus xmlns=\"DAV:\">{}</multistatus>",
        item("/a/b/c")
    );
    lists_as(&desk.nas, answer("207 Multi-Status", "", &others));
    assert_eq!(kind(desk.list("")), ErrorKind::Damaged);
}

/// Who deletes a file that is a folder takes along all that is in it.
#[test]
fn what_nobody_says_the_kind_of_is_no_file() {
    let size = "<getcontentlength>7</getcontentlength>";
    for (href, known, rest, status, is_file) in [
        ("/it", "", "<resourcetype/>", "HTTP/1.1 500 Oops", false),
        ("/it", "", "<resourcetype/>", "fine", false),
        ("/it", "<getetag>\"1\"</getetag>", "", "", false),
        ("/it/", size, "<resourcetype/>", "HTTP/1.1 404 No", false),
        // Some only say of a folder what it is.
        ("/it", size, "<resourcetype/>", "HTTP/1.1 404 No", true),
    ] {
        let desk = Desk::new(Shape::Apache);
        desk.nas.put("it/inner", "x");
        let item = format!(
            "<response><href>{href}</href><propstat><prop>{known}</prop>\
             <status>HTTP/1.1 200 OK</status></propstat><propstat><prop>{rest}</prop>\
             <status>{status}</status></propstat></response>"
        );
        let alone = format!("<multistatus xmlns=\"DAV:\">{item}</multistatus>");
        desk.nas.on_asked(move |asked| {
            let status = "207 Multi-Status";
            match (asked.header("depth")?, &*asked.target) {
                ("1", "/") => Some(told(&item)),
                ("0", "/it") => Some(answer(status, "", &alone)),
                _ => None,
            }
        });
        let listed = desk.list("").unwrap();
        let left_out = desk.provider.left_out(&desk.at(""));
        if is_file {
            assert_eq!((listed[0].kind, listed[0].size), (EntryKind::File, 7));
            assert_eq!(desk.stat("it").unwrap(), listed[0]);
            continue;
        }
        assert_eq!((listed, left_out), (Vec::new(), 1), "{status}");
        assert_eq!(kind(desk.stat("it")), ErrorKind::Damaged);
        let deleted = desk.provider.delete(&desk.at("it"), DeleteMode::Permanent);
        assert_eq!(kind(deleted), ErrorKind::Damaged);
        assert_eq!(count(&desk.nas, "DELETE"), 0);
        assert_eq!(desk.nas.paths(), ["it/", "it/inner"]);
    }
}

#[test]
fn broken_xml_does_no_harm() {
    let item = "<response><href>/b</href></response>";
    for xml in [
        String::new(),
        "<".into(),
        "<html></html>".into(),
        format!("<multistatus xmlns=\"DAV:\">{item}<oops></multistatus>"),
        format!("<multistatus xmlns=\"DAV:\">{item}"),
        "<a>".repeat(100_000),
        format!("<multistatus xmlns=\"DAV:\">{}", "b".repeat(1_000_000)),
        "\0\u{1}\u{2}".repeat(1_000),
    ] {
        // Each time another one: who has lost a server leaves it alone for a while.
        let desk = Desk::new(Shape::Apache);
        desk.nas.put("a", "x");
        assert_eq!(desk.names(""), ["a"]);
        let short: String = xml.chars().take(80).collect();
        lists_as(&desk.nas, answer("207 Multi-Status", "", &xml));
        let error = kind(desk.list(""));
        assert!(
            matches!(error, ErrorKind::Damaged | ErrorKind::Disconnected),
            "{short}: {error:?}"
        );
        if error == ErrorKind::Damaged {
            desk.nas.on_asked(|_| None);
            assert_eq!(desk.names(""), ["a"]);
        }
    }
}

/// What has no length is no reason to read it without end.
#[test]
fn what_a_server_says_of_an_error_is_not_read_to_its_end() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", "x");
    let long = answer("404 Not Found", "", &"no ".repeat(3_000_000));
    desk.nas
        .on_asked(move |asked| (asked.target == "/gone").then(|| long.clone()));
    assert_eq!(kind(desk.stat("gone")), ErrorKind::NotFound);
    assert_eq!(desk.names(""), ["a"]);
}

fn read_from(desk: &Desk, path: &str, from: u64) -> Result<Vec<u8>> {
    let path = desk.at(path);
    let mut reader = desk.provider.open_read(&path)?;
    let mut content = Vec::new();
    let read = reader
        .seek(SeekFrom::Start(from))
        .and_then(|_| reader.read_to_end(&mut content));
    read.map_err(|error| Error::io("read", path, error))?;
    Ok(content)
}

#[test]
fn a_server_without_ranges_still_reads_from_the_middle() {
    let content = bytes(700_000);
    for habit in [None, Some(Habit::KnowsNoRanges), Some(Habit::TellsNoLength)] {
        let desk = Desk::new(Shape::Apache);
        desk.nas.put("a", content.clone());
        if let Some(habit) = habit {
            desk.nas.has(habit);
        }
        for from in [0, 1, 300_000, 699_999, 700_000, 700_001] {
            let rest = content.get(from..).unwrap_or_default();
            let read = read_from(&desk, "a", from as u64).unwrap();
            assert!(read == rest, "{habit:?} from {from}");
        }
        let asked = desk.nas.asked();
        let ranges = asked.iter().filter_map(|asked| asked.header("range"));
        let ranges: Vec<&str> = ranges.collect();
        assert_eq!(ranges, ["bytes=1-", "bytes=300000-", "bytes=699999-"]);
    }
    // Another part than the one that was asked for is none of it.
    for range in ["bytes 0-9/700000", "bytes 2-9/700000", "nonsense", ""] {
        let desk = Desk::new(Shape::Apache);
        desk.nas.put("a", content.clone());
        let headers = format!("Content-Range: {range}\r\n");
        let raw = answer("206 Partial Content", &headers, "0123456789");
        desk.nas
            .on_asked(move |asked| (asked.method == "GET").then(|| raw.clone()));
        assert_eq!(
            kind(read_from(&desk, "a", 1)),
            ErrorKind::Damaged,
            "{range}"
        );
    }
}

#[test]
fn a_download_that_breaks_off_is_no_file() {
    for shape in SHAPES {
        let desk = Desk::new(shape);
        desk.nas.put("a", bytes(700_000));
        desk.nas.has(Habit::BreaksOff);
        assert_eq!(kind(desk.get("a")), ErrorKind::Disconnected);
        desk.nas.is_good_again();
        assert_eq!(desk.get("a").unwrap(), bytes(700_000));
    }
    // One that does not say how long it is ends with its connection, and is as long as the list says.
    for tls in [false, true] {
        let desk = Desk::known(tls);
        desk.nas.has(Habit::TellsNoLength);
        desk.nas.put("a", bytes(700_000));
        assert_eq!(desk.get("a").unwrap(), bytes(700_000));
        desk.nas.has(Habit::HangsUp);
        desk.nas.on_asked(|asked| {
            let is_it = asked.method == "GET";
            is_it.then(|| b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhalf of it".to_vec())
        });
        assert_eq!(kind(desk.get("a")), ErrorKind::Disconnected);
    }
}

/// A file may end with its connection, and a connection breaks. Without a length nobody knows which it was.
#[test]
fn what_has_no_length_has_to_have_an_end() {
    let content = bytes(700_000);
    for shape in SHAPES {
        let desk = Desk::new(shape);
        desk.nas.has(Habit::TellsNoSizes);
        desk.nas.has(Habit::TellsNoLength);
        desk.nas.put("a", content.clone());
        desk.nas.put("empty", "");
        assert_eq!(desk.stat("a").unwrap().size, 0);
        assert_eq!(kind(desk.get("a")), ErrorKind::Damaged);
        // What is read from the middle on says where it is in the whole, and where that ends.
        let read = read_from(&desk, "a", 300_000).unwrap();
        assert!(read == content[300_000..], "{}", read.len());
        // The last chunk is called so.
        desk.nas.has(Habit::SendsChunks);
        assert!(desk.get("a").unwrap() == content);
        assert_eq!(desk.get("empty").unwrap(), b"");
        desk.nas.on_asked(|asked| {
            let is_it = asked.method == "GET";
            is_it.then(|| b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhalf of it".to_vec())
        });
        assert_eq!(kind(desk.get("a")), ErrorKind::Damaged);

        // Who wants to read from the end on is told that nobody knows where that is.
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        assert!(reader.seek(SeekFrom::End(-10)).is_err());
    }
    let desk = Desk::with(Habit::TellsNoLength);
    desk.nas.put("empty", "");
    assert_eq!(desk.get("empty").unwrap(), b"");
}

/// A server that tells no size in its lists tells it when it is asked for the file alone.
#[test]
fn a_size_that_is_missing_is_asked_for() {
    let desk = Desk::with(Habit::TellsNoSizes);
    desk.nas.put("a", bytes(5_000));
    assert_eq!(desk.list("").unwrap()[0].size, 0);
    assert_eq!(desk.stat("a").unwrap().size, 5_000);
    desk.put("b", b"one", Some(3)).unwrap();
    assert_eq!(desk.get("a").unwrap(), bytes(5_000));
}

#[test]
fn a_rename_replaces_only_what_it_is_to() {
    for shape in SHAPES {
        let desk = Desk::new(shape);
        desk.nas.put("new", "new");
        desk.nas.put("old", "old");
        desk.nas.put("folder/c", "x");
        let keeps = desk.rename("new", "old", RenameMode::NoReplace);
        assert_eq!(kind(keeps), ErrorKind::AlreadyExists);
        let folder = desk.rename("new", "folder", RenameMode::Replace);
        assert_eq!(kind(folder), ErrorKind::IsADirectory);
        // The server would take the file away for it.
        let over = desk.rename("folder", "old", RenameMode::Replace);
        assert_eq!(kind(over), ErrorKind::NotADirectory);
        assert_eq!(desk.nas.get("old").unwrap(), b"old");

        // Somebody was faster: it was free a moment ago.
        desk.nas.asked();
        desk.rename("new", "free", RenameMode::NoReplace).unwrap();
        let asked = desk.nas.asked();
        let renamed = asked.iter().find(|asked| asked.method == "MOVE").unwrap();
        assert_eq!(renamed.header("overwrite"), Some("F"));
        desk.rename("free", "old", RenameMode::Replace).unwrap();
        assert_eq!(desk.nas.get("old").unwrap(), b"new");
        assert_eq!(desk.nas.paths(), ["folder/", "folder/c", "old"]);
    }
}

/// "Bad gateway" is what some say to an address of their own, and others when the one behind them has done it
/// and nobody heard of it.
#[test]
fn what_was_done_without_an_answer_is_not_done_again() {
    for tag in [false, true] {
        let desk = Desk::with(Habit::LosesAnswers);
        desk.nas.put("new", "new");
        desk.nas.put("folder/b", "x");
        desk.nas.put("old", "old");
        let (to, mode) = if tag {
            let path = desk.at("old");
            let seen = desk.provider.tag(&path).unwrap();
            desk.provider.replaces_only(&path, seen);
            ("old", RenameMode::Replace)
        } else {
            ("free", RenameMode::NoReplace)
        };
        let moved = desk.rename("new", to, mode);
        assert_eq!(kind(moved), ErrorKind::Disconnected);
        assert_eq!(count(&desk.nas, "MOVE"), 1);
        assert_eq!(desk.nas.get(to).unwrap(), b"new");
        // Who says it again hears that it had worked.
        desk.rename("new", to, mode).unwrap();
        assert_eq!(count(&desk.nas, "MOVE"), 0);
        assert_eq!(desk.nas.get(to).unwrap(), b"new");
    }

    let desk = Desk::with(Habit::LosesAnswers);
    desk.nas.put("a", "a");
    assert_eq!(kind(desk.copy("a", "b")), ErrorKind::Disconnected);
    assert_eq!(count(&desk.nas, "COPY"), 1);
    assert_eq!(desk.nas.get("b").unwrap(), b"a");

    // Once an address was understood, it is not what is wrong.
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", "a");
    desk.rename("a", "b", RenameMode::NoReplace).unwrap();
    desk.nas
        .on_asked(|asked| (asked.method == "MOVE").then(|| answer("502 Bad Gateway", "", "")));
    desk.nas.asked();
    let moved = desk.rename("b", "c", RenameMode::NoReplace);
    assert_eq!(kind(moved), ErrorKind::Disconnected);
    assert_eq!(count(&desk.nas, "MOVE"), 1);
}

/// A file that somebody had open here, and that somebody else has changed there meanwhile.
#[test]
fn a_changed_file_is_not_replaced() {
    for habit in [None, Some(Habit::DoubtsAll), Some(Habit::HeedsNoConditions)] {
        let desk = Desk::new(Shape::Nextcloud);
        if let Some(habit) = habit {
            desk.nas.has(habit);
        }
        desk.nas.put("a", "first");
        desk.nas.put("mine", "mine");
        let path = desk.at("a");
        let seen = desk.provider.tag(&path).unwrap().unwrap();

        desk.nas.put("a", "other");
        desk.provider.replaces_only(&path, Some(seen.clone()));
        let replaced = desk.rename("mine", "a", RenameMode::Replace);
        assert_eq!(kind(replaced), ErrorKind::AlreadyExists, "{habit:?}");
        assert_eq!(desk.nas.paths(), ["a", "mine"]);
        assert_eq!(desk.nas.get("a").unwrap(), b"other");

        // Who has looked again may. A server that doubts all is told only what it has to know.
        let seen = desk.provider.tag(&path).unwrap().unwrap();
        desk.provider.replaces_only(&path, Some(seen.clone()));
        desk.rename("mine", "a", RenameMode::Replace).unwrap();
        assert_eq!(desk.nas.paths(), ["a"]);
        assert_eq!(desk.nas.get("a").unwrap(), b"mine");
        // That was for once.
        desk.nas.put("mine", "again");
        desk.rename("mine", "a", RenameMode::Replace).unwrap();
        assert_eq!(desk.nas.get("a").unwrap(), b"again");
    }
}

/// The server changes the file after it was looked at, and before it is replaced.
#[test]
fn a_file_that_changes_at_the_last_moment_is_not_replaced() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", "first");
    desk.nas.put("mine", "mine");
    let path = desk.at("a");
    let seen = desk.provider.tag(&path).unwrap().unwrap();
    desk.provider.replaces_only(&path, Some(seen.clone()));
    let conditions = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&conditions);
    desk.nas.on_asked(move |asked| {
        let condition = asked.header("if").map(str::to_owned);
        let is_move = asked.method == "MOVE";
        is_move.then(|| {
            kept.lock().unwrap().push(condition);
            answer("412 Precondition Failed", "", "")
        })
    });
    // It says that the tag is another one, which it is not: then the condition is not understood, and the
    // rename is said without it. What is refused again is refused.
    let replaced = desk.rename("mine", "a", RenameMode::Replace);
    assert_eq!(kind(replaced), ErrorKind::AlreadyExists);
    let port = desk.nas.port;
    let condition = format!("<http://127.0.0.1:{port}/a> ([{seen}])");
    assert_eq!(*conditions.lock().unwrap(), [Some(condition), None]);
    assert_eq!(desk.nas.paths(), ["a", "mine"]);
}

#[test]
fn a_connection_is_used_again() {
    for shape in SHAPES {
        let desk = Desk::new(shape);
        desk.nas.put("a/b", bytes(100));
        for number in 0..100 {
            desk.stat("a/b").unwrap();
            desk.list("a").unwrap();
            desk.get("a/b").unwrap();
            let path = format!("a/{number}");
            desk.put(&path, b"one", Some(3)).unwrap();
            desk.rename(&path, &format!("{path} b"), RenameMode::NoReplace)
                .unwrap();
            assert_eq!(kind(desk.stat("a/c")), ErrorKind::NotFound);
        }
        let asked = desk.nas.asked();
        assert!(asked.len() >= 1_000, "{}", asked.len());
        assert!(desk.nas.connections() <= 3, "{}", desk.nas.connections());
    }
}

/// Servers close what lies idle, and after so and so many answers. That is no error, not even of a change.
#[test]
fn a_connection_that_the_server_has_closed_is_made_anew() {
    let desk = Desk::new(Shape::Apache);
    desk.nas.put("a", "x");
    assert_eq!(desk.names(""), ["a"]);
    for number in 0..5 {
        desk.nas.hangs_up();
        // The word of it has to come here.
        thread::sleep(Duration::from_millis(50));
        desk.provider
            .create_dir(&desk.at(&format!("folder {number}")))
            .unwrap();
    }
    desk.nas.has(Habit::HangsUp);
    desk.put("b", b"one", Some(3)).unwrap();
    assert_eq!(desk.get("b").unwrap(), b"one");
    assert_eq!(desk.nas.paths().len(), 7);
}

/// Has `work` done on another thread, and cancels it once `has_come` says that it waits.
fn cancelled<T: Send>(
    desk: &Desk,
    has_come: &mpsc::Receiver<()>,
    work: impl FnOnce(&Desk) -> Result<T> + Send,
) {
    let cancel = CancelToken::new();
    let token = cancel.clone();
    thread::scope(|scope| {
        let waiting = scope.spawn(move || {
            let _working = working(&token);
            work(desk).map(drop).unwrap_err()
        });
        // Longer than any of it takes, and not for ever: it may have failed before it came to that.
        has_come.recv_timeout(Duration::from_secs(60)).unwrap();
        // So that it is not only on its way to where it waits.
        thread::sleep(Duration::from_millis(50));
        let begun = Instant::now();
        cancel.cancel();
        let error = waiting.join().unwrap();
        // That of a file on its way is in an error of its stream.
        let inner = match &error {
            Error::Io { source, .. } => source.get_ref().and_then(|inner| inner.downcast_ref()),
            other => Some(other),
        };
        assert!(matches!(inner, Some(Error::Cancelled)), "{error:?}");
        // Half a second, and what a busy machine needs beside that.
        assert!(
            begun.elapsed() < Duration::from_secs(5),
            "{:?}",
            begun.elapsed()
        );
    });
}

/// Waits for something that another thread brings about.
fn wait_for<T>(mut come: impl FnMut() -> Option<T>) -> Option<T> {
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(60) {
        if let Some(it) = come() {
            return Some(it);
        }
        thread::sleep(Duration::from_millis(5));
    }
    None
}

#[test]
fn what_waits_for_a_silent_server_can_be_stopped() {
    type Work = fn(&Desk) -> Result<()>;
    let list: Work = |desk| desk.list("").map(drop);
    let get: Work = |desk| desk.get("a").map(drop);
    let put: Work = |desk| desk.put("b", &bytes(50_000_000), Some(50_000_000));
    let make: Work = |desk| desk.provider.create_dir(&desk.at("c"));
    for (method, work) in [
        ("PROPFIND", list),
        ("GET", get),
        ("PUT", put),
        ("MKCOL", make),
    ] {
        for (tls, is_met) in [(false, false), (false, true), (true, false), (true, true)] {
            let desk = Desk::known(tls);
            desk.nas.put("a", bytes(700_000));
            if is_met {
                desk.list("").unwrap();
            }
            let (tell, has_come) = mpsc::channel();
            let (held, holds) = mpsc::channel::<()>();
            let holds = Mutex::new(holds);
            desk.nas.on_asked(move |asked| {
                if asked.method == method {
                    tell.send(()).unwrap();
                    let _ = holds.lock().unwrap().recv();
                }
                None
            });
            cancelled(&desk, &has_come, work);
            drop(held);
        }
    }
    // One that takes no more of a file.
    for tls in [false, true] {
        let desk = Desk::known(tls);
        desk.nas.has(Habit::Chokes);
        let (tell, has_come) = mpsc::channel();
        desk.nas.on_asked(move |asked| {
            if asked.method == "PUT" {
                tell.send(()).unwrap();
            }
            None
        });
        cancelled(&desk, &has_come, put);
    }
}

/// The server begins with a file, and then nothing more comes.
#[test]
fn a_file_under_way_can_be_stopped() {
    let told = "HTTP/1.1 200 OK\r\nContent-Length: 700000\r\n\r\n0123456789";
    // The end that comes of being stopped looks as the end of the file here.
    let not_told = "HTTP/1.1 200 OK\r\nConnection: keep-alive\r\n\r\n0123456789";
    for (tls, begins) in [
        (false, told),
        (false, not_told),
        (true, told),
        (true, not_told),
    ] {
        let desk = Desk::known(tls);
        desk.nas.put("a", bytes(700_000));
        desk.nas
            .on_asked(move |asked| (asked.method == "GET").then(|| begins.into()));
        let (tell, has_come) = mpsc::channel();
        cancelled(&desk, &has_come, move |desk| {
            let path = desk.at("a");
            let mut reader = desk.provider.open_read(&path)?;
            let mut some = [0; 10];
            reader.read_exact(&mut some).unwrap();
            tell.send(()).unwrap();
            let read = reader.read(&mut some);
            read.map_err(|error| Error::io("read", path, error))
        });
        // The program ends while another one is under way.
        desk.nas.on_asked(|_| None);
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        reader.read_exact(&mut [0; 10]).unwrap();
        let begun = Instant::now();
        desk.provider.end();
        assert!(begun.elapsed() < Duration::from_secs(5));
    }
}

/// A port at which nobody is.
#[test]
fn nobody_at_the_port_is_no_server() {
    let desk = Desk::new(Shape::Apache);
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    // It is another server by that, for which the password is given anew.
    let mut profile = desk.shelf_profile();
    profile.port = port;
    desk.shelf.save(&profile, Some(PASSWORD));
    assert_eq!(kind(desk.list("")), ErrorKind::NotThatService);
}

impl Desk {
    fn shelf_profile(&self) -> rf_remote::profile::Profile {
        use rf_remote::provider::Book;
        (*self.shelf.profile(&self.id).unwrap()).clone()
    }
}
