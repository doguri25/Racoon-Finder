//! The tags of a song, by `lofty`.

use std::ffi::OsStr;
use std::io::{Read, Seek};
use std::path::Path;

use lofty::config::{GlobalOptions, ParseOptions, ParsingMode, apply_global_options};
use lofty::file::{AudioFile as _, FileType, TaggedFile, TaggedFileExt as _};
use lofty::picture::{MimeType, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor as _, ItemKey, Tag, TagType};

use super::{LARGEST_COVER, Media, words};
use crate::bounded::Bounded;

/// The tags of a song in MP4's boxes, and of a video in them, which has perhaps no sound.
pub(super) fn of_boxes<R: Read + Seek>(from: &mut Bounded<'_, R>, with_cover: bool) -> Media {
    read(from, FileType::Mp4, true, with_cover)
        .or_else(|| read(from, FileType::Mp4, false, with_cover))
        .unwrap_or_default()
}

pub(super) fn of_wave<R: Read + Seek>(from: &mut Bounded<'_, R>, with_cover: bool) -> Media {
    read(from, FileType::Wav, true, with_cover).unwrap_or_default()
}

/// The tags of a song called `name`, of the kind its bytes say, or else its name.
pub(super) fn of_song<R: Read + Seek>(
    from: &mut Bounded<'_, R>,
    name: &OsStr,
    with_cover: bool,
) -> Media {
    from.go_to(0);
    let told = Probe::new(&mut *from)
        .guess_file_type()
        .ok()
        .and_then(|probe| probe.file_type());
    let named = || FileType::from_ext(Path::new(name).extension()?);
    told.or_else(named)
        .and_then(|kind| {
            read(from, kind, true, with_cover).or_else(|| read(from, kind, false, with_cover))
        })
        .unwrap_or_default()
}

/// What `lofty` reads in a file of `kind`, how long the song is only when it is `timed`.
fn read<R: Read + Seek>(
    from: &mut Bounded<'_, R>,
    kind: FileType,
    timed: bool,
    with_cover: bool,
) -> Option<Media> {
    let most = usize::try_from(LARGEST_COVER).unwrap_or(usize::MAX);
    // They are this thread's.
    apply_global_options(
        GlobalOptions::new()
            .allocation_limit(most)
            .use_custom_resolvers(false),
    );
    from.go_to(0);
    let options = ParseOptions::new()
        .parsing_mode(ParsingMode::Relaxed)
        .read_properties(timed)
        .read_cover_art(with_cover);
    let file = Probe::with_file_type(from, kind)
        .options(options)
        .read()
        .ok()?;
    let mut media = Media::default();
    if timed {
        let properties = file.properties();
        media.length = Some(properties.duration());
        media.bitrate = properties.audio_bitrate();
    }
    for tag in in_order(&file) {
        media.fill(of(tag));
    }
    Some(media)
}

/// The tags of `file`, the one that says most first: an older kind cuts its words short.
fn in_order(file: &TaggedFile) -> Vec<&Tag> {
    let mut tags: Vec<&Tag> = file.tags().iter().collect();
    let own = file.primary_tag_type();
    tags.sort_by_key(|tag| match tag.tag_type() {
        kind if kind == own => 0,
        TagType::Id3v1 => 2,
        _ => 1,
    });
    tags
}

fn of(tag: &Tag) -> Media {
    // Only these leave it open how their letters are kept.
    let old = matches!(tag.tag_type(), TagType::Id3v1 | TagType::Id3v2);
    let line = |text: &str| {
        if old {
            words::line(&words::of_latin(text))
        } else {
            words::line(text)
        }
    };
    let dates = [
        ItemKey::RecordingDate,
        ItemKey::Year,
        ItemKey::ReleaseDate,
        ItemKey::OriginalReleaseDate,
    ];
    Media {
        title: tag.title().and_then(|it| line(&it)),
        artist: tag.artist().and_then(|it| line(&it)),
        album: tag.album().and_then(|it| line(&it)),
        genre: tag.genre().and_then(|it| line(&it)),
        year: dates
            .into_iter()
            .find_map(|key| words::year(tag.get_string(key)?)),
        track: tag
            .track()
            .or_else(|| words::track(tag.get_string(ItemKey::TrackNumber)?)),
        cover: cover(tag),
        ..Media::default()
    }
}

/// The picture of the front of the album, or else the first there is. One that is only told where
/// to find is none: nothing is fetched.
fn cover(tag: &Tag) -> Option<Vec<u8>> {
    let is_here = |mime: Option<&MimeType>| mime.is_none_or(|mime| mime.as_str() != "-->");
    let mut pictures: Vec<_> = tag
        .pictures()
        .iter()
        .filter(|picture| is_here(picture.mime_type()) && !picture.data().is_empty())
        .collect();
    pictures.sort_by_key(|picture| picture.pic_type() != PictureType::CoverFront);
    pictures.first().map(|picture| picture.data().to_vec())
}
