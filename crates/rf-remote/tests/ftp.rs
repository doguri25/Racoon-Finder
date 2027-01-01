//! FTP and FTPS, with a server on this computer that has the bad habits of real ones.

#![cfg(feature = "ftp")]

#[path = "common/ftpd.rs"]
mod ftpd;

use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use ftpd::{Break, Ftpd, Habit, PASSWORD, USER};
use rf_core::{Entry, EntryKind, Error, ErrorKind, Result, Scheme, Secret, VPath};
use rf_remote::profile::{Login, Names, Print, Profile, ProfileId, Service};
use rf_remote::provider::{Book, Question, RemoteProvider};
use rf_remote::testkit::{Shelf, profile_of};
use rf_vfs::{CancelToken, DeleteMode, MetadataPatch, Provider, RenameMode, WriteMode, working};
use sha2::{Digest, Sha256};

/// A provider with a connection to one server.
struct Desk {
    server: Ftpd,
    shelf: Arc<Shelf>,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

/// The prints of the certificate of the server, and of the other one.
fn prints() -> [Print; 2] {
    ftpd::certificates().map(|certificate| Print(Sha256::digest(&certificate).into()))
}

impl Desk {
    fn new(service: Service, habits: &[Habit]) -> Desk {
        let server = Ftpd::start(habits);
        let (shelf, id) = Shelf::with("127.0.0.1");
        let profile = Profile {
            id: id.clone(),
            service,
            port: server.port,
            user: USER.to_owned(),
            plain_agreed: true,
            trusted: (service == Service::Ftps).then(|| prints()[0]),
            ..profile_of("127.0.0.1")
        };
        shelf.save(&profile, Some(PASSWORD));
        let provider = RemoteProvider::new(Arc::clone(&shelf) as _);
        Desk {
            server,
            shelf,
            provider,
            id,
        }
    }

    fn plain(habits: &[Habit]) -> Desk {
        Desk::new(Service::Ftp, habits)
    }

    fn safe(habits: &[Habit]) -> Desk {
        Desk::new(Service::Ftps, habits)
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
        all.sort_by(|a: &Entry, b| a.name.cmp(&b.name));
        Ok(all)
    }

    fn names(&self, dir: &str) -> Vec<String> {
        let entries = self.list(dir).unwrap();
        let names = entries.iter().map(|entry| entry.name.to_str().unwrap());
        names.map(str::to_owned).collect()
    }

    fn stat(&self, path: &str) -> Result<Entry> {
        self.provider.stat(&self.at(path))
    }

    fn kind(&self, path: &str) -> EntryKind {
        self.stat(path).unwrap().kind
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        let path = self.at(path);
        let mut content = Vec::new();
        let mut reader = self.provider.open_read(&path)?;
        let read = reader.read_to_end(&mut content);
        // That somebody has cancelled it is in there as what it is.
        read.map_err(|error| match error.downcast::<Error>() {
            Ok(error) => error,
            Err(error) => Error::io("read", path, error),
        })?;
        Ok(content)
    }

    fn put(&self, path: &str, content: &[u8]) -> Result<()> {
        let path = self.at(path);
        let writer = self.provider.open_write(&path, WriteMode::CreateNew)?;
        write(writer, &path, content)
    }

    fn delete(&self, path: &str) -> Result<()> {
        let path = self.at(path);
        self.provider.delete(&path, DeleteMode::Permanent).map(drop)
    }

    fn rename(&self, from: &str, to: &str, mode: RenameMode) -> Result<()> {
        self.provider.rename(&self.at(from), &self.at(to), mode)
    }

    fn question(&self) -> Option<Question> {
        self.provider.question(&self.id)
    }
}

fn write(mut writer: Box<dyn rf_vfs::WriteStream>, path: &VPath, content: &[u8]) -> Result<()> {
    let written = writer.write_all(content);
    written.map_err(|error| Error::io("write", path.clone(), error))?;
    writer.finish()
}

/// What went wrong. Nothing that the server said is in it, nor who it is.
fn kind<T>(result: Result<T>) -> ErrorKind {
    let Err(error) = result else {
        panic!("it worked");
    };
    let told = format!("{error} {error:?}");
    for secret in [ftpd::ITS_WORDS, PASSWORD, USER, "127.0.0.1"] {
        assert!(!told.contains(secret), "{told}");
    }
    error.kind()
}

/// Bytes with every value, and with all the ends that a line can have.
fn bytes(len: usize) -> Vec<u8> {
    let all = (0..=255).chain(*b"a\r\nb\nc\rd\n\r\n\n");
    all.cycle().take(len).collect()
}

/// Nobody can read millions of bytes where they differ.
#[track_caller]
fn assert_same(one: &[u8], other: &[u8]) {
    let differ = one.iter().zip(other).position(|(one, other)| one != other);
    assert_eq!((one.len(), differ), (other.len(), None));
}

fn seconds(entry: &Entry) -> Option<i64> {
    let since = entry.modified?.duration_since(UNIX_EPOCH).unwrap();
    Some(i64::try_from(since.as_secs()).unwrap())
}

const DAY: i64 = 86_400;

// Files there and back.

#[test]
fn all_256_bytes_go_both_ways() {
    for desk in [
        Desk::plain(&[]),
        Desk::safe(&[]),
        Desk::safe(&[Habit::OnlyTls12]),
        Desk::plain(&[Habit::NoFacts, Habit::NoExtended]),
        Desk::plain(&[
            Habit::NoFeatures,
            Habit::NoFacts,
            Habit::NoSize,
            Habit::NoMdtm,
        ]),
        Desk::plain(&[Habit::LongAnswers]),
    ] {
        desk.server.put_folder("/a");
        for len in [0, 1, 1_000, 3_000_000] {
            let (content, path) = (bytes(len), format!("a/{len}"));
            desk.put(&path, &content).unwrap();
            assert_same(&desk.server.content(format!("/{path}")).unwrap(), &content);
            assert_same(&desk.get(&path).unwrap(), &content);
        }
        assert_eq!(desk.names("a"), ["0", "1", "1000", "3000000"]);
    }
    // Who only has a text mode changes files.
    let desk = Desk::plain(&[Habit::StaysInTextMode]);
    assert_eq!(kind(desk.list("")), ErrorKind::Damaged);
}

#[test]
fn a_file_is_read_from_its_middle() {
    for habits in [
        &[][..],
        &[Habit::NoRest],
        &[Habit::NoRest, Habit::NoFeatures],
    ] {
        let desk = Desk::plain(habits);
        let content = bytes(1_000_000);
        desk.server.put("/a", content.clone());
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        for at in [700_001, 5] {
            reader.seek(SeekFrom::Start(at)).unwrap();
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).unwrap();
            assert_same(&rest, &content[usize::try_from(at).unwrap()..]);
        }
    }
}

#[test]
fn a_download_that_breaks_off_is_no_file() {
    let breaks = [
        Break::Says(426),
        Break::Says(451),
        Break::Says(522),
        // It says that this was all of it. It was not.
        Break::Says(226),
        Break::IsCut,
        Break::IsGone,
    ];
    for service in [Service::Ftp, Service::Ftps] {
        for breaks in breaks {
            let desk = Desk::new(service, &[]);
            desk.server.put("/a", bytes(1_000_000));
            desk.server.breaks(Some(breaks));
            kind(desk.get("a"));
            // And it was not the end of everything.
            desk.server.breaks(None);
            assert_eq!(desk.get("a").unwrap().len(), 1_000_000);
        }
        // All of it is here, and the server knows that it is not as it should be.
        let desk = Desk::new(service, &[]);
        desk.server.put("/a", bytes(1_000_000));
        desk.server.breaks(Some(Break::SaysAfterAll(451)));
        assert_eq!(kind(desk.get("a")), ErrorKind::Disconnected);
    }
}

#[test]
fn an_upload_that_breaks_off_is_an_error() {
    for service in [Service::Ftp, Service::Ftps] {
        let desk = Desk::new(service, &[]);
        desk.server.breaks_up_after(Some(300_000));
        assert_eq!(
            kind(desk.put("a", &bytes(2_000_000))),
            ErrorKind::Disconnected
        );
        desk.server.breaks_up_after(None);
        desk.server.has(Habit::IsFull);
        assert_eq!(
            kind(desk.put("b", &bytes(20_000_000))),
            ErrorKind::StorageFull
        );
        desk.server.has_not(Habit::IsFull);
        desk.put("c", b"c").unwrap();
        // All of it is there, for what the server knows of the end of it.
        for (code, problem) in [
            (451, ErrorKind::Disconnected),
            (552, ErrorKind::StorageFull),
            (553, ErrorKind::PermissionDenied),
        ] {
            desk.server.breaks(Some(Break::SaysAfterAll(code)));
            assert_eq!(kind(desk.put("d", &bytes(1_000))), problem);
            desk.server.breaks(None);
            desk.server.remove("/d");
            desk.provider.try_now(&desk.id);
        }
    }
}

#[test]
fn an_upload_goes_on_where_it_stopped() {
    for service in [Service::Ftp, Service::Ftps] {
        let desk = Desk::new(service, &[]);
        let (path, content) = (desk.at("a"), bytes(3_000_000));
        desk.server.breaks_up_after(Some(2_000_000));
        kind(desk.put("a", &content));
        desk.server.breaks_up_after(None);

        let there = desk.stat("a").unwrap().size;
        assert_eq!(there, 2_000_000);
        let from = there - desk.provider.steps_back(&path).unwrap();
        let rest = &content[usize::try_from(from).unwrap()..];
        desk.server.forget_commands();
        let writer = desk.provider.open_resumed(&path, from).unwrap();
        write(writer, &path, rest).unwrap();
        assert_same(&desk.server.content("/a").unwrap(), &content);
        assert_eq!(desk.server.count("REST"), 1);
        assert_eq!(desk.server.count("APPE"), 0);
    }
    // Where that cannot be done, it says so before, and the file is as it was.
    let desk = Desk::plain(&[Habit::NoRest]);
    desk.server.put("/a", "abc");
    let path = desk.at("a");
    assert_eq!(desk.stat("a").unwrap().size, 3);
    assert_eq!(desk.provider.steps_back(&path), Some(u64::MAX));
    assert!(desk.provider.open_resumed(&path, 1).is_err());
    assert_eq!(desk.server.content("/a").unwrap(), b"abc");
}

// Who the server is.

#[test]
fn a_self_made_certificate_is_asked_about_before_signing_in() {
    let desk = Desk::safe(&[]);
    desk.server.put("/a", "x");
    desk.shelf.edit(&desk.id, |profile| profile.trusted = None);
    let [print, _] = prints();
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(desk.question(), Some(Question::Unverified(print)));
    assert_eq!(desk.server.commands(), ["AUTH TLS"]);

    // A person says yes.
    desk.shelf
        .edit(&desk.id, |profile| profile.trusted = Some(print));
    desk.provider.try_now(&desk.id);
    assert_eq!(desk.names(""), ["a"]);
    assert_eq!(desk.question(), None);
    assert_eq!(desk.provider.trusted(&desk.id), Some(print));
}

#[test]
fn a_trusted_print_lets_only_that_one_in() {
    let desk = Desk::safe(&[]);
    let [now, was] = prints();
    desk.shelf
        .edit(&desk.id, |profile| profile.trusted = Some(was));
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(desk.question(), Some(Question::Changed { was, now }));
    assert_eq!(desk.server.count("USER"), 0);
}

#[test]
fn a_data_connection_with_another_certificate_is_refused() {
    let desk = Desk::safe(&[Habit::OtherCertificateForData]);
    desk.server.put("/a", "secret");
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(kind(desk.get("a")), ErrorKind::NotTrusted);
    assert_eq!(kind(desk.put("b", b"secret")), ErrorKind::NotTrusted);
    assert_eq!(desk.server.content("/b"), None);
}

#[test]
fn the_session_is_used_again() {
    for habits in [
        &[Habit::WantsReuse][..],
        &[Habit::WantsReuse, Habit::OnlyTls12],
    ] {
        let desk = Desk::safe(habits);
        for round in 0..5 {
            let name = format!("{round}");
            desk.put(&name, &bytes(200_000)).unwrap();
            assert_eq!(desk.get(&name).unwrap().len(), 200_000);
            assert_eq!(desk.list("").unwrap().len(), round + 1);
        }
        let reused = desk.server.reused();
        assert!(reused.len() >= 15);
        assert!(reused.iter().all(|reused| *reused));
    }
}

#[test]
fn plain_ftp_is_asked_about_first() {
    let desk = Desk::plain(&[]);
    desk.shelf
        .edit(&desk.id, |profile| profile.plain_agreed = false);
    assert_eq!(kind(desk.list("")), ErrorKind::NotTrusted);
    assert_eq!(desk.question(), Some(Question::Plain));
    assert_eq!(desk.server.commands(), [""; 0]);
}

#[test]
fn who_cannot_encrypt_gets_no_password() {
    for (habit, problem) in [
        (Habit::NoTls, ErrorKind::NotThatService),
        (Habit::OldTls, ErrorKind::TooOld),
    ] {
        let desk = Desk::safe(&[habit]);
        assert_eq!(kind(desk.list("")), problem);
        assert_eq!(desk.server.commands(), ["AUTH TLS"]);
    }
}

#[test]
fn signing_in_is_as_the_profile_says() {
    let desk = Desk::plain(&[]);
    desk.server.put("/a/b", "x");
    desk.shelf.edit(&desk.id, |profile| {
        profile.login = Login::Guest;
        profile.start = vec!["a".to_owned()];
    });
    let profile = desk.shelf.profile(&desk.id).unwrap();
    let tested = desk.provider.test(&profile, None, &CancelToken::new());
    let tested = tested.unwrap();
    assert_eq!((tested.items, tested.keeps_times), (1, true));
    assert_eq!(desk.server.count("USER"), 1);
    assert!(desk.server.commands().contains(&"USER anonymous".into()));

    let desk = Desk::plain(&[]);
    for (password, problem) in [
        (Some("wrong"), ErrorKind::PasswordWrong),
        // It is not a second command.
        (Some("x\r\nDELE /a"), ErrorKind::PasswordWrong),
        (None, ErrorKind::PasswordNeeded),
    ] {
        let secret = password.map(|password| Secret::new(password.to_owned()));
        let profile = desk.shelf.profile(&desk.id).unwrap();
        let cancel = CancelToken::new();
        let tested = desk.provider.test(&profile, secret.as_ref(), &cancel);
        assert_eq!(kind(tested), problem);
    }
    assert_eq!(desk.server.count("DELE"), 0);
}

#[test]
fn a_wrong_password_is_sent_once() {
    for (code, text, problem) in [
        (530, "Login incorrect.", ErrorKind::PasswordWrong),
        (
            430,
            "Invalid username or password.",
            ErrorKind::PasswordWrong,
        ),
        // Such a number also stands for what has nothing to do with the password.
        (430, "Too many users.", ErrorKind::Disconnected),
        (530, "Too many connections.", ErrorKind::Disconnected),
        (421, "Later.", ErrorKind::Disconnected),
    ] {
        let desk = Desk::plain(&[]);
        let profile = desk.shelf.profile(&desk.id).unwrap();
        desk.shelf.save(&profile, Some("wrong"));
        desk.server.refuses_with(code, text);
        assert_eq!(kind(desk.list("")), problem, "{code} {text}");
        if problem == ErrorKind::PasswordWrong {
            // A server shuts out who tries it too often.
            assert_eq!(kind(desk.list("")), problem);
            assert_eq!(desk.server.count("PASS"), 1);
        }
    }
}

#[test]
fn a_server_that_is_busy_is_away() {
    let desk = Desk::plain(&[Habit::IsBusy]);
    assert_eq!(kind(desk.list("")), ErrorKind::Disconnected);
}

// Names.

#[test]
fn korean_names_go_up_and_come_back() {
    // As it says that it writes UTF-8; as it does not; and as old routers write.
    for (habits, names, cp949) in [
        (&[][..], Names::Auto, false),
        (&[Habit::NoUtf8], Names::Auto, false),
        (&[Habit::NoUtf8], Names::Auto, true),
        (&[Habit::NoUtf8, Habit::NoFacts], Names::Auto, true),
        (&[Habit::NoUtf8, Habit::NoFacts], Names::Cp949, true),
    ] {
        let written = |text: &str| {
            if cp949 {
                encoding_rs::EUC_KR.encode(text).0.into_owned()
            } else {
                text.as_bytes().to_vec()
            }
        };
        let desk = Desk::plain(habits);
        desk.shelf.edit(&desk.id, |profile| profile.names = names);
        desk.server.put(written("/수업 자료/3월 계획.hwp"), "계획");
        assert_eq!(desk.names(""), ["수업 자료"]);
        assert_eq!(desk.names("수업 자료"), ["3월 계획.hwp"]);
        assert_eq!(
            desk.get("수업 자료/3월 계획.hwp").unwrap(),
            "계획".as_bytes()
        );
        desk.put("수업 자료/가나다.txt", b"x").unwrap();
        desk.rename(
            "수업 자료/가나다.txt",
            "수업 자료/똠방각하.txt",
            RenameMode::NoReplace,
        )
        .unwrap();
        desk.provider
            .create_dir(&desk.at("수업 자료/새 폴더"))
            .unwrap();
        for (path, is_there) in [
            ("/수업 자료/똠방각하.txt", true),
            ("/수업 자료/새 폴더", true),
            ("/수업 자료/가나다.txt", false),
        ] {
            assert_eq!(desk.server.paths().contains(&written(path)), is_there);
        }
    }
}

#[test]
fn a_line_break_in_a_name_sends_no_command() {
    for habits in [&[][..], &[Habit::NoFacts]] {
        let desk = Desk::plain(habits);
        desk.server.put("/b", "x");
        assert_eq!(desk.names(""), ["b"]);
        for name in ["a\r\nDELE b", "a\nDELE b", "a\rDELE b"] {
            kind(desk.stat(name));
            kind(desk.list(name));
            kind(desk.get(name));
            kind(desk.put(name, b"x"));
            kind(desk.delete(name));
            kind(desk.rename("b", name, RenameMode::NoReplace));
            kind(desk.rename(name, "c", RenameMode::Replace));
            kind(desk.provider.create_dir(&desk.at(name)));
        }
        assert_eq!(desk.server.count("DELE"), 0);
        assert_eq!(desk.server.count("RNFR"), 0);
        assert_eq!(desk.server.paths(), [b"/b"]);
    }
}

#[test]
fn a_name_is_taken_as_it_is() {
    for habits in [&[][..], &[Habit::NoFacts]] {
        let desk = Desk::plain(habits);
        let names = [" two  blanks", "-a", "a*b", "a[1].txt", "b -> c", "{x}?"];
        for name in names {
            desk.server.put(format!("/d/{name}"), name);
        }
        assert_eq!(desk.names("d"), names);
        for name in names {
            let path = format!("d/{name}");
            assert_eq!(desk.stat(&path).unwrap().size, name.len() as u64);
            assert_eq!(desk.get(&path).unwrap(), name.as_bytes());
            desk.delete(&path).unwrap();
        }
        assert_eq!(desk.server.paths(), [b"/d"]);
    }
}

// Lists.

#[test]
fn the_address_of_pasv_is_not_followed() {
    let desk = Desk::plain(&[Habit::NoExtended, Habit::WrongAddress]);
    desk.server.put("/a", "x");
    assert_eq!(desk.names(""), ["a"]);
    assert_eq!(desk.get("a").unwrap(), b"x");
    // Nobody asks again for what is not there.
    assert_eq!(desk.server.count("EPSV"), 1);
}

#[test]
fn a_server_without_mlsd_tells_the_same_time_twice() {
    let hour = 3600;
    for (zone, habits) in [
        (0, &[][..]),
        (9 * hour, &[]),
        (-5 * hour, &[]),
        (5 * hour + hour / 2, &[]),
        (-12 * hour, &[]),
        (14 * hour, &[]),
        (9 * hour, &[Habit::ListsLikeWindows]),
        (9 * hour, &[Habit::NoFeatures]),
        (9 * hour, &[Habit::NoMdtm]),
    ] {
        let mut habits = habits.to_vec();
        habits.push(Habit::NoFacts);
        let desk = Desk::plain(&habits);
        desk.server.set_zone(zone);
        let now = ftpd::now();
        let old = now - 900 * DAY;
        // The day that it is by the clock on the wall there.
        let day = |time: i64| (time + zone).div_euclid(DAY) * DAY;
        let files = [
            ("a/now", now),
            ("a/yesterday", now - DAY),
            ("a/spring", now - 150 * DAY),
            ("a/old", old),
            // Just after midnight, and just before the next one.
            ("a/old morning", day(old) - zone + 60),
            ("a/old night", day(old) - zone + DAY - 60),
        ];
        for (name, time) in files {
            desk.server.put(format!("/{name}"), name);
            desk.server.set_modified(&format!("/{name}"), time);
        }
        let listed = desk.list("a").unwrap();
        assert_eq!(listed.len(), files.len());
        // With another connection as well.
        desk.server.cut();
        assert_eq!(desk.list("a").unwrap(), listed);
        for entry in &listed {
            let path = format!("a/{}", entry.name.to_str().unwrap());
            assert_eq!(desk.stat(&path).unwrap(), *entry, "{zone}");
            assert_eq!(desk.provider.stat_target(&desk.at(&path)).unwrap(), *entry);
        }
        for (name, time) in files {
            let entry = desk.stat(name).unwrap();
            // Of an old one only Windows tells more than the day, which is then noon of it.
            let is_day = name.starts_with("a/old") && !habits.contains(&Habit::ListsLikeWindows);
            if habits.contains(&Habit::NoMdtm) && !is_day {
                assert_eq!(entry.modified, None);
                continue;
            }
            let told = seconds(&entry).unwrap();
            if is_day {
                assert_eq!(told, day(time) + DAY / 2, "{zone} {name}");
            } else {
                assert!((told - time).abs() <= 60, "{zone} {name}");
            }
        }
    }
}

#[test]
fn a_time_goes_there_and_comes_back() {
    let desk = Desk::plain(&[]);
    desk.server.put("/a", "x");
    let time = ftpd::seconds("20240229235958");
    let mut patch = MetadataPatch::default();
    patch.modified = Some(UNIX_EPOCH + Duration::from_secs(time.unsigned_abs()));
    desk.provider.set_metadata(&desk.at("a"), &patch).unwrap();
    assert_eq!(desk.server.modified("/a"), time);
    assert_eq!(seconds(&desk.stat("a").unwrap()), Some(time));
    assert_eq!(seconds(&desk.list("").unwrap()[0]), Some(time));
    // Who does not take one is not asked.
    let desk = Desk::plain(&[Habit::NoFacts]);
    desk.server.put("/a", "x");
    desk.provider.set_metadata(&desk.at("a"), &patch).unwrap();
    assert_eq!(desk.server.count("MFMT"), 0);
}

#[test]
fn deleting_200_files_lists_each_folder_a_few_times() {
    for habits in [&[][..], &[Habit::NoFacts]] {
        let desk = Desk::plain(habits);
        let fill = || {
            for at in 0..200 {
                desk.server.put(format!("/a/b/{at}.txt"), "x");
            }
            desk.server.put("/a/c/d/e", "x");
            desk.server.forget_commands();
        };
        // What goes over a folder and not over a file in it.
        let lists = || {
            let commands = desk.server.commands();
            let folders = commands.iter().filter(|command| {
                let is_list = command.starts_with("LIST") || command.starts_with("MLSD");
                is_list && !command.contains(".txt") && !command.ends_with("/e")
            });
            folders.count() as u64
        };
        // Four folders, and the one that they are in. What a list says counts for five seconds.
        let begun = Instant::now();
        let most = || 12 + begun.elapsed().as_secs();
        fill();
        desk.delete("a").unwrap();
        assert_eq!(desk.server.paths(), [b""; 0]);
        assert!(lists() <= most(), "{} lists", lists());

        // One after another, as a job does it.
        fill();
        for at in 0..200 {
            let path = desk.at(&format!("a/b/{at}.txt"));
            desk.provider.delete_leaf(&path).unwrap();
        }
        desk.provider.remove_dir(&desk.at("a/b")).unwrap();
        assert!(lists() <= most(), "{} lists", lists());
        assert!(!desk.server.paths().contains(&b"/a/b".to_vec()));
    }
}

#[test]
fn a_linked_folder_opens() {
    for habits in [
        &[][..],
        &[Habit::NoFacts],
        &[Habit::NoFacts, Habit::HidesDots],
    ] {
        let desk = Desk::plain(habits);
        desk.server.put("/real/file", "abc");
        desk.server.put_link("/a/folder", "/real");
        desk.server.put_link("/a/near", "../real/file");
        desk.server.put_link("/a/nowhere", "gone");
        let kinds: Vec<EntryKind> = desk.list("a").unwrap().iter().map(|it| it.kind).collect();
        assert_eq!(kinds, [EntryKind::Symlink; 3]);
        assert_eq!(desk.names("a/folder"), ["file"]);
        assert_eq!(desk.get("a/folder/file").unwrap(), b"abc");
        assert_eq!(desk.get("a/near").unwrap(), b"abc");
        for (name, kind) in [("folder", EntryKind::Dir), ("near", EntryKind::File)] {
            let path = desk.at(&format!("a/{name}"));
            assert_eq!(desk.provider.stat(&path).unwrap().kind, EntryKind::Symlink);
            assert_eq!(desk.provider.stat_target(&path).unwrap().kind, kind);
            let link = desk.provider.read_link(&path).unwrap();
            assert_eq!(link.is_dir, kind == EntryKind::Dir);
        }
        let nowhere = desk.provider.stat_target(&desk.at("a/nowhere"));
        assert_eq!(kind(nowhere), ErrorKind::NotFound);
        // The link goes, and not what it leads to.
        desk.delete("a").unwrap();
        assert_eq!(desk.server.content("/real/file").unwrap(), b"abc");
        assert_eq!(desk.server.paths(), [&b"/real"[..], b"/real/file"]);
    }
}

#[test]
fn a_list_has_all_that_is_there() {
    for habits in [
        &[][..],
        &[Habit::NoFacts, Habit::HidesDots],
        &[Habit::NoFacts, Habit::KnowsNoOptions],
        &[Habit::NoFacts, Habit::ListsLikeWindows],
    ] {
        let desk = Desk::plain(habits);
        desk.server.put("/a/.hidden", "x");
        desk.server.put_folder("/a/b");
        desk.server.put_folder("/a/empty");
        assert_eq!(desk.names("a"), [".hidden", "b", "empty"]);
        assert_eq!(desk.names("a/empty"), [""; 0]);
        assert_eq!(desk.kind("a/b"), EntryKind::Dir);
        assert_eq!(desk.kind("a/.hidden"), EntryKind::File);
        assert_eq!(kind(desk.list("a/.hidden")), ErrorKind::NotADirectory);
        for missing in ["a/c", "c/d"] {
            assert_eq!(kind(desk.stat(missing)), ErrorKind::NotFound);
            assert_eq!(kind(desk.list(missing)), ErrorKind::NotFound);
            assert_eq!(kind(desk.get(missing)), ErrorKind::NotFound);
        }
    }
}

#[test]
fn what_is_no_list_is_not_an_empty_folder() {
    let desk = Desk::plain(&[Habit::NoFacts]);
    desk.server.put("/a", "x");
    // What can be read of it counts, and how much cannot is told.
    desk.server.lists(
        "total 3\r\n-rw-r--r-- 1 u g 1 Jan  1  2020 a\r\n-rw-r--r-- 1 u g\r\nwhat is this\r\n",
    );
    assert_eq!(desk.names(""), ["a"]);
    assert_eq!(desk.provider.left_out(&desk.at("")), 2);
    for odd in [
        "ls: cannot open directory\r\n".to_owned(),
        // Also when something good comes after it.
        "x".repeat(20_000) + "\r\n-rw-r--r-- 1 u g 1 Jan  1  2020 a\r\n",
        "x\r\n".repeat(300_000),
    ] {
        desk.server.lists(odd);
        assert_eq!(kind(desk.list("")), ErrorKind::Damaged);
    }
}

#[test]
fn a_look_at_one_item_ends_as_a_list_does() {
    let more = "x\r\n".repeat(300_000);
    for (habits, line) in [
        (&[Habit::SaysNotWhy][..], "type=file;size=1; b\r\n"),
        (&[Habit::NoFacts], "-rw-r--r-- 1 u g 1 Jan  1  2020 b\r\n"),
    ] {
        let desk = Desk::plain(habits);
        desk.server.put("/a", "x");
        desk.server.put_folder("/c");
        // From here on it is known how its lists are read.
        assert_eq!(desk.names(""), ["a", "c"]);
        // Only the list of the folder tells whether it is there, and that has no end.
        desk.server.lists(format!("{line}{more}"));
        assert_eq!(kind(desk.stat("c/b")), ErrorKind::Damaged);
    }
}

#[test]
fn what_is_hidden_is_listed_whatever_the_first_folder_was() {
    let desk = Desk::plain(&[Habit::NoFacts, Habit::HidesDots, Habit::ListsOnlyItems]);
    desk.server.put("/a/a.txt", "x");
    desk.server.put("/b/.env", "x");
    desk.server.put("/b/x", "x");
    // Nothing is hidden there: with the option and without it, the list is the same.
    assert_eq!(desk.names("a"), ["a.txt"]);
    desk.server.forget_commands();
    assert_eq!(desk.names("b"), [".env", "x"]);
    assert_eq!(desk.server.count("LIST"), 1);

    // What is called as the option is no proof that the server knows it.
    for path in ["/a/-a", "/a/-a/b/c"] {
        let desk = Desk::plain(&[Habit::NoFacts, Habit::KnowsNoOptions]);
        desk.server.put(path, "x");
        if path != "/a/-a" {
            desk.server.put("/a/-a/d", "x");
        }
        desk.server.put("/b/x", "x");
        assert_eq!(desk.names("a"), ["-a"]);
        assert_eq!(desk.names("b"), ["x"]);
        // By now it is known that it does not.
        desk.server.forget_commands();
        assert_eq!(desk.names("a"), ["-a"]);
        assert_eq!(desk.server.count("LIST"), 1);
    }
}

#[test]
fn a_list_that_breaks_off_is_none() {
    for (service, habits) in [
        (Service::Ftp, &[][..]),
        (Service::Ftps, &[]),
        (Service::Ftp, &[Habit::NoFacts]),
        (Service::Ftps, &[Habit::NoFacts]),
    ] {
        let desk = Desk::new(service, habits);
        for at in 0..500 {
            desk.server.put(format!("/a/{at}"), "x");
        }
        let mut breaks = vec![Break::Says(426), Break::Says(450), Break::IsGone];
        if service == Service::Ftps {
            // In the clear nobody can tell.
            breaks.push(Break::IsCut);
        }
        for breaks in breaks {
            desk.server.breaks(Some(breaks));
            kind(desk.list("a"));
            desk.server.breaks(None);
            desk.provider.try_now(&desk.id);
            assert_eq!(desk.list("a").unwrap().len(), 500);
        }
    }
}

#[test]
fn what_a_list_has_just_said_is_not_asked_again() {
    let desk = Desk::plain(&[Habit::NoFacts]);
    for at in 0..50 {
        desk.server.put_folder(format!("/a/{at}"));
    }
    let begun = Instant::now();
    desk.server.forget_commands();
    for entry in desk.list("a").unwrap() {
        let path = format!("a/{}", entry.name.to_str().unwrap());
        assert_eq!(desk.stat(&path).unwrap(), entry);
    }
    // It counts for five seconds.
    let most = 2 + begun.elapsed().as_secs() / 4;
    assert!(desk.server.count("LIST") as u64 <= most);
}

// Changes.

#[test]
fn a_file_takes_the_place_of_another() {
    for habits in [&[][..], &[Habit::ReplacesNothing], &[Habit::NoFacts]] {
        let desk = Desk::safe(habits);
        desk.server.put("/a", "new");
        desk.server.put("/b", "old");
        assert_eq!(
            kind(desk.rename("a", "b", RenameMode::NoReplace)),
            ErrorKind::AlreadyExists
        );
        assert_eq!(kind(desk.put("b", b"x")), ErrorKind::AlreadyExists);
        desk.rename("a", "b", RenameMode::Replace).unwrap();
        assert_eq!(desk.server.content("/b").unwrap(), b"new");
        assert_eq!(desk.names(""), ["b"]);
        let path = desk.at("b");
        let writer = desk.provider.open_write(&path, WriteMode::Truncate);
        write(writer.unwrap(), &path, b"n").unwrap();
        assert_eq!(desk.get("b").unwrap(), b"n");
    }
}

#[test]
fn a_folder_goes_that_the_server_is_in() {
    let desk = Desk::plain(&[Habit::NoFacts]);
    desk.server.put("/a/b/c", "x");
    desk.list("a/b").unwrap();
    desk.rename("a", "d", RenameMode::NoReplace).unwrap();
    assert_eq!(desk.names("d/b"), ["c"]);
    desk.delete("d").unwrap();
    assert_eq!(desk.server.paths(), [b""; 0]);
}

#[test]
fn a_server_that_complains_in_its_lists_has_empty_folders_too() {
    let desk = Desk::plain(&[Habit::NoFacts, Habit::ComplainsInLists]);
    desk.server.put_folder("/a");
    desk.server.put("/b/c", "x");
    for _ in 0..2 {
        assert_eq!(desk.names("a"), [""; 0]);
        assert_eq!(desk.provider.left_out(&desk.at("a")), 0);
        assert_eq!(desk.names("b"), ["c"]);
    }
}

#[test]
fn what_is_promised_in_vain_is_asked_for_once() {
    let desk = Desk::plain(&[Habit::PromisesFacts]);
    desk.server.put("/a/b", "x");
    for _ in 0..3 {
        assert_eq!(desk.names("a"), ["b"]);
        assert_eq!(desk.stat("a/b").unwrap(), desk.list("a").unwrap()[0]);
    }
    assert_eq!(desk.server.count("MLSD"), 1);
}

/// Nobody goes into it to delete what is there: it may be a link to something else.
#[test]
fn a_folder_that_is_in_no_list_is_taken_for_a_link() {
    let desk = Desk::plain(&[Habit::NoFacts, Habit::HidesDots, Habit::KnowsNoOptions]);
    desk.server.put("/.a/b", "x");
    desk.server.put("/c", "x");
    assert_eq!(desk.names(""), ["c"]);
    assert_eq!(desk.kind(".a"), EntryKind::Symlink);
    kind(desk.delete(".a"));
    assert_eq!(desk.server.content("/.a/b").unwrap(), b"x");
}

/// A job gives its files hidden names until they are whole.
#[test]
fn a_file_that_is_in_no_list_is_there() {
    let desk = Desk::plain(&[Habit::NoFacts, Habit::HidesDots, Habit::KnowsNoOptions]);
    desk.server.put("/.a[1]", "old");
    desk.server.put("/new", "new one");
    assert_eq!(desk.names(""), ["new"]);
    let taken = ErrorKind::AlreadyExists;
    assert_eq!(
        kind(desk.rename("new", ".a[1]", RenameMode::NoReplace)),
        taken
    );
    assert_eq!(kind(desk.put(".a[1]", b"x")), taken);
    assert_eq!(desk.server.content("/.a[1]").unwrap(), b"old");
    let there = desk.stat(".a[1]").unwrap();
    assert_eq!((there.kind, there.size), (EntryKind::File, 3));
    assert_eq!(there.modified, None);

    desk.put(".b[1]", b"abc").unwrap();
    desk.rename(".b[1]", "b[1]", RenameMode::NoReplace).unwrap();
    assert_eq!(desk.server.content("/b[1]").unwrap(), b"abc");
    assert_eq!(kind(desk.stat(".b[1]")), ErrorKind::NotFound);
}

#[test]
fn what_is_changed_here_is_seen_at_once() {
    for habits in [&[][..], &[Habit::NoFacts]] {
        let desk = Desk::plain(habits);
        desk.server.put("/a/b", "x");
        for round in 0..3 {
            assert_eq!(desk.names("a"), ["b"]);
            desk.provider.create_dir(&desk.at("a/c")).unwrap();
            assert_eq!(desk.kind("a/c"), EntryKind::Dir);
            assert_eq!(
                kind(desk.provider.create_dir(&desk.at("a/c"))),
                ErrorKind::AlreadyExists
            );
            desk.put("a/c/d", b"x").unwrap();
            assert_eq!(
                kind(desk.provider.remove_dir(&desk.at("a/c"))),
                ErrorKind::DirectoryNotEmpty,
                "{round}"
            );
            desk.rename("a/c", "a/e", RenameMode::NoReplace).unwrap();
            assert_eq!(kind(desk.stat("a/c")), ErrorKind::NotFound);
            assert_eq!(kind(desk.stat("a/c/d")), ErrorKind::NotFound);
            assert_eq!(desk.names("a/e"), ["d"]);
            // A file where a folder was.
            desk.delete("a/e").unwrap();
            desk.put("a/e", b"x").unwrap();
            assert_eq!(desk.kind("a/e"), EntryKind::File);
            desk.delete("a/e").unwrap();
            assert_eq!(kind(desk.stat("a/e")), ErrorKind::NotFound);
        }
    }
}

// Servers that do not answer, or do not stop.

#[test]
fn an_answer_without_an_end_is_none() {
    let desk = Desk::plain(&[Habit::EndlessAnswers]);
    assert!(matches!(
        kind(desk.list("")),
        ErrorKind::Damaged | ErrorKind::NotThatService
    ));
    let desk = Desk::plain(&[]);
    assert_eq!(desk.names(""), [""; 0]);
    desk.server.has(Habit::EndlessAnswers);
    assert_eq!(kind(desk.list("")), ErrorKind::Damaged);
}

/// Does `work`, and cancels it once the server was asked for `verb`. Says how long it took after that.
fn cancelled(desk: &Desk, verb: &str, work: impl FnOnce() -> Result<()>) -> (Result<()>, Duration) {
    let cancel = CancelToken::new();
    thread::scope(|scope| {
        let puller = scope.spawn(|| {
            let begun = Instant::now();
            while desk.server.count(verb) == 0 && begun.elapsed() < Duration::from_secs(20) {
                thread::sleep(Duration::from_millis(1));
            }
            // So that somebody waits for what comes then.
            thread::sleep(Duration::from_millis(50));
            cancel.cancel();
            Instant::now()
        });
        let at_work = working(&cancel);
        let done = work();
        drop(at_work);
        (done, puller.join().unwrap().elapsed())
    })
}

#[test]
fn a_cancel_does_not_wait_for_the_server() {
    for (service, verb) in [
        (Service::Ftp, "USER"),
        (Service::Ftp, "EPSV"),
        (Service::Ftp, "MLSD"),
        (Service::Ftp, "RETR"),
        (Service::Ftps, "AUTH"),
        (Service::Ftps, "RETR"),
        (Service::Ftps, "STOR"),
    ] {
        let desk = Desk::new(service, &[]);
        desk.server.put("/a", bytes(100));
        desk.server.is_silent_at(Some(verb));
        let (done, waited) = cancelled(&desk, verb, || match verb {
            "STOR" => desk.put("b", b"x"),
            "RETR" => desk.get("a").map(drop),
            _ => desk.list("").map(drop),
        });
        assert!(matches!(done, Err(Error::Cancelled)), "{verb}");
        // Long before the thirty seconds that a server has for an answer.
        assert!(waited < Duration::from_secs(5), "{verb}: {waited:?}");
    }
}

#[test]
fn a_cancel_does_not_wait_for_a_transfer() {
    for service in [Service::Ftp, Service::Ftps] {
        for verb in ["RETR", "STOR"] {
            let desk = Desk::new(service, &[]);
            desk.server.put("/a", bytes(1_000_000));
            // It sends half of it and then nothing, or takes nothing.
            desk.server.breaks(Some(Break::FallsSilent));
            let (done, waited) = cancelled(&desk, verb, || match verb {
                // More than is on its way in any system.
                "STOR" => desk.put("b", &vec![7; 64_000_000]),
                _ => desk.get("a").map(drop),
            });
            assert!(done.is_err(), "{verb}");
            assert!(waited < Duration::from_secs(5), "{verb}: {waited:?}");
            assert_eq!(desk.server.count(verb), 1);
        }
    }
}
