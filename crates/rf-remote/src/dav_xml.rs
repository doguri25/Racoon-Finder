//! What a `WebDAV` server tells of its files: the XML that answers PROPFIND, and the paths in it.
//!
//! It is read as it comes, one item after the other, and of each only what is asked for is kept. What a
//! stranger's XML can do is not in here: a DTD and the names it gives to texts are refused, and so is what
//! goes deeper or is longer than any list in earnest.

use std::io::{self, BufReader, Read};
use std::mem;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use quick_xml::NsReader;
use quick_xml::events::{BytesRef, Event};
use quick_xml::name::{Namespace, ResolveResult};
use rf_core::RemoteProblem;

/// How deep the elements may be in one another.
const DEEPEST: usize = 64;

/// The most that one item may take, and whatever else comes in a row that is none.
const MOST: u64 = 64 * 1024;

/// How much is fetched at a time. It is not counted before it is looked at, so it is small beside [`MOST`].
const PIECE: usize = 8 * 1024;

/// What is asked for. The order is that of the tests, and means nothing.
pub(crate) const ITEM: &[u8] = b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<propfind xmlns=\"DAV:\"><prop><resourcetype/><getcontentlength/><getlastmodified/><getetag/></prop></propfind>";

/// As [`ITEM`], for the room where the folder is.
pub(crate) const ROOM: &[u8] = b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\
<propfind xmlns=\"DAV:\"><prop><quota-available-bytes/><quota-used-bytes/></prop></propfind>";

/// What the server tells of one item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// Its address, as it stands there.
    pub(crate) href: Vec<u8>,
    /// How asking for this one ended, where the server says that of the item and not of what it tells.
    pub(crate) status: Option<u16>,
    pub(crate) facts: Facts,
}

/// What is known of an item. What the server did not tell, or wrote as nobody can read it, is not there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    is_folder: Option<bool>,
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) tag: Option<String>,
    pub(crate) free: Option<u64>,
    pub(crate) used: Option<u64>,
}

/// Reads the answer `xml`, and gives each item to `each` when it has come. What `each` fails with ends it.
/// Nothing is read that comes after the list.
pub(crate) fn read(xml: impl Read, each: &mut dyn FnMut(Told) -> io::Result<()>) -> io::Result<()> {
    let metered = Metered { xml, left: MOST };
    let mut reader = NsReader::from_reader(BufReader::with_capacity(PIECE, metered));
    let (mut buffer, mut list) = (Vec::new(), List::default());
    loop {
        buffer.clear();
        let (namespace, event) = reader
            .read_resolved_event_into(&mut buffer)
            .map_err(|error| what_is_wrong(&error))?;
        let is_ours = matches!(namespace, ResolveResult::Bound(Namespace(b"DAV:")));
        let ended = match event {
            Event::Start(start) => {
                list.begin(is_ours, start.local_name().as_ref())?;
                None
            }
            Event::Empty(start) => {
                list.begin(is_ours, start.local_name().as_ref())?;
                list.end()?
            }
            Event::End(_) => list.end()?,
            Event::Text(text) => list.take(&text)?,
            Event::CData(text) => list.take(&text)?,
            Event::GeneralRef(name) => {
                let one = referred_to(&name).ok_or(RemoteProblem::Odd)?;
                list.take(one.encode_utf8(&mut [0; 4]).as_bytes())?
            }
            Event::DocType(_) => return Err(RemoteProblem::Odd.into()),
            Event::Eof => return Err(io::ErrorKind::UnexpectedEof.into()),
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) => None,
        };
        match ended {
            Some(Element::List) => return Ok(()),
            Some(Element::Item) => {
                each(mem::take(&mut list.told))?;
                reader.get_mut().get_mut().left = MOST;
            }
            _ => {}
        }
    }
}

/// An error of the XML, or the one of the connection that is in it.
fn what_is_wrong(error: &quick_xml::Error) -> io::Error {
    match error {
        quick_xml::Error::Io(error) => RemoteProblem::of(error).map_or_else(
            || error.kind().into(),
            |problem: RemoteProblem| problem.into(),
        ),
        _ => RemoteProblem::Odd.into(),
    }
}

/// The character that `&name;` is. Of the names there are five that need no DTD.
fn referred_to(name: &BytesRef<'_>) -> Option<char> {
    if name.is_char_ref() {
        return name.resolve_char_ref().ok().flatten();
    }
    Some(match &**name {
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        _ => return None,
    })
}

/// Ends with an error what goes on for longer than an item may.
struct Metered<R> {
    xml: R,
    left: u64,
}

impl<R: Read> Read for Metered<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(RemoteProblem::Odd.into());
        }
        let most = usize::try_from(self.left).map_or(buffer.len(), |left| left.min(buffer.len()));
        let read = self.xml.read(&mut buffer[..most])?;
        self.left -= read as u64;
        Ok(read)
    }
}

/// An element that means something where it stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Element {
    List,
    Item,
    Href,
    Status,
    Part,
    Facts,
    Kind,
    Folder,
    Size,
    Modified,
    Tag,
    Free,
    Used,
    Other,
}

impl Element {
    /// The element `name` of the names of `WebDAV`, where `around` is the one it stands in.
    fn of(around: Option<Element>, name: &[u8]) -> Element {
        match (around, name) {
            (None, b"multistatus") => Self::List,
            (Some(Self::List), b"response") => Self::Item,
            (Some(Self::Item), b"href") => Self::Href,
            (Some(Self::Item | Self::Part), b"status") => Self::Status,
            (Some(Self::Item), b"propstat") => Self::Part,
            (Some(Self::Part), b"prop") => Self::Facts,
            (Some(Self::Facts), b"resourcetype") => Self::Kind,
            (Some(Self::Kind), b"collection") => Self::Folder,
            (Some(Self::Facts), b"getcontentlength") => Self::Size,
            (Some(Self::Facts), b"getlastmodified") => Self::Modified,
            (Some(Self::Facts), b"getetag") => Self::Tag,
            (Some(Self::Facts), b"quota-available-bytes") => Self::Free,
            (Some(Self::Facts), b"quota-used-bytes") => Self::Used,
            _ => Self::Other,
        }
    }

    fn has_text(self) -> bool {
        use Element as E;
        matches!(
            self,
            E::Href | E::Status | E::Size | E::Modified | E::Tag | E::Free | E::Used
        )
    }
}

/// How far a list has come.
#[derive(Default)]
struct List {
    /// The elements that are not at their end, from the outermost on.
    open: Vec<Element>,
    /// What stands in the innermost one that has text.
    text: Vec<u8>,
    told: Told,
    /// What one `propstat` tells, and how asking for that ended.
    part: (Facts, Option<u16>),
}

impl List {
    fn begin(&mut self, is_ours: bool, name: &[u8]) -> io::Result<()> {
        let around = self.open.last().copied();
        let element = if is_ours {
            Element::of(around, name)
        } else {
            Element::Other
        };
        let is_list = around.is_some() || element == Element::List;
        if !is_list || self.open.len() == DEEPEST {
            return Err(RemoteProblem::Odd.into());
        }
        if element.has_text() {
            self.text.clear();
        }
        if element == Element::Part {
            self.part = Default::default();
        }
        self.open.push(element);
        Ok(())
    }

    /// Takes a piece of text. Never the end of anything.
    fn take(&mut self, text: &[u8]) -> io::Result<Option<Element>> {
        match self.open.last() {
            Some(element) if element.has_text() => self.text.extend_from_slice(text),
            None if !text.trim_ascii().is_empty() => return Err(RemoteProblem::Odd.into()),
            _ => {}
        }
        Ok(None)
    }

    /// The innermost element is at its end, which is the answer.
    fn end(&mut self) -> io::Result<Option<Element>> {
        let Some(element) = self.open.pop() else {
            return Err(RemoteProblem::Odd.into());
        };
        let text = self.text.trim_ascii();
        let words = || str::from_utf8(text).unwrap_or_default();
        let (facts, status) = &mut self.part;
        match element {
            Element::Href if text.is_empty() || !self.told.href.is_empty() => {
                return Err(RemoteProblem::Odd.into());
            }
            Element::Href => self.told.href = text.to_vec(),
            Element::Status if self.open.last() == Some(&Element::Part) => {
                *status = Some(code(words()));
            }
            Element::Status => self.told.status = Some(code(words())),
            // What is in it came before its end.
            Element::Kind => facts.is_folder = facts.is_folder.or(Some(false)),
            Element::Folder => facts.is_folder = Some(true),
            Element::Size => facts.size = words().parse().ok(),
            Element::Modified => facts.modified = time(words()),
            Element::Tag => facts.tag = tag(words()),
            Element::Free => facts.free = words().parse().ok(),
            Element::Used => facts.used = words().parse().ok(),
            Element::Part if status.is_none_or(|status| (200..300).contains(&status)) => {
                let facts = mem::take(facts);
                self.told.facts.add(facts);
            }
            Element::Item if self.told.href.is_empty() => return Err(RemoteProblem::Odd.into()),
            // Some say only of folders what they are. What has a length and no slash at its end is none.
            Element::Item if self.told.facts.size.is_some() && !self.told.href.ends_with(b"/") => {
                let kind = &mut self.told.facts.is_folder;
                *kind = kind.or(Some(false));
            }
            _ => {}
        }
        Ok(Some(element))
    }
}

impl Facts {
    /// Whether it is a folder. An error where the server does not tell: who takes a folder for a file deletes
    /// all that is in it.
    pub(crate) fn is_folder(&self) -> io::Result<bool> {
        self.is_folder.ok_or_else(|| RemoteProblem::Odd.into())
    }

    fn add(&mut self, more: Facts) {
        // A folder is one, whatever else is said of it.
        self.is_folder = self.is_folder.max(more.is_folder);
        self.size = more.size.or(self.size);
        self.modified = more.modified.or(self.modified);
        self.tag = more.tag.or_else(|| self.tag.take());
        self.free = more.free.or(self.free);
        self.used = more.used.or(self.used);
    }
}

/// The number in `HTTP/1.1 200 OK`, or 0, which is no success either.
fn code(line: &str) -> u16 {
    let number = line.split_ascii_whitespace().nth(1);
    number.and_then(|number| number.parse().ok()).unwrap_or(0)
}

/// The tag of a version, where it is one that can be sent back in a header.
fn tag(text: &str) -> Option<String> {
    let bare = text.strip_prefix("W/").unwrap_or(text);
    let inside = bare.strip_prefix('"')?.strip_suffix('"')?;
    let is_tag = inside.len() <= 256
        && inside
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"');
    is_tag.then(|| text.to_owned())
}

/// Where an address leads to, seen from a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// To the folder itself.
    Here,
    /// To the item of this name in it. The name is not looked at: it may be none.
    Below(Vec<u8>),
    /// To anywhere else, or nowhere.
    Elsewhere,
}

/// Where `href` leads to, for who has asked the server `host` for `folder`. What has another port or another
/// scheme is still the same place: a server behind another one does not know what it is asked by.
pub(crate) fn place(href: &[u8], host: &str, folder: &[Vec<u8>]) -> Place {
    let Some(path) = path(href, host) else {
        return Place::Elsewhere;
    };
    // An empty name is a slash too many.
    let mut names = path
        .split(|byte| *byte == b'/')
        .filter(|name| !name.is_empty());
    for expected in folder {
        if names.next().is_none_or(|name| unescaped(name) != *expected) {
            return Place::Elsewhere;
        }
    }
    match (names.next(), names.next()) {
        (None, _) => Place::Here,
        (Some(name), None) => Place::Below(unescaped(name)),
        _ => Place::Elsewhere,
    }
}

/// The path of an address of the server `host`, from its first slash on.
fn path<'a>(href: &'a [u8], host: &str) -> Option<&'a [u8]> {
    if href.starts_with(b"/") {
        return Some(href);
    }
    let scheme_ends = href.windows(3).position(|three| three == b"://")?;
    let scheme = &href[..scheme_ends];
    if !scheme.eq_ignore_ascii_case(b"http") && !scheme.eq_ignore_ascii_case(b"https") {
        return None;
    }
    let rest = &href[scheme_ends + 3..];
    let (server, path) = match rest.iter().position(|byte| *byte == b'/') {
        Some(slash) => rest.split_at(slash),
        None => (rest, &b"/"[..]),
    };
    let server = server.rsplit(|byte| *byte == b'@').next()?;
    let name = if let Some(rest) = server.strip_prefix(b"[") {
        &rest[..rest.iter().position(|byte| *byte == b']')?]
    } else {
        server.split(|byte| *byte == b':').next()?
    };
    name.eq_ignore_ascii_case(host.as_bytes()).then_some(path)
}

/// `name` with each `%20` as the byte it stands for. What is no such thing stays.
fn unescaped(name: &[u8]) -> Vec<u8> {
    let hex = |byte: u8| {
        char::from(byte)
            .to_digit(16)
            .and_then(|one| u8::try_from(one).ok())
    };
    let (mut bytes, mut rest) = (Vec::with_capacity(name.len()), name);
    while let Some((first, after)) = rest.split_first() {
        let escaped = match after {
            [high, low, ..] if *first == b'%' => hex(*high).zip(hex(*low)),
            _ => None,
        };
        if let Some((high, low)) = escaped {
            bytes.push(high << 4 | low);
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    bytes
}

/// A time as HTTP writes it, in one of its three ways. The zone is always that of Greenwich.
fn time(text: &str) -> Option<SystemTime> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let is_between = |one: char| matches!(one, ' ' | ',' | '-');
    let parts: Vec<&str> = text
        .split(is_between)
        .filter(|part| !part.is_empty())
        .collect();
    let (day, month, year, clock) = match parts[..] {
        [_, day, month, year, clock, zone]
            if zone.eq_ignore_ascii_case("GMT") || zone.eq_ignore_ascii_case("UTC") =>
        {
            (day, month, year, clock)
        }
        [_, month, day, clock, year] => (day, month, year, clock),
        _ => return None,
    };
    let month = MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month))?;
    let number = |text: &str, digits: usize| -> Option<i64> {
        let is_number = text.len() <= digits && text.bytes().all(|byte| byte.is_ascii_digit());
        is_number.then(|| text.parse().ok())?
    };
    let year = match (number(year, 4)?, year.len()) {
        // Two digits: what would be far ahead is long ago.
        (short, 2) if short < 70 => 2_000 + short,
        (short, 2) => 1_900 + short,
        (year, _) => year,
    };
    let day = number(day, 2)?;
    let mut clock = clock.split(':').map(|part| number(part, 2));
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        28 + i64::from(is_leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let is_time = clock.next().is_none() && hour < 24 && minute < 60 && second <= 60;
    if !is_time || !(1..=days[month]).contains(&day) || year == 0 {
        return None;
    }
    // The days of the whole years before, and of the whole months of this one.
    let before = year - 1;
    let since_first = before * 365 + before / 4 - before / 100 + before / 400;
    let of_year: i64 = days[..month].iter().sum();
    let day = since_first + of_year + day - 1 - 719_162;
    let seconds = ((day * 24 + hour) * 60 + minute) * 60 + second;
    let away = Duration::from_secs(seconds.unsigned_abs());
    if seconds < 0 {
        UNIX_EPOCH.checked_sub(away)
    } else {
        UNIX_EPOCH.checked_add(away)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    /// 12 January 1998, 09:25:56 in Greenwich.
    const THEN: u64 = 884_597_156;

    fn at(seconds: u64) -> Option<SystemTime> {
        UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
    }

    fn all(xml: impl AsRef<[u8]>) -> io::Result<Vec<Told>> {
        let mut items = Vec::new();
        read(xml.as_ref(), &mut |item| {
            items.push(item);
            Ok(())
        })?;
        Ok(items)
    }

    fn is_odd<T>(read: &io::Result<T>) -> bool {
        let problem = read.as_ref().err().and_then(RemoteProblem::of);
        problem == Some(RemoteProblem::Odd)
    }

    fn response(inside: &str) -> String {
        format!("<multistatus xmlns=\"DAV:\"><response>{inside}</response></multistatus>")
    }

    fn file(href: &str) -> String {
        response(&format!("<href>{href}</href>"))
    }

    /// Nextcloud: `d:` for the names, and what it does not know of a folder in a part of its own.
    const NEXTCLOUD: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns" xmlns:oc="http://owncloud.org/ns" xmlns:nc="http://nextcloud.org/ns"><d:response><d:href>/remote.php/dav/files/teacher/lessons/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getlastmodified>Mon, 12 Jan 1998 09:25:56 GMT</d:getlastmodified><d:getetag>&quot;69a5&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:getcontentlength/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response><d:response><d:href>/remote.php/dav/files/teacher/lessons/%ec%a4%91%20%26.hwp</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>12345</d:getcontentlength><d:getlastmodified>Mon, 12 Jan 1998 09:25:56 GMT</d:getlastmodified><d:getetag>&quot;69a6&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;

    /// Apache, as on a Synology: two prefixes for the one namespace, and a weak tag.
    const APACHE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:" xmlns:ns0="DAV:">
<D:response xmlns:lp1="DAV:" xmlns:lp2="http://apache.org/dav/props/">
<D:href>/lessons/</D:href>
<D:propstat>
<D:prop>
<lp1:resourcetype><D:collection/></lp1:resourcetype>
<lp1:getlastmodified>Mon, 12 Jan 1998 09:25:56 GMT</lp1:getlastmodified>
<lp1:getetag>"1000-64"</lp1:getetag>
</D:prop>
<D:status>HTTP/1.1 200 OK</D:status>
</D:propstat>
<D:propstat>
<D:prop>
<ns0:getcontentlength/>
</D:prop>
<D:status>HTTP/1.1 404 Not Found</D:status>
</D:propstat>
</D:response>
<D:response xmlns:lp1="DAV:" xmlns:lp2="http://apache.org/dav/props/">
<D:href>/lessons/%ec%a4%91%20%26.hwp</D:href>
<D:propstat>
<D:prop>
<lp1:resourcetype/>
<lp1:getcontentlength>12345</lp1:getcontentlength>
<lp1:getlastmodified>Mon, 12 Jan 1998 09:25:56 GMT</lp1:getlastmodified>
<lp1:getetag>W/"3039-64"</lp1:getetag>
<lp2:executable>F</lp2:executable>
</D:prop>
<D:status>HTTP/1.1 200 OK</D:status>
</D:propstat>
</D:response>
</D:multistatus>
"#;

    /// IIS: whole addresses, the status before what it is about, and a type with each number.
    const IIS: &str = r#"<?xml version="1.0" encoding="utf-8"?><a:multistatus xmlns:b="urn:uuid:c2f41010-65b3-11d1-a29f-00aa00c14882/" xmlns:a="DAV:"><a:response><a:href>http://nas.example.com/lessons/</a:href><a:propstat><a:status>HTTP/1.1 200 OK</a:status><a:prop><a:getcontentlength b:dt="int">0</a:getcontentlength><a:getetag></a:getetag><a:resourcetype><a:collection/></a:resourcetype><a:getlastmodified b:dt="dateTime.rfc1123">Mon, 12 Jan 1998 09:25:56 GMT</a:getlastmodified></a:prop></a:propstat></a:response><a:response><a:href>http://nas.example.com/lessons/%EC%A4%91%20&amp;.hwp</a:href><a:propstat><a:status>HTTP/1.1 200 OK</a:status><a:prop><a:getcontentlength b:dt="int">12345</a:getcontentlength><a:getetag>"2ab3"</a:getetag><a:resourcetype/><a:getlastmodified b:dt="dateTime.rfc1123">Mon, 12 Jan 1998 09:25:56 GMT</a:getlastmodified></a:prop></a:propstat></a:response></a:multistatus>"#;

    #[test]
    fn every_shape_of_answer_is_read() {
        let below = |names: &[&str]| -> Vec<Vec<u8>> {
            names.iter().map(|name| name.as_bytes().to_vec()).collect()
        };
        for (xml, folder, tag) in [
            (
                NEXTCLOUD,
                below(&["remote.php", "dav", "files", "teacher", "lessons"]),
                "\"69a6\"",
            ),
            (APACHE, below(&["lessons"]), "W/\"3039-64\""),
            (IIS, below(&["lessons"]), "\"2ab3\""),
        ] {
            let items = all(xml).unwrap();
            let places: Vec<Place> = items
                .iter()
                .map(|item| place(&item.href, "nas.example.com", &folder))
                .collect();
            let name = "중 &.hwp".as_bytes().to_vec();
            assert_eq!(places, [Place::Here, Place::Below(name)], "{xml}");
            assert_eq!(items[0].facts.is_folder, Some(true));
            assert_eq!(items[0].facts.modified, at(THEN));
            let file = Facts {
                is_folder: Some(false),
                size: Some(12_345),
                modified: at(THEN),
                tag: Some(tag.into()),
                ..Facts::default()
            };
            assert_eq!(items[1].facts, file, "{xml}");
            assert_eq!(items[1].status, None);
        }
    }

    #[test]
    fn what_the_server_does_not_know_is_not_known() {
        let odd = "<href>/a</href><propstat><prop><getcontentlength>-1</getcontentlength>\
            <getlastmodified>yesterday</getlastmodified><getetag>a\u{7f}</getetag>\
            <quota-available-bytes>-3</quota-available-bytes></prop>\
            <status>HTTP/1.1 200 OK</status></propstat>";
        // What the server says it does not know it does not know, whatever it writes.
        let gone = "<href>/a</href><propstat><prop><getcontentlength>7</getcontentlength></prop>\
            <status>HTTP/1.1 404 Not Found</status></propstat>";
        let others = "<href>/a</href><propstat xmlns:o=\"urn:o\"><prop><o:getcontentlength>7\
            </o:getcontentlength><x:getetag>\"1\"</x:getetag><getetag><b>\"1\"</b></getetag></prop>\
            <status>HTTP/1.1 200 OK</status></propstat><getcontentlength>7</getcontentlength>";
        for inside in [odd, gone, others, "<href>/a</href>"] {
            let items = all(response(inside)).unwrap();
            assert_eq!(items.len(), 1, "{inside}");
            assert_eq!(items[0].href, b"/a");
            assert_eq!(items[0].facts, Facts::default(), "{inside}");
        }
    }

    /// Who takes a folder for a file deletes all that is in it.
    #[test]
    fn a_folder_is_one_whatever_else_is_said_of_it() {
        let part = |kind: &str| {
            format!(
                "<propstat><prop><resourcetype>{kind}</resourcetype></prop>\
                 <status>HTTP/1.1 200 OK</status></propstat>"
            )
        };
        let (folder, file) = (part("<collection/>"), part(""));
        for (parts, is_folder) in [
            (format!("{folder}{file}"), true),
            (format!("{file}{folder}"), true),
            (file, false),
        ] {
            let items = all(response(&format!("<href>/a</href>{parts}"))).unwrap();
            assert_eq!(items[0].facts.is_folder().unwrap(), is_folder, "{parts}");
        }
    }

    #[test]
    fn the_room_and_the_end_of_one_item_are_read() {
        let room = "<href>/a/</href><propstat><prop><quota-available-bytes> 5000000 \
            </quota-available-bytes><quota-used-bytes>70</quota-used-bytes></prop>\
            <status>HTTP/1.1 200 OK</status></propstat>";
        let facts = &all(response(room)).unwrap()[0].facts;
        assert_eq!((facts.free, facts.used), (Some(5_000_000), Some(70)));

        let gone = "<href>/a</href><status>HTTP/1.1 423 Locked</status>";
        assert_eq!(all(response(gone)).unwrap()[0].status, Some(423));
        // A status that is none is a failure too.
        let gone = "<href>/a</href><status>fine</status>";
        assert_eq!(all(response(gone)).unwrap()[0].status, Some(0));
    }

    #[test]
    fn texts_are_read_as_xml_writes_them() {
        for (written, read) in [
            (" \n/a\t ", &b"/a"[..]),
            ("/a&amp;b&lt;&gt;&quot;&apos;", b"/a&b<>\"'"),
            ("/&#xAC00;&#44032;", "/가가".as_bytes()),
            ("/a<!-- no -->b<?no no?>c", b"/abc"),
            ("<![CDATA[/a&b]]>c", b"/a&bc"),
        ] {
            assert_eq!(all(file(written)).unwrap()[0].href, read, "{written}");
        }
        // Bytes that are no UTF-8 are names of somebody, and a byte order mark is no byte of anything.
        let mut xml = b"\xEF\xBB\xBF".to_vec();
        xml.extend(file("/a@b").bytes());
        let broken = xml.iter().position(|byte| *byte == b'@').unwrap();
        xml[broken] = 0xFF;
        assert_eq!(all(xml).unwrap()[0].href, b"/a\xFFb");
    }

    /// Texts that have names, which have such in them in turn: ten lines are a gigabyte.
    #[test]
    fn an_entity_bomb_is_refused() {
        let bomb = format!(
            "<?xml version=\"1.0\"?><!DOCTYPE bomb [<!ENTITY a \"ha\"><!ENTITY b \"&a;&a;\">]>{}",
            file("/&b;")
        );
        let outside = format!(
            "<!DOCTYPE bomb SYSTEM \"http://elsewhere.example.com/a.dtd\">{}",
            file("/a")
        );
        for xml in [
            bomb,
            outside,
            file("/&b;"),
            file("/a&nbsp;b"),
            file("/&#0;"),
        ] {
            let mut count = 0;
            let read = read(xml.as_bytes(), &mut |_| {
                count += 1;
                Ok(())
            });
            assert!(is_odd(&read), "{xml}: {read:?}");
            assert_eq!(count, 0);
        }
    }

    #[test]
    fn broken_xml_does_no_harm() {
        let whole = file("/a");
        // Cut off anywhere: a list without its end is not taken for a shorter one.
        for end in 0..whole.len() {
            assert!(all(&whole[..end]).is_err(), "{}", &whole[..end]);
        }
        let deep = format!("{}{}", "<a>".repeat(200_000), "</a>".repeat(200_000));
        for xml in [
            deep.clone(),
            response(&deep),
            "<html><body>Sign in</body></html>".into(),
            "<multistatus><response><href>/a</href></response></multistatus>".into(),
            "{\"error\": 1}".into(),
            file("/a & b"),
            "<multistatus xmlns=\"DAV:\"><response><href>/a</response></multistatus>".into(),
            "<multistatus xmlns=\"DAV:\"><response></href></response></multistatus>".into(),
            // No address, and two.
            response("<status>HTTP/1.1 200 OK</status>"),
            response("<href>/a</href><href>/b</href>"),
            format!("{whole}\0").replace("/a", "\0<\0"),
        ] {
            assert!(is_odd(&all(&xml)), "{}", &xml[..xml.len().min(200)]);
        }
        // What is broken is so behind what was read.
        let mut names = Vec::new();
        let xml = "<multistatus xmlns=\"DAV:\"><response><href>/a</href></response><oops";
        let read = read(xml.as_bytes(), &mut |item| {
            names.push(item.href);
            Ok(())
        });
        assert!(read.is_err());
        assert_eq!(names, [b"/a"]);
    }

    /// Gives `head`, and then the same over and over.
    struct Endless {
        head: &'static [u8],
        more: &'static [u8],
        given: Rc<Cell<u64>>,
    }

    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut given = 0;
            while given < buffer.len() {
                if self.head.is_empty() {
                    self.head = self.more;
                }
                let count = self.head.len().min(buffer.len() - given);
                buffer[given..given + count].copy_from_slice(&self.head[..count]);
                self.head = &self.head[count..];
                given += count;
            }
            self.given.set(self.given.get() + given as u64);
            Ok(given)
        }
    }

    #[test]
    fn what_has_no_end_is_not_waited_for() {
        const HEAD: &[u8] = b"<multistatus xmlns=\"DAV:\">";
        for (head, more) in [
            (&b""[..], &b" "[..]),
            (b"", b"a"),
            (b"<", b"a"),
            (b"<!--", b"a"),
            (HEAD, b"<a/>"),
            (HEAD, b"\n"),
            (HEAD, b"<!-- a -->"),
            (b"<multistatus xmlns=\"DAV:\"><response>", b"<a>b</a>"),
            (b"<multistatus xmlns=\"DAV:\"><response><href>", b"a"),
            (b"<multistatus xmlns=\"DAV:\"><response><href>", b"&amp;"),
            (b"<multistatus xmlns=\"DAV:\" a=\"", b"b"),
            (b"<multistatus xmlns=\"DAV:\"", b" a=\"b\""),
        ] {
            let given = Rc::new(Cell::new(0));
            let xml = Endless {
                head,
                more,
                given: Rc::clone(&given),
            };
            let read = read(xml, &mut |_| Ok(()));
            assert!(is_odd(&read), "{}", String::from_utf8_lossy(more));
            assert!(given.get() <= MOST + 2 * PIECE as u64, "{}", given.get());
        }
    }

    /// A list may be as long as it likes, as long as somebody takes its items.
    #[test]
    fn a_long_list_is_read_for_as_long_as_somebody_wants_it() {
        let given = Rc::new(Cell::new(0));
        let xml = Endless {
            head: b"<multistatus xmlns=\"DAV:\">",
            more: b"<response><href>/a</href></response>",
            given: Rc::clone(&given),
        };
        let mut count = 0;
        let read = read(xml, &mut |_| {
            count += 1;
            if count < 50_000 {
                Ok(())
            } else {
                Err(io::ErrorKind::QuotaExceeded.into())
            }
        });
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::QuotaExceeded);
        assert!(given.get() > MOST);
    }

    /// An error on the way is that error, and none of the XML.
    #[test]
    fn a_connection_that_breaks_is_no_odd_answer() {
        struct Breaks;
        impl Read for Breaks {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::ConnectionReset.into())
            }
        }
        let xml = b"<multistatus xmlns=\"DAV:\"><response><href>/a".chain(Breaks);
        let error = read(xml, &mut |_| Ok(())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    }

    #[test]
    fn an_href_elsewhere_is_left_out() {
        let folder = [b"a b".to_vec(), b"c".to_vec()];
        let below = |name: &str| Place::Below(name.into());
        for (href, leads_to) in [
            ("/a%20b/c/", Place::Here),
            ("/a%20b/c", Place::Here),
            ("/a b//c/", Place::Here),
            ("HTTPS://Nas.Example.com:5006/a%20b/c/d", below("d")),
            ("https://somebody@nas.example.com/a%20b/c/d/", below("d")),
            ("/%61%20b/c/%64%2525", below("d%25")),
            ("/a%20b/c/100%", below("100%")),
            ("/a%20b/c/%zz", below("%zz")),
            ("/a%20b/c/d?e#f", below("d?e#f")),
            // What is no name is told apart where all names are.
            ("/a%20b/c/d%2Fe", below("d/e")),
            ("/a%20b/c/d%00", below("d\0")),
            ("/a%20b/c/%2E%2e", below("..")),
            // Another server.
            ("https://elsewhere.example.com/a%20b/c/d", Place::Elsewhere),
            (
                "https://nas.example.com@elsewhere/a%20b/c/d",
                Place::Elsewhere,
            ),
            (
                "https://nas.example.com.elsewhere/a%20b/c/d",
                Place::Elsewhere,
            ),
            ("//elsewhere/a%20b/c/d", Place::Elsewhere),
            ("ftp://nas.example.com/a%20b/c/d", Place::Elsewhere),
            // Above the folder, beside it, and deeper.
            ("/", Place::Elsewhere),
            ("", Place::Elsewhere),
            ("/a%20b", Place::Elsewhere),
            ("/a%20b/d", Place::Elsewhere),
            ("/a%20b/c/d/e", Place::Elsewhere),
            ("/a%20b/c/../d", Place::Elsewhere),
            ("/a%20b/c/d/../e", Place::Elsewhere),
            ("/a%20b%2Fc/d", Place::Elsewhere),
            // Of no folder at all.
            ("d", Place::Elsewhere),
            ("c/d", Place::Elsewhere),
            ("https://nas.example.com", Place::Elsewhere),
        ] {
            let place = place(href.as_bytes(), "nas.example.com", &folder);
            assert_eq!(place, leads_to, "{href}");
        }
        let top = |href: &str| place(href.as_bytes(), "::1", &[]);
        assert_eq!(top("/"), Place::Here);
        assert_eq!(top("http://[::1]:80"), Place::Here);
        assert_eq!(top("http://[::1]/a"), below("a"));
        assert_eq!(top("http://[::2]/a"), Place::Elsewhere);
        assert_eq!(top("http://[::1/a"), Place::Elsewhere);
        assert_eq!(top("/a/b"), Place::Elsewhere);
    }

    #[test]
    fn times_are_read_in_each_of_the_three_ways() {
        for (text, seconds) in [
            ("Mon, 12 Jan 1998 09:25:56 GMT", Some(THEN)),
            ("Mon, 12 Jan 1998 09:25:56 UTC", Some(THEN)),
            ("mon, 12 jan 1998 09:25:56 gmt", Some(THEN)),
            ("Monday, 12-Jan-98 09:25:56 GMT", Some(THEN)),
            ("Mon Jan 12 09:25:56 1998", Some(THEN)),
            ("Thu, 01 Jan 1970 00:00:00 GMT", Some(0)),
            ("Thu, 29 Feb 2024 23:59:60 GMT", Some(1_709_251_200)),
            ("Sunday, 06-Nov-37 08:49:37 GMT", Some(2_141_110_177)),
            ("Mon, 12 Jan 1998 09:25:56 +0900", None),
            ("Mon, 12 Jan 1998", None),
            ("Mon, 30 Feb 1998 09:25:56 GMT", None),
            ("Mon, 12 Jan 1998 24:25:56 GMT", None),
            ("Mon, 12 Jan 99999 09:25:56 GMT", None),
            ("Mon, 12 Jän 1998 09:25:56 GMT", None),
            ("1998-01-12T09:25:56Z", None),
            ("", None),
        ] {
            assert_eq!(time(text), seconds.and_then(at), "{text}");
        }
        let before = UNIX_EPOCH.checked_sub(Duration::from_secs(1));
        assert_eq!(time("Wed, 31 Dec 1969 23:59:59 GMT"), before);
    }
}
