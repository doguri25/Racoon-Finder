//! What songs and videos say of themselves. The files in `tests/media` are a tone and a red picture,
//! made for this with `ffmpeg`.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use rf_preview::media::{Media, MediaKind, Way, media};
use rf_vfs::CancelToken;

fn bytes(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
    fs::read(folder.join(name)).expect("the file is read")
}

fn said(bytes: &[u8], name: &str) -> Media {
    let length = u64::try_from(bytes.len()).expect("a size");
    let mut from = Cursor::new(bytes);
    let name = OsStr::new(name);
    media(&mut from, length, name, Way::Anywhere, &CancelToken::new())
}

fn of(name: &str) -> Media {
    said(&bytes(name), name)
}

#[track_caller]
fn is_about(length: Option<Duration>, seconds: f64) {
    let length = length.expect("a length").as_secs_f64();
    assert!((length - seconds).abs() < 0.2, "{length}");
}

#[test]
fn each_kind_of_sound_tells_its_tags() {
    for name in [
        "song.mp3",
        "song.m4a",
        "song.flac",
        "song.ogg",
        "song.opus",
        "song.wma",
        "song.wav",
    ] {
        let song = of(name);
        println!("{name}: {song:?}");
        assert_eq!(song.title.as_deref(), Some("봄날"), "{name}");
        assert_eq!(song.artist.as_deref(), Some("가수 하나"), "{name}");
        assert_eq!(song.album.as_deref(), Some("첫 앨범"), "{name}");
        assert_eq!(song.genre.as_deref(), Some("Ballad"), "{name}");
        assert_eq!(song.year, Some(2024), "{name}");
        assert_eq!(song.track, Some(3), "{name}");
        is_about(song.length, 1.0);
        assert_eq!(song.size, None, "{name}");
        assert!(song.bitrate.is_some(), "{name}");
    }
}

#[test]
fn the_cover_comes_with_the_song() {
    let cover = bytes("cover.jpg");
    for name in ["song.mp3", "song.m4a", "song.flac", "film.mkv"] {
        assert!(of(name).cover.as_ref() == Some(&cover), "{name}");
    }
    for name in ["song.ogg", "song.wma", "film.mp4"] {
        assert!(of(name).cover.is_none(), "{name}");
    }
}

#[test]
fn each_kind_of_video_tells_its_length_and_size() {
    for name in [
        "film.mp4",
        "film.mov",
        "film.mkv",
        "film.webm",
        "film.avi",
        "film.wmv",
    ] {
        let film = of(name);
        println!("{name}: {film:?}");
        assert_eq!(film.size, Some((160, 96)), "{name}");
        is_about(film.length, 2.0);
        if name != "film.mov" {
            assert_eq!(film.title.as_deref(), Some("바다"), "{name}");
            assert_eq!(film.artist.as_deref(), Some("감독"), "{name}");
        }
    }
}

#[test]
fn what_is_at_the_end_of_a_film_is_found() {
    let end = bytes("film-end.mp4");
    let place = |what: &[u8]| end.windows(4).position(|it| it == what);
    assert!(place(b"mdat") < place(b"moov"));
    let film = said(&end, "film.mp4");
    assert_eq!(film.size, Some((160, 96)));
    assert_eq!(film.title.as_deref(), Some("바다"));
    is_about(film.length, 2.0);
    // One that was made to be sent piece by piece says its size, and its length only perhaps.
    assert_eq!(of("pieces.mp4").size, Some((160, 96)));
}

/// A film with `EMPTY` bytes that say nothing after its first `head` bytes, and how far on it was
/// read.
struct Stretched {
    film: Vec<u8>,
    head: u64,
    at: u64,
    furthest: u64,
}

const EMPTY: u64 = 60 << 20;

impl Stretched {
    fn new(mut film: Vec<u8>, head: usize) -> Stretched {
        let size = u32::try_from(EMPTY + 8).expect("a box");
        let mut empty = size.to_be_bytes().to_vec();
        empty.extend(b"free");
        film.splice(head..head, empty);
        let head = u64::try_from(head + 8).expect("a small film");
        Stretched {
            film,
            head,
            at: 0,
            furthest: 0,
        }
    }

    fn said(&mut self, way: Way) -> Media {
        (self.at, self.furthest) = (0, 0);
        let length = u64::try_from(self.film.len()).expect("a small film") + EMPTY;
        media(self, length, OsStr::new("a.mp4"), way, &CancelToken::new())
    }
}

impl Read for Stretched {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let empty = self.head..self.head + EMPTY;
        let read = if empty.contains(&self.at) {
            let left = usize::try_from(empty.end - self.at).unwrap_or(usize::MAX);
            let read = to.len().min(left);
            to[..read].fill(0);
            read
        } else {
            let (at, end) = if self.at < self.head {
                (self.at, usize::try_from(self.head).expect("small"))
            } else {
                (self.at - EMPTY, self.film.len())
            };
            let at = usize::try_from(at).expect("small").min(end);
            (&self.film[at..end]).read(to)?
        };
        self.at += u64::try_from(read).expect("a size");
        self.furthest = self.furthest.max(self.at);
        Ok(read)
    }
}

impl Seek for Stretched {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let SeekFrom::Start(at) = to else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        self.at = at;
        Ok(at)
    }
}

#[test]
fn a_large_film_in_an_archive_is_read_near_its_start() {
    let first = |film: &[u8]| {
        let size = film.first_chunk().expect("a box");
        usize::try_from(u32::from_be_bytes(*size)).expect("small")
    };
    // What it says of itself is at its end: not worth the unpacking of all that is before it.
    let end = bytes("film-end.mp4");
    let head = first(&end);
    let mut film = Stretched::new(end, head);
    let all = film.said(Way::Anywhere);
    assert_eq!(all.size, Some((160, 96)));
    assert_eq!(all.title.as_deref(), Some("바다"));
    assert!(film.furthest > EMPTY);
    assert_eq!(film.said(Way::FromStart), Media::default());
    assert!(film.furthest < 5 << 20, "{}", film.furthest);

    // It is at its start: it says how long and how large it is.
    let start = bytes("film.mp4");
    let head = start.len();
    let mut film = Stretched::new(start, head);
    let near = film.said(Way::FromStart);
    assert_eq!(near.size, Some((160, 96)));
    is_about(near.length, 2.0);
    assert!(film.furthest < 5 << 20, "{}", film.furthest);
}

#[test]
fn a_film_that_is_turned_tells_the_size_it_shows_in() {
    assert_eq!(of("turned.mp4").size, Some((96, 160)));
}

/// `song.mp3` without its tag, and with an old one at its end.
fn with_old_tag(title: &[u8], artist: &[u8]) -> Vec<u8> {
    let song = bytes("song.mp3");
    let size = song[6..10]
        .iter()
        .fold(0, |size, byte| (size << 7) | usize::from(*byte));
    let mut song = song[10 + size..].to_vec();
    let mut tag = b"TAG".to_vec();
    for text in [title, artist, b"".as_slice()] {
        tag.extend(text);
        tag.resize(tag.len() + 30 - text.len(), 0);
    }
    tag.extend(b"1996");
    tag.resize(128, 0);
    song.extend(tag);
    song
}

#[test]
fn korean_tags_of_old_songs_are_read() {
    // 서른 즈음에, 김광석, as a PC of 1996 wrote them.
    let title = [
        0xbc, 0xad, 0xb8, 0xa5, 0x20, 0xc1, 0xee, 0xc0, 0xbd, 0xbf, 0xa1,
    ];
    let artist = [0xb1, 0xe8, 0xb1, 0xa4, 0xbc, 0xae];
    let song = said(&with_old_tag(&title, &artist), "song.mp3");
    assert_eq!(song.title.as_deref(), Some("서른 즈음에"));
    assert_eq!(song.artist.as_deref(), Some("김광석"));
    assert_eq!(song.year, Some(1996));

    // The newer tag of the same time, which calls the letters Latin-1.
    let mut song = b"ID3\x03\x00\x00\x00\x00\x00".to_vec();
    song.push(22);
    song.extend(b"TIT2\x00\x00\x00\x0c\x00\x00\x00");
    song.extend(title);
    song.extend(&with_old_tag(b"", b"")[..]);
    let song = said(&song, "song.mp3");
    assert_eq!(song.title.as_deref(), Some("서른 즈음에"));
}

#[test]
fn a_length_that_cannot_be_is_none() {
    // In a film of parts, that of its sound is as good as its own.
    let mut film = bytes("film.mp4");
    let place = |film: &[u8], what: &[u8]| film.windows(what.len()).position(|it| it == what);
    let head = place(&film, b"mvhd").expect("a head");
    // A part of a second that is none.
    film[head + 16..head + 20].fill(0);
    is_about(said(&film, "film.mp4").length, 2.0);
    // As long as the number can say.
    film[head + 16..head + 20].copy_from_slice(&1_u32.to_be_bytes());
    film[head + 20..head + 24].copy_from_slice(&0xffff_fff0_u32.to_be_bytes());
    is_about(said(&film, "film.mp4").length, 2.0);

    let mut film = bytes("film.mkv");
    let head = place(&film, &[0x44, 0x89, 0x88]).expect("a length") + 3;
    for never in [f64::MAX, f64::NAN, -1.0, 0.0, f64::INFINITY] {
        film[head..head + 8].copy_from_slice(&never.to_be_bytes());
        let film = said(&film, "film.mkv");
        assert_eq!(film.length, None, "{never}");
        assert_eq!(film.title.as_deref(), Some("바다"));
    }
}

#[test]
fn what_is_no_song_and_no_film_says_nothing() {
    let nothing = Media::default();
    for name in ["글.mp3", "글.mp4", "글.mkv", "글.txt"] {
        assert_eq!(said(b"This is no song.", name), nothing);
        assert_eq!(said(b"", name), nothing);
        assert_eq!(said(&[0; 5000], name), nothing);
    }
    // A film that is called a song is still a film.
    assert_eq!(said(&bytes("film.mkv"), "노래.mp3").size, Some((160, 96)));
}

/// Cut short anywhere, or with a byte changed, it says what it can and takes no time.
#[test]
fn a_damaged_file_says_what_it_can() {
    for name in [
        "song.mp3",
        "song.m4a",
        "song.flac",
        "song.ogg",
        "song.opus",
        "song.wma",
        "song.wav",
        "film.mp4",
        "film.mkv",
        "film.webm",
        "film.avi",
        "film.wmv",
    ] {
        let whole = bytes(name);
        for part in 0..24 {
            said(&whole[..whole.len() * part / 24], name);
        }
        let mut seed = 7_usize;
        for _ in 0..60 {
            let mut hurt = whole.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let at = (seed >> 33) % hurt.len().min(4000);
                hurt[at] = (seed >> 25).to_le_bytes()[0];
            }
            said(&hurt, name);
        }
    }
}

#[test]
fn a_name_tells_whether_it_is_to_hear_or_to_see() {
    let kind = |name: &str| MediaKind::of_name(OsStr::new(name));
    assert_eq!(kind("노래.MP3"), Some(MediaKind::Sound));
    assert_eq!(kind("a.b.webm"), Some(MediaKind::Video));
    for name in [".mp3", "mp3", "a.ts", "a.mts", "a.mp33", ""] {
        assert_eq!(kind(name), None, "{name}");
    }
}

/// A list that ends in the head of what is in it.
#[test]
fn a_part_that_has_no_room_is_not_there() {
    let mut film = b"RIFF\x40\0\0\0AVI LIST\x0a\0\0\0INFOINAM\x04\0\0\0name".to_vec();
    film.resize(200, 0);
    assert_eq!(said(&film, "film.avi"), Media::default());
}
