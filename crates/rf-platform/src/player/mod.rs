//! Plays a sound or a video with what the system plays them with (PRD VIEW-03), without a window of
//! its own: the pictures of a video come as pixels ([`Player::frame`]), and the sound goes where the
//! system's does.
//!
//! - **Windows:** the Media Engine of Media Foundation. It is given the bytes of the open file and
//!   not its name, so the file can be moved and deleted while it plays, and what it plays opens no
//!   other file and no address. A thread of the player's own talks to it. The N editions of Windows
//!   have no Media Foundation ([`NoPlay::NoFeature`]): it is looked for when the first player opens.
//! - **macOS:** `AVPlayer`, which is the main thread's: [`Player::open`] is called there. A video
//!   may refer to nothing outside its file.
//! - **Elsewhere** (Linux, which is for development): there is no player ([`exists`]).
//!
//! No call waits: a player opens, seeks and ends behind the caller's back, and [`Player::now`] says
//! how far it is. Dropping it ends it.

use std::fmt;
use std::path::Path;
use std::time::Duration;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(windows)]
mod windows;

/// The longest side a picture of a video comes in: a larger one is made smaller.
pub const MAX_SIDE: u32 = 1280;

/// Whether this system has a player at all.
pub const fn exists() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// How a player begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Start {
    /// It plays as soon as it can; otherwise it waits at `at`.
    pub playing: bool,
    pub at: Duration,
    /// 0 to 1.
    pub volume: f32,
    pub muted: bool,
}

/// How far a player is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Now {
    pub stage: Stage,
    pub playing: bool,
    pub at: Duration,
    /// `None` while it is not known, and for what has no end.
    pub length: Option<Duration>,
    /// The size of the pictures as they are to be shown; `None` for a sound.
    pub video: Option<(u32, u32)>,
    /// It has a sound that is not heard: there is no device for it.
    pub silent: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Opening,
    Ready,
    /// It played to its end, and waits there.
    Ended,
    Failed(NoPlay),
}

/// Why nothing plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPlay {
    /// The system comes without its player (the N editions of Windows).
    NoFeature,
    /// The system has nothing that reads such a file, or what is in it.
    NoCodec,
    /// It is only a sound, and there is no device to hear it on.
    NoSoundDevice,
    /// The user may not read the file.
    NotAllowed,
    /// The file cannot be read, or is damaged.
    Broken,
    /// The file is not there.
    Gone,
}

/// A picture of a video: `width` × `height` of RGBA, 4 bytes each, row by row from the top. Nothing
/// shines through.
#[derive(Clone, PartialEq, Eq)]
pub struct PlayerFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl fmt::Debug for PlayerFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlayerFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// A sound or a video that plays, or could. It is its thread's (the main one, on macOS).
pub struct Player(imp::Player);

impl Player {
    /// Opens the file at `path`. What goes wrong shows in [`Player::now`].
    pub fn open(path: &Path, start: Start) -> Player {
        Player(imp::Player::open(path, start))
    }

    /// Goes on, or begins anew after the end.
    pub fn play(&self) {
        self.0.play();
    }

    pub fn pause(&self) {
        self.0.pause();
    }

    /// Goes to `at`, playing or not as before.
    pub fn seek(&self, at: Duration) {
        self.0.seek(at);
    }

    /// 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        self.0.set_volume(volume.clamp(0.0, 1.0));
    }

    pub fn set_muted(&self, muted: bool) {
        self.0.set_muted(muted);
    }

    pub fn now(&self) -> Now {
        self.0.now()
    }

    /// The system's own number for what went wrong last, for a log: `Now` says what it means.
    pub fn code(&self) -> Option<i64> {
        self.0.code()
    }

    /// The picture that is to show now, when it is another one than the last this gave.
    pub fn frame(&self) -> Option<PlayerFrame> {
        self.0.frame()
    }
}

impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player")
            .field("now", &self.now())
            .finish_non_exhaustive()
    }
}

/// `seconds` as a player counts them; `None` when it does not know them.
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(
        dead_code,
        reason = "used where the system has a player; tested on every OS"
    )
)]
fn length_of(seconds: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|length| !length.is_zero())
}

/// The pixels of a picture as a system gives them: rows of `stride` bytes, each with `width` pixels
/// of blue, green, red and a byte that says nothing.
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(
        dead_code,
        reason = "used where the system has a player; tested on every OS"
    )
)]
#[derive(Clone, Copy)]
struct Bgrx<'a> {
    bytes: &'a [u8],
    stride: usize,
    width: usize,
    height: usize,
}

#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(
        dead_code,
        reason = "used where the system has a player; tested on every OS"
    )
)]
impl Bgrx<'_> {
    /// The picture, turned `quarters` times to the right; `None` when the bytes are fewer than its
    /// size says.
    fn frame(self, quarters: u8) -> Option<PlayerFrame> {
        let Bgrx {
            bytes,
            stride,
            width,
            height,
        } = self;
        let row = width.checked_mul(4)?;
        let all = row.checked_mul(height)?;
        if all == 0 || stride < row || bytes.len() < stride.checked_mul(height - 1)? + row {
            return None;
        }
        let mut rgba = Vec::with_capacity(all);
        let pixel = |x: usize, y: usize| {
            let at = y * stride + x * 4;
            [bytes[at + 2], bytes[at + 1], bytes[at], u8::MAX]
        };
        let (wide, high) = if quarters.is_multiple_of(2) {
            (width, height)
        } else {
            (height, width)
        };
        for y in 0..high {
            match quarters % 4 {
                0 => rgba.extend((0..wide).flat_map(|x| pixel(x, y))),
                1 => rgba.extend((0..wide).flat_map(|x| pixel(y, height - 1 - x))),
                2 => rgba.extend((0..wide).flat_map(|x| pixel(width - 1 - x, height - 1 - y))),
                _ => rgba.extend((0..wide).flat_map(|x| pixel(width - 1 - y, x))),
            }
        }
        Some(PlayerFrame {
            width: u32::try_from(wide).ok()?,
            height: u32::try_from(high).ok()?,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two rows of three pixels, each with its number for red, and 8 bytes more in a row than they
    /// take.
    fn numbered() -> Vec<u8> {
        (0..2_u8)
            .flat_map(|y| {
                let pixels = (0..3_u8).flat_map(move |x| [7, 8, y * 3 + x, 0]);
                pixels.chain([99; 8])
            })
            .collect()
    }

    fn turned(quarters: u8) -> (u32, u32, Vec<u8>) {
        let bytes = numbered();
        let rows = Bgrx {
            bytes: &bytes[..32],
            stride: 20,
            width: 3,
            height: 2,
        };
        let frame = rows.frame(quarters).expect("a whole picture");
        assert!(frame.rgba.chunks(4).all(|p| p[1..] == [8, 7, 255]));
        let reds = frame.rgba.chunks(4).map(|p| p[0]).collect();
        (frame.width, frame.height, reds)
    }

    #[test]
    fn a_picture_is_turned_to_the_right() {
        assert_eq!(turned(0), (3, 2, vec![0, 1, 2, 3, 4, 5]));
        assert_eq!(turned(1), (2, 3, vec![3, 0, 4, 1, 5, 2]));
        assert_eq!(turned(2), (3, 2, vec![5, 4, 3, 2, 1, 0]));
        assert_eq!(turned(3), (2, 3, vec![2, 5, 1, 4, 0, 3]));
    }

    #[test]
    fn a_picture_with_fewer_bytes_than_its_size_is_none() {
        let bytes = numbered();
        let whole = Bgrx {
            bytes: &bytes[..32],
            stride: 20,
            width: 3,
            height: 2,
        };
        assert!(whole.frame(0).is_some());
        let short = Bgrx {
            bytes: &bytes[..31],
            ..whole
        };
        assert_eq!(short.frame(0), None);
        assert_eq!(
            Bgrx {
                stride: 11,
                ..whole
            }
            .frame(0),
            None
        );
        assert_eq!(Bgrx { height: 0, ..whole }.frame(0), None);
        assert_eq!(
            Bgrx {
                width: usize::MAX,
                ..whole
            }
            .frame(0),
            None
        );
    }

    #[test]
    fn a_length_that_is_none_is_not_known() {
        assert_eq!(length_of(2.5), Some(Duration::from_millis(2500)));
        for none in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(length_of(none), None);
        }
    }
}
