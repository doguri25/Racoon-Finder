//! What the folders above an item decide for it ([`Above`]): whether it is gone with one of them, or hidden
//! with it, and whether a word that is looked for in the path is in theirs.
//!
//! It is found out once for each folder, and then known to all items right in it: going up from each item
//! anew would take longer than all the rest of a search.

use std::iter;
use std::sync::atomic::{AtomicU8, Ordering};

use memchr::memmem::Finder;

use crate::store::{BLOCK, HIDDEN, REMOVED, Store};
use crate::words::PathWord;

/// That it was found out what a folder decides.
const KNOWN: u8 = 1;
/// The folder is gone, or one above it.
pub(crate) const GONE: u8 = 1 << 1;
/// The folder is hidden, or one above it.
pub(crate) const VEILED: u8 = 1 << 2;
/// The bits behind these are for the words in the path, and there are as many bytes as those take.
const WORDS_FROM: usize = 3;
/// How many words of the path one question may have: what fits in 8 bytes for each item. A list of paths
/// that is pasted has thousands, and would take gigabytes, and seconds in which nothing stops the search.
pub(crate) const MOST_WORDS: usize = 8 * 8 - WORDS_FROM;

pub(crate) struct Above<'a> {
    /// `stride` bytes for each item, of which those of the folders are used. Several threads may find out
    /// the same at once, and then find the same.
    known: Vec<AtomicU8>,
    stride: usize,
    words: &'a [PathWord],
    /// The names in the path of the top folder, folded.
    top: Vec<String>,
}

impl<'a> Above<'a> {
    /// `words` are [`MOST_WORDS`] at most.
    pub(crate) fn new(store: &Store, words: &'a [PathWord]) -> Above<'a> {
        let stride = (WORDS_FROM + words.len()).div_ceil(8);
        // With room for what is added while a search is under way.
        let items = (store.blocks().len() + 1) * BLOCK;
        let above = Above {
            known: iter::repeat_with(AtomicU8::default)
                .take(items * stride)
                .collect(),
            stride,
            words,
            top: crate::folded(&store.root().to_string_lossy())
                .split(std::path::is_separator)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        above.known[0].store(KNOWN, Ordering::Relaxed);
        for (at, word) in words.iter().enumerate() {
            let in_top = (0..above.top.len()).any(|at| {
                let up = names_of(&above.top[..at]);
                word.ends_in(above.top[at].as_bytes(), up)
            });
            if in_top {
                let bit = WORDS_FROM + at;
                above.known[bit / 8].fetch_or(1 << (bit % 8), Ordering::Relaxed);
            }
        }
        above
    }

    /// How many blocks of items it was made for: the folders of later ones may not be known.
    pub(crate) fn blocks(&self) -> usize {
        self.known.len() / self.stride / BLOCK
    }

    /// [`GONE`] and [`VEILED`] of the folder `folder`. One that was added behind the room that there is
    /// counts as gone: it was not there when the search began.
    pub(crate) fn of(&self, store: &Store, folder: u32) -> u8 {
        let Some(known) = self.known.get(folder as usize * self.stride) else {
            return GONE;
        };
        let known = known.load(Ordering::Acquire);
        if known & KNOWN != 0 {
            known
        } else {
            self.find_out(store, folder)
        }
    }

    /// Whether the word is in the path of `folder`, of which [`Above::of`] was asked before.
    pub(crate) fn holds(&self, folder: u32, word: usize) -> bool {
        let bit = WORDS_FROM + word;
        self.known
            .get(folder as usize * self.stride + bit / 8)
            .is_some_and(|known| known.load(Ordering::Relaxed) & (1 << (bit % 8)) != 0)
    }

    /// The word, if it has to be somewhere in one name and nothing else ([`PathWord::in_name`]).
    pub(crate) fn in_name(&self, word: usize) -> Option<&Finder<'static>> {
        self.words[word].in_name()
    }

    /// Whether the word is in the name of the item itself, or begins in those of the folders above it and
    /// ends there.
    pub(crate) fn ends_in(&self, store: &Store, id: u32, word: usize) -> bool {
        self.words[word].ends_in(store.folded(id), self.names_above(store, id))
    }

    #[cold]
    fn find_out(&self, store: &Store, folder: u32) -> u8 {
        let mut way = vec![folder];
        let mut parent = store.parent(folder);
        loop {
            let Some(known) = self.known.get(parent as usize * self.stride) else {
                return GONE;
            };
            if known.load(Ordering::Acquire) & KNOWN != 0 {
                break;
            }
            way.push(parent);
            parent = store.parent(parent);
        }
        let mut first = 0;
        for &here in way.iter().rev() {
            // The first byte last: once that is there, all of them are.
            for byte in (0..self.stride).rev() {
                let above = &self.known[parent as usize * self.stride + byte];
                first = above.load(Ordering::Relaxed) | self.own_bits(store, here, byte, parent);
                self.known[here as usize * self.stride + byte].store(first, Ordering::Release);
            }
            parent = here;
        }
        first
    }

    /// What the folder itself adds to what its parent decides.
    fn own_bits(&self, store: &Store, folder: u32, byte: usize, parent: u32) -> u8 {
        let mut bits = 0;
        // The words whose bits are in this byte.
        let words = (byte * 8).saturating_sub(WORDS_FROM)..(byte + 1) * 8 - WORDS_FROM;
        for word in words.start..words.end.min(self.words.len()) {
            if !self.holds(parent, word) && self.ends_in(store, folder, word) {
                bits |= 1 << ((WORDS_FROM + word) % 8);
            }
        }
        if byte == 0 {
            let flags = store.flags(folder);
            if flags & REMOVED != 0 {
                bits |= GONE;
            }
            if flags & HIDDEN != 0 {
                bits |= VEILED;
            }
        }
        bits
    }

    /// The names of the folders above an item, from the one it is in up to the root of the drive.
    fn names_above<'b>(
        &'b self,
        store: &'b Store,
        id: u32,
    ) -> impl Iterator<Item = &'b [u8]> + use<'a, 'b> {
        let mut at = id;
        let folders = iter::from_fn(move || {
            at = store.parent(at);
            (at != 0).then(|| store.folded(at))
        });
        folders.chain(names_of(&self.top))
    }
}

/// The names of `top`, the last first, and above them one without letters: what is before the first `/` of a
/// path.
fn names_of(top: &[String]) -> impl Iterator<Item = &[u8]> {
    top.iter()
        .rev()
        .map(String::as_bytes)
        .chain(iter::once(&b""[..]))
}
