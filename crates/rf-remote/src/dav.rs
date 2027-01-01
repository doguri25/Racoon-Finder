//! `WebDAV`: what a session does, as requests of HTTP.
//!
//! - A redirect is not followed: where it leads to, the password would go along.
//! - A file goes up with its length. In pieces without it, some servers say that all went well and keep
//!   nothing. What has no length yet is kept in a file of this computer until it has one.
//! - Only 200, 201 and 204 mean that something was done. 202 does not ("later"), and neither does 207 by
//!   itself: it has an answer for each item in it.

use std::collections::VecDeque;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, RemoteProblem, Secret};
use rf_vfs::DiskSpace;
use ureq::http::{HeaderMap, Request, Version};
use ureq::{Agent, BodyReader, SendBody};

use crate::answers::{Fault, http};
use crate::dav_line::{Line, NOWHERE};
use crate::dav_xml::{self, Facts, ITEM, Place, ROOM, Told, place};
use crate::pool::lock;
use crate::profile::{BASE64, Login};
use crate::session::{At, Can, Download, Opened, Put, RawEntry, Session, Target, UNTOLD, Upload};
use crate::stop::{OnPull, Stop};

/// How much of an answer that nobody wants is read, so that the connection can be used again.
const DULL: usize = 64 * 1024;

/// How much is held that the connection has not taken yet, and how much is thrown away at a time.
const PIECE: usize = 256 * 1024;

/// A file larger than this is offered to the server first, which then may say no before it has come.
const LARGE: u64 = 1024 * 1024;

/// How many items there may be in an answer about one.
const FEW: usize = 100;

/// Connects to the server of `to`, and signs in.
pub(crate) fn open(to: &Target<'_>, tls: bool, stop: &Stop) -> io::Result<Box<dyn Session>> {
    let profile = to.profile;
    if to.secret.is_some() && profile.user.contains(':') {
        // The server would take what comes after it for the password.
        return Err(RemoteProblem::LoginRefused.into());
    }
    let login = to.secret.map(|secret| login_line(&profile.user, secret));
    let line = Arc::new(Line::open(to, tls, login, stop)?);
    if profile.login == Login::Password && to.secret.is_none() {
        // A server that lets everybody in would not say so, and nobody would hear that he is a guest.
        return Err(RemoteProblem::LoginNeeded.into());
    }
    let (host, address) = named(&profile.host, profile.port, tls);
    let scheme = if tls { "https" } else { "http" };
    let start = profile.start.iter().map(|name| name.as_bytes().to_vec());
    let dav = Dav {
        host: host.to_owned(),
        base: format!("{scheme}://{address}"),
        asks: Asks {
            agent: line.agent(),
            line,
            address,
            start: target(&start.collect::<Vec<_>>(), true),
            is_right: Arc::default(),
        },
        copies: true,
        by_path: false,
        is_understood: false,
    };
    dav.sign_in()?;
    Ok(Box::new(dav))
}

/// What a server calls itself: its name alone, and with the port where that is not the usual one.
fn named(host: &str, port: u16, tls: bool) -> (&str, String) {
    // The network that an address of IPv6 is in is this computer's own affair.
    let host = host.split_once('%').map_or(host, |(address, _)| address);
    let is_address = host.contains(':');
    let (open, close) = if is_address { ("[", "]") } else { ("", "") };
    let address = if port == if tls { 443 } else { 80 } {
        format!("{open}{host}{close}")
    } else {
        format!("{open}{host}{close}:{port}")
    };
    (host, address)
}

/// The line of a request that says who asks.
fn login_line(user: &str, password: &Secret) -> Secret {
    let password = password.expose();
    // In one piece each: what a text that grows leaves behind is not wiped.
    let mut both = String::with_capacity(user.len() + 1 + password.len());
    for part in [user, ":", password] {
        both.push_str(part);
    }
    let both = Secret::new(both);
    let (start, bytes) = ("Authorization: Basic ", both.expose().as_bytes());
    let mut line = String::with_capacity(start.len() + bytes.len().div_ceil(3) * 4 + 2);
    line.push_str(start);
    for three in bytes.chunks(3) {
        let all = three.iter().enumerate();
        let held = all.fold(0_usize, |held, (at, byte)| {
            held | usize::from(*byte) << (16 - 8 * at)
        });
        for digit in 0..4 {
            let is_there = digit <= three.len();
            let digit = BASE64[held >> (18 - 6 * digit) & 63];
            line.push(if is_there { char::from(digit) } else { '=' });
        }
    }
    line.push_str("\r\n");
    Secret::new(line)
}

/// The path of `at` in a request. A folder has a `slash` at its end.
fn target(at: &[Vec<u8>], slash: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut path = String::new();
    for name in at {
        path.push('/');
        for byte in name {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(byte) {
                path.push(char::from(*byte));
            } else {
                path.push('%');
                path.push(char::from(HEX[usize::from(byte >> 4)]));
                path.push(char::from(HEX[usize::from(byte & 15)]));
            }
        }
    }
    if slash || at.is_empty() {
        path.push('/');
    }
    path
}

const fn is_done(status: u16) -> bool {
    matches!(status, 200 | 201 | 204)
}

const fn is_redirect(status: u16) -> bool {
    matches!(status, 300..=399)
}

/// The error that `status` is of anything but making a folder, where 405 says that there is one.
fn refusal(status: u16) -> io::Error {
    match status {
        // Of an item, by a server that has let in who asks for it.
        401 => io::ErrorKind::PermissionDenied.into(),
        405 => RemoteProblem::Refused.into(),
        status => http(status),
    }
}

/// Whether `offers` of a server, as in `Digest realm="Basic", nonce="1", Basic realm="2"`, have the one way
/// to sign in that there is here.
fn offers_basic(offers: &str) -> bool {
    let mut is_quoted = false;
    let parts = offers.split(|one: char| {
        is_quoted ^= one == '"';
        one == ',' && !is_quoted
    });
    let first = |part: &str| part.split_ascii_whitespace().next().map(str::to_owned);
    let mut words = parts.filter_map(first);
    words.any(|word| word.eq_ignore_ascii_case("basic"))
}

/// Sends requests.
#[derive(Clone)]
struct Asks {
    agent: Agent,
    line: Arc<Line>,
    /// The server, as requests name it.
    address: String,
    /// The path of the folder that the connection begins with. What is above it may be no folder at all.
    start: String,
    /// Whether the server has shown that the login is right.
    is_right: Arc<AtomicBool>,
}

/// An answer. Its body may still be on its way.
struct Reply {
    status: u16,
    headers: HeaderMap,
    /// Whether its body can have chunks.
    has_chunks: bool,
    body: BodyReader<'static>,
}

impl Asks {
    /// Asks as somebody who was let in. That something is not for him is an error.
    fn ask(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: SendBody<'_>,
    ) -> io::Result<Reply> {
        let reply = self.heard(self.send(method, target, headers, body, true)?)?;
        if is_done(reply.status) && !matches!(method, "GET" | "HEAD") {
            self.is_right.store(true, Ordering::Release);
        }
        Ok(reply)
    }

    fn heard(&self, reply: Reply) -> io::Result<Reply> {
        if reply.status != 401 {
            return Ok(reply);
        }
        reply.end();
        Err(self.why_not_let_in())
    }

    /// Why the server has answered 401 to somebody who was let in. Many say so to whoever may not have an
    /// item. And those that let everybody read look at a login only when something is changed.
    fn why_not_let_in(&self) -> io::Error {
        // A guest has no login that could be wrong.
        let is_right = !self.line.has_login()
            || match self.knows_the_login() {
                Ok(is_right) => is_right,
                Err(error) => return error,
            };
        if is_right {
            io::ErrorKind::PermissionDenied.into()
        } else {
            RemoteProblem::LoginRefused.into()
        }
    }

    /// Whether the server wants a login and takes this one, as far as it has shown that.
    fn knows_the_login(&self) -> io::Result<bool> {
        if !self.is_right.load(Ordering::Acquire) {
            // The login itself is not sent once more to find out: each time may count.
            if self.is_let_in(false)? {
                return Ok(false);
            }
            self.is_right.store(true, Ordering::Release);
        }
        // Somebody may have changed the password meanwhile.
        self.is_let_in(true)
    }

    /// Whether the first folder is open to who asks, with the login or without.
    fn is_let_in(&self, signs_in: bool) -> io::Result<bool> {
        match self.propfind(&self.start, "0", ITEM, signs_in)?.end() {
            401 => Ok(false),
            // That is not its own answer.
            status @ 502..=504 => Err(http(status)),
            _ => Ok(true),
        }
    }

    fn propfind(
        &self,
        target: &str,
        depth: &str,
        what: &'static [u8],
        signs_in: bool,
    ) -> io::Result<Reply> {
        let (len, mut what) = (what.len().to_string(), what);
        let headers = [
            ("Depth", depth),
            ("Content-Type", "application/xml; charset=utf-8"),
            ("Content-Length", &len),
        ];
        let body = SendBody::from_reader(&mut what);
        self.send("PROPFIND", target, &headers, body, signs_in)
    }

    /// Sends a request, which says who asks or not, and gives whatever the answer is.
    fn send(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: SendBody<'_>,
        signs_in: bool,
    ) -> io::Result<Reply> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{NOWHERE}{target}"))
            .header("Host", &self.address);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        // A path that is longer than any address may be.
        let request = request.body(body);
        let request = request.map_err(|_| io::ErrorKind::InvalidInput)?;
        self.line.begins(method == "PUT", signs_in);
        let reply = self.agent.run(request).map_err(|error| match error {
            ureq::Error::Io(error) => error,
            // Its words may be the server's.
            _ => RemoteProblem::Odd.into(),
        })?;
        let (head, body) = reply.into_parts();
        Ok(Reply {
            status: head.status.as_u16(),
            has_chunks: head.version == Version::HTTP_11,
            headers: head.headers,
            body: body.into_reader(),
        })
    }
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    fn len(&self) -> Option<u64> {
        self.header("content-length")?.trim().parse().ok()
    }

    /// Whether its body ends where a length or the last chunk says so. Any other ends with the connection, and
    /// one that breaks looks the same.
    fn has_an_end(&self) -> bool {
        let codings = self.headers.get_all("transfer-encoding").iter().next_back();
        let Some(codings) = codings else {
            return self.len().is_some();
        };
        let last = codings.to_str().ok().and_then(|it| it.rsplit(',').next());
        self.has_chunks && last.is_some_and(|it| it.trim().eq_ignore_ascii_case("chunked"))
    }

    /// Lets go of what is left of it, and gives the status.
    fn end(mut self) -> u16 {
        self.drain();
        self.status
    }

    /// Reads what is left, so that the connection is free again. Where that is much, it is closed.
    fn drain(&mut self) {
        let (mut buffer, mut drained) = ([0; 4 * 1024], 0);
        while drained < DULL {
            match self.body.read(&mut buffer) {
                Ok(0) | Err(_) => return,
                Ok(read) => drained += read,
            }
        }
    }

    /// Gives all items of it to `each`. Any other answer than one with items is an error.
    fn items(mut self, each: &mut dyn FnMut(Told) -> io::Result<()>) -> io::Result<()> {
        if self.status != 207 {
            return Err(refusal(self.end()));
        }
        dav_xml::read(&mut self.body, each)?;
        self.drain();
        Ok(())
    }

    /// The status of something that was to be done. Where it has one for each item, it is the first one that
    /// says why it was not.
    fn outcome(self) -> io::Result<u16> {
        if self.status != 207 {
            return Ok(self.end());
        }
        let mut worst = None;
        self.items(&mut |told| {
            let status = told.status.unwrap_or(0);
            // 424: another one was the reason.
            let is_reason = !is_done(status) && status != 424;
            if worst.is_none_or(|worst| is_reason && (is_done(worst) || worst == 424)) {
                worst = Some(status);
            }
            Ok(())
        })?;
        Ok(worst.unwrap_or(0))
    }
}

/// A server that somebody has signed in to.
struct Dav {
    asks: Asks,
    /// The server, as its own addresses name it.
    host: String,
    /// What comes before a path in an address of it.
    base: String,
    /// Whether it may copy a file by itself.
    copies: bool,
    /// Whether it takes an address with a server in it for that of another one.
    by_path: bool,
    /// Whether it has done something with an address as it is written now.
    is_understood: bool,
}

impl fmt::Debug for Dav {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dav")
    }
}

impl Dav {
    fn sign_in(&self) -> io::Result<()> {
        let (asks, folder) = (&self.asks, &self.asks.start);
        let is_none = |error: io::Error| match RemoteProblem::of(&error) {
            Some(RemoteProblem::Odd) => RemoteProblem::NotThatService.into(),
            _ => error,
        };
        let reply = asks.propfind(folder, "0", ITEM, true).map_err(is_none)?;
        match reply.status {
            207 => reply.items(&mut |_| Ok(())).map_err(is_none),
            401 => {
                let mut offers = reply.headers.get_all("www-authenticate").iter();
                let has_basic = offers.any(|it| it.to_str().is_ok_and(offers_basic));
                Err(match (has_basic, asks.line.has_login()) {
                    (false, _) => RemoteProblem::NotThatService,
                    (true, true) => RemoteProblem::LoginRefused,
                    (true, false) => RemoteProblem::LoginNeeded,
                }
                .into())
            }
            // The folder is not there, or not for everybody. That says nothing of the others.
            403 | 404 | 409 => {
                reply.end();
                let reply = asks.send("OPTIONS", folder, &[], SendBody::none(), true)?;
                let speaks = reply.headers.contains_key("dav");
                reply.end();
                let problem = RemoteProblem::NotThatService;
                speaks.then_some(()).ok_or_else(|| problem.into())
            }
            status @ (429 | 500 | 502..=599) => Err(http(status)),
            _ => Err(RemoteProblem::NotThatService.into()),
        }
    }

    fn propfind(&self, target: &str, depth: &str, what: &'static [u8]) -> io::Result<Reply> {
        self.asks
            .heard(self.asks.propfind(target, depth, what, true)?)
    }

    /// What the server tells of `at` when it is asked for `what`.
    fn facts(&self, at: &[Vec<u8>], what: &'static [u8]) -> io::Result<Facts> {
        let mut reply = self.propfind(&target(at, false), "0", what)?;
        if is_redirect(reply.status) {
            // To where the folder has its slash, mostly. The server is asked itself, wherever that led.
            reply.end();
            reply = self.propfind(&target(at, true), "0", what)?;
        }
        let (mut here, mut count) = (None, 0);
        reply.items(&mut |told| {
            count += 1;
            if count > FEW {
                return Err(RemoteProblem::Odd.into());
            }
            let is_here = place(&told.href, &self.host, at) == Place::Here;
            // One that is behind another server may have another path for it.
            if here.is_none() || is_here && !matches!(here, Some((true, _))) {
                here = Some((is_here, told));
            }
            Ok(())
        })?;
        let (_, told) = here.ok_or(RemoteProblem::Odd)?;
        match told.status {
            Some(status) if !is_done(status) => Err(refusal(status)),
            _ => Ok(told.facts),
        }
    }

    fn is_folder(&self, at: &[Vec<u8>]) -> io::Result<bool> {
        self.facts(at, ITEM)?.is_folder()
    }

    /// Has the server move or copy, as `method` says. Gives the status.
    fn shift(
        &mut self,
        method: &str,
        from: &[Vec<u8>],
        to: &[Vec<u8>],
        replace: bool,
        tag: Option<&str>,
    ) -> io::Result<u16> {
        let status = self.shift_at(method, (from, to), false, replace, tag)?;
        // Some want to see that a folder is one.
        if !matches!(status, 300..=400 | 409) || !self.is_folder(from)? {
            return Ok(status);
        }
        self.shift_at(method, (from, to), true, replace, tag)
    }

    fn shift_at(
        &mut self,
        method: &str,
        (from, to): (&[Vec<u8>], &[Vec<u8>]),
        slash: bool,
        replace: bool,
        tag: Option<&str>,
    ) -> io::Result<u16> {
        let mut is_second = false;
        loop {
            let base = if self.by_path { "" } else { &*self.base };
            let there = format!("{base}{}", target(to, slash));
            let condition = tag.map(|tag| format!("<{there}> ([{tag}])"));
            let overwrite = if replace { "T" } else { "F" };
            let mut headers = vec![("Destination", &*there), ("Overwrite", overwrite)];
            headers.extend(condition.as_deref().map(|condition| ("If", condition)));
            let path = target(from, slash);
            let reply = self.asks.ask(method, &path, &headers, SendBody::none())?;
            let status = reply.outcome()?;
            if status != 502 {
                self.is_understood |= is_done(status);
                return Ok(status);
            }
            // It does not know its own address, as behind another server that took the request. Or that one
            // has only not heard what has become of it: then it may be done.
            if self.is_understood || !is_second && !self.is_undone(method, from, to) {
                return Ok(status);
            }
            self.by_path = !self.by_path;
            if is_second {
                return Ok(status);
            }
            is_second = true;
        }
    }

    /// Whether it is certain that what was to be moved or copied was not.
    fn is_undone(&self, method: &str, from: &[Vec<u8>], to: &[Vec<u8>]) -> bool {
        if method == "MOVE" {
            return self.facts(from, ITEM).is_ok();
        }
        // Nothing was there before.
        let there = self.facts(to, ITEM);
        there.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    }
}

impl Session for Dav {
    /// Whatever it answers, it is there. Its top folder is none of its own, often.
    fn greet(&mut self) -> io::Result<()> {
        if self.asks.is_let_in(true)? {
            return Ok(());
        }
        Err(if self.asks.line.has_login() {
            RemoteProblem::LoginRefused.into()
        } else {
            RemoteProblem::LoginNeeded.into()
        })
    }

    fn list(
        &mut self,
        dir: At<'_>,
        each: &mut dyn FnMut(RawEntry) -> io::Result<()>,
    ) -> io::Result<()> {
        let (reply, mut is_known) = (self.propfind(&target(dir.0, true), "1", ITEM)?, false);
        reply.items(&mut |told| {
            let fails = told.status.filter(|status| !is_done(*status));
            let name = match place(&told.href, &self.host, dir.0) {
                Place::Here => {
                    is_known = true;
                    return match fails {
                        Some(status) => Err(refusal(status)),
                        None if told.facts.is_folder()? => Ok(()),
                        None => Err(io::ErrorKind::NotADirectory.into()),
                    };
                }
                Place::Below(name) => {
                    is_known = true;
                    name
                }
                // No name of anything: so it is counted as what is left out.
                Place::Elsewhere => b"/".to_vec(),
            };
            let name = match fails {
                // Gone while the list was made.
                Some(404 | 410) => return Ok(()),
                Some(_) => b"/".to_vec(),
                None => name,
            };
            let item = match told.facts.is_folder() {
                Ok(is_folder) => RawEntry {
                    name,
                    entry: entry_of(&told.facts, is_folder),
                },
                // Nor is that shown as what it may not be.
                Err(_) => RawEntry {
                    name: b"/".to_vec(),
                    entry: Entry::new("", EntryKind::Other),
                },
            };
            each(item)
        })?;
        // It was not about this folder. That does not say that there is nothing in it.
        is_known
            .then_some(())
            .ok_or_else(|| RemoteProblem::Odd.into())
    }

    fn stat(&mut self, at: At<'_>) -> io::Result<Entry> {
        let mut facts = self.facts(at.0, ITEM)?;
        let is_folder = facts.is_folder()?;
        if !is_folder && facts.size.is_none() {
            let path = target(at.0, false);
            let reply = self.asks.ask("HEAD", &path, &[], SendBody::none())?;
            facts.size = reply.len().filter(|_| is_done(reply.status));
            reply.end();
        }
        Ok(entry_of(&facts, is_folder))
    }

    /// There are no links.
    fn stat_following(&mut self, at: At<'_>) -> io::Result<Entry> {
        self.stat(at)
    }

    fn read_link(&mut self, _: At<'_>) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn make_dir(&mut self, at: At<'_>) -> io::Result<()> {
        let path = target(at.0, true);
        let reply = self.asks.ask("MKCOL", &path, &[], SendBody::none())?;
        match reply.outcome()? {
            status if is_done(status) => Ok(()),
            405 => Err(io::ErrorKind::AlreadyExists.into()),
            status => Err(refusal(status)),
        }
    }

    fn rename(&mut self, from: At<'_>, to: At<'_>, replace: bool) -> io::Result<()> {
        // The server would delete the file, and then give the folder its name.
        if replace && self.is_folder(from.0)? {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        match self.shift("MOVE", from.0, to.0, replace, None)? {
            status if is_done(status) => Ok(()),
            // It was told that there may be something.
            412 if replace => Err(RemoteProblem::Refused.into()),
            status => Err(refusal(status)),
        }
    }

    fn tag(&mut self, at: At<'_>) -> io::Result<Option<String>> {
        let facts = self.facts(at.0, ITEM)?;
        let is_folder = facts.is_folder()?;
        Ok(facts.tag.filter(|_| !is_folder))
    }

    fn replace_tagged(&mut self, from: At<'_>, to: At<'_>, tag: &str) -> io::Result<()> {
        // A server that does not know the condition takes no notice of it: so it is looked at first. Those
        // that know it look once more, at the moment of the rename.
        self.still_has(to, tag)?;
        if self.is_folder(from.0)? {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let status = self.shift("MOVE", from.0, to.0, true, Some(tag))?;
        if is_done(status) {
            return Ok(());
        }
        let error = refusal(status);
        if Fault::of(&error, None).ends_connection() {
            return Err(error);
        }
        // When the file is as it was, it is the condition that was not understood.
        self.still_has(to, tag)?;
        match self.shift("MOVE", from.0, to.0, true, None)? {
            status if is_done(status) => Ok(()),
            status => Err(refusal(status)),
        }
    }

    fn remove(&mut self, at: At<'_>, dir: bool) -> io::Result<()> {
        if dir {
            // The server would take along what is in it.
            let full = || Err(io::ErrorKind::DirectoryNotEmpty.into());
            self.list(at, &mut |_| full())?;
        }
        // What is no folder was looked at a moment ago, by whoever wants it gone.
        let path = target(at.0, dir);
        let reply = self.asks.ask("DELETE", &path, &[], SendBody::none())?;
        match reply.outcome()? {
            status if is_done(status) => Ok(()),
            status => Err(refusal(status)),
        }
    }

    fn read(self: Box<Self>, at: At<'_>, from: u64) -> Opened<Box<dyn Download>> {
        // As it is there, and not packed for the way.
        let mut headers = vec![("Accept-Encoding", "identity")];
        let range = format!("bytes={from}-");
        if from > 0 {
            headers.push(("Range", &range));
        }
        let path = target(at.0, false);
        let reply = match self.asks.ask("GET", &path, &headers, SendBody::none()) {
            Ok(reply) => reply,
            Err(error) => return Err((error, Some(self))),
        };
        let (len, front) = match reply.status {
            200 => (reply.len(), from),
            206 => {
                let range = reply.header("content-range").and_then(part_of);
                match range {
                    Some((first, len)) if first == from && from > 0 => (len, 0),
                    _ => return Err((RemoteProblem::Odd.into(), Some(self))),
                }
            }
            status => {
                reply.end();
                return Err((refusal(status), Some(self)));
            }
        };
        Ok(Box::new(Coming {
            dav: self,
            has_an_end: reply.has_an_end(),
            body: reply.body,
            len,
            front,
        }))
    }

    fn write(self: Box<Self>, at: At<'_>, how: Put, len: Option<u64>) -> Opened<Box<dyn Upload>> {
        if matches!(how, Put::From(_)) {
            return Err((io::ErrorKind::Unsupported.into(), Some(self)));
        }
        let path = target(at.0, false);
        let begun = match len {
            Some(len) => Sending::begin(&self.asks, &path, how, len).map(Going::Sent),
            None => tempfile::tempfile().map(|file| Going::Kept { file, len: 0 }),
        };
        match begun {
            Ok(going) => Ok(Box::new(Uploading {
                dav: self,
                path,
                how,
                going,
            })),
            Err(error) => Err((error, Some(self))),
        }
    }

    fn copy_here(&mut self, from: At<'_>, to: At<'_>) -> io::Result<bool> {
        if !self.copies {
            return Ok(false);
        }
        match self.shift("COPY", from.0, to.0, false, None)? {
            status if is_done(status) => Ok(true),
            // It does not, or not for this person: the file can still go up as any other.
            403 | 405 | 501 => {
                self.copies = false;
                Ok(false)
            }
            status => Err(refusal(status)),
        }
    }

    fn set_modified(&mut self, _: At<'_>, _: SystemTime) -> io::Result<bool> {
        Ok(false)
    }

    fn room(&mut self, at: At<'_>) -> io::Result<Option<DiskSpace>> {
        let facts = self.facts(at.0, ROOM)?;
        Ok(facts.free.map(|free| DiskSpace {
            total: free.saturating_add(facts.used.unwrap_or(0)),
            free,
            available: free,
        }))
    }

    fn can(&self) -> Can {
        Can {
            says_utf8: true,
            keeps_times: false,
            copies: self.copies,
            resumes: None,
        }
    }
}

impl Dav {
    /// Fails with `AlreadyExists` when the file `at` is not the one that had the `tag`.
    fn still_has(&mut self, at: At<'_>, tag: &str) -> io::Result<()> {
        // With `W/` it may be another file that means the same.
        let bare = |tag: &str| tag.strip_prefix("W/").unwrap_or(tag).to_owned();
        let now = match self.tag(at) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            now => now?,
        };
        let is_same = now.is_some_and(|now| bare(&now) == bare(tag));
        is_same
            .then_some(())
            .ok_or_else(|| io::ErrorKind::AlreadyExists.into())
    }
}

fn entry_of(facts: &Facts, is_folder: bool) -> Entry {
    let (kind, size) = if is_folder {
        (EntryKind::Dir, 0)
    } else {
        (EntryKind::File, facts.size.unwrap_or(UNTOLD))
    };
    let mut entry = Entry::new("", kind);
    entry.size = size;
    entry.modified = facts.modified;
    entry
}

/// The first byte of the part `bytes 5-9/10`, and the length of the whole, where the server says it.
fn part_of(range: &str) -> Option<(u64, Option<u64>)> {
    let (part, len) = range.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = part.trim().split_once('-')?;
    let (first, last) = (first.parse().ok()?, last.parse::<u64>().ok()?);
    let len = match len.trim() {
        "*" => None,
        len => Some(len.parse().ok()?),
    };
    (first <= last && len.is_none_or(|len| last < len)).then_some((first, len))
}

/// A file on its way here.
struct Coming {
    dav: Box<Dav>,
    body: BodyReader<'static>,
    has_an_end: bool,
    len: Option<u64>,
    /// What comes before the part that was asked for, from a server that gives no parts.
    front: u64,
}

impl fmt::Debug for Coming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Coming")
    }
}

impl Read for Coming {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.skip()? > 0 {}
        let read = self.body.read(buffer)?;
        // Where nothing says how long the file is, it is over when the connection is. Not when it was
        // ended here.
        if read == 0 && !buffer.is_empty() && self.dav.asks.line.stop().why().is_some() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(read)
    }
}

impl Download for Coming {
    fn len(&self) -> Option<u64> {
        self.len
    }

    fn has_an_end(&self) -> bool {
        self.has_an_end
    }

    fn skip(&mut self) -> io::Result<u64> {
        if self.front == 0 {
            return Ok(0);
        }
        let most = usize::try_from(self.front).map_or(PIECE, |front| front.min(PIECE));
        let skipped = self.body.read(&mut vec![0; most])? as u64;
        if skipped == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.front -= skipped;
        Ok(skipped)
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn Session>> {
        // The end has to come too, or the connection is not free. Whether that is the end of the file, whoever
        // reads it finds out.
        if self.read(&mut [0])? > 0 {
            return Err(RemoteProblem::Odd.into());
        }
        Ok(self.dav)
    }
}

/// A file on its way there.
struct Uploading {
    dav: Box<Dav>,
    path: String,
    how: Put,
    going: Going,
}

enum Going {
    Sent(Sending),
    /// Nobody has said how long it will be.
    Kept {
        file: File,
        len: u64,
    },
    /// As `Sent`, and its bytes come out of the file.
    Out {
        file: File,
        sending: Sending,
    },
}

impl fmt::Debug for Uploading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Uploading")
    }
}

impl Write for Uploading {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.going {
            Going::Sent(sending) => sending.give(bytes),
            Going::Kept { file, len } => {
                let kept = file.write(bytes)?;
                *len += kept as u64;
                Ok(kept)
            }
            Going::Out { .. } => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Upload for Uploading {
    /// The server does not say what it has before it has everything.
    fn checkpoint(&mut self) -> io::Result<bool> {
        Ok(false)
    }

    fn push(&mut self) -> io::Result<u64> {
        if let Going::Kept { file, len } = &mut self.going {
            file.rewind()?;
            let sending = Sending::begin(&self.dav.asks, &self.path, self.how, *len)?;
            let file = file.try_clone()?;
            self.going = Going::Out { file, sending };
        }
        let Going::Out { file, sending } = &mut self.going else {
            return Ok(0);
        };
        let mut piece = vec![0; PIECE];
        let read = file.read(&mut piece)?;
        let mut rest = &piece[..read];
        while !rest.is_empty() {
            let given = sending.give(rest)?;
            rest = &rest[given..];
        }
        Ok(read as u64)
    }

    fn finish(mut self: Box<Self>) -> io::Result<Box<dyn Session>> {
        while self.push()? > 0 {}
        match self.going {
            Going::Sent(sending) | Going::Out { sending, .. } => sending.finish()?,
            Going::Kept { .. } => return Err(RemoteProblem::Odd.into()),
        }
        Ok(self.dav)
    }
}

/// A file that a request on another thread takes along: `ureq` fetches it where it is to be given one.
/// Dropped before its end, it ends the request.
///
/// A file that is longer or shorter than was said has changed here since, or still does: somebody is busy
/// with it. That is no word about the server, which would only be sent the same again after a while.
struct Sending {
    pipe: Arc<Pipe>,
    _on_pull: OnPull,
    /// How much is still to come.
    left: u64,
}

/// What is between the two threads.
#[derive(Default)]
struct Pipe {
    flow: Mutex<Flow>,
    changed: Condvar,
}

#[derive(Default)]
struct Flow {
    bytes: VecDeque<u8>,
    /// How much the request has taken.
    taken: u64,
    /// Nobody gives any more, or nobody waits.
    is_over: bool,
    answer: Option<io::Result<()>>,
}

impl Pipe {
    /// Waits until it `is_so`, or over.
    fn wait(&self, is_so: impl Fn(&Flow) -> bool) -> MutexGuard<'_, Flow> {
        let waits = |flow: &mut Flow| !flow.is_over && !is_so(flow);
        let flow = self.changed.wait_while(lock(&self.flow), waits);
        flow.unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Flow)) {
        change(&mut lock(&self.flow));
        self.changed.notify_all();
    }

    fn end(&self) {
        self.change(|flow| flow.is_over = true);
    }
}

/// The end of the pipe that the request reads from.
struct Given(Arc<Pipe>);

impl Read for Given {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut flow = self.0.wait(|flow| !flow.bytes.is_empty());
        if flow.is_over {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let read = flow.bytes.read(buffer)?;
        flow.taken += read as u64;
        drop(flow);
        self.0.changed.notify_all();
        Ok(read)
    }
}

impl Sending {
    /// Begins with a request for the file `path` of `len` bytes.
    fn begin(asks: &Asks, path: &str, how: Put, len: u64) -> io::Result<Sending> {
        let pipe = Arc::<Pipe>::default();
        let ends = Arc::clone(&pipe);
        let on_pull = asks.line.stop().on_pull(move || ends.end());
        let (asks, path, taken) = (asks.clone(), path.to_owned(), Arc::clone(&pipe));
        let named = thread::Builder::new().name("rf-remote-put".to_owned());
        named.spawn(move || {
            let answer = put(&asks, &path, how, len, &taken);
            taken.change(|flow| flow.answer = Some(answer));
        })?;
        Ok(Sending {
            pipe,
            _on_pull: on_pull,
            left: len,
        })
    }

    fn give(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if bytes.len() as u64 > self.left {
            // Without its end, and so never whole.
            self.pipe.end();
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let has_room = |flow: &Flow| flow.answer.is_some() || flow.bytes.len() < PIECE;
        let mut flow = self.pipe.wait(has_room);
        if let Some(answer) = flow.answer.take() {
            // To a file that is not all there, no answer is a good one.
            return Err(answer.err().unwrap_or_else(|| RemoteProblem::Odd.into()));
        }
        if flow.is_over {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let most = bytes.len().min(PIECE - flow.bytes.len().min(PIECE));
        flow.bytes.extend(&bytes[..most]);
        drop(flow);
        self.pipe.changed.notify_all();
        self.left -= most as u64;
        Ok(most)
    }

    fn finish(self) -> io::Result<()> {
        if self.left > 0 {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let answer = self.pipe.wait(|flow| flow.answer.is_some()).answer.take();
        answer.unwrap_or_else(|| Err(io::ErrorKind::ConnectionAborted.into()))
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.pipe.end();
    }
}

/// Sends the file `path`, whose `len` bytes come out of `pipe`.
fn put(asks: &Asks, path: &str, how: Put, len: u64, pipe: &Arc<Pipe>) -> io::Result<()> {
    let bytes = len.to_string();
    let mut offers = len > LARGE;
    loop {
        let mut headers = vec![
            ("Content-Length", &*bytes),
            ("Content-Type", "application/octet-stream"),
        ];
        if how == Put::New {
            headers.push(("If-None-Match", "*"));
        }
        if offers {
            headers.push(("Expect", "100-continue"));
        }
        let body = SendBody::from_owned_reader(Given(Arc::clone(pipe)));
        let status = match asks.ask("PUT", path, &headers, body) {
            Ok(reply) => reply.end(),
            Err(error) => match asks.line.early() {
                Some(401) => return Err(asks.why_not_let_in()),
                // That it has the file cannot be: it has not all come.
                Some(status) if !is_done(status) => status,
                _ => return Err(error),
            },
        };
        let taken = lock(&pipe.flow).taken;
        match status {
            status if is_done(status) && taken == len => return Ok(()),
            // It may have heard of the file, and has not got it.
            status if is_done(status) => return Err(RemoteProblem::Odd.into()),
            // It does not know what an offer is.
            417 if offers && taken == 0 => offers = false,
            status => return Err(refusal(status)),
        }
    }
}

#[cfg(test)]
#[path = "../tests/common/httpd.rs"]
#[allow(dead_code, reason = "the tests of the whole crate use the rest of it")]
pub(crate) mod httpd;

#[cfg(test)]
mod tests {
    use std::net::IpAddr;

    use super::httpd::{Habit, Httpd, Shape};
    use super::*;
    use crate::profile::{Print, Profile, Service};
    use crate::session::{Found, Question};
    use crate::testkit::{PASSWORD, profile_of};

    /// Nobody is asked anything.
    struct Nobody;

    impl Found for Nobody {
        fn met(&self, _: IpAddr) {}

        fn ask(&self, _: Question) {}

        fn trusts(&self, _: Print) {}
    }

    /// It lets everybody in, and so nobody would hear that it never saw his login.
    #[test]
    fn who_has_no_password_at_hand_is_no_guest() {
        let nas = Httpd::new(Shape::Apache);
        nas.has(Habit::AsksNobody);
        let secret = Secret::new(PASSWORD.to_owned());
        for (login, secret, is_in) in [
            (Login::Password, None, false),
            (Login::Password, Some(&secret), true),
            (Login::Guest, None, true),
        ] {
            let profile = Profile {
                service: Service::Dav { tls: false },
                port: nas.port,
                login,
                ..profile_of("127.0.0.1")
            };
            let to = Target {
                profile: &profile,
                secret,
                found: &Nobody,
            };
            let opened = open(&to, false, &Stop::default());
            let problem = opened.as_ref().err().and_then(RemoteProblem::of);
            let refused = (!is_in).then_some(RemoteProblem::LoginNeeded);
            assert_eq!((opened.is_ok(), problem), (is_in, refused));
            assert_eq!(nas.asked().is_empty(), !is_in);
        }
    }

    fn names(names: &[&str]) -> Vec<Vec<u8>> {
        names.iter().map(|name| name.as_bytes().to_vec()).collect()
    }

    #[test]
    fn a_path_is_written_so_that_nothing_in_it_means_anything() {
        for (at, slash, path) in [
            (&[][..], false, "/"),
            (&[], true, "/"),
            (&["a", "b c"], false, "/a/b%20c"),
            (&["a-._~Z9"], true, "/a-._~Z9/"),
            (
                &["?#%&=+;@:\r\n"],
                false,
                "/%3F%23%25%26%3D%2B%3B%40%3A%0D%0A",
            ),
            (&["가"], false, "/%EA%B0%80"),
        ] {
            assert_eq!(target(&names(at), slash), path);
        }
    }

    #[test]
    fn a_server_is_named_as_it_names_itself() {
        for (host, port, tls, name, address) in [
            ("nas.local", 443, true, "nas.local", "nas.local"),
            ("nas.local", 80, true, "nas.local", "nas.local:80"),
            ("nas.local", 80, false, "nas.local", "nas.local"),
            ("10.0.0.2", 5006, true, "10.0.0.2", "10.0.0.2:5006"),
            ("fe80::1%en0", 443, true, "fe80::1", "[fe80::1]"),
            ("::1", 5005, false, "::1", "[::1]:5005"),
        ] {
            assert_eq!(named(host, port, tls), (name, address.to_owned()));
        }
    }

    #[test]
    fn a_login_is_written_as_rfc_7617_has_it() {
        let line = |user: &str, password: &str| {
            let secret = Secret::new(password.to_owned());
            login_line(user, &secret).expose().to_owned()
        };
        let rfc = "Authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==\r\n";
        assert_eq!(line("Aladdin", "open sesame"), rfc);
        let rfc = "Authorization: Basic dGVzdDoxMjPCow==\r\n";
        assert_eq!(line("test", "123\u{a3}"), rfc);
        assert_eq!(line("", ""), "Authorization: Basic Og==\r\n");
        assert_eq!(line("ab", ""), "Authorization: Basic YWI6\r\n");
    }

    #[test]
    fn only_an_offer_of_basic_is_one() {
        for (offers, has_it) in [
            ("Basic realm=\"a\"", true),
            ("basic", true),
            ("Digest realm=\"a\", nonce=\"b\", Basic realm=\"c\"", true),
            ("Digest realm=\"x, Basic realm=y\", nonce=\"1\"", false),
            ("Digest realm=\"Basic\"", false),
            ("Bearer, Negotiate", false),
            ("", false),
        ] {
            assert_eq!(offers_basic(offers), has_it, "{offers}");
        }
    }

    #[test]
    fn a_part_says_where_it_is() {
        for (range, part) in [
            ("bytes 5-9/10", Some((5, Some(10)))),
            ("bytes 5-9/*", Some((5, None))),
            ("bytes 5-10/10", None),
            ("bytes 9-5/10", None),
            ("bytes */10", None),
            ("bytes 5-/10", None),
            ("items 5-9/10", None),
            ("bytes 5-99999999999999999999/10", None),
        ] {
            assert_eq!(part_of(range), part, "{range}");
        }
    }
}
