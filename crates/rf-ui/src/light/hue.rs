//! What a folder holds, told roughly: its light takes its colors from it.

use std::ffi::OsStr;
use std::path::Path;

use rf_core::{Entry, EntryKind};

/// The kinds of items that each have a color of light.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hue {
    Folder,
    Picture,
    Video,
    Sound,
    Document,
    Code,
    Archive,
    Other,
}

/// The extensions that tell a kind, in alphabetical order.
const EXTENSIONS: &[(&str, Hue)] = &[
    ("7z", Hue::Archive),
    ("aac", Hue::Sound),
    ("ai", Hue::Picture),
    ("aif", Hue::Sound),
    ("aiff", Hue::Sound),
    ("alz", Hue::Archive),
    ("arw", Hue::Picture),
    ("avi", Hue::Video),
    ("avif", Hue::Picture),
    ("bat", Hue::Code),
    ("bmp", Hue::Picture),
    ("bz2", Hue::Archive),
    ("c", Hue::Code),
    ("cab", Hue::Archive),
    ("cc", Hue::Code),
    ("cpp", Hue::Code),
    ("cr2", Hue::Picture),
    ("cr3", Hue::Picture),
    ("cs", Hue::Code),
    ("css", Hue::Code),
    ("csv", Hue::Document),
    ("deb", Hue::Archive),
    ("dmg", Hue::Archive),
    ("dng", Hue::Picture),
    ("doc", Hue::Document),
    ("docx", Hue::Document),
    ("egg", Hue::Archive),
    ("epub", Hue::Document),
    ("flac", Hue::Sound),
    ("flv", Hue::Video),
    ("gif", Hue::Picture),
    ("go", Hue::Code),
    ("gz", Hue::Archive),
    ("h", Hue::Code),
    ("heic", Hue::Picture),
    ("heif", Hue::Picture),
    ("hpp", Hue::Code),
    ("htm", Hue::Code),
    ("html", Hue::Code),
    ("hwp", Hue::Document),
    ("hwpx", Hue::Document),
    ("ico", Hue::Picture),
    ("iso", Hue::Archive),
    ("jar", Hue::Archive),
    ("java", Hue::Code),
    ("jpeg", Hue::Picture),
    ("jpg", Hue::Picture),
    ("js", Hue::Code),
    ("json", Hue::Code),
    ("jsx", Hue::Code),
    ("key", Hue::Document),
    ("kt", Hue::Code),
    ("lua", Hue::Code),
    ("lz4", Hue::Archive),
    ("m2ts", Hue::Video),
    ("m4a", Hue::Sound),
    ("m4v", Hue::Video),
    ("md", Hue::Document),
    ("mid", Hue::Sound),
    ("mkv", Hue::Video),
    ("mov", Hue::Video),
    ("mp3", Hue::Sound),
    ("mp4", Hue::Video),
    ("mpeg", Hue::Video),
    ("mpg", Hue::Video),
    ("nef", Hue::Picture),
    ("numbers", Hue::Document),
    ("odp", Hue::Document),
    ("ods", Hue::Document),
    ("odt", Hue::Document),
    ("ogg", Hue::Sound),
    ("opus", Hue::Sound),
    ("orf", Hue::Picture),
    ("pages", Hue::Document),
    ("pdf", Hue::Document),
    ("php", Hue::Code),
    ("png", Hue::Picture),
    ("ppt", Hue::Document),
    ("pptx", Hue::Document),
    ("ps1", Hue::Code),
    ("psd", Hue::Picture),
    ("py", Hue::Code),
    ("rar", Hue::Archive),
    ("raw", Hue::Picture),
    ("rb", Hue::Code),
    ("rpm", Hue::Archive),
    ("rs", Hue::Code),
    ("rtf", Hue::Document),
    ("rw2", Hue::Picture),
    ("sh", Hue::Code),
    ("slint", Hue::Code),
    ("sql", Hue::Code),
    ("svelte", Hue::Code),
    ("svg", Hue::Picture),
    ("swift", Hue::Code),
    ("tar", Hue::Archive),
    ("tgz", Hue::Archive),
    ("tif", Hue::Picture),
    ("tiff", Hue::Picture),
    ("toml", Hue::Code),
    ("ts", Hue::Code),
    ("tsx", Hue::Code),
    ("txt", Hue::Document),
    ("vue", Hue::Code),
    ("wav", Hue::Sound),
    ("webm", Hue::Video),
    ("webp", Hue::Picture),
    ("wma", Hue::Sound),
    ("wmv", Hue::Video),
    ("xls", Hue::Document),
    ("xlsx", Hue::Document),
    ("xml", Hue::Code),
    ("xz", Hue::Archive),
    ("yaml", Hue::Code),
    ("yml", Hue::Code),
    ("zip", Hue::Archive),
    ("zst", Hue::Archive),
];

/// The longest of [`EXTENSIONS`].
const LONGEST: usize = 7;

impl Hue {
    pub const ALL: [Hue; 8] = [
        Hue::Folder,
        Hue::Picture,
        Hue::Video,
        Hue::Sound,
        Hue::Document,
        Hue::Code,
        Hue::Archive,
        Hue::Other,
    ];

    /// The kind of `entry`, by the name it shows: an item of the trash has another in the list.
    #[must_use]
    pub fn of_entry(entry: &Entry) -> Hue {
        Hue::of(entry.shown_name(), entry.kind == EntryKind::Dir)
    }

    /// The kind of an item called `name`.
    #[must_use]
    pub fn of(name: &OsStr, is_folder: bool) -> Hue {
        if is_folder {
            return Hue::Folder;
        }
        let extension = Path::new(name).extension().map(OsStr::as_encoded_bytes);
        let Some(extension) = extension.filter(|bytes| bytes.len() <= LONGEST) else {
            return Hue::Other;
        };
        // A folder may hold a hundred thousand names: none of them is copied to the heap.
        let mut lower = [0; LONGEST];
        let lower = &mut lower[..extension.len()];
        lower.copy_from_slice(extension);
        lower.make_ascii_lowercase();
        EXTENSIONS
            .binary_search_by(|(known, _)| known.as_bytes().cmp(lower))
            .map_or(Hue::Other, |at| EXTENSIONS[at].1)
    }
}

/// How many items of each kind a folder holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally([u32; Hue::ALL.len()]);

impl Tally {
    /// Counts one more item.
    pub fn add(&mut self, hue: Hue) {
        let count = &mut self.0[hue as usize];
        *count = count.saturating_add(1);
    }

    /// How many of `hue` there are.
    #[must_use]
    pub fn count(&self, hue: Hue) -> u32 {
        self.0[hue as usize]
    }

    /// How many there are of all kinds.
    #[must_use]
    pub fn all(&self) -> u32 {
        self.0
            .iter()
            .fold(0, |sum, count| sum.saturating_add(*count))
    }

    /// `step` times as many of each: of every `step`th item only one was counted.
    #[must_use]
    pub fn times(mut self, step: usize) -> Tally {
        let step = u32::try_from(step).unwrap_or(u32::MAX);
        for count in &mut self.0 {
            *count = count.saturating_mul(step);
        }
        self
    }

    /// The kinds there are, the most common first; of equally common ones, that which is first in
    /// [`Hue::ALL`].
    #[must_use]
    pub fn ranked(&self) -> Vec<(Hue, u32)> {
        let mut found: Vec<_> = Hue::ALL
            .into_iter()
            .map(|hue| (hue, self.count(hue)))
            .filter(|(_, count)| *count > 0)
            .collect();
        found.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        found
    }
}

/// How many bytes of each kind a folder holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weights([u64; Hue::ALL.len()]);

impl Weights {
    /// Adds `bytes` of `hue`.
    pub fn add(&mut self, hue: Hue, bytes: u64) {
        let weight = &mut self.0[hue as usize];
        *weight = weight.saturating_add(bytes);
    }

    /// Adds what `other` holds.
    pub fn add_all(&mut self, other: &Weights) {
        for hue in Hue::ALL {
            self.add(hue, other.0[hue as usize]);
        }
    }

    /// The kind with the most bytes, or the first of such in [`Hue::ALL`]. `None` when there are no bytes.
    #[must_use]
    pub fn heaviest(&self) -> Option<Hue> {
        let weight = |hue: &Hue| self.0[*hue as usize];
        // The last of the largest is taken: it is the first of all from behind.
        let heaviest = Hue::ALL.into_iter().rev().max_by_key(weight);
        heaviest.filter(|hue| weight(hue) > 0)
    }
}

impl FromIterator<Hue> for Tally {
    fn from_iter<T: IntoIterator<Item = Hue>>(hues: T) -> Tally {
        let mut tally = Tally::default();
        hues.into_iter().for_each(|hue| tally.add(hue));
        tally
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extensions_are_in_order_and_none_is_longer_than_said() {
        assert!(EXTENSIONS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let longest = EXTENSIONS.iter().map(|(text, _)| text.len()).max();
        assert_eq!(longest, Some(LONGEST));
        assert!(
            EXTENSIONS
                .iter()
                .all(|(text, _)| *text == text.to_lowercase())
        );
    }

    #[test]
    fn a_name_tells_its_kind() {
        let of = |name: &str| Hue::of(OsStr::new(name), false);
        assert_eq!(of("IMG_1.HEIC"), Hue::Picture);
        assert_eq!(of("a.b.Mp4"), Hue::Video);
        assert_eq!(of("main.rs"), Hue::Code);
        assert_eq!(of("budget.numbers"), Hue::Document);
        assert_eq!(of("backup.tar.gz"), Hue::Archive);
        assert_eq!(of("song.flac"), Hue::Sound);
        assert_eq!(of("no extension"), Hue::Other);
        assert_eq!(of(".zip"), Hue::Other);
        assert_eq!(of("a.a-long-extension"), Hue::Other);
        assert_eq!(Hue::of(OsStr::new("photos.zip"), true), Hue::Folder);
    }

    #[test]
    fn a_tally_ranks_what_is_there() {
        let hues = [Hue::Code, Hue::Picture, Hue::Picture, Hue::Folder];
        let tally: Tally = hues.into_iter().collect();
        assert_eq!(tally.all(), 4);
        assert_eq!(
            tally.ranked(),
            [(Hue::Picture, 2), (Hue::Folder, 1), (Hue::Code, 1)]
        );
        assert_eq!(Tally::default().ranked(), []);
    }

    #[test]
    fn the_heaviest_kind_is_that_with_the_most_bytes() {
        let mut weights = Weights::default();
        assert_eq!(weights.heaviest(), None);
        weights.add(Hue::Code, 0);
        assert_eq!(weights.heaviest(), None);
        weights.add(Hue::Code, 5);
        weights.add(Hue::Picture, 3);
        assert_eq!(weights.heaviest(), Some(Hue::Code));
        let mut more = Weights::default();
        more.add(Hue::Picture, 2);
        weights.add_all(&more);
        // As much of both: always the same one.
        assert_eq!(weights.heaviest(), Some(Hue::Picture));
        weights.add(Hue::Other, u64::MAX);
        weights.add(Hue::Other, 1);
        assert_eq!(weights.heaviest(), Some(Hue::Other));
    }
}
