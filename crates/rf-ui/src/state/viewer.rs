//! What the photo viewer does (VIEW-04): its keys and buttons, the slideshow, the frames of an
//! animation, the full screen, and which photos its worker reads. [`photo`](super::photo) has what
//! it shows and how large.
//!
//! Nothing here knows the window or the time: the controller (`controller::photo`) hands both in,
//! carries out what comes back ([`ViewerEffect`]) and calls [`Viewer::tick`] when [`Viewer::due`]
//! says so.
//!
//! - **What is read.** Each move asks for the photo it came to and those beside it, once
//!   ([`ReadPhotos`]): a photo that did not fit the memory is not read again until the next move.
//!   Moves that follow each other quickly (a key held down) wait a moment before anything is read,
//!   so only the photos where it stops are.
//! - **The slideshow** goes on when a photo has shown for its time and the next one is read, so it
//!   never shows an empty window; at the end it begins again.
//! - **Esc** ends the slideshow and leaves the full screen, then closes the window.

use std::time::{Duration, Instant};

use rf_core::VPath;

use super::motion::Playing;
use super::photo::{Held, Loaded, NoPhoto, Photos, Pixels, Placed, Read, Step, View, ZOOM_STEP};
use crate::keys::ViewerKey;

/// The memory the photos that were read take at most.
pub const HELD_BYTES: u64 = 512 * 1024 * 1024;
/// Moves closer to each other than this are a key held down…
pub const QUICK: Duration = Duration::from_millis(200);
/// … and wait this long before a photo is read.
pub const REST: Duration = Duration::from_millis(80);
/// How far an arrow with Shift moves a photo larger than its window, in logical pixels.
const PAN_STEP: f64 = 80.0;
/// What the wheel's delta is for one notch, in logical pixels: Slint's.
const NOTCH: f64 = 60.0;

/// The photos a worker reads next, in the place of those it was asked for before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPhotos {
    /// The viewer that asks: its number comes back with each answer.
    pub viewer: u64,
    /// The photos, the most wanted first, with their places in the viewer's list.
    pub photos: Vec<(usize, VPath)>,
    /// The first of them is the one on screen: nothing else is read before it.
    pub waited_for: bool,
    /// How long nothing starts.
    pub rest: Duration,
}

/// What the viewer asks of its controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerEffect {
    Read(ReadPhotos),
    /// Nothing more is read ahead: there is no room to keep it.
    StopReading,
    FullScreen(bool),
    /// The facts beside the photo move by a few lines, on (`down`) or back.
    ScrollFacts {
        down: bool,
    },
    Close,
}

/// Which pixels are on screen: other ones are other pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The photo's place in the list.
    pub index: usize,
    /// The frame of an animation, or the size that shows.
    pub part: usize,
    pub quarters: u8,
}

/// What is on screen.
#[derive(Clone, Copy, Debug)]
pub enum Showing<'a> {
    /// The photo is being read.
    Reading,
    Photo {
        /// Its pixels before they are turned ([`View::quarters`]), and which they are.
        pixels: &'a Pixels,
        piece: Piece,
        placed: Placed,
        loaded: &'a Loaded,
    },
    No(NoPhoto),
}

/// How the viewer's window is, whichever photo it shows.
#[derive(Clone, Copy, Debug, Default)]
struct Around {
    full_screen: bool,
    /// The facts of the photo show beside it.
    facts: bool,
}

/// The photo viewer.
#[derive(Debug)]
pub struct Viewer {
    number: u64,
    photos: Photos,
    view: View,
    held: Held,
    /// When it last went to another photo.
    moved: Option<Instant>,
    window: Around,
    /// How long each photo of the slideshow shows, and whether it runs.
    every: Duration,
    slideshow: bool,
    /// Since when what is on screen shows; `None` while the photo is being read.
    since: Option<Instant>,
    /// The next photo was read, and there is no room to keep it.
    next_unkept: bool,
    /// The frame of an animation that shows.
    playing: Playing,
}

impl Viewer {
    /// The viewer numbered `number` of `photos`; its slideshow shows each for `every`, and the
    /// photos it keeps take `budget` bytes at most ([`HELD_BYTES`]).
    pub fn open(
        number: u64,
        photos: Photos,
        every: Duration,
        budget: u64,
    ) -> (Viewer, Vec<ViewerEffect>) {
        let viewer = Viewer {
            number,
            photos,
            view: View::default(),
            held: Held::new(budget),
            moved: None,
            window: Around::default(),
            every,
            slideshow: false,
            since: None,
            next_unkept: false,
            playing: Playing::default(),
        };
        let read = viewer.read(Duration::ZERO);
        (viewer, read)
    }

    /// The viewer goes through `photos` instead, as the viewer numbered `number`. Its window, and
    /// whether the facts show in it, stay as they are.
    pub fn reopen(&mut self, number: u64, photos: Photos) -> Vec<ViewerEffect> {
        let (viewer, effects) = Viewer::open(number, photos, self.every, self.held.budget());
        *self = Viewer {
            view: self.view,
            window: self.window,
            ..viewer
        };
        effects
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn photos(&self) -> &Photos {
        &self.photos
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    pub fn full_screen(&self) -> bool {
        self.window.full_screen
    }

    /// Whether the facts of the photo show beside it.
    pub fn shows_facts(&self) -> bool {
        self.window.facts
    }

    pub fn slideshow(&self) -> bool {
        self.slideshow
    }

    /// How long each photo of the slideshow shows from now on.
    pub fn set_every(&mut self, every: Duration) {
        self.every = every;
    }

    /// What is on screen.
    pub fn showing(&self) -> Showing<'_> {
        match self.held.get(self.photos.at()) {
            None => Showing::Reading,
            Some(Err(why)) => Showing::No(*why),
            Some(Ok(loaded)) => match self.pixels(loaded) {
                Some((part, pixels)) => Showing::Photo {
                    pixels,
                    piece: Piece {
                        index: self.photos.at(),
                        part,
                        quarters: self.view.quarters(),
                    },
                    placed: self.view.placed(),
                    loaded,
                },
                None => Showing::No(NoPhoto::Unavailable),
            },
        }
    }

    /// The pixels of `loaded` that show it: the frame of an animation, or the level that fits.
    fn pixels<'a>(&self, loaded: &'a Loaded) -> Option<(usize, &'a Pixels)> {
        let frame = self.playing.frame();
        if let Some((pixels, _)) = loaded.frames.get(frame) {
            return Some((frame, pixels));
        }
        let level = self.view.level(loaded.levels.iter().map(Pixels::width));
        Some((level, loaded.levels.get(level)?))
    }

    /// The photo on screen, when it could be read.
    fn loaded(&self) -> Option<&Loaded> {
        self.held.get(self.photos.at())?.as_ref().ok()
    }

    /// A key of the viewer's.
    pub fn key(&mut self, key: ViewerKey, now: Instant) -> Vec<ViewerEffect> {
        match key {
            ViewerKey::Previous => return self.go(Step::Previous, now),
            ViewerKey::Next => return self.go(Step::Next, now),
            ViewerKey::First => return self.go(Step::First, now),
            ViewerKey::Last => return self.go(Step::Last, now),
            ViewerKey::Larger => self.view.zoom_by(ZOOM_STEP),
            ViewerKey::Smaller => self.view.zoom_by(1.0 / ZOOM_STEP),
            ViewerKey::Fit => self.view.fit(),
            ViewerKey::Actual => self.view.actual(),
            // The window moves over the photo, so the photo goes the other way.
            ViewerKey::PanLeft => self.view.pan(PAN_STEP, 0.0),
            ViewerKey::PanRight => self.view.pan(-PAN_STEP, 0.0),
            ViewerKey::Up => return self.up_or_down(false),
            ViewerKey::Down => return self.up_or_down(true),
            ViewerKey::PanUp => self.view.pan(0.0, PAN_STEP),
            ViewerKey::PanDown => self.view.pan(0.0, -PAN_STEP),
            ViewerKey::TurnRight => self.view.turn(true),
            ViewerKey::TurnLeft => self.view.turn(false),
            ViewerKey::FullScreen => return self.set_full_screen(!self.window.full_screen),
            ViewerKey::Slideshow => return self.set_slideshow(!self.slideshow, now),
            ViewerKey::Facts => self.window.facts = !self.window.facts,
            ViewerKey::Back => return self.back(now),
            ViewerKey::Close => return vec![ViewerEffect::Close],
        }
        Vec::new()
    }

    /// ↑ and ↓: along a photo that is taller than its window, and else through the facts.
    fn up_or_down(&mut self, down: bool) -> Vec<ViewerEffect> {
        if self.window.facts && !self.view.moves_down() {
            return vec![ViewerEffect::ScrollFacts { down }];
        }
        self.view.pan(0.0, if down { -PAN_STEP } else { PAN_STEP });
        Vec::new()
    }

    /// Esc: the slideshow ends and the full screen is left; with neither, the window closes.
    fn back(&mut self, now: Instant) -> Vec<ViewerEffect> {
        if !self.slideshow && !self.window.full_screen {
            return vec![ViewerEffect::Close];
        }
        let mut effects = self.set_slideshow(false, now);
        effects.extend(self.set_full_screen(false));
        effects
    }

    fn set_full_screen(&mut self, on: bool) -> Vec<ViewerEffect> {
        if self.window.full_screen == on {
            return Vec::new();
        }
        self.window.full_screen = on;
        vec![ViewerEffect::FullScreen(on)]
    }

    /// The window system took the window into the full screen or out of it by itself (the green
    /// button of macOS).
    pub fn full_screen_is(&mut self, on: bool) {
        self.window.full_screen = on;
    }

    fn set_slideshow(&mut self, on: bool, now: Instant) -> Vec<ViewerEffect> {
        if self.slideshow == on || (on && self.photos.count() == 1) {
            return Vec::new();
        }
        self.slideshow = on;
        self.photos.round(on);
        if !on {
            return Vec::new();
        }
        // The next one may have been let go before the slideshow: it is read again.
        self.next_unkept = false;
        self.seen_again(now);
        self.read(Duration::ZERO)
    }

    /// The window can be seen again after a while: the photo on screen has its whole time from now.
    pub fn seen_again(&mut self, now: Instant) {
        self.since = self.since.map(|_| now);
    }

    /// Goes one `step` through the photos.
    pub fn go(&mut self, step: Step, now: Instant) -> Vec<ViewerEffect> {
        if !self.photos.go(step) {
            return Vec::new();
        }
        let quick = self
            .moved
            .is_some_and(|moved| now.saturating_duration_since(moved) < QUICK);
        self.moved = Some(now);
        self.arrive(now);
        self.read(if quick { REST } else { Duration::ZERO })
    }

    /// Another photo is the one shown.
    fn arrive(&mut self, now: Instant) {
        self.next_unkept = false;
        self.playing = Playing::default();
        self.since = None;
        if self.held.get(self.photos.at()).is_some() {
            self.appear(now);
        }
    }

    /// The photo it is at was read: it comes on screen.
    fn appear(&mut self, now: Instant) {
        self.since = Some(now);
        let shown = self.loaded().map(|photo| {
            (
                photo.width,
                photo.height,
                Playing::start(&photo.frames, now),
            )
        });
        self.playing = Playing::default();
        if let Some((width, height, playing)) = shown {
            self.view.show(width, height);
            self.playing = playing;
        }
    }

    /// Asks for the photos that are not read yet.
    fn read(&self, rest: Duration) -> Vec<ViewerEffect> {
        if self.fills_the_room() {
            return Vec::new();
        }
        let missing = self.held.missing(&self.photos);
        let waited_for = missing.first() == Some(&self.photos.at());
        let photos = missing
            .into_iter()
            .filter_map(|index| Some((index, self.photos.get(index)?.clone())))
            .collect();
        vec![ViewerEffect::Read(ReadPhotos {
            viewer: self.number,
            photos,
            waited_for,
            rest,
        })]
    }

    /// Whether the photo on screen is so large that another such would have to go as it is read.
    fn fills_the_room(&self) -> bool {
        self.loaded()
            .is_some_and(|photo| self.held.filled_by(photo))
    }

    /// What came of reading the photo numbered `index`, for the viewer numbered `viewer`.
    pub fn answered(
        &mut self,
        viewer: u64,
        index: usize,
        read: Read,
        now: Instant,
    ) -> Vec<ViewerEffect> {
        if viewer != self.number {
            return Vec::new();
        }
        // Asked for twice, the first answer counts: the second would show the photo anew.
        if !matches!(self.held.get(index), Some(Ok(_))) {
            self.take(index, read, now);
        }
        let mut effects = Vec::new();
        if index == self.photos.at() && self.fills_the_room() {
            effects.push(ViewerEffect::StopReading);
        }
        effects.extend(self.slide(now));
        effects
    }

    fn take(&mut self, index: usize, read: Read, now: Instant) {
        let after = self.photos.after();
        let there = index == after || self.held.get(after).is_some();
        self.held.put(index, read, &self.photos);
        // Whether it had no room itself or went for this one.
        if there && self.held.get(after).is_none() {
            self.next_unkept = true;
        }
        if index == self.photos.at() {
            self.appear(now);
        }
    }

    /// The slideshow goes on when it is time and the next photo is there.
    fn slide(&mut self, now: Instant) -> Vec<ViewerEffect> {
        let shown = self
            .since
            .is_some_and(|since| now.saturating_duration_since(since) >= self.every);
        let next = self.held.get(self.photos.after()).is_some()
            || self.next_unkept
            || self.fills_the_room();
        if !self.slideshow || !shown || !next || !self.photos.go_round() {
            return Vec::new();
        }
        self.arrive(now);
        self.read(Duration::ZERO)
    }

    /// The next frame of the animation on screen, when it is time.
    fn animate(&mut self, now: Instant) {
        let mut playing = self.playing;
        if let Some(photo) = self.loaded() {
            playing.tick(&photo.frames, now);
        }
        self.playing = playing;
    }

    /// When [`Viewer::tick`] is to be called; `None` while nothing changes by itself.
    pub fn due(&self) -> Option<Instant> {
        let next = self
            .since
            .filter(|_| self.slideshow)
            .map(|since| since + self.every);
        // A slideshow that waits for its next photo goes on with the answer.
        let next = next.filter(|_| {
            self.held.get(self.photos.after()).is_some()
                || self.next_unkept
                || self.fills_the_room()
        });
        self.playing.until().into_iter().chain(next).min()
    }

    /// It is `now`: the animation and the slideshow go on.
    pub fn tick(&mut self, now: Instant) -> Vec<ViewerEffect> {
        self.animate(now);
        self.slide(now)
    }

    /// The window has `width` × `height` logical pixels for the photo, `scale` physical ones each.
    pub fn room(&mut self, width: f64, height: f64, scale: f64) {
        self.view.room(width, height, scale);
    }

    /// The wheel turned by `delta` over the point `x`, `y` of the room.
    pub fn wheel(&mut self, x: f64, y: f64, delta: f64) {
        let notches = (delta / NOTCH).clamp(-4.0, 4.0);
        self.view.zoom_at(ZOOM_STEP.powf(notches), x, y);
    }

    /// Two fingers moved apart by `delta` of what was between them, over the point `x`, `y`. macOS
    /// may tell of a `delta` that is no number.
    pub fn pinch(&mut self, x: f64, y: f64, delta: f64) {
        if !delta.is_finite() {
            return;
        }
        self.view.zoom_at((1.0 + delta).clamp(0.5, 2.0), x, y);
    }

    /// The photo is dragged by `x`, `y`.
    pub fn pan(&mut self, x: f64, y: f64) {
        self.view.pan(x, y);
    }
}
