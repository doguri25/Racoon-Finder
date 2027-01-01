//! What is found in documents, and where.

mod decks;
mod hangul;
mod hostile;
mod letters;
mod pages;
mod sheets;
mod words;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;

use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::*;
use crate::document::files;

/// What is written in the file `bytes`, page by page.
fn read(bytes: &[u8]) -> DocumentText {
    asked(bytes, true).unwrap_or_else(|why| panic!("no text: {why:?}"))
}

fn asked(bytes: &[u8], pages: bool) -> Result<DocumentText, NoText> {
    of_document(bytes.to_vec(), pages, MOST_LETTERS, &CancelToken::new())
}

fn refused(bytes: &[u8]) -> NoText {
    asked(bytes, true).expect_err("no text")
}

/// The pieces of `text` as short as they can be written down.
fn all(text: &DocumentText) -> Vec<(Place, bool, &str)> {
    let pieces = text.pieces.iter();
    pieces
        .map(|piece| (piece.place.clone(), piece.is_hidden, &*piece.text))
        .collect()
}

/// All that somebody sees in `text`.
fn seen(text: &DocumentText) -> String {
    let pieces: Vec<&str> = text.seen().map(|piece| &*piece.text).collect();
    pieces.join("\n")
}

/// What stands at `place` in `text`.
fn at(text: &DocumentText, place: &Place) -> String {
    let pieces = text.pieces.iter().filter(|piece| piece.place == *place);
    let pieces: Vec<&str> = pieces.map(|piece| &*piece.text).collect();
    pieces.join("\n")
}

/// The zip `bytes` with each of its parts as `change` makes it, which is given its name and its text.
fn changed(bytes: &[u8], change: impl Fn(&str, String) -> String) -> Vec<u8> {
    let mut from = ZipArchive::new(Cursor::new(bytes)).expect("a zip");
    let mut to = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..from.len() {
        let mut part = from.by_index(index).expect("a part");
        let name = part.name().expect("its name").into_owned();
        let mut data = Vec::new();
        part.read_to_end(&mut data).expect("read");
        let data = match String::from_utf8(data) {
            Ok(text) => change(&name, text).into_bytes(),
            Err(data) => data.into_bytes(),
        };
        to.start_file(name, SimpleFileOptions::default())
            .expect("begun");
        to.write_all(&data).expect("written");
    }
    to.finish().expect("packed").into_inner()
}

/// A file of an office program in the making: its parts, and where each leads to.
struct Make {
    parts: Vec<(String, String)>,
    links: BTreeMap<String, String>,
}

impl Make {
    /// One whose document is the part `main`.
    fn new(main: &str) -> Make {
        let mut make = Make {
            parts: Vec::new(),
            links: BTreeMap::new(),
        };
        make.part("[Content_Types].xml", "<Types/>");
        make.link("", "officeDocument", main);
        make
    }

    fn part(&mut self, name: &str, text: &str) -> &mut Make {
        self.parts.push((name.to_owned(), text.to_owned()));
        self
    }

    /// Has the part `of` lead to the part `to`, which is a `kind`. The link is called as that part is.
    fn link(&mut self, of: &str, kind: &str, to: &str) -> &mut Make {
        let (folder, file) = of.rsplit_once('/').unwrap_or(("", of));
        let slash = if folder.is_empty() { "" } else { "/" };
        let links = format!("{folder}{slash}_rels/{file}.rels");
        let (links, id) = (self.links.entry(links).or_default(), id(to));
        let _ = write!(
            links,
            "<Relationship Id=\"{id}\" Type=\"http://a/relationships/{kind}\" Target=\"/{to}\"/>"
        );
        self
    }

    fn done(&self) -> Vec<u8> {
        let links = self.links.iter();
        let links = links.map(|(name, links)| {
            (
                name.clone(),
                format!("<Relationships>{links}</Relationships>"),
            )
        });
        let parts: Vec<(String, String)> = self.parts.iter().cloned().chain(links).collect();
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|(name, text)| (&**name, &**text))
            .collect();
        files::packed(&parts)
    }
}

/// What the link to the part `to` is called.
fn id(to: &str) -> String {
    to.replace('/', "_")
}

/// Says of `make` who made it, and the like.
fn sign(make: &mut Make) {
    make.link("", "metadata/core-properties", "docProps/core.xml")
        .part(
            "docProps/core.xml",
            "<cp:coreProperties><dc:creator>김하늘</dc:creator><dc:title>회비 명단</dc:title>\
             <cp:lastModifiedBy>박바다</cp:lastModifiedBy><cp:revision>77</cp:revision>\
             </cp:coreProperties>",
        )
        .link("", "extended-properties", "docProps/app.xml")
        .part(
            "docProps/app.xml",
            "<Properties><Application>Word 2016</Application><Company>한빛초</Company></Properties>",
        )
        .link("", "custom-properties", "docProps/custom.xml")
        .part(
            "docProps/custom.xml",
            "<Properties><property pid=\"2\" name=\"담당\"><vt:lpwstr>이솔</vt:lpwstr></property>\
             </Properties>",
        );
}

const SIGNED: &str = "김하늘\n회비 명단\n박바다\n담당\t이솔\n한빛초";

/// The lines of what `text` has as [`Place::Properties`], in the order of the alphabet.
fn signed(text: &DocumentText) -> Vec<String> {
    let mut lines: Vec<String> = at(text, &Place::Properties)
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

fn sorted(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines.sort();
    lines
}
