//! The files of office programs: zips of XML parts, which say how they belong together.

use std::collections::HashMap;
use std::io::{self, BufReader, Cursor, Read};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use rf_preview::guarded;
use zip::ZipArchive;
use zip::result::ZipError;

use crate::NotMade;

/// The most that all parts of a file may unpack to, and the most for one that is held whole.
const UNPACKED: u64 = 1024 * 1024 * 1024;
pub(crate) const HELD: u64 = 384 * 1024 * 1024;

/// Reads a part.
pub(crate) struct Reader<'a> {
    xml: quick_xml::Reader<BufReader<Limited<Box<dyn Read + 'a>>>>,
    /// How many tags are open.
    depth: usize,
}

/// What gives as many bytes as it says, or fails.
struct Limited<R> {
    from: R,
    left: u64,
}

/// The parts of a file.
pub(crate) struct Parts<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    /// How much more may be unpacked.
    pub left: u64,
}

impl Parts<'_> {
    /// Those of the file in `bytes`.
    pub fn of(bytes: &[u8]) -> Result<Parts<'_>, NotMade> {
        let zip = guarded(|| ZipArchive::new(Cursor::new(bytes)));
        let zip = zip.and_then(Result::ok).ok_or(NotMade::Broken)?;
        let left = UNPACKED;
        Ok(Parts { zip, left })
    }

    /// What the part `name` holds. What unpacks to more than may be is refused before it does.
    pub fn reader(&mut self, name: &str) -> Result<Reader<'_>, NotMade> {
        self.reader_up_to(name, u64::MAX)?.ok_or(NotMade::Broken)
    }

    /// The same, with no more than `most` bytes; `None` when there is no such part.
    pub fn reader_up_to(&mut self, name: &str, most: u64) -> Result<Option<Reader<'_>>, NotMade> {
        let most = most.min(self.left);
        let mut index = self.zip.index_for_name(name);
        if index.is_none() {
            // Names of parts are the same in small and large letters.
            let same = |other: &[u8]| other.eq_ignore_ascii_case(name.as_bytes());
            index = self.zip.file_names_raw().position(same);
        }
        let Some(index) = index else {
            return Ok(None);
        };
        let part = self.zip.by_index(index).map_err(|error| match error {
            ZipError::Io(error) => error.into(),
            _ => NotMade::Broken,
        })?;
        let size = part.size();
        if size > most {
            return Err(NotMade::TooLarge);
        }
        self.left -= size;
        let part = Limited {
            from: Box::new(part) as Box<dyn Read + '_>,
            left: size,
        };
        let mut xml = quick_xml::Reader::from_reader(BufReader::with_capacity(64 * 1024, part));
        xml.config_mut().allow_dangling_amp = true;
        Ok(Some(Reader { xml, depth: 0 }))
    }

    /// Where the part `of` leads to, by the names of its links; of nothing, where the file does.
    pub fn links(&mut self, of: &str) -> Result<HashMap<String, Link>, NotMade> {
        let (folder, file) = of.rsplit_once('/').unwrap_or(("", of));
        let slash = if folder.is_empty() { "" } else { "/" };
        let part = format!("{folder}{slash}_rels/{file}.rels");
        let mut links = HashMap::new();
        let Some(mut reader) = self.reader_up_to(&part, HELD)? else {
            return Ok(links);
        };
        each(&mut reader, |tag| {
            if tag.local_name().as_ref() == b"Relationship"
                && let (Some(id), Some(kind), Some(to)) =
                    (said(tag, "Id"), said(tag, "Type"), said(tag, "Target"))
                && said(tag, "TargetMode").is_none_or(|mode| mode != "External")
            {
                let kind = kind.rsplit('/').next().unwrap_or_default().to_owned();
                let part = joined(folder, &to);
                links.insert(id, Link { kind, part });
            }
            Ok(())
        })?;
        Ok(links)
    }
}

/// A part that another one leads to.
pub(crate) struct Link {
    /// The last word of what it says it is.
    pub kind: String,
    pub part: String,
}

/// The part that `to` names, seen from `folder`.
fn joined(folder: &str, to: &str) -> String {
    let mut steps: Vec<&str> = Vec::new();
    let from = if to.starts_with('/') { "" } else { folder };
    for step in from.split('/').chain(to.split('/')) {
        match step {
            "" | "." => {}
            ".." => _ = steps.pop(),
            step => steps.push(step),
        }
    }
    steps.join("/")
}

/// What `tag` says of itself under `name`.
pub(crate) fn said(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    let said = tag.try_get_attribute(name).ok()??;
    let text = said.normalized_value(XmlVersion::Implicit1_0).ok()?;
    Some(text.into_owned())
}

/// The same under `name` with any prefix.
pub(crate) fn said_as(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    let mut all = tag.attributes();
    let mut all = all.with_checks(false).flatten();
    let said = all.find(|said| said.key.local_name().as_ref() == name.as_bytes())?;
    let text = said.normalized_value(XmlVersion::Implicit1_0).ok()?;
    Some(text.into_owned())
}

/// Hands each tag that begins to `see`.
pub(crate) fn each(
    reader: &mut Reader<'_>,
    mut see: impl FnMut(&BytesStart<'_>) -> Result<(), NotMade>,
) -> Result<(), NotMade> {
    let mut held = Vec::new();
    loop {
        match reader.next(&mut held)? {
            Event::Start(tag) | Event::Empty(tag) => see(&tag)?,
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

impl Reader<'_> {
    /// What comes next, which `held` keeps. A part that ends in the midst of something is damaged.
    pub fn next<'a>(&mut self, held: &'a mut Vec<u8>) -> Result<Event<'a>, NotMade> {
        held.clear();
        let event = self.xml.read_event_into(held);
        let event = event.map_err(|_| NotMade::Broken)?;
        match event {
            Event::Start(_) => self.depth += 1,
            Event::End(_) => self.depth = self.depth.checked_sub(1).ok_or(NotMade::Broken)?,
            Event::Eof if self.depth > 0 => return Err(NotMade::Broken),
            _ => {}
        }
        Ok(event)
    }
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let count = self.from.read(into)?;
        let left = self.left.checked_sub(count as u64);
        self.left = left.ok_or(io::ErrorKind::InvalidData)?;
        Ok(count)
    }
}
