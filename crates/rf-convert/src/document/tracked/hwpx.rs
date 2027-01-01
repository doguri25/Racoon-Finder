//! Those of an HWPX file, a zip of XML parts. Marks among the letters say where a change begins and ends; a
//! list in another part says of each change what it is, and whether it is hidden.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write as _};

use quick_xml::events::{BytesEnd, BytesStart, Event};
use quick_xml::{Reader, Writer};
use rhwp::parser::hwpx::content::parse_content_hpf;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::{Gathered, Gone};
use crate::NotMade;
use crate::parts::{HELD, Parts, add, each, said_as};

/// Where the changes are listed, and where all parts are.
const LIST: &str = "contents/header.xml";
const PACKAGE: &str = "contents/content.hpf";

/// The words of the HWPX file in `bytes` that are not in its text.
pub(in super::super) fn of(bytes: &[u8]) -> Result<Gathered, NotMade> {
    let mut gathered = Gathered::default();
    let mut parts = Parts::of(bytes)?;
    let mut names: Vec<String> = parts.names().filter(|name| is_text(name)).collect();
    names.sort_by_key(|name| (name.len(), name.clone()));
    let mut marked = Vec::new();
    for name in names {
        let bytes = parts.bytes(&name)?;
        let text = String::from_utf8_lossy(&bytes);
        if text.contains("deleteBegin") || text.contains("insertBegin") {
            marked.push((name, text.into_owned()));
        }
    }
    if marked.is_empty() {
        return Ok(gathered);
    }
    let mut hidden = HashSet::new();
    if let Some(mut list) = parts.reader_up_to(LIST, HELD)? {
        each(&mut list, |tag| {
            let is_hidden = said_as(tag, "hide").is_some_and(|it| it == "1" || it == "true");
            if tag.local_name().as_ref() == b"trackChange"
                && is_hidden
                && said_as(tag, "type").is_some_and(|kind| kind == "Insert")
            {
                hidden.extend(said_as(tag, "id"));
            }
            Ok(())
        })?;
    }
    let mut changed = HashMap::new();
    for (name, text) in marked {
        let mut walk = Walk::new(&hidden, &mut gathered);
        walk.all(&text)?;
        changed.insert(name, walk.writer.into_inner());
    }
    gathered.without = Some(with(bytes, &changed)?);
    Ok(gathered)
}

/// The words of the sections of the HWPX file in `bytes` that stand behind the first `count`: 한글 reads no
/// more than the file says that there are. Tells too whether all of them could be read.
pub(in super::super) fn uncounted(bytes: &[u8], count: usize) -> Result<(String, bool), NotMade> {
    let mut parts = Parts::of(bytes)?;
    let sections = parts
        .names()
        .filter(|name| is_text(name) && name.starts_with("contents/section"));
    let mut sections: Vec<String> = sections.collect();
    if sections.len() <= count {
        return Ok((String::new(), true));
    }
    let package = parts.bytes(PACKAGE)?;
    let package = parse_content_hpf(&String::from_utf8_lossy(&package));
    let package = package.map_err(|_| NotMade::Broken)?;
    let read = package.section_files.iter().take(count);
    let read: HashSet<String> = read.map(|name| name.to_lowercase()).collect();
    sections.retain(|name| !read.contains(name));
    sections.sort_by_key(|name| (name.len(), name.clone()));
    let mut gathered = Gathered::default();
    let none = HashSet::new();
    let mut is_whole = true;
    for name in sections {
        let bytes = parts.bytes(&name)?;
        let mut walk = Walk::new(&none, &mut gathered);
        walk.dropped = Some((0, Gone::Unseen));
        is_whole &= walk.all(&String::from_utf8_lossy(&bytes)).is_ok();
    }
    Ok((gathered.unseen, is_whole))
}

/// Whether the part `name` may have text of the document in it.
fn is_text(name: &str) -> bool {
    name.starts_with("contents/") && name.as_bytes().ends_with(b".xml") && name != LIST
}

/// The file in `bytes`, with what the parts in `changed` hold instead of what they did.
fn with(bytes: &[u8], changed: &HashMap<String, Vec<u8>>) -> Result<Vec<u8>, NotMade> {
    let broken = |_| NotMade::Broken;
    let mut from = ZipArchive::new(Cursor::new(bytes)).map_err(broken)?;
    let mut to = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..from.len() {
        let part = from.by_index_raw(index).map_err(broken)?;
        let name = String::from_utf8_lossy(part.name_raw()).into_owned();
        if let Some(text) = changed.get(&name.to_lowercase()) {
            drop(part);
            to.start_file(name, SimpleFileOptions::default())
                .map_err(broken)?;
            to.write_all(text)?;
        } else {
            to.raw_copy_file(part).map_err(broken)?;
        }
    }
    Ok(to.finish().map_err(broken)?.into_inner())
}

/// Some paragraphs that stand one after the other: those of a section, of a cell, of a note.
#[derive(Default)]
struct List {
    /// The changes that have begun and not ended, by what their marks call them.
    open: Vec<(Option<String>, Gone)>,
    /// Whether the end of the paragraph was taken out, though the change ends before it.
    is_end_gone: bool,
    /// Something of the paragraph is gone, so that its lines are none any more.
    is_changed: bool,
    /// The end of the last paragraph, when that is gone: what the next one holds goes on in it.
    held: Option<BytesEnd<'static>>,
}

impl List {
    fn gone(&self) -> Option<Gone> {
        let mut all = self.open.iter().map(|(_, gone)| *gone);
        let first = all.next()?;
        // What was added and then taken out was taken out.
        let is_deleted = first == Gone::Deleted || all.any(|gone| gone == Gone::Deleted);
        Some(if is_deleted { Gone::Deleted } else { first })
    }
}

/// A part that is read, and written again without what is gone.
struct Walk<'a> {
    /// The numbers of the changes that added something and are hidden.
    hidden: &'a HashSet<String>,
    gathered: &'a mut Gathered,
    writer: Writer<Vec<u8>>,
    lists: Vec<List>,
    /// How many tags are open.
    depth: usize,
    /// The element that is left out as a whole, by its depth, and why.
    dropped: Option<(usize, Gone)>,
    in_words: bool,
}

impl<'a> Walk<'a> {
    fn new(hidden: &'a HashSet<String>, gathered: &'a mut Gathered) -> Walk<'a> {
        Walk {
            hidden,
            gathered,
            writer: Writer::new(Vec::new()),
            lists: vec![List::default()],
            depth: 0,
            dropped: None,
            in_words: false,
        }
    }

    /// Takes all of `text`. It fails when something in it is wrong, or its end is missing: what is written
    /// of it then has the words before that, and would be taken for all of them.
    fn all(&mut self, text: &str) -> Result<(), NotMade> {
        let mut reader = Reader::from_str(text);
        reader.config_mut().allow_dangling_amp = true;
        loop {
            let event = reader.read_event().map_err(|_| NotMade::Broken)?;
            let is_kept = match &event {
                Event::Start(tag) => self.begin(tag, false),
                Event::Empty(tag) => self.begin(tag, true),
                Event::End(tag) => self.end(tag),
                Event::Eof => break,
                event => self.words(event),
            };
            if is_kept {
                self.writer.write_event(event)?;
            }
        }
        self.gathered.end_line();
        if self.depth == 0 {
            Ok(())
        } else {
            Err(NotMade::Broken)
        }
    }

    fn list(&mut self) -> &mut List {
        if self.lists.is_empty() {
            self.lists.push(List::default());
        }
        let last = self.lists.len() - 1;
        &mut self.lists[last]
    }

    /// Takes `tag`, which begins an element, or is all of it. Tells whether it is to be written.
    fn begin(&mut self, tag: &BytesStart<'_>, is_empty: bool) -> bool {
        self.depth += usize::from(!is_empty);
        let depth = self.depth;
        let name = tag.local_name();
        let name = name.as_ref();
        if let Some((_, gone)) = self.dropped {
            self.in_words |= name == b"t" && !is_empty;
            self.blank(name, gone);
            return false;
        }
        let gone = self.list().gone();
        let why = match name {
            b"insertBegin" | b"deleteBegin" | b"insertEnd" | b"deleteEnd" => {
                self.mark(name, tag);
                gone.unwrap_or(Gone::Deleted)
            }
            b"p" => return self.paragraph(is_empty),
            b"linesegarray" if self.list().is_changed => gone.unwrap_or(Gone::Deleted),
            b"run" | b"t" => {
                self.in_words |= name == b"t" && !is_empty;
                return true;
            }
            _ => {
                let Some(gone) = gone else {
                    self.release();
                    if name == b"subList" && !is_empty {
                        self.lists.push(List::default());
                    }
                    return true;
                };
                self.blank(name, gone);
                gone
            }
        };
        if !is_empty {
            self.dropped = Some((depth, why));
        }
        false
    }

    /// Takes the begin of a paragraph, or all of one without anything in it.
    fn paragraph(&mut self, is_empty: bool) -> bool {
        let list = self.list();
        let gone = list.gone();
        let goes_on = list.held.is_some();
        list.is_changed = goes_on || gone.is_some();
        list.is_end_gone = false;
        if goes_on && !is_empty {
            list.held = None;
        } else if goes_on && gone.is_none() {
            self.release();
        }
        !goes_on
    }

    /// Takes the mark `name` of a change.
    fn mark(&mut self, name: &[u8], tag: &BytesStart<'_>) {
        let number = said_as(tag, "TcId");
        let id = said_as(tag, "Id");
        let gone = if name.starts_with(b"delete") {
            Gone::Deleted
        } else {
            Gone::Unseen
        };
        let is_gone =
            gone == Gone::Deleted || number.is_some_and(|number| self.hidden.contains(&number));
        let list = self.list();
        if name.ends_with(b"Begin") {
            if is_gone {
                list.open.push((id, gone));
                list.is_changed = true;
            }
            return;
        }
        let open = list
            .open
            .iter()
            .position(|(other, why)| *why == gone && *other == id);
        if let Some(open) = open {
            list.open.remove(open);
            let end = said_as(tag, "paraend");
            list.is_end_gone |= end.is_some_and(|it| it == "1" || it == "true");
        }
    }

    /// Takes the end of an element, and tells whether it is to be written.
    fn end(&mut self, tag: &BytesEnd<'_>) -> bool {
        let depth = self.depth;
        self.depth = depth.saturating_sub(1);
        let name = tag.local_name();
        let name = name.as_ref();
        if let Some((outer, _)) = self.dropped {
            match name {
                b"t" => self.in_words = false,
                b"p" => self.gathered.end_line(),
                _ => {}
            }
            if outer == depth {
                self.dropped = None;
            }
            return false;
        }
        match name {
            b"t" => self.in_words = false,
            b"p" => {
                self.gathered.end_line();
                let list = self.list();
                if list.is_end_gone || !list.open.is_empty() {
                    list.held = Some(tag.clone().into_owned());
                    return false;
                }
            }
            b"run" => {}
            _ => {
                self.release();
                if name == b"subList" {
                    self.lists.pop();
                }
            }
        }
        true
    }

    /// Ends the last paragraph after all: no other one comes behind it.
    fn release(&mut self) {
        if let Some(end) = self.list().held.take() {
            // What writes into memory does not fail.
            _ = self.writer.write_event(Event::End(end));
        }
    }

    /// Takes what is between the tags, and tells whether it is to be written.
    fn words(&mut self, event: &Event<'_>) -> bool {
        let gone = match self.dropped {
            Some((_, gone)) => Some(gone),
            None => self.list().gone(),
        };
        match gone {
            Some(gone) if self.in_words => {
                add(self.gathered.of(gone), event);
                false
            }
            Some(_) => self.dropped.is_none() && self.list().held.is_none(),
            None => {
                if self.in_words {
                    self.gathered.end_line();
                }
                true
            }
        }
    }

    /// Takes the element `name`, when it is one of those that stand for a blank.
    fn blank(&mut self, name: &[u8], gone: Gone) {
        let blank = match name {
            b"tab" => '\t',
            b"lineBreak" => '\n',
            b"nbSpace" | b"fwSpace" => ' ',
            _ => return,
        };
        self.gathered.of(gone).push(blank);
    }
}
