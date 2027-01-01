//! How names are kept: folded, one behind the other, and as they are written where that is another text.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};

use rf_vfs::{NameFolding, fold_name};

/// The most bytes of a folded name. A block of names then stays below 4 GiB whatever is in it. No file
/// system has names that long: of one that came from somewhere else, only the beginning is looked in.
const LONGEST: usize = u16::MAX as usize;

/// `text` as the names are kept for looking in them: composed (NFC) and in small letters, the same on every
/// system. The texts of a [`crate::Part`] are to be folded like this.
pub fn folded(text: &str) -> String {
    fold(OsStr::new(text))
}

fn fold(name: &OsStr) -> String {
    let mut text = fold_name(name, NameFolding::CaseAndForm);
    // A 0 is what ends a name here. And the small sigma has a shape of its own at the end of a word, where
    // a word that is still being typed ends too: the two are one letter.
    if text.contains(['\0', '\u{3c2}']) {
        text = text.replace('\0', "\u{fffd}").replace('\u{3c2}', "\u{3c3}");
    }
    if text.len() > LONGEST {
        text.truncate(text.floor_char_boundary(LONGEST));
    }
    text
}

/// A name, folded and as it is written.
#[derive(Debug)]
pub(crate) struct Name {
    pub(crate) folded: String,
    /// How it is written, when that is another text than the folded one.
    own: Option<Own>,
}

/// How a name is written.
#[derive(Debug)]
struct Own {
    /// UTF-8, or what the system has in its place ([`raw`]).
    bytes: Vec<u8>,
    /// Whether it is not Unicode.
    wild: bool,
}

/// A name as it is kept and compared: the folded one, and how it is written with whether that is Unicode, if
/// that is another text.
pub(crate) type Kept<'a> = (&'a [u8], Option<(&'a [u8], bool)>);

impl Name {
    pub(crate) fn new(name: OsString) -> Name {
        let folded = fold(&name);
        let own = match name.into_string() {
            Ok(text) if text == folded => None,
            Ok(text) => Some(Own {
                bytes: text.into_bytes(),
                wild: false,
            }),
            Err(name) => Some(Own {
                bytes: raw(&name),
                wild: true,
            }),
        };
        Name { folded, own }
    }

    pub(crate) fn kept(&self) -> Kept<'_> {
        let own = self.own.as_ref().map(|own| (&own.bytes[..], own.wild));
        (self.folded.as_bytes(), own)
    }
}

/// A text of the system that is not Unicode, as bytes: as they are on Unix, and the 16-bit units in their
/// order on Windows, the lower half of each first.
#[cfg(unix)]
pub(crate) fn raw(name: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes().to_vec()
}

#[cfg(windows)]
pub(crate) fn raw(name: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    name.encode_wide().flat_map(u16::to_le_bytes).collect()
}

/// The text that [`raw`] has written.
#[cfg(unix)]
pub(crate) fn from_raw(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes).to_owned()
}

#[cfg(windows)]
pub(crate) fn from_raw(bytes: &[u8]) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    let units: Vec<u16> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    OsString::from_wide(&units)
}

/// A name from the bytes it is kept in.
pub(crate) fn written(bytes: &[u8], wild: bool) -> Cow<'_, OsStr> {
    if wild {
        return Cow::Owned(from_raw(bytes));
    }
    match String::from_utf8_lossy(bytes) {
        Cow::Borrowed(text) => Cow::Borrowed(OsStr::new(text)),
        Cow::Owned(text) => Cow::Owned(text.into()),
    }
}

/// The names of one block of items, each known by its place in the block. They are only ever added to.
#[derive(Debug, Default)]
pub(crate) struct Names {
    /// Where each name begins in `folded`.
    at: Vec<u32>,
    /// The folded names, each with a 0 behind it.
    pub(crate) folded: Vec<u8>,
    /// The items whose names are written otherwise, in order, and where that text begins in `own`.
    pub(crate) own_of: Vec<u16>,
    pub(crate) own_at: Vec<u32>,
    pub(crate) own: Vec<u8>,
}

impl Names {
    /// Adds the name of the next item. `own` is how it is written, if that is another text.
    pub(crate) fn push(&mut self, folded: &[u8], own: Option<&[u8]>) {
        let place = place(self.at.len());
        grow(&mut self.at, 1);
        self.at.push(position(self.folded.len()));
        grow(&mut self.folded, folded.len() + 1);
        self.folded.extend_from_slice(folded);
        self.folded.push(0);
        if let Some(own) = own {
            grow(&mut self.own_of, 1);
            self.own_of.push(place);
            grow(&mut self.own_at, 1);
            self.own_at.push(position(self.own.len()));
            grow(&mut self.own, own.len());
            self.own.extend_from_slice(own);
        }
    }

    /// Finds out where each of the `count` names begins that were read into `folded`, and whether that and
    /// how they are written is as it should be. What is read from a disk may say anything.
    pub(crate) fn make_whole(&mut self, count: usize) -> bool {
        let ends = memchr::memchr_iter(0, &self.folded).map(|end| position(end + 1));
        self.at = Vec::with_capacity(count);
        self.at.extend([0].into_iter().chain(ends).take(count));
        let is_name = self.at.len() == count
            && self.at.last().is_some_and(|last| {
                // The last one ends with the only 0 behind its beginning.
                let last = &self.folded[*last as usize..];
                memchr::memchr(0, last).is_some_and(|end| end + 1 == last.len())
            });
        is_name
            && self.own_of.is_sorted_by(|one, next| one < next)
            && self
                .own_of
                .last()
                .is_none_or(|last| usize::from(*last) < count)
            && self.own_at.is_sorted()
            && self
                .own_at
                .last()
                .is_none_or(|last| *last as usize <= self.own.len())
    }

    pub(crate) fn len(&self) -> usize {
        self.at.len()
    }

    /// The names of the items from `first` up to `end`, and where the first of them begins among all.
    pub(crate) fn run(&self, first: usize, end: usize) -> (&[u8], usize) {
        let start = self.begin(first);
        (&self.folded[start..self.begin(end)], start)
    }

    /// Where the name of the item `at` begins; behind the last one, where the next would.
    pub(crate) fn begin(&self, at: usize) -> usize {
        self.at.get(at).map_or(self.folded.len(), |at| *at as usize)
    }

    pub(crate) fn folded(&self, at: usize) -> &[u8] {
        let (name, _) = self.run(at, at + 1);
        // Without the 0 behind it.
        name.split_last().map_or(name, |(_, name)| name)
    }

    /// How the name of the item `at` is written, if that is not the folded one.
    pub(crate) fn own(&self, at: usize) -> Option<&[u8]> {
        let found = self.own_of.binary_search(&place(at)).ok()?;
        let start = self.own_at[found] as usize;
        let end = self
            .own_at
            .get(found + 1)
            .map_or(self.own.len(), |end| *end as usize);
        self.own.get(start..end)
    }

    /// The bytes it takes.
    pub(crate) fn bytes(&self) -> usize {
        4 * (self.at.capacity() + self.own_at.capacity())
            + 2 * self.own_of.capacity()
            + self.folded.capacity()
            + self.own.capacity()
    }

    /// Gives back what was kept for more names.
    pub(crate) fn shrink(&mut self) {
        self.at.shrink_to_fit();
        self.folded.shrink_to_fit();
        self.own_of.shrink_to_fit();
        self.own_at.shrink_to_fit();
        self.own.shrink_to_fit();
    }
}

/// A place in a block, which has 65,536 of them.
pub(crate) fn place(at: usize) -> u16 {
    u16::try_from(at).unwrap_or(u16::MAX)
}

/// A position in the names of a block, which are shorter than 4 GiB ([`LONGEST`]).
fn position(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// Makes room in `list` for `more`, an eighth of what it has at a time: twice as much at once would take
/// the memory of two.
pub(crate) fn grow<T>(list: &mut Vec<T>, more: usize) {
    if list.capacity() - list.len() < more {
        list.reserve_exact(more.max(list.len() / 8).max(16));
    }
}
