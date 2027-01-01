//! What the files of office programs have beside what they show first: what is above and below it, what
//! people said to it, and what nobody sees.

use std::collections::{BTreeSet, HashMap};

use quick_xml::events::Event;
use rf_vfs::CancelToken;

use super::office::{Aside, Drawn, Leaves, Look, drawn, of_kind, written};
use super::{Gathered, Part, Place, flow::Flow};
use crate::NotMade;
use crate::parts::{HELD, Link, Parts, Reader, add, said, said_as};
use crate::whole::going;

/// The endings of pictures. One of lines has another of dots beside it, for programs of old.
const PICTURES: [&str; 13] = [
    "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "emf", "wmf", "webp", "wdp", "heic", "ico",
];
/// How many events are read between two looks whether the file is still wanted.
const OFTEN: usize = 4096;

/// Takes what became of a part that stands beside the text: when it cannot be read, that is told, and the
/// text is there all the same.
pub(super) fn beside(read: Result<(), NotMade>, gathered: &mut Gathered) -> Result<(), NotMade> {
    match read {
        Ok(()) => Ok(()),
        Err(why @ NotMade::Cancelled) => Err(why),
        Err(_) => {
            gathered.not_read(Part::HeadsAndNotes);
            Ok(())
        }
    }
}

/// Keeps what is at the top and the foot of the pages of a Word document, its notes, and what people said
/// to it.
pub(super) fn of_word(
    parts: &mut Parts<'_>,
    links: &HashMap<String, Link>,
    look: &Look,
    aside: &mut Aside,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    for (kinds, place) in [
        (&["header", "footer"][..], Place::HeadFoot),
        (&["footnotes", "endnotes"], Place::HeadFoot),
        (&["comments"], Place::Comment),
    ] {
        for part in of_kind(links, kinds) {
            let most = gathered.left();
            let read = parts
                .reader(part)
                .and_then(|mut reader| written(&mut reader, look, aside, most, cancel));
            let read = read.map(|flow| _ = gathered.put_flow(place.clone(), false, flow));
            beside(read, gathered)?;
        }
    }
    if !of_kind(links, &["aFChunk"]).is_empty() {
        gathered.not_read(Part::Embedded);
    }
    Ok(())
}

/// Keeps what is on all slides of some of `layouts`, and what people said in `comments`.
pub(super) fn of_slides(
    parts: &mut Parts<'_>,
    layouts: &BTreeSet<String>,
    comments: &BTreeSet<String>,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut masters = BTreeSet::new();
    for layout in layouts {
        let links = links(parts, layout, gathered);
        masters.extend(
            of_kind(&links, &["slideMaster"])
                .into_iter()
                .map(str::to_owned),
        );
    }
    for part in masters.iter().chain(layouts) {
        let mut words = Drawn::new(gathered.left());
        let read = parts
            .reader(part)
            .and_then(|mut reader| drawn(&mut reader, Leaves::Places, &mut words, cancel));
        words.put(&Place::HeadFoot, false, gathered);
        beside(read, gathered)?;
    }
    for part in comments {
        let read = comment(parts, part, gathered, cancel);
        beside(read, gathered)?;
    }
    Ok(())
}

/// Keeps what people said in `part`, which is of a deck or of a sheet.
pub(super) fn comment(
    parts: &mut Parts<'_>,
    part: &str,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut words = Flow::new(gathered.left());
    // Of a sheet, the words are in parts within the text.
    let told: &[&[u8]] = &[b"t", b"text"];
    let ends: &[&[u8]] = &[b"text", b"p", b"cm", b"comment", b"threadedComment"];
    let read = words_in(&mut parts.reader(part)?, told, ends, &mut words, cancel);
    gathered.put_flow(Place::Comment, false, words);
    read
}

/// Adds to `words` what is written right in the elements `told`, a line for each of `ends`.
fn words_in(
    reader: &mut Reader<'_>,
    told: &[&[u8]],
    ends: &[&[u8]],
    words: &mut Flow,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut held = Vec::new();
    let mut text = String::new();
    let mut count = 0_usize;
    // Whether each of the elements around is one of them.
    let mut around = Vec::new();
    loop {
        count += 1;
        if count.is_multiple_of(OFTEN) {
            going(cancel)?;
        }
        match &reader.next(&mut held)? {
            Event::Start(tag) => around.push(told.contains(&tag.local_name().as_ref())),
            Event::End(tag) => {
                around.pop();
                if ends.contains(&tag.local_name().as_ref()) {
                    words.end_line();
                }
            }
            Event::Eof => return Ok(()),
            event if around.last() == Some(&true) => {
                text.clear();
                add(&mut text, event);
                // Between elements stands only how the file is laid out.
                if !text.trim().is_empty() || around.len() > 3 {
                    words.add(&text);
                }
            }
            _ => {}
        }
        if words.is_cut() {
            return Ok(());
        }
    }
}

/// Keeps what the pivot tables of a workbook remember of the cells that they were made of: those may be
/// gone, or in another file.
pub(super) fn of_pivots(
    parts: &mut Parts<'_>,
    links: &HashMap<String, Link>,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    for part in of_kind(links, &["pivotCacheDefinition"]) {
        let own = self::links(parts, part, gathered);
        let records = of_kind(&own, &["pivotCacheRecords"]);
        for part in [part].into_iter().chain(records) {
            let mut words = Flow::new(gathered.left());
            let read = parts
                .reader(part)
                .and_then(|mut reader| remembered(&mut reader, &mut words, cancel));
            gathered.put_flow(Place::HiddenText, true, words);
            beside(read, gathered)?;
        }
    }
    Ok(())
}

/// Adds the values that `reader` has: one under the other for each column, and side by side for each row
/// of those that are not among them.
fn remembered(
    reader: &mut Reader<'_>,
    words: &mut Flow,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut held = Vec::new();
    let mut is_row = false;
    let mut count = 0_usize;
    loop {
        count += 1;
        if count.is_multiple_of(OFTEN) {
            going(cancel)?;
        }
        match &reader.next(&mut held)? {
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                b"r" => is_row = true,
                b"cacheField" => {
                    words.end_line();
                    words.add(&said(tag, "name").unwrap_or_default());
                    words.end_line();
                }
                b"s" | b"n" | b"d" | b"e" | b"b" => {
                    if let Some(value) = said(tag, "v") {
                        words.add(&value);
                        words.add(if is_row { "\t" } else { "\n" });
                    }
                }
                _ => {}
            },
            Event::End(tag) if tag.local_name().as_ref() == b"r" => words.end_line(),
            Event::Eof => return Ok(()),
            _ => {}
        }
        if words.is_cut() {
            return Ok(());
        }
    }
}

/// Keeps what a file says of itself, and tells what it has that is not read.
pub(super) fn of_file(
    parts: &mut Parts<'_>,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let names: Vec<String> = parts.names().collect();
    let mut pictures = 0;
    for name in &names {
        let (folder, file) = name.rsplit_once('/').unwrap_or_default();
        if folder.ends_with("/embeddings") {
            gathered.not_read(Part::Embedded);
        } else if folder.ends_with("/charts") && file.starts_with("chart") {
            gathered.not_read(Part::Chart);
        } else if folder == "xl/externallinks" {
            gathered.not_read(Part::LinkedCells);
        } else if folder.ends_with("/media") {
            let end = file.rsplit_once('.').unwrap_or_default().1;
            pictures += usize::from(PICTURES.contains(&end));
        }
    }
    gathered.add_pictures(pictures);

    let links = links(parts, "", gathered);
    let mut words = Flow::new(gathered.left());
    let kinds = [
        "core-properties",
        "extended-properties",
        "custom-properties",
    ];
    for part in of_kind(&links, &kinds) {
        let read = match parts.reader_up_to(part, HELD) {
            Ok(Some(mut reader)) => properties(&mut reader, &mut words, cancel),
            Ok(None) => Ok(()),
            Err(why) => Err(why),
        };
        beside(read, gathered)?;
    }
    gathered.put_flow(Place::Properties, true, words);
    Ok(())
}

/// Adds what `reader` says of a file: who made it, and the like. What somebody added has a name of its
/// own, and stands beside that.
fn properties(
    reader: &mut Reader<'_>,
    words: &mut Flow,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    const TOLD: [&[u8]; 11] = [
        b"creator",
        b"lastModifiedBy",
        b"title",
        b"subject",
        b"description",
        b"keywords",
        b"category",
        b"contentStatus",
        b"Company",
        b"Manager",
        b"HyperlinkBase",
    ];
    going(cancel)?;
    let mut held = Vec::new();
    let mut text = String::new();
    let (mut is_told, mut is_own) = (false, false);
    loop {
        match &reader.next(&mut held)? {
            Event::Start(tag) => {
                let name = tag.local_name();
                if name.as_ref() == b"property" {
                    is_own = true;
                    words.add(&said_as(tag, "name").unwrap_or_default());
                    words.add("\t");
                }
                is_told = is_own || TOLD.contains(&name.as_ref());
            }
            Event::End(tag) => {
                let is_end = tag.local_name().as_ref() == b"property";
                is_own &= !is_end;
                if is_end || is_told {
                    words.end_line();
                }
                is_told = is_own;
            }
            Event::Eof => return Ok(()),
            event if is_told => {
                text.clear();
                add(&mut text, event);
                words.add(&text);
            }
            _ => {}
        }
        if words.is_cut() {
            return Ok(());
        }
    }
}

/// The words of what a sheet prints at the top or the foot of its pages, without what says how they look.
pub(super) fn head(text: &str) -> String {
    let mut words = String::new();
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '&' {
            words.push(letter);
            continue;
        }
        match letters.next() {
            Some('&') => words.push('&'),
            // The left, the middle and the right of it.
            Some('L' | 'C' | 'R') if !words.is_empty() && !words.ends_with('\n') => {
                words.push('\n');
            }
            Some('"') => _ = letters.by_ref().find(|letter| *letter == '"'),
            Some('K') => letters.by_ref().take(6).for_each(drop),
            Some(digit) if digit.is_ascii_digit() => {
                while letters.next_if(char::is_ascii_digit).is_some() {}
            }
            _ => {}
        }
    }
    let lines = words.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.collect::<Vec<&str>>().join("\n")
}

/// Where the part `of` leads to. When that cannot be read, what stands there is not read, and that is told.
pub(super) fn links(
    parts: &mut Parts<'_>,
    of: &str,
    gathered: &mut Gathered,
) -> HashMap<String, Link> {
    parts.links(of).unwrap_or_else(|_| {
        gathered.not_read(Part::HeadsAndNotes);
        HashMap::new()
    })
}
