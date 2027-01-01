//! A `WebDAV` server that is none, for tests: a tree of folders in memory behind a port of this computer. It
//! writes what Nextcloud, Apache (as on a Synology) and IIS write, and does wrong what it is told to.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// The certificate of the server with TLS, and another one.
const NAS: &[u8] = include_bytes!("certs/nas.pem");
const OTHER: &[u8] = include_bytes!("certs/other.pem");

/// When everything here was changed last: 884,597,156 seconds after 1970 began.
const CHANGED: &str = "Mon, 12 Jan 1998 09:25:56 GMT";

/// `teacher:hunter2`, as it is sent.
pub const LOGIN: &str = "Basic dGVhY2hlcjpodW50ZXIy";

/// How much there is where `Habit::IsFull` is not.
pub const FREE: u64 = 5_000_000;

/// Whose answers the server gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Nextcloud,
    Apache,
    Iis,
}

/// What the server does otherwise than a good one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Habit {
    /// A file that comes in chunks is called well received, and is empty.
    EmptiesChunks,
    /// A file that goes up is called well received, and is not there.
    KeepsNothing,
    /// Gives a file from its first byte on, whatever is asked for.
    KnowsNoRanges,
    /// A file that comes down ends before it should.
    BreaksOff,
    /// It does not say how long a file is that it sends.
    TellsNoLength,
    /// Nor how long it is in a list.
    TellsNoSizes,
    /// Takes no password that others could read along.
    OnlyDigest,
    /// Lets everybody in.
    AsksNobody,
    /// Whoever leaves out the slash at the end of a folder is sent to where it is.
    SendsToSlash,
    /// Whoever leaves it out hears that it cannot be.
    WantsSlashes,
    /// A whole address is that of another server.
    WantsPaths,
    /// A condition never holds.
    DoubtsAll,
    /// It takes no notice of a condition.
    HeedsNoConditions,
    /// Each answer is the last on its connection.
    HangsUp,
    IsFull,
    /// Refuses a file before it has come.
    WantsNoFiles,
    /// It is a web server, and nothing else.
    HasNoFolders,
    /// Takes the beginning of a file, and then nothing more, without a word.
    Chokes,
    /// It says that it has no room when a file has only begun to come.
    AnswersEarly,
    /// An offer of a file is an error.
    KnowsNoOffers,
    /// As that, and it says so only when the file has begun to come.
    RefusesOffersLate,
    /// It has a file when it was only offered one, and keeps nothing.
    TakesOffersForFiles,
    /// It waits for a file that was only offered.
    HearsNoOffers,
    /// It says that it does not know somebody who may not have the folder `private`, which is everybody.
    KeepsAFolder,
    /// Lets everybody read, and wants a login only where something is changed.
    AsksForChanges,
    /// A file that it sends comes in chunks.
    SendsChunks,
    /// It moves and copies, and the one in front of it says that it is not there.
    LosesAnswers,
}

/// A file, or a folder where there is no content.
#[derive(Clone, Debug)]
struct Node {
    content: Option<Vec<u8>>,
    tag: u64,
}

/// What somebody has asked for.
#[derive(Clone, Debug)]
pub struct Asked {
    pub method: String,
    /// As it was written.
    pub target: String,
    pub headers: Vec<(String, String)>,
    /// How many bytes came after that.
    pub sent: u64,
    /// The number of the connection, from 1 on.
    pub connection: usize,
}

impl Asked {
    pub fn header(&self, name: &str) -> Option<&str> {
        let is_it = |(other, _): &&(String, String)| other.eq_ignore_ascii_case(name);
        self.headers.iter().find(is_it).map(|(_, value)| &**value)
    }
}

type Hook = Arc<dyn Fn(&Asked) -> Option<Vec<u8>> + Send + Sync>;

struct State {
    shape: Shape,
    habits: Vec<Habit>,
    /// By path: none for the top folder, `a/b` for what is below.
    tree: BTreeMap<String, Node>,
    tags: u64,
    asked: Vec<Asked>,
    connections: usize,
    /// Of connections that may be open.
    sockets: Vec<TcpStream>,
    hook: Option<Hook>,
    late: Duration,
    has_ended: bool,
}

struct Shared {
    state: Mutex<State>,
    ended: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// See the [module](self).
pub struct Httpd {
    pub port: u16,
    shared: Arc<Shared>,
}

/// The certificate of a server with TLS, and the one of the other.
pub fn certificates() -> [CertificateDer<'static>; 2] {
    [NAS, OTHER].map(|pem| CertificateDer::from_pem_slice(pem).unwrap())
}

fn config(pem: &[u8]) -> Arc<ServerConfig> {
    #[allow(deprecated, reason = "as in the program")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let certificate = CertificateDer::from_pem_slice(pem).unwrap();
    let key = PrivateKeyDer::from_pem_slice(pem).unwrap();
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    Arc::new(config)
}

impl Httpd {
    pub fn new(shape: Shape) -> Httpd {
        Self::with(shape, None)
    }

    /// One that speaks TLS, with its certificate or the other one.
    pub fn with_tls(shape: Shape, is_other: bool) -> Httpd {
        Self::with(shape, Some(config(if is_other { OTHER } else { NAS })))
    }

    fn with(shape: Shape, tls: Option<Arc<ServerConfig>>) -> Httpd {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let top = Node {
            content: None,
            tag: 0,
        };
        let state = State {
            shape,
            habits: Vec::new(),
            tree: BTreeMap::from([(String::new(), top)]),
            tags: 0,
            asked: Vec::new(),
            connections: 0,
            sockets: Vec::new(),
            hook: None,
            late: Duration::ZERO,
            has_ended: false,
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            ended: Condvar::new(),
        });
        let served = Arc::clone(&shared);
        thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(socket) = socket else { continue };
                let mut state = served.state();
                if state.has_ended {
                    return;
                }
                state.connections += 1;
                let number = state.connections;
                state.sockets.extend(socket.try_clone());
                drop(state);
                let (served, tls) = (Arc::clone(&served), tls.clone());
                // What goes wrong here is what the other side made of it.
                thread::spawn(move || {
                    let _ = socket.set_nodelay(true);
                    let whole = socket.try_clone();
                    let stream: Box<dyn Stream> = match tls {
                        Some(config) => {
                            let conn = ServerConnection::new(config).unwrap();
                            let mut stream = StreamOwned::new(conn, socket);
                            if stream.conn.complete_io(&mut stream.sock).is_err() {
                                return is_wrong_there(stream.sock);
                            }
                            Box::new(stream)
                        }
                        None if is_tls(&socket) => return is_wrong_there(socket),
                        None => Box::new(socket),
                    };
                    let _ = serve(&served, stream, number);
                    // There is another one of it in `sockets`, which would keep it open.
                    let _ = whole.map(|socket| socket.shutdown(Shutdown::Both));
                });
            }
        });
        Httpd { port, shared }
    }

    pub fn has(&self, habit: Habit) {
        self.shared.state().habits.push(habit);
    }

    pub fn is_good_again(&self) {
        self.shared.state().habits.clear();
    }

    /// Calls `hook` with everything that is asked for, before it is done. What it gives is sent as the whole
    /// answer.
    pub fn on_asked(&self, hook: impl Fn(&Asked) -> Option<Vec<u8>> + Send + Sync + 'static) {
        self.shared.state().hook = Some(Arc::new(hook));
    }

    pub fn is_late(&self, by: Duration) {
        self.shared.state().late = by;
    }

    pub fn put(&self, path: &str, content: impl Into<Vec<u8>>) {
        self.shared.state().put(path, Some(content.into()));
    }

    pub fn put_folder(&self, path: &str) {
        self.shared.state().put(path, None);
    }

    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.shared.state().tree.get(path)?.content.clone()
    }

    /// Everything that is there, without the top folder. A folder has a slash at its end.
    pub fn paths(&self) -> Vec<String> {
        let state = self.shared.state();
        let all = state.tree.iter().filter(|(path, _)| !path.is_empty());
        let slash = |node: &Node| if node.content.is_none() { "/" } else { "" };
        all.map(|(path, node)| format!("{path}{}", slash(node)))
            .collect()
    }

    /// What was asked for since somebody last wanted to know.
    pub fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.shared.state().asked)
    }

    /// As [`asked`](Self::asked), the methods alone.
    pub fn methods(&self) -> Vec<String> {
        self.asked().into_iter().map(|asked| asked.method).collect()
    }

    pub fn connections(&self) -> usize {
        self.shared.state().connections
    }

    /// Closes all connections, as a server does when nobody has said anything for a while.
    pub fn hangs_up(&self) {
        for socket in self.shared.state().sockets.drain(..) {
            drop(socket.shutdown(Shutdown::Both));
        }
    }
}

impl Drop for Httpd {
    fn drop(&mut self) {
        self.shared.state().has_ended = true;
        self.shared.ended.notify_all();
        self.hangs_up();
        // Wakes who waits for the next one.
        drop(TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)));
    }
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// An answer on its way.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    way: Way,
}

/// How the end of a body is known.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Length,
    Chunks,
    /// By the end of the connection.
    End,
    /// It is not: only so much of it comes.
    Cut(usize),
    /// Nothing comes but the length.
    Head,
}

impl Answer {
    fn of(status: u16) -> Answer {
        let words = "<html><body><h1>The secret plans of /home/teacher</h1></body></html>";
        Answer {
            status,
            headers: Vec::new(),
            body: if status == 204 || status == 201 {
                Vec::new()
            } else {
                words.into()
            },
            way: Way::Length,
        }
    }

    fn with(mut self, name: &str, value: impl Into<String>) -> Answer {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    fn send(&self, stream: &mut dyn Stream) -> io::Result<()> {
        let mut head = format!("HTTP/1.1 {} Words of its own\r\n", self.status);
        for (name, value) in &self.headers {
            write!(head, "{name}: {value}\r\n").unwrap();
        }
        let len = self.body.len();
        match self.way {
            Way::Length | Way::Cut(_) | Way::Head if self.status != 204 => {
                write!(head, "Content-Length: {len}\r\n").unwrap();
            }
            Way::Chunks => head += "Transfer-Encoding: chunked\r\n",
            Way::End => head += "Connection: close\r\n",
            _ => {}
        }
        let mut sent = (head + "\r\n").into_bytes();
        match self.way {
            Way::Length | Way::End => sent.extend(&self.body),
            Way::Cut(at) => sent.extend(&self.body[..at]),
            Way::Chunks => {
                // Pieces that end where nothing else does.
                for piece in self.body.chunks(1_003) {
                    sent.extend(format!("{:x}\r\n", piece.len()).bytes());
                    sent.extend(piece);
                    sent.extend(b"\r\n");
                }
                sent.extend(b"0\r\n\r\n");
            }
            Way::Head => {}
        }
        stream.write_all(&sent)?;
        stream.flush()
    }
}

/// Answers what comes on one connection.
/// Whether the first thing that comes is the greeting of TLS.
fn is_tls(socket: &TcpStream) -> bool {
    let mut first = [0];
    socket.peek(&mut first).is_ok_and(|read| read == 1) && first == [0x16]
}

/// Says to who speaks TLS or does not, where it is the other way round, what the servers in use say.
fn is_wrong_there(mut socket: TcpStream) {
    let _ = Answer::of(400).send(&mut socket);
    // It would get lost when something is left unread.
    let _ = socket.shutdown(Shutdown::Write);
    let _ = io::copy(&mut socket, &mut io::sink());
}

fn serve(shared: &Shared, stream: Box<dyn Stream>, number: usize) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    while let Some(mut asked) = read_head(&mut stream, number)? {
        let (is_refused, late) = {
            let state = shared.state();
            (
                asked.method == "PUT"
                    && (state.has(Habit::WantsNoFiles) || state.has(Habit::IsFull)),
                state.late,
            )
        };
        let waits = asked.header("expect").is_some();
        if asked.method == "PUT" {
            let has = |habit| shared.state().has(habit);
            if has(Habit::Chokes) {
                return choke(shared, &mut stream, &mut asked);
            }
            if has(Habit::AnswersEarly) {
                stream.by_ref().take(10_000).read_to_end(&mut Vec::new())?;
                Answer::of(507).send(&mut **stream.get_mut())?;
                stream.get_mut().flush()?;
                // It still takes the rest, as long as somebody sends it.
                asked.sent = 10_000 + io::copy(&mut stream, &mut io::sink()).unwrap_or(0);
                shared.state().asked.push(asked);
                return Ok(());
            }
            if waits && has(Habit::KnowsNoOffers) {
                return Answer::of(417).send(&mut **stream.get_mut());
            }
            if waits && has(Habit::RefusesOffersLate) {
                stream.by_ref().take(10_000).read_to_end(&mut Vec::new())?;
                Answer::of(417).send(&mut **stream.get_mut())?;
                io::copy(&mut stream, &mut io::sink())?;
                return Ok(());
            }
            if waits && has(Habit::TakesOffersForFiles) {
                return Answer::of(201).send(&mut **stream.get_mut());
            }
        }
        let body = if waits && is_refused {
            Vec::new()
        } else {
            if waits && !shared.state().has(Habit::HearsNoOffers) {
                let goes_on = b"HTTP/1.1 100 Continue\r\n\r\n";
                stream.get_mut().write_all(goes_on)?;
                stream.get_mut().flush()?;
            }
            read_body(&mut stream, &asked)?
        };
        asked.sent = body.len() as u64;
        let hook = {
            let mut state = shared.state();
            state.asked.push(asked.clone());
            state.hook.clone()
        };
        thread::sleep(late);
        if let Some(raw) = hook.and_then(|hook| hook(&asked)) {
            stream.get_mut().write_all(&raw)?;
            stream.get_mut().flush()?;
            // One that does not say how long it is ends with the connection, unless it says otherwise.
            let raw = String::from_utf8_lossy(&raw);
            if ["Content-Length", "keep-alive"]
                .iter()
                .any(|it| raw.contains(it))
            {
                continue;
            }
            return Ok(());
        }
        let mut state = shared.state();
        let mut answer = state.answer(&asked, body);
        let hangs_up = state.has(Habit::HangsUp);
        drop(state);
        if hangs_up {
            answer = answer.with("Connection", "close");
        }
        answer.send(&mut **stream.get_mut())?;
        let is_last = waits && is_refused || matches!(answer.way, Way::End | Way::Cut(_));
        if hangs_up || is_last {
            return Ok(());
        }
    }
    Ok(())
}

/// Takes the beginning of a file, calls the hook, and waits for the end of the server.
fn choke(
    shared: &Shared,
    stream: &mut BufReader<Box<dyn Stream>>,
    asked: &mut Asked,
) -> io::Result<()> {
    if asked.header("expect").is_some() {
        stream
            .get_mut()
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    asked.sent = stream.take(10_000).read_to_end(&mut Vec::new())? as u64;
    let hook = shared.state().hook.clone();
    hook.and_then(|hook| hook(asked));
    let goes_on = |state: &mut State| !state.has_ended;
    drop(shared.ended.wait_while(shared.state(), goes_on));
    Ok(())
}

fn read_line(stream: &mut BufReader<Box<dyn Stream>>) -> io::Result<String> {
    let mut line = String::new();
    stream.read_line(&mut line)?;
    Ok(line.trim_end().to_owned())
}

fn read_head(
    stream: &mut BufReader<Box<dyn Stream>>,
    connection: usize,
) -> io::Result<Option<Asked>> {
    let line = read_line(stream)?;
    let mut words = line.split(' ');
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Ok(None);
    };
    let mut headers = Vec::new();
    loop {
        let line = read_line(stream)?;
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    Ok(Some(Asked {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        sent: 0,
        connection,
    }))
}

fn read_body(stream: &mut BufReader<Box<dyn Stream>>, asked: &Asked) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    if let Some(len) = asked.header("content-length") {
        let len: u64 = len.parse().unwrap();
        if stream.take(len).read_to_end(&mut body)? as u64 != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    } else if asked.header("transfer-encoding").is_some() {
        loop {
            let len = u64::from_str_radix(&read_line(stream)?, 16).unwrap();
            stream.take(len).read_to_end(&mut body)?;
            read_line(stream)?;
            if len == 0 {
                break;
            }
        }
    }
    Ok(body)
}

fn unescaped(path: &str) -> String {
    let (mut bytes, mut rest) = (Vec::new(), path.as_bytes());
    while let Some((first, after)) = rest.split_first() {
        if *first == b'%' {
            let hex = str::from_utf8(&after[..2]).unwrap();
            bytes.push(u8::from_str_radix(hex, 16).unwrap());
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8(bytes).unwrap()
}

/// The path of a target, as the tree has it, and whether it had a slash at its end.
fn path_of(target: &str) -> (String, bool) {
    let path = unescaped(target);
    (path.trim_matches('/').to_owned(), path.ends_with('/'))
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(above, _)| above)
}

impl State {
    fn has(&self, habit: Habit) -> bool {
        self.habits.contains(&habit)
    }

    fn put(&mut self, path: &str, content: Option<Vec<u8>>) {
        for (slash, _) in path.match_indices('/') {
            let above = path[..slash].to_owned();
            self.tree.entry(above).or_insert(Node {
                content: None,
                tag: 0,
            });
        }
        self.tags += 1;
        let tag = self.tags;
        self.tree.insert(path.to_owned(), Node { content, tag });
    }

    fn answer(&mut self, asked: &Asked, body: Vec<u8>) -> Answer {
        let (path, has_slash) = path_of(&asked.target);
        let is_known = asked.header("authorization") == Some(LOGIN);
        let reads = ["GET", "HEAD", "OPTIONS", "PROPFIND"].contains(&&*asked.method);
        let is_free = self.has(Habit::AsksNobody) || reads && self.has(Habit::AsksForChanges);
        let is_kept = self.has(Habit::KeepsAFolder) && path.split('/').next() == Some("private");
        if !is_free && !is_known || is_kept || self.has(Habit::OnlyDigest) {
            let way = if self.has(Habit::OnlyDigest) {
                "Digest realm=\"Basic things\", nonce=\"1\""
            } else {
                "Basic realm=\"things\""
            };
            return Answer::of(401).with("WWW-Authenticate", way);
        }
        let is_folder = self
            .tree
            .get(&path)
            .is_some_and(|node| node.content.is_none());
        if is_folder && !has_slash && asked.method != "MKCOL" {
            if self.has(Habit::SendsToSlash) {
                let to = format!("http://elsewhere.example.com{}/", asked.target);
                return Answer::of(301).with("Location", to);
            }
            if self.has(Habit::WantsSlashes) && asked.method != "PROPFIND" {
                return Answer::of(409);
            }
        }
        match asked.method.as_str() {
            "GET" | "HEAD" => self.give(asked, &path),
            _ if self.has(Habit::HasNoFolders) => Answer::of(405),
            "OPTIONS" => Answer::of(200).with("DAV", "1, 2"),
            "PROPFIND" => self.tell(asked, &path),
            "MKCOL" if !has_slash && self.has(Habit::WantsSlashes) => Answer::of(409),
            "MKCOL" | "PUT" => self.take(asked, &path, body),
            "DELETE" => self.remove(&path),
            "MOVE" | "COPY" => self.shift(asked, &path),
            _ => Answer::of(501),
        }
    }

    fn give(&self, asked: &Asked, path: &str) -> Answer {
        let content = self.tree.get(path).and_then(|node| node.content.clone());
        let Some(content) = content else {
            return Answer::of(404);
        };
        let from = asked
            .header("range")
            .filter(|_| !self.has(Habit::KnowsNoRanges))
            .and_then(|range| range.strip_prefix("bytes=")?.strip_suffix('-'))
            .map(|from| from.parse::<usize>().unwrap());
        let mut answer = match from {
            Some(from) if from >= content.len() => return Answer::of(416),
            Some(from) => {
                let (last, all) = (content.len() - 1, content.len());
                let mut answer =
                    Answer::of(206).with("Content-Range", format!("bytes {from}-{last}/{all}"));
                answer.body = content[from..].to_vec();
                answer
            }
            None => Answer {
                body: content,
                ..Answer::of(200)
            },
        };
        answer.way = if asked.method == "HEAD" {
            if self.has(Habit::TellsNoLength) {
                answer.body.clear();
                Way::End
            } else {
                Way::Head
            }
        } else if self.has(Habit::BreaksOff) {
            Way::Cut(answer.body.len() / 2)
        } else if self.has(Habit::SendsChunks) {
            Way::Chunks
        } else if self.has(Habit::TellsNoLength) {
            Way::End
        } else {
            Way::Length
        };
        answer
    }

    fn tell(&self, asked: &Asked, path: &str) -> Answer {
        let Some(node) = self.tree.get(path) else {
            return Answer::of(404);
        };
        let mut items = vec![(path, node)];
        if asked.header("depth") == Some("1") && node.content.is_none() {
            let below = self.tree.iter();
            items.extend(
                below
                    .filter(|(other, _)| !other.is_empty() && parent(other) == path)
                    .map(|(other, node)| (&**other, node)),
            );
        }
        let host = asked.header("host").unwrap();
        let told: String = items
            .iter()
            .map(|(path, node)| self.item(path, node, host))
            .collect();
        let (open, close) = match self.shape {
            Shape::Nextcloud => (
                "<?xml version=\"1.0\"?>\n<d:multistatus xmlns:d=\"DAV:\" \
                 xmlns:s=\"http://sabredav.org/ns\" xmlns:oc=\"http://owncloud.org/ns\">",
                "</d:multistatus>",
            ),
            Shape::Apache => (
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
                 <D:multistatus xmlns:D=\"DAV:\" xmlns:ns0=\"DAV:\">\n",
                "</D:multistatus>\n",
            ),
            Shape::Iis => (
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
                 <a:multistatus xmlns:b=\"urn:uuid:c2f41010-65b3-11d1-a29f-00aa00c14882/\" \
                 xmlns:a=\"DAV:\">",
                "</a:multistatus>",
            ),
        };
        Answer {
            body: format!("{open}{told}{close}").into_bytes(),
            way: if self.shape == Shape::Iis {
                Way::Length
            } else {
                Way::Chunks
            },
            ..Answer::of(207)
        }
    }

    /// What is told of one item, as each of the three writes it.
    fn item(&self, path: &str, node: &Node, host: &str) -> String {
        let is_folder = node.content.is_none();
        let size = node.content.as_ref().map_or(0, Vec::len);
        let (size, tag) = (size.to_string(), node.tag);
        let size = if self.has(Habit::TellsNoSizes) {
            "no idea"
        } else {
            &size
        };
        let free = if self.has(Habit::IsFull) { 0 } else { FREE };
        let slash = if is_folder && !path.is_empty() {
            "/"
        } else {
            ""
        };
        match self.shape {
            Shape::Nextcloud => {
                let href = escaped(path, |byte| byte.is_ascii_alphanumeric() || byte == b'.');
                let (kind, own) = if is_folder {
                    ("<d:collection/>", String::new())
                } else {
                    let own = format!("<d:getcontentlength>{size}</d:getcontentlength>");
                    ("", own)
                };
                format!(
                    "<d:response><d:href>/{href}{slash}</d:href><d:propstat><d:prop>\
                     <d:resourcetype>{kind}</d:resourcetype>{own}\
                     <d:getlastmodified>{CHANGED}</d:getlastmodified>\
                     <d:getetag>&quot;{tag}&quot;</d:getetag>\
                     <d:quota-available-bytes>{free}</d:quota-available-bytes>\
                     <d:quota-used-bytes>70</d:quota-used-bytes></d:prop>\
                     <d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop>\
                     <oc:favorite/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status>\
                     </d:propstat></d:response>"
                )
            }
            Shape::Apache => {
                let is_plain = |byte: u8| byte.is_ascii_graphic() && !b"%<>&?#[]".contains(&byte);
                let href = escaped(path, is_plain);
                let (kind, own) = if is_folder {
                    ("<D:collection/>", String::new())
                } else {
                    let own = format!("<lp1:getcontentlength>{size}</lp1:getcontentlength>\n");
                    ("", own)
                };
                format!(
                    "<D:response xmlns:lp1=\"DAV:\" xmlns:lp2=\"http://apache.org/dav/props/\">\n\
                     <D:href>/{href}{slash}</D:href>\n<D:propstat>\n<D:prop>\n\
                     <lp1:resourcetype>{kind}</lp1:resourcetype>\n{own}\
                     <lp1:getlastmodified>{CHANGED}</lp1:getlastmodified>\n\
                     <lp1:getetag>\"{tag}\"</lp1:getetag>\n\
                     <D:quota-available-bytes>{free}</D:quota-available-bytes>\n\
                     <D:quota-used-bytes>70</D:quota-used-bytes>\n</D:prop>\n\
                     <D:status>HTTP/1.1 200 OK</D:status>\n</D:propstat>\n</D:response>\n"
                )
            }
            Shape::Iis => {
                let is_plain = |byte: u8| byte.is_ascii_graphic() && !b"%<>?#[]".contains(&byte);
                let href = escaped(path, is_plain).replace('&', "&amp;");
                let kind = if is_folder { "<a:collection/>" } else { "" };
                format!(
                    "<a:response><a:href>http://{host}/{href}{slash}</a:href><a:propstat>\
                     <a:status>HTTP/1.1 200 OK</a:status><a:prop>\
                     <a:getcontentlength b:dt=\"int\">{size}</a:getcontentlength>\
                     <a:resourcetype>{kind}</a:resourcetype><a:getetag>\"{tag}\"</a:getetag>\
                     <a:quota-available-bytes>{free}</a:quota-available-bytes>\
                     <a:quota-used-bytes>70</a:quota-used-bytes>\
                     <a:getlastmodified b:dt=\"dateTime.rfc1123\">{CHANGED}</a:getlastmodified>\
                     </a:prop></a:propstat></a:response>"
                )
            }
        }
    }

    /// Takes a file, or makes a folder.
    fn take(&mut self, asked: &Asked, path: &str, body: Vec<u8>) -> Answer {
        let (there, is_file) = (self.tree.get(path), asked.method == "PUT");
        let is_folder = there.is_some_and(|node| node.content.is_none());
        let (is_there, above) = (there.is_some(), self.tree.get(parent(path)));
        if above.is_none_or(|above| above.content.is_some()) {
            return Answer::of(409);
        }
        if is_folder || is_there && !is_file {
            return Answer::of(405);
        }
        if is_file && self.has(Habit::WantsNoFiles) {
            return Answer::of(403);
        }
        if is_file && self.has(Habit::IsFull) {
            return Answer::of(507);
        }
        if is_there && asked.header("if-none-match") == Some("*") {
            return Answer::of(412);
        }
        let is_chunked = asked.header("transfer-encoding").is_some();
        let content = if is_chunked && self.has(Habit::EmptiesChunks) {
            Vec::new()
        } else {
            body
        };
        if !(is_file && self.has(Habit::KeepsNothing)) {
            self.put(path, is_file.then_some(content));
        }
        Answer::of(if is_there { 204 } else { 201 })
    }

    fn remove(&mut self, path: &str) -> Answer {
        if self.tree.remove(path).is_none() {
            return Answer::of(404);
        }
        let below = format!("{path}/");
        self.tree.retain(|other, _| !other.starts_with(&below));
        Answer::of(204)
    }

    /// Moves or copies.
    fn shift(&mut self, asked: &Asked, path: &str) -> Answer {
        let Some(to) = asked.header("destination") else {
            return Answer::of(400);
        };
        let host = asked.header("host").unwrap();
        let to = match to.split_once("://") {
            Some(_) if self.has(Habit::WantsPaths) => return Answer::of(502),
            Some((_, rest)) => match rest.strip_prefix(host) {
                Some(path) => path,
                None => return Answer::of(502),
            },
            None => to,
        };
        let (to, _) = path_of(to);
        if !self.tree.contains_key(path) {
            return Answer::of(404);
        }
        let there = self.tree.get(&to).map(|node| node.tag);
        if !self.tree.contains_key(parent(&to)) {
            return Answer::of(409);
        }
        if there.is_some() && asked.header("overwrite") == Some("F") {
            return Answer::of(412);
        }
        let condition = asked.header("if");
        if let Some(condition) = condition.filter(|_| !self.has(Habit::HeedsNoConditions)) {
            let holds = there.is_some_and(|tag| condition.contains(&format!("([\"{tag}\"])")));
            if !holds || self.has(Habit::DoubtsAll) {
                return Answer::of(412);
            }
        }
        let below = format!("{path}/");
        let all: Vec<(String, Node)> = self
            .tree
            .iter()
            .filter(|(other, _)| *other == path || other.starts_with(&below))
            .map(|(other, node)| (format!("{to}{}", &other[path.len()..]), node.clone()))
            .collect();
        self.remove(&to);
        if asked.method == "MOVE" {
            self.remove(path);
        }
        self.tree.extend(all);
        if self.has(Habit::LosesAnswers) {
            return Answer::of(502);
        }
        Answer::of(if there.is_some() { 204 } else { 201 })
    }
}

/// `path` with everything but the slashes and what `is_plain` as `%20`.
fn escaped(path: &str, is_plain: impl Fn(u8) -> bool) -> String {
    path.bytes()
        .map(|byte| {
            if byte == b'/' || is_plain(byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02x}")
            }
        })
        .collect()
}
