//! FTP, in the clear (`FTP`) and with TLS from before the login on (`FTPS`).
//!
//! A file is there or here only when the server says so at its end: that the connection for its data has
//! ended says nothing. It is sent as it is: the text mode, which servers begin with, changes the ends of
//! lines, so who has nothing else is not spoken to.
//!
//! The time of a file always comes from the same place. Newer servers tell it to the second (MLSD and MLST);
//! with all others it stands in the lines of LIST alone, for one file as well as for a folder, by the clock
//! on the server's wall. How far that is off is found out from one file, once.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use encoding_rs::EUC_KR;
use rf_core::{Entry, EntryKind, RemoteProblem, Secret};
use rf_vfs::DiskSpace;

use crate::answers::Unclear;
use crate::ftp_known::{Kept, Known, Zone};
use crate::ftp_line::{Failed, Line, Reply, Transfer, path_of};
use crate::ftp_list::{
    Item, Line as ListLine, When, digits_of, offset_of, read_facts, read_list, seconds_of,
};
use crate::pool::{Way, lock};
use crate::profile::{Login, Names, Profile, ProfileId, Service};
use crate::session::{At, Can, Download, Opened, Put, RawEntry, Session, Target, Upload};
use crate::stop::Stop;
use crate::work::MOST_ITEMS;

/// What may not have come of a file when its connection broke, though it was sent: no server holds more
/// back.
const MAYBE_MISSING: u64 = 1024 * 1024;

/// What is thrown away at once of what nobody wants.
const PIECE: usize = 64 * 1024;

/// How many links are followed one after another.
const LINKS: usize = 8;

/// How many files are asked for their times to learn how far the clock is off.
const ASKED: usize = 3;

/// The servers that were connected to, by their connections.
#[derive(Debug, Default)]
pub(crate) struct Ftp {
    servers: Mutex<HashMap<ProfileId, Server>>,
}

struct Server {
    /// What counts for who it is.
    service: Service,
    host: String,
    port: u16,
    user: String,
    known: Arc<Mutex<Known>>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Server")
    }
}

impl Ftp {
    /// As [`Opens::open`](crate::session::Opens::open).
    pub(crate) fn open(&self, to: &Target<'_>, stop: &Stop) -> io::Result<Box<dyn Session>> {
        let known = self.known(to.profile);
        let mut line = Line::open(to, &known, stop)?;
        sign_in(&mut line, to.profile, to.secret)?;
        let (has_facts, can) = set_up(&mut line, to.profile.names)?;
        Ok(Box::new(FtpSession {
            line,
            known,
            has_facts,
            can,
            folder: None,
        }))
    }

    fn known(&self, profile: &Profile) -> Arc<Mutex<Known>> {
        let mut servers = lock(&self.servers);
        if let Some(server) = servers.get(&profile.id)
            && server.is_of(profile)
        {
            return Arc::clone(&server.known);
        }
        let server = Server {
            service: profile.service,
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            known: Arc::default(),
        };
        let known = Arc::clone(&server.known);
        servers.insert(profile.id.clone(), server);
        known
    }
}

impl Server {
    fn is_of(&self, profile: &Profile) -> bool {
        (self.service, self.port) == (profile.service, profile.port)
            && self.host == profile.host
            && self.user == profile.user
    }
}

fn sign_in(line: &mut Line, profile: &Profile, secret: Option<&Secret>) -> io::Result<()> {
    let (user, password) = match (&profile.login, secret) {
        (Login::Guest, _) => ("anonymous", "anonymous@"),
        (Login::Password, Some(secret)) => (profile.user.as_str(), secret.expose()),
        // What opens a key is for nobody else.
        (Login::Password, None) | (Login::KeyFile(_), _) => {
            return Err(RemoteProblem::LoginNeeded.into());
        }
    };
    let written = |text: &str| {
        let bytes = if profile.names == Names::Cp949 {
            let (bytes, _, is_other) = EUC_KR.encode(text);
            (!is_other).then(|| bytes.into_owned())?
        } else {
            text.as_bytes().to_vec()
        };
        // Nobody has such a name, and what comes after the break would be a command.
        let breaks = bytes.iter().any(|byte| b"\r\n\0".contains(byte));
        (!breaks).then_some(bytes)
    };
    let (Some(user), Some(password)) = (written(user), written(password)) else {
        return Err(RemoteProblem::LoginRefused.into());
    };
    line.sign_in(&user, &password)
        .map_err(|failed| match failed {
            Failed::Broken(error) => error,
            Failed::Refused(reply) => not_let_in(&reply, &user, profile.service).into(),
        })
}

/// Why nobody is let in. Many servers have one number for all reasons.
fn not_let_in(reply: &Reply, user: &[u8], service: Service) -> RemoteProblem {
    let is_full = reply.has_one_of(&["too many", "maximum number", "max number"], user);
    let wants_tls = service == Service::Ftp && reply.has_one_of(&["encrypt", "tls", "ssl"], user);
    match reply.code {
        _ if is_full => RemoteProblem::Lost,
        // That name and password are wrong. Sent again and again, they would have a server shut us out.
        430 => RemoteProblem::LoginRefused,
        400..=499 => RemoteProblem::Lost,
        // 332: it wants an account as well, which nobody has asked for.
        332 | 500 | 502..=504 | 534 => RemoteProblem::NotThatService,
        _ if wants_tls => RemoteProblem::NotThatService,
        _ => RemoteProblem::LoginRefused,
    }
}

/// Has the server send files as they are, and finds out what it can do. The first answer is whether it
/// lists for programs.
fn set_up(line: &mut Line, names: Names) -> io::Result<(bool, Can)> {
    match line.ask("TYPE", b"I")?.code {
        200 => {}
        421 => return Err(RemoteProblem::Lost.into()),
        _ => return Err(RemoteProblem::Odd.into()),
    }
    let reply = line.ask("FEAT", b"")?;
    let features: Vec<String> = if reply.code == 211 {
        let lines = reply
            .lines()
            .map(|line| String::from_utf8_lossy(line.trim_ascii()));
        lines.map(|line| line.to_ascii_uppercase()).collect()
    } else {
        Vec::new()
    };
    let feature = |name: &str| {
        let mut all = features.iter().filter_map(|line| line.strip_prefix(name));
        all.find(|rest| rest.is_empty() || rest.starts_with(' '))
    };
    let says_utf8 = feature("UTF8").is_some() && names != Names::Cp949;
    if says_utf8 || names == Names::Utf8 {
        // Some say it only to who has asked for it. Who does it anyway may not know the command.
        line.ask("OPTS", b"UTF8 ON")?;
    }
    let facts = feature("MLST");
    let is_off = |fact: &str| {
        let mut all = facts.unwrap_or_default().split(';');
        all.any(|known| known.trim_ascii() == fact)
    };
    if ["TYPE", "SIZE", "MODIFY"].into_iter().any(is_off) {
        line.ask("OPTS", b"MLST type;size;modify;")?;
    }
    let resumes = match feature("REST") {
        Some(rest) if rest.contains("STREAM") => true,
        _ => line.ask("REST", b"0")?.code == 350,
    };
    let can = Can {
        says_utf8,
        keeps_times: feature("MFMT").is_some(),
        copies: false,
        resumes: resumes.then_some(MAYBE_MISSING),
    };
    Ok((facts.is_some(), can))
}

/// A connection that somebody has signed in on.
struct FtpSession {
    line: Line,
    known: Arc<Mutex<Known>>,
    /// As the server says. What it does is in [`Known`].
    has_facts: bool,
    can: Can,
    /// The folder that the server is in for this connection.
    folder: Option<Way>,
}

impl fmt::Debug for FtpSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FtpSession")
    }
}

impl Drop for FtpSession {
    fn drop(&mut self) {
        lock(&self.known).forget_old();
    }
}

/// What a server says of the size of something: only a file has one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Size {
    Is(u64),
    IsNone,
    Untold,
}

/// Takes the items of a list as they come, and how far the clock is ahead that their times are by. One
/// without a name is a line that cannot be read: it counts as one that was left out.
type Each<'a> = dyn FnMut(&Item, Zone) -> io::Result<()> + 'a;

/// What is said of a list as a whole.
struct Told {
    /// It has the folder itself in it.
    has_itself: bool,
    /// There is a text, and no item in it. That is no empty folder.
    is_odd: bool,
}

impl FtpSession {
    fn known(&self) -> MutexGuard<'_, Known> {
        lock(&self.known)
    }

    fn uses_facts(&self) -> bool {
        self.has_facts && self.known().facts != Some(false)
    }

    /// Goes into the folder `at`, or where a link leads to. `false` when there is none.
    fn enter(&mut self, at: At<'_>) -> io::Result<bool> {
        let reply = self.line.ask("CWD", &path_of(at)?)?;
        match reply.code {
            200 | 250 => {
                self.folder = Some(at.0.to_vec());
                Ok(true)
            }
            450 | 501 | 550 | 553 => Ok(false),
            _ => Err(reply.error()),
        }
    }

    /// Goes out of the folder `at`, which is about to go: some servers hold on to the one they are in.
    fn leave(&mut self, at: At<'_>) -> io::Result<()> {
        let is_in = self
            .folder
            .as_ref()
            .is_some_and(|folder| folder.starts_with(at.0));
        if is_in {
            self.enter(At(&[]))?;
        }
        Ok(())
    }

    /// Lists with `verb` and `rest`. What goes on for longer than any folder is none, whoever asks.
    fn read_items(
        &mut self,
        verb: &str,
        rest: &[u8],
        each: &mut dyn FnMut(Item) -> io::Result<()>,
    ) -> Result<Told, Failed> {
        let (now, is_for_people) = (seconds_since(SystemTime::now()), verb == "LIST");
        let (mut has_itself, mut items, mut unread) = (false, 0_usize, 0_usize);
        self.line.lines(verb, rest, &mut |line| {
            let read = if is_for_people {
                read_list(line, now)
            } else {
                read_facts(line)
            };
            let item = match read {
                ListLine::Item(item) => {
                    items += 1;
                    item
                }
                ListLine::Itself => {
                    has_itself = true;
                    return Ok(());
                }
                ListLine::Nothing => return Ok(()),
                ListLine::Unread => {
                    unread += 1;
                    Item::new(b"", EntryKind::Other)
                }
            };
            if items + unread > MOST_ITEMS {
                return Err(RemoteProblem::Odd.into());
            }
            each(item)
        })?;
        Ok(Told {
            has_itself,
            is_odd: items == 0 && !has_itself && unread > 0,
        })
    }

    /// Lists the folder `at`. When it `keeps` the list, that tells for a moment what is in the folder.
    fn list_items(&mut self, at: At<'_>, keeps: bool, each: &mut Each<'_>) -> io::Result<()> {
        let number = self.known().begun(at.0);
        let mut kept = Vec::new();
        let listed = self.list_as_it_can(at, &mut |item, zone| {
            if keeps {
                kept.push(item.clone());
            }
            each(item, zone)
        });
        let is_whole = keeps && listed.is_ok();
        self.known().ended(number, is_whole.then_some(kept));
        listed
    }

    fn list_as_it_can(&mut self, at: At<'_>, each: &mut Each<'_>) -> io::Result<()> {
        let path = path_of(at)?;
        if self.uses_facts() {
            let told = self.read_items("MLSD", &path, &mut |item| each(&item, Zone::Untold));
            match told {
                Ok(told) => {
                    self.known().facts = Some(true);
                    return told.check();
                }
                Err(Failed::Refused(reply)) if reply.is_unknown() => {
                    // It had only said so.
                    self.known().facts = Some(false);
                }
                Err(failed) => return Err(failed.into_error(&path)),
            }
        }
        // By its path, a name with a `*` in it would be many to some servers.
        if !self.enter(at)? {
            return Err(Unclear::Denied.into());
        }
        let (options, zone) = {
            let known = self.known();
            (known.options, known.zone)
        };
        let Some(options) = options.filter(|_| zone != Zone::Unasked) else {
            return self.list_first(at, each);
        };
        let rest: &[u8] = if options { b"-a" } else { b"" };
        let told = self.read_items("LIST", rest, &mut |item| each(&item, zone));
        told.map_err(|failed| failed.into_error(&path))?.check()
    }

    /// Lists the folder that the server is in, which is `at`, before it is known how its lists are to be
    /// read: they have to be there first.
    fn list_first(&mut self, at: At<'_>, each: &mut Each<'_>) -> io::Result<()> {
        let options = self.known().options;
        let mut items = Vec::new();
        if options != Some(false) {
            // What begins with a dot is hidden by many, from who does not ask for it.
            match self.read_all(b"-a") {
                Ok((all, told)) if told.has_itself || options.is_some() => {
                    told.check()?;
                    self.known().options = Some(true);
                    return self.learn_and_give(at, &all, each);
                }
                Ok((all, _)) => items = all,
                Err(Failed::Refused(_)) => {}
                Err(Failed::Broken(error)) => return Err(error),
            }
        }
        // It may have taken that for a name, and say among the items that there is none.
        let (all, told) = self
            .read_all(b"")
            .map_err(|failed| failed.into_error(b""))?;
        if is_understood(&items, &all) {
            self.known().options = Some(true);
        } else {
            told.check()?;
            // Else it stays open: somebody may have changed something between the two.
            if names_of(&items).next().is_none() && names_of(&all).next().is_some() {
                self.known().options = Some(false);
            }
            items = all;
        }
        self.learn_and_give(at, &items, each)
    }

    fn read_all(&mut self, rest: &[u8]) -> Result<(Vec<Item>, Told), Failed> {
        let mut items = Vec::new();
        let told = self.read_items("LIST", rest, &mut |item| {
            items.push(item);
            Ok(())
        })?;
        Ok((items, told))
    }

    fn learn_and_give(
        &mut self,
        at: At<'_>,
        items: &[Item],
        each: &mut Each<'_>,
    ) -> io::Result<()> {
        self.learn_zone(at, items)?;
        let zone = self.known().zone;
        items.iter().try_for_each(|item| each(item, zone))
    }

    /// Finds out how far the clock is ahead that the times of `items`, which are in the folder `at`, are
    /// by. It is said once, and stays so: a file must not have another time the next time.
    fn learn_zone(&mut self, at: At<'_>, items: &[Item]) -> io::Result<()> {
        if self.known().zone != Zone::Unasked {
            return Ok(());
        }
        let time = |item: &Item| match item.when {
            When::Minute(time) if item.kind == EntryKind::File => Some(time),
            _ => None,
        };
        let mut files: Vec<(i64, &Item)> = items
            .iter()
            .filter_map(|item| Some((time(item)?, item)))
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        // The hour of an old one may be by the other half of the year.
        files.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
        let mut zone = Zone::Untold;
        for (listed, file) in files.into_iter().take(ASKED) {
            let mut way = at.0.to_vec();
            way.push(file.name.clone());
            let Ok(path) = path_of(At(&way)) else {
                continue;
            };
            let reply = self.line.ask("MDTM", &path)?;
            if reply.is_unknown() {
                break;
            }
            let told = (reply.code == 213)
                .then(|| seconds_of(reply.rest()))
                .flatten();
            if let Some(offset) = told.and_then(|told| offset_of(listed, told)) {
                zone = Zone::Ahead(offset);
                break;
            }
        }
        let mut known = self.known();
        // Another connection may have been faster.
        if known.zone == Zone::Unasked {
            known.zone = zone;
        }
        Ok(())
    }

    /// What is at `at`, a link itself, and whether it is a folder or leads to one, where that came out.
    fn look(&mut self, at: At<'_>) -> io::Result<(Item, bool)> {
        let path = path_of(at)?;
        let Some(name) = at.0.last() else {
            if self.enter(at)? {
                return Ok((Item::new(b"/", EntryKind::Dir), true));
            }
            return Err(Unclear::Denied.into());
        };
        if self.uses_facts() && self.known().one_fact != Some(false) {
            let reply = self.line.ask("MLST", &path)?;
            match reply.code {
                200 | 250 => return Ok((item_in(&reply, name)?, false)),
                500 | 502 | 504 => self.known().one_fact = Some(false),
                450 | 501 | 550 | 553 => {
                    let error = reply.error_of(&path);
                    if error.kind() == io::ErrorKind::NotFound {
                        return Err(error);
                    }
                    // It is not there, or it is none of our business. The folder tells.
                    let (item, _) = self.in_folder(at, true)?;
                    let item = item.ok_or(io::ErrorKind::NotFound)?;
                    return Ok((item, false));
                }
                _ => return Err(reply.error()),
            }
        }
        if self.uses_facts() {
            let (item, _) = self.in_folder(at, false)?;
            return Ok((item.ok_or(io::ErrorKind::NotFound)?, false));
        }
        self.look_at_lists(at, &path, name)
    }

    /// As [`look`](Self::look), for a server that has nothing but lists for people.
    fn look_at_lists(&mut self, at: At<'_>, path: &[u8], name: &[u8]) -> io::Result<(Item, bool)> {
        if self.enter(at)? {
            // Only the folder that it is in tells a folder from a link to one.
            let is_either = |item: &Item| matches!(item.kind, EntryKind::Dir | EntryKind::Symlink);
            let (mut item, is_new) = self.in_folder(at, true)?;
            if !is_new && !item.as_ref().is_some_and(is_either) {
                (item, _) = self.in_folder(at, false)?;
            }
            // What is not in the list may be a link: nobody goes into one to delete.
            let item = item.filter(is_either);
            return Ok((
                item.unwrap_or_else(|| Item::new(name, EntryKind::Symlink)),
                true,
            ));
        }
        let size = self.size_of(path)?;
        if size != Size::IsNone
            && !has_pattern(path)
            && let Some(item) = self.list_one(at, path, name)?
        {
            return Ok((item, false));
        }
        // A file that is there is asked for anew; that none is there, a list from a moment ago tells too.
        let (mut item, is_new) = self.in_folder(at, size == Size::IsNone)?;
        if !is_new
            && item
                .as_ref()
                .is_some_and(|item| item.kind == EntryKind::File)
        {
            (item, _) = self.in_folder(at, false)?;
        }
        if let (None, Size::Is(size)) = (&item, size) {
            // It hides the file from its lists. Taken for none, it would be replaced without a question.
            let mut file = Item::new(name, EntryKind::File);
            file.size = size;
            item = Some(file);
        }
        Ok((item.ok_or(io::ErrorKind::NotFound)?, false))
    }

    /// The line of the file `at`, when the server lists it alone.
    fn list_one(&mut self, at: At<'_>, path: &[u8], name: &[u8]) -> io::Result<Option<Item>> {
        let mut items = Vec::new();
        let listed = self.read_items("LIST", path, &mut |item| {
            if items.len() < 2 {
                items.push(item);
            }
            Ok(())
        });
        match listed {
            Err(Failed::Broken(error)) => return Err(error),
            Err(Failed::Refused(_)) => return Ok(None),
            Ok(_) => {}
        }
        // Some write it as it was asked for.
        let is_it = |item: &Item| item.name == name || item.name == path;
        let [item] = items.as_mut_slice() else {
            return Ok(None);
        };
        if !is_it(item) {
            return Ok(None);
        }
        item.name = name.to_vec();
        let above = &at.0[..at.0.len() - 1];
        self.learn_zone(At(above), &items)?;
        Ok(items.pop())
    }

    /// What the list of its folder says of `at`: one from a moment ago, where that `may_be_kept`. The
    /// second answer is whether it is a new one.
    fn in_folder(&mut self, at: At<'_>, may_be_kept: bool) -> io::Result<(Option<Item>, bool)> {
        let Some((name, above)) = at.0.split_last() else {
            return Ok((None, true));
        };
        if may_be_kept {
            match self.known().look(at.0) {
                Kept::Item(item) => return Ok((Some(item), false)),
                Kept::Missing => return Ok((None, false)),
                Kept::Unknown => {}
            }
        }
        let mut found = None;
        self.list_items(At(above), true, &mut |item, _| {
            if item.name == *name {
                found = Some(item.clone());
            }
            Ok(())
        })?;
        Ok((found, true))
    }

    fn size_of(&mut self, path: &[u8]) -> io::Result<Size> {
        if self.known().sizes == Some(false) {
            return Ok(Size::Untold);
        }
        let reply = self.line.ask("SIZE", path)?;
        match reply.code {
            213 => {
                let size = std::str::from_utf8(reply.rest()).ok();
                let size = size.and_then(|size| size.parse().ok());
                Ok(size.map_or(Size::Untold, Size::Is))
            }
            500 | 502 | 504 => {
                self.known().sizes = Some(false);
                Ok(Size::Untold)
            }
            450 | 501 | 550 | 553 => Ok(Size::IsNone),
            _ => Err(reply.error()),
        }
    }

    /// What is at the end of the links at `at`.
    fn follow(&mut self, at: At<'_>) -> io::Result<Entry> {
        let (mut way, mut found) = (at.0.to_vec(), None);
        for _ in 0..LINKS {
            let (item, is_folder) = match self.look(At(&way)) {
                // It is somewhere else than its link says to us.
                Err(error) if way != at.0 && error.kind() == io::ErrorKind::NotFound => break,
                looked => looked?,
            };
            if item.kind != EntryKind::Symlink {
                found = Some(item);
                break;
            }
            if is_folder || self.enter(At(&way))? {
                return Ok(Entry::new("", EntryKind::Dir));
            }
            match item.target {
                Some(target) => way = led_to(&way, &target),
                None => break,
            }
        }
        let zone = self.known().zone;
        if way == at.0
            && let Some(item) = found
        {
            return Ok(item.entry(zone.ahead()));
        }
        // Where the links lead to was only worked out: the server knows.
        match (self.size_of(&path_of(at)?)?, found) {
            (Size::Is(size), Some(item)) if item.size == size => Ok(item.entry(zone.ahead())),
            (Size::Is(size), _) => {
                let mut file = Entry::new("", EntryKind::File);
                file.size = size;
                Ok(file)
            }
            (Size::Untold, Some(item)) => Ok(item.entry(zone.ahead())),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// Begins to send the file `at` here or there, which `verb` says.
    fn begin(&mut self, verb: &str, at: At<'_>, from: u64) -> Result<Transfer, Failed> {
        let path = path_of(at).map_err(Failed::Broken)?;
        self.line.transfer(verb, &path, from)
    }

    /// The session is still of use after `failed`, or it is not.
    fn or_back<T>(self: Box<Self>, failed: Failed, at: At<'_>) -> Opened<T> {
        let path = match path_of(at) {
            Ok(path) => path,
            Err(error) => return Err((error, Some(self))),
        };
        match failed {
            Failed::Refused(reply) => Err((reply.error_of(&path), Some(self))),
            Failed::Broken(error) => Err((error, None)),
        }
    }
}

impl Told {
    fn check(&self) -> io::Result<()> {
        if self.is_odd {
            return Err(RemoteProblem::Odd.into());
        }
        Ok(())
    }
}

fn seconds_since(time: SystemTime) -> i64 {
    let whole = |time: std::time::Duration| i64::try_from(time.as_secs()).unwrap_or(i64::MAX);
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => whole(after),
        Err(before) => -whole(before.duration()),
    }
}

fn names_of(items: &[Item]) -> impl Iterator<Item = &[u8]> {
    let names = items.iter().map(|item| item.name.as_slice());
    names.filter(|name| !name.is_empty())
}

/// Whether a server knows `-a`, which has listed `all` with it and `seen` without. One that takes it for a
/// name lists what is called so, or nothing; and a file of that name is no proof.
fn is_understood(all: &[Item], seen: &[Item]) -> bool {
    let all: HashSet<&[u8]> = names_of(all).collect();
    let shows_more = all.len() > names_of(seen).count();
    let has_others = names_of(seen).any(|name| name != b"-a");
    names_of(seen).all(|name| all.contains(name)) && (shows_more || has_others)
}

/// Whether a server may take `path` for a pattern that stands for many names.
fn has_pattern(path: &[u8]) -> bool {
    path.iter().any(|byte| b"*?[]{}\\".contains(byte))
}

/// The item `name` in an answer to MLST.
fn item_in(reply: &Reply, name: &[u8]) -> io::Result<Item> {
    // The lines around it have the number.
    let lines = reply
        .lines()
        .filter(|line| !line.first().is_some_and(u8::is_ascii_digit));
    let mut read = lines.map(|line| read_facts(line.strip_prefix(b" ").unwrap_or(line)));
    let item = read.find_map(|line| match line {
        ListLine::Item(item) => Some(item),
        ListLine::Itself => Some(Item::new(name, EntryKind::Dir)),
        ListLine::Nothing | ListLine::Unread => None,
    });
    item.ok_or_else(|| RemoteProblem::Odd.into())
}

/// Where a link at `way` leads to that has `target`.
fn led_to(way: &[Vec<u8>], target: &[u8]) -> Way {
    let above = &way[..way.len().saturating_sub(1)];
    let begin = if target.starts_with(b"/") { &[] } else { above };
    let mut led = begin.to_vec();
    for name in target.split(|byte| *byte == b'/') {
        match name {
            b"" | b"." => {}
            b".." => drop(led.pop()),
            name => led.push(name.to_vec()),
        }
    }
    led
}

impl Session for FtpSession {
    fn list(
        &mut self,
        dir: At<'_>,
        each: &mut dyn FnMut(RawEntry) -> io::Result<()>,
    ) -> io::Result<()> {
        let keeps = !self.uses_facts();
        self.list_items(dir, keeps, &mut |item, zone| {
            each(RawEntry {
                name: item.name.clone(),
                entry: item.entry(zone.ahead()),
            })
        })
    }

    fn stat(&mut self, at: At<'_>) -> io::Result<Entry> {
        let (item, _) = self.look(at)?;
        let zone = self.known().zone;
        Ok(item.entry(zone.ahead()))
    }

    fn stat_following(&mut self, at: At<'_>) -> io::Result<Entry> {
        self.follow(at)
    }

    fn read_link(&mut self, at: At<'_>) -> io::Result<Vec<u8>> {
        let (item, _) = self.look(at)?;
        item.target.ok_or_else(|| io::ErrorKind::Unsupported.into())
    }

    fn make_dir(&mut self, at: At<'_>) -> io::Result<()> {
        let path = path_of(at)?;
        self.known().changed(at.0);
        self.line.have_done("MKD", &path, &[257, 250, 200])
    }

    fn rename(&mut self, from: At<'_>, to: At<'_>, _: bool) -> io::Result<()> {
        let (old, new) = (path_of(from)?, path_of(to)?);
        self.leave(from)?;
        for at in [from, to] {
            self.known().changed(at.0);
        }
        self.line.have_done("RNFR", &old, &[350])?;
        self.line.have_done("RNTO", &new, &[250, 200])
    }

    fn remove(&mut self, at: At<'_>, dir: bool) -> io::Result<()> {
        let path = path_of(at)?;
        if dir {
            self.leave(at)?;
        }
        self.known().changed(at.0);
        let verb = if dir { "RMD" } else { "DELE" };
        self.line.have_done(verb, &path, &[250, 200])?;
        self.known().gone(at.0);
        Ok(())
    }

    fn read(mut self: Box<Self>, at: At<'_>, from: u64) -> Opened<Box<dyn Download>> {
        let begins = if self.can.resumes.is_some() { from } else { 0 };
        let mut skip = from - begins;
        let mut begun = self.begin("RETR", at, begins);
        if let Err(Failed::Refused(reply)) = &begun
            && begins > 0
            && refuses_place(reply)
        {
            skip = from;
            begun = self.begin("RETR", at, 0);
        }
        match begun {
            Ok(transfer) => Ok(Box::new(Coming {
                session: self,
                transfer,
                skip,
            })),
            Err(failed) => self.or_back(failed, at),
        }
    }

    fn write(mut self: Box<Self>, at: At<'_>, how: Put, _: Option<u64>) -> Opened<Box<dyn Upload>> {
        let from = match how {
            Put::New | Put::Empty => 0,
            Put::From(from) => from,
        };
        if from > 0 && self.can.resumes.is_none() {
            return Err((io::ErrorKind::Unsupported.into(), Some(self)));
        }
        self.known().changed(at.0);
        let begun = self.begin("STOR", at, from);
        let begun = begun.and_then(|transfer| {
            transfer.is_written().map_err(Failed::Broken)?;
            Ok(transfer)
        });
        match begun {
            Ok(transfer) => Ok(Box::new(Going {
                session: self,
                transfer,
                way: at.0.to_vec(),
            })),
            Err(Failed::Refused(reply)) if from > 0 && refuses_place(&reply) => {
                Err((io::ErrorKind::Unsupported.into(), Some(self)))
            }
            Err(failed) => self.or_back(failed, at),
        }
    }

    fn copy_here(&mut self, _: At<'_>, _: At<'_>) -> io::Result<bool> {
        Ok(false)
    }

    fn set_modified(&mut self, at: At<'_>, time: SystemTime) -> io::Result<bool> {
        let path = path_of(at)?;
        if !self.can.keeps_times {
            return Ok(false);
        }
        self.known().changed(at.0);
        let time = digits_of(seconds_since(time));
        let rest = [time.as_bytes(), b" ", &path].concat();
        let reply = self.line.ask("MFMT", &rest)?;
        match reply.code {
            200 | 213 | 250 | 253 => Ok(true),
            500 | 502 | 504 => {
                self.can.keeps_times = false;
                Ok(false)
            }
            _ => Err(reply.error_of(&path)),
        }
    }

    /// There is no command for it that is known to many.
    fn room(&mut self, _: At<'_>) -> io::Result<Option<DiskSpace>> {
        Ok(None)
    }

    fn can(&self) -> Can {
        self.can
    }
}

/// Whether `reply` may mean that a file cannot be begun in its middle.
fn refuses_place(reply: &Reply) -> bool {
    matches!(reply.code, 500..=504 | 554)
}

/// A file on its way here.
struct Coming {
    session: Box<FtpSession>,
    transfer: Transfer,
    /// How much comes first that nobody wants, from a server that only sends whole files.
    skip: u64,
}

impl fmt::Debug for Coming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Coming")
    }
}

impl Read for Coming {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.transfer.read(buffer)
    }
}

impl Download for Coming {
    /// The answer has no place for it that all servers agree on.
    fn len(&self) -> Option<u64> {
        None
    }

    fn skip(&mut self) -> io::Result<u64> {
        if self.skip == 0 {
            return Ok(0);
        }
        let most = usize::try_from(self.skip).map_or(PIECE, |skip| skip.min(PIECE));
        let skipped = self.transfer.read(&mut vec![0; most])? as u64;
        if skipped == 0 {
            // It has become shorter.
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.skip -= skipped;
        Ok(skipped)
    }

    fn finish(self: Box<Self>) -> io::Result<Box<dyn Session>> {
        self.transfer.finish()?;
        Ok(self.session)
    }
}

/// A file on its way there.
struct Going {
    session: Box<FtpSession>,
    transfer: Transfer,
    way: Way,
}

impl fmt::Debug for Going {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Going")
    }
}

impl Write for Going {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.transfer.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.transfer.flush()
    }
}

impl Upload for Going {
    /// Only the end is answered. How much may be missing until then is said in [`Can::resumes`].
    fn checkpoint(&mut self) -> io::Result<bool> {
        self.transfer.flush()?;
        Ok(true)
    }

    fn finish(self: Box<Self>) -> io::Result<Box<dyn Session>> {
        let finished = self.transfer.finish_written();
        self.session.known().changed(&self.way);
        finished?;
        Ok(self.session)
    }
}
