//! The ways to make a song or a video of a file.

use std::time::Duration;

use super::holds::{Holds, Stream};
use crate::{Kind, MediaFormat, NotMade, What};

/// How much of a video a GIF shows.
pub(super) const GIF: Duration = Duration::from_secs(15);

/// The encoders of H.264 that are tried, the ones of the system first: those use its chip. The last
/// makes an older kind of video, which plays in as many places.
pub(super) const H264: [&str; 5] = [
    "h264_videotoolbox",
    "h264_mf",
    "libx264",
    "libopenh264",
    "mpeg4",
];
const AAC: [&str; 3] = ["aac", "aac_at", "aac_mf"];
const MP3: [&str; 3] = ["libmp3lame", "mp3_mf", "libshine"];
/// The rates of an MP3 file, in thousand bits a second.
const RATES: [u64; 11] = [192, 160, 128, 112, 96, 80, 64, 56, 48, 40, 32];

/// What turns the numbers of a picture with more light than a screen has into those of a screen: a white
/// sheet of paper gets as bright as it is in other videos, and only what shines is made darker.
const FOR_SCREENS: &str = "zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,\
                           tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p";
/// The filters in it, which not every program has.
const OF_LIGHT: [&str; 2] = ["zscale", "tonemap"];
/// How such a video says that it is for a screen then.
const IS_FOR_SCREENS: &str = "-color_primaries bt709 -color_trc bt709 -colorspace bt709";

/// One way to make a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Try {
    /// The encoders it takes, and the filters that not every program has.
    pub encoders: Vec<&'static str>,
    pub filters: &'static [&'static str],
    /// What is said before the source, and after it.
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// How long what it makes plays, when that is known.
    pub length: Option<Duration>,
    /// Whether it is as long as the whole file; the sound of a video may end sooner.
    pub is_whole: bool,
    /// The most bytes it may make, and how many it makes, when that is known.
    pub most: Option<u64>,
    pub bytes: Option<u64>,
    /// Whether something of the source is left out that would have a place there.
    pub is_partial: bool,
}

/// Puts `words`, which are parted by spaces, at the end of `to`.
fn add(to: &mut Vec<String>, words: &str) {
    to.extend(words.split(' ').map(str::to_owned));
}

/// The ways to make `what` of a file that `holds` this and has so many `bytes`, the best first, and how
/// the name of what is made ends.
pub(super) fn tries(
    what: &What,
    kind: Kind,
    holds: &Holds,
    bytes: u64,
) -> Result<(&'static str, Vec<Try>), NotMade> {
    let sound = holds.sound.as_ref().ok_or(NotMade::Nothing);
    let video = holds.video.as_ref().ok_or(NotMade::Nothing);
    Ok(match what {
        What::Media(MediaFormat::Mp3) => (".mp3", mp3(holds, sound?, None)),
        What::Media(MediaFormat::M4a) => (".m4a", m4a(holds, sound?, None)),
        What::Media(MediaFormat::Wav) => (".wav", vec![wav(holds, sound?)]),
        What::Media(MediaFormat::Flac) => (".flac", flac(holds, sound?)),
        What::Media(MediaFormat::Mp4) => (".mp4", mp4(holds, video?)),
        What::Media(MediaFormat::Gif) => (".gif", vec![gif(holds, video?)]),
        // It is so small already.
        What::Smaller {
            at_most: Some(most),
        } if bytes <= *most => return Err(NotMade::NotSmaller),
        What::Smaller { at_most } => {
            let most = at_most.unwrap_or(u64::MAX).min(bytes.saturating_sub(1));
            let bits = bits_a_second(most, bytes, holds)?;
            if kind == Kind::Video {
                (".mp4", smaller_video(holds, video?, bits, most)?)
            } else {
                smaller_sound(holds, sound?, bits, most)?
            }
        }
        _ => return Err(NotMade::Nothing),
    })
}

/// How many bits a second may take so that no more than `most` bytes come of it, and clearly fewer than
/// the `bytes` there are.
fn bits_a_second(most: u64, bytes: u64, holds: &Holds) -> Result<u64, NotMade> {
    let millis = holds.length.map_or(0, |it| it.as_millis());
    let goal = u128::from((most / 20 * 19).min(bytes / 5 * 4));
    let bits = (goal * 8 * 1000).checked_div(millis);
    // Without its length nobody knows.
    let bits = bits.ok_or(NotMade::NotSmaller)?;
    Ok(u64::try_from(bits).unwrap_or(u64::MAX))
}

/// The song of `holds` with its tags, and with its picture where the kind of file has a place for one.
fn song(holds: &Holds, sound: &Stream, cover: bool) -> Vec<String> {
    let mut after = Vec::new();
    add(&mut after, &format!("-map 0:{}", sound.index));
    if holds.format == "ogg" {
        // There the tags are those of the sound, not of the file.
        add(&mut after, &format!("-map_metadata 0:s:{}", sound.index));
    }
    if cover && let Some(cover) = &holds.cover {
        let picture = format!(
            "-map 0:{} -c:v copy -disposition:v:0 attached_pic",
            cover.index
        );
        add(&mut after, &picture);
    }
    after
}

/// The ways to make a song of `holds` with one of `encoders`, whose words are `with`: with its picture,
/// and without it when that is refused.
fn songs(
    holds: &Holds,
    sound: &Stream,
    encoders: &[&'static str],
    with: &str,
    most: Option<u64>,
) -> Vec<Try> {
    let covers: &[bool] = if holds.cover.is_some() {
        &[true, false]
    } else {
        &[false]
    };
    let mut tries = Vec::new();
    for encoder in encoders {
        for cover in covers {
            let mut after = song(holds, sound, *cover);
            add(&mut after, &format!("-c:a {encoder} {with}"));
            tries.push(Try {
                encoders: if *encoder == "copy" {
                    Vec::new()
                } else {
                    vec![encoder]
                },
                after,
                length: holds.length,
                is_whole: holds.video.is_none(),
                most,
                is_partial: *cover != covers[0] || !holds.more_sounds.is_empty(),
                ..Try::default()
            });
        }
    }
    tries
}

/// The same with one of `encoders` at `rate`; what is a song of this `codec` already is copied when
/// there is no rate.
fn songs_at(
    holds: &Holds,
    sound: &Stream,
    (codec, encoders): (&str, &[&'static str]),
    rate: Option<(u64, u64)>,
    end: &str,
) -> Vec<Try> {
    let mut tries = Vec::new();
    if rate.is_none() && sound.codec == codec {
        tries.extend(songs(holds, sound, &["copy"], end, None));
    }
    let (rate, most) = rate.map_or((192, None), |(rate, most)| (rate, Some(most)));
    let with = format!("-b:a {rate}k {end}");
    tries.extend(songs(holds, sound, encoders, &with, most));
    tries
}

fn mp3(holds: &Holds, sound: &Stream, rate: Option<(u64, u64)>) -> Vec<Try> {
    // The third version of its tags is the one that every player reads.
    let end = "-id3v2_version 3 -f mp3";
    songs_at(holds, sound, ("mp3", &MP3), rate, end)
}

fn m4a(holds: &Holds, sound: &Stream, rate: Option<(u64, u64)>) -> Vec<Try> {
    let end = "-movflags +faststart -f ipod";
    songs_at(holds, sound, ("aac", &AAC), rate, end)
}

fn wav(holds: &Holds, sound: &Stream) -> Try {
    let (encoder, size) = if sound.is_deep() {
        ("pcm_s24le", 3)
    } else {
        ("pcm_s16le", 2)
    };
    let millis = holds.length.map(|it| it.as_millis());
    let millis = millis.and_then(|it| u64::try_from(it).ok());
    let bytes = sound.samples().zip(millis);
    let bytes = bytes.map(|(samples, millis)| samples.saturating_mul(size * millis) / 1000);
    let mut after = song(holds, sound, false);
    // Past 4 GB the lengths in it need more room.
    add(&mut after, &format!("-c:a {encoder} -rf64 auto -f wav"));
    Try {
        encoders: vec![encoder],
        after,
        length: holds.length,
        is_whole: holds.video.is_none(),
        bytes,
        is_partial: !holds.more_sounds.is_empty(),
        ..Try::default()
    }
}

fn flac(holds: &Holds, sound: &Stream) -> Vec<Try> {
    // Of what was packed with losses it would keep 24 bits that say nothing.
    let with = if sound.is_deep() {
        "-f flac"
    } else {
        "-sample_fmt s16 -f flac"
    };
    songs(holds, sound, &["flac"], with, None)
}

/// Even sizes, which H.264 asks for. The program has turned the picture before, as the file says.
const EVEN: &str = "scale='max(2,trunc(iw/2)*2)':'max(2,trunc(ih/2)*2)'";

fn mp4(holds: &Holds, video: &Stream) -> Vec<Try> {
    let sounds = holds.sounds();
    let mut tries = Vec::new();
    let as_it_is = |tag: &str| {
        let heard = Heard {
            sounds: &sounds,
            how: "-b:a 192k",
            stays: true,
        };
        let seen = Seen {
            how: format!("-c:v copy{tag}"),
            ..Seen::default()
        };
        video_with(holds, video, &seen, &heard, None)
    };
    if video.codec == "h264" && video.is("yuv420p") {
        tries.extend(as_it_is(""));
    }
    for encoder in H264 {
        let how = match encoder {
            "libx264" => "-crf 20 -preset medium".to_owned(),
            "mpeg4" => "-q:v 3".to_owned(),
            // They make very little of a video that no rate is given for.
            _ => format!("-b:v {}", video.good_rate()),
        };
        let heard = Heard {
            sounds: &sounds,
            how: "-b:a 192k",
            stays: false,
        };
        let seen = Seen::by(encoder, &how, EVEN, video);
        tries.extend(video_with(holds, video, &seen, &heard, None));
    }
    // Rather one that not every player shows than one that is dull. This is how most of them find it.
    if video.codec == "hevc" && video.is_bright() {
        tries.extend(as_it_is(" -tag:v hvc1"));
    }
    tries
}

/// How the pictures of a video are made.
#[derive(Default)]
struct Seen {
    encoder: Option<&'static str>,
    how: String,
    filters: Option<String>,
    /// Those of them that not every program has.
    rare: &'static [&'static str],
}

impl Seen {
    /// By `encoder` with its words `how`, and with `filters`, of those of `video`.
    fn by(encoder: &'static str, how: &str, filters: &str, video: &Stream) -> Seen {
        let mut seen = Seen {
            encoder: Some(encoder),
            how: format!("-c:v {encoder} {how} -pix_fmt yuv420p"),
            filters: Some(filters.to_owned()),
            rare: &[],
        };
        if video.is_bright() {
            // The size comes first: this takes long for each pixel.
            seen.filters = Some(format!("{filters},{FOR_SCREENS}"));
            seen.rare = &OF_LIGHT;
            seen.how = format!("{} {IS_FOR_SCREENS}", seen.how);
        }
        seen
    }
}

/// How the sounds of a video are made.
struct Heard<'a> {
    sounds: &'a [&'a Stream],
    how: &'a str,
    /// Whether those that play everywhere stay as they are.
    stays: bool,
}

/// The ways to make a video of `holds` as it says, with what is written under it. When that is refused
/// it is left out, and then all sounds but the first: a phone may add one that no program knows.
fn video_with(
    holds: &Holds,
    video: &Stream,
    seen: &Seen,
    heard: &Heard<'_>,
    most: Option<u64>,
) -> Vec<Try> {
    let mut start = Vec::new();
    add(&mut start, &format!("-map 0:{} {}", video.index, seen.how));
    if let Some(filters) = &seen.filters {
        start.push("-vf".to_owned());
        start.push(filters.clone());
    }
    let maps = |all: &[&Stream]| -> String {
        let maps = all.iter().map(|it| format!("-map 0:{} ", it.index));
        maps.collect()
    };
    let texts: Vec<&Stream> = holds.words.iter().filter(|it| it.is_text()).collect();
    let mut takes = vec![(heard.sounds, &texts[..])];
    if !texts.is_empty() {
        takes.push((heard.sounds, &[]));
    }
    if heard.sounds.len() > 1 {
        takes.push((&heard.sounds[..1], &[]));
    }

    let mut all = Vec::new();
    let mut one = |encoder: Option<&'static str>, (sounds, texts): (&[&Stream], &[&Stream])| {
        let how = match encoder {
            Some(encoder) => format!("-c:a {encoder} {} ", heard.how),
            None if sounds.is_empty() => String::new(),
            None => "-c:a copy ".to_owned(),
        };
        let written = if texts.is_empty() {
            String::new()
        } else {
            format!("{}-c:s mov_text ", maps(texts))
        };
        let sounded = maps(sounds);
        let mut after = start.clone();
        add(
            &mut after,
            &format!("{sounded}{how}{written}-movflags +faststart -f mp4"),
        );
        all.push(Try {
            encoders: seen.encoder.into_iter().chain(encoder).collect(),
            filters: seen.rare,
            after,
            length: holds.length,
            is_whole: true,
            most,
            // Words that are pictures have no place in an MP4.
            is_partial: sounds.len() < holds.sounds().len() || texts.len() < holds.words.len(),
            ..Try::default()
        });
    };
    let stays = |sounds: &[&Stream]| heard.stays && sounds.iter().all(|it| it.codec == "aac");
    for take in takes {
        if take.0.is_empty() || stays(take.0) {
            one(None, take);
            continue;
        }
        for encoder in AAC {
            one(Some(encoder), take);
        }
    }
    all
}

/// The first seconds, with the colors that they have most.
fn gif(holds: &Holds, video: &Stream) -> Try {
    let mut one = Try {
        encoders: vec!["gif"],
        length: Some(holds.length.map_or(GIF, |it| it.min(GIF))),
        ..Try::default()
    };
    add(&mut one.before, &format!("-t {}", GIF.as_secs()));
    add(&mut one.after, &format!("-map 0:{} -vf", video.index));
    let light = if video.is_bright() {
        one.filters = &OF_LIGHT;
        // That takes even sizes only.
        format!(",{EVEN},{FOR_SCREENS}")
    } else {
        String::new()
    };
    // All pictures are kept until their colors are known, so a tall one is made smaller too.
    one.after.push(format!(
        "fps=12,scale='min(480,iw)':'min(960,ih)':force_original_aspect_ratio=decrease\
         :flags=lanczos{light},split[a][b];[a]palettegen[p];[b][p]paletteuse"
    ));
    add(&mut one.after, "-c:v gif -loop 0 -f gif");
    one
}

fn smaller_sound(
    holds: &Holds,
    sound: &Stream,
    bits: u64,
    most: u64,
) -> Result<(&'static str, Vec<Try>), NotMade> {
    let mut rates = RATES
        .iter()
        .filter(|rate| **rate * 1000 <= bits)
        .take(2)
        .peekable();
    if rates.peek().is_none() {
        return Err(NotMade::NotSmaller);
    }
    let is_mp3 = sound.codec == "mp3";
    let make = if is_mp3 { mp3 } else { m4a };
    let mut tries: Vec<Try> = rates
        .flat_map(|rate| make(holds, sound, Some((*rate, most))))
        .collect();
    // One encoder after the other, each with both rates.
    let encoders: &[&str] = if is_mp3 { &MP3 } else { &AAC };
    tries.sort_by_key(|it| {
        encoders
            .iter()
            .position(|encoder| it.encoders == [*encoder])
    });
    Ok((if is_mp3 { ".mp3" } else { ".m4a" }, tries))
}

fn smaller_video(holds: &Holds, video: &Stream, bits: u64, most: u64) -> Result<Vec<Try>, NotMade> {
    let rate = (bits / 8).clamp(32_000, 128_000);
    let mut sounds = holds.sounds();
    // The pictures get most of the room: where the other sounds would take too much, the first stays.
    if sounds.len() as u64 * rate > bits / 3 {
        sounds.truncate(1);
    }
    // What holds it together takes a little too.
    let seen = (bits / 50 * 49).saturating_sub(sounds.len() as u64 * rate);
    let sides = match seen {
        3_000_000.. => [1920, 1280],
        700_000.. => [1280, 854],
        50_000.. => [854, 480],
        _ => return Err(NotMade::NotSmaller),
    };
    let sound = format!("-b:a {rate}");
    let mut tries = Vec::new();
    for encoder in H264 {
        for (side, rate) in [(sides[0], seen), (sides[1], seen / 20 * 17)] {
            let how = format!("-b:v {rate} -maxrate {rate} -bufsize {rate}");
            let filters = format!(
                "scale='min({side},iw)':'min({side},ih)':force_original_aspect_ratio=decrease,{EVEN}"
            );
            let seen = Seen::by(encoder, &how, &filters, video);
            let heard = Heard {
                sounds: &sounds,
                how: &sound,
                stays: false,
            };
            tries.extend(video_with(holds, video, &seen, &heard, Some(most)));
        }
    }
    Ok(tries)
}
