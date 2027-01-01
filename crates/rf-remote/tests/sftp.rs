//! SFTP against a real server of it, which is in this program and listens on this computer alone: how
//! somebody signs in, what comes of files on the way there and back, and what a bad server can do.
#![cfg(feature = "sftp")]
#![allow(clippy::print_stdout, reason = "what was measured is shown")]

#[path = "common/ssh.rs"]
mod ssh;

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rf_core::{Entry, EntryKind, Error, ErrorKind, RemoteProblem, Result, Scheme, Secret, VPath};
use rf_remote::profile::{Login, Print, Profile, ProfileId, Service};
use rf_remote::provider::{Question, RemoteProvider};
use rf_remote::testkit::{ITS_WORDS, PASSWORD, Shelf, profile_of};
use rf_vfs::{
    CancelToken, DeleteMode, MetadataPatch, Provider, RenameMode, WriteMode, WriteStream, working,
};
use russh::MethodKind;
use ssh::{Habit, ITS_KEY, OTHER_KEY, SshServer};

const SECOND: Duration = Duration::from_secs(1);

/// What ends within half a second ends within this on a computer that has much to do.
const SOON: Duration = Duration::from_secs(4);

/// A provider and the server it is connected to.
struct Desk {
    server: SshServer,
    shelf: Arc<Shelf>,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

impl Desk {
    fn new() -> Desk {
        Self::with(SshServer::new())
    }

    fn with(server: SshServer) -> Desk {
        let shelf = Arc::new(Shelf::default());
        let profile = Profile {
            port: server.port(),
            trusted: Some(server.print()),
            ..profile_of(&server.host())
        };
        shelf.save(&profile, Some(PASSWORD));
        Desk {
            provider: RemoteProvider::new(Arc::clone(&shelf) as _),
            id: profile.id,
            server,
            shelf,
        }
    }

    /// One that signs in with the key `name`, which the server knows as `friend`.
    fn with_key(name: &str, friend: &'static str, passphrase: Option<&str>) -> Desk {
        let desk = Desk::new();
        desk.server.rules().methods = vec![MethodKind::PublicKey];
        desk.server.rules().friend = Some(friend);
        desk.sign_in_with(&key(name), passphrase);
        desk
    }

    fn sign_in_with(&self, key: &Path, passphrase: Option<&str>) {
        let profile = Profile {
            login: Login::KeyFile(key.to_owned()),
            ..self.profile()
        };
        self.shelf.save(&profile, passphrase);
    }

    fn profile(&self) -> Profile {
        Profile {
            id: self.id.clone(),
            port: self.server.port(),
            trusted: Some(self.server.print()),
            ..profile_of(&self.server.host())
        }
    }

    fn at(&self, path: &str) -> VPath {
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        VPath::new(Scheme::Remote, self.id.as_str(), &names).unwrap()
    }

    /// Where that is on this disk.
    fn here(&self, path: &str) -> PathBuf {
        let names = path.split('/').filter(|name| !name.is_empty());
        names.fold(self.server.root().to_owned(), |at, name| at.join(name))
    }

    fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        let mut all = Vec::new();
        self.provider
            .list(&self.at(dir), &CancelToken::new(), &mut |batch| {
                all.extend(batch);
            })?;
        Ok(all)
    }

    fn names(&self, dir: &str) -> BTreeSet<String> {
        let entries = self.list(dir).unwrap().into_iter();
        let names = entries.map(|entry| entry.name.into_string().unwrap());
        names.collect()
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
        let writer = self.provider.open_write(&path, WriteMode::CreateNew)?;
        fill(writer, &path, content)
    }
}

fn fill(mut writer: Box<dyn WriteStream>, path: &VPath, content: &[u8]) -> Result<()> {
    let written = writer.write_all(content);
    written.map_err(|error| Error::io("write", path.clone(), error))?;
    writer.finish()
}

fn key(name: &str) -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.join("tests").join("keys").join(name)
}

const ED25519: &str = include_str!("keys/ed25519.pub");
const ECDSA: &str = include_str!("keys/ecdsa.pub");
const RSA: &str = include_str!("keys/rsa.pub");

fn problem<T>(result: Result<T>) -> Option<RemoteProblem> {
    match result {
        Ok(_) => panic!("it worked"),
        Err(error) => error.remote_problem(),
    }
}

fn kind<T>(result: Result<T>) -> ErrorKind {
    match result {
        Ok(_) => panic!("it worked"),
        Err(error) => error.kind(),
    }
}

/// Bytes of which no piece is like another.
fn bytes(len: usize) -> Vec<u8> {
    let numbers = (0_u32..).flat_map(|number| (number ^ 0x5A5A_0000).to_be_bytes());
    numbers.take(len).collect()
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

/// Does `work` on a thread of its own, cancels it once the server has heard `command` once more, and says
/// how long it went on after that.
fn cancelled_at<T: Send>(
    desk: &Desk,
    command: &str,
    work: impl FnOnce() -> T + Send,
) -> (T, Duration) {
    let (cancel, before) = (CancelToken::new(), desk.server.count(command));
    thread::scope(|scope| {
        let token = cancel.clone();
        let worker = scope.spawn(move || {
            let _working = working(&token);
            work()
        });
        wait_until(command, || desk.server.count(command) > before);
        cancel.cancel();
        let since = Instant::now();
        let done = worker.join().unwrap();
        (done, since.elapsed())
    })
}

// Who the server is, and who somebody is.

#[test]
fn an_unknown_host_is_asked_about_before_signing_in() {
    let desk = Desk::new();
    desk.shelf.edit(&desk.id, |profile| profile.trusted = None);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::NotTrusted));
    let question = desk.provider.question(&desk.id);
    assert_eq!(question, Some(Question::Unknown(desk.server.print())));
    assert_eq!(desk.server.seen().connections, 1);
    assert_eq!(desk.server.seen().tries, [""; 0]);

    // Nor is somebody asked for a password that it might be wrong to give.
    desk.shelf.save(
        &Profile {
            trusted: None,
            ..desk.profile()
        },
        None,
    );
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::NotTrusted));
    assert_eq!(desk.server.seen().tries, [""; 0]);

    desk.shelf.save(&desk.profile(), Some(PASSWORD));
    desk.list("").unwrap();
    assert_eq!(desk.provider.question(&desk.id), None);
    assert_eq!(desk.provider.trusted(&desk.id), Some(desk.server.print()));
}

#[test]
fn a_changed_key_sends_no_password() {
    let desk = Desk::new();
    desk.list("").unwrap();
    let was = desk.server.print();
    let tries = desk.server.seen().tries.len();
    desk.server.rules().key = OTHER_KEY;
    desk.server.cut();
    let now = desk.server.print();
    assert_ne!(was, now);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::NotTrusted));
    let question = desk.provider.question(&desk.id);
    assert_eq!(question, Some(Question::Changed { was, now }));
    assert_eq!(desk.server.seen().tries.len(), tries);
    assert_eq!(desk.server.seen().passwords, 1);

    desk.server.rules().key = ITS_KEY;
    desk.provider.try_now(&desk.id);
    desk.list("").unwrap();
}

#[test]
fn a_password_signs_in() {
    let desk = Desk::new();
    fs::write(desk.here("a"), "x").unwrap();
    assert_eq!(desk.get("a").unwrap(), b"x");
    desk.list("").unwrap();
    let seen = desk.server.seen();
    assert_eq!(seen.tries, ["none", "password"]);
    assert_eq!((seen.connections, seen.logins), (1, 1));
}

#[test]
fn a_wrong_password_is_sent_once() {
    let desk = Desk::new();
    desk.shelf.save(&desk.profile(), Some("letmein"));
    for _ in 0..5 {
        let refused = problem(desk.list(""));
        assert_eq!(refused, Some(RemoteProblem::LoginRefused));
    }
    assert_eq!(desk.server.seen().passwords, 1);

    // Not by another way either, where there are two.
    let desk = Desk::new();
    desk.server.rules().methods = vec![MethodKind::Password, MethodKind::KeyboardInteractive];
    desk.server.rules().questions = vec![vec![("Password: ", false)]];
    desk.shelf.save(&desk.profile(), Some("letmein"));
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::LoginRefused));
    assert_eq!(desk.server.seen().tries, ["none", "password"]);
}

#[test]
fn a_login_without_a_secret_asks_for_one() {
    let desk = Desk::new();
    desk.shelf.save(&desk.profile(), None);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::LoginNeeded));
    assert_eq!(desk.server.seen().tries, [""; 0]);

    let guest = Profile {
        login: Login::Guest,
        ..desk.profile()
    };
    desk.shelf.save(&guest, None);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::LoginRefused));
    desk.server.take_up(Habit::Open);
    desk.provider.forget(&desk.at(""));
    desk.provider.try_now(&desk.id);
    desk.shelf.edit(&desk.id, |profile| profile.user.clear());
    desk.list("").unwrap();
    assert_eq!(desk.server.seen().passwords, 0);
}

#[test]
fn a_key_with_a_passphrase_signs_in() {
    for (name, friend) in [("ed25519", ED25519), ("ecdsa.pem", ECDSA)] {
        let desk = Desk::with_key(name, friend, Some(PASSWORD));
        desk.list("").unwrap();
        assert_eq!(desk.server.seen().tries, ["none", "key"], "{name}");

        // Without it the passphrase is asked for, and with another one it is said to be that.
        for (passphrase, kind) in [
            (None, RemoteProblem::LoginNeeded),
            (Some("letmein"), RemoteProblem::BadKeyFile),
        ] {
            let desk = Desk::with_key(name, friend, passphrase);
            assert_eq!(problem(desk.list("")), Some(kind), "{name}");
            assert_eq!(desk.server.seen().logins, 0, "{name}");
        }
    }
}

#[test]
fn a_ppk_key_signs_in() {
    let desk = Desk::with_key("ed25519.ppk", ED25519, Some(PASSWORD));
    desk.list("").unwrap();

    // As it is on Windows, where most of them are.
    let text = fs::read_to_string(key("ed25519.ppk")).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("key.ppk");
    fs::write(&path, text.replace("\r\n", "\n").replace('\n', "\r\n")).unwrap();
    for (passphrase, kind) in [
        (Some(PASSWORD), None),
        (None, Some(RemoteProblem::LoginNeeded)),
        (Some("letmein"), Some(RemoteProblem::BadKeyFile)),
    ] {
        let desk = Desk::with_key("ed25519.ppk", ED25519, None);
        desk.sign_in_with(&path, passphrase);
        let listed = desk.list("").err();
        assert_eq!(listed.and_then(|error| error.remote_problem()), kind);
    }
}

#[test]
fn a_key_of_rsa_signs_without_sha_1() {
    let desk = Desk::with_key("rsa", RSA, None);
    desk.list("").unwrap();
    assert_eq!(desk.server.seen().tries, ["none", "key"]);

    // The key is good, and not for this server.
    let desk = Desk::with_key("rsa", ED25519, None);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::LoginRefused));
    // It does not take keys at all.
    desk.server.rules().methods = vec![MethodKind::Password];
    desk.server.rules().friend = Some(RSA);
    let refused = desk
        .provider
        .test(&desk.profile_with(&key("rsa")), None, &CancelToken::new());
    assert_eq!(problem(refused), Some(RemoteProblem::LoginRefused));
}

impl Desk {
    fn profile_with(&self, key: &Path) -> Profile {
        Profile {
            login: Login::KeyFile(key.to_owned()),
            ..self.profile()
        }
    }
}

#[test]
fn a_file_that_is_no_key_is_said_to_be_one() {
    let folder = tempfile::tempdir().unwrap();
    let whole = fs::read_to_string(key("ed25519")).unwrap();
    let ppk = fs::read_to_string(key("ed25519.ppk")).unwrap();
    let nonsense = bytes(1 << 20);
    let cases: [(&str, &[u8]); 9] = [
        ("empty", b""),
        ("public", ED25519.as_bytes()),
        ("half", &whole.as_bytes()[..whole.len() / 2]),
        ("half-ppk", &ppk.as_bytes()[..ppk.len() / 2]),
        ("korean", "열쇠".as_bytes()),
        ("not-utf-8", b"PuTTY-User-Key-File-3: \xB1\xB9\n"),
        ("only-begun", b"-----BEGIN OPENSSH PRIVATE KEY-----\n"),
        ("empty-ppk", b"PuTTY-User-Key-File-3: ssh-ed25519\n"),
        ("nonsense", &nonsense),
    ];
    for (name, content) in cases {
        fs::write(folder.path().join(name), content).unwrap();
    }
    fs::create_dir(folder.path().join("folder")).unwrap();
    let all = cases.iter().map(|(name, _)| *name);
    for name in all.chain(["folder", "missing"]) {
        let desk = Desk::with_key("ed25519", ED25519, None);
        desk.sign_in_with(&folder.path().join(name), Some(PASSWORD));
        let error = desk.list("").unwrap_err();
        let problem = error.remote_problem();
        assert_eq!(problem, Some(RemoteProblem::BadKeyFile), "{name}");
        assert_eq!(desk.server.seen().tries, [""; 0], "{name}");
    }
}

#[test]
fn one_hidden_question_is_answered_with_the_password() {
    type Rounds = Vec<Vec<(&'static str, bool)>>;
    let hidden = ("Password: ", false);
    let code = ("Code: ", false);
    let cases: [(&str, Rounds, usize, bool); 7] = [
        ("one", vec![vec![hidden]], 1, true),
        ("one, and a greeting", vec![vec![hidden], vec![]], 1, true),
        ("a greeting first", vec![vec![], vec![hidden]], 1, true),
        ("two at once", vec![vec![hidden, code]], 0, false),
        ("a second one", vec![vec![hidden], vec![code]], 1, false),
        ("one that is seen", vec![vec![("Name: ", true)]], 0, false),
        ("greetings without end", vec![vec![]; 100], 0, false),
    ];
    for (name, questions, passwords, works) in cases {
        let desk = Desk::new();
        desk.server.rules().methods = vec![MethodKind::KeyboardInteractive];
        desk.server.rules().questions = questions;
        let listed = desk.list("");
        if works {
            listed.unwrap();
        } else {
            let refused = problem(listed);
            assert_eq!(refused, Some(RemoteProblem::LoginRefused), "{name}");
        }
        let seen = desk.server.seen();
        assert_eq!(seen.tries, ["none", "keyboard"], "{name}");
        assert_eq!(seen.passwords, passwords, "{name}");
    }
}

#[test]
fn a_password_that_is_not_enough_is_refused() {
    let desk = Desk::new();
    desk.server.rules().methods = vec![MethodKind::Password, MethodKind::KeyboardInteractive];
    desk.server.rules().questions = vec![vec![("Code: ", false)]];
    desk.server.take_up(Habit::WantsMore);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::LoginRefused));
    // The second question is not for the password.
    assert_eq!(desk.server.seen().passwords, 1);
    assert_eq!(desk.server.seen().tries, ["none", "password"]);
}

#[test]
fn who_hangs_up_on_a_password_is_not_told_it_for_ever() {
    for (method, at) in [
        (MethodKind::Password, "password"),
        (MethodKind::KeyboardInteractive, "answer"),
    ] {
        let desk = Desk::new();
        desk.server.rules().methods = vec![method];
        desk.server.rules().questions = vec![vec![("Password: ", false)]];
        desk.server.take_up(Habit::HangsUpAt(at));
        // Once may be bad luck, and is tried again. Twice is an answer.
        assert_eq!(problem(desk.list("")), Some(RemoteProblem::Lost), "{at}");
        for _ in 0..3 {
            desk.provider.try_now(&desk.id);
            let refused = problem(desk.list(""));
            assert_eq!(refused, Some(RemoteProblem::LoginRefused), "{at}");
        }
        assert_eq!(desk.server.seen().passwords, 2, "{at}");

        // Somebody who wants it all the same is not told what was before.
        for _ in 0..3 {
            desk.provider.disconnect(&desk.id);
            assert_eq!(problem(desk.list("")), Some(RemoteProblem::Lost), "{at}");
        }
        desk.server.leave_off();
        desk.provider.try_now(&desk.id);
        desk.list("").unwrap();
    }

    let desk = Desk::with_key("rsa", RSA, None);
    desk.server.take_up(Habit::HangsUpAt("key"));
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::Lost));
    desk.provider.try_now(&desk.id);
    let refused = problem(desk.list(""));
    assert_eq!(refused, Some(RemoteProblem::LoginRefused));
}

#[test]
fn a_connection_that_breaks_while_somebody_signs_in_is_made_again() {
    let desk = Desk::new();
    for at in ["none", "password"] {
        for _ in 0..3 {
            desk.server.take_up(Habit::HangsUpAt(at));
            assert_eq!(problem(desk.list("")), Some(RemoteProblem::Lost), "{at}");
            desk.server.leave_off();
            desk.provider.try_now(&desk.id);
            // What was before does not count any more once somebody was let in.
            desk.list("").unwrap();
            desk.server.cut();
        }
    }
    // Nobody was told anything there.
    desk.server.take_up(Habit::HangsUpAt("none"));
    for _ in 0..3 {
        assert_eq!(problem(desk.list("")), Some(RemoteProblem::Lost));
        desk.provider.try_now(&desk.id);
    }
}

/// A port at which somebody says `words` and does nothing else, until he has heard something and hangs up
/// if he `hangs_up`.
fn stranger(words: Vec<u8>, hangs_up: bool) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        while let Ok((mut socket, _)) = listener.accept() {
            drop(socket.write_all(&words));
            let mut heard = [0; 1_024];
            while socket.read(&mut heard).is_ok_and(|n| n > 0) && !hangs_up {}
        }
    });
    port
}

/// A connection to what is at `port` of this computer.
fn connection_to(port: u16, trusted: Option<Print>) -> (Arc<RemoteProvider>, VPath) {
    let (shelf, id) = Shelf::with("127.0.0.1");
    shelf.edit(&id, |profile| {
        profile.port = port;
        profile.trusted = trusted;
        profile.used = false;
    });
    let root = VPath::new(Scheme::Remote, id.as_str(), &[]).unwrap();
    (RemoteProvider::new(shelf), root)
}

fn said_of(port: u16) -> Option<RemoteProblem> {
    let (provider, root) = connection_to(port, None);
    problem(provider.stat(&root))
}

/// The first packet of a server that can only do this.
fn offer(kex: &str, key: &str, cipher: &str, mac: &str) -> Vec<u8> {
    let mut packet = vec![20];
    packet.extend_from_slice(&[7; 16]);
    for names in [kex, key, cipher, cipher, mac, mac, "none", "none", "", ""] {
        packet.extend_from_slice(&u32::try_from(names.len()).unwrap().to_be_bytes());
        packet.extend_from_slice(names.as_bytes());
    }
    packet.extend_from_slice(&[0; 5]);
    let padding = 4 + (8 - (packet.len() + 1 + 4 + 4) % 8) % 8;
    let len = u32::try_from(packet.len() + 1 + padding).unwrap();
    let mut all = b"SSH-2.0-OpenSSH_5.3\r\n".to_vec();
    all.extend_from_slice(&len.to_be_bytes());
    all.push(u8::try_from(padding).unwrap());
    all.append(&mut packet);
    all.resize(all.len() + padding, 0);
    all
}

#[test]
fn an_outdated_server_is_told_apart() {
    let (kex, key) = ("curve25519-sha256", "ssh-ed25519");
    let (cipher, mac) = ("aes256-ctr", "hmac-sha2-256");
    let old = "diffie-hellman-group14-sha1,diffie-hellman-group1-sha1";
    for (name, offer) in [
        ("SHA-1 for the exchange", offer(old, key, cipher, mac)),
        (
            "keys without a hash",
            offer(kex, "ssh-rsa,ssh-dss", cipher, mac),
        ),
        ("CBC", offer(kex, key, "aes256-cbc,3des-cbc", mac)),
        (
            "SHA-1 for each packet",
            offer(kex, key, cipher, "hmac-sha1,hmac-md5"),
        ),
    ] {
        let said = said_of(stranger(offer, false));
        assert_eq!(said, Some(RemoteProblem::TooOld), "{name}");
    }
}

#[test]
fn another_language_is_told_apart() {
    let old_ssh = b"SSH-1.5-Server\r\n".to_vec();
    for (name, words, hangs_up) in [
        ("FTP", b"220 Welcome\r\n".to_vec(), false),
        ("HTTP", b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec(), true),
        ("TLS", b"\x15\x03\x01\x00\x02\x02\x46".to_vec(), true),
        ("SSH 1", old_ssh, true),
    ] {
        let said = said_of(stranger(words, hangs_up));
        assert_eq!(said, Some(RemoteProblem::NotThatService), "{name}");
    }
    // These two say that it is one, and that it has no time.
    for words in ["Exceeded MaxStartups\r\n", "Not allowed at this time\r\n"] {
        let said = said_of(stranger(words.as_bytes().to_vec(), true));
        assert_eq!(said, Some(RemoteProblem::Lost), "{words}");
    }
    // It speaks SSH, and has no files.
    let desk = Desk::new();
    desk.server.take_up(Habit::NoSftp);
    assert_eq!(problem(desk.list("")), Some(RemoteProblem::NotThatService));
}

#[test]
fn nobody_hears_what_the_server_said_or_what_is_secret() {
    let desk = Desk::with_key("ed25519", ED25519, Some("a passphrase that is wrong"));
    let mut errors = vec![desk.list("").unwrap_err()];
    let shown = format!("{:?}", desk.provider);
    let desk = Desk::new();
    fs::write(desk.here("a"), "x").unwrap();
    desk.list("").unwrap();
    for number in [0, 1, 2, 3, 4, 5, 6, 7, 8, 42] {
        desk.server.take_up(Habit::Says(number));
        errors.push(desk.list("").unwrap_err());
        errors.push(desk.provider.stat(&desk.at("a")).unwrap_err());
        desk.server.leave_off();
        desk.provider.try_now(&desk.id);
        desk.list("").unwrap();
    }
    let shown = shown + &format!("{errors:?} {:?}", desk.provider);
    let said: Vec<String> = errors.iter().map(ToString::to_string).collect();
    let said = said.join("\n");
    for secret in [
        ITS_WORDS,
        PASSWORD,
        "a passphrase that is wrong",
        "teacher",
        "127.0.0.1",
        "PRIVATE",
    ] {
        assert!(!shown.contains(secret), "{secret} is in {shown}");
        assert!(!said.contains(secret), "{secret} is in {said}");
    }
}

// Files on their way.

/// The sizes at which something can go wrong, and what the server does meanwhile.
#[test]
fn a_file_goes_up_and_comes_back() {
    let sizes = [0, 1, 32_767, 32_768, 32_769, 300_000, 5_000_000];
    let habits: [&[Habit]; 5] = [
        &[],
        &[Habit::NoLimits],
        &[Habit::Mixes],
        &[Habit::Mixes, Habit::Short(1_000), Habit::NoLimits],
        &[Habit::Short(31_000)],
    ];
    for habits in habits {
        let desk = Desk::new();
        desk.server.rules().habits = habits.to_vec();
        for size in sizes {
            // A thousand bytes at a time are many answers.
            if size > 1_000_000 && habits.contains(&Habit::Short(1_000)) {
                continue;
            }
            let (name, content) = (format!("{size}"), bytes(size));
            desk.put(&name, &content).unwrap();
            let there = fs::read(desk.here(&name)).unwrap();
            assert!(there == content, "{size} went up with {habits:?}");
            let back = desk.get(&name).unwrap();
            assert!(back == content, "{size} came back with {habits:?}");
        }
        assert_eq!(desk.server.seen().connections, 1);
    }
}

#[test]
fn a_file_is_read_from_the_middle() {
    use std::io::{Seek, SeekFrom};

    let desk = Desk::new();
    let content = bytes(3_000_000);
    fs::write(desk.here("a"), &content).unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    for from in [2_999_999, 0, 1_234_567] {
        reader.seek(SeekFrom::Start(from)).unwrap();
        let mut piece = Vec::new();
        reader
            .by_ref()
            .take(70_000)
            .read_to_end(&mut piece)
            .unwrap();
        let from = usize::try_from(from).unwrap();
        let end = content.len().min(from + 70_000);
        assert!(piece == content[from..end], "from {from}");
    }
}

#[test]
fn what_is_read_is_what_is_there_whatever_was_said_of_it() {
    let content = bytes(200_000);
    // It is longer than was said, as one that grows or one of `/proc`. All of it comes.
    for said in [0, 1_000, 199_999] {
        let desk = Desk::new();
        fs::write(desk.here("a"), &content).unwrap();
        desk.server.take_up(Habit::Lies(said));
        assert!(desk.get("a").unwrap() == content, "{said}");
    }
    // It ends before its end: that is no whole file.
    for said in [200_001, 300_000, u64::MAX] {
        let desk = Desk::new();
        fs::write(desk.here("a"), &content).unwrap();
        desk.server.take_up(Habit::Lies(said));
        let got = desk.get("a");
        assert_eq!(kind(got), ErrorKind::Disconnected, "{said}");
    }
}

#[test]
fn an_answer_that_is_none_ends_the_file() {
    for habit in [Habit::Long, Habit::Empty] {
        let desk = Desk::new();
        fs::write(desk.here("a"), bytes(100_000)).unwrap();
        desk.server.take_up(habit);
        assert_eq!(kind(desk.get("a")), ErrorKind::Damaged, "{habit:?}");
    }
}

#[test]
fn a_connection_that_breaks_is_no_end_of_a_file() {
    let desk = Desk::new();
    let content = bytes(4_000_000);
    fs::write(desk.here("a"), &content).unwrap();
    desk.server.take_up(Habit::BreaksOff(1_000_000));
    assert_eq!(kind(desk.get("a")), ErrorKind::Disconnected);
    desk.provider.try_now(&desk.id);
    let put = desk.put("b", &content);
    assert_eq!(kind(put), ErrorKind::Disconnected);
    desk.server.leave_off();
    desk.provider.try_now(&desk.id);
    assert!(desk.get("a").unwrap() == content);
}

#[test]
fn a_full_disk_is_noticed_before_the_end() {
    for (size, full) in [(5_000_000, 1_000_000), (1_000, 0), (100_000, 99_999)] {
        // `OpenSSH` has no number for it: only the room that is left tells.
        for (tells, said) in [
            (true, ErrorKind::StorageFull),
            (false, ErrorKind::PermissionDenied),
        ] {
            let desk = Desk::new();
            desk.server.take_up(Habit::Full(full));
            if !tells {
                desk.server.take_up(Habit::NoRoom);
            }
            let put = desk.put("a", &bytes(size));
            assert_eq!(kind(put), said, "{size}");
            // Nothing was wrong with the connection.
            desk.server.leave_off();
            desk.put("b", b"x").unwrap();
            assert_eq!(desk.server.seen().connections, 1);
        }
    }
}

#[test]
fn what_was_not_answered_is_not_written() {
    let desk = Desk::new();
    desk.server.take_up(Habit::Forgets(65_536));
    let (path, content) = (desk.at("a"), bytes(100_000));
    for asks_first in [true, false] {
        let writer = desk.provider.open_write(&path, WriteMode::Truncate);
        let mut writer = writer.unwrap();
        writer.write_all(&content).unwrap();
        // The last piece is sent now, and answered.
        let (done, took) = cancelled_at(&desk, "write", || {
            if asks_first {
                writer.checkpoint()
            } else {
                writer.finish().map(|()| true)
            }
        });
        assert_eq!(kind(done), ErrorKind::Cancelled);
        assert!(took < SOON, "{took:?}");
    }
}

#[test]
fn an_upload_goes_on_where_it_stopped() {
    let desk = Desk::new();
    let content = bytes(3_000_000);
    let path = desk.at("a");
    let writer = desk.provider.open_write(&path, WriteMode::CreateNew);
    let mut writer = writer.unwrap();
    writer.write_all(&content[..2_000_000]).unwrap();
    assert!(writer.checkpoint().unwrap());
    // All of that is there, whatever comes now.
    assert_eq!(fs::metadata(desk.here("a")).unwrap().len(), 2_000_000);
    writer.write_all(&content[2_000_000..2_500_000]).unwrap();
    desk.server.cut();
    drop(writer);

    let back = desk.provider.steps_back(&path).unwrap();
    assert!((1 << 20..1 << 24).contains(&back), "{back}");
    desk.provider.try_now(&desk.id);
    let at = 1_500_001;
    let writer = desk.provider.open_resumed(&path, at as u64).unwrap();
    // What was behind that place is gone: nobody knows what is in it.
    assert_eq!(fs::metadata(desk.here("a")).unwrap().len(), at as u64);
    fill(writer, &path, &content[at..]).unwrap();
    assert!(fs::read(desk.here("a")).unwrap() == content);

    let writer = desk.provider.open_write(&path, WriteMode::Append).unwrap();
    fill(writer, &path, b"more").unwrap();
    assert!(fs::read(desk.here("a")).unwrap() == [&content, &b"more"[..]].concat());
}

#[test]
fn times_are_kept() {
    let desk = Desk::new();
    desk.put("a", b"x").unwrap();
    let mut patch = MetadataPatch::default();
    for seconds in [1_000_000_000, 4_000_000_000] {
        let time = UNIX_EPOCH + Duration::from_secs(seconds);
        // Half a second more than the protocol can say.
        patch.modified = Some(time + SECOND / 2);
        desk.provider.set_metadata(&desk.at("a"), &patch).unwrap();
        let here = fs::metadata(desk.here("a")).unwrap();
        assert_eq!(here.modified().unwrap(), time);
        assert_eq!(
            desk.provider.stat(&desk.at("a")).unwrap().modified,
            Some(time)
        );
        assert_eq!(desk.list("").unwrap()[0].modified, Some(time));
    }
    // One that it cannot say is not turned into another.
    for time in [
        UNIX_EPOCH - SECOND,
        UNIX_EPOCH + Duration::from_secs(1 << 33),
    ] {
        patch.modified = Some(time);
        desk.provider.set_metadata(&desk.at("a"), &patch).unwrap();
        let here = fs::metadata(desk.here("a")).unwrap();
        let before = UNIX_EPOCH + Duration::from_secs(4_000_000_000);
        assert_eq!(here.modified().unwrap(), before);
    }
}

// Folders, links and names.

/// Whether this system lets somebody make a link, which Windows does not everybody.
fn link(target: &Path, at: &Path, is_dir: bool) -> bool {
    #[cfg(unix)]
    let made = {
        let _ = is_dir;
        std::os::unix::fs::symlink(target, at)
    };
    #[cfg(windows)]
    let made = if is_dir {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    };
    made.is_ok()
}

/// A folder with a file in it, and a link to each of the two.
fn linked() -> Option<Desk> {
    let desk = Desk::new();
    fs::create_dir(desk.here("folder")).unwrap();
    fs::write(desk.here("folder/file"), "content").unwrap();
    let folder = Path::new("folder");
    let is_made = link(folder, &desk.here("to folder"), true)
        && link(&folder.join("file"), &desk.here("to file"), false)
        && link(Path::new("nothing"), &desk.here("to nothing"), false);
    is_made.then_some(desk)
}

#[test]
fn a_link_is_listed_as_a_link() {
    let Some(desk) = linked() else { return };
    for entry in desk.list("").unwrap() {
        let name = entry.name.to_str().unwrap();
        let kind = match name {
            "folder" => EntryKind::Dir,
            _ => EntryKind::Symlink,
        };
        assert_eq!(entry.kind, kind, "{name}");
        assert_eq!(desk.provider.stat(&desk.at(name)).unwrap().kind, kind);
    }
    let link = desk.provider.read_link(&desk.at("to folder")).unwrap();
    assert_eq!((link.target, link.is_dir), (PathBuf::from("folder"), true));
    let link = desk.provider.read_link(&desk.at("to nothing")).unwrap();
    assert!(!link.is_dir);
    let target = desk.provider.stat_target(&desk.at("to file")).unwrap();
    assert_eq!((target.kind, target.size), (EntryKind::File, 7));
    assert_eq!(desk.get("to file").unwrap(), b"content");
}

#[test]
fn a_linked_folder_opens() {
    let Some(desk) = linked() else { return };
    assert_eq!(desk.names("to folder"), ["file".to_owned()].into());
    assert_eq!(desk.get("to folder/file").unwrap(), b"content");
}

#[test]
fn deleting_a_link_keeps_what_it_leads_to() {
    let Some(desk) = linked() else { return };
    for name in ["to folder", "to file", "to nothing"] {
        let deleted = desk.provider.delete(&desk.at(name), DeleteMode::Permanent);
        deleted.unwrap();
        assert!(fs::symlink_metadata(desk.here(name)).is_err(), "{name}");
    }
    assert_eq!(fs::read(desk.here("folder/file")).unwrap(), b"content");
}

#[test]
fn folders_are_made_and_removed() {
    let desk = Desk::new();
    let (dir, file) = (desk.at("a"), desk.at("a/b"));
    desk.provider.create_dir(&dir).unwrap();
    desk.provider.create_file(&file).unwrap();
    assert_eq!(
        kind(desk.provider.create_dir(&dir)),
        ErrorKind::AlreadyExists
    );
    assert_eq!(kind(desk.put("a/b", b"x")), ErrorKind::AlreadyExists);
    assert_eq!(kind(desk.put("no/b", b"x")), ErrorKind::NotFound);
    assert_ne!(kind(desk.provider.remove_dir(&dir)), ErrorKind::NotFound);
    assert!(desk.here("a/b").exists());
    desk.provider.delete_leaf(&file).unwrap();
    desk.provider.remove_dir(&dir).unwrap();
    assert_eq!(kind(desk.provider.stat(&dir)), ErrorKind::NotFound);
    assert_eq!(kind(desk.list("a")), ErrorKind::NotFound);
    // A folder is no file.
    assert!(desk.provider.open_read(&desk.at("")).is_err());
    // None of that was the fault of the connection.
    assert_eq!(desk.server.seen().connections, 1);
}

#[test]
fn a_file_takes_the_place_of_another() {
    for habit in [None, Some(Habit::NoPosixRename)] {
        let desk = Desk::new();
        desk.server.rules().habits.extend(habit);
        desk.put("new", b"new").unwrap();
        desk.put("old", b"old").unwrap();
        let (new, old) = (desk.at("new"), desk.at("old"));
        let refused = desk.provider.rename(&new, &old, RenameMode::NoReplace);
        assert_eq!(kind(refused), ErrorKind::AlreadyExists);
        desk.provider
            .rename(&new, &old, RenameMode::Replace)
            .unwrap();
        assert_eq!(fs::read(desk.here("old")).unwrap(), b"new");
        assert_eq!(desk.names(""), ["old".to_owned()].into());
        let in_one_go = usize::from(habit.is_none());
        assert_eq!(desk.server.count("posix-rename"), in_one_go);
    }
}

#[test]
fn a_name_that_leaves_the_folder_is_left_out() {
    let desk = Desk::new();
    fs::create_dir(desk.here("a")).unwrap();
    fs::write(desk.here("a/수업 자료.hwp"), "x").unwrap();
    desk.server.rules().names = [&b"../../etc/passwd"[..], b"a/b", b"/", b"", b"d\0e"]
        .map(<[u8]>::to_vec)
        .to_vec();
    assert_eq!(desk.names("a"), ["수업 자료.hwp".to_owned()].into());
    assert_eq!(desk.provider.left_out(&desk.at("a")), 5);
    assert_eq!(desk.get("a/수업 자료.hwp").unwrap(), b"x");

    desk.server.rules().names = vec![vec![b'n'; 1_025]];
    assert_eq!(kind(desk.list("a")), ErrorKind::Damaged);
}

#[test]
fn a_long_list_comes_whole_and_an_endless_one_is_given_up() {
    let desk = Desk::new();
    for number in 0..250 {
        fs::write(desk.here(&format!("{number}")), "").unwrap();
    }
    assert_eq!(desk.names("").len(), 250);
    desk.server.take_up(Habit::ListsNothing);
    assert_eq!(desk.names("").len(), 250);
    desk.server.leave_off();
    desk.server.take_up(Habit::ListsForEver);
    assert_eq!(kind(desk.list("")), ErrorKind::Damaged);
}

#[test]
fn what_an_item_is_can_be_in_the_line_for_people() {
    let desk = Desk::new();
    fs::create_dir(desk.here("folder")).unwrap();
    fs::write(desk.here("file"), "x").unwrap();
    desk.server.take_up(Habit::TellsNoMode);
    for entry in desk.list("").unwrap() {
        let is_dir = entry.name == "folder";
        let kind = if is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        assert_eq!(entry.kind, kind);
    }
}

#[test]
fn the_room_is_told_where_the_server_tells_it() {
    let desk = Desk::new();
    let room = desk.provider.space(&desk.at("")).unwrap().unwrap();
    let told = (room.total, room.free, room.available);
    assert_eq!(told, (1_000 << 20, 500 << 20, 400 << 20));
    let desk = Desk::new();
    desk.server.take_up(Habit::NoRoom);
    assert!(desk.provider.space(&desk.at("")).unwrap().is_none());
    assert_eq!(desk.server.count("statvfs"), 0);
}

#[test]
fn no_number_of_a_status_is_a_success() {
    for number in [0, 1, 5, 42] {
        let desk = Desk::new();
        desk.list("").unwrap();
        desk.server.take_up(Habit::Says(number));
        // That it worked is no answer to what asks for something, nor is the end.
        assert!(desk.provider.stat(&desk.at("a")).is_err(), "{number}");
        desk.provider.try_now(&desk.id);
        assert!(desk.list("").is_err(), "{number}");
        desk.provider.try_now(&desk.id);
        if number > 0 {
            let made = desk.provider.create_dir(&desk.at("b"));
            assert!(made.is_err(), "{number}");
        }
    }
}

// The connection.

#[test]
fn ipv6_works() {
    let Ok(server) = SshServer::at(Ipv6Addr::LOCALHOST.into()) else {
        return;
    };
    let desk = Desk::with(server);
    desk.put("a", b"x").unwrap();
    assert_eq!(desk.get("a").unwrap(), b"x");
}

#[test]
fn how_long_a_file_is_comes_before_what_is_in_it() {
    // On a slow way the first pieces together take longer than one answer may.
    let desk = Desk::new();
    fs::write(desk.here("a"), bytes(1_000_000)).unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 100]).unwrap();
    let commands = desk.server.seen().commands;
    let first = |name| commands.iter().position(|command| *command == name);
    assert!(first("fstat").unwrap() < first("read").unwrap());
}

#[test]
fn a_stopped_read_ends_and_the_connection_lives() {
    let desk = Desk::new();
    let content = bytes(20_000_000);
    fs::write(desk.here("a"), &content).unwrap();
    fs::write(desk.here("b"), "x").unwrap();
    let mut other = desk.provider.open_read(&desk.at("a")).unwrap();
    let mut begin = [0; 100];
    other.read_exact(&mut begin).unwrap();

    for _ in 0..3 {
        let cancel = CancelToken::new();
        let _working = working(&cancel);
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        let mut piece = vec![0; 100_000];
        reader.read_exact(&mut piece).unwrap();
        // Much of it is still on its way.
        cancel.cancel();
        let since = Instant::now();
        let error = loop {
            if let Err(error) = reader.read_exact(&mut piece) {
                break error;
            }
        };
        let inner = error.get_ref().and_then(|error| error.downcast_ref());
        assert!(matches!(inner, Some(Error::Cancelled)), "{error:?}");
        drop(reader);
        assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    }
    // The one that was begun before goes on, and so does what is asked now.
    let mut rest = Vec::new();
    other.read_to_end(&mut rest).unwrap();
    assert!(begin[..] == content[..100] && rest == content[100..]);
    assert_eq!(desk.get("b").unwrap(), b"x");
    let seen = desk.server.seen();
    assert_eq!((seen.connections, seen.logins), (1, 1));
    // And the channels of those that were stopped are closed.
    assert!(seen.channels >= 4, "{}", seen.channels);
    wait_until("they are closed", || desk.server.seen().open_channels <= 3);
}

#[test]
fn a_call_to_a_silent_server_ends_when_it_is_cancelled() {
    type Call = fn(&Desk) -> Result<()>;
    let calls: [(&str, Call); 6] = [
        ("lstat", |desk| desk.provider.stat(&desk.at("a")).map(drop)),
        ("opendir", |desk| desk.list("").map(drop)),
        ("lstat", |desk| desk.put("new", b"x")),
        ("stat", |desk| desk.get("a").map(drop)),
        ("lstat", |desk| {
            desk.provider
                .delete(&desk.at("a"), DeleteMode::Permanent)
                .map(drop)
        }),
        ("statvfs", |desk| {
            desk.provider.space(&desk.at("")).map(drop)
        }),
    ];
    for habit in [Habit::Silent, Habit::Drips] {
        for (command, call) in calls {
            let desk = Desk::new();
            fs::write(desk.here("a"), "x").unwrap();
            desk.list("").unwrap();
            desk.server.take_up(habit);
            let (done, took) = cancelled_at(&desk, command, || call(&desk));
            assert_eq!(kind(done), ErrorKind::Cancelled, "{command}");
            assert!(took < SOON, "{command} took {took:?}");
            desk.server.leave_off();
            desk.list("").unwrap();
            assert_eq!(desk.server.seen().connections, 1, "{command}");
        }
    }
}

#[test]
fn a_connection_that_is_never_made_ends_when_it_is_cancelled() {
    // Says who it is, or nothing at all, and then is silent.
    for words in [&b""[..], b"SSH-2.0-Silent\r\n", b"Hello\r\n"] {
        let (provider, root) = connection_to(stranger(words.to_vec(), false), None);
        let cancel = CancelToken::new();
        let (tell, told) = mpsc::channel();
        let token = cancel.clone();
        let caller = thread::spawn(move || {
            let _working = working(&token);
            tell.send(kind(provider.stat(&root))).unwrap();
        });
        let too_early = told.recv_timeout(Duration::from_millis(300));
        assert!(too_early.is_err(), "{too_early:?}");
        cancel.cancel();
        assert_eq!(told.recv_timeout(SOON), Ok(ErrorKind::Cancelled));
        caller.join().unwrap();
    }
}

#[test]
fn a_connection_that_died_is_noticed_by_all_that_use_it() {
    let desk = Desk::new();
    let content = bytes(20_000_000);
    fs::write(desk.here("a"), &content).unwrap();
    desk.list("").unwrap();
    let mut readers: Vec<_> = (0..2)
        .map(|_| {
            let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
            reader.read_exact(&mut [0; 100]).unwrap();
            reader
        })
        .collect();
    assert_eq!(desk.server.seen().connections, 1);
    desk.server.cut();
    let since = Instant::now();
    // What only looks is done once more with a new connection, which is for all of them again.
    desk.list("").unwrap();
    for reader in &mut readers {
        let error = reader.read_to_end(&mut Vec::new()).unwrap_err();
        let problem = RemoteProblem::of(&error);
        assert_eq!(problem, Some(RemoteProblem::Lost));
    }
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    drop(readers);
    desk.provider.try_now(&desk.id);
    assert!(desk.get("a").unwrap() == content);
    assert_eq!(desk.server.seen().connections, 2);
}

#[test]
fn a_server_with_few_channels_gets_by_with_them() {
    let desk = Desk::new();
    desk.server.rules().most_channels = 1;
    fs::write(desk.here("a"), bytes(100_000)).unwrap();
    for number in 0..3 {
        assert_eq!(desk.get("a").unwrap().len(), 100_000);
        desk.put(&format!("b{number}"), b"x").unwrap();
        desk.list("").unwrap();
    }
    assert!(desk.server.seen().logins <= 2);
}

#[test]
fn nothing_goes_on_after_the_end() {
    let desk = Desk::new();
    fs::write(desk.here("a"), bytes(20_000_000)).unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 100]).unwrap();
    desk.server.take_up(Habit::Silent);
    let since = Instant::now();
    desk.provider.end();
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
    assert!(reader.read_to_end(&mut Vec::new()).is_err());
    drop(reader);
    wait_until("it has hung up", || {
        desk.server.seen().open_connections == 0
    });
    assert!(desk.list("").is_err());
}

#[test]
fn who_was_cancelled_does_not_sign_in_again() {
    let desk = Desk::new();
    let has_hung_up = || desk.server.seen().open_connections == 0;
    fs::write(desk.here("a"), bytes(1_000_000)).unwrap();
    desk.list("").unwrap();
    for _ in 0..3 {
        // As who looks at the first line of it. There is no other channel then.
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        reader.read_exact(&mut [0; 100]).unwrap();
        drop(reader);
        desk.list("").unwrap();
        desk.server.take_up(Habit::Silent);
        let (done, _) = cancelled_at(&desk, "opendir", || desk.list(""));
        assert_eq!(kind(done), ErrorKind::Cancelled);
        desk.server.leave_off();
        desk.list("").unwrap();
    }
    assert_eq!(desk.server.seen().logins, 1);

    // But nothing waits for somebody who does not come any more.
    desk.server.take_up(Habit::Silent);
    let (done, _) = cancelled_at(&desk, "opendir", || desk.list(""));
    assert_eq!(kind(done), ErrorKind::Cancelled);
    desk.server.leave_off();
    let since = Instant::now();
    desk.provider.disconnect(&desk.id);
    wait_until("it has hung up", has_hung_up);
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());

    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 100]).unwrap();
    let since = Instant::now();
    desk.provider.end();
    drop(reader);
    wait_until("it has hung up", has_hung_up);
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
}

#[test]
fn a_cancel_while_a_channel_opens_leaves_the_connection() {
    for (habit, command) in [(Habit::KeepsWaiting, "channel"), (Habit::Silent, "init")] {
        let desk = Desk::new();
        fs::write(desk.here("a"), bytes(1_000_000)).unwrap();
        // Somebody else uses the connection, so the next one has to open a channel.
        let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
        reader.read_exact(&mut [0; 100]).unwrap();
        for _ in 0..3 {
            desk.server.take_up(habit);
            let (done, took) = cancelled_at(&desk, command, || desk.list(""));
            assert_eq!(kind(done), ErrorKind::Cancelled, "{command}");
            assert!(took < SOON, "{command} took {took:?}");
            desk.server.leave_off();
        }
        desk.list("").unwrap();
        let seen = desk.server.seen();
        assert_eq!((seen.connections, seen.logins), (1, 1), "{command}");
        // His and the one of the list are left.
        wait_until("they are closed", || desk.server.seen().held_channels <= 2);
    }
}

#[test]
fn a_cancel_at_the_first_channel_leaves_no_connection() {
    let desk = Desk::new();
    desk.server.take_up(Habit::KeepsWaiting);
    let (done, _) = cancelled_at(&desk, "channel", || desk.list(""));
    assert_eq!(kind(done), ErrorKind::Cancelled);
    // Nobody can come back to it.
    let since = Instant::now();
    wait_until("it has hung up", || {
        desk.server.seen().open_connections == 0
    });
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
}

#[test]
fn a_channel_that_shows_no_files_is_closed() {
    let desk = Desk::new();
    fs::write(desk.here("a"), bytes(1_000_000)).unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 100]).unwrap();
    desk.server.take_up(Habit::NoSftp);
    let (done, _) = cancelled_at(&desk, "no files", || desk.list(""));
    assert!(done.is_err());
    wait_until("it is closed", || desk.server.seen().held_channels == 1);
    assert_eq!(desk.server.seen().connections, 1);
}

#[test]
fn nobody_waits_for_a_channel_after_the_end() {
    let desk = Desk::new();
    fs::write(desk.here("a"), bytes(1_000_000)).unwrap();
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    reader.read_exact(&mut [0; 100]).unwrap();
    desk.server.take_up(Habit::KeepsWaiting);
    let (done, _) = cancelled_at(&desk, "channel", || desk.list(""));
    assert_eq!(kind(done), ErrorKind::Cancelled);
    let since = Instant::now();
    desk.provider.end();
    drop(reader);
    wait_until("it has hung up", || {
        desk.server.seen().open_connections == 0
    });
    assert!(since.elapsed() < SOON, "{:?}", since.elapsed());
}

#[test]
fn a_test_of_a_connection_says_what_it_found() {
    let desk = Desk::new();
    fs::write(desk.here("a"), "x").unwrap();
    let secret = Secret::new(PASSWORD.to_owned());
    let cancel = CancelToken::new();
    let tested = desk.provider.test(&desk.profile(), Some(&secret), &cancel);
    let tested = tested.unwrap();
    assert_eq!((tested.items, tested.keeps_times), (1, true));
    assert_eq!(tested.trusted, Some(desk.server.print()));
    assert!(RemoteProvider::services().contains(&Service::Sftp));

    // While it is connected, another password is still tried and not taken for the right one.
    desk.list("").unwrap();
    let wrong = Secret::new("letmein".to_owned());
    let tested = desk.provider.test(&desk.profile(), Some(&wrong), &cancel);
    assert_eq!(problem(tested), Some(RemoteProblem::LoginRefused));
    desk.list("").unwrap();
}

#[test]
fn the_start_of_time_is_no_time() {
    // It is told for what is not known, and nobody believes it.
    let desk = Desk::new();
    desk.server.rules().names = vec![b"a".to_vec()];
    let listed = desk.list("").unwrap();
    assert_eq!(listed[0].modified, None::<SystemTime>);
    assert_eq!(listed[0].kind, EntryKind::File);
}

// How long it takes.

/// What the program has of `field` in `/proc/self/status`, where there is one.
fn now(field: &str) -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(field));
    let number = line.and_then(|line| line.trim_start_matches(':').split_whitespace().next());
    number.and_then(|number| number.parse().ok()).unwrap_or(0)
}

/// What people wait for. The server is in this program, so its work and its memory are in all of this.
/// `cargo test --release -p rf-remote --test sftp -- --ignored --nocapture`.
#[test]
#[ignore = "measures, and decides nothing"]
fn measures() {
    let begun = Instant::now();
    let desk = Desk::new();
    desk.list("").unwrap();
    println!("connected and signed in: {:?}", begun.elapsed());
    drop(desk);

    threads_and_memory();
    for number in [5, 30] {
        let desk = Desk::new();
        desk.server.rules().late = Duration::from_millis(number);
        let names = (0..10_000).map(|number| format!("photo of the class {number:05}.jpg"));
        desk.server.rules().names = names.map(String::into_bytes).collect();
        let begun = Instant::now();
        assert_eq!(desk.list("").unwrap().len(), 10_000);
        println!("10,000 items, {number} ms away: {:?}", begun.elapsed());
    }
    small_files(1_000);
    for (number, size) in [(0, 1_000_000_000), (30, 1_000_000_000)] {
        a_large_file(Duration::from_millis(number), size);
    }
    stops();
}

fn threads_and_memory() {
    let desk = Desk::new();
    fs::write(desk.here("a"), bytes(50_000_000)).unwrap();
    // The server has a thread of its own, which is there already.
    thread::sleep(Duration::from_millis(100));
    let (threads, memory) = (now("Threads"), now("VmRSS"));
    desk.list("").unwrap();
    let more = now("VmRSS").saturating_sub(memory);
    println!(
        "one connection: {} threads, {more} KB",
        now("Threads") - threads
    );
    let mut reader = desk.provider.open_read(&desk.at("a")).unwrap();
    let mut piece = vec![0; 1 << 20];
    let mut most = 0;
    while reader.read(&mut piece).unwrap() > 0 {
        most = most.max(now("VmRSS").saturating_sub(memory));
    }
    println!("while it reads, with the server: {most} KB");
    drop(reader);
    desk.provider.end();
    let begun = Instant::now();
    while now("Threads") > threads && begun.elapsed() < SOON {
        thread::sleep(Duration::from_millis(1));
    }
    let left = now("Threads") - threads;
    println!("ended: {left} threads, after {:?}", begun.elapsed());
}

/// As a job puts them there: under another name, then with their time, then under their own.
fn small_files(count: u32) {
    let desk = Desk::new();
    desk.list("").unwrap();
    desk.server.rules().late = Duration::from_millis(5);
    let (content, before) = (bytes(4_096), desk.server.seen().commands.len());
    let begun = Instant::now();
    for number in 0..count {
        let part = format!("{number}.part");
        desk.put(&part, &content).unwrap();
        let mut patch = MetadataPatch::default();
        patch.modified = Some(UNIX_EPOCH + SECOND * 1_700_000_000);
        desk.provider.set_metadata(&desk.at(&part), &patch).unwrap();
        let own = desk.at(&format!("{number}"));
        let renamed = desk
            .provider
            .rename(&desk.at(&part), &own, RenameMode::NoReplace);
        renamed.unwrap();
    }
    let asked = desk.server.seen().commands.len() - before;
    println!(
        "{count} files of 4 KB up, 5 ms away: {:?}, {asked} commands",
        begun.elapsed()
    );
    let begun = Instant::now();
    for number in 0..count {
        assert_eq!(desk.get(&format!("{number}")).unwrap(), content);
    }
    println!("and down: {:?}", begun.elapsed());
}

fn a_large_file(late: Duration, size: u32) {
    let desk = Desk::new();
    desk.list("").unwrap();
    desk.server.rules().late = late;
    let (path, piece) = (desk.at("a"), bytes(1 << 20));
    let speed = |begun: Instant| f64::from(size) / 1e6 / begun.elapsed().as_secs_f64();
    let whole = usize::try_from(size).unwrap();
    let begun = Instant::now();
    let writer = desk.provider.open_write(&path, WriteMode::CreateNew);
    let mut writer = writer.unwrap();
    let mut left = whole;
    while left > 0 {
        let n = left.min(piece.len());
        writer.write_all(&piece[..n]).unwrap();
        left -= n;
    }
    writer.finish().unwrap();
    println!("{size} B up, {late:?} away: {:.0} MB/s", speed(begun));
    let begun = Instant::now();
    let mut reader = desk.provider.open_read(&path).unwrap();
    let (mut space, mut read) = (vec![0; 1 << 20], 0);
    loop {
        match reader.read(&mut space).unwrap() {
            0 => break,
            more => read += more,
        }
    }
    assert_eq!(read, whole);
    println!("and down: {:.0} MB/s", speed(begun));
}

fn stops() {
    let mut longest = Duration::ZERO;
    for _ in 0..9 {
        let desk = Desk::new();
        desk.list("").unwrap();
        desk.server.take_up(Habit::Silent);
        let (done, took) = cancelled_at(&desk, "opendir", || desk.list(""));
        assert!(done.is_err());
        longest = longest.max(took);
    }
    println!("cancelled while nothing comes: at most {longest:?}");
}
