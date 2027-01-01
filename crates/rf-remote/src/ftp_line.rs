//! The line to an FTP server: one command after another, and beside it one connection at a time for what is
//! in a file or a list.
//!
//! A name goes over it as the bytes that it is, and a line break in one goes nowhere: after it the server
//! would take the rest for a command. A connection for data only ever goes to the computer that the line
//! goes to, whatever address the server names.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rf_core::RemoteProblem;
use suppaftp::types::Response;
use suppaftp::{DataStream, FtpError, ImplFtpStream, Mode, Status, TransferStream};

use crate::answers;
use crate::ftp_known::Known;
use crate::pool::lock;
use crate::profile::Service;
use crate::session::{At, Target};
use crate::stop::{OnPull, Stop};
use crate::tls::{Tls, TlsStream};
use crate::wire::{dial, dial_at, shut_by};

/// No line of a list is longer, and no list.
const LONGEST: usize = 16 * 1024;
const MOST: usize = 64 * 1024 * 1024;

/// How long the reason is waited for when a transfer has broken off.
const REASON: Duration = Duration::from_secs(5);

/// How often a socket is tried that takes nothing just now: soon at first, and then now and then.
const SOON: Duration = Duration::from_micros(100);
const THEN: Duration = Duration::from_millis(4);

/// Text whose letters are bytes, as `suppaftp` wants to have text.
#[derive(Debug)]
struct Bytes;

impl suppaftp::Encoding for Bytes {
    fn decode(&self, bytes: &[u8]) -> String {
        text(bytes)
    }

    fn encode(&self, text: &str) -> io::Result<Vec<u8>> {
        let bytes = text.chars().map(|letter| u8::try_from(u32::from(letter)));
        let bytes: Result<Vec<u8>, _> = bytes.collect();
        bytes.map_err(|_| io::ErrorKind::InvalidInput.into())
    }
}

fn text(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

/// The place `at` as it stands in a command.
pub(crate) fn path_of(at: At<'_>) -> io::Result<Vec<u8>> {
    let mut path = Vec::new();
    for name in at.0 {
        if name.iter().any(|byte| b"\r\n\0".contains(byte)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        path.push(b'/');
        path.extend_from_slice(name);
    }
    if path.is_empty() {
        path.push(b'/');
    }
    Ok(path)
}

/// What the server says to a command.
pub(crate) struct Reply {
    pub(crate) code: u32,
    text: Vec<u8>,
}

impl Reply {
    /// The code is the one of the last line: what comes before may be a part of a text.
    fn of(response: Response) -> io::Result<Reply> {
        let text = response.body;
        let last = text.trim_ascii_end();
        let begin = last.iter().rposition(|byte| *byte == b'\n');
        let code = last[begin.map_or(0, |at| at + 1)..].get(..3);
        let code = code.and_then(|code| std::str::from_utf8(code).ok()?.parse().ok());
        let code = code.ok_or(RemoteProblem::Odd)?;
        Ok(Reply { code, text })
    }

    pub(crate) fn lines(&self) -> impl Iterator<Item = &[u8]> {
        let lines = self.text.split(|byte| *byte == b'\n');
        lines.map(|line| line.strip_suffix(b"\r").unwrap_or(line))
    }

    /// Whether one of `words` is in the text, and not because it is in `own`, which the server repeats.
    pub(crate) fn has_one_of(&self, words: &[&str], own: &[u8]) -> bool {
        let is_in = |text: &[u8], word: &str| {
            let mut parts = text.windows(word.len());
            parts.any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
        };
        words
            .iter()
            .any(|word| is_in(&self.text, word) && !is_in(own, word))
    }

    /// What is said after the code.
    pub(crate) fn rest(&self) -> &[u8] {
        let last = self
            .text
            .trim_ascii_end()
            .rsplit(|byte| *byte == b'\n')
            .next();
        let rest = last.and_then(|line| line.get(4..));
        rest.unwrap_or_default().trim_ascii()
    }

    /// Whether the server does not know the command, or not that kind of it.
    pub(crate) fn is_unknown(&self) -> bool {
        matches!(self.code, 500 | 502 | 504)
    }

    /// The error it is when the command was not done.
    pub(crate) fn error(&self) -> io::Error {
        answers::ftp(self.code)
    }

    /// As [`error`](Self::error), for a command about `path`. Where the server has one answer for
    /// everything, its words say at times that nothing is there.
    pub(crate) fn error_of(&self, path: &[u8]) -> io::Error {
        const GONE: [&str; 5] = [
            "no such",
            "not found",
            "not exist",
            "cannot find",
            "can't find",
        ];
        let is_unclear = matches!(self.code, 450 | 550);
        if is_unclear
            && self.has_one_of(&GONE, path)
            && !self.has_one_of(&["denied", "permission", "allowed"], b"")
        {
            return io::ErrorKind::NotFound.into();
        }
        self.error()
    }
}

/// Why no data comes.
pub(crate) enum Failed {
    /// The server does not do it. The line is as it was.
    Refused(Reply),
    /// The line is of no use any more.
    Broken(io::Error),
}

impl Failed {
    /// The error it is for a command about `path`.
    pub(crate) fn into_error(self, path: &[u8]) -> io::Error {
        match self {
            Self::Refused(reply) => reply.error_of(path),
            Self::Broken(error) => error,
        }
    }
}

/// How it is with the connection for data that was asked for last.
#[derive(Default)]
struct Data {
    /// Whether the server has named a port, and whether somebody is there.
    is_named: bool,
    is_there: bool,
    shut: Option<OnPull>,
}

/// See the [module](self).
pub(crate) struct Line {
    ftp: ImplFtpStream<TlsStream>,
    control: TcpStream,
    data: Arc<Mutex<Data>>,
    tls: Option<Tls>,
    stop: Stop,
    known: Arc<Mutex<Known>>,
    _shut: OnPull,
}

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Line")
    }
}

impl Line {
    /// Connects. With FTPS nobody can read along from here on, and the server is the right one.
    pub(crate) fn open(
        to: &Target<'_>,
        known: &Arc<Mutex<Known>>,
        stop: &Stop,
    ) -> io::Result<Line> {
        let profile = to.profile;
        let tcp = dial(&profile.host, profile.port, stop)?;
        let peer = tcp.peer_addr()?;
        to.found.met(peer.ip());
        let shut = shut_by(stop, &tcp)?;
        let control = tcp.try_clone()?;
        let data = Arc::new(Mutex::new(Data::default()));
        let ftp = ImplFtpStream::connect_with_stream(tcp).map_err(no_greeting)?;
        let ftp = ftp.passive_stream_builder(dials(peer, Arc::clone(&data), stop.clone()));
        let (mut ftp, tls) = if profile.service == Service::Ftps {
            let tls = Tls::new(profile.trusted)?;
            tls.heeds(stop);
            let safe = ftp.into_secure(tls.clone(), &profile.host);
            // Who it is counts also when that was the end of it: a person may have to decide.
            tls.tell(to.found);
            let safe = safe.map_err(|error| not_safe(&error, &tls))?;
            tls.only_this_one();
            (safe, Some(tls))
        } else {
            (ftp, None)
        };
        ftp.set_encoding(Bytes);
        // Only the port counts either way; but with this, no address is an odd one.
        ftp.set_passive_nat_workaround(true);
        Ok(Line {
            ftp,
            control,
            data,
            tls,
            stop: stop.clone(),
            known: Arc::clone(known),
            _shut: shut,
        })
    }

    /// Signs in. The answer is that to the last of the commands.
    pub(crate) fn sign_in(&mut self, user: &[u8], password: &[u8]) -> Result<(), Failed> {
        let signed = self.ftp.login(text(user), text(password));
        signed.map_err(|error| self.failed(error))
    }

    /// Says `verb`, with `rest` after a blank where there is one, and gives the answer, whatever it is.
    pub(crate) fn ask(&mut self, verb: &str, rest: &[u8]) -> io::Result<Reply> {
        match self.ftp.custom_command(command(verb, rest), &[]) {
            Ok(response) | Err(FtpError::UnexpectedResponse(response)) => Reply::of(response),
            Err(error) => Err(broken(&error)),
        }
    }

    /// As [`ask`](Self::ask), for a command about `path` that is done when the answer is one of `codes`.
    pub(crate) fn have_done(&mut self, verb: &str, path: &[u8], codes: &[u32]) -> io::Result<()> {
        let reply = self.ask(verb, path)?;
        if codes.contains(&reply.code) {
            return Ok(());
        }
        Err(reply.error_of(path))
    }

    /// Begins `verb` with `path`, which sends something here or there, from the byte `from` of it on.
    pub(crate) fn transfer(
        &mut self,
        verb: &str,
        path: &[u8],
        from: u64,
    ) -> Result<Transfer, Failed> {
        let extended = lock(&self.known).extended;
        if extended != Some(false) {
            let begun = self.begin(Mode::ExtendedPassive, verb, path, from);
            let (is_named, is_there) = {
                let data = lock(&self.data);
                (data.is_named, data.is_there)
            };
            if is_there {
                lock(&self.known).extended = Some(true);
            }
            // It does not know the command; or something between here and there only lets through what it
            // has read in an answer to the older one.
            let is_in_vain = match &begun {
                Err(Failed::Refused(_)) => !is_named,
                Err(Failed::Broken(_)) => is_named && !is_there && extended.is_none(),
                Ok(_) => false,
            };
            if !is_in_vain || self.stop.why().is_some() {
                return begun;
            }
        }
        let begun = self.begin(Mode::Passive, verb, path, from);
        if lock(&self.data).is_there {
            lock(&self.known).extended = Some(false);
        }
        begun
    }

    fn begin(
        &mut self,
        mode: Mode,
        verb: &str,
        path: &[u8],
        from: u64,
    ) -> Result<Transfer, Failed> {
        *lock(&self.data) = Data::default();
        self.ftp.set_mode(mode);
        let from = usize::try_from(from)
            .map_err(|_| Failed::Broken(io::ErrorKind::FileTooLarge.into()))?;
        let resumed = self.ftp.resume_transfer(from);
        resumed.map_err(|error| self.failed(error))?;
        let goes_on = [Status::AboutToSend, Status::AlreadyOpen];
        let begun = self.ftp.custom_data_command(command(verb, path), &goes_on);
        let control = self.control.try_clone();
        match (begun, control) {
            (Ok((_, stream)), Ok(control)) => Ok(Transfer {
                stream: Some(stream),
                control,
                data: Arc::clone(&self.data),
                stop: self.stop.clone(),
            }),
            (Ok((_, stream)), Err(error)) => {
                // Nobody waits for the end of it.
                drop(self.control.shutdown(Shutdown::Both));
                drop(stream);
                Err(Failed::Broken(error))
            }
            (Err(error), _) => {
                // The server waits for somebody at its port as long as the socket is held.
                lock(&self.data).shut = None;
                Err(self.failed(error))
            }
        }
    }

    /// Gives `each` line of what `verb` sends that has something in it. One without an end comes when the
    /// server has said that it was the last: it may be a part of one.
    pub(crate) fn lines(
        &mut self,
        verb: &str,
        path: &[u8],
        each: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(), Failed> {
        let mut give = |line: &[u8]| {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                return Ok(());
            }
            each(line).map_err(Failed::Broken)
        };
        let mut coming = self.transfer(verb, path, 0)?;
        let (mut piece, mut line, mut count) = (vec![0; 32 * 1024], Vec::new(), 0);
        loop {
            let read = coming.read(&mut piece).map_err(Failed::Broken)?;
            if read == 0 {
                break;
            }
            count += read;
            for part in piece[..read].split_inclusive(|byte| *byte == b'\n') {
                line.extend_from_slice(part);
                if line.len() > LONGEST || count > MOST {
                    return Err(Failed::Broken(RemoteProblem::Odd.into()));
                }
                if line.ends_with(b"\n") {
                    give(&line)?;
                    line.clear();
                }
            }
        }
        match coming.conclude() {
            // Part of a list is none, and is not asked for again in another way.
            Err(Failed::Refused(reply)) if count > 0 => return Err(Failed::Broken(reply.error())),
            ended => ended?,
        }
        give(&line)
    }

    fn failed(&self, error: FtpError) -> Failed {
        match error {
            FtpError::UnexpectedResponse(response) => match Reply::of(response) {
                Ok(reply) if matches!(reply.code, 300..=420 | 422..=599) => Failed::Refused(reply),
                // It has hung up, or says that it has done what it cannot have done.
                Ok(reply) => Failed::Broken(reply.error()),
                Err(error) => Failed::Broken(error),
            },
            FtpError::SecureError(_) => {
                let problem = self.tls.as_ref().and_then(Tls::problem);
                Failed::Broken(problem.unwrap_or(RemoteProblem::Lost).into())
            }
            error => Failed::Broken(broken(&error)),
        }
    }
}

fn command(verb: &str, rest: &[u8]) -> String {
    if rest.is_empty() {
        return verb.to_owned();
    }
    format!("{verb} {}", text(rest))
}

/// Where the `server` waits at `port`. With an address of IPv6 that counts for one network alone
/// (`fe80::1%en0`) goes which one that is: without it there is no way there.
fn at_port(mut server: SocketAddr, port: u16) -> SocketAddr {
    server.set_port(port);
    server
}

/// How a connection for data is made: to `peer`, and ended when the line is.
fn dials(
    peer: SocketAddr,
    data: Arc<Mutex<Data>>,
    stop: Stop,
) -> impl Fn(SocketAddr) -> suppaftp::FtpResult<TcpStream> + Send + Sync + 'static {
    move |address| {
        lock(&data).is_named = true;
        let dialled = dial_at(at_port(peer, address.port()), &stop);
        let shut = dialled.and_then(|socket| Ok((shut_by(&stop, &socket)?, socket)));
        let (shut, socket) = shut.map_err(FtpError::ConnectionError)?;
        let mut data = lock(&data);
        (data.is_there, data.shut) = (true, Some(shut));
        Ok(socket)
    }
}

/// What an error of `suppaftp` is that is no answer. Its text may have the server's words in it.
fn broken(error: &FtpError) -> io::Error {
    match error {
        FtpError::ConnectionError(error) => match RemoteProblem::of(error) {
            Some(problem) => problem.into(),
            None => error.kind().into(),
        },
        FtpError::SecureError(_) => RemoteProblem::Lost.into(),
        _ => RemoteProblem::Odd.into(),
    }
}

/// Why there is no greeting as an FTP server has one.
fn no_greeting(error: FtpError) -> io::Error {
    match error {
        FtpError::ConnectionError(error) if error.kind() != io::ErrorKind::InvalidData => {
            broken(&FtpError::ConnectionError(error))
        }
        // It has too much to do.
        FtpError::UnexpectedResponse(response) if matches!(response.status.code(), 400..=499) => {
            RemoteProblem::Lost.into()
        }
        _ => RemoteProblem::NotThatService.into(),
    }
}

/// Why the line could not be made one that nobody else can read.
fn not_safe(error: &FtpError, tls: &Tls) -> io::Error {
    match error {
        FtpError::SecureError(_) => tls.problem().unwrap_or(RemoteProblem::Lost).into(),
        FtpError::UnexpectedResponse(response) if response.status.code() == 421 => {
            RemoteProblem::Lost.into()
        }
        FtpError::UnexpectedResponse(_) => RemoteProblem::NotThatService.into(),
        error => broken(error),
    }
}

/// What is in a file or a list, on its way here or there. Dropped before its end, it takes the line with it.
pub(crate) struct Transfer {
    /// None once it has ended.
    stream: Option<TransferStream<TlsStream>>,
    control: TcpStream,
    data: Arc<Mutex<Data>>,
    stop: Stop,
}

impl fmt::Debug for Transfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Transfer")
    }
}

impl Transfer {
    /// Has what is written not wait for a server that takes nothing: on some systems nothing wakes up who
    /// writes.
    pub(crate) fn is_written(&self) -> io::Result<()> {
        self.stream()?.get_ref().get_ref().set_nonblocking(true)
    }

    fn stream(&self) -> io::Result<&TransferStream<TlsStream>> {
        self.stream
            .as_ref()
            .ok_or_else(|| RemoteProblem::Lost.into())
    }

    fn stream_mut(&mut self) -> io::Result<&mut TransferStream<TlsStream>> {
        self.stream
            .as_mut()
            .ok_or_else(|| RemoteProblem::Lost.into())
    }

    /// Ends it, and hears from the server whether that was all.
    pub(crate) fn finish(mut self) -> io::Result<()> {
        let ended = self.conclude();
        ended.map_err(|failed| failed.into_error(b""))
    }

    /// As [`finish`](Self::finish), for what was written.
    pub(crate) fn finish_written(mut self) -> io::Result<()> {
        match self.say_goodbye() {
            Ok(()) => self.finish(),
            Err(error) => Err(self.why(error)),
        }
    }

    fn say_goodbye(&mut self) -> io::Result<()> {
        self.flush()?;
        let stop = self.stop.clone();
        match self.stream_mut()?.get_mut() {
            DataStream::Tcp(socket) => {
                socket.set_nonblocking(false)?;
                socket.shutdown(Shutdown::Write)
            }
            DataStream::Ssl(tls) => {
                patiently(&stop, || tls.say_goodbye())?;
                tls.socket().set_nonblocking(false)?;
                tls.hear_out();
                Ok(())
            }
        }
    }

    fn conclude(&mut self) -> Result<(), Failed> {
        // Held there, the socket would stay open, and the server would wait for more.
        lock(&self.data).shut = None;
        let Some(stream) = self.stream.take() else {
            return Err(Failed::Broken(RemoteProblem::Lost.into()));
        };
        stream.finish().map_err(|error| match error {
            FtpError::UnexpectedResponse(response) => match Reply::of(response) {
                Ok(reply) => Failed::Refused(reply),
                Err(error) => Failed::Broken(error),
            },
            error => Failed::Broken(broken(&error)),
        })
    }

    /// Why it has broken off with `error`, which the server may say better. It is over then, and where the
    /// server says nothing, the line is too.
    fn why(&mut self, error: io::Error) -> io::Error {
        let Some(stream) = self.stream.as_ref().filter(|_| self.stop.why().is_none()) else {
            return error;
        };
        drop(stream.get_ref().get_ref().shutdown(Shutdown::Both));
        // Nobody else reads from the line meanwhile.
        drop(self.control.set_read_timeout(Some(REASON)));
        let said = self.conclude();
        drop(self.control.set_read_timeout(None));
        if let Err(Failed::Refused(reply)) = said {
            return reply.error();
        }
        drop(self.control.shutdown(Shutdown::Both));
        error
    }
}

/// Does `work` until the socket takes it.
fn patiently<T>(stop: &Stop, mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut pause = SOON;
    loop {
        match work() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            done => return done,
        }
        if stop.why().is_some() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        thread::sleep(pause);
        pause = (pause * 2).min(THEN);
    }
}

impl Read for Transfer {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.stream_mut()?.read(buffer);
        read.map_err(|error| self.why(error))
    }
}

impl Write for Transfer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (stop, stream) = (self.stop.clone(), self.stream_mut()?);
        let written = patiently(&stop, || stream.write(bytes));
        written.map_err(|error| self.why(error))
    }

    /// Gives all that was written to the socket.
    fn flush(&mut self) -> io::Result<()> {
        let (stop, stream) = (self.stop.clone(), self.stream_mut()?);
        let flushed = patiently(&stop, || stream.flush());
        flushed.map_err(|error| self.why(error))
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            drop(self.control.shutdown(Shutdown::Both));
            drop(stream.get_ref().get_ref().shutdown(Shutdown::Both));
            drop(stream);
        }
        lock(&self.data).shut = None;
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV6};

    use super::*;

    #[test]
    fn data_comes_from_the_same_network() {
        let address = Ipv6Addr::new(0xFE80, 0, 0, 0, 0, 0, 0, 1);
        let server = |port| SocketAddr::from(SocketAddrV6::new(address, port, 0, 7));
        assert_eq!(at_port(server(21), 50_000), server(50_000));
        let server = |port| SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        assert_eq!(at_port(server(21), 50_000), server(50_000));
    }
}
