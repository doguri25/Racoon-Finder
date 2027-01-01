//! What is written in a 한글 document, for who looks for something in it or has it read.

use std::collections::HashSet;
use std::io::Cursor;

use quick_xml::events::Event;
use rf_preview::guarded;
use rf_vfs::CancelToken;
use rhwp::model::document::Document;
use rhwp::parser::cfb_reader::CfbError;
use rhwp::parser::crypto::CryptoError;
use rhwp::parser::hwpx::HwpxError;
use rhwp::parser::hwpx::reader::MAX_XML_SIZE;
use rhwp::parser::{HWPX_DISTRIBUTION_CODE, ParseError, parse_document};
use zip::ZipArchive;

use super::hangul::{open, worked};
use super::words::Words;
use super::written::{self, Written};
use super::{closed, tracked};
use crate::NotMade;
use crate::parts::{HELD, Parts, add, said_as};
use crate::text::{Gathered, NoText, Part, Place, number};

/// How many bytes of its pages are looked through at the most for what a document has on none of them.
const SCANNED: usize = 2 << 30;

/// Keeps what is written in the document in `bytes`: page after page, which are laid out for that, or all
/// of it as the file has it.
pub(super) fn words(
    bytes: &[u8],
    pages: bool,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NoText> {
    let is_zip = bytes.starts_with(b"PK");
    if is_zip && has_too_large(bytes) {
        return Err(NoText::TooLarge);
    }
    let mut tracked = if is_zip {
        tracked::hwpx::of(bytes)?
    } else {
        tracked::Gathered::default()
    };
    let mut document = parse(tracked.without.as_deref().unwrap_or(bytes))?;
    let has_history = document
        .extra_streams
        .iter()
        .any(|(name, _)| name.trim_start_matches('/').starts_with("DocHistory"));
    if !is_zip {
        tracked = tracked::hwp::of(&document)?;
        if let Some(without) = &tracked.without {
            document = parse(without)?;
        }
    }
    let bytes = tracked.without.as_deref().unwrap_or(bytes);
    let said = if is_zip {
        said_in_parts(bytes).unwrap_or_default()
    } else {
        said_in_summary(&document)
    };
    let mut written = written::of(&document, cancel)?;
    written.hidden.push_str(&tracked.unseen);
    if is_zip {
        let (uncounted, is_whole) = tracked::hwpx::uncounted(bytes, document.sections.len())?;
        written.hidden.push_str(&uncounted);
        written.is_partial |= !is_whole;
    }
    drop(document);

    let is_laid_out = pages
        && match laid_out(bytes, &written.body, gathered, cancel) {
            Ok(off_pages) => {
                written.hidden.push_str(&off_pages);
                true
            }
            Err(why @ (NotMade::Cancelled | NotMade::TooMuch)) => return Err(why.into()),
            Err(_) => false,
        };
    if !is_laid_out {
        gathered.put(Place::Body, false, &written.body);
        written.heads.push_str(&written.end_notes);
    }
    gathered.put(Place::HeadFoot, false, &written.heads);
    gathered.put(Place::Comment, false, &written.comments);
    gathered.put(Place::Deleted, true, &tracked.deleted);
    gathered.put(Place::HiddenText, true, &written.hidden);
    gathered.put(Place::Properties, true, &said);
    beside(&written, has_history, gathered);
    Ok(())
}

fn beside(written: &Written, has_history: bool, gathered: &mut Gathered) {
    gathered.add_pictures(written.pictures);
    for part in &written.not_read {
        gathered.not_read(*part);
    }
    if has_history {
        // How it was before, as files in the file.
        gathered.not_read(Part::Embedded);
    }
    if written.is_partial {
        gathered.is_cut();
    }
}

fn parse(bytes: &[u8]) -> Result<Document, NoText> {
    match guarded(|| parse_document(bytes)) {
        Some(Ok(document)) => Ok(document),
        Some(Err(why)) => Err(no_text(&why)),
        None => Err(NoText::Damaged),
    }
}

/// Whether a part with text of the HWPX file in `bytes` is larger than `rhwp` takes one, which says of such
/// a file that it is damaged.
fn has_too_large(bytes: &[u8]) -> bool {
    let Ok(mut parts) = ZipArchive::new(Cursor::new(bytes)) else {
        return false;
    };
    (0..parts.len()).any(|index| {
        let part = parts.by_index_raw(index);
        part.is_ok_and(|part| {
            part.size() > MAX_XML_SIZE as u64
                && part
                    .name()
                    .is_ok_and(|name| name.as_bytes().ends_with(b".xml"))
        })
    })
}

fn no_text(why: &ParseError) -> NoText {
    match why {
        ParseError::EncryptedDocument
        | ParseError::CryptoError(
            CryptoError::WrongPassword | CryptoError::UnsupportedScheme { .. },
        )
        | ParseError::HwpxError(HwpxError::UnsupportedEncryption(_)) => NoText::Password,
        ParseError::UnsupportedFormat { code, .. } if *code == HWPX_DISTRIBUTION_CODE => {
            NoText::Password
        }
        ParseError::UnsupportedFormat { .. } => NoText::Kind,
        ParseError::CfbError(CfbError::LimitExceeded(_))
        | ParseError::CryptoError(CryptoError::DecompressedStreamLimitExceeded { .. })
        | ParseError::HwpxError(
            HwpxError::DecryptedEntryLimitExceeded { .. } | HwpxError::XmlReadBudgetExceeded { .. },
        ) => NoText::TooLarge,
        _ => NoText::Damaged,
    }
}

/// Keeps what each page shows, and gives what none of them does of `body`, which is all there is. Nothing
/// is kept when one cannot be laid out.
fn laid_out(
    bytes: &[u8],
    body: &str,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<String, NotMade> {
    let mut document = open(bytes, &[])?;
    guarded(|| closed::close(document.document_mut())).ok_or(NotMade::Broken)?;
    let mut words = Words::of_pages(document.document());
    let count = document.page_count();
    let mut is_cut = false;
    for page in 0..count {
        if cancel.is_cancelled() {
            return Err(NotMade::Cancelled);
        }
        if words.at_least() > gathered.left() {
            is_cut = true;
            break;
        }
        words.own_page(&worked(|| document.build_page_render_tree(page))?.root);
    }
    gathered.set_pages(count as usize);
    let pages = words.finish_pages();
    let mut off = String::new();
    if !is_cut {
        (off, is_cut) = off_pages(body, &pages, SCANNED);
    }
    for (index, (text, shows)) in pages.into_iter().enumerate() {
        let page = number(index + 1);
        gathered.put(Place::Page(page), false, &text);
        if !shows {
            gathered.no_text_on(page);
        }
    }
    if is_cut {
        gathered.is_cut();
    }
    Ok(off)
}

/// The lines and cells of `body` that are on none of the `pages`: what stands in a box beside the paper,
/// for one. Tells too whether there may be more of them: it is looked through no more than `most` bytes, and
/// what was not looked for is not said to be hidden.
fn off_pages(body: &str, pages: &[(String, bool)], most: usize) -> (String, bool) {
    /// How far ahead of the last that was found the next one is looked for first: they stand on the pages
    /// in the order that the file has them in, but for what is in boxes.
    const NEAR: usize = 16 * 1024;
    let parts = |text: &str| -> Vec<String> {
        let parts = text.split(['\n', '\t']);
        let parts = parts.map(|part| {
            part.chars()
                .filter(|letter| !letter.is_whitespace())
                .collect()
        });
        parts.filter(|part: &String| !part.is_empty()).collect()
    };
    let lines: Vec<String> = pages.iter().flat_map(|(text, _)| parts(text)).collect();
    let whole = lines.concat();
    let lines: HashSet<&str> = lines.iter().map(String::as_str).collect();
    let mut left = most;
    let mut last = 0;
    let mut off = String::new();
    for part in body.split(['\n', '\t']) {
        let letters: String = part
            .chars()
            .filter(|letter| !letter.is_whitespace())
            .collect();
        if letters.is_empty() || lines.contains(&*letters) {
            continue;
        }
        // Many a line stands on its page with a number before it, or goes over several there.
        let end = (last + NEAR + letters.len()).min(whole.len());
        let end = whole.ceil_char_boundary(end);
        if let Some(at) = whole[last..end].find(&letters) {
            last += at;
            continue;
        }
        let Some(next) = left.checked_sub(whole.len()) else {
            return (off, true);
        };
        left = next;
        if let Some(at) = whole.find(&letters) {
            last = at;
        } else {
            off.push_str(part);
            off.push('\n');
        }
    }
    (off, false)
}

/// What an HWP file says of itself: who made it, its title, and the like. It is written as the files of
/// other office programs do: where each thing stands, and there what kind it is.
fn said_in_summary(document: &Document) -> String {
    /// The title, what it is about, who made it, its words, what somebody said to it, and who kept it last.
    const WANTED: [u32; 6] = [2, 3, 4, 5, 6, 8];
    /// A text in letters of two bytes.
    const WIDE: u32 = 31;
    let name = "HwpSummaryInformation";
    let mut streams = document.extra_streams.iter();
    let Some((_, data)) = streams.find(|(path, _)| path.ends_with(name)) else {
        return String::new();
    };
    let at = |place: usize| -> Option<usize> {
        let bytes = data.get(place..place.checked_add(4)?)?;
        let number = u32::from_le_bytes(bytes.try_into().ok()?);
        usize::try_from(number).ok()
    };
    let text_at = |place: usize| -> Option<String> {
        if at(place)? != WIDE as usize {
            return None;
        }
        let begin = place.checked_add(8)?;
        let size = at(place.checked_add(4)?)?.checked_mul(2)?;
        let (units, _) = data.get(begin..begin.checked_add(size)?)?.as_chunks::<2>();
        let units: Vec<u16> = units.iter().map(|it| u16::from_le_bytes(*it)).collect();
        let text = String::from_utf16_lossy(&units);
        Some(text.trim_end_matches('\0').to_owned())
    };
    let mut text = String::new();
    let Some(section) = at(44) else {
        return text;
    };
    let count = section.checked_add(4).and_then(at).unwrap_or(0);
    for index in 0..count.min(1000) {
        let entry = section.saturating_add(8 + index * 8);
        let (Some(kind), Some(place)) = (at(entry), at(entry.saturating_add(4))) else {
            break;
        };
        if WANTED.iter().any(|wanted| *wanted as usize == kind)
            && let Some(said) = text_at(section.saturating_add(place))
            && !said.trim().is_empty()
        {
            text.push_str(&said);
            text.push('\n');
        }
    }
    text
}

/// The same of an HWPX file.
fn said_in_parts(bytes: &[u8]) -> Result<String, NotMade> {
    let mut parts = Parts::of(bytes)?;
    let mut text = String::new();
    let Some(mut reader) = parts.reader_up_to("Contents/content.hpf", HELD)? else {
        return Ok(text);
    };
    let mut held = Vec::new();
    let mut is_told = false;
    loop {
        let event = reader.next(&mut held)?;
        match &event {
            Event::Start(tag) => {
                is_told = match tag.local_name().as_ref() {
                    b"title" => true,
                    b"meta" => {
                        let name = said_as(tag, "name").unwrap_or_default().to_lowercase();
                        !name.contains("date")
                    }
                    _ => false,
                };
            }
            Event::End(tag) => {
                if is_told && !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                is_told = false;
                if tag.local_name().as_ref() == b"metadata" {
                    return Ok(text);
                }
            }
            Event::Eof => return Ok(text),
            event if is_told => add(&mut text, event),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    /// A page that puts a number before each of `count` lines, and these lines.
    fn numbered(count: usize) -> (String, Vec<(String, bool)>) {
        let (mut body, mut page) = (String::new(), String::new());
        for at in 0..count {
            _ = writeln!(body, "제목 {at}의 말");
            _ = writeln!(page, "{at}. 제목 {at}의 말");
        }
        (body, vec![(page, true)])
    }

    #[test]
    fn lines_with_a_number_before_them_are_on_their_page_however_many_they_are() {
        let (mut body, pages) = numbered(5000);
        assert_eq!(off_pages(&body, &pages, SCANNED), (String::new(), false));
        body.push_str("상자 안의 말\n");
        let off = ("상자 안의 말\n".to_owned(), false);
        assert_eq!(off_pages(&body, &pages, SCANNED), off);
    }

    #[test]
    fn what_was_not_looked_for_is_not_said_to_be_hidden() {
        let (body, pages) = numbered(50);
        let body = format!("첫째 상자\n{body}둘째 상자\n셋째 상자\n");
        let once = pages[0].0.len() * 3 / 2;
        let off = ("첫째 상자\n".to_owned(), true);
        assert_eq!(off_pages(&body, &pages, once), off);
    }
}
