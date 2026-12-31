//! What is in a file, as the program says.

use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Holds {
    /// What the program calls its kind.
    pub format: String,
    pub length: Option<Duration>,
    /// Whether the program has reckoned that from how many bytes there are.
    pub is_guess: bool,
    /// The first of each.
    pub sound: Option<Stream>,
    pub video: Option<Stream>,
    /// The picture of an album, when it can stay as it is.
    pub cover: Option<Stream>,
    /// The sounds after the first: other languages, or what somebody says of a film.
    pub more_sounds: Vec<Stream>,
    /// What is written under the pictures of a video.
    pub words: Vec<Stream>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Stream {
    pub index: usize,
    pub codec: String,
    /// What else is said of it.
    pub says: Vec<String>,
}

impl Holds {
    pub fn sounds(&self) -> Vec<&Stream> {
        self.sound.iter().chain(&self.more_sounds).collect()
    }
}

impl Stream {
    /// Whether it is said to be `what`, whatever stands behind it: `yuv420p(tv, bt709)`.
    pub fn is(&self, what: &str) -> bool {
        let is_it = |it: &String| it.split(['(', ' ']).next() == Some(what);
        self.says.iter().any(is_it)
    }

    /// Whether a sound has more than 16 bits. What was packed with losses has as many as one likes.
    pub fn is_deep(&self) -> bool {
        self.is("s32") || self.is("s32p") || self.codec.starts_with("pcm_f")
    }

    /// Whether a video has more light than a screen shows: its numbers mean something else then.
    pub fn is_bright(&self) -> bool {
        let is_it = |it: &String| it.contains("smpte2084") || it.contains("arib-std-b67");
        self.says.iter().any(is_it)
    }

    /// Whether what is written under a video is text, and not pictures of it.
    pub fn is_text(&self) -> bool {
        const TEXTS: [&str; 6] = ["subrip", "ass", "ssa", "mov_text", "webvtt", "text"];
        TEXTS.contains(&self.codec.as_str())
    }

    /// How many numbers a second a sound is, when that is said.
    pub fn samples(&self) -> Option<u64> {
        let rate = |it: &String| it.strip_suffix(" Hz")?.parse::<u64>().ok();
        let rate = self.says.iter().find_map(rate)?;
        // `5.1(side)`: how many speakers there are, and one for the low.
        let ways = |it: &String| {
            let name = it.split('(').next()?;
            match name {
                "mono" => Some(1),
                "stereo" | "downmix" => Some(2),
                "quad" => Some(4),
                "hexagonal" => Some(6),
                "octagonal" => Some(8),
                name => match name.split_once(['.', ' ']) {
                    Some((count, "channels")) => count.parse().ok(),
                    Some((some, low)) => Some(some.parse::<u64>().ok()? + low.parse::<u64>().ok()?),
                    None => None,
                },
            }
        };
        Some(rate.saturating_mul(self.says.iter().find_map(ways)?))
    }

    /// The bits a second that a video of its size looks good with.
    pub fn good_rate(&self) -> u64 {
        let size = |it: &String| {
            let (width, height) = it.split(' ').next()?.split_once('x')?;
            Some((width.parse::<u64>().ok()?, height.parse::<u64>().ok()?))
        };
        let (width, height) = self.says.iter().find_map(size).unwrap_or((1920, 1080));
        let speed = |it: &String| it.strip_suffix(" fps")?.parse::<f64>().ok();
        let speed = self.says.iter().find_map(speed).unwrap_or(30.0);
        let speed: u64 = if speed > 40.0 { 60 } else { 30 };
        (width.saturating_mul(height).saturating_mul(speed) / 10).clamp(500_000, 40_000_000)
    }
}

/// Reads what the program says of a file that it is given with nothing to do.
pub(super) fn read_holds(text: &str) -> Holds {
    let mut holds = Holds::default();
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("Input #0, ") {
            rest.split_once(", from ")
                .unwrap_or((rest, ""))
                .0
                .clone_into(&mut holds.format);
        } else if let Some(rest) = line.strip_prefix("Duration: ") {
            holds.length = holds.length.or_else(|| read_time(rest.split(',').next()?));
        } else if line.starts_with('[') && line.contains("Estimating duration from bitrate") {
            holds.is_guess = true;
        } else if let Some((what, stream)) = read_stream(line) {
            let place = match what {
                // One of a kind that the program does not know comes last.
                "Audio" if holds.sound.is_some() || stream.codec == "none" => {
                    holds.more_sounds.push(stream);
                    continue;
                }
                "Audio" => &mut holds.sound,
                "Subtitle" => {
                    holds.words.push(stream);
                    continue;
                }
                "Video" if line.contains("(attached pic)") => {
                    if !["mjpeg", "png"].contains(&stream.codec.as_str()) {
                        continue;
                    }
                    &mut holds.cover
                }
                "Video" => &mut holds.video,
                _ => continue,
            };
            place.get_or_insert(stream);
        }
    }
    if holds.sound.is_none() && !holds.more_sounds.is_empty() {
        holds.sound = Some(holds.more_sounds.remove(0));
    }
    holds
}

/// `Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 128 kb/s`
fn read_stream(line: &str) -> Option<(&str, Stream)> {
    let rest = line.strip_prefix("Stream #0:")?;
    let digits = rest.find(|it: char| !it.is_ascii_digit())?;
    let index = rest[..digits].parse().ok()?;
    let (_, rest) = rest.split_once(": ")?;
    let (what, rest) = rest.split_once(": ")?;
    // The commas between brackets part nothing.
    let (mut says, mut deep) = (vec![String::new()], 0_usize);
    for letter in rest.chars() {
        match letter {
            '(' | '[' => deep += 1,
            ')' | ']' => deep = deep.saturating_sub(1),
            ',' if deep == 0 => {
                says.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(last) = says.last_mut() {
            last.push(letter);
        }
    }
    let mut says = says.into_iter().map(|it| it.trim().to_owned());
    let codec = says.next()?.split(' ').next()?.to_owned();
    let stream = Stream {
        index,
        codec,
        says: says.collect(),
    };
    Some((what, stream))
}

/// `00:03:25.48`; what is not known is `N/A`.
pub(super) fn read_time(text: &str) -> Option<Duration> {
    let mut parts = text.trim().split(':');
    let hours: u32 = parts.next()?.parse().ok()?;
    let minutes: u32 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    let whole = Duration::from_secs(u64::from(hours) * 3600 + u64::from(minutes) * 60);
    let length = whole.checked_add(Duration::try_from_secs_f64(seconds).ok()?)?;
    (!length.is_zero()).then_some(length)
}

/// How far it is, from a line of what it tells while it works. Older ones call the same number
/// `out_time_ms`, though it is of microseconds too.
pub(super) fn read_progress(line: &str) -> Option<Duration> {
    let (name, value) = line.trim().split_once('=')?;
    let is_time = name == "out_time_us" || name == "out_time_ms";
    is_time.then(|| value.parse().ok().map(Duration::from_micros))?
}
