//! Servers that are none, for tests: a tree of folders in memory behind what the real protocols are
//! behind, which fails as it is told to. No network, no disk, and a time that a test lets pass.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rf_core::{Entry, EntryKind, RemoteProblem, Secret};
use rf_vfs::DiskSpace;

use crate::answers::Unclear;
use crate::profile::{Login, Names, Print, Profile, ProfileId, Service};
use crate::provider::{Book, RemoteProvider};
use crate::session::{
    At, Can, Download, Opened, Opens, Put, Question, RawEntry, Session, Target, Upload,
};
use crate::stop::{OnPull, Stop};
use crate::wait::Clock;

/// What every error of a false server has in it, and nobody may see.
pub const ITS_WORDS: &str = "500 secret plans of /home/teacher";

/// The password of a false server, and of [`Shelf::with`].
pub const PASSWORD: &str = "hunter2";

/// A book of connections that is filled by hand.
#[derive(Debug, Default)]
pub struct Shelf {
    profiles: RwLock<HashMap<ProfileId, Arc<Profile>>>,
    /// As the store of the system has them: sealed.
    secrets: RwLock<HashMap<ProfileId, Secret>>,
    asked: Mutex<usize>,
    looked_up: Mutex<usize>,
}

impl Shelf {
    /// One with a connection to the false server `host`, and its password.
    pub fn with(host: &str) -> (Arc<Shelf>, ProfileId) {
        let (shelf, profile) = (Arc::new(Shelf::default()), profile_of(host));
        let id = profile.id.clone();
        shelf.save(&profile, Some(PASSWORD));
        (shelf, id)
    }

    pub fn save(&self, profile: &Profile, password: Option<&str>) {
        let id = profile.id.clone();
        let mut secrets = self.secrets.write().unwrap_or_else(PoisonError::into_inner);
        match password {
            Some(password) => {
                secrets.insert(
                    id.clone(),
                    profile.sealed(&Secret::new(password.to_owned())),
                );
            }
            None => drop(secrets.remove(&id)),
        }
        drop(secrets);
        self.edit_all(|all| drop(all.insert(id, Arc::new(profile.clone()))));
    }

    /// Changes the profile `id` and leaves its password as it is.
    pub fn edit(&self, id: &ProfileId, change: impl FnOnce(&mut Profile)) {
        self.edit_all(|all| {
            if let Some(profile) = all.get_mut(id) {
                change(Arc::make_mut(profile));
            }
        });
    }

    fn edit_all(&self, change: impl FnOnce(&mut HashMap<ProfileId, Arc<Profile>>)) {
        change(
            &mut self
                .profiles
                .write()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// How often somebody wanted a secret.
    pub fn asked(&self) -> usize {
        *lock(&self.asked)
    }

    /// How often a connection was looked up. Everything that is done on a server does so once it has begun.
    pub fn looked_up(&self) -> usize {
        *lock(&self.looked_up)
    }
}

impl Book for Shelf {
    fn profile(&self, id: &ProfileId) -> Option<Arc<Profile>> {
        *lock(&self.looked_up) += 1;
        let profiles = self.profiles.read().unwrap_or_else(PoisonError::into_inner);
        profiles.get(id).cloned()
    }

    fn secret(&self, profile: &Profile) -> Option<Secret> {
        *lock(&self.asked) += 1;
        let secrets = self.secrets.read().unwrap_or_else(PoisonError::into_inner);
        profile.opened(secrets.get(&profile.id)?)
    }
}

/// A connection to the false server `host` that has been used before.
pub fn profile_of(host: &str) -> Profile {
    Profile {
        id: ProfileId::generate(),
        name: host.to_owned(),
        service: Service::Sftp,
        host: host.to_owned(),
        port: 22,
        user: "teacher".to_owned(),
        login: Login::Password,
        start: Vec::new(),
        names: Names::Auto,
        trusted: None,
        plain_agreed: false,
        used: true,
    }
}

/// What a false server does otherwise than a good one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Habit {
    /// A rename replaces nothing, and says no more than that it did not work.
    ReplacesNothing,
    /// A rename takes the place of what is there without being asked to.
    ReplacesAnything,
    /// It has one answer for all that goes wrong.
    GivesNoReasons,
    /// `a` and `A` are one name.
    TakesAnyCase,
    ResumesNothing,
    KeepsNoTimes,
    /// It copies files within itself.
    Copies,
    SaysUtf8,
    /// To one connection too many it says that the login is wrong, and not that it is full.
    CallsItALoginWhenFull,
    /// Each byte and each item takes five seconds.
    Drips,
    /// Lists never end.
    ListsForEver,
    /// It takes what goes up as fast as it comes, and has 4 KiB of it on its disk every twenty seconds.
    WritesSlowly,
    /// A file that goes up or is copied keeps all but its last byte, and is called well received.
    LosesTheLastByte,
    /// A file that comes down ends one byte early, and that is called all of it.
    EndsEarly,
    /// A file that comes down ends one byte early, and the server says so.
    BreaksOff,
    /// It does not say how long a file is that it sends.
    TellsNoLength,
}

/// Where a false server is when it is not there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Away {
    /// Nobody knows its name.
    NoName,
    /// Nobody is at its port.
    NoPort,
    /// Somebody else is.
    AnotherService,
    TooOld,
}

/// The false servers of a test, each with the name of its host. For their providers time stands still,
/// until the test lets some of it pass: a machine that is busy makes no server too slow.
#[derive(Clone, Debug)]
pub struct FalseServers {
    servers: Arc<Mutex<HashMap<String, FalseServer>>>,
    clock: Clock,
}

impl Default for FalseServers {
    fn default() -> Self {
        FalseServers {
            servers: Arc::default(),
            clock: Clock::still(),
        }
    }
}

impl FalseServers {
    /// As the default, but that time goes by by itself too.
    pub fn in_real_time() -> FalseServers {
        FalseServers {
            clock: Clock::default(),
            ..FalseServers::default()
        }
    }

    /// The provider of `remote://` places with these for all the servers there are.
    pub fn provider(&self, book: Arc<dyn Book>) -> Arc<RemoteProvider> {
        RemoteProvider::with(book, Box::new(self.clone()), self.clock.clone())
    }

    /// The server `host`, which there is from the first call on.
    pub fn server(&self, host: &str) -> FalseServer {
        let mut servers = lock(&self.servers);
        let new = || FalseServer::new(self.clock.clone());
        servers.entry(host.to_owned()).or_insert_with(new).clone()
    }

    /// Lets time pass, for the providers of these servers alone.
    pub fn let_pass(&self, time: Duration) {
        self.clock.let_pass(time);
    }
}

impl Opens for FalseServers {
    fn open(&self, to: &Target<'_>, stop: &Stop) -> io::Result<Box<dyn Session>> {
        let server = lock(&self.servers).get(&to.profile.host).cloned();
        server.ok_or(RemoteProblem::NoHost)?.let_in(to, stop)
    }
}

/// A server that is none. Paths are from its top folder on: `a/b`.
#[derive(Clone)]
pub struct FalseServer {
    nas: Arc<Nas>,
    clock: Clock,
}

struct Nas {
    state: Mutex<State>,
    /// Told when a [`Stop`] was pulled, or the server speaks again.
    woken: Condvar,
}

type Watcher = Arc<dyn Fn(&str) + Send + Sync>;

struct State {
    top: Folder,
    password: String,
    print: Option<Print>,
    address: IpAddr,
    habits: HashSet<Habit>,
    away: Option<Away>,
    /// It says nothing, and time stands still or flies.
    silent: bool,
    time_flies: bool,
    /// How many wait for a word of it.
    waiting: usize,
    /// The most connections it takes.
    most: usize,
    connections: usize,
    most_connections: usize,
    tries: usize,
    logins: usize,
    refused: usize,
    /// Goes up when all its connections are cut.
    cuts: usize,
    /// How many of its connections it does not know any more, from the first on.
    forgotten: usize,
    commands: Vec<String>,
    /// After how many more commands the connection breaks, and whether that one is still done.
    breaks_after: Option<(usize, bool)>,
    /// The names it takes for no file.
    refuses: HashSet<Vec<u8>>,
    sizes: HashMap<Vec<u8>, u64>,
    room: Option<u64>,
    watcher: Option<Watcher>,
}

type Folder = BTreeMap<Vec<u8>, Item>;

#[derive(Clone)]
struct Item {
    node: Node,
    modified: SystemTime,
}

#[derive(Clone)]
enum Node {
    Folder(Folder),
    File(Vec<u8>),
    Link(Vec<u8>),
}

impl fmt::Debug for FalseServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FalseServer")
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The path of `at` with a `/` between its names.
fn split(path: &str) -> Vec<Vec<u8>> {
    let names = path.split('/').filter(|name| !name.is_empty());
    names.map(|name| name.as_bytes().to_vec()).collect()
}

/// When what a test puts on a server was changed: some time in 2023, to the second as servers tell it.
fn then() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

impl FalseServer {
    fn new(clock: Clock) -> FalseServer {
        let state = State {
            top: Folder::new(),
            password: PASSWORD.to_owned(),
            print: None,
            address: Ipv4Addr::new(192, 168, 0, 10).into(),
            habits: HashSet::new(),
            away: None,
            silent: false,
            time_flies: false,
            waiting: 0,
            most: usize::MAX,
            connections: 0,
            most_connections: 0,
            tries: 0,
            logins: 0,
            refused: 0,
            cuts: 0,
            forgotten: 0,
            commands: Vec::new(),
            breaks_after: None,
            refuses: HashSet::new(),
            sizes: HashMap::new(),
            room: None,
            watcher: None,
        };
        FalseServer {
            nas: Arc::new(Nas {
                state: Mutex::new(state),
                woken: Condvar::new(),
            }),
            clock,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.nas.state)
    }

    /// Puts a file there, and the folders above it.
    pub fn put(&self, path: &str, content: impl Into<Vec<u8>>) {
        self.put_node(&split(path), Node::File(content.into()));
    }

    pub fn put_folder(&self, path: &str) {
        self.put_node(&split(path), Node::Folder(Folder::new()));
    }

    pub fn put_link(&self, path: &str, target: &str) {
        self.put_node(&split(path), Node::Link(target.as_bytes().to_vec()));
    }

    /// Puts an empty file in the folder `dir` with a name that no good server would give.
    pub fn put_name(&self, dir: &str, name: &[u8]) {
        let mut at = split(dir);
        at.push(name.to_vec());
        self.put_node(&at, Node::File(Vec::new()));
    }

    fn put_node(&self, at: &[Vec<u8>], node: Node) {
        let mut state = self.state();
        let Some((name, above)) = at.split_last() else {
            return;
        };
        let mut folder = &mut state.top;
        for name in above {
            let new = || Item {
                node: Node::Folder(Folder::new()),
                modified: then(),
            };
            let item = folder.entry(name.clone()).or_insert_with(new);
            let Node::Folder(inner) = &mut item.node else {
                return;
            };
            folder = inner;
        }
        let modified = then();
        folder.insert(name.clone(), Item { node, modified });
    }

    /// Takes away what is there, as somebody else at the server would.
    pub fn take(&self, path: &str) {
        let at = split(path);
        if let Some((name, above)) = at.split_last()
            && let Some(folder) = self.state().folder(above)
        {
            folder.remove(name);
        }
    }

    /// The content of the file `path`.
    pub fn content(&self, path: &str) -> Option<Vec<u8>> {
        match &self.state().item(&split(path))?.node {
            Node::File(content) => Some(content.clone()),
            Node::Folder(_) | Node::Link(_) => None,
        }
    }

    pub fn is_there(&self, path: &str) -> bool {
        self.state().item(&split(path)).is_some()
    }

    pub fn modified(&self, path: &str) -> Option<SystemTime> {
        Some(self.state().item(&split(path))?.modified)
    }

    pub fn set_modified(&self, path: &str, time: SystemTime) {
        if let Some(item) = self.state().item(&split(path)) {
            item.modified = time;
        }
    }

    /// The names in the folder `dir`.
    pub fn names(&self, dir: &str) -> Vec<String> {
        let mut state = self.state();
        let folder = state.folder(&split(dir));
        let names = folder.into_iter().flat_map(|folder| folder.keys());
        names
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect()
    }

    pub fn take_up(&self, habit: Habit) {
        self.state().habits.insert(habit);
    }

    pub fn leave_off(&self, habit: Habit) {
        self.state().habits.remove(&habit);
    }

    pub fn set_password(&self, password: &str) {
        password.clone_into(&mut self.state().password);
    }

    /// Gives it a key that somebody has to agree to.
    pub fn set_print(&self, print: Print) {
        self.state().print = Some(print);
    }

    pub fn set_address(&self, address: IpAddr) {
        self.state().address = address;
    }

    pub fn set_most_connections(&self, most: usize) {
        self.state().most = most;
    }

    pub fn set_room(&self, free: u64) {
        self.state().room = Some(free);
    }

    /// Has it say that the file `path` is so long.
    pub fn set_size(&self, path: &str, size: u64) {
        self.state().sizes.insert(split(path).join(&b'/'), size);
    }

    /// Has it take `name` for the name of nothing.
    pub fn refuse_name(&self, name: &str) {
        self.state().refuses.insert(name.as_bytes().to_vec());
    }

    /// Has it take `name` again.
    pub fn accept_name(&self, name: &str) {
        self.state().refuses.remove(name.as_bytes());
    }

    /// Takes it away: its connections are cut, and there are no new ones until [`come_back`](Self::come_back).
    pub fn go_away(&self, how: Away) {
        self.state().away = Some(how);
        self.cut();
    }

    pub fn come_back(&self) {
        self.state().away = None;
    }

    /// Cuts all the connections there are. Whoever has one finds out at the next command.
    pub fn cut(&self) {
        self.state().cuts += 1;
        self.nas.woken.notify_all();
    }

    /// Whatever comes on the connections that there are is lost on the way, without a word, as after a
    /// router was switched off and on. New ones are as always. Time flies for who waits.
    pub fn forget_connections(&self) {
        let mut state = self.state();
        state.forgotten = state.logins;
    }

    /// Cuts the connection at the command after `commands` others, before it is done or after.
    pub fn cut_after(&self, commands: usize, is_done: bool) {
        self.state().breaks_after = Some((commands, is_done));
    }

    /// Has it say nothing any more. With `time_flies` a second goes by with every glance at the clock.
    pub fn fall_silent(&self, time_flies: bool) {
        let mut state = self.state();
        (state.silent, state.time_flies) = (true, time_flies);
    }

    pub fn speak_again(&self) {
        self.state().silent = false;
        self.nas.woken.notify_all();
    }

    /// How many calls wait for it to say something.
    pub fn waiting(&self) -> usize {
        self.state().waiting
    }

    /// Has `watcher` called with the name of each command before it is done: `list`, `stat`, `read` …
    pub fn watch(&self, watcher: impl Fn(&str) + Send + Sync + 'static) {
        self.state().watcher = Some(Arc::new(watcher));
    }

    /// The commands since the last call.
    pub fn commands(&self) -> Vec<String> {
        std::mem::take(&mut self.state().commands)
    }

    /// How often somebody has come to its door.
    pub fn tries(&self) -> usize {
        self.state().tries
    }

    /// How often somebody has tried to sign in.
    pub fn logins(&self) -> usize {
        self.state().logins
    }

    /// How often that was refused.
    pub fn refused(&self) -> usize {
        self.state().refused
    }

    pub fn connections(&self) -> usize {
        self.state().connections
    }

    /// The most connections there were at one time.
    pub fn most_connections(&self) -> usize {
        self.state().most_connections
    }

    fn let_in(&self, to: &Target<'_>, stop: &Stop) -> io::Result<Box<dyn Session>> {
        let mut state = self.state();
        state.tries += 1;
        match state.away {
            Some(Away::NoName) => return Err(RemoteProblem::NoHost.into()),
            Some(Away::NoPort) => return Err(words(io::ErrorKind::ConnectionRefused)),
            Some(Away::AnotherService) => return Err(RemoteProblem::NotThatService.into()),
            Some(Away::TooOld) => return Err(RemoteProblem::TooOld.into()),
            None => {}
        }
        state = self.hear(state, stop)?;
        to.found.met(state.address);
        if let Some(now) = state.print {
            match to.profile.trusted {
                Some(was) if was == now => to.found.trusts(now),
                was => {
                    to.found.ask(match was {
                        Some(was) => Question::Changed { was, now },
                        None => Question::Unknown(now),
                    });
                    return Err(RemoteProblem::NotTrusted.into());
                }
            }
        }
        let needs_one = to.profile.login == Login::Password;
        let secret = to.secret.map_or("", Secret::expose);
        if needs_one && to.secret.is_none() {
            return Err(RemoteProblem::LoginNeeded.into());
        }
        state.logins += 1;
        if needs_one && secret != state.password {
            state.refused += 1;
            return Err(RemoteProblem::LoginRefused.into());
        }
        if state.connections >= state.most {
            return Err(if state.has(Habit::CallsItALoginWhenFull) {
                RemoteProblem::LoginRefused.into()
            } else {
                words(io::ErrorKind::ConnectionReset)
            });
        }
        state.connections += 1;
        state.most_connections = state.most_connections.max(state.connections);
        let (cuts, number) = (state.cuts, state.logins);
        drop(state);
        let nas = Arc::clone(&self.nas);
        Ok(Box::new(FalseSession {
            cuts,
            number,
            woken: stop.on_pull(move || nas.woken.notify_all()),
            stop: stop.clone(),
            server: self.clone(),
        }))
    }

    /// Waits until the server says something.
    fn hear<'a>(
        &'a self,
        state: MutexGuard<'a, State>,
        stop: &Stop,
    ) -> io::Result<MutexGuard<'a, State>> {
        self.hear_as(state, stop, usize::MAX)
    }

    /// As [`hear`](Self::hear), on the connection `number`.
    fn hear_as<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        stop: &Stop,
        number: usize,
    ) -> io::Result<MutexGuard<'a, State>> {
        while state.silent || number <= state.forgotten {
            if stop.why().is_some() {
                return Err(words(io::ErrorKind::ConnectionAborted));
            }
            if state.time_flies || !state.silent {
                self.clock.let_pass(Duration::from_secs(1));
            }
            let glance = Duration::from_millis(10);
            state.waiting += 1;
            let waited = self.nas.woken.wait_timeout(state, glance);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
            state.waiting -= 1;
        }
        Ok(state)
    }
}

/// An error as the crates of the protocols make them: with the words of the server.
fn words(kind: io::ErrorKind) -> io::Error {
    io::Error::new(kind, ITS_WORDS)
}

impl State {
    fn has(&self, habit: Habit) -> bool {
        self.habits.contains(&habit)
    }

    /// The name in `folder` that is `name` to this server.
    fn name_in(&self, folder: &Folder, name: &[u8]) -> Vec<u8> {
        if self.has(Habit::TakesAnyCase) && !folder.contains_key(name) {
            let same = |known: &&Vec<u8>| known.eq_ignore_ascii_case(name);
            if let Some(known) = folder.keys().find(same) {
                return known.clone();
            }
        }
        name.to_vec()
    }

    /// The folder `at`, through the links above it and at its end.
    fn folder(&mut self, at: &[Vec<u8>]) -> Option<&mut Folder> {
        let at = self.without_links(at)?;
        let mut folder = &mut self.top;
        for name in &at {
            match &mut folder.get_mut(name)?.node {
                Node::Folder(inner) => folder = inner,
                Node::File(_) | Node::Link(_) => return None,
            }
        }
        Some(folder)
    }

    fn known_folder(&self, at: &[Vec<u8>]) -> Option<&Folder> {
        let mut folder = &self.top;
        for name in self.without_links(at)? {
            match &folder.get(&name)?.node {
                Node::Folder(inner) => folder = inner,
                Node::File(_) | Node::Link(_) => return None,
            }
        }
        Some(folder)
    }

    /// The name that the last one of `at` is to this server, in its folder.
    fn known_name(&self, at: &[Vec<u8>]) -> Option<Vec<u8>> {
        let (name, above) = at.split_last()?;
        Some(self.name_in(self.known_folder(above)?, name))
    }

    /// The folder `at` with no link in the way to it. Links lead from the top folder on.
    fn without_links(&self, at: &[Vec<u8>]) -> Option<Vec<Vec<u8>>> {
        let (mut done, mut left) = (Vec::<Vec<u8>>::new(), at.to_vec());
        let mut links = 0;
        left.reverse();
        let mut folder = &self.top;
        while let Some(name) = left.pop() {
            let name = self.name_in(folder, &name);
            match &folder.get(&name)?.node {
                Node::Folder(inner) => {
                    folder = inner;
                    done.push(name);
                }
                Node::File(_) => return None,
                Node::Link(target) => {
                    links += 1;
                    if links > 8 {
                        return None;
                    }
                    let target = String::from_utf8_lossy(target).into_owned();
                    left.extend(split(&target).into_iter().rev());
                    done.clear();
                    folder = &self.top;
                }
            }
        }
        Some(done)
    }

    /// The item `at`, a link itself. None for the top folder.
    fn item(&mut self, at: &[Vec<u8>]) -> Option<&mut Item> {
        let name = self.known_name(at)?;
        self.folder(at.split_last()?.1)?.get_mut(&name)
    }

    fn entry(&mut self, at: &[Vec<u8>]) -> Option<Entry> {
        if at.is_empty() {
            return Some(Entry::new("", EntryKind::Dir));
        }
        let size = self.sizes.get(&at.join(&b'/')).copied();
        let item = self.item(at)?;
        let mut entry = item.entry();
        if let Some(size) = size {
            entry.size = size;
        }
        Some(entry)
    }
}

impl Item {
    fn entry(&self) -> Entry {
        let (kind, size) = match &self.node {
            Node::Folder(_) => (EntryKind::Dir, 4_096),
            Node::File(content) => (EntryKind::File, content.len() as u64),
            Node::Link(target) => (EntryKind::Symlink, target.len() as u64),
        };
        let mut entry = Entry::new("as the protocol likes", kind);
        entry.size = size;
        entry.modified = Some(self.modified);
        entry
    }
}

/// A connection to a [`FalseServer`].
struct FalseSession {
    server: FalseServer,
    stop: Stop,
    #[allow(
        dead_code,
        reason = "held: it wakes the server when the connection is ended"
    )]
    woken: OnPull,
    /// How often the connections of the server had been cut when this one was made.
    cuts: usize,
    number: usize,
}

impl fmt::Debug for FalseSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FalseSession")
    }
}

impl Drop for FalseSession {
    fn drop(&mut self) {
        self.server.state().connections -= 1;
    }
}

impl FalseSession {
    /// Does the command `name` with what `work` makes of the server.
    fn command<T>(
        &mut self,
        name: &str,
        work: impl FnOnce(&mut State) -> io::Result<T>,
    ) -> io::Result<T> {
        let watcher = self.server.state().watcher.clone();
        if let Some(watcher) = watcher {
            watcher(name);
        }
        let lost = || words(io::ErrorKind::ConnectionReset);
        let state = self.server.state();
        let mut state = self.server.hear_as(state, &self.stop, self.number)?;
        if state.cuts != self.cuts || self.stop.why().is_some() {
            return Err(lost());
        }
        state.commands.push(name.to_owned());
        let breaks = match &mut state.breaks_after {
            Some((0, is_done)) => Some(*is_done),
            Some((commands, _)) => {
                *commands -= 1;
                None
            }
            None => None,
        };
        if breaks.is_some() {
            state.breaks_after = None;
            self.cuts = usize::MAX;
        }
        if breaks == Some(false) {
            return Err(lost());
        }
        let done = work(&mut state);
        if breaks == Some(true) {
            return Err(lost());
        }
        let has_no_reasons = state.has(Habit::GivesNoReasons);
        done.map_err(|error| {
            if has_no_reasons && RemoteProblem::of(&error).is_none() {
                Unclear::Refused.into()
            } else {
                error
            }
        })
    }

    /// Lets so many seconds pass, unless somebody ends it before. Who looks at the clock sees each of them.
    fn wait(&self, seconds: u64) -> io::Result<()> {
        for _ in 0..seconds {
            if self.stop.why().is_some() {
                return Err(words(io::ErrorKind::ConnectionAborted));
            }
            self.server.clock.let_pass(Duration::from_secs(1));
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    /// Lets the time pass that one item or byte takes.
    fn drip(&self) -> bool {
        let drips = self.server.state().has(Habit::Drips);
        if drips {
            self.server.clock.let_pass(Duration::from_secs(5));
        }
        drips
    }
}

fn missing() -> io::Error {
    words(io::ErrorKind::NotFound)
}

impl Session for FalseSession {
    fn list(
        &mut self,
        dir: At<'_>,
        each: &mut dyn FnMut(RawEntry) -> io::Result<()>,
    ) -> io::Result<()> {
        let (items, for_ever) = self.command("list", |state| {
            if let Some(item) = state.item(dir.0)
                && matches!(item.node, Node::File(_))
            {
                return Err(words(io::ErrorKind::NotADirectory));
            }
            let folder = state.folder(dir.0).ok_or_else(missing)?;
            let items = folder
                .iter()
                .map(|(name, item)| (name.clone(), item.entry()));
            Ok((items.collect::<Vec<_>>(), state.has(Habit::ListsForEver)))
        })?;
        let mut give = |name: Vec<u8>, entry: Entry| {
            self.drip();
            let is_cut = self.server.state().cuts != self.cuts;
            if is_cut || self.stop.why().is_some() {
                return Err(words(io::ErrorKind::ConnectionReset));
            }
            each(RawEntry { name, entry })
        };
        for (name, entry) in items {
            give(name, entry)?;
        }
        if for_ever {
            for number in 0_u64.. {
                let name = number.to_string().into_bytes();
                give(name, Entry::new("", EntryKind::File))?;
            }
        }
        Ok(())
    }

    fn stat(&mut self, at: At<'_>) -> io::Result<Entry> {
        self.command("stat", |state| state.entry(at.0).ok_or_else(missing))
    }

    fn stat_following(&mut self, at: At<'_>) -> io::Result<Entry> {
        self.command("stat_following", |state| {
            let mut at = at.0.to_vec();
            for _ in 0..8 {
                let entry = state.entry(&at).ok_or_else(missing)?;
                match state.item(&at).map(|item| &item.node) {
                    Some(Node::Link(target)) => at = split(&String::from_utf8_lossy(target)),
                    _ => return Ok(entry),
                }
            }
            Err(Unclear::Refused.into())
        })
    }

    fn read_link(&mut self, at: At<'_>) -> io::Result<Vec<u8>> {
        self.command("read_link", |state| {
            match &state.item(at.0).ok_or_else(missing)?.node {
                Node::Link(target) => Ok(target.clone()),
                Node::Folder(_) | Node::File(_) => Err(Unclear::Refused.into()),
            }
        })
    }

    fn make_dir(&mut self, at: At<'_>) -> io::Result<()> {
        self.command("make_dir", |state| {
            state.insert(at.0, Node::Folder(Folder::new()), false)
        })
    }

    fn rename(&mut self, from: At<'_>, to: At<'_>, replace: bool) -> io::Result<()> {
        self.command("rename", |state| {
            let moved = state.item(from.0).ok_or_else(missing)?.clone();
            let is_itself = state.has(Habit::TakesAnyCase)
                && from.0.join(&b'/').eq_ignore_ascii_case(&to.0.join(&b'/'));
            let is_there = state.item(to.0).is_some() && !is_itself;
            let replaces =
                state.has(Habit::ReplacesAnything) || replace && !state.has(Habit::ReplacesNothing);
            if is_there && !replaces {
                return Err(Unclear::Refused.into());
            }
            let Some((name, above)) = from.0.split_last() else {
                return Err(words(io::ErrorKind::PermissionDenied));
            };
            let known = state.known_name(from.0).ok_or_else(missing)?;
            if let Some(folder) = state.folder(above) {
                folder.remove(&known);
            }
            let kept = moved.clone();
            let put = state.insert(to.0, moved.node, true);
            if put.is_err() {
                if let Some(folder) = state.folder(above) {
                    folder.insert(name.clone(), kept);
                }
            } else if let Some(there) = state.item(to.0) {
                // Another name is no other content.
                there.modified = kept.modified;
            }
            put
        })
    }

    fn remove(&mut self, at: At<'_>, dir: bool) -> io::Result<()> {
        self.command(if dir { "remove_dir" } else { "remove" }, |state| {
            let Some((_, above)) = at.0.split_last() else {
                return Err(words(io::ErrorKind::PermissionDenied));
            };
            match &state.item(at.0).ok_or_else(missing)?.node {
                Node::Folder(_) if !dir => return Err(Unclear::Refused.into()),
                Node::Folder(inner) if !inner.is_empty() => {
                    return Err(Unclear::Refused.into());
                }
                Node::File(_) | Node::Link(_) if dir => return Err(Unclear::Refused.into()),
                _ => {}
            }
            let name = state.known_name(at.0).ok_or_else(missing)?;
            state.folder(above).ok_or_else(missing)?.remove(&name);
            Ok(())
        })
    }

    fn read(mut self: Box<Self>, at: At<'_>, from: u64) -> Opened<Box<dyn Download>> {
        let found = self.command("read", |state| {
            let mut at = at.0.to_vec();
            while let Some(Node::Link(target)) = state.item(&at).map(|item| &item.node) {
                at = split(&String::from_utf8_lossy(target));
            }
            let size = state.sizes.get(&at.join(&b'/')).copied();
            match &state.item(&at).ok_or_else(missing)?.node {
                Node::File(content) => {
                    let (content, tells) = (content.clone(), !state.has(Habit::TellsNoLength));
                    let len = size.unwrap_or(content.len() as u64);
                    Ok((content, tells.then_some(len)))
                }
                Node::Folder(_) | Node::Link(_) => Err(Unclear::Refused.into()),
            }
        });
        match found {
            Ok((mut content, len)) => {
                let state = self.server.state();
                let breaks_off = state.has(Habit::BreaksOff);
                if breaks_off || state.has(Habit::EndsEarly) {
                    content.pop();
                }
                drop(state);
                Ok(Box::new(FalseDownload {
                    at: usize::try_from(from)
                        .unwrap_or(usize::MAX)
                        .min(content.len()),
                    session: self,
                    content,
                    len,
                    breaks_off,
                }))
            }
            Err(error) => Err(self.still_there(error)),
        }
    }

    fn write(
        mut self: Box<Self>,
        at: At<'_>,
        how: Put,
        len: Option<u64>,
    ) -> Opened<Box<dyn Upload>> {
        let made = self.command("write", |state| {
            let there = state.item(at.0).map(|item| &item.node);
            let begun = match (how, there) {
                (Put::New, Some(_)) | (_, Some(Node::Folder(_) | Node::Link(_))) => {
                    return Err(Unclear::Refused.into());
                }
                (Put::New | Put::Empty, _) => Vec::new(),
                (Put::From(_), None) => return Err(missing()),
                (Put::From(from), Some(Node::File(content))) => {
                    let from = usize::try_from(from).unwrap_or(usize::MAX);
                    let begun = content.get(..from).ok_or(Unclear::Refused)?;
                    begun.to_vec()
                }
            };
            state.insert(at.0, Node::File(begun), true)
        });
        if let Err(error) = made {
            return Err(self.still_there(error));
        }
        Ok(Box::new(FalseUpload {
            at: at.0.to_vec(),
            session: self,
            len,
            written: match how {
                Put::From(from) => from,
                Put::New | Put::Empty => 0,
            },
            unanswered: 0,
        }))
    }

    fn copy_here(&mut self, from: At<'_>, to: At<'_>) -> io::Result<bool> {
        if !self.server.state().has(Habit::Copies) {
            return Ok(false);
        }
        self.command("copy_here", |state| {
            let mut node = state.item(from.0).ok_or_else(missing)?.node.clone();
            if state.has(Habit::LosesTheLastByte)
                && let Node::File(content) = &mut node
            {
                content.pop();
            }
            state.insert(to.0, node, false).map(|()| true)
        })
    }

    fn set_modified(&mut self, at: At<'_>, time: SystemTime) -> io::Result<bool> {
        if !self.can().keeps_times {
            return Ok(false);
        }
        self.command("set_modified", |state| {
            state.item(at.0).ok_or_else(missing)?.modified = time;
            Ok(true)
        })
    }

    fn room(&mut self, _: At<'_>) -> io::Result<Option<DiskSpace>> {
        self.command("room", |state| {
            Ok(state.room.map(|free| DiskSpace {
                total: 1 << 40,
                free,
                available: free,
            }))
        })
    }

    fn can(&self) -> Can {
        let state = self.server.state();
        Can {
            says_utf8: state.has(Habit::SaysUtf8),
            keeps_times: !state.has(Habit::KeepsNoTimes),
            copies: state.has(Habit::Copies),
            resumes: (!state.has(Habit::ResumesNothing)).then_some(1 << 20),
        }
    }
}

impl FalseSession {
    /// The answer to a file that could not be opened: with the connection, when that is still there.
    fn still_there(self: Box<Self>, error: io::Error) -> (io::Error, Option<Box<dyn Session>>) {
        let lives = self.cuts == self.server.state().cuts && self.stop.why().is_none();
        (error, lives.then_some(self as Box<dyn Session>))
    }
}

impl State {
    /// Puts something at `at`, whose folder has to be there. Nothing is replaced unless `replaces`.
    fn insert(&mut self, at: &[Vec<u8>], node: Node, replaces: bool) -> io::Result<()> {
        let Some((name, above)) = at.split_last() else {
            return Err(words(io::ErrorKind::AlreadyExists));
        };
        if self.refuses.contains(name) {
            return Err(Unclear::Refused.into());
        }
        if self.room == Some(0) {
            return Err(Unclear::Refused.into());
        }
        let name = self.known_name(at).ok_or_else(missing)?;
        let folder = self.folder(above).ok_or_else(missing)?;
        if folder.contains_key(&name) && !replaces {
            return Err(words(io::ErrorKind::AlreadyExists));
        }
        let modified = then() + Duration::from_secs(60);
        folder.insert(name, Item { node, modified });
        Ok(())
    }
}

/// A file on its way from a [`FalseServer`].
struct FalseDownload {
    session: Box<FalseSession>,
    content: Vec<u8>,
    at: usize,
    len: Option<u64>,
    breaks_off: bool,
}

impl fmt::Debug for FalseDownload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FalseDownload")
    }
}

impl Read for FalseDownload {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.session.command("bytes", |_| Ok(()))?;
        let rest = &self.content[self.at..];
        let most = if self.session.drip() { 1 } else { 64 * 1024 };
        let n = rest.len().min(buffer.len()).min(most);
        buffer[..n].copy_from_slice(&rest[..n]);
        self.at += n;
        Ok(n)
    }
}

impl Download for FalseDownload {
    fn len(&self) -> Option<u64> {
        self.len
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn Session>> {
        let breaks_off = self.breaks_off;
        self.session.command("end_of_read", |_| {
            if breaks_off {
                Err(words(io::ErrorKind::ConnectionReset))
            } else {
                Ok(())
            }
        })?;
        Ok(self.session)
    }
}

/// A file on its way to a [`FalseServer`].
struct FalseUpload {
    session: Box<FalseSession>,
    at: Vec<Vec<u8>>,
    len: Option<u64>,
    written: u64,
    /// How much of that it has not said to be there.
    unanswered: u64,
}

impl fmt::Debug for FalseUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FalseUpload")
    }
}

impl Write for FalseUpload {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let most = if self.session.drip() { 1 } else { 64 * 1024 };
        let n = bytes.len().min(most);
        let at = self.at.clone();
        self.session.command("more", |state| {
            match &mut state.item(&at).ok_or_else(missing)?.node {
                Node::File(content) => content.extend_from_slice(&bytes[..n]),
                Node::Folder(_) | Node::Link(_) => return Err(Unclear::Refused.into()),
            }
            Ok(())
        })?;
        self.written += n as u64;
        if self.session.server.state().has(Habit::WritesSlowly) {
            self.unanswered += n as u64;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Upload for FalseUpload {
    fn checkpoint(&mut self) -> io::Result<bool> {
        while self.settle()? > 0 {}
        self.session.command("checkpoint", |_| Ok(true))
    }

    fn settle(&mut self) -> io::Result<u64> {
        let answered = self.unanswered.min(4 * 1024);
        if answered > 0 {
            self.session.wait(20)?;
            self.unanswered -= answered;
        }
        Ok(answered)
    }

    fn push(&mut self) -> io::Result<u64> {
        self.settle()
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn Session>> {
        if self.len.is_some_and(|len| len != self.written) {
            return Err(words(io::ErrorKind::UnexpectedEof));
        }
        while self.settle()? > 0 {}
        let at = self.at.clone();
        self.session.command("end_of_write", |state| {
            let loses = state.has(Habit::LosesTheLastByte);
            if let Some(Node::File(content)) = state.item(&at).map(|item| &mut item.node)
                && loses
            {
                content.pop();
            }
            Ok(())
        })?;
        Ok(self.session)
    }
}
