//! DOCX, PPTX and XLSX files, which `office2pdf` lays out anew.
//!
//! They are ZIP files, and a small one can hold any amount. So all of it is unpacked once, to nowhere,
//! before it is read ([`look`]).

use std::io::{self, Cursor, Read as _};
use std::sync::Arc;
use std::thread;

use office2pdf::config::{ConvertOptions, Format};
use office2pdf::error::ConvertWarning;
use quick_xml::events::Event;
use rf_preview::guarded;
use rf_vfs::CancelToken;
use zip::ZipArchive;

use super::Drawn;
use super::fonts::{self, HANGUL};
use crate::parts::{Parts, each, said, said_as};
use crate::whole::going;
use crate::{NotMade, table};

/// How a file begins that holds others the way the older ones of these programs do.
const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
/// How many files one may hold, how large they are together, and how large one that says what is where:
/// that one takes many times its size once it is read.
const MOST_FILES: usize = 20_000;
const MOST_BYTES: u64 = 512 * 1024 * 1024;
const LARGEST_XML: u64 = 128 * 1024 * 1024;

/// The stack it is laid out on: what is inside something else goes some calls deeper each. Only what is
/// used of it takes memory.
const STACK: usize = 256 * 1024 * 1024;

/// What the library puts in the place of a chart, of a diagram, and of what is above and below the text
/// on every other page. For a font that is not there it names another one.
const OTHERWISE: [&str; 3] = [
    "data table",
    "text list",
    "the section's default header/footer",
];

pub(super) fn to_pdf(
    bytes: &[u8],
    cancel: &CancelToken,
    tell: &mut dyn FnMut(f32),
) -> Result<Drawn, NotMade> {
    if bytes.starts_with(OLE) {
        return Err(if is_locked(bytes) {
            NotMade::Locked
        } else {
            NotMade::Broken
        });
    }
    let found = guarded(|| look(bytes, cancel)).unwrap_or(Err(NotMade::Broken))?;
    let hides_some = match found.format {
        Format::Xlsx => table::hides_some(bytes, cancel)?,
        _ => false,
    };
    let slides = match found.format {
        Format::Pptx => Some(slides_of(bytes, cancel)?),
        _ => None,
    };
    // It would draw an empty box for each letter, and say that it went well.
    if found.needs_hangul && fonts::that_have(HANGUL).is_none() {
        return Err(NotMade::NoFont);
    }
    tell(0.1);
    let format = found.format;
    let work = move || office2pdf::convert_bytes(bytes, format, &ConvertOptions::default());
    let made = thread::scope(|scope| {
        let large = thread::Builder::new().stack_size(STACK);
        let runs = large.spawn_scoped(scope, move || guarded(work));
        let runs = runs.map_err(NotMade::from)?;
        // The reason of an error is for those who write the library.
        let made = runs.join().ok().flatten().and_then(Result::ok);
        made.ok_or(NotMade::Broken)
    })?;
    tell(0.9);
    let is_partial = hides_some || made.warnings.iter().any(is_loss);
    let Some(slides) = slides else {
        let pdf = made.pdf;
        return Ok(Drawn { pdf, is_partial });
    };
    // It leaves out a slide that it cannot read, and says so only there.
    let pdf = Arc::new(made.pdf);
    let pages = rf_preview::pdf::read(pdf.clone(), None).map_or(0, |it| it.pages().len());
    let is_skipped = |it: &ConvertWarning| matches!(it, ConvertWarning::ParseSkipped { .. });
    if pages < slides.shown || made.warnings.iter().any(is_skipped) {
        return Err(NotMade::Broken);
    }
    Ok(Drawn {
        pdf: Arc::unwrap_or_clone(pdf),
        is_partial: is_partial || slides.hidden > 0,
    })
}

/// Whether `warning` is about something that is not there, or is shown as something else. Letters of
/// another font, or a break at another place, are none.
fn is_loss(warning: &ConvertWarning) -> bool {
    match warning {
        ConvertWarning::FallbackUsed { to, .. } => OTHERWISE.contains(&to.as_str()),
        _ => true,
    }
}

/// How many slides are shown, and how many are not.
#[derive(Default)]
struct Slides {
    shown: usize,
    hidden: usize,
}

/// The slides that the file in `bytes` lists.
fn slides_of(bytes: &[u8], cancel: &CancelToken) -> Result<Slides, NotMade> {
    const LIST: &str = "ppt/presentation.xml";
    let mut parts = Parts::of(bytes)?;
    let links = parts.links(LIST)?;
    let mut listed = Vec::new();
    each(&mut parts.reader(LIST)?, |tag| {
        if tag.local_name().as_ref() == b"sldId" {
            let id = said(tag, "r:id").or_else(|| said_as(tag, "id"));
            let link = id.and_then(|id| links.get(&id));
            listed.push(link.ok_or(NotMade::Broken)?.part.clone());
        }
        Ok(())
    })?;
    let mut slides = Slides::default();
    for part in listed {
        going(cancel)?;
        let mut reader = parts.reader(&part)?;
        let mut held = Vec::new();
        let mut is_hidden = None;
        // To its end, for the library takes one that is cut off as if there was no more on it.
        loop {
            match reader.next(&mut held)? {
                Event::Start(tag) | Event::Empty(tag) if is_hidden.is_none() => {
                    let show = said(&tag, "show");
                    is_hidden = Some(show.is_some_and(|show| show == "0" || show == "false"));
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if is_hidden.ok_or(NotMade::Broken)? {
            slides.hidden += 1;
        } else {
            slides.shown += 1;
        }
    }
    Ok(slides)
}

/// Whether a file that begins as [`OLE`] says is one of the newer ones with a password: it holds the
/// whole of that under this name.
fn is_locked(bytes: &[u8]) -> bool {
    let name: Vec<u8> = "EncryptedPackage"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    bytes.windows(name.len()).any(|it| it == name)
}

#[derive(Debug, PartialEq, Eq)]
struct Found {
    format: Format,
    /// It is written in Hangul, and brings no font.
    needs_hangul: bool,
}

/// Goes nowhere, and tells whether there was a syllable of Hangul in what came: in UTF-8, as these files
/// are, three bytes from EA B0 80 to ED 9E A3.
#[derive(Default)]
struct Sink {
    last: [u8; 2],
    has_hangul: bool,
}

impl io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for &byte in bytes {
            let [first, second] = self.last;
            self.has_hangul |= (0x80..0xc0).contains(&byte)
                && ([0xea, 0xb0, 0x80]..=[0xed, 0x9e, 0xa3]).contains(&[first, second, byte]);
            self.last = [second, byte];
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What `bytes` are, when they are of a size that can be read.
fn look(bytes: &[u8], cancel: &CancelToken) -> Result<Found, NotMade> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| NotMade::Broken)?;
    if archive.len() > MOST_FILES {
        return Err(NotMade::TooLarge);
    }
    let (mut format, mut left) = (None, MOST_BYTES);
    let (mut has_hangul, mut has_font) = (false, false);
    for index in 0..archive.len() {
        if cancel.is_cancelled() {
            return Err(NotMade::Cancelled);
        }
        let mut file = archive.by_index(index).map_err(|_| NotMade::Broken)?;
        let name = file.name().map_err(|_| NotMade::Broken)?.into_owned();
        format = format.or(match name.as_str() {
            "word/document.xml" => Some(Format::Docx),
            "ppt/presentation.xml" => Some(Format::Pptx),
            "xl/workbook.xml" => Some(Format::Xlsx),
            _ => None,
        });
        let is_xml = [".xml", ".rels"].iter().any(|end| name.ends_with(end));
        let most = if is_xml { left.min(LARGEST_XML) } else { left };
        // What it says of its size may not be so.
        let mut sink = Sink::default();
        let unpacked = io::copy(&mut (&mut file).take(most + 1), &mut sink);
        let unpacked = unpacked.map_err(|_| NotMade::Broken)?;
        if unpacked > most {
            return Err(NotMade::TooLarge);
        }
        left -= unpacked;
        has_hangul |= is_xml && sink.has_hangul;
        has_font |= name.starts_with("word/fonts/") || name.starts_with("ppt/fonts/");
    }
    Ok(Found {
        format: format.ok_or(NotMade::Broken)?,
        needs_hangul: has_hangul && !has_font,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::super::files::{docx, packed, pptx, slide, slides, xlsx, xlsx_with};
    use super::*;

    fn made(bytes: &[u8]) -> Result<Drawn, NotMade> {
        to_pdf(bytes, &CancelToken::new(), &mut |_| {})
    }

    /// Whether there is something on each page of what becomes of `bytes`.
    fn drawn(bytes: &[u8]) -> Vec<bool> {
        let made = made(bytes).expect("made");
        let document = rf_preview::pdf::read(Arc::new(made.pdf), None).expect("a PDF");
        let mut painter = document.painter();
        let pages = 0..document.pages().len();
        pages
            .map(|page| {
                let picture = painter.page(page, 1.0, None).expect("drawn");
                picture.rgba.as_chunks::<4>().0.iter().any(|it| it[0] < 100)
            })
            .collect()
    }

    #[test]
    fn a_document_is_drawn_with_what_is_written_in_it() {
        assert_eq!(drawn(&docx("Hello")), [true]);
    }

    #[test]
    fn a_workbook_is_drawn_with_what_is_written_in_it() {
        assert_eq!(drawn(&xlsx("12345")), [true]);
    }

    #[test]
    fn slides_are_drawn_with_what_is_written_on_them() {
        assert_eq!(drawn(&pptx("Hello")), [true]);
    }

    #[test]
    fn a_slide_that_cannot_be_drawn_is_not_passed_over() {
        let (one, two) = (slide("one", ""), slide("two", ""));
        assert_eq!(drawn(&slides(&[&one, &two])), [true, true]);
        for third in ["", "<p:sld><p:cSld>", "rubbish"] {
            let made = made(&slides(&[&one, &two, third]));
            assert_eq!(made.map(|_| ()), Err(NotMade::Broken), "{third}");
        }
        // The list of the slides names one that no part belongs to.
        let mut parts: Vec<(String, String)> = Vec::new();
        let mut file = ZipArchive::new(Cursor::new(slides(&[&one, &two]))).expect("a zip");
        for index in 0..file.len() {
            let mut part = file.by_index(index).expect("a part");
            let mut text = String::new();
            part.read_to_string(&mut text).expect("a text");
            let name = part.name().expect("a name").into_owned();
            let text = text.replace("Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide", "Id=\"no\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide");
            parts.push((name, text));
        }
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|(name, text)| (&**name, &**text))
            .collect();
        assert_eq!(made(&packed(&parts)).map(|_| ()), Err(NotMade::Broken));
    }

    #[test]
    fn what_is_left_out_is_told() {
        let is_partial = |bytes: &[u8]| made(bytes).expect("made").is_partial;
        assert!(!is_partial(&docx("Hello")));
        assert!(!is_partial(&xlsx("1")));
        let one = slide("one", "");
        assert!(!is_partial(&slides(&[&one, &one])));
        // One that is not to be shown is not, as in the program it is from.
        let hidden = slides(&[&one, &slide("two", "show=\"0\"")]);
        assert_eq!(drawn(&hidden), [true]);
        assert!(is_partial(&hidden));
        // The day it is printed on is nothing that a file could say.
        let cell = "<c r=\"A1\"><v>1</v></c>";
        let day = "<headerFooter><oddHeader>&amp;D</oddHeader></headerFooter>";
        assert!(is_partial(&xlsx_with(cell, day)));
    }

    #[test]
    fn formulas_that_nobody_worked_out_are_not_drawn_as_nothing() {
        let sum = |kind: &str, value: &str| {
            let sum = format!("<c r=\"B1\"{kind}><f>A1+1</f>{value}</c>");
            made(&xlsx_with(&format!("<c r=\"A1\"><v>1</v></c>{sum}"), "")).map(|_| ())
        };
        assert_eq!(sum("", "<v>2</v>"), Ok(()));
        assert_eq!(sum(" t=\"str\"", "<v></v>"), Ok(()));
        for none in ["", "<v></v>", "<v/>"] {
            assert_eq!(sum("", none), Err(NotMade::NoValues), "{none}");
        }
    }

    #[test]
    fn it_is_told_whether_a_font_with_hangul_is_needed() {
        let needs = |bytes: &[u8]| look(bytes, &CancelToken::new()).map(|it| it.needs_hangul);
        assert_eq!(needs(&docx("Hello, \u{4e00} \u{abff} \u{d7a4}")), Ok(false));
        for line in ["\u{ac00}", "a\u{d7a3}b", "안녕"] {
            assert_eq!(needs(&docx(line)), Ok(true), "{line}");
        }
        let own = packed(&[("word/document.xml", "가"), ("word/fonts/font1.odttf", "")]);
        assert_eq!(needs(&own), Ok(false));
    }

    #[test]
    fn one_that_unpacks_to_too_much_is_not_read() {
        let zeros = "0".repeat(1024 * 1024);
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        archive
            .start_file("word/document.xml", SimpleFileOptions::default())
            .expect("begun");
        for _ in 0..=LARGEST_XML / 1024 / 1024 {
            archive.write_all(zeros.as_bytes()).expect("written");
        }
        let bomb = archive.finish().expect("packed").into_inner();
        assert!(bomb.len() < 1024 * 1024);
        assert_eq!(
            to_pdf(&bomb, &CancelToken::new(), &mut |_| {}),
            Err(NotMade::TooLarge)
        );
        let other = packed(&[("a.txt", "a")]);
        assert_eq!(
            to_pdf(&other, &CancelToken::new(), &mut |_| {}),
            Err(NotMade::Broken)
        );
        let old = [OLE, &[0; 4096]].concat();
        assert_eq!(
            to_pdf(&old, &CancelToken::new(), &mut |_| {}),
            Err(NotMade::Broken)
        );
    }
}
