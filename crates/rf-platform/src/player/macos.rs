#![allow(
    unsafe_code,
    reason = "AVFoundation's player and the pixel buffers it gives its pictures in"
)]

//! `AVPlayer`: it plays the sound itself, and an `AVPlayerItemVideoOutput` gives the pictures.
//!
//! The player is the main thread's, and none of its calls waits for the file. The pictures are
//! fetched, turned and copied by a thread of their own, which the output allows
//! (`AVPlayerItemVideoOutput` is `Send` and `Sync`).

use std::cell::{Cell, OnceCell};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread as _, MainThreadMarker};
use objc2_av_foundation::{
    AVAssetReferenceRestrictions, AVAssetTrack, AVError, AVFoundationErrorDomain, AVMediaTypeVideo,
    AVPlayer, AVPlayerItem, AVPlayerItemStatus, AVPlayerItemVideoOutput, AVPlayerTimeControlStatus,
    AVURLAsset, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_foundation::CGAffineTransform;
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVGetCurrentHostTime, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
    kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString, NSURL};

use super::{Bgrx, MAX_SIDE, NoPlay, Now, PlayerFrame, Stage, Start, length_of};
use crate::thumbs::fit_within;

/// How often a new picture is looked for.
const PICTURE: Duration = Duration::from_millis(8);
/// How far from the place that was asked for a picture may be that shows sooner.
const NEAR: f64 = 0.2;
/// The beginning, for a player that is to go there: some parts of a second after it.
const BEGINNING: Duration = Duration::from_millis(4);
/// How long the place that was asked for is the one that shows, while the player goes there.
const SOUGHT: Duration = Duration::from_secs(2);
/// How long the picture of that place may take: the file may be on a slow drive.
const SLOW: Duration = Duration::from_secs(30);
/// After how long without any picture what waits goes on by [`FURTHER`]: some videos have none at
/// their very beginning.
const NOTHING: Duration = Duration::from_secs(1);
const FURTHER: Duration = Duration::from_millis(100);
/// The parts of a second the player's times are in.
const PARTS: i32 = 600;

pub(super) struct Player {
    parts: Option<Parts>,
}

struct Parts {
    path: PathBuf,
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    /// Why it does not play, once it has failed and that is known.
    failed: OnceCell<Arc<OnceLock<NoPlay>>>,
    playing: Cell<bool>,
    /// It played to its end, and was asked for nothing since.
    ended: Cell<bool>,
    /// The place to go to once the file is open, and then the one it is on its way to.
    first: Cell<Option<Duration>>,
    sought: Cell<Option<(Duration, Instant)>>,
    /// When the file was open, until what waits has gone on for its first picture.
    opened: Cell<Option<Instant>>,
    /// What the file holds, once it is open.
    held: Cell<Option<Held>>,
    pictures: Arc<Pictures>,
}

#[derive(Clone, Copy)]
struct Held {
    length: Option<Duration>,
    video: Option<(u32, u32)>,
}

/// What the player and the thread that fetches the pictures have between them.
#[derive(Default)]
struct Pictures {
    ended: AtomicBool,
    /// Until when there may be another picture; `None` while there is no telling, as it plays. After
    /// that the thread rests.
    until: Mutex<Option<Instant>>,
    /// Whether there has been one.
    any: AtomicBool,
    thread: OnceLock<Thread>,
    frame: Mutex<Option<PlayerFrame>>,
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pictures {
    /// Pictures are looked for from now on, for as long as it `plays`, or else for `moment`.
    fn look(&self, plays: bool, moment: Duration) {
        *lock(&self.until) = (!plays).then(|| Instant::now() + moment);
        self.wake();
    }

    /// Leaves `frame` for the player. One that stands has another at most for a moment.
    fn leave(&self, frame: PlayerFrame) {
        *lock(&self.frame) = Some(frame);
        self.any.store(true, Ordering::Release);
        if let Some(until) = &mut *lock(&self.until) {
            *until = (*until).min(Instant::now() + SOUGHT);
        }
    }

    fn wake(&self) {
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }
}

fn time(at: Duration) -> CMTime {
    // SAFETY: makes a value of two numbers.
    unsafe { CMTime::with_seconds(at.as_secs_f64(), PARTS) }
}

/// `time` in seconds, and `None` for one that is no number.
fn seconds(time: CMTime) -> Option<Duration> {
    // SAFETY: tells a value's number.
    Duration::try_from_secs_f64(unsafe { time.seconds() }).ok()
}

impl Player {
    pub(super) fn open(path: &Path, start: Start) -> Player {
        Player {
            parts: MainThreadMarker::new()
                .and_then(|mtm| autoreleasepool(|_| Parts::open(path, start, mtm))),
        }
    }

    pub(super) fn play(&self) {
        if let Some(parts) = &self.parts {
            parts.play();
        }
    }

    pub(super) fn pause(&self) {
        if let Some(parts) = &self.parts {
            parts.playing.set(false);
            parts.pictures.look(false, SOUGHT);
            // SAFETY: a plain call on the main thread's player.
            unsafe { parts.player.pause() };
        }
    }

    pub(super) fn seek(&self, at: Duration) {
        if let Some(parts) = &self.parts {
            parts.seek(at);
        }
    }

    pub(super) fn set_volume(&self, volume: f32) {
        if let Some(parts) = &self.parts {
            // SAFETY: as above.
            unsafe { parts.player.setVolume(volume) };
        }
    }

    pub(super) fn set_muted(&self, muted: bool) {
        if let Some(parts) = &self.parts {
            // SAFETY: as above.
            unsafe { parts.player.setMuted(muted) };
        }
    }

    pub(super) fn now(&self) -> Now {
        let failed = Now {
            stage: Stage::Failed(NoPlay::Broken),
            ..Now::default()
        };
        self.parts
            .as_ref()
            .map_or(failed, |parts| autoreleasepool(|_| parts.now()))
    }

    pub(super) fn code(&self) -> Option<i64> {
        let item = &self.parts.as_ref()?.item;
        // SAFETY: a plain question to the main thread's item.
        let error = unsafe { item.error() }?;
        i64::try_from(error.code()).ok()
    }

    pub(super) fn frame(&self) -> Option<PlayerFrame> {
        let parts = self.parts.as_ref()?;
        // The pictures are fetched from when the file is open, which is seen in `now`: who only
        // waits for a picture gets one as well.
        if parts.held.get().is_none() || parts.opened.get().is_some() {
            autoreleasepool(|_| parts.now());
        }
        lock(&parts.pictures.frame).take()
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        self.pictures.ended.store(true, Ordering::Release);
        self.pictures.wake();
        // SAFETY: plain calls on the main thread's player, which lets go of the file.
        unsafe {
            self.player.pause();
            self.player.replaceCurrentItemWithPlayerItem(None);
        }
    }
}

impl Parts {
    fn open(path: &Path, start: Start, mtm: MainThreadMarker) -> Option<Parts> {
        let url = NSURL::from_file_path(path)?;
        let forbidden = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
        // SAFETY: a string constant of AVFoundation, whose value is a number of these.
        let options = unsafe {
            NSDictionary::<NSString, AnyObject>::from_slices(
                &[AVURLAssetReferenceRestrictionsKey],
                &[forbidden.as_ref()],
            )
        };
        // SAFETY: plain calls on the main thread, with an option of the kind its key asks for.
        let (player, item) = unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            player.setVolume(start.volume);
            player.setMuted(start.muted);
            (player, item)
        };
        let parts = Parts {
            path: path.to_owned(),
            player,
            item,
            failed: OnceCell::new(),
            playing: Cell::new(false),
            ended: Cell::new(false),
            first: Cell::new((!start.at.is_zero()).then_some(start.at)),
            sought: Cell::new(None),
            opened: Cell::new(None),
            held: Cell::new(None),
            pictures: Arc::default(),
        };
        if start.playing {
            parts.play();
        }
        Some(parts)
    }

    fn play(&self) {
        if self.ended.get() || self.is_at_end() {
            self.seek(Duration::ZERO);
        }
        self.playing.set(true);
        self.pictures.look(true, SOUGHT);
        // One that is to begin elsewhere is not heard before it is there (`now`).
        if self.held.get().is_some() || self.first.get().is_none() {
            // SAFETY: a plain call on the main thread's player. It begins once the file is open.
            unsafe { self.player.play() };
        }
    }

    fn seek(&self, at: Duration) {
        if self.held.get().is_none() {
            self.first.set(Some(at));
            return;
        }
        // A player that stands near the place does not move, and one that does not move gives no
        // picture: near the beginning it goes to the place itself, and never to where it begins.
        let near = if at.as_secs_f64() > NEAR { NEAR } else { 0.0 };
        self.go(at.max(BEGINNING), near);
    }

    /// Goes to `at`, or to a place up to `near` seconds from it that shows sooner.
    fn go(&self, at: Duration, near: f64) {
        self.ended.set(false);
        self.sought.set(Some((at, Instant::now())));
        self.pictures.look(self.playing.get(), SLOW);
        // SAFETY: a plain call on the main thread's player.
        unsafe {
            let near = CMTime::with_seconds(near, PARTS);
            self.player
                .seekToTime_toleranceBefore_toleranceAfter(time(at), near, near);
        }
    }

    /// Goes on a little when it waits and has had no picture to show for some time, once.
    fn look_further(&self, held: Held) {
        let goes_on = held.length.is_none_or(|length| length > 5 * FURTHER);
        let waits = held.video.is_some() && goes_on && !self.playing.get();
        if self.pictures.any.load(Ordering::Acquire) || !waits {
            self.opened.set(None);
        } else if self.opened.get().is_some_and(|at| at.elapsed() > NOTHING) {
            self.opened.set(None);
            self.go(self.at() + FURTHER, 0.0);
        }
    }

    /// Where it is: the place that was asked for while it goes there.
    fn at(&self) -> Duration {
        // SAFETY: a plain question to the main thread's player.
        let at = seconds(unsafe { self.player.currentTime() }).unwrap_or_default();
        match self.sought.get() {
            Some((to, since))
                if at.abs_diff(to).as_secs_f64() > 2.0 * NEAR && since.elapsed() < SOUGHT =>
            {
                to
            }
            Some(_) => {
                self.sought.set(None);
                at
            }
            None => at,
        }
    }

    /// Whether it stands at its end: the player stops there by itself.
    fn is_at_end(&self) -> bool {
        let length = self.held.get().and_then(|held| held.length);
        // SAFETY: a plain question to the main thread's player.
        let stands = unsafe { self.player.rate() } == 0.0;
        stands && length.is_some_and(|length| self.at() + Duration::from_millis(100) >= length)
    }

    /// Whether it stopped by itself where it was to play on: at its end, also when that comes
    /// before the length the file says it has.
    fn has_stopped(&self) -> bool {
        // SAFETY: plain questions to the main thread's player.
        let stands = unsafe {
            self.player.rate() == 0.0
                && self.player.timeControlStatus() == AVPlayerTimeControlStatus::Paused
        };
        self.playing.get() && self.sought.get().is_none() && stands
    }

    fn now(&self) -> Now {
        // SAFETY: a plain question to the main thread's item.
        match unsafe { self.item.status() } {
            AVPlayerItemStatus::ReadyToPlay => {}
            AVPlayerItemStatus::Failed => {
                let failed = self.failed.get_or_init(|| self.why());
                return Now {
                    stage: failed
                        .get()
                        .map_or(Stage::Opening, |why| Stage::Failed(*why)),
                    ..Now::default()
                };
            }
            _ => {
                return Now {
                    at: self.first.get().unwrap_or_default(),
                    ..Now::default()
                };
            }
        }
        let held = self.held.get().unwrap_or_else(|| {
            let held = self.look();
            self.held.set(Some(held));
            self.opened.set(Some(Instant::now()));
            // What waits at its beginning goes there too: it has no picture before it moves.
            let first = self.first.take();
            if first.is_some() || !self.playing.get() {
                self.seek(first.unwrap_or_default());
            }
            if self.playing.get() {
                // SAFETY: a plain call on the main thread's player.
                unsafe { self.player.play() };
            }
            held
        });
        self.look_further(held);
        let at = self.at();
        if self.has_stopped() || (self.playing.get() && self.is_at_end()) {
            self.playing.set(false);
            self.ended.set(true);
            self.pictures.look(false, SOUGHT);
        }
        let stage = if self.ended.get() || self.is_at_end() {
            Stage::Ended
        } else {
            Stage::Ready
        };
        Now {
            stage,
            playing: self.playing.get(),
            at,
            // Of some files it is only known as they play.
            // SAFETY: a plain question to the main thread's item.
            length: length_of(unsafe { self.item.duration().seconds() }).or(held.length),
            video: held.video,
            silent: false,
        }
    }

    /// Why it does not play. The system says no more of a file that is not there than of a damaged
    /// one: a thread looks for it, as that may take long.
    fn why(&self) -> Arc<OnceLock<NoPlay>> {
        // SAFETY: a plain question to the main thread's item.
        let error = unsafe { self.item.error() };
        let why = error.as_deref().map_or(NoPlay::Broken, reason);
        let told = Arc::new(OnceLock::new());
        if why == NoPlay::Broken {
            let (path, tell) = (self.path.clone(), Arc::clone(&told));
            let looks = thread::Builder::new()
                .name("rf-platform-player".into())
                .spawn(move || {
                    let _ = tell.set(match File::open(path).map_err(|error| error.kind()) {
                        Err(io::ErrorKind::NotFound) => NoPlay::Gone,
                        Err(io::ErrorKind::PermissionDenied) => NoPlay::NotAllowed,
                        _ => NoPlay::Broken,
                    });
                });
            if looks.is_ok() {
                return told;
            }
        }
        let _ = told.set(why);
        told
    }

    /// Looks what the open file holds, and has its pictures fetched when it has some.
    fn look(&self) -> Held {
        // SAFETY: plain questions to the main thread's item, which has read all of this.
        let (length, shown, tracks) = unsafe {
            (
                length_of(self.item.duration().seconds()),
                self.item.presentationSize(),
                self.item.tracks(),
            )
        };
        let film = tracks
            .iter()
            // SAFETY: as above; the kinds are string constants of AVFoundation.
            .filter_map(|track| unsafe { track.assetTrack() })
            .find(|track| {
                // SAFETY: as above.
                unsafe { AVMediaTypeVideo.is_some_and(|video| *track.mediaType() == *video) }
            });
        let video = film.and_then(|film| {
            let side = |side: f64| {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "within the bounds of the number"
                )]
                (1.0..=65_535.0).contains(&side).then_some(side as u32)
            };
            let (width, height) = fit_within(side(shown.width)?, side(shown.height)?, MAX_SIDE);
            self.fetch(&film, (width, height))
                .then_some((width, height))
        });
        Held { length, video }
    }

    /// Has the pictures of `film` fetched, which are to show in the size `shown`: whether it can
    /// be done.
    fn fetch(&self, film: &AVAssetTrack, shown: (u32, u32)) -> bool {
        // SAFETY: a plain question.
        let quarters = quarters(unsafe { film.preferredTransform() });
        // The output gives them as they are kept.
        let (width, height) = if quarters.is_multiple_of(2) {
            shown
        } else {
            (shown.1, shown.0)
        };
        let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
        let (width, height) = (NSNumber::new_u32(width), NSNumber::new_u32(height));
        // SAFETY: string constants of Core Video, which are `NSString`s as every `CFString` is,
        // with the numbers they ask for.
        let output = unsafe {
            let asked = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    AsRef::<NSString>::as_ref(kCVPixelBufferPixelFormatTypeKey),
                    AsRef::<NSString>::as_ref(kCVPixelBufferWidthKey),
                    AsRef::<NSString>::as_ref(kCVPixelBufferHeightKey),
                ],
                &[format.as_ref(), width.as_ref(), height.as_ref()],
            );
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                AVPlayerItemVideoOutput::alloc(),
                Some(&asked),
            );
            self.item.addOutput(&output);
            output
        };
        let pictures = Arc::clone(&self.pictures);
        let fetcher = thread::Builder::new()
            .name("rf-platform-player".into())
            .spawn(move || {
                while !pictures.ended.load(Ordering::Acquire) {
                    if lock(&pictures.frame).is_none()
                        && let Some(frame) = autoreleasepool(|_| next(&output, quarters))
                    {
                        pictures.leave(frame);
                    }
                    let rests = lock(&pictures.until).is_some_and(|until| Instant::now() > until);
                    if rests {
                        thread::park();
                    } else {
                        thread::sleep(PICTURE);
                    }
                }
            });
        let Ok(fetcher) = fetcher else {
            return false;
        };
        let _ = self.pictures.thread.set(fetcher.thread().clone());
        true
    }
}

/// How many quarters to the right the pictures of a video are to be turned to stand upright.
fn quarters(turn: CGAffineTransform) -> u8 {
    let CGAffineTransform { a, b, .. } = turn;
    // Where what goes to the right in the picture goes on the screen, whose rows go down.
    if a.abs() >= b.abs() {
        if a >= 0.0 { 0 } else { 2 }
    } else if b > 0.0 {
        1
    } else {
        3
    }
}

/// The picture of `output` that is to show now, when it is a new one.
fn next(output: &AVPlayerItemVideoOutput, quarters: u8) -> Option<PlayerFrame> {
    // SAFETY: the output may be asked on any thread; no time is written to.
    let buffer = unsafe {
        let now = output.itemTimeForMachAbsoluteTime(CVGetCurrentHostTime().cast_signed());
        if !output.hasNewPixelBufferForItemTime(now) {
            return None;
        }
        output.copyPixelBufferForItemTime_itemTimeForDisplay(now, ptr::null_mut())
    }?;
    pixels(&buffer, quarters)
}

fn pixels(buffer: &CVPixelBuffer, quarters: u8) -> Option<PlayerFrame> {
    let only_read = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: a live buffer, which is unlocked below with the same flags.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, only_read) } != kCVReturnSuccess {
        return None;
    }
    let bytes = CVPixelBufferGetBaseAddress(buffer).cast::<u8>();
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    let (width, height) = (
        CVPixelBufferGetWidth(buffer),
        CVPixelBufferGetHeight(buffer),
    );
    let frame = if bytes.is_null() {
        None
    } else {
        // SAFETY: a buffer of one plane is `height` rows of `stride` bytes, which nobody writes to
        // while it is locked.
        let bytes = unsafe { slice::from_raw_parts(bytes, stride.saturating_mul(height)) };
        Bgrx {
            bytes,
            stride,
            width,
            height,
        }
        .frame(quarters)
    };
    // SAFETY: the lock taken above; the bytes are not used any more.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, only_read) };
    frame
}

/// Why the system does not play what it was given.
fn reason(error: &NSError) -> NoPlay {
    // SAFETY: a string constant of AVFoundation.
    let own = unsafe { AVFoundationErrorDomain }.is_some_and(|own| *own == *error.domain());
    match AVError(error.code()) {
        AVError::FileFormatNotRecognized
        | AVError::DecoderNotFound
        | AVError::OperationNotSupportedForAsset
            if own =>
        {
            NoPlay::NoCodec
        }
        _ => NoPlay::Broken,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_stands_upright() {
        let turn = |a, b, c, d| CGAffineTransform {
            a,
            b,
            c,
            d,
            tx: 0.0,
            ty: 0.0,
        };
        assert_eq!(quarters(turn(1.0, 0.0, 0.0, 1.0)), 0);
        assert_eq!(quarters(turn(0.0, 1.0, -1.0, 0.0)), 1);
        assert_eq!(quarters(turn(-1.0, 0.0, 0.0, -1.0)), 2);
        assert_eq!(quarters(turn(0.0, -1.0, 1.0, 0.0)), 3);
    }

    /// The tests run on threads of their own: the player of the system would end the app there.
    #[test]
    fn a_player_off_the_main_thread_is_none() {
        let start = Start {
            playing: false,
            at: Duration::ZERO,
            volume: 0.0,
            muted: true,
        };
        let player = Player::open(Path::new("/nowhere.mp3"), start);
        assert_eq!(player.now().stage, Stage::Failed(NoPlay::Broken));
    }
}
