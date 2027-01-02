//! `labels.jsonl` in the app's data folder: what [`Stickers`] holds, one line of JSON for each folder.
//!
//! ```text
//! {"format":1,"labels":{"red":"Important"}}
//! {"disk":"NTFS 1a2b3c4d","root":"C:\\","no":1,"ids":true}
//! {"in":"Users\\a","on":1,"items":[{"n":"Report.hwp","l":"red","t":["Trip"],"f":"0a1b","c":1767139200123456789}]}
//! {"trash":{"in":"Users\\a","n":"Old","d":true,"at":1767139200,"loc":"$Recycle.Bin\\$R1","f":"0b2c","items":[{"n":"","l":"red"}]},"on":1}
//! {"end":4}
//! ```
//!
//! The lines below that of a disk (`no`) are on it, and say so (`on`): where the line of a disk is gone, or
//! a line is below that of another one, nothing is put on a disk that it is not on. An item has its name
//! (`n`), its label (`l`), its tags (`t`), whether it is a folder (`d`), and its [`Proof`]: its number
//! (`f`, in hexadecimal digits) and when it was made (`c`, in nanoseconds from 1970). A name or a way that
//! is no text is written as hexadecimal digits under another key (`x`, `inx`, `rootx`, `locx`). What lies
//! in the trash has the folder and the name it had before, when it went (`at`, in seconds from 1970), where
//! the trash has it (`loc`, from the root of the disk, or as a whole for one that is not on it) and its
//! number (`f`); its items have the way from it in the place of a name. The last line has the number of the
//! lines before it: a file without it was cut.
//!
//! A disk without an ID (`disk`) has none, or was not asked yet: what is still to go to its disk, once that
//! is seen, is marked (`new`). What was given on disks that went before they could be asked is on one that
//! says so (`lost`), and goes to no other.
//!
//! A line that cannot be read costs that line alone, and what follows a lost disk. What a later version
//! added to this format, keys and lines, is kept and written back; a file of another format is neither read
//! nor written over ([`Read::Newer`]). A file with any damage is copied first ([`load`]), and the one from
//! before the first save of a day stays as `labels.old.jsonl` ([`keep_old`]).

use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fmt, io};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use rf_core::FileId;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::follow::InTrash;
use super::{
    Disk, Folder, Item, Label, Proof, Sticker, Stickers, Tag, Times, Trashed, is_name, label_text,
    next_serial,
};
use crate::config_file::{ConfigFile, local_now, write_synced};
use crate::path_key::way_key;

/// The file the labels and tags are kept in, in the app's data folder.
pub const FILE: ConfigFile = ConfigFile {
    name: "labels.jsonl",
    limit: 64 * 1024 * 1024,
};
/// What was in it before the first save of the last day that had one.
pub const OLD: ConfigFile = ConfigFile {
    name: "labels.old.jsonl",
    limit: FILE.limit,
};
/// The format this build reads and writes.
const FORMAT: u64 = 1;

/// What a text of the file says.
#[derive(Debug)]
pub enum Read {
    Whole(Stickers),
    /// So many lines could not be read, or the file was cut after one.
    Damaged {
        stickers: Stickers,
        lines: usize,
    },
    /// A later version wrote it, in a format that this one does not know.
    Newer,
}

/// The labels and tags as the start finds them.
#[derive(Debug, Default)]
pub struct Loaded {
    pub stickers: Stickers,
    /// Whether they may be written: not over a file that could not be read or copied, nor over that of a
    /// later version.
    pub writable: bool,
    /// What the user is to be told of it.
    pub news: Option<News>,
}

/// What the user is told of the file at the start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// It is there and could not be read, or is damaged and could not be copied: nothing is written.
    Unreadable,
    /// A later version wrote it: it is neither read nor written.
    Newer,
    /// Some of it was lost. The file as it was is there now.
    Damaged(PathBuf),
    /// Nothing of it could be read, so that it is what it was before the last day it was saved on. The file
    /// as it was is there now, if there was one.
    Older(Option<PathBuf>),
}

impl Loaded {
    /// Whether the file is to be written at once, since what was read is not what is in it.
    pub fn to_repair(&self) -> bool {
        self.writable && self.news.is_some()
    }

    fn open(stickers: Stickers, news: Option<News>) -> Loaded {
        Loaded {
            stickers,
            writable: true,
            news,
        }
    }

    fn shut(stickers: Stickers, news: News) -> Loaded {
        Loaded {
            stickers,
            writable: false,
            news: Some(news),
        }
    }
}

/// What the files of the app's data folder `dir` hold. Blocks on the disk: a worker calls it.
pub fn load(dir: &Path) -> Loaded {
    load_with(dir, &write_synced)
}

/// [`load`], which copies a damaged file with `copy`.
pub(super) fn load_with(dir: &Path, copy: &dyn Fn(&Path, &[u8]) -> io::Result<()>) -> Loaded {
    let bytes = match FILE.read_bytes(dir) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match older(dir) {
                Some(Read::Newer) => Loaded::shut(Stickers::default(), News::Newer),
                Some(Read::Whole(stickers) | Read::Damaged { stickers, .. }) => {
                    Loaded::open(stickers, Some(News::Older(None)))
                }
                None => Loaded::open(Stickers::default(), None),
            };
        }
        Err(_) => return Loaded::shut(Stickers::default(), News::Unreadable),
    };
    let stickers = match parse_bytes(&bytes) {
        Read::Whole(stickers) => return Loaded::open(stickers, None),
        Read::Newer => return Loaded::shut(Stickers::default(), News::Newer),
        Read::Damaged { stickers, .. } => stickers,
    };
    let older = if stickers.has_items() {
        None
    } else {
        older(dir)
    };
    let (stickers, taken) = match older {
        // The damaged one was its too.
        Some(Read::Newer) => return Loaded::shut(stickers, News::Newer),
        Some(
            Read::Whole(older)
            | Read::Damaged {
                stickers: older, ..
            },
        ) => (older, true),
        None => (stickers, false),
    };
    // Copied and not moved: until it is written again, the next start finds what this one did.
    let copied = FILE.set_aside(dir, local_now(), &|_, to| {
        copy(to, &bytes).inspect_err(|_| {
            // Half a copy is of no use, and every start would leave one.
            let _ = std::fs::remove_file(to);
        })
    });
    match copied {
        Some(copied) if taken => Loaded::open(stickers, Some(News::Older(Some(copied)))),
        Some(copied) => Loaded::open(stickers, Some(News::Damaged(copied))),
        None => Loaded::shut(stickers, News::Unreadable),
    }
}

/// What [`OLD`] says, when that is of use.
fn older(dir: &Path) -> Option<Read> {
    let read = parse_bytes(&OLD.read_bytes(dir).ok()?);
    match &read {
        Read::Whole(stickers) | Read::Damaged { stickers, .. } => {
            stickers.has_items().then_some(read)
        }
        Read::Newer => Some(read),
    }
}

/// The text to write for `stickers` to the folder `dir`, whose file is kept as [`OLD`] first when this is
/// the first save of the day. For [`Saver`](crate::config_file::Saver), which makes it where it writes.
pub(crate) fn text_to_save(dir: &Path, stickers: &Stickers) -> String {
    keep_old(dir, local_now().date());
    to_text(stickers)
}

/// Keeps the file of `dir` as [`OLD`] when it was last written before `today`, and is of use. One that
/// cannot be kept is no reason not to save: nothing tells of it.
pub(super) fn keep_old(dir: &Path, today: Date) {
    let written = std::fs::metadata(FILE.path(dir)).and_then(|file| file.modified());
    let day = written
        .ok()
        .and_then(|at| jiff::Timestamp::try_from(at).ok())
        .map(|at| at.to_zoned(TimeZone::system()).date());
    if day.is_none_or(|day| day == today) {
        return;
    }
    let Ok(text) = FILE.read(dir) else {
        return;
    };
    let good =
        matches!(parse_bytes(text.as_bytes()), Read::Whole(stickers) if stickers.has_items());
    if good && !matches!(older(dir), Some(Read::Newer)) {
        let _ = OLD.write(dir, &text);
    }
}

/// What `text` says.
#[cfg(test)]
pub(crate) fn parse(text: &str) -> Read {
    parse_bytes(text.as_bytes())
}

/// What the bytes of the file say: a line whose bytes are no text is lost alone.
pub(crate) fn parse_bytes(bytes: &[u8]) -> Read {
    let mut reader = Reader::default();
    // An editor may have put a mark before the first line.
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    // Seldom asked for, and then once for them all.
    let all_there = LazyCell::new(|| none_is_missing(bytes));
    for line in lines_of(bytes) {
        reader.read(line, || *all_there);
        if reader.newer {
            return Read::Newer;
        }
    }
    reader.done()
}

/// The lines that say something.
fn lines_of(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let lines = bytes.split(|byte| *byte == b'\n');
    lines
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.is_empty())
}

/// Whether the last line is the end, and tells that no line before it is missing.
fn none_is_missing(bytes: &[u8]) -> bool {
    let before = lines_of(bytes).count().saturating_sub(1);
    let last = lines_of(bytes).last().and_then(Line::of);
    let told = last.and_then(|last| last.fields.get("end")?.as_u64());
    told.is_some() && told == u64::try_from(before).ok()
}

/// The lines below are on it.
#[derive(Clone, Copy, Debug, Default)]
enum On {
    /// No disk was told of yet.
    #[default]
    None,
    /// The disk of that number in [`Stickers`].
    Disk(usize),
    /// One whose line was lost: what is below it is not put on another.
    Lost,
}

#[derive(Default)]
struct Reader {
    stickers: Stickers,
    on: On,
    /// The number that the last line of a disk has, and that of the disk in [`Stickers`].
    last: Option<(u64, usize)>,
    /// How many lines there were, and how many of them could not be read.
    lines: usize,
    lost: usize,
    /// Whether the first line was there.
    headed: bool,
    /// Whether the last line read is the end, with the number of those before it.
    ended: bool,
    newer: bool,
    tags: Tags,
}

impl Reader {
    /// Reads `line`; `all_there` tells whether no line of the file is missing.
    fn read(&mut self, line: &[u8], all_there: impl FnOnce() -> bool) {
        let before = self.lines;
        self.lines += 1;
        self.ended = false;
        let Some(said) = Line::of(line) else {
            self.lost += 1;
            if may_hide_a_disk(line, all_there) {
                self.on = On::Lost;
            }
            return;
        };
        let has = |key: &str| said.fields.contains_key(key);
        let read = if has("format") {
            self.head(said.fields);
            Some(())
        } else if has("root") || has("rootx") {
            let disk = self.disk(said.fields);
            self.on = disk.map_or(On::Lost, On::Disk);
            disk.map(drop)
        } else if has("in") || has("inx") {
            self.folder(said)
        } else if said.trash.is_some() {
            self.trashed(said)
        } else if has("end") {
            self.ended = said.fields["end"].as_u64() == u64::try_from(before).ok();
            Some(())
        } else if has("disk") {
            // Its root went, as with a wrong letter in that key: this is no line of a later version.
            self.on = On::Lost;
            None
        } else {
            self.unknown(line)
        };
        if read.is_none() {
            self.lost += 1;
        }
    }

    fn done(mut self) -> Read {
        for disk in &self.stickers.disks {
            for (way, folder) in disk.folders.iter() {
                for item in folder.items.values() {
                    self.stickers.used.add(&item.sticker);
                }
                if disk.unasked_at(way) {
                    self.stickers.unasked.insert(disk.whole_key(way).into());
                }
            }
        }
        self.stickers.serial = next_serial();
        let (stickers, lines) = (self.stickers, self.lost);
        if self.headed && self.ended && lines == 0 {
            Read::Whole(stickers)
        } else {
            Read::Damaged { stickers, lines }
        }
    }

    /// The first line: the format, and what is not of one disk.
    fn head(&mut self, mut map: Map<String, Value>) {
        self.headed = true;
        let format = map.remove("format");
        self.newer = format.and_then(|format| format.as_u64()) != Some(FORMAT);
        match map.remove("labels") {
            Some(Value::Object(names)) => {
                for (key, name) in names {
                    match (Label::of_key(&key), name) {
                        (Some(label), Value::String(name)) => {
                            self.stickers.names[label as usize] = label_text(&name);
                        }
                        (_, name) => {
                            self.stickers.other_names.insert(key, name);
                        }
                    }
                }
            }
            Some(other) => {
                map.insert("labels".to_owned(), other);
            }
            None => {}
        }
        self.stickers.extra.extend(map);
    }

    /// The number of the disk that the line tells of. One that is there already, as two saves without an
    /// ID leave it, goes on.
    fn disk(&mut self, mut map: Map<String, Value>) -> Option<usize> {
        let number = map.remove("no").and_then(|number| number.as_u64());
        self.last = None;
        let root = os_text(&map, "root", "rootx")?;
        let id = map.get("disk").and_then(Value::as_str).map(str::to_owned);
        let mut disk = Disk::new(id, Path::new(&root))?;
        disk.keeps_ids = map.get("ids") == Some(&Value::Bool(true));
        disk.lost = map.get("lost") == Some(&Value::Bool(true));
        for key in ["root", "rootx", "disk", "ids", "lost"] {
            map.remove(key);
        }
        let known = self.stickers.disks.iter().position(|known| {
            known.id == disk.id && known.root_key == disk.root_key && known.lost == disk.lost
        });
        let at = known.unwrap_or_else(|| {
            self.stickers.disks.push(disk);
            self.stickers.disks.len() - 1
        });
        self.stickers.disks[at].extra.extend(map);
        self.last = number.map(|number| (number, at));
        Some(at)
    }

    /// The line with the fields `map` is on the disk that it names, when that is the one of the last line of a
    /// disk. Otherwise the line of its own is gone or elsewhere, and what follows may be below that one too.
    fn goes_on(&mut self, map: &mut Map<String, Value>) {
        let Some(number) = map.remove("on") else {
            return;
        };
        let own = self.last.filter(|(own, _)| number.as_u64() == Some(*own));
        self.on = own.map_or(On::Lost, |(_, at)| On::Disk(at));
    }

    /// The disk that the lines are on.
    fn here(&mut self) -> Option<&mut Disk> {
        match self.on {
            On::Disk(at) => self.stickers.disks.get_mut(at),
            On::None | On::Lost => None,
        }
    }

    fn folder(&mut self, line: Line<'_>) -> Option<()> {
        let mut map = line.fields;
        self.goes_on(&mut map);
        let way = way_of(&os_text(&map, "in", "inx")?)?;
        map.remove("in");
        map.remove("inx");
        let mut unread = line.unread;
        let mut read = Vec::new();
        // What was given on a disk that seemed to be there is most likely on it, and what is on a lost one
        // stays there.
        let here = self.here();
        let asked = here.is_none_or(|disk| disk.id.is_some() || disk.lost);
        for item in line.items? {
            match self.item(item, asked) {
                Ok((name, item)) if is_name(&name) => read.push((name.into(), Arc::new(item))),
                Ok((name, item)) => unread.push(json_of(&name, &item)),
                Err(value) => unread.push(value),
            }
        }
        let disk = self.here()?;
        let key = way_key(&way);
        let folder = disk.folders.or_insert_with(&key, || Folder {
            way,
            ..Folder::default()
        });
        folder.items.extend(read);
        folder.unread.append(&mut unread);
        folder.extra.extend(map);
        Some(())
    }

    fn trashed(&mut self, mut line: Line<'_>) -> Option<()> {
        self.goes_on(&mut line.fields);
        let inner = *line.trash?;
        let mut map = inner.fields;
        let mut trashed = Trashed {
            way: way_of(&os_text(&map, "in", "inx")?)?,
            name: os_text(&map, "n", "x").filter(|name| is_name(name))?,
            dir: map.get("d") == Some(&Value::Bool(true)),
            at: map.get("at")?.as_i64()?,
            unread: inner.unread,
            beside: line.fields,
            ..Trashed::default()
        };
        for item in inner.items? {
            match self.item(item, true) {
                Ok((name, item)) => match way_of(&name) {
                    Some(way) => trashed.items.push((way, item)),
                    None => trashed.unread.push(json_of(&name, &item)),
                },
                Err(value) => trashed.unread.push(value),
            }
        }
        for key in ["in", "inx", "n", "x", "d", "at"] {
            map.remove(key);
        }
        trashed.place = os_text(&map, "loc", "locx").and_then(|place| InTrash::read(place.into()));
        if trashed.place.is_some() {
            map.remove("loc");
            map.remove("locx");
        }
        trashed.file = map.get("f").and_then(file_of);
        if trashed.file.is_some() {
            map.remove("f");
        }
        trashed.extra = map;
        self.here()?.trashed.push(Arc::new(trashed));
        Some(())
    }

    /// A line of a later version: it stays where it is, as it is.
    fn unknown(&mut self, line: &[u8]) -> Option<()> {
        let line = Arc::from(std::str::from_utf8(line).ok()?);
        match self.on {
            On::None => self.stickers.unknown.push(line),
            On::Disk(_) | On::Lost => self.here()?.unknown.push(line),
        }
        Some(())
    }

    /// An item and its name, or what was there when it has none. Unless its disk was `asked` what it is, it
    /// may be still to come to it.
    fn item(&mut self, mut said: Fields<'_>, asked: bool) -> Result<(OsString, Item), Value> {
        let text = |name: &Value| name.as_str().map(OsString::from);
        let name = said
            .take("n", text)
            .or_else(|| said.take("x", |name| os_of(name.as_str()?)));
        let Some(name) = name else {
            return Err(Value::Object(said.rest()));
        };
        let label = said.take("l", |label| Label::of_key(label.as_str()?));
        let tags = said.take("t", |tags| {
            let mut all: Vec<Tag> = Vec::with_capacity(tags.as_array()?.len());
            for tag in tags.as_array()? {
                match self.tags.read(tag.as_str()?) {
                    Some(tag) if !all.contains(&tag) => all.push(tag),
                    _ => {}
                }
            }
            Some(all)
        });
        let dir = said.take("d", Value::as_bool).unwrap_or_default();
        let file = said.take("f", file_of);
        let made = said.take("c", |made| time_of(made.as_i64()?));
        let new = said.take("new", Value::as_bool).unwrap_or_default();
        let sticker = Sticker {
            label,
            tags: tags.unwrap_or_default(),
        };
        let item = Item {
            sticker,
            dir,
            // It was looked at, also when nothing is known of it.
            proof: (asked || !new).then_some(Proof { file, made }),
            as_of: None,
            times: Times::default(),
            extra: said.rest(),
        };
        Ok((name, item))
    }
}

/// A line as it is read: its items apart from the rest, since there can be very many of them.
#[derive(Default)]
struct Line<'a> {
    fields: Map<String, Value>,
    /// Its items, when it has a list of them.
    items: Option<Vec<Fields<'a>>>,
    /// What of that list is no object.
    unread: Vec<Value>,
    trash: Option<Box<Line<'a>>>,
}

impl<'a> Line<'a> {
    /// `None` for what is no object of JSON.
    fn of(line: &'a [u8]) -> Option<Line<'a>> {
        // One whose items are of another kind, as a later version may write it, takes the longer way.
        serde_json::from_slice(line)
            .or_else(|_| serde_json::from_slice(line).map(Line::of_fields))
            .ok()
    }

    fn of_fields(mut fields: Map<String, Value>) -> Line<'a> {
        let mut line = Line::default();
        match fields.remove("items") {
            Some(Value::Array(items)) => {
                let mut read = Vec::new();
                for item in items {
                    match item {
                        Value::Object(item) => read.push(Fields(
                            item.into_iter()
                                .map(|(key, value)| (Cow::Owned(key), value))
                                .collect(),
                        )),
                        other => line.unread.push(other),
                    }
                }
                line.items = Some(read);
            }
            Some(other) => {
                fields.insert("items".to_owned(), other);
            }
            None => {}
        }
        if let Some(Value::Object(trash)) = fields.remove("trash") {
            line.trash = Some(Box::new(Line::of_fields(trash)));
        }
        line.fields = fields;
        line
    }
}

impl<'de> Deserialize<'de> for Line<'de> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Line<'de>, D::Error> {
        struct Reads;
        impl<'de> Visitor<'de> for Reads {
            type Value = Line<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a line")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Line<'de>, A::Error> {
                let mut line = Line::default();
                while let Some(Key(key)) = map.next_key()? {
                    match &*key {
                        "items" => line.items = Some(map.next_value()?),
                        "trash" => line.trash = Some(map.next_value()?),
                        _ => {
                            line.fields.insert(key.into_owned(), map.next_value()?);
                        }
                    }
                }
                Ok(line)
            }
        }
        from.deserialize_map(Reads)
    }
}

/// A key, which is not copied.
#[derive(Deserialize)]
struct Key<'a>(#[serde(borrow)] Cow<'a, str>);

/// An object with few keys as the list of them: a map for each item takes longer than all the rest.
struct Fields<'a>(Vec<(Cow<'a, str>, Value)>);

impl Fields<'_> {
    /// What `read` makes of the value at `key`, which is taken then. One that it cannot read stays, as a
    /// later version may have written it.
    fn take<T>(&mut self, key: &str, read: impl FnOnce(&Value) -> Option<T>) -> Option<T> {
        let at = self.0.iter().position(|(own, _)| own == key)?;
        let value = read(&self.0[at].1)?;
        self.0.swap_remove(at);
        Some(value)
    }

    /// What was not taken.
    fn rest(self) -> Map<String, Value> {
        let rest = self.0.into_iter();
        rest.map(|(key, value)| (key.into_owned(), value)).collect()
    }
}

impl<'de> Deserialize<'de> for Fields<'de> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Fields<'de>, D::Error> {
        struct Reads;
        impl<'de> Visitor<'de> for Reads {
            type Value = Fields<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an item")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields<'de>, A::Error> {
                // As many as an item has in this version.
                let mut fields = Vec::with_capacity(6);
                while let Some(Key(key)) = map.next_key()? {
                    fields.push((key, map.next_value()?));
                }
                Ok(Fields(fields))
            }
        }
        from.deserialize_map(Reads)
    }
}

/// The tags read so far: each text is made a tag once, and the first spelling of one is that of all.
#[derive(Default)]
struct Tags {
    by_text: HashMap<String, Option<Tag>>,
    all: BTreeSet<Tag>,
}

impl Tags {
    fn read(&mut self, text: &str) -> Option<Tag> {
        if let Some(tag) = self.by_text.get(text) {
            return tag.clone();
        }
        let tag = Tag::read(text).map(|tag| {
            let known = self.all.get(&tag).cloned();
            known.unwrap_or_else(|| {
                self.all.insert(tag.clone());
                tag
            })
        });
        self.by_text.insert(text.to_owned(), tag.clone());
        tag
    }
}

/// Whether the lost line `line` may have told of a disk: as it reads, or since a part of it is no text, which
/// may have been that. Where lines are missing (`all_there`), that part may also have been the end of this
/// line and the disk below it, whatever this one starts with.
fn may_hide_a_disk(line: &[u8], all_there: impl FnOnce() -> bool) -> bool {
    let text = String::from_utf8_lossy(line);
    let first = text.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let starts = |keys: &[&str]| keys.iter().any(|key| first.starts_with(key));
    // No name, way or tag reads as a key: a quote in one of them has a backslash before it.
    let has = |key: &str| {
        let mut found = text.match_indices(key);
        found.any(|(at, _)| text[at + key.len()..].trim_start().starts_with(':'))
    };
    if starts(&["disk", "root"]) || ["\"disk\"", "\"root\"", "\"rootx\""].into_iter().any(has) {
        return true;
    }
    let no_text = std::str::from_utf8(line).is_err() || text.chars().any(char::is_control);
    no_text && !(starts(&["format", "in", "trash"]) && all_there())
}

/// The name or way at `text`, or at `hex` when it is no text.
fn os_text(map: &Map<String, Value>, text: &str, hex: &str) -> Option<OsString> {
    match map.get(text) {
        Some(Value::String(text)) => Some(text.into()),
        Some(_) => None,
        None => os_of(map.get(hex)?.as_str()?),
    }
}

/// `text` as the way to something below a folder: names alone, or nothing.
fn way_of(text: &OsStr) -> Option<PathBuf> {
    let way = PathBuf::from(text);
    let names = way
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    names.then_some(way)
}

/// The number of a file, which is written in hexadecimal digits.
fn file_of(digits: &Value) -> Option<FileId> {
    u128::from_str_radix(digits.as_str()?, 16).ok().map(FileId)
}

fn time_of(nanos: i64) -> Option<SystemTime> {
    let apart = Duration::from_nanos(nanos.unsigned_abs());
    if nanos < 0 {
        UNIX_EPOCH.checked_sub(apart)
    } else {
        UNIX_EPOCH.checked_add(apart)
    }
}

/// `time` as the file has it; `None` for one before 1678 or after 2261, which no file is from.
fn nanos_of(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok(),
        Err(before) => i64::try_from(before.duration().as_nanos())
            .ok()
            .map(|nanos| -nanos),
    }
}

/// `name` in hexadecimal digits: its bytes, or its units of 16 bits on Windows.
#[cfg(not(windows))]
fn hex_of(name: &OsStr) -> String {
    use std::os::unix::ffi::OsStrExt as _;
    let mut hex = String::new();
    for byte in name.as_bytes() {
        // A text takes all that is written to it.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(windows)]
fn hex_of(name: &OsStr) -> String {
    use std::os::windows::ffi::OsStrExt as _;
    let mut hex = String::new();
    for unit in name.encode_wide() {
        // A text takes all that is written to it.
        let _ = write!(hex, "{unit:04x}");
    }
    hex
}

/// The name that [`hex_of`] wrote.
#[cfg(not(windows))]
fn os_of(hex: &str) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt as _;
    let units = units_of(hex, 2)?;
    let bytes: Option<Vec<u8>> = units
        .into_iter()
        .map(|unit| u8::try_from(unit).ok())
        .collect();
    bytes.map(OsString::from_vec)
}

#[cfg(windows)]
fn os_of(hex: &str) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt as _;
    units_of(hex, 4).map(|units| OsString::from_wide(&units))
}

/// The numbers of `digits` hexadecimal digits each that `hex` is made of.
fn units_of(hex: &str, digits: usize) -> Option<Vec<u16>> {
    let digit = |byte: &u8| char::from(*byte).to_digit(16);
    let mut units = Vec::with_capacity(hex.len() / digits);
    for unit in hex.as_bytes().chunks(digits) {
        if unit.len() != digits {
            return None;
        }
        let number = unit
            .iter()
            .try_fold(0, |number, byte| Some(number * 16 + digit(byte)?))?;
        units.push(u16::try_from(number).ok()?);
    }
    Some(units)
}

/// The text of the file for `stickers`.
pub(crate) fn to_text(stickers: &Stickers) -> String {
    let mut out = Lines::default();
    out.line(|line| {
        line.put("format", &FORMAT);
        let named = || stickers.names.iter().any(Option::is_some);
        if named() || !stickers.other_names.is_empty() {
            line.object("labels", |names| {
                for label in Label::ALL {
                    if let Some(name) = stickers.label_name(label) {
                        names.put(label.key(), name);
                    }
                }
                names.rest(&stickers.other_names, |key| {
                    Label::of_key(key).is_some_and(|label| stickers.label_name(label).is_some())
                });
            });
        }
        line.rest(&stickers.extra, |_| false);
    });
    out.raw(&stickers.unknown);
    let disks = stickers.disks.iter().filter(|disk| !disk.is_empty());
    for (number, disk) in (1_u64..).zip(disks) {
        out.line(|line| {
            if let Some(id) = &disk.id {
                line.put("disk", id);
            }
            if let Some(root) = disk.root.as_local() {
                line.os("root", "rootx", root.as_os_str());
            }
            line.put("no", &number);
            if disk.keeps_ids {
                line.put("ids", &true);
            }
            if disk.lost {
                line.put("lost", &true);
            }
            line.rest(&disk.extra, |_| false);
        });
        for (_, folder) in disk.folders.sorted() {
            out.line(|line| put_folder(line, folder, number, disk.id.is_some()));
        }
        for trashed in &disk.trashed {
            out.line(|line| {
                line.object("trash", |line| put_trashed(line, trashed));
                line.put("on", &number);
                line.rest(&trashed.beside, |_| false);
            });
        }
        out.raw(&disk.unknown);
    }
    let lines = out.count;
    out.line(|line| line.put("end", &lines));
    // All that was written is JSON, which is text.
    String::from_utf8(out.bytes).unwrap_or_default()
}

/// `folder`, of the disk `number`, which was `asked` what it is or not.
fn put_folder(line: &mut Object<'_>, folder: &Folder, number: u64, asked: bool) {
    line.os("in", "inx", folder.way.as_os_str());
    line.put("on", &number);
    let mut items: Vec<_> = folder.items.iter().collect();
    items.sort_unstable_by_key(|(name, _)| *name);
    line.list("items", |list| {
        for (name, item) in items {
            list.object(|line| put_item(line, name, item, asked));
        }
        for value in &folder.unread {
            list.put(value);
        }
    });
    line.rest(&folder.extra, |_| false);
}

fn put_trashed(line: &mut Object<'_>, trashed: &Trashed) {
    line.os("in", "inx", trashed.way.as_os_str());
    line.os("n", "x", &trashed.name);
    if trashed.dir {
        line.put("d", &true);
    }
    line.put("at", &trashed.at);
    if let Some(place) = &trashed.place {
        line.os("loc", "locx", place.way().as_os_str());
    }
    if let Some(FileId(file)) = trashed.file {
        line.put("f", &format!("{file:04x}"));
    }
    line.list("items", |list| {
        for (way, item) in &trashed.items {
            list.object(|line| put_item(line, way.as_os_str(), item, true));
        }
        for value in &trashed.unread {
            list.put(value);
        }
    });
    line.rest(&trashed.extra, |key| match key {
        "loc" | "locx" => trashed.place.is_some(),
        "f" => trashed.file.is_some(),
        _ => false,
    });
}

fn put_item(line: &mut Object<'_>, name: &OsStr, item: &Item, asked: bool) {
    let Item { sticker, dir, .. } = item;
    let new = !asked && item.proof.is_none();
    let proof = item.proof.unwrap_or_default();
    let made = proof.made.and_then(nanos_of);
    line.os("n", "x", name);
    if let Some(label) = sticker.label {
        line.put("l", label.key());
    }
    if !sticker.tags.is_empty() {
        line.list("t", |list| {
            for tag in &sticker.tags {
                list.put(tag.text());
            }
        });
    }
    if *dir {
        line.put("d", &true);
    }
    if let Some(FileId(file)) = proof.file {
        line.put("f", &format!("{file:04x}"));
    }
    if let Some(made) = made {
        line.put("c", &made);
    }
    if new {
        line.put("new", &true);
    }
    // What could not be read of these has another by now.
    line.rest(&item.extra, |key| match key {
        "l" => sticker.label.is_some(),
        "t" => !sticker.tags.is_empty(),
        "d" => *dir,
        "f" => proof.file.is_some(),
        "c" => made.is_some(),
        "new" => new,
        _ => false,
    });
}

/// The value of an item whose name cannot be used here, to be written back.
fn json_of(name: &OsStr, item: &Item) -> Value {
    let mut bytes = Vec::new();
    Object::of(&mut bytes, |line| put_item(line, name, item, false));
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// The lines of the file, one after the other. What is written of one goes out at once, in the order it is
/// told: a line has always the same one.
#[derive(Default)]
struct Lines {
    bytes: Vec<u8>,
    count: usize,
}

impl Lines {
    fn line(&mut self, put: impl FnOnce(&mut Object<'_>)) {
        Object::of(&mut self.bytes, put);
        self.bytes.push(b'\n');
        self.count += 1;
    }

    fn raw(&mut self, lines: &[Arc<str>]) {
        for line in lines {
            self.bytes.extend_from_slice(line.as_bytes());
            self.bytes.push(b'\n');
            self.count += 1;
        }
    }
}

/// Writes `value` as JSON.
fn put_json(bytes: &mut Vec<u8>, value: &(impl Serialize + ?Sized)) {
    // Neither a text, a number nor what was read of a file can fail to be written, nor memory to take it.
    let _ = serde_json::to_writer(bytes, value);
}

/// An object under way.
struct Object<'a> {
    bytes: &'a mut Vec<u8>,
    empty: bool,
}

impl Object<'_> {
    fn of(bytes: &mut Vec<u8>, put: impl FnOnce(&mut Object<'_>)) {
        bytes.push(b'{');
        let mut object = Object { bytes, empty: true };
        put(&mut object);
        object.bytes.push(b'}');
    }

    fn key(&mut self, key: &str) -> &mut Vec<u8> {
        if !std::mem::take(&mut self.empty) {
            self.bytes.push(b',');
        }
        put_json(self.bytes, key);
        self.bytes.push(b':');
        self.bytes
    }

    fn put(&mut self, key: &str, value: &(impl Serialize + ?Sized)) {
        put_json(self.key(key), value);
    }

    /// `text` at `key`, or at `hex` in hexadecimal digits when it is no text.
    fn os(&mut self, key: &str, hex: &str, text: &OsStr) {
        match text.to_str() {
            Some(text) => self.put(key, text),
            None => self.put(hex, &hex_of(text)),
        }
    }

    fn object(&mut self, key: &str, put: impl FnOnce(&mut Object<'_>)) {
        Object::of(self.key(key), put);
    }

    fn list(&mut self, key: &str, put: impl FnOnce(&mut List<'_>)) {
        let bytes = self.key(key);
        bytes.push(b'[');
        let mut list = List { bytes, empty: true };
        put(&mut list);
        list.bytes.push(b']');
    }

    /// What was not known of it, but for the keys that were `written`.
    fn rest(&mut self, extra: &Map<String, Value>, written: impl Fn(&str) -> bool) {
        for (key, value) in extra {
            if !written(key) {
                self.put(key, value);
            }
        }
    }
}

/// A list under way.
struct List<'a> {
    bytes: &'a mut Vec<u8>,
    empty: bool,
}

impl List<'_> {
    fn next(&mut self) -> &mut Vec<u8> {
        if !std::mem::take(&mut self.empty) {
            self.bytes.push(b',');
        }
        self.bytes
    }

    fn put(&mut self, value: &(impl Serialize + ?Sized)) {
        put_json(self.next(), value);
    }

    fn object(&mut self, put: impl FnOnce(&mut Object<'_>)) {
        Object::of(self.next(), put);
    }
}
