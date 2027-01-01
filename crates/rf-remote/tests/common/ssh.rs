//! A server of SFTP over a temporary folder, for tests. It listens on this computer alone and does as it is
//! told: it lets in whom it should, and answers late, in another order, with half of it, or not at all.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::{self, FileTimes, OpenOptions};
use std::future::pending;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rf_remote::profile::Print;
use rf_remote::testkit::{ITS_WORDS, PASSWORD};
use russh::keys::{HashAlg, PrivateKey, PublicKey, decode_secret_key};
use russh::server::{
    self, Auth, ChannelOpenHandle, Config, Msg, Response, Session, VerifiedPublicKey,
};
use russh::{Channel, ChannelId, ChannelMsg, ChannelOpenFailure, MethodKind, MethodSet};
use russh_sftp::protocol::{
    Attrs, Data, ExtendedReply, File as Listed, FileAttributes, Handle, Name, OpenFlags, Packet,
    Version,
};
use tempfile::TempDir;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

/// The keys it can have.
pub const ITS_KEY: &str = include_str!("../keys/server");
pub const OTHER_KEY: &str = include_str!("../keys/other_server");

/// How many names come at once, as with `OpenSSH`.
const BATCH: usize = 100;

/// What it does otherwise than it should.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Habit {
    /// Answers nothing from now on.
    Silent,
    /// Sends one byte after the other, slowly.
    Drips,
    /// Answers what came together from the last to the first.
    Mixes,
    /// Gives at most so many bytes of what somebody reads at once.
    Short(usize),
    /// Gives a byte more than it was asked for.
    Long,
    /// Gives nothing where something is to be read, and does not say that this is the end.
    Empty,
    /// Hangs up after so many bytes of files.
    BreaksOff(u64),
    /// Never answers what is to be read or written at this place.
    Forgets(u64),
    /// Takes nothing at this place or after it: its disk is full.
    Full(u64),
    /// Answers everything with this number.
    Says(u32),
    /// Says that every file is so long.
    Lies(u64),
    /// Its lists have no end.
    ListsForEver,
    /// Ends a list with an empty one.
    ListsNothing,
    /// Does not say what an item is, but in the line for people.
    TellsNoMode,
    /// Has no command for that.
    NoPosixRename,
    NoLimits,
    NoRoom,
    /// Has no files to show.
    NoSftp,
    /// Lets in everybody.
    Open,
    /// The password, or the key, is not enough.
    WantsMore,
    /// Hangs up on who tries to sign in like this, without a word.
    HangsUpAt(&'static str),
    /// Never says what it thinks of a password.
    KeepsToItself,
    /// Says goodbye to whoever tries something after he tried it with nothing.
    SaysGoodbye,
    /// Does not say whether there is room for one more channel. It says so once it has left this off.
    KeepsWaiting,
}

/// What it goes by.
pub struct Rules {
    pub key: &'static str,
    /// How one can sign in.
    pub methods: Vec<MethodKind>,
    /// Who can sign in with a key.
    pub friend: Option<&'static str>,
    /// What it asks, one round after the other. The `bool` is whether the answer can be seen.
    pub questions: Vec<Vec<(&'static str, bool)>>,
    pub habits: Vec<Habit>,
    /// How late each answer comes.
    pub late: Duration,
    pub most_channels: usize,
    /// Names that are in every list as well.
    pub names: Vec<Vec<u8>>,
}

/// What it has seen.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub connections: usize,
    /// How many of them are there now.
    pub open_connections: usize,
    /// How somebody has tried to sign in.
    pub tries: Vec<&'static str>,
    /// How often it was told a password, in whatever way.
    pub passwords: usize,
    pub logins: usize,
    pub channels: usize,
    /// How many of them are there now.
    pub open_channels: usize,
    /// How many it has given that nobody has closed, whether or not files were asked for there.
    pub held_channels: usize,
    pub commands: Vec<&'static str>,
}

struct State {
    root: TempDir,
    rules: Mutex<Rules>,
    seen: Mutex<Seen>,
    ends: Mutex<Vec<AbortHandle>>,
}

pub struct SshServer {
    state: Arc<State>,
    address: SocketAddr,
    /// It goes with the server, and everything that runs in it.
    _runtime: Runtime,
}

impl SshServer {
    pub fn new() -> SshServer {
        Self::at(Ipv4Addr::LOCALHOST.into()).unwrap()
    }

    /// One that listens on `address`, which not every computer has.
    pub fn at(address: IpAddr) -> io::Result<SshServer> {
        let listener = TcpListener::bind((address, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let state = Arc::new(State {
            root: TempDir::new()?,
            rules: Mutex::new(Rules {
                key: ITS_KEY,
                methods: vec![MethodKind::Password],
                friend: None,
                questions: Vec::new(),
                habits: Vec::new(),
                late: Duration::ZERO,
                most_channels: 10,
                names: Vec::new(),
            }),
            seen: Mutex::default(),
            ends: Mutex::default(),
        });
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let it = Arc::clone(&state);
        runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            while let Ok((socket, _)) = listener.accept().await {
                let here = Here::new(&it);
                let (config, peer) = (it.config(), Peer::new(&it));
                let talk = tokio::spawn(async move {
                    let _here = here;
                    socket.set_nodelay(true).unwrap();
                    let started = server::start_stream(Arc::new(config), socket, peer).await;
                    if let Ok((_, talk)) = started {
                        drop(talk.await);
                    }
                });
                lock(&it.ends).push(talk.abort_handle());
            }
        });
        Ok(SshServer {
            state,
            address,
            _runtime: runtime,
        })
    }

    pub fn host(&self) -> String {
        self.address.ip().to_string()
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// Its folder on this disk.
    pub fn root(&self) -> &Path {
        self.state.root.path()
    }

    pub fn rules(&self) -> MutexGuard<'_, Rules> {
        lock(&self.state.rules)
    }

    pub fn take_up(&self, habit: Habit) {
        self.rules().habits.push(habit);
    }

    pub fn leave_off(&self) {
        self.rules().habits.clear();
    }

    pub fn seen(&self) -> Seen {
        lock(&self.state.seen).clone()
    }

    /// How often it was told to do this.
    pub fn count(&self, command: &str) -> usize {
        let seen = lock(&self.state.seen);
        seen.commands.iter().filter(|one| **one == command).count()
    }

    /// Hangs up on everybody.
    pub fn cut(&self) {
        self.state.cut();
    }

    pub fn print(&self) -> Print {
        let key = decode_secret_key(self.rules().key, None).unwrap();
        let print = key.public_key().fingerprint(HashAlg::Sha256);
        Print(print.sha256().unwrap())
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl State {
    fn config(&self) -> Config {
        let rules = lock(&self.rules);
        let key: PrivateKey = decode_secret_key(rules.key, None).unwrap();
        let mut config = Config::default();
        config.keys = vec![key];
        config.methods = MethodSet::from(rules.methods.as_slice());
        config.auth_rejection_time = Duration::ZERO;
        if rules.habits.contains(&Habit::SaysGoodbye) {
            config.max_auth_attempts = 1;
        }
        config
    }

    fn has(&self, habit: Habit) -> bool {
        lock(&self.rules).habits.contains(&habit)
    }

    /// What the first habit says that `says` knows.
    fn habit<T>(&self, says: impl Fn(Habit) -> Option<T>) -> Option<T> {
        lock(&self.rules).habits.iter().copied().find_map(says)
    }

    fn cut(&self) {
        for end in lock(&self.ends).drain(..) {
            end.abort();
        }
    }
}

/// Counts a connection for as long as it is there.
struct Here(Arc<State>);

impl Here {
    fn new(state: &Arc<State>) -> Here {
        let mut seen = lock(&state.seen);
        seen.connections += 1;
        seen.open_connections += 1;
        Here(Arc::clone(state))
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        lock(&self.0.seen).open_connections -= 1;
    }
}

/// Somebody who has connected to it.
struct Peer {
    state: Arc<State>,
    /// Those nobody has asked for files yet.
    channels: HashMap<ChannelId, Channel<Msg>>,
    held: Held,
    round: usize,
}

/// The channels that somebody has and has not closed.
struct Held(Arc<State>, HashSet<ChannelId>);

impl Held {
    fn change(&mut self, change: impl FnOnce(&mut HashSet<ChannelId>)) {
        let before = self.1.len();
        change(&mut self.1);
        let mut seen = lock(&self.0.seen);
        seen.held_channels = seen.held_channels + self.1.len() - before;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.change(HashSet::clear);
    }
}

impl Peer {
    fn new(state: &Arc<State>) -> Peer {
        Peer {
            state: Arc::clone(state),
            channels: HashMap::new(),
            held: Held(Arc::clone(state), HashSet::new()),
            round: 0,
        }
    }

    /// Somebody tries to sign in like this.
    fn tries(&self, how: &'static str) -> Result<(), russh::Error> {
        lock(&self.state.seen).tries.push(how);
        self.stays(how)
    }

    /// Fails where it hangs up now, which is all that the other side hears of it.
    fn stays(&self, how: &'static str) -> Result<(), russh::Error> {
        if self.state.has(Habit::HangsUpAt(how)) {
            return Err(russh::Error::Disconnect);
        }
        Ok(())
    }

    /// Takes note of a password that it was told.
    async fn is_told(&self, passwords: usize) {
        lock(&self.state.seen).passwords += passwords;
        if passwords > 0 && self.state.has(Habit::KeepsToItself) {
            pending::<()>().await;
        }
    }

    fn lets_in(&self, is_right: bool) -> Auth {
        if is_right && !self.state.has(Habit::WantsMore) {
            lock(&self.state.seen).logins += 1;
            return Auth::Accept;
        }
        Auth::Reject {
            proceed_with_methods: None,
            partial_success: is_right,
        }
    }
}

#[allow(
    clippy::unused_async_trait_impl,
    reason = "the trait has them so, and some have to wait"
)]
impl server::Handler for Peer {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        self.tries("none")?;
        let is_open = self.state.has(Habit::Open);
        Ok(if is_open {
            self.lets_in(true)
        } else {
            Auth::reject()
        })
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.is_told(1).await;
        self.tries("password")?;
        Ok(self.lets_in(user == "teacher" && password == PASSWORD))
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.tries("key")?;
        let friend = lock(&self.state.rules).friend;
        let friend = friend.map(|friend| PublicKey::from_openssh(friend).unwrap());
        let knows = friend.is_some_and(|friend| friend.key_data() == key.public_key.key_data());
        // A signature with SHA-1 is none.
        let is_old = key.algorithm.to_string() == "ssh-rsa";
        Ok(self.lets_in(user == "teacher" && knows && !is_old))
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        if let Some(response) = response {
            let answers: Vec<_> = response.collect();
            let told = answers.iter().filter(|one| one[..] == *PASSWORD.as_bytes());
            let told = told.count();
            self.is_told(told).await;
            self.stays("answer")?;
            let asked = lock(&self.state.rules).questions[self.round].len();
            self.round += 1;
            if answers.len() != asked || asked > 0 && told == 0 {
                return Ok(self.lets_in(false));
            }
        } else {
            self.tries("keyboard")?;
            self.round = 0;
        }
        let questions = lock(&self.state.rules).questions.get(self.round).cloned();
        let Some(questions) = questions else {
            return Ok(self.lets_in(self.round > 0));
        };
        let prompts = questions
            .into_iter()
            .map(|(text, echo)| (text.into(), echo));
        Ok(Auth::Partial {
            name: Cow::Borrowed(ITS_WORDS),
            instructions: Cow::Borrowed(ITS_WORDS),
            prompts: prompts.collect(),
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let most = lock(&self.state.rules).most_channels;
        if lock(&self.state.seen).open_channels >= most {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        }
        lock(&self.state.seen).channels += 1;
        let id = channel.id();
        self.held.change(|held| held.extend([id]));
        self.channels.insert(id, channel);
        if !self.state.has(Habit::KeepsWaiting) {
            reply.accept().await;
            return Ok(());
        }
        lock(&self.state.seen).commands.push("channel");
        let state = Arc::clone(&self.state);
        tokio::spawn(async move {
            while state.has(Habit::KeepsWaiting) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            reply.accept().await;
        });
        Ok(())
    }

    async fn channel_close(&mut self, id: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.channels.remove(&id);
        self.held.change(|held| held.retain(|one| *one != id));
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.remove(&id);
        match channel {
            Some(channel) if name == "sftp" && !self.state.has(Habit::NoSftp) => {
                session.channel_success(id)?;
                tokio::spawn(serve(channel, Arc::clone(&self.state)));
            }
            _ => {
                lock(&self.state.seen).commands.push("no files");
                session.channel_failure(id)?;
            }
        }
        Ok(())
    }
}

/// Answers what comes on `channel` until it is closed.
async fn serve(channel: Channel<Msg>, state: Arc<State>) {
    let (mut hears, says) = channel.split();
    let (tell, mut told) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
    let it = Arc::clone(&state);
    tokio::spawn(async move {
        while let Some((due, mut answer)) = told.recv().await {
            tokio::time::sleep_until(due.into()).await;
            while it.has(Habit::Drips) && answer.len() > 1 {
                let rest = answer.split_off(1);
                drop(says.data_bytes(std::mem::replace(&mut answer, rest)).await);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if says.data_bytes(answer).await.is_err() {
                break;
            }
        }
        drop(says.close().await);
    });
    lock(&state.seen).open_channels += 1;
    let (mut files, mut came) = (Files::new(&state), Vec::new());
    let mut held: Vec<Vec<u8>> = Vec::new();
    let say = |answer| drop(tell.send((Instant::now() + lock(&state.rules).late, answer)));
    loop {
        // What it holds back it gives when nothing more comes, or nobody would ever go on.
        let patience = Duration::from_millis(if held.is_empty() { 60_000 } else { 20 });
        let Ok(message) = tokio::time::timeout(patience, hears.wait()).await else {
            held.drain(..).rev().for_each(&say);
            continue;
        };
        match message {
            Some(ChannelMsg::Data { data }) => came.extend_from_slice(&data),
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => break,
            Some(_) => continue,
        }
        while let Some(request) = next(&mut came) {
            let Some(answer) = files.answer(request) else {
                continue;
            };
            if state.has(Habit::Mixes) {
                held.push(answer);
            } else {
                say(answer);
            }
        }
    }
    lock(&state.seen).open_channels -= 1;
}

/// Takes the next whole packet out of what came.
fn next(came: &mut Vec<u8>) -> Option<Packet> {
    let len = u32::from_be_bytes(*came.first_chunk()?) as usize;
    let packet = came.get(4..4 + len)?.to_vec();
    came.drain(..4 + len);
    // The type of its bytes is one of a crate that this one has not.
    let ChannelMsg::Data { mut data } = (ChannelMsg::Data {
        data: packet.into(),
    }) else {
        return None;
    };
    Some(Packet::try_from(&mut data).unwrap())
}

fn packed(packet: Packet) -> Vec<u8> {
    let data = packet.try_into().unwrap();
    match (ChannelMsg::Data { data }) {
        ChannelMsg::Data { data } => data.to_vec(),
        _ => Vec::new(),
    }
}

/// A status by its number, which the crate would make a known one of.
fn status(id: u32, number: u32) -> Vec<u8> {
    let words = ITS_WORDS.as_bytes();
    let mut packet = vec![101];
    for number in [id, number, u32::try_from(words.len()).unwrap()] {
        packet.extend_from_slice(&number.to_be_bytes());
    }
    packet.extend_from_slice(words);
    packet.extend_from_slice(&[0; 4]);
    let mut all = u32::try_from(packet.len()).unwrap().to_be_bytes().to_vec();
    all.append(&mut packet);
    all
}

enum Open {
    File(fs::File),
    Folder(Vec<Listed>),
}

/// What one channel works on.
struct Files {
    state: Arc<State>,
    open: HashMap<Vec<u8>, Open>,
    next: u32,
    /// How many bytes of files went to and fro.
    bytes: u64,
}

/// An answer, or the number that says why there is none.
type Answer = Result<Packet, u32>;

const OK: Answer = Err(0);

/// As `OpenSSH` tells it.
fn number(error: &io::Error) -> u32 {
    match error.kind() {
        io::ErrorKind::NotFound => 2,
        io::ErrorKind::PermissionDenied => 3,
        io::ErrorKind::Unsupported => 8,
        _ => 4,
    }
}

impl Files {
    fn new(state: &Arc<State>) -> Files {
        Files {
            state: Arc::clone(state),
            open: HashMap::new(),
            next: 0,
            bytes: 0,
        }
    }

    fn answer(&mut self, request: Packet) -> Option<Vec<u8>> {
        let (id, name) = (request.get_request_id(), name_of(&request));
        lock(&self.state.seen).commands.push(name);
        let place = match &request {
            Packet::Read(read) => Some(read.offset),
            Packet::Write(write) => Some(write.offset),
            _ => None,
        };
        let forgets = place.is_some_and(|place| self.state.has(Habit::Forgets(place)));
        if self.state.has(Habit::Silent) || forgets {
            return None;
        }
        let is_first = matches!(request, Packet::Init(_));
        let says = |habit| match habit {
            Habit::Says(number) if !is_first => Some(number),
            _ => None,
        };
        if let Some(number) = self.state.habit(says) {
            return Some(status(id, number));
        }
        let most = |habit| match habit {
            Habit::BreaksOff(most) => Some(most),
            _ => None,
        };
        if self.state.habit(most).is_some_and(|most| self.bytes > most) {
            self.state.cut();
            return None;
        }
        Some(match self.done(request) {
            Ok(packet) => packed(packet),
            Err(number) => status(id, number),
        })
    }

    fn done(&mut self, request: Packet) -> Answer {
        let told = |done: io::Result<()>| done.map_or_else(|error| Err(number(&error)), |()| OK);
        match request {
            Packet::Init(_) => Ok(self.hello()),
            Packet::Open(open) => {
                let path = self.path(open.filename.as_bytes());
                self.open_file(open.id, &path, open.pflags)
            }
            Packet::Close(close) => {
                let was_there = self.open.remove(close.handle.as_bytes());
                was_there.map_or(Err(4), |_| OK)
            }
            Packet::Read(read) => self.read(read.id, read.handle.as_bytes(), read.offset, read.len),
            Packet::Write(write) => self.write(write.handle.as_bytes(), write.offset, &write.data),
            Packet::Stat(at) => self.look(at.id, fs::metadata(self.path(at.path.as_bytes()))),
            Packet::Lstat(at) => {
                self.look(at.id, fs::symlink_metadata(self.path(at.path.as_bytes())))
            }
            Packet::Fstat(at) => match self.open.get(at.handle.as_bytes()) {
                Some(Open::File(file)) => self.look(at.id, file.metadata()),
                _ => Err(4),
            },
            Packet::SetStat(set) => {
                let path = self.path(set.path.as_bytes());
                let file = OpenOptions::new().write(true).open(path);
                told(file.and_then(|file| change(&file, &set.attrs)))
            }
            Packet::FSetStat(set) => match self.open.get(set.handle.as_bytes()) {
                Some(Open::File(file)) => told(change(file, &set.attrs)),
                _ => Err(4),
            },
            Packet::OpenDir(dir) => self.open_folder(dir.id, &self.path(dir.path.as_bytes())),
            Packet::ReadDir(dir) => self.batch(dir.id, dir.handle.as_bytes()),
            Packet::Remove(at) => told(remove(&self.path(at.filename.as_bytes()))),
            Packet::MkDir(at) => told(fs::create_dir(self.path(at.path.as_bytes()))),
            Packet::RmDir(at) => told(fs::remove_dir(self.path(at.path.as_bytes()))),
            Packet::Rename(both) => {
                let to = self.path(both.newpath.as_bytes());
                if fs::symlink_metadata(&to).is_ok() {
                    return Err(4);
                }
                told(fs::rename(self.path(both.oldpath.as_bytes()), to))
            }
            Packet::ReadLink(at) => {
                let target = fs::read_link(self.path(at.path.as_bytes()));
                let target = target.map_err(|error| number(&error))?;
                let target = target.to_str().unwrap().to_owned();
                Ok(names(at.id, vec![Listed::dummy(target)]))
            }
            Packet::Extended(more) => self.extended(more.id, &more.request, &more.data),
            _ => Err(8),
        }
    }

    fn hello(&self) -> Packet {
        let mut version = Version::new();
        for (name, number, without) in [
            ("posix-rename@openssh.com", "1", Habit::NoPosixRename),
            ("limits@openssh.com", "1", Habit::NoLimits),
            ("statvfs@openssh.com", "2", Habit::NoRoom),
        ] {
            if !self.state.has(without) {
                version.extensions.insert(name.into(), number.into());
            }
        }
        version.into()
    }

    /// Where `path` is on this disk.
    fn path(&self, path: &[u8]) -> PathBuf {
        let path = str::from_utf8(path).expect("the tests write their names so");
        let names = path.split('/').filter(|name| !name.is_empty());
        names.fold(self.state.root.path().to_owned(), |at, name| at.join(name))
    }

    fn keep(&mut self, id: u32, open: Open) -> Packet {
        self.next += 1;
        // No text, and with a zero in it: it is nobody's business what is in a handle.
        let handle = [b"\0\xFF", &self.next.to_be_bytes()[..]].concat();
        self.open.insert(handle.clone(), open);
        Packet::Handle(Handle {
            id,
            handle: handle.into(),
        })
    }

    fn open_file(&mut self, id: u32, path: &Path, flags: OpenFlags) -> Answer {
        let file = OpenOptions::from(flags).open(path);
        let file = file.map_err(|error| number(&error))?;
        Ok(self.keep(id, Open::File(file)))
    }

    fn read(&mut self, id: u32, handle: &[u8], from: u64, len: u32) -> Answer {
        let Some(Open::File(file)) = self.open.get_mut(handle) else {
            return Err(4);
        };
        let most = self.state.habit(|habit| match habit {
            Habit::Short(most) => Some(most),
            Habit::Empty => Some(0),
            _ => None,
        });
        let len = (len as usize).min(most.unwrap_or(usize::MAX));
        let mut data = vec![0; len];
        let read = file
            .seek(SeekFrom::Start(from))
            .and_then(|_| file.read(&mut data));
        let n = read.map_err(|error| number(&error))?;
        if n == 0 && len > 0 {
            return Err(1);
        }
        data.truncate(n);
        if self.state.has(Habit::Long) {
            data.push(0);
        }
        self.bytes += n as u64;
        Ok(Packet::Data(Data { id, data }))
    }

    fn write(&mut self, handle: &[u8], from: u64, data: &[u8]) -> Answer {
        let Some(Open::File(file)) = self.open.get_mut(handle) else {
            return Err(4);
        };
        let full = self.state.habit(|habit| match habit {
            Habit::Full(at) => Some(at),
            _ => None,
        });
        if full.is_some_and(|at| from + data.len() as u64 > at) {
            return Err(4);
        }
        let written = file
            .seek(SeekFrom::Start(from))
            .and_then(|_| file.write_all(data));
        self.bytes += data.len() as u64;
        written.map_or_else(|error| Err(number(&error)), |()| OK)
    }

    fn look(&self, id: u32, found: io::Result<fs::Metadata>) -> Answer {
        let found = found.map_err(|error| number(&error))?;
        let attrs = self.attributes(&found);
        Ok(Packet::Attrs(Attrs { id, attrs }))
    }

    fn attributes(&self, found: &fs::Metadata) -> FileAttributes {
        let mut attrs = FileAttributes::from(found);
        let lies = self.state.habit(|habit| match habit {
            Habit::Lies(len) => Some(len),
            _ => None,
        });
        attrs.size = lies.filter(|_| found.is_file()).or(attrs.size);
        attrs
    }

    fn open_folder(&mut self, id: u32, path: &Path) -> Answer {
        let inside = fs::read_dir(path).map_err(|error| number(&error))?;
        let mut all = vec![
            Listed::new(".", FileAttributes::dummy()),
            Listed::new("..", FileAttributes::dummy()),
        ];
        for item in inside {
            let item = item.map_err(|error| number(&error))?;
            let found = fs::symlink_metadata(item.path()).map_err(|error| number(&error))?;
            let name = item.file_name().into_string().unwrap();
            let mut listed = Listed::new(name, self.attributes(&found));
            if found.is_symlink() {
                listed.longname.replace_range(..1, "l");
            }
            if self.state.has(Habit::TellsNoMode) {
                listed.attrs.permissions = None;
            }
            all.push(listed);
        }
        let more = lock(&self.state.rules).names.clone();
        all.extend(more.into_iter().map(|name| {
            let mut attrs = FileAttributes::empty();
            attrs.set_regular(true);
            Listed::new(name, attrs)
        }));
        Ok(self.keep(id, Open::Folder(all)))
    }

    fn batch(&mut self, id: u32, handle: &[u8]) -> Answer {
        let Some(Open::Folder(rest)) = self.open.get_mut(handle) else {
            return Err(4);
        };
        let batch: Vec<Listed> = rest.drain(..rest.len().min(BATCH)).collect();
        if batch.is_empty() && self.state.has(Habit::ListsForEver) {
            self.next += 1;
            let numbers = 0..u32::try_from(BATCH).unwrap();
            let name = |number| format!("{}-{number}", self.next);
            let all = numbers.map(|number| Listed::new(name(number), FileAttributes::dummy()));
            return Ok(names(id, all.collect()));
        }
        if batch.is_empty() && !self.state.has(Habit::ListsNothing) {
            return Err(1);
        }
        Ok(names(id, batch))
    }

    fn extended(&self, id: u32, request: &str, data: &[u8]) -> Answer {
        let numbers = |numbers: &[u64]| {
            let data = numbers.iter().flat_map(|number| number.to_be_bytes());
            let data = data.collect();
            Ok(Packet::ExtendedReply(ExtendedReply { id, data }))
        };
        match request {
            "posix-rename@openssh.com" if !self.state.has(Habit::NoPosixRename) => {
                let (from, rest) = text(data);
                let renamed = fs::rename(self.path(from), self.path(text(rest).0));
                renamed.map_or_else(|error| Err(number(&error)), |()| OK)
            }
            "limits@openssh.com" if !self.state.has(Habit::NoLimits) => {
                numbers(&[262_144, 261_120, 261_120, 1_019])
            }
            // So many blocks, of them free, and free for everybody.
            "statvfs@openssh.com" if !self.state.has(Habit::NoRoom) => {
                let is_full = |habit| matches!(habit, Habit::Full(_)).then_some(0);
                let left = self.state.habit(is_full).unwrap_or(400);
                numbers(&[4_096, 1 << 20, 1_000, 500, left, 9, 9, 9, 9, 9, 255])
            }
            _ => Err(8),
        }
    }
}

fn names(id: u32, files: Vec<Listed>) -> Packet {
    Packet::Name(Name { id, files })
}

/// The first text of `data`, and what comes after it.
fn text(data: &[u8]) -> (&[u8], &[u8]) {
    let (len, rest) = data.split_first_chunk().unwrap();
    rest.split_at(u32::from_be_bytes(*len) as usize)
}

/// What `SETSTAT` does.
fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|error| {
        // To Windows a link to a folder is a folder.
        if fs::symlink_metadata(path)?.is_symlink() {
            fs::remove_dir(path)
        } else {
            Err(error)
        }
    })
}

fn change(file: &fs::File, to: &FileAttributes) -> io::Result<()> {
    if let Some(size) = to.size {
        file.set_len(size)?;
    }
    let time = |seconds: u32| UNIX_EPOCH + Duration::from_secs(seconds.into());
    if let (Some(accessed), Some(modified)) = (to.atime, to.mtime) {
        let times = FileTimes::new().set_accessed(time(accessed));
        file.set_times(times.set_modified(time(modified)))?;
    }
    Ok(())
}

fn name_of(request: &Packet) -> &'static str {
    match request {
        Packet::Init(_) => "init",
        Packet::Open(_) => "open",
        Packet::Close(_) => "close",
        Packet::Read(_) => "read",
        Packet::Write(_) => "write",
        Packet::Stat(_) => "stat",
        Packet::Lstat(_) => "lstat",
        Packet::Fstat(_) => "fstat",
        Packet::SetStat(_) => "setstat",
        Packet::FSetStat(_) => "fsetstat",
        Packet::OpenDir(_) => "opendir",
        Packet::ReadDir(_) => "readdir",
        Packet::Remove(_) => "remove",
        Packet::MkDir(_) => "mkdir",
        Packet::RmDir(_) => "rmdir",
        Packet::Rename(_) => "rename",
        Packet::ReadLink(_) => "readlink",
        Packet::Extended(more) => match more.request.as_str() {
            "posix-rename@openssh.com" => "posix-rename",
            "limits@openssh.com" => "limits",
            "statvfs@openssh.com" => "statvfs",
            _ => "another",
        },
        _ => "another",
    }
}
