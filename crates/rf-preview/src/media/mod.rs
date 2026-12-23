//! What a sound or a video says of itself (PRD VIEW-03): its title, who made it, how long it is and
//! how large, and the picture of its album. It plays nothing.
//!
//! The kind of the file is told by its first bytes. The tags of a song are read by `lofty`; what
//! holds a video is read here, no more of it than says how long and how large it is. A file is
//! read here and there, never whole: [`MOST_READ`] bytes and [`LONGEST_READ`] at most. What it does
//! not say, or what is damaged, is `None`. One that is packed is read near its start, unless it is
//! small ([`Way`]).

use std::ffi::OsStr;
use std::fmt;
use std::io::{Read, Seek};
use std::path::Path;
use std::time::Duration;

use rf_vfs::CancelToken;

use crate::bounded::{Bounded, Limit};
use crate::guarded;

mod asf;
mod boxes;
mod matroska;
mod riff;
mod tags;
mod words;

/// How much of a file is read for what it says of itself, and for how long. Nearly all of it is the
/// picture of an album, and one of a few megabytes takes a while on a share.
pub(crate) const MOST_READ: u64 = 32 * 1024 * 1024;
const LONGEST_READ: Duration = Duration::from_secs(3);
/// How far a large file is read that is packed.
const NEAR: u64 = 4 * 1024 * 1024;
/// The largest picture of an album that is taken, in bytes.
const LARGEST_COVER: u64 = 16 * 1024 * 1024;
/// Nothing plays longer than this: a file that says so is damaged.
const LONGEST: Duration = Duration::from_hours(24 * 365);

/// How a file is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Here and there: any place of it is as near as another.
    Anywhere,
    /// It is packed, in an archive: all that comes before a place is unpacked to come to it.
    FromStart,
}

/// Whether a file is to hear or to see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Sound,
    Video,
}

impl MediaKind {
    /// The names' ends of files that are sounds, in small letters.
    pub const SOUNDS: [&'static str; 21] = [
        "mp3", "m4a", "m4b", "aac", "flac", "wav", "ogg", "oga", "opus", "wma", "aiff", "aif",
        "ape", "wv", "mpc", "mka", "caf", "ac3", "amr", "mid", "midi",
    ];
    /// Those of videos. The videos of a camera that end in `.mts`, and those in `.ts`, are not
    /// among them: many more files that are called so are programs.
    pub const VIDEOS: [&'static str; 14] = [
        "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "asf", "mpg", "mpeg", "m2ts", "3gp",
        "flv", "ogv",
    ];

    /// The kind of a file called `name`, by its extension; `None` when it is neither. A dot file
    /// (`.mp3`) has no extension.
    pub fn of_name(name: &OsStr) -> Option<MediaKind> {
        let extension = Path::new(name).extension()?;
        let is_in = |known: &[&str]| known.iter().any(|it| extension.eq_ignore_ascii_case(it));
        if is_in(&MediaKind::SOUNDS) {
            Some(MediaKind::Sound)
        } else {
            is_in(&MediaKind::VIDEOS).then_some(MediaKind::Video)
        }
    }
}

/// What a file says of itself.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Media {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u16>,
    /// Its place in the album.
    pub track: Option<u32>,
    pub length: Option<Duration>,
    /// The size a video shows in, turned as it says to show it.
    pub size: Option<(u32, u32)>,
    /// How many thousand bits a second of a sound takes.
    pub bitrate: Option<u32>,
    /// The picture of its album, or of the video, as a picture file.
    pub cover: Option<Vec<u8>>,
}

impl fmt::Debug for Media {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Media")
            .field("title", &self.title)
            .field("artist", &self.artist)
            .field("album", &self.album)
            .field("genre", &self.genre)
            .field("year", &self.year)
            .field("track", &self.track)
            .field("length", &self.length)
            .field("size", &self.size)
            .field("bitrate", &self.bitrate)
            .field("cover", &self.cover.as_ref().map(Vec::len))
            .finish()
    }
}

impl Media {
    /// Takes from `other` what this does not say.
    fn fill(&mut self, other: Media) {
        fn take<T>(mine: &mut Option<T>, theirs: Option<T>) {
            if mine.is_none() {
                *mine = theirs;
            }
        }
        take(&mut self.title, other.title);
        take(&mut self.artist, other.artist);
        take(&mut self.album, other.album);
        take(&mut self.genre, other.genre);
        take(&mut self.year, other.year);
        take(&mut self.track, other.track);
        take(&mut self.length, other.length);
        take(&mut self.size, other.size);
        take(&mut self.bitrate, other.bitrate);
        take(&mut self.cover, other.cover);
    }

    /// Without what cannot be.
    fn sound(mut self) -> Media {
        self.length = self
            .length
            .filter(|length| !length.is_zero() && *length <= LONGEST);
        self.size = self.size.filter(|(width, height)| {
            (1..=65_535).contains(width) && (1..=65_535).contains(height)
        });
        self.year = self.year.filter(|year| (1000..=9999).contains(year));
        self.track = self.track.filter(|track| (1..=9999).contains(track));
        self.bitrate = self.bitrate.filter(|rate| (1..=100_000).contains(rate));
        self.cover = self.cover.filter(|cover| !cover.is_empty());
        self
    }
}

/// What the first bytes of a file say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holds {
    /// MP4, `QuickTime` and their kin.
    Boxes,
    /// Matroska and `WebM`.
    Matroska,
    Avi,
    Wave,
    /// WMA and WMV.
    Asf,
    /// Anything else: a song of another kind, or nothing that is known here.
    Other,
}

impl Holds {
    fn of(first: &[u8]) -> Holds {
        let at = |at: usize, what: &[u8]| first.get(at..).is_some_and(|it| it.starts_with(what));
        let kinds = [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip"];
        if at(0, &matroska::MAGIC) {
            Holds::Matroska
        } else if at(0, &asf::HEADER) {
            Holds::Asf
        } else if at(0, b"RIFF") && at(8, b"AVI ") {
            Holds::Avi
        } else if (at(0, b"RIFF") || at(0, b"RF64")) && at(8, b"WAVE") {
            Holds::Wave
        } else if kinds.iter().any(|kind| at(4, *kind)) {
            Holds::Boxes
        } else {
            Holds::Other
        }
    }
}

/// What the file called `name` says of itself, which is `length` bytes long and read in this `way`.
pub fn media(
    from: &mut (impl Read + Seek),
    length: u64,
    name: &OsStr,
    way: Way,
    cancel: &CancelToken,
) -> Media {
    let is_far = way == Way::FromStart && length > MOST_READ;
    let limit = Limit {
        most: MOST_READ,
        latest: LONGEST_READ,
        reach: if is_far { NEAR } else { u64::MAX },
    };
    said(&mut Bounded::new(from, length, limit, cancel), name, true)
}

/// What the file `from`, called `name`, says of itself, and only `with_cover` with the picture of the
/// album, which is most of what is read.
pub(crate) fn said<R: Read + Seek>(
    from: &mut Bounded<'_, R>,
    name: &OsStr,
    with_cover: bool,
) -> Media {
    let holds = Holds::of(&from.first(16));
    let mut media = Media::default();
    // What cannot be is asked of the next reader, if there is one.
    let mut add = |found: Option<Media>| media.fill(found.unwrap_or_default().sound());
    match holds {
        Holds::Boxes => {
            add(guarded(|| boxes::read(from)));
            add(guarded(|| tags::of_boxes(from, with_cover)));
        }
        Holds::Matroska => add(guarded(|| matroska::read(from, with_cover))),
        Holds::Avi => add(guarded(|| riff::read(from))),
        Holds::Wave => {
            add(guarded(|| tags::of_wave(from, with_cover)));
            add(guarded(|| riff::read(from)));
        }
        Holds::Asf => add(guarded(|| asf::read(from))),
        Holds::Other => {
            if MediaKind::of_name(name) == Some(MediaKind::Sound) {
                add(guarded(|| tags::of_song(from, name, with_cover)));
            }
        }
    }
    // Of a video it would be that of its sound, or of both.
    if media.size.is_some() {
        media.bitrate = None;
    }
    media
}
