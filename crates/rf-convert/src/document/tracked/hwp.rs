//! Those of an HWP file. Its text is in records, each with a number for how deep it stands: those of a
//! paragraph, and deeper ones for what is in it. The letters of a paragraph are numbers of two bytes, among
//! them some for a table or a note; one record says which of the letters a change is about.

use rhwp::model::document::Document;
use rhwp::parser::record::Record;
use rhwp::parser::tags::{
    HWPTAG_CTRL_HEADER, HWPTAG_LIST_HEADER, HWPTAG_MEMO_LIST, HWPTAG_PARA_HEADER,
    HWPTAG_PARA_RANGE_TAG, HWPTAG_PARA_TEXT, HWPTAG_TRACK_CHANGE,
};
use rhwp::serializer::mini_cfb::build_cfb;

use super::{Gathered, Gone};
use crate::NotMade;

/// What a change is, in its record and in the upper byte of what names it.
const ADDED: u32 = 0x10;
const TAKEN_OUT: u32 = 0x11;
/// How large the record of a change is, and where in it is whether it is hidden.
const CHANGE: usize = 26;
const HIDDEN: usize = 22;
/// How many bytes say which letters a change is about: the first, the one behind the last, and its name.
const RANGE: usize = 12;
/// The end of a paragraph, which is a letter of it.
const END: u16 = 13;

/// The words of `document`, an HWP file, that are not in its text.
pub(in super::super) fn of(document: &Document) -> Result<Gathered, NotMade> {
    let changes = Changes::of(document);
    let mut gathered = Gathered::default();
    let mut shows_deleted = false;
    for section in &document.sections {
        let stream = section.raw_stream.as_deref().unwrap_or_default();
        // One that cannot be read has no text either.
        let records = Record::read_all(stream).unwrap_or_default();
        shows_deleted |= read(&records, &changes, &mut gathered);
    }
    if shows_deleted {
        gathered.without = Some(without(document, &changes)?);
    }
    Ok(gathered)
}

/// What the document says of its changes, by their numbers from 1: what each is, and whether it is hidden.
struct Changes(Vec<(u32, bool)>);

impl Changes {
    fn of(document: &Document) -> Changes {
        let records = document.doc_info.extra_records.iter();
        let records = records.filter(|record| record.tag_id == HWPTAG_TRACK_CHANGE);
        let change = |data: &[u8]| (word(data, 0), word(data, HIDDEN) == 1);
        Changes(records.map(|record| change(&record.data)).collect())
    }

    /// Whether what `name` names is not shown.
    fn hides(&self, name: u32) -> bool {
        let number = (name & 0x00ff_ffff) as usize;
        let change = number.checked_sub(1).and_then(|at| self.0.get(at));
        change.is_some_and(|(kind, is_hidden)| *kind == name >> 24 && *is_hidden)
    }

    /// Why what `name` names is not in the text; `None` when it is.
    fn gone(&self, name: u32) -> Option<Gone> {
        match name >> 24 {
            TAKEN_OUT => Some(Gone::Deleted),
            ADDED if self.hides(name) => Some(Gone::Unseen),
            _ => None,
        }
    }
}

/// The number in `data` at `at`; 0 when it ends before.
fn word(data: &[u8], at: usize) -> u32 {
    let word = data.get(at..).and_then(|data| data.first_chunk::<4>());
    word.map_or(0, |word| u32::from_le_bytes(*word))
}

/// A paragraph that is being read.
struct Paragraph {
    level: u16,
    units: Vec<u16>,
    /// Why each of them is not in the text.
    gone: Vec<Option<Gone>>,
    /// Why all that is in the paragraph is not.
    whole: Option<Gone>,
    /// Whether its letters are kept already, which come before what is in it.
    is_kept: bool,
    /// How far what is in it was found among its letters, and why the last of that is not in the text.
    at: usize,
    inside: Option<Gone>,
}

impl Paragraph {
    /// Keeps those of its letters that are not in the text.
    fn keep(&mut self, gathered: &mut Gathered) {
        if std::mem::replace(&mut self.is_kept, true) {
            return;
        }
        let mut at = 0;
        let mut kept: Vec<u16> = Vec::new();
        let mut last = None;
        while let Some(unit) = self.units.get(at) {
            let gone = self.gone[at];
            if gone != last {
                put(&kept, last, gathered);
                kept.clear();
                if gone.is_none() {
                    gathered.end_line();
                }
                last = gone;
            }
            match unit {
                9 => kept.push(u16::from(b'\t')),
                10 => kept.push(u16::from(b'\n')),
                0..32 => {}
                _ => kept.extend(&self.units[at..][..width(&self.units, at)]),
            }
            at += width(&self.units, at);
        }
        put(&kept, last, gathered);
        gathered.end_line();
    }

    /// Finds the next that is in it among its letters.
    fn next_inside(&mut self) {
        self.inside = self.whole;
        while let Some(unit) = self.units.get(self.at) {
            let at = self.at;
            self.at += width(&self.units, at);
            if is_inside(*unit) {
                self.inside = self.gone[at];
                return;
            }
        }
    }
}

fn put(units: &[u16], gone: Option<Gone>, gathered: &mut Gathered) {
    if let Some(gone) = gone {
        let text = String::from_utf16_lossy(units);
        gathered.of(gone).push_str(&text);
    }
}

/// How many places that takes which stands `at` one of `units`: a letter one or two, and what is none one or
/// eight.
fn width(units: &[u16], at: usize) -> usize {
    match units[at] {
        1..=9 | 11 | 12 | 14..=23 => 8,
        0xd800..0xdc00 if matches!(units.get(at + 1), Some(0xdc00..0xe000)) => 2,
        _ => 1,
    }
}

/// Whether `unit` stands for something that has records of its own.
fn is_inside(unit: u16) -> bool {
    matches!(unit, 1..=3 | 11 | 12 | 14..=18 | 21..=23)
}

fn units_of(data: &[u8]) -> Vec<u16> {
    let (pairs, _) = data.as_chunks::<2>();
    pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect()
}

/// Keeps those words of a section with these `records` that are not in the text, and tells whether the
/// document shows some that were taken out.
fn read(records: &[Record], changes: &Changes, gathered: &mut Gathered) -> bool {
    let mut shows_deleted = false;
    // The paragraphs that stand in each other.
    let mut open: Vec<Paragraph> = Vec::new();
    for record in records {
        while let Some(mut ended) = open.pop_if(|paragraph| paragraph.level >= record.level) {
            ended.keep(gathered);
        }
        let outer = open.last_mut();
        if record.tag_id == HWPTAG_PARA_HEADER {
            let whole = outer.and_then(|outer| outer.inside);
            open.push(Paragraph {
                level: record.level,
                units: Vec::new(),
                gone: Vec::new(),
                whole,
                is_kept: false,
                at: 0,
                inside: whole,
            });
            continue;
        }
        let Some(paragraph) = outer.filter(|outer| outer.level + 1 == record.level) else {
            continue;
        };
        match record.tag_id {
            HWPTAG_PARA_TEXT => {
                paragraph.units = units_of(&record.data);
                paragraph.gone = vec![paragraph.whole; paragraph.units.len()];
            }
            HWPTAG_PARA_RANGE_TAG => {
                for range in record.data.as_chunks::<RANGE>().0 {
                    let name = word(range, 8);
                    let Some(gone) = changes.gone(name) else {
                        continue;
                    };
                    shows_deleted |= gone == Gone::Deleted && !changes.hides(name);
                    let (begin, end) = places(range, &paragraph.units);
                    for place in &mut paragraph.gone[begin..end] {
                        // What was added and then taken out was taken out.
                        if *place != Some(Gone::Deleted) {
                            *place = Some(gone);
                        }
                    }
                }
            }
            HWPTAG_CTRL_HEADER => {
                paragraph.keep(gathered);
                paragraph.next_inside();
            }
            // What stands behind the last paragraph is in none.
            HWPTAG_LIST_HEADER | HWPTAG_MEMO_LIST => paragraph.inside = None,
            _ => {}
        }
    }
    for mut paragraph in open.into_iter().rev() {
        paragraph.keep(gathered);
    }
    shows_deleted
}

/// The places among `units` that `range` names, which are never a part of what takes several.
fn places(range: &[u8], units: &[u16]) -> (usize, usize) {
    let (first, last) = (word(range, 0) as usize, word(range, 4) as usize);
    let (mut begin, mut end) = (units.len(), 0);
    let mut at = 0;
    while at < units.len() {
        let next = at + width(units, at);
        if at < last && next > first {
            begin = begin.min(at);
            end = next.min(units.len());
        }
        at = next;
    }
    (begin.min(end), end)
}

/// The HWP file `document` as one that says of everything that was taken out that it is not shown. It has
/// its text, and how that looks, but no pictures.
fn without(document: &Document, changes: &Changes) -> Result<Vec<u8>, NotMade> {
    let info = document.doc_info.raw_stream.as_deref();
    let about = document.header.raw_data.as_deref();
    let (Some(info), Some(about)) = (info, about.filter(|about| about.len() >= 48)) else {
        return Err(NotMade::Broken);
    };
    // Nothing in it is packed, or locked in one of two ways.
    let mut about = about.to_vec();
    about[36] &= !0b111;
    about[44..48].fill(0);
    // All that was taken out is one more change, which is hidden.
    let mut change = vec![0; CHANGE];
    change[..4].copy_from_slice(&TAKEN_OUT.to_le_bytes());
    change[HIDDEN] = 1;
    // One after the other, without what may stand behind them: that would be read together with the new one.
    let records = Record::read_all(info).map_err(|_| NotMade::Broken)?;
    let mut info = Vec::new();
    for record in records {
        write(&mut info, record.tag_id, record.level, &record.data);
    }
    write(&mut info, HWPTAG_TRACK_CHANGE, 1, &change);
    let number = u32::try_from(changes.0.len() + 1).unwrap_or(u32::MAX);
    let name = TAKEN_OUT << 24 | number & 0x00ff_ffff;

    let mut parts = vec![
        ("/FileHeader".to_owned(), about),
        ("/DocInfo".to_owned(), info),
    ];
    for (index, section) in document.sections.iter().enumerate() {
        let stream = section.raw_stream.as_deref().unwrap_or_default();
        let records = Record::read_all(stream);
        let stream = records.map_or_else(|_| stream.to_vec(), |records| renamed(records, name));
        parts.push((format!("/BodyText/Section{index}"), stream));
    }
    // By these `rhwp` tells which program wrote the file, and how that lays out its pages.
    parts.extend(document.extra_streams.iter().cloned());
    let parts: Vec<(&str, &[u8])> = parts
        .iter()
        .map(|(path, data)| (path.as_str(), data.as_slice()))
        .collect();
    build_cfb(&parts).map_err(|_| NotMade::Broken)
}

/// A section with these `records`, in which all that was taken out is what `name` names.
fn renamed(records: Vec<Record>, name: u32) -> Vec<u8> {
    let mut stream = Vec::new();
    let mut units = Vec::new();
    for mut record in records {
        match record.tag_id {
            // One without letters has an end.
            HWPTAG_PARA_HEADER => units = vec![END],
            HWPTAG_PARA_TEXT => units = units_of(&record.data),
            HWPTAG_PARA_RANGE_TAG => {
                for range in record.data.as_chunks_mut::<RANGE>().0 {
                    if word(range, 8) >> 24 != TAKEN_OUT {
                        continue;
                    }
                    let (begin, end) = places(range, &units);
                    let begin = u32::try_from(begin).unwrap_or(u32::MAX);
                    let end = u32::try_from(end).unwrap_or(u32::MAX);
                    for (at, word) in [begin, end, name].into_iter().enumerate() {
                        range[at * 4..][..4].copy_from_slice(&word.to_le_bytes());
                    }
                }
            }
            _ => {}
        }
        write(&mut stream, record.tag_id, record.level, &record.data);
    }
    stream
}

/// Adds a record to `stream`.
fn write(stream: &mut Vec<u8>, tag: u16, level: u16, data: &[u8]) {
    /// From here on the size is a number of its own.
    const LONG: u32 = 0xfff;
    let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let head = u32::from(tag) | u32::from(level) << 10 | size.min(LONG) << 20;
    stream.extend(head.to_le_bytes());
    if size >= LONG {
        stream.extend(size.to_le_bytes());
    }
    stream.extend(data);
}
