//! The icons that the operating system shows for the items (THEME-08), as the lists and the previews
//! show them.
//!
//! - [`IconShelf`] has the icons that came, for all windows of the app: those of a kind of files, and
//!   those of the items that have their own. A row looks here for its icon as it is drawn, and shows
//!   the app's line icon while there is none. It belongs to the thread of the windows.
//! - [`IconPool`] asks for them on worker threads, those on screen alone and in their order. What asks is
//!   an [`IconSource`]: the system's ([`system_source`]), or a test's. A part of the system's is other
//!   people's code, so a panic there fails that one icon, and a call that takes longer than
//!   [`ICON_TIMEOUT`] loses its thread, up to [`MAX_STUCK`] of them.
//!
//! Nothing is kept on the disk: the system keeps its own.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use image::RgbaImage;
use rf_core::{Attributes, Entry, EntryKind};
use rf_platform::icons::{self, Icon, IconKind};
use rf_platform::thumbs::{Thumb, fit_within};
use rf_preview::{Limits, PictureKind, guarded};
use rf_vfs::CancelToken;
use slint::{Rgba8Pixel, SharedPixelBuffer};

use crate::state::ViewMode;

/// How long one icon may take before its thread is given up.
pub const ICON_TIMEOUT: Duration = Duration::from_secs(5);
/// The most threads that hang in a call at once; with these, no others are started.
pub const MAX_STUCK: usize = 4;
/// So many calls that hang for items of one folder, and no other item of it is asked for until one of them
/// comes back: a drive that is gone leaves threads to the other pane.
const MAX_STUCK_HERE: usize = 2;
/// How many threads ask.
pub const WORKERS: usize = 2;
/// The most bytes of pixels that are kept, but for those on screen.
pub const HELD: usize = 64 * 1024 * 1024;
/// After so long an icon that could not be had is asked for again, when it is on screen.
pub const AGAIN: Duration = Duration::from_secs(60);

/// How often the watchdog looks while something is asked.
const WATCH_STEP: Duration = Duration::from_millis(100);
/// The largest file of an icon theme that is read.
const LARGEST_FILE: u64 = 4 * 1024 * 1024;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Whose icon it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconOf {
    /// That of every item of the kind.
    Kind(IconKind),
    /// That of the item at this path.
    Item(PathBuf),
}

/// An icon that is wanted.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IconWant {
    pub of: IconOf,
    /// In pixels of the screen, a side.
    pub size: u32,
    /// The length and the time of the file, by which one that changed is told; `None` for a folder,
    /// whose time says nothing of its icon.
    pub seen: Option<(u64, Option<SystemTime>)>,
    /// How often everything was asked for anew before ([`IconShelf::ask_anew`]): an answer says what was
    /// so then.
    pub round: u64,
}

/// What came of a want.
#[derive(Clone, Debug)]
pub struct IconReady {
    pub want: IconWant,
    pub came: Came,
    /// The items of the kind may each have their own (for [`IconOf::Kind`]).
    pub own: bool,
}

#[derive(Clone, Debug)]
pub enum Came {
    Icon(Pixels),
    /// There is none.
    None,
    /// It could not be had this time.
    Failed,
}

/// Asks for icons. It is called on worker threads, several at once.
pub type IconSource = Arc<dyn Fn(&IconWant) -> (Came, bool) + Send + Sync>;

/// The system's icons.
pub fn system_source() -> IconSource {
    Arc::new(|want| match &want.of {
        IconOf::Kind(kind) => (
            pixels_of(icons::kind_icon(kind, want.size), want.size),
            icons::own_icons(kind),
        ),
        IconOf::Item(path) => (
            pixels_of(icons::item_icon(path, want.size), want.size),
            false,
        ),
    })
}

/// The pixels of `icon`, `size` a side at most.
fn pixels_of(icon: Icon, size: u32) -> Came {
    let Some(picture) = (match icon {
        Icon::Made(Thumb {
            width,
            height,
            rgba,
        }) => RgbaImage::from_raw(width, height, rgba),
        Icon::File(path) => read(&path, size),
        Icon::None => return Came::None,
        Icon::Failed(_) => return Came::Failed,
    }) else {
        return Came::Failed;
    };
    let (width, height) = fit_within(picture.width(), picture.height(), size);
    if width == 0 || height == 0 {
        return Came::Failed;
    }
    let pixels = if (width, height) == picture.dimensions() {
        picture.into_raw()
    } else {
        rf_preview::smaller(&picture, picture.dimensions(), (width, height))
    };
    Came::Icon(Pixels::clone_from_slice(&pixels, width, height))
}

/// The picture in the file at `path` of an icon theme.
fn read(path: &Path, size: u32) -> Option<RgbaImage> {
    let kind = if path.extension()?.eq_ignore_ascii_case("svg") {
        PictureKind::Svg
    } else {
        PictureKind::Png
    };
    if std::fs::metadata(path).ok()?.len() > LARGEST_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let never = CancelToken::new();
    let read = rf_preview::read_small(&bytes, kind, Limits::THUMBNAIL, size, &never).ok()?;
    RgbaImage::from_raw(read.pixels.width, read.pixels.height, read.pixels.rgba)
}

/// The side of the icon of an item in a view of `mode`, in logical pixels: that of the system's small
/// icons in the lists, and in the others the room they have, up to the largest there is.
pub fn icon_side(mode: ViewMode) -> u32 {
    /// The small icons' size, for which the system's are drawn.
    const SMALL: u32 = 16;
    /// The large ones'.
    const LARGE: u32 = 256;
    mode.thumb_side().map_or(SMALL, |side| side.min(LARGE))
}

/// `side` logical pixels at the window's `scale`, in pixels of the screen.
pub fn physical(side: u32, scale: f32) -> u32 {
    crate::thumbs::physical(side, scale).min(icons::LARGEST_ICON)
}

/// Where the rows of a list are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whereabouts<'a> {
    /// Their names lead on from this folder of a disk.
    Disk(&'a Path),
    /// They are the drives of 내 PC.
    Computer,
    /// On no disk: in an archive, in the trash.
    Nowhere,
    /// The item is the one at this path of a disk.
    Itself(&'a Path),
}

/// The kind of `entry`, by which it has an icon; `None` for a link, a drive and what is no file.
fn kind_of(entry: &Entry, at: Whereabouts<'_>) -> Option<IconKind> {
    if at == Whereabouts::Computer {
        return None;
    }
    match entry.kind {
        // An app is a folder on macOS, and would show as one until its own icon came.
        EntryKind::Dir if crate::format::file_icon(entry) == "app" => None,
        EntryKind::Dir | EntryKind::File => {
            let is_folder = entry.kind == EntryKind::Dir;
            Some(IconKind::of(entry.shown_name(), is_folder))
        }
        EntryKind::Symlink | EntryKind::Other => None,
    }
}

/// The path of `entry` when it can be asked for its own icon: it is there, and asking downloads nothing.
fn own_path(entry: &Entry, at: Whereabouts<'_>) -> Option<PathBuf> {
    if entry.missing.is_some() || entry.attributes.contains(Attributes::OFFLINE) {
        return None;
    }
    match at {
        Whereabouts::Disk(folder) => Some(folder.join(&entry.name)),
        Whereabouts::Computer => entry.origin.clone(),
        Whereabouts::Itself(path) => Some(path.to_owned()),
        Whereabouts::Nowhere => None,
    }
}

/// Whether a folder with `attributes` may have an icon of its own: on Windows one that does is marked
/// so, and the shell need not be asked for the others.
fn folder_may_differ(attributes: Attributes) -> bool {
    !cfg!(windows)
        || attributes.contains(Attributes::READONLY)
        || attributes.contains(Attributes::SYSTEM)
}

/// Whether the row of `entry` shows that it leads elsewhere by a badge on the system's icon, which is
/// that of what it leads to.
pub fn has_badge(entry: &Entry) -> bool {
    match entry.kind {
        EntryKind::Symlink => true,
        EntryKind::File => {
            let is_shortcut = |ext: &std::ffi::OsStr| {
                ["lnk", "url"]
                    .iter()
                    .any(|own| ext.eq_ignore_ascii_case(own))
            };
            cfg!(windows) && entry.extension().is_some_and(is_shortcut)
        }
        EntryKind::Dir | EntryKind::Other => false,
    }
}

/// An icon that came, of one size.
struct Kept {
    size: u32,
    seen: Option<(u64, Option<SystemTime>)>,
    image: Option<slint::Image>,
    bytes: usize,
    /// It could not be had, and is asked for again from then on.
    again: Option<Instant>,
    /// The round it was asked in ([`IconShelf::ask_anew`]).
    round: u64,
    /// When it was last on screen (a count).
    used: u64,
}

#[derive(Default)]
struct Shelf {
    kept: HashMap<IconOf, Vec<Kept>>,
    /// The kinds that were asked for, and whether the items of each may have their own.
    own: HashMap<IconKind, bool>,
    held: usize,
}

/// The icons that came.
#[derive(Default)]
pub struct IconShelf {
    /// The setting: with it off there are none.
    on: Cell<bool>,
    round: Cell<u64>,
    uses: Cell<u64>,
    shelf: RefCell<Shelf>,
}

impl std::fmt::Debug for IconShelf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shelf = self.shelf.borrow();
        f.debug_struct("IconShelf")
            .field("on", &self.on)
            .field("kept", &shelf.kept.len())
            .field("held", &shelf.held)
            .finish_non_exhaustive()
    }
}

impl IconShelf {
    /// Shows the system's icons from now on, or none; whether that is new.
    pub fn set_on(&self, on: bool) -> bool {
        let is_new = self.on.replace(on) != on;
        if is_new && !on {
            *self.shelf.borrow_mut() = Shelf::default();
        }
        is_new
    }

    pub fn is_on(&self) -> bool {
        self.on.get()
    }

    /// Every icon is asked for once more when it is on screen (the user asked for the folder anew). It
    /// shows as it is until then.
    pub fn ask_anew(&self) {
        self.round.set(self.round.get() + 1);
    }

    /// The icon that `entry`, a row of a list `at` that place, shows at `size` pixels: its own, or that
    /// of its kind, or the same of another size while the right one is on its way. `None`: the app's.
    pub fn icon(&self, entry: &Entry, at: Whereabouts<'_>, size: u32) -> Option<slint::Image> {
        if !self.on.get() {
            return None;
        }
        let shelf = self.shelf.borrow();
        let kind = kind_of(entry, at);
        shelf
            .own_item(entry, at, kind.as_ref())
            .and_then(|path| shelf.best(&IconOf::Item(path), size))
            .or_else(|| shelf.best(&IconOf::Kind(kind?), size))
    }

    /// Whether what `entry` shows may be another icon now that those `of` came.
    pub fn concerns(entry: &Entry, at: Whereabouts<'_>, of: &HashSet<IconOf>) -> bool {
        kind_of(entry, at).is_some_and(|kind| of.contains(&IconOf::Kind(kind)))
            || own_path(entry, at).is_some_and(|path| of.contains(&IconOf::Item(path)))
    }

    /// The icons of `entry` that are to be asked for: that of its kind, and then its own once the kind
    /// is known to have such. What is here counts as used.
    pub fn wants(&self, entry: &Entry, at: Whereabouts<'_>, size: u32) -> Vec<IconWant> {
        if !self.on.get() || size == 0 {
            return Vec::new();
        }
        self.uses.set(self.uses.get() + 1);
        let mut wants = Vec::new();
        let round = self.round.get();
        let kind = kind_of(entry, at);
        let own = self.shelf.borrow().own_item(entry, at, kind.as_ref());
        if let Some(kind) = kind {
            let want = IconWant {
                of: IconOf::Kind(kind),
                size,
                seen: None,
                round,
            };
            wants.extend(self.lacks(&want).then_some(want));
        }
        if let Some(path) = own {
            let want = IconWant {
                of: IconOf::Item(path),
                size,
                seen: (entry.kind == EntryKind::File).then_some((entry.size, entry.modified)),
                round,
            };
            wants.extend(self.lacks(&want).then_some(want));
        }
        wants
    }

    /// Whether `want` is to be asked for. When it is here, it is used now.
    fn lacks(&self, want: &IconWant) -> bool {
        let mut shelf = self.shelf.borrow_mut();
        let kept = shelf
            .kept
            .get_mut(&want.of)
            .and_then(|sizes| sizes.iter_mut().find(|kept| kept.size == want.size));
        let Some(kept) = kept else {
            return true;
        };
        kept.used = self.uses.get();
        kept.seen != want.seen
            || kept.round != want.round
            || kept.again.is_some_and(|again| Instant::now() >= again)
    }

    /// Keeps what came, and forgets what was not on screen for longest past [`HELD`].
    pub fn put(&self, ready: IconReady) {
        if !self.on.get() {
            return;
        }
        let IconReady { want, came, own } = ready;
        let mut shelf = self.shelf.borrow_mut();
        let shelf = &mut *shelf;
        let failed = matches!(came, Came::Failed);
        let image = match came {
            Came::Icon(pixels) => Some((pixels.as_bytes().len(), slint::Image::from_rgba8(pixels))),
            Came::None | Came::Failed => None,
        };
        if let IconOf::Kind(kind) = &want.of {
            // A failure tells nothing of the kind.
            let known = shelf.own.entry(kind.clone()).or_default();
            *known = own || (failed && *known);
        }
        // An answer that there is none takes room too.
        let room = size_of::<Kept>()
            + match &want.of {
                IconOf::Item(path) => path.as_os_str().len(),
                IconOf::Kind(_) => 0,
            };
        let sizes = shelf.kept.entry(want.of).or_default();
        let before = sizes.iter().position(|kept| kept.size == want.size);
        let before = before.map(|at| sizes.swap_remove(at));
        shelf.held -= before.as_ref().map_or(0, |kept| kept.bytes);
        // One that cannot be had this time stays as it was.
        let (bytes, image) = match (image, before) {
            (Some((bytes, image)), _) => (bytes + room, Some(image)),
            (None, Some(before)) if failed => (before.bytes, before.image),
            (None, _) => (room, None),
        };
        shelf.held += bytes;
        sizes.push(Kept {
            size: want.size,
            seen: want.seen,
            image,
            bytes,
            again: failed.then(|| Instant::now() + AGAIN),
            round: want.round,
            used: self.uses.get(),
        });
        if shelf.held > HELD {
            shelf.forget(HELD / 4 * 3);
        }
    }

    /// How many bytes are here.
    pub fn held(&self) -> usize {
        self.shelf.borrow().held
    }
}

impl Shelf {
    /// The path of `entry` when it may have an icon beside that of its `kind`: also one that was here
    /// before does not count otherwise, as something else was there then.
    fn own_item(
        &self,
        entry: &Entry,
        at: Whereabouts<'_>,
        kind: Option<&IconKind>,
    ) -> Option<PathBuf> {
        let may_differ = match (kind, entry.kind) {
            (None, EntryKind::Other) => at == Whereabouts::Computer,
            (None, _) => true,
            (Some(IconKind::Folder), _) => folder_may_differ(entry.attributes),
            (Some(kind), _) => self.own.get(kind) == Some(&true),
        };
        may_differ.then(|| own_path(entry, at))?
    }

    /// The icon of `of` at `size`, or that of the size that is best in its place: the next larger one,
    /// or else the largest. One that could not be had at this size is no answer.
    fn best(&self, of: &IconOf, size: u32) -> Option<slint::Image> {
        let sizes = self.kept.get(of)?;
        let answers = |kept: &&Kept| kept.image.is_some() || kept.again.is_none();
        let mut here = sizes.iter().filter(|kept| kept.size == size);
        if let Some(kept) = here.find(answers) {
            return kept.image.clone();
        }
        let others = sizes.iter().filter(|kept| kept.image.is_some());
        let best = others.min_by_key(|kept| (kept.size < size, kept.size.abs_diff(size)));
        best?.image.clone()
    }

    /// Forgets the icons that were not on screen for longest, until `most` bytes are left. Those that
    /// are there now were used last.
    fn forget(&mut self, most: usize) {
        let mut uses: Vec<(u64, usize)> = self
            .kept
            .values()
            .flatten()
            .map(|kept| (kept.used, kept.bytes))
            .collect();
        uses.sort_unstable();
        let mut left = self.held;
        let last = uses.last().map_or(0, |(used, _)| *used);
        let from = uses
            .iter()
            .find(|(used, bytes)| {
                let stays = left <= most || *used == last;
                if !stays {
                    left -= bytes;
                }
                stays
            })
            .map_or(last, |(used, _)| *used);
        for sizes in self.kept.values_mut() {
            sizes.retain(|kept| kept.used >= from);
        }
        self.kept.retain(|_, sizes| !sizes.is_empty());
        self.held = self.kept.values().flatten().map(|kept| kept.bytes).sum();
    }
}

struct State {
    queue: VecDeque<IconWant>,
    /// What each worker asks for, and since when.
    running: HashMap<u64, (IconWant, Instant)>,
    ready: Vec<IconReady>,
    next_id: u64,
    alive: usize,
    stuck: usize,
    /// The folders whose items hang, and how many of them do.
    stuck_in: HashMap<PathBuf, usize>,
    watching: bool,
    closed: bool,
}

/// The folder of the item that is wanted.
fn folder_of(want: &IconWant) -> Option<&Path> {
    match &want.of {
        IconOf::Item(path) => path.parent(),
        IconOf::Kind(_) => None,
    }
}

struct Inner {
    source: IconSource,
    workers: usize,
    timeout: Duration,
    state: Mutex<State>,
    /// There is something to ask for, or the pool goes.
    work: Condvar,
    /// Something is asked for, or the pool goes.
    asked: Condvar,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        // It is not held while the source is asked, so a poisoned one holds whole data.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The threads that ask for icons. They end with it, but for one that hangs.
pub struct IconPool {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for IconPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.inner.lock();
        f.debug_struct("IconPool")
            .field("alive", &state.alive)
            .field("stuck", &state.stuck)
            .finish_non_exhaustive()
    }
}

impl IconPool {
    /// A pool that asks `source`. Its threads start with the first want.
    pub fn new(source: IconSource) -> IconPool {
        IconPool::with(source, WORKERS, ICON_TIMEOUT)
    }

    fn with(source: IconSource, workers: usize, timeout: Duration) -> IconPool {
        IconPool {
            inner: Arc::new(Inner {
                source,
                workers,
                timeout,
                state: Mutex::new(State {
                    queue: VecDeque::new(),
                    running: HashMap::new(),
                    ready: Vec::new(),
                    next_id: 0,
                    alive: 0,
                    stuck: 0,
                    stuck_in: HashMap::new(),
                    watching: false,
                    closed: false,
                }),
                work: Condvar::new(),
                asked: Condvar::new(),
            }),
        }
    }

    /// Asks for `wants`, the first first, and no longer for what was wanted before and is not among them.
    pub fn want(&self, wants: Vec<IconWant>) {
        let inner = &self.inner;
        let mut state = inner.lock();
        let asked: HashSet<&IconWant> = state.running.values().map(|(want, _)| want).collect();
        let queue = wants
            .into_iter()
            .filter(|want| !asked.contains(want))
            .collect();
        state.queue = queue;
        if !state.queue.is_empty() {
            start_threads(inner, &mut state);
            shed(&mut state);
        }
        drop(state);
        inner.work.notify_all();
    }

    /// What came since the last call.
    pub fn take_ready(&self) -> Vec<IconReady> {
        std::mem::take(&mut self.inner.lock().ready)
    }

    /// Whether nothing waits, is asked for, or is there to be taken.
    pub fn is_idle(&self) -> bool {
        let state = self.inner.lock();
        state.queue.is_empty() && state.running.is_empty() && state.ready.is_empty()
    }
}

impl Drop for IconPool {
    fn drop(&mut self) {
        self.inner.lock().closed = true;
        self.inner.work.notify_all();
        self.inner.asked.notify_all();
    }
}

/// Starts the workers that are missing, and the watchdog. A thread that the system does not give is
/// tried again with the next want.
fn start_threads(inner: &Arc<Inner>, state: &mut State) {
    if state.closed {
        return;
    }
    while state.alive < inner.workers && state.stuck < MAX_STUCK {
        state.next_id += 1;
        let id = state.next_id;
        let shared = Arc::clone(inner);
        let spawned = std::thread::Builder::new()
            .name("rf-ui-icons".to_owned())
            .spawn(move || work(&shared, id));
        if spawned.is_err() {
            break;
        }
        state.alive += 1;
    }
    if !state.watching {
        let shared = Arc::clone(inner);
        let spawned = std::thread::Builder::new()
            .name("rf-ui-icons-watch".to_owned())
            .spawn(move || watch(&shared));
        state.watching = spawned.is_ok();
    }
}

/// With no worker left and no room for another, what waits fails at once; and before that the items of a
/// folder in which [`MAX_STUCK_HERE`] hang.
fn shed(state: &mut State) {
    let is_over = state.stuck >= MAX_STUCK && state.alive == 0;
    if !is_over && state.stuck_in.values().all(|stuck| *stuck < MAX_STUCK_HERE) {
        return;
    }
    let hangs = |want: &IconWant| {
        let stuck = folder_of(want).and_then(|folder| state.stuck_in.get(folder));
        is_over || stuck.is_some_and(|stuck| *stuck >= MAX_STUCK_HERE)
    };
    let (gone, stay) = std::mem::take(&mut state.queue)
        .into_iter()
        .partition::<Vec<_>, _>(hangs);
    state.queue = stay.into();
    state.ready.extend(gone.into_iter().map(failed));
}

fn failed(want: IconWant) -> IconReady {
    IconReady {
        want,
        came: Came::Failed,
        own: false,
    }
}

/// A worker: asks for what is first in the queue until the pool goes, or it was given up.
fn work(inner: &Arc<Inner>, id: u64) {
    // What the system sets up for the first icon serves the others.
    let _stay = icons::stay();
    loop {
        let want = {
            let mut state = inner.lock();
            loop {
                if state.closed {
                    state.alive = state.alive.saturating_sub(1);
                    return;
                }
                if let Some(want) = state.queue.pop_front() {
                    state.running.insert(id, (want.clone(), Instant::now()));
                    break want;
                }
                let waits = inner.work.wait(state);
                state = waits.unwrap_or_else(PoisonError::into_inner);
            }
        };
        inner.asked.notify_all();
        let (came, own) = guarded(|| (inner.source)(&want)).unwrap_or((Came::Failed, false));
        let mut state = inner.lock();
        if state.running.remove(&id).is_none() {
            // Given up: another has taken its place.
            state.stuck = state.stuck.saturating_sub(1);
            if let Some(folder) = folder_of(&want)
                && let Some(stuck) = state.stuck_in.get_mut(folder)
            {
                *stuck -= 1;
                if *stuck == 0 {
                    state.stuck_in.remove(folder);
                }
            }
            return;
        }
        state.ready.push(IconReady { want, came, own });
    }
}

/// The watchdog: gives up each thread whose call takes longer than the pool lets it, and starts another
/// in its place. It sleeps while nothing is asked for.
fn watch(inner: &Arc<Inner>) {
    let step = WATCH_STEP
        .min(inner.timeout / 4)
        .max(Duration::from_millis(1));
    let mut state = inner.lock();
    loop {
        if state.closed {
            return;
        }
        state = if state.running.is_empty() {
            let waits = inner.asked.wait(state);
            waits.unwrap_or_else(PoisonError::into_inner)
        } else {
            let waits = inner.asked.wait_timeout(state, step);
            waits.unwrap_or_else(PoisonError::into_inner).0
        };
        let late: Vec<u64> = state
            .running
            .iter()
            .filter(|(_, (_, since))| since.elapsed() >= inner.timeout)
            .map(|(id, _)| *id)
            .collect();
        if late.is_empty() {
            continue;
        }
        for id in late {
            if let Some((want, _)) = state.running.remove(&id) {
                state.alive = state.alive.saturating_sub(1);
                state.stuck += 1;
                if let Some(folder) = folder_of(&want) {
                    *state.stuck_in.entry(folder.to_owned()).or_default() += 1;
                }
                state.ready.push(failed(want));
            }
        }
        start_threads(inner, &mut state);
        shed(&mut state);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::UNIX_EPOCH;

    use super::*;

    /// How long a test waits for what should come.
    const WAIT: Duration = Duration::from_secs(20);

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry::new(name, kind)
    }

    fn text() -> IconKind {
        IconKind::File(Some("txt".to_owned()))
    }

    fn pixels(side: u32) -> Came {
        Came::Icon(Pixels::new(side, side))
    }

    /// `want` is answered with `came`.
    fn answer(shelf: &IconShelf, want: &IconWant, came: Came, own: bool) {
        shelf.put(IconReady {
            want: want.clone(),
            came,
            own,
        });
    }

    fn width(image: Option<slint::Image>) -> u32 {
        image.map_or(0, |image| image.size().width)
    }

    fn shelf() -> IconShelf {
        let shelf = IconShelf::default();
        assert!(shelf.set_on(true));
        shelf
    }

    #[test]
    fn what_an_item_is_and_where_it_is_say_which_icons_it_has() {
        let folder = std::env::temp_dir().join("rf-icons");
        let on_disk = Whereabouts::Disk(&folder);
        let file = entry("a.TXT", EntryKind::File);
        assert_eq!(kind_of(&file, on_disk), Some(text()));
        assert_eq!(own_path(&file, on_disk), Some(folder.join("a.TXT")));
        assert_eq!(kind_of(&file, Whereabouts::Nowhere), Some(text()));
        assert_eq!(own_path(&file, Whereabouts::Nowhere), None);
        let itself = Whereabouts::Itself(&folder);
        assert_eq!(own_path(&file, itself), Some(folder.clone()));
        let sub = entry("b", EntryKind::Dir);
        assert_eq!(kind_of(&sub, on_disk), Some(IconKind::Folder));
        // A link shows what it leads to, which only its own icon knows.
        let link = entry("c", EntryKind::Symlink);
        assert_eq!(kind_of(&link, on_disk), None);
        assert_eq!(own_path(&link, on_disk), Some(folder.join("c")));
        assert!(has_badge(&link) && !has_badge(&file) && !has_badge(&sub));
        assert_eq!(has_badge(&entry("d.LNK", EntryKind::File)), cfg!(windows));
        // Asking for one that a cloud drive has online would download it.
        let mut online = file.clone();
        online.attributes.insert(Attributes::OFFLINE);
        assert_eq!(own_path(&online, on_disk), None);
        // A drive of 내 PC is where it leads.
        let mut drive = entry("Data", EntryKind::Dir);
        drive.origin = Some(folder.clone());
        assert_eq!(kind_of(&drive, Whereabouts::Computer), None);
        assert_eq!(own_path(&drive, Whereabouts::Computer), Some(folder));
    }

    #[test]
    fn a_kind_s_icon_shows_first_and_the_item_s_own_once_it_comes() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let file = entry("a.txt", EntryKind::File);
        assert_eq!(width(shelf.icon(&file, at, 16)), 0);
        let wants = shelf.wants(&file, at, 16);
        let kinds: Vec<_> = wants.iter().map(|want| want.of.clone()).collect();
        assert_eq!(kinds, [IconOf::Kind(text())]);
        answer(&shelf, &wants[0], pixels(16), true);
        assert_eq!(width(shelf.icon(&file, at, 16)), 16);
        // Its kind may have others: now its own is asked for.
        let wants = shelf.wants(&file, at, 16);
        let kinds: Vec<_> = wants.iter().map(|want| want.of.clone()).collect();
        assert_eq!(kinds, [IconOf::Item(folder.join("a.txt"))]);
        answer(&shelf, &wants[0], pixels(15), false);
        assert_eq!(width(shelf.icon(&file, at, 16)), 15);
        assert_eq!(shelf.wants(&file, at, 16), []);
        // Another of the kind shows the kind's, also when it turns out to have none of its own.
        let other = entry("b.txt", EntryKind::File);
        assert_eq!(width(shelf.icon(&other, at, 16)), 16);
        let wants = shelf.wants(&other, at, 16);
        answer(&shelf, &wants[0], Came::None, false);
        assert_eq!(width(shelf.icon(&other, at, 16)), 16);
        assert_eq!(shelf.wants(&other, at, 16), []);
        let mut of = HashSet::from([IconOf::Kind(text())]);
        assert!(IconShelf::concerns(&other, at, &of));
        of = HashSet::from([IconOf::Item(folder.join("a.txt"))]);
        assert!(IconShelf::concerns(&file, at, &of) && !IconShelf::concerns(&other, at, &of));
    }

    #[test]
    fn a_kind_whose_items_are_all_alike_asks_for_none_of_theirs() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let file = entry("a.txt", EntryKind::File);
        answer(&shelf, &shelf.wants(&file, at, 16)[0], pixels(16), false);
        assert_eq!(shelf.wants(&file, at, 16), []);
        let last = entry("z.txt", EntryKind::File);
        assert_eq!(shelf.wants(&last, at, 16), []);
    }

    #[test]
    fn another_size_shows_until_the_right_one_comes() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let file = entry("a.txt", EntryKind::File);
        for size in [16, 96, 256] {
            let wants = shelf.wants(&file, at, size);
            answer(&shelf, &wants[0], pixels(size), false);
        }
        let shows = |size| width(shelf.icon(&file, at, size));
        assert_eq!([shows(16), shows(96), shows(256)], [16, 96, 256]);
        assert_eq!(shows(48), 96, "the next larger one");
        assert_eq!(shows(300), 256, "or the largest");
        assert_eq!(shelf.wants(&file, at, 48).len(), 1, "it is asked for");
        // None of this size is an answer too: no other size is drawn in its place.
        let wants = shelf.wants(&file, at, 48);
        answer(&shelf, &wants[0], Came::None, false);
        assert_eq!(shows(48), 0);
    }

    #[test]
    fn an_item_that_changed_is_asked_for_again_and_shows_what_it_had_until_then() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let mut link = entry("a", EntryKind::Symlink);
        let wants = shelf.wants(&link, at, 16);
        assert_eq!(wants.len(), 1);
        answer(&shelf, &wants[0], pixels(16), false);
        assert_eq!(shelf.wants(&link, at, 16), []);
        // F5 asks for all of them again.
        shelf.ask_anew();
        let anew = shelf.wants(&link, at, 16);
        assert_eq!(anew.len(), 1);
        assert_eq!(width(shelf.icon(&link, at, 16)), 16);
        // What was asked for before that and comes now is no answer.
        answer(&shelf, &wants[0], pixels(16), false);
        assert_eq!(shelf.wants(&link, at, 16), anew);
        let wants = anew;
        // One that cannot be had now leaves the one it had, and is let be for a while.
        answer(&shelf, &wants[0], Came::Failed, false);
        assert_eq!(width(shelf.icon(&link, at, 16)), 16);
        assert_eq!(shelf.wants(&link, at, 16), []);
        // A file is told by its length and its time.
        link.kind = EntryKind::File;
        link.name = "a.exe".into();
        let kind = shelf.wants(&link, at, 16);
        answer(&shelf, &kind[0], pixels(16), true);
        let own = shelf.wants(&link, at, 16);
        answer(&shelf, &own[0], pixels(15), false);
        assert_eq!(shelf.wants(&link, at, 16), []);
        link.modified = Some(UNIX_EPOCH + Duration::from_secs(1));
        assert_eq!(shelf.wants(&link, at, 16).len(), 1);
        assert_eq!(width(shelf.icon(&link, at, 16)), 15);
    }

    #[test]
    fn what_was_at_the_path_before_lends_it_no_icon() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let link = entry("a.txt", EntryKind::Symlink);
        answer(&shelf, &shelf.wants(&link, at, 16)[0], pixels(15), false);
        assert_eq!(width(shelf.icon(&link, at, 16)), 15);
        // The link went, and a file of the same name came, whose kind has no others.
        let file = entry("a.txt", EntryKind::File);
        assert_eq!(width(shelf.icon(&file, at, 16)), 0);
        answer(&shelf, &shelf.wants(&file, at, 16)[0], pixels(16), false);
        assert_eq!(width(shelf.icon(&file, at, 16)), 16);
    }

    #[test]
    fn one_that_cannot_be_had_at_a_size_shows_as_it_is_at_another() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let link = entry("a", EntryKind::Symlink);
        answer(&shelf, &shelf.wants(&link, at, 48)[0], pixels(48), false);
        let wants = shelf.wants(&link, at, 16);
        assert_eq!(width(shelf.icon(&link, at, 16)), 48);
        answer(&shelf, &wants[0], Came::Failed, false);
        assert_eq!(width(shelf.icon(&link, at, 16)), 48);
        assert_eq!(shelf.wants(&link, at, 16), []);
    }

    #[test]
    fn an_answer_that_there_is_none_takes_room_too() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let link = entry(&"a".repeat(200), EntryKind::Symlink);
        answer(&shelf, &shelf.wants(&link, at, 16)[0], Came::None, false);
        assert!(shelf.held() > 200);
    }

    #[test]
    fn turned_off_there_are_none_and_nothing_is_kept() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        let file = entry("a.txt", EntryKind::File);
        let wants = shelf.wants(&file, at, 16);
        answer(&shelf, &wants[0], pixels(16), false);
        assert!(shelf.held() > 0 && !shelf.set_on(true));
        assert!(shelf.set_on(false));
        assert_eq!(shelf.held(), 0);
        assert!(shelf.icon(&file, at, 16).is_none());
        assert_eq!(shelf.wants(&file, at, 16), []);
        // One that comes late is not taken.
        answer(&shelf, &wants[0], pixels(16), false);
        assert_eq!(shelf.held(), 0);
    }

    #[test]
    fn those_unseen_for_longest_go_past_the_budget() {
        let shelf = shelf();
        let folder = std::env::temp_dir();
        let at = Whereabouts::Disk(&folder);
        // 256 pixels a side are 256 KiB: 256 of them fill the budget.
        let link = |n: usize| entry(&format!("{n}"), EntryKind::Symlink);
        for n in 0..300 {
            for want in shelf.wants(&link(n), at, 256) {
                answer(&shelf, &want, pixels(256), false);
            }
            // The first is always on screen.
            shelf.wants(&link(0), at, 256);
        }
        assert!(shelf.held() <= HELD, "{}", shelf.held());
        assert!(shelf.held() > HELD / 2);
        assert_eq!(width(shelf.icon(&link(0), at, 256)), 256);
        assert_eq!(width(shelf.icon(&link(1), at, 256)), 0);
        assert_eq!(width(shelf.icon(&link(299), at, 256)), 256);
    }

    #[test]
    fn a_picture_that_is_too_large_is_made_smaller_and_no_other_is_made_larger() {
        let side = |icon, size| match pixels_of(icon, size) {
            Came::Icon(pixels) => pixels.width(),
            Came::None => 0,
            Came::Failed => u32::MAX,
        };
        let made = |side: u32| {
            Icon::Made(Thumb {
                width: side,
                height: side,
                rgba: vec![255; (side * side * 4) as usize],
            })
        };
        assert_eq!(side(made(48), 16), 16);
        assert_eq!(side(made(48), 96), 48);
        assert_eq!(side(Icon::None, 16), 0);
        assert_eq!(side(Icon::Failed("no".to_owned()), 16), u32::MAX);
        let broken = Icon::Made(Thumb {
            width: 9,
            height: 9,
            rgba: vec![0; 5],
        });
        assert_eq!(side(broken, 16), u32::MAX);
        // The files of an icon theme.
        let dir = tempfile::tempdir().expect("a folder");
        let png = dir.path().join("a.png");
        RgbaImage::new(64, 64).save(&png).expect("a picture");
        assert_eq!(side(Icon::File(png), 24), 24);
        let svg = dir.path().join("a.svg");
        let drawing = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\">\
                       <rect width=\"16\" height=\"16\"/></svg>";
        std::fs::write(&svg, drawing).expect("a drawing");
        assert_eq!(side(Icon::File(svg), 48), 48, "a drawing fills any size");
        assert_eq!(side(Icon::File(dir.path().join("no.png")), 24), u32::MAX);
    }

    fn want(n: usize) -> IconWant {
        IconWant {
            of: IconOf::Item(PathBuf::from(format!("{n}"))),
            size: 16,
            seen: None,
            round: 0,
        }
    }

    /// The number of a [`want`].
    fn number(want: &IconWant) -> usize {
        match &want.of {
            IconOf::Item(path) => path.to_string_lossy().parse().expect("a number"),
            IconOf::Kind(_) => usize::MAX,
        }
    }

    /// What `pool` makes until it is idle.
    fn all(pool: &IconPool) -> Vec<IconReady> {
        let since = Instant::now();
        let mut ready = Vec::new();
        while !pool.is_idle() {
            assert!(since.elapsed() < WAIT, "{pool:?}");
            ready.extend(pool.take_ready());
            std::thread::sleep(Duration::from_millis(2));
        }
        ready
    }

    #[test]
    fn the_first_wanted_comes_first_and_one_no_longer_wanted_not_at_all() {
        let (asked, order) = mpsc::channel();
        let (go, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let source: IconSource = Arc::new(move |want: &IconWant| {
            asked.send(number(want)).expect("the test");
            let _ = gate.lock().expect("the gate").recv();
            (Came::None, false)
        });
        let pool = IconPool::with(source, 1, WAIT);
        pool.want(vec![want(1), want(2), want(3)]);
        assert_eq!(order.recv_timeout(WAIT), Ok(1));
        // The list went on: 1 is under way, 2 is not on screen any more.
        pool.want(vec![want(4), want(1), want(3)]);
        for _ in 0..3 {
            go.send(()).expect("the worker");
        }
        let came: Vec<usize> = all(&pool).iter().map(|ready| number(&ready.want)).collect();
        assert_eq!(came, [1, 4, 3]);
        assert_eq!(order.try_iter().collect::<Vec<_>>(), [4, 3]);
    }

    #[test]
    fn a_source_that_breaks_or_hangs_costs_that_one_icon() {
        let (_held, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let source: IconSource = Arc::new(move |want: &IconWant| {
            match folder_of(want).and_then(Path::to_str) {
                Some("0") => {
                    let _ = gate.lock().map(|gate| gate.recv());
                }
                Some("1") => panic!("the system's code broke"),
                _ => {}
            }
            (Came::None, true)
        });
        let pool = IconPool::with(source, 1, Duration::from_millis(300));
        // Each in a folder of its own: where the trace of the panic takes longer to write than the pool
        // waits, that one hangs too, and with two of one folder the rest of it fails.
        let apart = |n: usize| IconWant {
            of: IconOf::Item(Path::new(&n.to_string()).join("icon")),
            ..want(n)
        };
        pool.want((0..4).map(apart).collect());
        let mut came = all(&pool);
        came.sort_by(|a, b| folder_of(&a.want).cmp(&folder_of(&b.want)));
        let failed: Vec<bool> = came
            .iter()
            .map(|ready| matches!(ready.came, Came::Failed))
            .collect();
        assert_eq!(failed, [true, true, false, false]);
    }

    #[test]
    fn with_too_many_that_hang_the_rest_fails_at_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counts = Arc::clone(&calls);
        let source: IconSource = Arc::new(move |_: &IconWant| {
            counts.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(WAIT * 3);
            (Came::None, false)
        });
        let pool = IconPool::with(source, 2, Duration::from_millis(50));
        let since = Instant::now();
        // Each in a folder of its own: those of one folder fail sooner.
        let apart = |n| IconWant {
            of: IconOf::Item(PathBuf::from(format!("{n}/icon"))),
            ..want(n)
        };
        pool.want((0..30).map(apart).collect());
        let came = all(&pool);
        assert!(since.elapsed() < WAIT);
        assert_eq!(came.len(), 30);
        assert!(came.iter().all(|ready| matches!(ready.came, Came::Failed)));
        let calls = calls.load(Ordering::SeqCst);
        assert!((MAX_STUCK..=MAX_STUCK + 1).contains(&calls), "{calls}");
    }

    #[test]
    fn a_folder_whose_items_hang_leaves_threads_to_the_others() {
        let (_held, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let source: IconSource = Arc::new(move |want: &IconWant| {
            if folder_of(want) == Some(Path::new("gone")) {
                // The first one waits for the gate, the others for the first.
                let _ = gate.lock().map(|gate| gate.recv());
            }
            (Came::None, false)
        });
        let pool = IconPool::with(source, 2, Duration::from_millis(50));
        let of = |folder: &str, n: usize| IconWant {
            of: IconOf::Item(Path::new(folder).join(n.to_string())),
            ..want(n)
        };
        let gone = (0..30).map(|n| of("gone", n));
        pool.want(gone.chain((0..30).map(|n| of("here", n))).collect());
        for ready in all(&pool) {
            let is_here = folder_of(&ready.want) == Some(Path::new("here"));
            assert_eq!(matches!(ready.came, Came::None), is_here, "{ready:?}");
        }
        // Nor is another item of it asked for later.
        let since = Instant::now();
        pool.want(vec![of("gone", 40), of("here", 40)]);
        assert_eq!(all(&pool).len(), 2);
        assert!(since.elapsed() < WAIT / 2, "{:?}", since.elapsed());
        assert!(pool.inner.lock().stuck < MAX_STUCK);
    }

    #[test]
    fn lists_have_small_icons_and_no_view_asks_for_one_past_the_largest() {
        assert_eq!(icon_side(ViewMode::Details), 16);
        assert_eq!(icon_side(ViewMode::List), 16);
        assert_eq!(icon_side(ViewMode::MediumIcons), 48);
        assert_eq!(icon_side(ViewMode::ExtraLargeIcons), 160);
        assert_eq!(physical(16, 1.5), 24);
        assert_eq!(physical(160, 2.0), 320.min(icons::LARGEST_ICON));
        assert_eq!(physical(256, 3.0), icons::LARGEST_ICON);
    }
}
