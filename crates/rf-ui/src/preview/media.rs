//! A sound or a video in the preview: what it says of itself, the picture of its album, and a
//! picture of a video, which the system makes.

use std::io::{Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_platform::thumbs::ThumbOutcome;
use rf_preview::media::{self, MediaKind, Way};
use rf_preview::{Limits, PictureKind, Pixels, guarded};
use rf_vfs::CancelToken;

use super::{MAX_SIDE, MediaPreview, PreviewContent, PreviewImage, picture, still};

/// How long the system may take for the picture of a video.
pub(super) const STILL_LATEST: Duration = Duration::from_secs(5);
/// How large it is asked for, in pixels on its long side.
pub(super) const STILL_SIDE: u32 = 1024;
/// How many calls the system may leave without an answer: no more are made until one has come.
const MOST_STUCK: usize = 3;
/// How often the wait for it looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(20);

/// The calls to the system that have not come back.
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// One of [`CALLS`], until it is dropped.
struct Call;

impl Call {
    fn begin() -> Option<Call> {
        let call = Call;
        // One too many ends as `call` is dropped.
        (CALLS.fetch_add(1, Ordering::AcqRel) < MOST_STUCK).then_some(call)
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        CALLS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The preview of the sound or the video at `path`, which `stream` holds (`length` bytes); `None`
/// when `cancel` stopped it. A file that says nothing of itself, or is damaged, still has one: it
/// may play all the same.
pub(super) fn media_preview(
    stream: &mut (impl Read + Seek),
    length: u64,
    kind: MediaKind,
    path: &VPath,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    let name = path.file_name().unwrap_or_default();
    let way = if path.as_local().is_some() {
        Way::Anywhere
    } else {
        Way::FromStart
    };
    let mut about = guarded(|| media::media(stream, length, name, way, cancel)).unwrap_or_default();
    // What it says it is comes from its bytes, whatever name the picture had.
    let cover = about
        .cover
        .take()
        .and_then(|bytes| picture(&bytes, PictureKind::Jpeg, Limits::PREVIEW, cancel).ok());
    if cancel.is_cancelled() {
        return None;
    }
    Some(PreviewContent::Media(Box::new(MediaPreview {
        kind,
        about,
        still: cover,
    })))
}

/// The picture of the file at `path` as `made` makes it, some `side` pixels on its long side, or
/// [`PreviewContent::Plain`] when it makes none within `latest`; `None` when `cancel` stopped the wait
/// for it. The call has a thread of its own: what it asks may never answer, and the previews go on.
pub(super) fn still_of(
    path: &VPath,
    made: impl Fn(&Path, u32) -> ThumbOutcome + Send + 'static,
    side: u32,
    latest: Duration,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    let none = Some(PreviewContent::Plain);
    let Some(path) = path.as_local().map(Path::to_path_buf) else {
        return none;
    };
    let since = Instant::now();
    // The calls for the videos before this one may still be out.
    let call = loop {
        match Call::begin() {
            Some(call) => break call,
            None if cancel.is_cancelled() => return None,
            None if since.elapsed() >= latest => return none,
            None => thread::sleep(LOOK),
        }
    };
    let (tell, told) = mpsc::channel();
    let started = thread::Builder::new()
        .name("rf-ui-still".to_owned())
        .spawn(move || {
            let outcome = guarded(|| made(&path, side));
            drop(call);
            let _ = tell.send(outcome);
        });
    if started.is_err() {
        return none;
    }
    loop {
        match told.recv_timeout(LOOK) {
            Ok(Some(ThumbOutcome::Made(thumb))) => {
                return image(&Pixels {
                    width: thumb.width,
                    height: thumb.height,
                    rgba: thumb.rgba,
                })
                .map(PreviewContent::Image)
                .or(none);
            }
            Ok(_) | Err(RecvTimeoutError::Disconnected) => return none,
            Err(RecvTimeoutError::Timeout) if cancel.is_cancelled() => return None,
            Err(RecvTimeoutError::Timeout) if since.elapsed() >= latest => return none,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// `pixels` as an image, when they are as many as they say and no more than a preview has.
fn image(pixels: &Pixels) -> Option<PreviewImage> {
    let bytes = u64::from(pixels.width) * u64::from(pixels.height) * 4;
    let whole = bytes > 0 && usize::try_from(bytes) == Ok(pixels.rgba.len());
    (whole && pixels.width.max(pixels.height) <= 2 * MAX_SIDE).then(|| still(pixels))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::io::Cursor;
    use std::sync::Mutex;

    use rf_platform::thumbs::Thumb;

    use super::*;

    /// The tests that count the calls take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn about(name: &str, bytes: &[u8]) -> MediaPreview {
        let kind = MediaKind::of_name(OsStr::new(name)).expect("a sound or a video");
        let length = u64::try_from(bytes.len()).expect("a small file");
        let mut from = Cursor::new(bytes);
        match media_preview(&mut from, length, kind, &at(name), &CancelToken::new()) {
            Some(PreviewContent::Media(media)) => *media,
            other => panic!("not {other:?}"),
        }
    }

    fn at(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    fn thumb(width: u32, height: u32) -> ThumbOutcome {
        let bytes = usize::try_from(width * height * 4).expect("a small picture");
        ThumbOutcome::Made(Thumb {
            width,
            height,
            rgba: vec![200; bytes],
        })
    }

    #[test]
    fn a_song_shows_its_names_and_the_picture_of_its_album() {
        let song = about(
            "song.mp3",
            include_bytes!("../../../rf-preview/tests/media/song.mp3"),
        );
        assert_eq!(song.kind, MediaKind::Sound);
        assert!(song.about.title.is_some());
        assert_eq!(song.about.cover, None, "it is made into the picture");
        let still = song.still.expect("the picture of its album");
        assert!(still.width > 0 && still.height > 0);
    }

    #[test]
    fn a_damaged_sound_still_has_a_preview() {
        let noise = about("noise.mp3", &[7; 4000]);
        assert_eq!((noise.about.title, noise.still), (None, None));
    }

    #[test]
    fn a_reading_that_was_stopped_has_none() {
        let stopped = CancelToken::new();
        stopped.cancel();
        let mut from = Cursor::new([7; 4000]);
        let path = at("a.mp3");
        let made = media_preview(&mut from, 4000, MediaKind::Sound, &path, &stopped);
        assert_eq!(made, None);
    }

    #[test]
    fn a_video_gets_the_picture_the_system_makes() {
        let _turn = TURN.lock();
        let go = CancelToken::new();
        let of = |outcome: fn() -> ThumbOutcome| {
            still_of(&at("a.mp4"), move |_, _| outcome(), 9, STILL_LATEST, &go)
        };
        match of(|| thumb(16, 9)) {
            Some(PreviewContent::Image(image)) => assert_eq!((image.width, image.height), (16, 9)),
            other => panic!("not {other:?}"),
        }
        // None, one that is no picture, and a call that panics.
        let none = Some(PreviewContent::Plain);
        assert_eq!(of(|| ThumbOutcome::None), none);
        let short = || {
            ThumbOutcome::Made(Thumb {
                width: 16,
                height: 9,
                rgba: vec![0; 12],
            })
        };
        assert_eq!(of(short), none);
        assert_eq!(of(|| panic!("the system's fault")), none);
        assert_eq!(CALLS.load(Ordering::Acquire), 0);
    }

    #[test]
    fn a_system_that_does_not_answer_holds_nothing_up() {
        let _turn = TURN.lock();
        let (release, held) = mpsc::channel::<()>();
        let held = std::sync::Arc::new(Mutex::new(held));
        let short = Duration::from_millis(60);
        let ask = |cancel: &CancelToken| {
            let held = std::sync::Arc::clone(&held);
            let stuck = move |_: &Path, _: u32| {
                let _ = held.lock().map(|held| held.recv());
                ThumbOutcome::None
            };
            still_of(&at("a.mp4"), stuck, 9, short, cancel)
        };
        let go = CancelToken::new();
        for _ in 0..MOST_STUCK {
            assert_eq!(ask(&go), Some(PreviewContent::Plain));
        }
        // No more are made, and one waits no longer for its turn than it may.
        let since = Instant::now();
        assert_eq!(ask(&go), Some(PreviewContent::Plain));
        assert!(since.elapsed() >= short, "{:?}", since.elapsed());
        assert_eq!(CALLS.load(Ordering::Acquire), MOST_STUCK);
        // One that comes back meanwhile makes room.
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(50));
                release.send(()).expect("one waits");
            });
            let made = still_of(&at("a.mp4"), |_, _| thumb(16, 9), 9, STILL_LATEST, &go);
            assert!(matches!(made, Some(PreviewContent::Image(_))), "{made:?}");
        });
        drop(release);
        while CALLS.load(Ordering::Acquire) > 0 {
            thread::sleep(Duration::from_millis(5));
        }
        // Stopped while it waits: nothing.
        let (_release, held) = mpsc::channel::<()>();
        let stopped = CancelToken::new();
        stopped.cancel();
        let slow = move |_: &Path, _: u32| {
            let _ = held.recv_timeout(Duration::from_millis(200));
            ThumbOutcome::None
        };
        assert_eq!(
            still_of(&at("a.mp4"), slow, 9, STILL_LATEST, &stopped),
            None
        );
        while CALLS.load(Ordering::Acquire) > 0 {
            thread::sleep(Duration::from_millis(5));
        }
    }
}
