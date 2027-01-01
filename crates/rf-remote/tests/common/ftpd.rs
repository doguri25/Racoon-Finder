//! A small FTP server for tests, with its files in memory and with the bad habits of real ones. It begins in
//! text mode, as they do, and changes the ends of lines then. Only this computer can connect to it.

#![allow(
    dead_code,
    reason = "some of it is for those who measure, and some for the tests"
)]

use std::collections::{BTreeMap, HashSet};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::ops::Bound;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{HandshakeKind, ServerConfig, ServerConnection, StreamOwned, version};

pub const USER: &str = "teacher";
pub const PASSWORD: &str = "hunter2";

/// A word that is in every answer, and that nobody may see.
pub const ITS_WORDS: &str = "secret plans";

const NAS: &[u8] = include_bytes!("certs/nas.pem");
const OTHER: &[u8] = include_bytes!("certs/other.pem");

/// What the server does otherwise than a good one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Habit {
    NoFeatures,
    /// No MLSD and no MLST.
    NoFacts,
    /// It says that it has both, and has not.
    PromisesFacts,
    /// Of what is not there, MLST says no more than that it did not work.
    SaysNotWhy,
    NoUtf8,
    NoExtended,
    NoRest,
    NoSize,
    NoMdtm,
    /// PASV names the address of somebody else.
    WrongAddress,
    ReplacesNothing,
    /// It hides what begins with a dot, but from `LIST -a`.
    HidesDots,
    /// The folder itself and the one above it are in no list, also not with `-a`.
    ListsOnlyItems,
    /// It takes `-a` for a name.
    KnowsNoOptions,
    /// It takes an option for a name as well, and says in the list that there is no such file.
    ComplainsInLists,
    ListsLikeWindows,
    /// Its disk is full after a few bytes.
    IsFull,
    NoTls,
    /// Nothing newer than TLS 1.1.
    OldTls,
    OnlyTls12,
    /// A data connection has to go on with the TLS of the first one.
    WantsReuse,
    /// Somebody else answers at the port for data.
    OtherCertificateForData,
    StaysInTextMode,
    IsBusy,
    LongAnswers,
    EndlessAnswers,
    /// It keeps how much came and not what.
    KeepsNoContent,
}

/// How a file that somebody fetches breaks off in the middle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    Says(u32),
    /// All of it has come, also of one that comes here, and that is what it says to it.
    SaysAfterAll(u32),
    /// It says that this was all of it. With TLS the connection for data ends as if somebody had cut it.
    IsCut,
    /// Both connections are gone.
    IsGone,
    /// Nothing more comes, and nothing ends.
    FallsSilent,
}

#[derive(Clone)]
enum Node {
    Folder,
    File(Arc<Vec<u8>>),
    /// So many bytes that nobody has to keep.
    Long(u64),
    Link(Vec<u8>),
}

#[derive(Clone)]
struct Item {
    node: Node,
    modified: i64,
}

impl Item {
    fn size(&self) -> u64 {
        match &self.node {
            Node::File(content) => content.len() as u64,
            Node::Long(size) => *size,
            Node::Link(target) => target.len() as u64,
            Node::Folder => 4096,
        }
    }
}

#[derive(Default)]
struct State {
    /// By their paths, `/a/b`. The top folder is not in here.
    items: BTreeMap<Vec<u8>, Item>,
    habits: HashSet<Habit>,
    commands: Vec<Vec<u8>>,
    /// Of each data connection, whether its TLS went on with an earlier one.
    reused: Vec<bool>,
    zone: i64,
    late: Duration,
    breaks: Option<Break>,
    /// After how many bytes of a file that comes here both connections break.
    breaks_up: Option<usize>,
    silent_at: Option<&'static str>,
    /// What LIST and MLSD say, whatever is there.
    list: Option<Vec<u8>>,
    /// What it says to a wrong password.
    refusal: Option<(u32, &'static str)>,
    sockets: BTreeMap<u64, TcpStream>,
    next: u64,
}

type Shared = Arc<Mutex<State>>;

/// A socket that [`Ftpd::cut`] can shut, until this is dropped. Kept for longer, it would stay open.
struct Held {
    state: Shared,
    number: u64,
}

impl Held {
    fn new(state: &Shared, socket: &TcpStream) -> io::Result<Held> {
        let socket = socket.try_clone()?;
        let state = Arc::clone(state);
        let number = {
            let mut state = lock(&state);
            state.next += 1;
            let number = state.next;
            state.sockets.insert(number, socket);
            number
        };
        Ok(Held { state, number })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        lock(&self.state).sockets.remove(&self.number);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(since.as_secs()).unwrap()
}

/// The server. It ends when this is dropped.
pub struct Ftpd {
    pub port: u16,
    state: Shared,
    has_ended: Arc<AtomicBool>,
}

impl Drop for Ftpd {
    fn drop(&mut self) {
        self.has_ended.store(true, Ordering::SeqCst);
        self.cut();
        // So that it looks up.
        drop(TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)));
    }
}

impl Ftpd {
    pub fn start(habits: &[Habit]) -> Ftpd {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let state = State {
            habits: habits.iter().copied().collect(),
            ..State::default()
        };
        let server = Ftpd {
            port: listener.local_addr().unwrap().port(),
            state: Arc::new(Mutex::new(state)),
            has_ended: Arc::default(),
        };
        let (state, has_ended) = (Arc::clone(&server.state), Arc::clone(&server.has_ended));
        let has = |habit| habits.contains(&habit);
        let tls = Certificates {
            first: config(NAS, has(Habit::OnlyTls12)),
            data: has(Habit::OtherCertificateForData).then(|| config(OTHER, false)),
        };
        let tls = Arc::new(tls);
        thread::spawn(move || {
            while let Ok((socket, _)) = listener.accept() {
                if has_ended.load(Ordering::SeqCst) {
                    return;
                }
                let (state, tls) = (Arc::clone(&state), Arc::clone(&tls));
                thread::spawn(move || drop(Talk::new(socket, state, tls).go_on()));
            }
        });
        server
    }

    pub fn has(&self, habit: Habit) {
        lock(&self.state).habits.insert(habit);
    }

    pub fn has_not(&self, habit: Habit) {
        lock(&self.state).habits.remove(&habit);
    }

    /// Puts a file there, and the folders it is in.
    pub fn put(&self, path: impl AsRef<[u8]>, content: impl Into<Vec<u8>>) {
        self.add(path.as_ref(), Node::File(Arc::new(content.into())));
    }

    pub fn put_long(&self, path: &str, size: u64) {
        self.add(path.as_bytes(), Node::Long(size));
    }

    pub fn put_folder(&self, path: impl AsRef<[u8]>) {
        self.add(path.as_ref(), Node::Folder);
    }

    pub fn put_link(&self, path: &str, target: &str) {
        self.add(path.as_bytes(), Node::Link(target.as_bytes().to_vec()));
    }

    fn add(&self, path: &[u8], node: Node) {
        let mut state = lock(&self.state);
        let modified = now() - 3600;
        for (at, _) in path.iter().enumerate().filter(|(_, byte)| **byte == b'/') {
            let folder = Item {
                node: Node::Folder,
                modified,
            };
            if at > 0 {
                state.items.entry(path[..at].to_vec()).or_insert(folder);
            }
        }
        state.items.insert(path.to_vec(), Item { node, modified });
    }

    pub fn set_modified(&self, path: &str, time: i64) {
        let mut state = lock(&self.state);
        state.items.get_mut(path.as_bytes()).unwrap().modified = time;
    }

    pub fn modified(&self, path: &str) -> i64 {
        lock(&self.state).items[path.as_bytes()].modified
    }

    pub fn remove(&self, path: &str) {
        lock(&self.state).items.remove(path.as_bytes());
    }

    pub fn content(&self, path: impl AsRef<[u8]>) -> Option<Vec<u8>> {
        match &lock(&self.state).items.get(path.as_ref())?.node {
            Node::File(content) => Some(content.to_vec()),
            _ => None,
        }
    }

    pub fn paths(&self) -> Vec<Vec<u8>> {
        lock(&self.state).items.keys().cloned().collect()
    }

    pub fn commands(&self) -> Vec<String> {
        let state = lock(&self.state);
        let commands = state.commands.iter();
        commands
            .map(|command| String::from_utf8_lossy(command).into_owned())
            .collect()
    }

    /// How often `verb` came.
    pub fn count(&self, verb: &str) -> usize {
        let commands = self.commands();
        commands
            .iter()
            .filter(|command| command.split(' ').next() == Some(verb))
            .count()
    }

    pub fn forget_commands(&self) {
        lock(&self.state).commands.clear();
    }

    pub fn reused(&self) -> Vec<bool> {
        lock(&self.state).reused.clone()
    }

    /// Its clock is so many seconds ahead of the one in Greenwich.
    pub fn set_zone(&self, ahead: i64) {
        lock(&self.state).zone = ahead;
    }

    pub fn set_late(&self, late: Duration) {
        lock(&self.state).late = late;
    }

    pub fn breaks(&self, breaks: Option<Break>) {
        lock(&self.state).breaks = breaks;
    }

    pub fn breaks_up_after(&self, bytes: Option<usize>) {
        lock(&self.state).breaks_up = bytes;
    }

    /// It does not answer `verb`.
    pub fn is_silent_at(&self, verb: Option<&'static str>) {
        lock(&self.state).silent_at = verb;
    }

    pub fn lists(&self, list: impl Into<Vec<u8>>) {
        lock(&self.state).list = Some(list.into());
    }

    /// It says this to a wrong password.
    pub fn refuses_with(&self, code: u32, text: &'static str) {
        lock(&self.state).refusal = Some((code, text));
    }

    /// Breaks all its connections.
    pub fn cut(&self) {
        for socket in lock(&self.state).sockets.values() {
            drop(socket.shutdown(Shutdown::Both));
        }
    }
}

struct Certificates {
    first: Arc<ServerConfig>,
    data: Option<Arc<ServerConfig>>,
}

fn config(pem: &[u8], is_old: bool) -> Arc<ServerConfig> {
    #[allow(deprecated, reason = "as in the program")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let versions: &[_] = if is_old {
        &[&version::TLS12]
    } else {
        &[&version::TLS13, &version::TLS12]
    };
    let certificate = CertificateDer::from_pem_slice(pem).unwrap();
    let key = PrivateKeyDer::from_pem_slice(pem).unwrap();
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    // Each is good for one connection: who does not take the next one has none soon.
    config.send_tls13_tickets = 1;
    Arc::new(config)
}

/// The certificate of the server, and the other one.
pub fn certificates() -> [CertificateDer<'static>; 2] {
    [NAS, OTHER].map(|pem| CertificateDer::from_pem_slice(pem).unwrap())
}

enum Wire {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl Wire {
    fn socket(&self) -> &TcpStream {
        match self {
            Wire::Plain(socket) => socket,
            Wire::Tls(stream) => &stream.sock,
        }
    }

    /// Says that this was all, and hangs up.
    fn end(mut self) {
        if let Wire::Tls(stream) = &mut self {
            stream.conn.send_close_notify();
            drop(stream.flush());
        }
        drop(self.socket().shutdown(Shutdown::Write));
    }
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Wire::Plain(socket) => socket.read(buffer),
            Wire::Tls(stream) => stream.read(buffer),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Wire::Plain(socket) => socket.write(buffer),
            Wire::Tls(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Wire::Plain(_) => Ok(()),
            Wire::Tls(stream) => stream.flush(),
        }
    }
}

/// One connection.
struct Talk {
    _held: Held,
    wire: Option<Wire>,
    held: Vec<u8>,
    state: Shared,
    tls: Arc<Certificates>,
    user: Vec<u8>,
    is_in: bool,
    is_text: bool,
    hides_data: bool,
    folder: Vec<u8>,
    data: Option<TcpListener>,
    from: usize,
    renames: Option<Vec<u8>>,
}

type Done = io::Result<()>;

fn gone<T>() -> io::Result<T> {
    Err(ErrorKind::ConnectionAborted.into())
}

impl Talk {
    fn new(socket: TcpStream, state: Shared, tls: Arc<Certificates>) -> Talk {
        socket.set_nodelay(true).unwrap();
        Talk {
            _held: Held::new(&state, &socket).unwrap(),
            wire: Some(Wire::Plain(socket)),
            held: Vec::new(),
            state,
            tls,
            user: Vec::new(),
            is_in: false,
            is_text: true,
            hides_data: false,
            folder: b"/".to_vec(),
            data: None,
            from: 0,
            renames: None,
        }
    }

    fn has(&self, habit: Habit) -> bool {
        lock(&self.state).habits.contains(&habit)
    }

    fn send(&mut self, bytes: &[u8]) -> Done {
        let wire = self.wire.as_mut().ok_or(ErrorKind::NotConnected)?;
        wire.write_all(bytes)?;
        wire.flush()
    }

    fn say(&mut self, code: u32, text: &str) -> Done {
        let late = lock(&self.state).late;
        if !late.is_zero() {
            thread::sleep(late);
        }
        if self.has(Habit::EndlessAnswers) {
            loop {
                self.send(format!("{code}-{text} {ITS_WORDS}\r\n").as_bytes())?;
            }
        }
        if self.has(Habit::LongAnswers) {
            let more = format!("{code}-{text}\r\nof 300 files\r\n 230 is not the end\r\n\r\n");
            self.send(more.as_bytes())?;
        }
        self.send(format!("{code} {text} {ITS_WORDS}\r\n").as_bytes())
    }

    fn line(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if let Some(end) = self.held.iter().position(|byte| *byte == b'\n') {
                let mut line: Vec<u8> = self.held.drain(..=end).collect();
                line.truncate(end - usize::from(end > 0 && line[end - 1] == b'\r'));
                return Ok(line);
            }
            let (mut piece, wire) = ([0; 4096], self.wire.as_mut());
            let read = wire.ok_or(ErrorKind::NotConnected)?.read(&mut piece)?;
            if read == 0 {
                return gone();
            }
            self.held.extend_from_slice(&piece[..read]);
        }
    }

    fn go_on(&mut self) -> Done {
        if self.has(Habit::IsBusy) {
            return self.say(421, "Too many connections.");
        }
        self.say(220, "Ready.")?;
        loop {
            let line = self.line()?;
            lock(&self.state).commands.push(line.clone());
            let blank = line.iter().position(|byte| *byte == b' ');
            let (verb, rest) = line.split_at(blank.unwrap_or(line.len()));
            let verb = String::from_utf8_lossy(verb).into_owned();
            let rest = rest.get(1..).unwrap_or_default().to_vec();
            if lock(&self.state).silent_at == Some(verb.as_str()) {
                continue;
            }
            // A place in a file counts for the next command alone.
            let from = std::mem::take(&mut self.from);
            self.answer(&verb, &rest, from)?;
        }
    }

    fn answer(&mut self, verb: &str, rest: &[u8], from: usize) -> Done {
        match verb {
            "AUTH" => return self.turn_to_tls(),
            "PBSZ" => return self.say(200, "PBSZ=0"),
            "PROT" => {
                self.hides_data = rest == b"P";
                return self.say(200, "PROT");
            }
            "USER" => {
                self.user = rest.to_vec();
                return self.say(331, "Password?");
            }
            "PASS" => {
                let is_right = match self.user.as_slice() {
                    b"anonymous" => true,
                    user => user == USER.as_bytes() && rest == PASSWORD.as_bytes(),
                };
                self.is_in = is_right;
                let refusal = lock(&self.state).refusal;
                let (code, text) = refusal.unwrap_or((530, "Login incorrect."));
                return if is_right {
                    self.say(230, "Welcome.")
                } else {
                    self.say(code, text)
                };
            }
            "QUIT" => {
                self.say(221, "Bye.")?;
                return gone();
            }
            _ if !self.is_in => return self.say(530, "Please log in."),
            _ => {}
        }
        self.answer_in(verb, rest, from)
    }

    fn answer_in(&mut self, verb: &str, rest: &[u8], from: usize) -> Done {
        match verb {
            "TYPE" if self.has(Habit::StaysInTextMode) => self.say(504, "Only text."),
            "TYPE" => {
                self.is_text = rest != b"I";
                self.say(200, "Type set.")
            }
            "FEAT" => self.say_features(),
            "OPTS" | "NOOP" => self.say(200, "Ok."),
            "EPSV" if !self.has(Habit::NoExtended) => self.offer(true),
            "PASV" => self.offer(false),
            "REST" if !self.has(Habit::NoRest) => {
                self.from = String::from_utf8_lossy(rest).parse().unwrap_or(0);
                self.say(350, "Go on.")
            }
            "RETR" => self.give(rest, from),
            "STOR" => self.take(rest, from),
            "MLSD" if self.has_facts() => self.list_facts(rest),
            "LIST" => self.list(rest),
            "MLST" if self.has_facts() => match self.find(rest, false) {
                Some((path, item)) => {
                    let mut text = b"250-It is\r\n ".to_vec();
                    text.extend(facts(&item));
                    text.extend_from_slice(&path);
                    text.extend_from_slice(b"\r\n250 End\r\n");
                    thread::sleep(lock(&self.state).late);
                    self.send(&text)
                }
                None if self.has(Habit::SaysNotWhy) => self.say(550, "It did not work."),
                None => self.say(550, "No such file or directory."),
            },
            "SIZE" if !self.has(Habit::NoSize) => match self.find(rest, true) {
                Some((_, item)) if !matches!(item.node, Node::Folder) && !self.is_text => {
                    self.send_plain(213, &item.size().to_string())
                }
                _ => self.say(550, "Could not get file size."),
            },
            "MDTM" if !self.has(Habit::NoMdtm) => match self.find(rest, true) {
                Some((_, item)) => self.send_plain(213, &digits(item.modified)),
                None => self.say(550, "Could not get file time."),
            },
            "CWD" => match self.find(rest, true) {
                Some((path, item)) if matches!(item.node, Node::Folder) => {
                    self.folder = path;
                    self.say(250, "Ok.")
                }
                _ => self.say(550, "Failed to change directory."),
            },
            _ => self.change(verb, rest),
        }
    }

    fn change(&mut self, verb: &str, rest: &[u8]) -> Done {
        let path = self.absolute(rest);
        let there = self.find(rest, false).map(|(_, item)| item);
        let is_folder = matches!(there.as_ref().map(|it| &it.node), Some(Node::Folder));
        let has_parent = {
            let at = path.iter().rposition(|byte| *byte == b'/').unwrap_or(0);
            let above = self.find(&path[..at.max(1)], true);
            above.is_some_and(|(_, item)| matches!(item.node, Node::Folder))
        };
        let state = Arc::clone(&self.state);
        match verb {
            // As Windows does.
            "RMD" | "RNFR" if is_folder && self.folder.starts_with(&path) => {
                self.say(550, "It is in use.")
            }
            "MFMT" if !self.has(Habit::NoFacts) => {
                let (time, name) = rest.split_at(14);
                let Some((path, _)) = self.find(&name[1..], true) else {
                    return self.say(550, "No such file.");
                };
                let time = seconds(&String::from_utf8_lossy(time));
                lock(&state).items.get_mut(&path).unwrap().modified = time;
                self.say(213, "Modify set.")
            }
            "MKD" if there.is_none() && has_parent => {
                let (node, modified) = (Node::Folder, now());
                lock(&state).items.insert(path, Item { node, modified });
                self.say(257, "Created.")
            }
            "DELE" if there.is_some() && !is_folder => {
                lock(&state).items.remove(&path);
                self.say(250, "Gone.")
            }
            "RMD" if is_folder && below(&lock(&state).items, &path).is_empty() => {
                lock(&state).items.remove(&path);
                self.say(250, "Gone.")
            }
            "RNFR" if there.is_some() => {
                self.renames = Some(path);
                self.say(350, "To what?")
            }
            "RNTO" if there.is_some() && self.has(Habit::ReplacesNothing) => {
                self.say(550, "Rename failed.")
            }
            "RNTO" if has_parent => {
                let Some(old) = self.renames.take() else {
                    return self.say(503, "RNFR first.");
                };
                let mut state = lock(&state);
                let moved: Vec<Vec<u8>> = state.items.keys().cloned().collect();
                for from in moved {
                    let Some(rest) = from.strip_prefix(old.as_slice()) else {
                        continue;
                    };
                    if rest.is_empty() || rest[0] == b'/' {
                        let item = state.items.remove(&from).unwrap();
                        state.items.insert([&path, rest].concat(), item);
                    }
                }
                drop(state);
                self.say(250, "Renamed.")
            }
            "MFMT" if self.has(Habit::NoFacts) => self.say(500, "Unknown command."),
            "MFMT" | "MKD" | "DELE" | "RMD" | "RNFR" | "RNTO" => self.say(550, "It did not work."),
            _ => self.say(500, "Unknown command."),
        }
    }

    fn turn_to_tls(&mut self) -> Done {
        if self.has(Habit::NoTls) {
            return self.say(502, "Not here.");
        }
        self.say(234, "Go on.")?;
        let Some(Wire::Plain(socket)) = self.wire.take() else {
            return gone();
        };
        if self.has(Habit::OldTls) {
            // The alert that says so, once the other side has begun.
            (&socket).read_exact(&mut [0; 5])?;
            (&socket).write_all(&[21, 3, 1, 0, 2, 2, 70])?;
            drop(socket.shutdown(Shutdown::Write));
            drop((&socket).read_to_end(&mut Vec::new()));
            return gone();
        }
        let wire = shake_hands(&self.tls.first, socket)?;
        self.wire = Some(Wire::Tls(wire));
        Ok(())
    }

    fn has_facts(&self) -> bool {
        !self.has(Habit::NoFacts) && !self.has(Habit::PromisesFacts)
    }

    fn say_features(&mut self) -> Done {
        if self.has(Habit::NoFeatures) {
            return self.say(500, "Unknown command.");
        }
        let mut text = "211-Features:\r\n EPSV\r\n".to_owned();
        let all = [
            (Habit::NoFacts, " MLST type*;size*;modify*;\r\n MFMT\r\n"),
            (Habit::NoUtf8, " UTF8\r\n"),
            (Habit::NoRest, " REST STREAM\r\n"),
            (Habit::NoSize, " SIZE\r\n"),
            (Habit::NoMdtm, " MDTM\r\n"),
        ];
        for (_, line) in all.iter().filter(|(habit, _)| !self.has(*habit)) {
            text.push_str(line);
        }
        text.push_str("211 End\r\n");
        self.send(text.as_bytes())
    }

    /// As [`say`](Self::say), for what is read.
    fn send_plain(&mut self, code: u32, text: &str) -> Done {
        thread::sleep(lock(&self.state).late);
        self.send(format!("{code} {text}\r\n").as_bytes())
    }

    fn offer(&mut self, is_extended: bool) -> Done {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        self.data = Some(listener);
        if is_extended {
            return self.say(229, &format!("Extended (|||{port}|)"));
        }
        let host = if self.has(Habit::WrongAddress) {
            // Of a network that is in no house and on no map.
            "192,0,2,1"
        } else {
            "127,0,0,1"
        };
        let (high, low) = (port >> 8, port & 255);
        self.say(227, &format!("Passive ({host},{high},{low})."))
    }

    /// Takes the connection for data. None when it is not taken, which was said then.
    fn accept(&mut self) -> io::Result<Option<(Wire, Held)>> {
        let Some(listener) = self.data.take() else {
            self.say(425, "Use PASV first.")?;
            return Ok(None);
        };
        self.say(150, "Here it comes.")?;
        let socket = (0..5_000).find_map(|_| {
            let came = listener.accept().ok();
            if came.is_none() {
                thread::sleep(Duration::from_millis(1));
            }
            came.map(|(socket, _)| socket)
        });
        let Some(socket) = socket else {
            self.say(425, "Nobody came.")?;
            return Ok(None);
        };
        socket.set_nonblocking(false)?;
        let held = Held::new(&self.state, &socket)?;
        // What a connection costs from that far away, and the keys of TLS.
        let late = lock(&self.state).late;
        thread::sleep(if self.hides_data { late * 2 } else { late });
        if !self.hides_data {
            return Ok(Some((Wire::Plain(socket), held)));
        }
        let config = self.tls.data.as_ref().unwrap_or(&self.tls.first);
        let Ok(wire) = shake_hands(config, socket) else {
            self.say(425, "No TLS there.")?;
            return Ok(None);
        };
        let is_reused = wire.conn.handshake_kind() == Some(HandshakeKind::Resumed);
        lock(&self.state).reused.push(is_reused);
        if !is_reused && self.has(Habit::WantsReuse) {
            Wire::Tls(wire).end();
            self.say(522, "The session has to be used again.")?;
            return Ok(None);
        }
        Ok(Some((Wire::Tls(wire), held)))
    }

    fn give(&mut self, path: &[u8], from: usize) -> Done {
        let item = self.find(path, true).map(|(_, item)| item);
        let content = match item.map(|item| item.node) {
            Some(Node::File(content)) => Piece::Of(content),
            Some(Node::Long(size)) => Piece::Long(size),
            _ => return self.say(550, "Failed to open file."),
        };
        let Some((mut wire, _held)) = self.accept()? else {
            return Ok(());
        };
        let breaks = lock(&self.state).breaks;
        let sent = match content {
            Piece::Long(size) => send_long(&mut wire, size.saturating_sub(from as u64)),
            Piece::Of(content) => {
                let content = &content[from.min(content.len())..];
                let content = if self.is_text {
                    with_ends(content, true)
                } else {
                    content.to_vec()
                };
                let half = half_of(content.len(), breaks);
                wire.write_all(&content[..half]).and_then(|()| wire.flush())
            }
        };
        if sent.is_err() {
            return self.say(426, "Broken.");
        }
        self.end(wire, breaks)
    }

    /// Ends what was sent in `wire`, which is half of it when it `breaks`.
    fn end(&mut self, mut wire: Wire, breaks: Option<Break>) -> Done {
        match breaks {
            None => {
                wire.end();
                self.say(226, "Done.")
            }
            Some(Break::Says(code) | Break::SaysAfterAll(code)) => {
                wire.end();
                self.say(code, "Broken.")
            }
            Some(Break::IsCut) => {
                drop(wire.socket().shutdown(Shutdown::Write));
                self.say(226, "Done.")
            }
            Some(Break::IsGone) => {
                wire.end();
                gone()
            }
            Some(Break::FallsSilent) => {
                // Until the other side hangs up.
                drop(wire.read(&mut [0]));
                Ok(())
            }
        }
    }

    fn take(&mut self, name: &[u8], from: usize) -> Done {
        let path = match self.find(name, true) {
            Some((_, item)) if matches!(item.node, Node::Folder) => {
                return self.say(550, "Is a directory.");
            }
            Some((path, _)) => path,
            None => self.absolute(name),
        };
        let Some((mut wire, _held)) = self.accept()? else {
            return Ok(());
        };
        if lock(&self.state).breaks == Some(Break::FallsSilent) {
            // It takes nothing, until the other side hangs up.
            let line = self.wire.as_mut().ok_or(ErrorKind::NotConnected)?;
            drop(line.read(&mut [0]));
            return gone();
        }
        let breaks_up = lock(&self.state).breaks_up;
        let is_full = self.has(Habit::IsFull);
        let keeps_all = !self.has(Habit::KeepsNoContent);
        let (mut came, mut count) = (Vec::new(), 0);
        let mut piece = vec![0; 64 * 1024];
        let ended = loop {
            let most = breaks_up.map_or(piece.len(), |most| (most - count).min(piece.len()));
            if most == 0 {
                break gone();
            }
            match wire.read(&mut piece[..most]) {
                Ok(0) => break Ok(()),
                Ok(read) => {
                    count += read;
                    if keeps_all {
                        came.extend_from_slice(&piece[..read]);
                    }
                    if is_full && count > 100 {
                        break Err(ErrorKind::StorageFull.into());
                    }
                }
                Err(error) => break Err(error),
            }
        };
        if self.is_text {
            came = with_ends(&came, false);
        }
        let mut state = lock(&self.state);
        let old = match state.items.get(&path).map(|item| &item.node) {
            Some(Node::File(old)) => old.to_vec(),
            _ => Vec::new(),
        };
        let node = if keeps_all {
            // What was there before and after stays.
            let mut content = old[..from.min(old.len())].to_vec();
            content.extend(came);
            if from > 0 && old.len() > content.len() {
                content.extend_from_slice(&old[content.len()..]);
            }
            Node::File(Arc::new(content))
        } else {
            Node::Long(count as u64)
        };
        let modified = now();
        state.items.insert(path, Item { node, modified });
        drop(state);
        let breaks = lock(&self.state).breaks;
        match ended {
            Ok(()) => self.end(wire, breaks),
            Err(error) if error.kind() == ErrorKind::StorageFull => {
                drop(wire.socket().shutdown(Shutdown::Both));
                self.say(452, "No space left.")
            }
            // As it is with TLS when nobody said that this was all.
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => self.say(426, "Broken."),
            Err(error) => {
                drop(wire.socket().shutdown(Shutdown::Both));
                let first = self.wire.as_ref().map(Wire::socket);
                first.map(|socket| socket.shutdown(Shutdown::Both));
                Err(error)
            }
        }
    }

    fn list_facts(&mut self, path: &[u8]) -> Done {
        let list = lock(&self.state).list.clone();
        if let Some(list) = list {
            return self.send_list(&list);
        }
        let Some((path, item)) = self.find(path, true) else {
            return self.say(550, "No such directory.");
        };
        if !matches!(item.node, Node::Folder) {
            return self.say(501, "Not a directory.");
        }
        let mut text = b"type=cdir;modify=20260101000000; ".to_vec();
        text.extend_from_slice(&path);
        text.extend_from_slice(b"\r\n");
        for (name, item) in below(&lock(&self.state).items, &path) {
            text.extend(facts(&item));
            text.extend(name);
            text.extend_from_slice(b"\r\n");
        }
        self.send_list(&text)
    }

    fn send_list(&mut self, text: &[u8]) -> Done {
        let Some((mut wire, _held)) = self.accept()? else {
            return Ok(());
        };
        let breaks = lock(&self.state).breaks;
        let half = half_of(text.len(), breaks);
        drop(wire.write_all(&text[..half]).and_then(|()| wire.flush()));
        self.end(wire, breaks)
    }

    fn list(&mut self, rest: &[u8]) -> Done {
        let list = lock(&self.state).list.clone();
        if let Some(list) = list {
            return self.send_list(&list);
        }
        if rest == b"-a" && self.has(Habit::ComplainsInLists) {
            return self.send_list(b"ls: -a: No such file or directory\r\n");
        }
        let has_option = rest.starts_with(b"-") && !self.has(Habit::KnowsNoOptions);
        let (shows_all, rest) = (
            has_option || !self.has(Habit::HidesDots),
            if has_option { &b""[..] } else { rest },
        );
        let zone = lock(&self.state).zone;
        let is_windows = self.has(Habit::ListsLikeWindows);
        let lists_only_items = self.has(Habit::ListsOnlyItems);
        // A shell would look for names like that, and find none.
        if rest.iter().any(|byte| b"*?[]{}".contains(byte)) {
            return self.send_list(b"");
        }
        let folder = self.folder.clone();
        let path = if rest.is_empty() { &folder[..] } else { rest };
        let mut text = Vec::new();
        let mut line = |name: &[u8], item: &Item| {
            text.extend(listed(name, item, zone, is_windows));
            text.extend_from_slice(b"\r\n");
        };
        match self.find(path, false) {
            // As a shell shows it: with the path that was asked for.
            Some((_, item)) if !matches!(item.node, Node::Folder) => line(path, &item),
            Some((path, item)) => {
                if has_option && !lists_only_items {
                    line(b".", &item);
                    line(b"..", &item);
                }
                for (name, item) in below(&lock(&self.state).items, &path) {
                    if shows_all || !name.starts_with(b".") {
                        line(&name, &item);
                    }
                }
            }
            None => return self.say(450, "No such file or directory."),
        }
        self.send_list(&text)
    }

    fn absolute(&self, path: &[u8]) -> Vec<u8> {
        let path = if path.starts_with(b"/") {
            path.to_vec()
        } else {
            [&self.folder, &b"/"[..], path].concat()
        };
        tidied(&path)
    }

    /// What is at `path`, and where that is once the links on the way are followed.
    fn find(&self, path: &[u8], follows: bool) -> Option<(Vec<u8>, Item)> {
        let state = lock(&self.state);
        let mut path = self.absolute(path);
        'links: for _ in 0..20 {
            if path == b"/" {
                let (node, modified) = (Node::Folder, 0);
                return Some((path, Item { node, modified }));
            }
            let ends = path.iter().enumerate().skip(1);
            let mut ends: Vec<usize> = ends.filter(|(_, it)| **it == b'/').map(|it| it.0).collect();
            ends.push(path.len());
            for end in ends {
                let item = state.items.get(&path[..end])?;
                if end == path.len() && !follows {
                    return Some((path, item.clone()));
                }
                if let Node::Link(target) = &item.node {
                    let above = path[..end].iter().rposition(|byte| *byte == b'/')?;
                    let above = if target.starts_with(b"/") { 0 } else { above };
                    path = tidied(&[&path[..above], b"/", target, &path[end..]].concat());
                    continue 'links;
                }
                if end == path.len() {
                    return Some((path, item.clone()));
                }
            }
        }
        None
    }
}

enum Piece {
    Of(Arc<Vec<u8>>),
    Long(u64),
}

fn half_of(len: usize, breaks: Option<Break>) -> usize {
    match breaks {
        None | Some(Break::SaysAfterAll(_)) => len,
        Some(_) => len / 2,
    }
}

fn send_long(wire: &mut Wire, size: u64) -> Done {
    let (piece, mut left) = (vec![7; 256 * 1024], size);
    while left > 0 {
        let most = usize::try_from(left).unwrap_or(usize::MAX).min(piece.len());
        wire.write_all(&piece[..most])?;
        left -= most as u64;
    }
    wire.flush()
}

fn shake_hands(
    config: &Arc<ServerConfig>,
    socket: TcpStream,
) -> io::Result<Box<StreamOwned<ServerConnection, TcpStream>>> {
    socket.set_nodelay(true)?;
    let conn = ServerConnection::new(Arc::clone(config)).map_err(io::Error::other)?;
    let mut stream = StreamOwned::new(conn, socket);
    while stream.conn.is_handshaking() || stream.conn.wants_write() {
        stream.conn.complete_io(&mut stream.sock)?;
    }
    Ok(Box::new(stream))
}

/// `path` without `.`, `..` and blanks between its `/`.
fn tidied(path: &[u8]) -> Vec<u8> {
    let mut names: Vec<&[u8]> = Vec::new();
    for name in path.split(|byte| *byte == b'/') {
        match name {
            b"" | b"." => {}
            b".." => drop(names.pop()),
            name => names.push(name),
        }
    }
    [b"/", names.join(&b'/').as_slice()].concat()
}

/// The names in the folder `path`.
fn below(items: &BTreeMap<Vec<u8>, Item>, path: &[u8]) -> Vec<(Vec<u8>, Item)> {
    let mut top = path.to_vec();
    if !top.ends_with(b"/") {
        top.push(b'/');
    }
    let range = (Bound::Excluded(top.clone()), Bound::Unbounded);
    let inside = items
        .range(range)
        .take_while(|(at, _)| at.starts_with(&top));
    inside
        .map(|(at, item)| (at[top.len()..].to_vec(), item.clone()))
        .filter(|(name, _)| !name.contains(&b'/'))
        .collect()
}

/// The ends of lines in text mode: as they go over the line, or as they are here.
fn with_ends(content: &[u8], goes_out: bool) -> Vec<u8> {
    let mut changed = Vec::with_capacity(content.len());
    for (at, byte) in content.iter().enumerate() {
        match byte {
            b'\n' if goes_out => changed.extend_from_slice(b"\r\n"),
            b'\r' if !goes_out && content.get(at + 1) == Some(&b'\n') => {}
            byte => changed.push(*byte),
        }
    }
    changed
}

fn facts(item: &Item) -> Vec<u8> {
    let (kind, modified) = (&item.node, digits(item.modified));
    let kind = match kind {
        Node::Folder => b"dir".to_vec(),
        Node::Link(target) => [b"OS.unix=slink:", target.as_slice()].concat(),
        _ => b"file".to_vec(),
    };
    let rest = format!(";size={};modify={modified}; ", item.size());
    [b"type=", kind.as_slice(), rest.as_bytes()].concat()
}

/// A line of LIST, by a clock that is `zone` seconds ahead.
fn listed(name: &[u8], item: &Item, zone: i64, is_windows: bool) -> Vec<u8> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let time = digits(item.modified + zone);
    let (year, month, day) = (&time[..4], &time[4..6], &time[6..8]);
    let (hour, minute) = (&time[8..10], &time[10..12]);
    let line = if is_windows {
        let size = match item.node {
            Node::Folder => "<DIR>         ".to_owned(),
            _ => item.size().to_string(),
        };
        let half = hour.parse::<u32>().unwrap();
        let (hour, half) = ((half + 11) % 12 + 1, if half < 12 { "AM" } else { "PM" });
        format!("{month}-{day}-{year}  {hour:02}:{minute}{half} {size:>20} ")
    } else {
        let rights = match item.node {
            Node::Folder => "drwxr-xr-x",
            Node::Link(_) => "lrwxrwxrwx",
            _ => "-rw-r--r--",
        };
        let month = MONTHS[month.parse::<usize>().unwrap() - 1];
        let is_recent = (0..182 * 86_400).contains(&(now() - item.modified));
        let time = if is_recent {
            format!("{hour}:{minute}")
        } else {
            format!(" {year}")
        };
        let size = item.size();
        format!("{rights}    1 teacher  staff    {size:>8} {month} {day} {time} ")
    };
    let target = match &item.node {
        Node::Link(target) => [b" -> ", target.as_slice()].concat(),
        _ => Vec::new(),
    };
    [line.as_bytes(), name, &target].concat()
}

/// A moment as FTP writes it. Counted day by day: the code of the program is not to check itself.
pub fn digits(time: i64) -> String {
    let (mut days, second) = (time.div_euclid(86_400), time.rem_euclid(86_400));
    let (mut year, mut month) = (1970, 0);
    while days >= long(year, month) {
        days -= long(year, month);
        month += 1;
        if month == 12 {
            (year, month) = (year + 1, 0);
        }
    }
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    let (month, day) = (month + 1, days + 1);
    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}")
}

fn long(year: i64, month: usize) -> i64 {
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month] + i64::from(is_leap && month == 1)
}

pub fn seconds(digits: &str) -> i64 {
    let part = |from: usize, to: usize| digits[from..to].parse::<i64>().unwrap();
    let (year, month) = (part(0, 4), usize::try_from(part(4, 6)).unwrap() - 1);
    let years = (1970..year).flat_map(|year| (0..12).map(move |month| long(year, month)));
    let months = (0..month).map(|month| long(year, month));
    let days = years.chain(months).sum::<i64>() + part(6, 8) - 1;
    ((days * 24 + part(8, 10)) * 60 + part(10, 12)) * 60 + part(12, 14)
}
