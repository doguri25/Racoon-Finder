//! What the photo viewer shows (VIEW-04), with nothing of a window in it: which photo of the list
//! ([`Photos`]), how large and where in its window ([`View`]), and the photos that are read already
//! ([`Held`]).
//!
//! The list is that of the moment the viewer opened. A photo is read by a worker with the ones
//! beside it ([`Photos::wants`]), so the next one shows at once; [`Held`] keeps them while they fit
//! its budget, and an answer is kept by the photo it is of, so a late one never shows in the place
//! of another.
//!
//! [`View`] counts in the logical pixels of its window, as the pointer and the layout do, and in
//! the physical ones of the screen where a photo's pixels meet it: 100 % is one pixel of the photo
//! for one of the screen, whatever the screen's scale.

use std::time::Duration;

use rf_core::VPath;
use rf_preview::Facts;
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// The pixels of a photo, or of a smaller one of it, as the window takes them: a copy shares them.
pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// The most a photo is made larger, and the least: a photo that fits its window only when it is
/// smaller than that is shown as small as it fits.
pub const LARGEST_ZOOM: f64 = 8.0;
pub const SMALLEST_ZOOM: f64 = 0.1;
/// How much larger one step of the keys makes a photo.
pub const ZOOM_STEP: f64 = 1.25;

/// Where the viewer goes in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Previous,
    Next,
    First,
    Last,
}

/// The photos the viewer goes through, and the one it is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photos {
    list: Vec<VPath>,
    at: usize,
    /// The way it went last: the photos that way are read first.
    back: bool,
    /// A slideshow goes through them: after the last photo comes the first.
    round: bool,
}

impl Photos {
    /// The photos of `list`, at the one numbered `at`; `None` without any.
    pub fn new(list: Vec<VPath>, at: usize) -> Option<Photos> {
        let last = list.len().checked_sub(1)?;
        Some(Photos {
            list,
            at: at.min(last),
            back: false,
            round: false,
        })
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn count(&self) -> usize {
        self.list.len()
    }

    /// The photo it is at.
    pub fn path(&self) -> &VPath {
        &self.list[self.at]
    }

    pub fn get(&self, index: usize) -> Option<&VPath> {
        self.list.get(index)
    }

    /// Goes one `step`; false at the end of the list, where it stays. After the last photo of a
    /// slideshow the first is next.
    pub fn go(&mut self, step: Step) -> bool {
        let last = self.list.len() - 1;
        let to = match step {
            Step::Previous => self.at.saturating_sub(1),
            Step::Next if self.round => self.after(),
            Step::Next => (self.at + 1).min(last),
            Step::First => 0,
            Step::Last => last,
        };
        // From the last photo the ones before it are next, and from the first the ones after it.
        // A slideshow goes on forward, wherever a key took it.
        self.back = !self.round && matches!(step, Step::Previous | Step::Last);
        let moved = to != self.at;
        self.at = to;
        moved
    }

    /// A slideshow goes through the photos (`on`), or no longer does: which are read next follows.
    pub fn round(&mut self, on: bool) {
        self.round = on;
        self.back &= !on;
    }

    /// The next photo of a slideshow, which begins again after the last; false when there is no
    /// other one.
    pub fn go_round(&mut self) -> bool {
        if self.count() == 1 {
            return false;
        }
        self.at = self.after();
        self.back = false;
        true
    }

    /// The photo a slideshow shows after this one.
    pub fn after(&self) -> usize {
        (self.at + 1) % self.list.len()
    }

    /// The photos to have read, the most wanted first: the one shown, two the way it went, and one
    /// the other way.
    pub fn wants(&self) -> Vec<usize> {
        let ahead = |by: usize| {
            let at = self.at + by;
            let round = self.round && by < self.list.len();
            (at < self.list.len() || round).then_some(at % self.list.len())
        };
        let behind = |by: usize| self.at.checked_sub(by);
        let beside = if self.back {
            [behind(1), behind(2), ahead(1)]
        } else {
            [ahead(1), ahead(2), behind(1)]
        };
        let mut wants = vec![self.at];
        for index in beside.into_iter().flatten() {
            // Going round a short list, the same photo is ahead and behind.
            if !wants.contains(&index) {
                wants.push(index);
            }
        }
        wants
    }
}

/// Where a photo is in its window, as it is turned, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// How a photo shows in its window: how large, turned how, and which part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The window's room for the photo, in logical pixels, and how many physical ones each has.
    room: (f64, f64),
    scale: f64,
    /// The photo's size in its own pixels.
    photo: (f64, f64),
    quarters: u8,
    /// Physical pixels for each of the photo's; `None` fits it to the room.
    zoom: Option<f64>,
    /// From the middle of the room to the middle of the photo, in logical pixels.
    middle: (f64, f64),
}

impl Default for View {
    fn default() -> View {
        View {
            room: (1.0, 1.0),
            scale: 1.0,
            photo: (1.0, 1.0),
            quarters: 0,
            zoom: None,
            middle: (0.0, 0.0),
        }
    }
}

impl View {
    /// Another photo of `width` × `height` pixels: it fits the room, and is not turned.
    pub fn show(&mut self, width: u32, height: u32) {
        *self = View {
            room: self.room,
            scale: self.scale,
            photo: (f64::from(width.max(1)), f64::from(height.max(1))),
            ..View::default()
        };
    }

    /// The window has `width` × `height` logical pixels for the photo, `scale` physical ones each.
    /// A photo that fits, fits the new room.
    pub fn room(&mut self, width: f64, height: f64, scale: f64) {
        self.room = (width.max(1.0), height.max(1.0));
        self.scale = if scale > 0.0 { scale } else { 1.0 };
        self.hold();
    }

    /// The photo's size as it is turned.
    fn turned(&self) -> (f64, f64) {
        if self.quarters % 2 == 1 {
            (self.photo.1, self.photo.0)
        } else {
            self.photo
        }
    }

    /// The zoom that fits the photo to the room: never more than its own size.
    fn fitting(&self) -> f64 {
        let (width, height) = self.turned();
        let across = self.room.0 * self.scale / width;
        let down = self.room.1 * self.scale / height;
        across.min(down).min(1.0)
    }

    /// How many physical pixels each of the photo's has: 1 is 100 %.
    pub fn zoom(&self) -> f64 {
        self.zoom.unwrap_or_else(|| self.fitting())
    }

    /// Whether it fits the room, and will when the room changes.
    pub fn fits(&self) -> bool {
        self.zoom.is_none()
    }

    /// Fits the photo to the room.
    pub fn fit(&mut self) {
        self.zoom = None;
        self.hold();
    }

    /// One pixel of the photo for one of the screen, around the middle of the room.
    pub fn actual(&mut self) {
        self.zoom_to(1.0, 0.0, 0.0);
    }

    /// Makes the photo `factor` times as large, around the middle of the room.
    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom_to(self.zoom() * factor, 0.0, 0.0);
    }

    /// Makes the photo `factor` times as large. The point of it at `x`, `y` of the room stays there.
    pub fn zoom_at(&mut self, factor: f64, x: f64, y: f64) {
        self.zoom_to(
            self.zoom() * factor,
            x - self.room.0 / 2.0,
            y - self.room.1 / 2.0,
        );
    }

    /// The zoom `zoom`, with the point at `x`, `y` from the middle of the room held.
    fn zoom_to(&mut self, zoom: f64, x: f64, y: f64) {
        let was = self.zoom();
        let zoom = zoom.clamp(SMALLEST_ZOOM.min(self.fitting()), LARGEST_ZOOM);
        let by = zoom / was;
        self.middle = (x - (x - self.middle.0) * by, y - (y - self.middle.1) * by);
        self.zoom = Some(zoom);
        self.hold();
    }

    #[cfg(test)]
    pub fn zoom_to_for_tests(&mut self, zoom: f64) {
        self.zoom_to(zoom, 0.0, 0.0);
    }

    /// Moves the photo by `x`, `y`, as far as it goes past the room.
    pub fn pan(&mut self, x: f64, y: f64) {
        self.middle = (self.middle.0 + x, self.middle.1 + y);
        self.hold();
    }

    /// How far the photo goes past the room, to each side, in logical pixels.
    fn past(&self) -> (f64, f64) {
        let (width, height) = self.turned();
        let by = self.zoom() / self.scale;
        (
            ((width * by - self.room.0) / 2.0).max(0.0),
            ((height * by - self.room.1) / 2.0).max(0.0),
        )
    }

    /// Whether some of the photo is outside the room, so that it can be moved.
    pub fn moves(&self) -> bool {
        // Half a pixel is what rounding leaves.
        let (across, down) = self.past();
        across > 0.5 || down > 0.5
    }

    /// Whether some of the photo is above or below the room.
    pub fn moves_down(&self) -> bool {
        self.past().1 > 0.5
    }

    /// Keeps the photo's edges out of the room, and a side that fits in its middle.
    fn hold(&mut self) {
        let (across, down) = self.past();
        self.middle = (
            self.middle.0.clamp(-across, across),
            self.middle.1.clamp(-down, down),
        );
    }

    /// Turns the photo by a quarter, and fits it again: its other side is the long one now.
    pub fn turn(&mut self, clockwise: bool) {
        self.quarters = (self.quarters + if clockwise { 1 } else { 3 }) % 4;
        self.fit();
    }

    /// How many quarters of a circle the photo is turned by, clockwise.
    pub fn quarters(&self) -> u8 {
        self.quarters
    }

    /// Where the photo is.
    pub fn placed(&self) -> Placed {
        let by = self.zoom() / self.scale;
        let (width, height) = self.turned();
        let (width, height) = (width * by, height * by);
        Placed {
            x: self.room.0 / 2.0 + self.middle.0 - width / 2.0,
            y: self.room.1 / 2.0 + self.middle.1 - height / 2.0,
            width,
            height,
        }
    }

    /// Which of `widths`, the widths of the same photo at its sizes from the largest, shows it best:
    /// the smallest that has a pixel for each of the screen's.
    pub fn level(&self, widths: impl IntoIterator<Item = u32>) -> usize {
        // A level is rounded up to whole pixels, so one that is a hair too small is right.
        let shown = self.photo.0 * self.zoom() - 0.5;
        widths
            .into_iter()
            .take_while(|width| f64::from(*width) >= shown)
            .count()
            .saturating_sub(1)
    }
}

/// A photo that was read.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// The size it has, turned as its file says to show it.
    pub width: u32,
    pub height: u32,
    /// How large its file is.
    pub file: u64,
    /// Whether what is behind it shows through some of it.
    pub see_through: bool,
    /// The photo and its halves, the largest first; never empty.
    pub levels: Vec<Pixels>,
    /// The frames of an animation and how long each shows; empty when it does not move.
    pub frames: Vec<(Pixels, Duration)>,
    pub facts: Facts,
}

impl PartialEq for Loaded {
    /// The same photo as it was read once: its pixels are not compared.
    fn eq(&self, other: &Loaded) -> bool {
        let first = |loaded: &Loaded| loaded.levels.first().map(|level| level.as_bytes().as_ptr());
        first(self) == first(other)
    }
}

impl Loaded {
    /// The memory it takes.
    pub fn bytes(&self) -> u64 {
        let of = |pixels: &Pixels| u64::from(pixels.width()) * u64::from(pixels.height()) * 4;
        let levels: u64 = self.levels.iter().map(of).sum();
        let frames: u64 = self.frames.iter().map(|(pixels, _)| of(pixels)).sum();
        levels + frames
    }
}

/// Why a photo does not show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPhoto {
    TooLarge,
    NoCodec,
    /// Its file is stored online only: opening it would download it.
    OnlineOnly,
    /// It is in an archive, and locked.
    Locked,
    /// It cannot be read (it went away, its disk did) or is damaged.
    Unavailable,
}

impl NoPhoto {
    /// Whether the photo may show when it is read again: its disk is back, its archive was unlocked.
    fn may_pass(self) -> bool {
        matches!(
            self,
            NoPhoto::OnlineOnly | NoPhoto::Locked | NoPhoto::Unavailable
        )
    }
}

/// What came of reading a photo.
pub type Read = Result<Loaded, NoPhoto>;

/// The photos that were read, up to a budget of memory.
#[derive(Debug)]
pub struct Held {
    budget: u64,
    photos: Vec<(usize, Read)>,
}

impl Held {
    pub fn new(budget: u64) -> Held {
        Held {
            budget,
            photos: Vec::new(),
        }
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// Whether there is no room for another photo like `photo` beside it.
    pub fn filled_by(&self, photo: &Loaded) -> bool {
        photo.bytes() > self.budget / 2
    }

    /// What came of reading the photo numbered `index`; `None` while it is not read.
    pub fn get(&self, index: usize) -> Option<&Read> {
        self.photos
            .iter()
            .find_map(|(at, read)| (*at == index).then_some(read))
    }

    /// Keeps `read` of the photo numbered `index`, and lets go of what does not fit the budget
    /// with it ([`Held::trim`]).
    pub fn put(&mut self, index: usize, read: Read, photos: &Photos) {
        self.photos.retain(|(at, _)| *at != index);
        self.photos.push((index, read));
        self.trim(photos);
    }

    /// Lets go of the photos that do not fit the budget: those far from the one shown first, and
    /// the one shown never.
    pub fn trim(&mut self, photos: &Photos) {
        let wants = photos.wants();
        self.photos.sort_by_key(|(index, _)| {
            let wanted = wants.iter().position(|want| want == index);
            wanted.unwrap_or_else(|| wants.len() + index.abs_diff(photos.at()))
        });
        let mut held = 0_u64;
        self.photos.retain(|(index, read)| {
            let bytes = read.as_ref().map_or(0, Loaded::bytes);
            let keep = *index == photos.at() || held + bytes <= self.budget;
            if keep {
                held += bytes;
            }
            keep
        });
    }

    /// How many photos there is room for, if they are like the largest of those kept: the one shown
    /// and the next at least.
    fn room_for(&self) -> usize {
        let read = self
            .photos
            .iter()
            .filter_map(|(_, read)| read.as_ref().ok());
        let largest = read.map(Loaded::bytes).max().unwrap_or(0);
        let fit = self.budget.checked_div(largest).unwrap_or(u64::MAX);
        usize::try_from(fit).unwrap_or(usize::MAX).max(2)
    }

    /// The photos of `photos` to read now, the most wanted first: those that are not read, and the
    /// one shown when it could not be read and may be now. That one says why until it is. No more
    /// than there is room for: what is let go as it comes was read for nothing.
    pub fn missing(&self, photos: &Photos) -> Vec<usize> {
        let mut wants = photos.wants();
        wants.truncate(self.room_for());
        wants.retain(|index| match self.get(*index) {
            None => true,
            Some(Ok(_)) => false,
            Some(Err(why)) => *index == photos.at() && why.may_pass(),
        });
        wants
    }
}
