//! The connection below `WebDAV`, through which `ureq` says and hears everything.
//!
//! `ureq` is never told the password: it keeps what it sends in memory that nobody wipes, and it writes
//! logs of its own. The line that signs in is put into each request here, on its way out. Nor does it look
//! for the server: it asks one that has no name, and is given the connection that was made here.
//!
//! The same connection is used for one request after the other. When the server has closed it meanwhile,
//! another one is made, to the same server with the same certificate.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rf_core::{RemoteProblem, Secret};
use ureq::Agent;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, Transport,
};

use crate::pool::lock;
use crate::session::Target;
use crate::stop::{OnPull, Stop};
use crate::tls::{Tls, TlsStream};
use crate::wire::{dial, shut_by};

/// How much is sent, and taken, at a time. The head of an answer has to fit in.
const PIECE: usize = 64 * 1024;

/// What `ureq` thinks the server is called.
pub(crate) const NOWHERE: &str = "http://server";

/// What the first answer of a server that speaks HTTP begins with.
const HTTP: &[u8] = b"HTTP/";

/// The way to one server.
pub(crate) struct Line {
    host: String,
    port: u16,
    tls: Option<Tls>,
    stop: Stop,
    /// What is put into each request: a line with its end.
    login: Option<Secret>,
    /// The connection that has shown who the server is, until the first request is sent on it.
    ready: Mutex<Option<Stream>>,
    /// Whether what goes out next is the beginning of a request.
    begins: AtomicBool,
    /// Whether the request says who asks.
    signs_in: AtomicBool,
    /// Whether the request takes a file along.
    has_file: AtomicBool,
    /// What the server has answered before it had the whole request, or 0.
    early: AtomicU16,
}

/// It has the host and the password in it.
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Line")
    }
}

impl Line {
    /// Connects, and finds out who the server is. Nothing is said to it yet.
    pub(crate) fn open(
        to: &Target<'_>,
        has_tls: bool,
        login: Option<Secret>,
        stop: &Stop,
    ) -> io::Result<Line> {
        let profile = to.profile;
        let tls = has_tls.then(|| Tls::new(profile.trusted)).transpose()?;
        if let Some(tls) = &tls {
            tls.heeds(stop);
        }
        let mut line = Line {
            host: profile.host.clone(),
            port: profile.port,
            tls,
            stop: stop.clone(),
            login,
            ready: Mutex::new(None),
            begins: AtomicBool::new(false),
            signs_in: AtomicBool::new(true),
            has_file: AtomicBool::new(false),
            early: AtomicU16::new(0),
        };
        let made = line.connect(|address| to.found.met(address));
        if let Some(tls) = &line.tls {
            tls.tell(to.found);
        }
        line.ready = Mutex::new(Some(made?));
        Ok(line)
    }

    fn connect(&self, met: impl FnOnce(IpAddr)) -> io::Result<Stream> {
        let tcp = dial(&self.host, self.port, &self.stop)?;
        met(tcp.peer_addr()?.ip());
        let shut = shut_by(&self.stop, &tcp)?;
        let wire = match &self.tls {
            Some(tls) => Wire::Tls(Box::new(tls.wrap(&self.host, tcp)?)),
            None => Wire::Plain(tcp),
        };
        Ok(Stream { wire, _shut: shut })
    }

    /// What sends requests on this.
    pub(crate) fn agent(self: &Arc<Self>) -> Agent {
        let name = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));
        let config = Agent::config_builder()
            .http_status_as_error(false)
            // A redirect may lead to another server, and the password with it.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .allow_non_standard_methods(true)
            .proxy(None)
            .user_agent(name)
            .max_idle_connections(1)
            .max_idle_connections_per_host(1)
            // Whether the server still has it is found out before it is used.
            .max_idle_age(Duration::MAX)
            .build();
        Agent::with_parts(config, Plug(Arc::clone(self)), Nowhere)
    }

    /// Called before each request, which takes a file along or not, and the login or not.
    pub(crate) fn begins(&self, has_file: bool, signs_in: bool) {
        self.early.store(0, Ordering::Release);
        self.has_file.store(has_file, Ordering::Release);
        self.signs_in.store(signs_in, Ordering::Release);
        self.begins.store(true, Ordering::Release);
    }

    /// The status of an answer that came before the request was all there. The rest of it was not sent.
    pub(crate) fn early(&self) -> Option<u16> {
        match self.early.load(Ordering::Acquire) {
            0 => None,
            status => Some(status),
        }
    }

    pub(crate) fn stop(&self) -> &Stop {
        &self.stop
    }

    /// Whether there is anything to sign in with.
    pub(crate) fn has_login(&self) -> bool {
        self.login.is_some()
    }
}

/// A connection, which ends with the [`Stop`] of its line.
struct Stream {
    wire: Wire,
    _shut: OnPull,
}

enum Wire {
    Plain(TcpStream),
    Tls(Box<TlsStream>),
}

impl Stream {
    fn socket(&self) -> &TcpStream {
        match &self.wire {
            Wire::Plain(tcp) => tcp,
            Wire::Tls(tls) => tls.socket(),
        }
    }

    /// Reads what is here already. None when there is nothing.
    fn read_at_once(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        self.socket().set_nonblocking(true)?;
        let read = self.read(buffer);
        self.socket().set_nonblocking(false)?;
        match read {
            Ok(read) => Ok(Some(read)),
            Err(error) if is_nothing_yet(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn is_nothing_yet(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match &mut self.wire {
            Wire::Plain(tcp) => tcp.read(buffer),
            Wire::Tls(tls) => tls.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.wire {
            Wire::Plain(tcp) => tcp.write(bytes),
            Wire::Tls(tls) => tls.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.wire {
            Wire::Plain(tcp) => tcp.flush(),
            Wire::Tls(tls) => tls.flush(),
        }
    }
}

/// Gives `ureq` its connections.
#[derive(Debug)]
struct Plug(Arc<Line>);

impl Connector<()> for Plug {
    type Out = Link;

    fn connect(
        &self,
        _: &ConnectionDetails<'_>,
        _: Option<()>,
    ) -> Result<Option<Link>, ureq::Error> {
        let ready = lock(&self.0.ready).take();
        let stream = match ready {
            Some(stream) => stream,
            None => self.0.connect(|_| {})?,
        };
        Ok(Some(Link {
            line: Arc::clone(&self.0),
            stream,
            buffers: LazyBuffers::new(PIECE, PIECE),
            time: None,
            is_http: false,
        }))
    }
}

/// Looks nothing up: [`Plug`] knows where the server is.
#[derive(Debug)]
struct Nowhere;

impl Resolver for Nowhere {
    fn resolve(
        &self,
        _: &Uri,
        _: &Config,
        _: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut addresses = self.empty();
        addresses.push(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)));
        Ok(addresses)
    }
}

/// One connection in the hands of `ureq`.
struct Link {
    line: Arc<Line>,
    stream: Stream,
    buffers: LazyBuffers,
    /// How long the socket waits for something to read.
    time: Option<Duration>,
    /// Whether the other side has shown that it speaks HTTP.
    is_http: bool,
}

/// What has come and what goes is in it.
impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Link")
    }
}

impl Link {
    fn send(&mut self, amount: usize) -> io::Result<()> {
        self.stream.write_all(&self.buffers.output()[..amount])?;
        self.stream.flush()
    }

    /// Sends the beginning of a request, which has its first line whole, and the login after that.
    fn send_head(&mut self, amount: usize) -> io::Result<()> {
        let signs_in = self.line.signs_in.load(Ordering::Acquire);
        let Some(login) = self.line.login.as_ref().filter(|_| signs_in) else {
            return self.send(amount);
        };
        let head =
            str::from_utf8(&self.buffers.output()[..amount]).map_err(|_| RemoteProblem::Odd)?;
        let (first, rest) = head.split_once("\r\n").ok_or(RemoteProblem::Odd)?;
        // In one piece, which is wiped.
        let mut text = String::with_capacity(amount + login.expose().len());
        for part in [first, "\r\n", login.expose(), rest] {
            text.push_str(part);
        }
        let head = Secret::new(text);
        self.stream.write_all(head.expose().as_bytes())?;
        self.stream.flush()
    }

    /// Sends a part of the body. Of a file, unless the server has answered already: then it does not want
    /// the rest, and may never read it.
    fn send_body(&mut self, amount: usize) -> io::Result<()> {
        if !self.line.has_file.load(Ordering::Acquire) {
            // These few lines go out in any case. Where they are not taken, the answer may be here already.
            let _ = self.send(amount);
            return Ok(());
        }
        self.hear()?;
        let sent = self.send(amount);
        if sent.is_err() {
            // It may have said why before it closed.
            self.hear()?;
        }
        sent
    }

    /// Fails when the server has answered already, or has gone.
    fn hear(&mut self) -> io::Result<()> {
        let came = self.stream.read_at_once(self.buffers.input_append_buf())?;
        if came == Some(0) {
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        self.buffers.input_appended(came.unwrap_or(0));
        let Some(status) = status_of(self.buffers.input()) else {
            return Ok(());
        };
        self.line.early.store(status, Ordering::Release);
        Err(io::ErrorKind::ConnectionAborted.into())
    }

    fn receive(&mut self, time: Option<Duration>) -> io::Result<usize> {
        if self.time != time {
            self.stream.socket().set_read_timeout(time)?;
            self.time = time;
        }
        let read = loop {
            match self.stream.read(self.buffers.input_append_buf()) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                read => break read?,
            }
        };
        self.buffers.input_appended(read);
        if !self.is_http {
            let came = self.buffers.input();
            let most = came.len().min(HTTP.len());
            if came[..most] != HTTP[..most] {
                // Something else, which may have begun to speak by itself.
                return Err(RemoteProblem::Odd.into());
            }
            self.is_http = most == HTTP.len();
        }
        Ok(read)
    }
}

/// The status of the answer that `input` begins with, as soon as it is there. Those that only say that the
/// real one comes later are passed over.
fn status_of(mut input: &[u8]) -> Option<u16> {
    loop {
        let digits = input.get(9..12)?;
        let status = str::from_utf8(digits).ok().and_then(|it| it.parse().ok());
        match status {
            Some(100..200) => {
                let end = input.windows(4).position(|four| four == b"\r\n\r\n")?;
                input = &input[end + 4..];
            }
            Some(status) => return Some(status),
            // It is none: that does not go on.
            None => return Some(999),
        }
    }
}

impl Transport for Link {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, _: NextTimeout) -> Result<(), ureq::Error> {
        if self.line.begins.swap(false, Ordering::AcqRel) {
            self.send_head(amount)?;
        } else {
            self.send_body(amount)?;
        }
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        // Only waiting for leave to send a file has a time here. The rest is for the `Stop`.
        let time = timeout.not_zero().map(|time| *time);
        match self.receive(time) {
            Ok(read) => Ok(read > 0),
            Err(error) if time.is_some() && is_nothing_yet(&error) => {
                Err(ureq::Error::Timeout(timeout.reason))
            }
            Err(error) => Err(error.into()),
        }
    }

    fn is_open(&mut self) -> bool {
        // What comes without having been asked for belongs to no request.
        matches!(self.stream.read_at_once(&mut [0]), Ok(None))
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use ureq::SendBody;
    use ureq::http::Request;

    use super::*;

    /// A line to a server that has answered before it was asked anything, and its other end.
    fn answered(with: &str) -> (Arc<Line>, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut far, _) = listener.accept().unwrap();
        far.write_all(with.as_bytes()).unwrap();
        // Until it is here.
        assert_eq!(near.peek(&mut [0]).unwrap(), 1);
        let stop = Stop::default();
        let shut = shut_by(&stop, &near).unwrap();
        let line = Line {
            host: String::new(),
            port: 0,
            tls: None,
            stop,
            login: None,
            ready: Mutex::new(Some(Stream {
                wire: Wire::Plain(near),
                _shut: shut,
            })),
            begins: AtomicBool::new(false),
            signs_in: AtomicBool::new(true),
            has_file: AtomicBool::new(false),
            early: AtomicU16::new(0),
        };
        (Arc::new(line), far)
    }

    /// Many servers do so: to say no, they need not have read what was asked.
    #[test]
    fn an_early_answer_to_a_question_is_its_answer() {
        for has_file in [false, true] {
            let (line, far) = answered("HTTP/1.1 401 Who\r\nContent-Length: 0\r\n\r\n");
            line.begins(has_file, true);
            let mut asks = &b"what is there?"[..];
            let request = Request::builder()
                .method("PROPFIND")
                .uri(NOWHERE)
                .header("Content-Length", "14")
                .body(SendBody::from_reader(&mut asks));
            let answer = line.agent().run(request.unwrap());
            if has_file {
                // It is not to be sent for nothing.
                answer.unwrap_err();
                assert_eq!(line.early(), Some(401));
            } else {
                assert_eq!(answer.unwrap().status().as_u16(), 401);
            }
            drop(far);
        }
    }

    #[test]
    fn an_early_answer_is_known_by_its_first_line() {
        let (goes_on, other) = (
            "HTTP/1.1 100 Continue\r\n\r\n",
            "HTTP/1.1 103 X\r\nA: b\r\n\r\n",
        );
        for (input, status) in [
            (String::new(), None),
            ("HTTP/1.1 5".into(), None),
            ("HTTP/1.1 507".into(), Some(507)),
            ("HTTP/1.0 403 No\r\n".into(), Some(403)),
            (goes_on.into(), None),
            ("HTTP/1.1 100 Continue\r\n".into(), None),
            (format!("{goes_on}{other}HTTP/1.1 413 Y"), Some(413)),
            ("what is this to be?".into(), Some(999)),
        ] {
            assert_eq!(status_of(input.as_bytes()), status, "{input}");
        }
    }
}
