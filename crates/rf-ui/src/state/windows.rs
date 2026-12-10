//! The app's windows as a list (LAY-07): which are open, in the order they were active in, and
//! what closing one leaves; and where a new window opens beside the one it came from. Pure: the
//! windows themselves, their controllers and the services they share are `crate::windows`'s.

use super::layout::{physical, whole_on};
use super::{DEFAULT_WINDOW, Placement, SavedPlace, Screen, placement};

/// A window of the app, for as long as the app runs: ids are never given twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(u64);

/// What closing a window leaves ([`WindowList::close`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    /// Other windows are open: only this one goes, and `next`, the one active last of them,
    /// takes what the window that closed leaves.
    Others { next: WindowId },
    /// It was the last window: the app ends.
    Last,
    /// No such window is open.
    NotOpen,
}

/// The open windows, in the order they were last active.
#[derive(Clone, Debug, Default)]
pub struct WindowList {
    /// The number of the next window to open.
    next: u64,
    /// The open windows, the one active last at the end.
    open: Vec<WindowId>,
}

impl WindowList {
    /// A new window opens: it has an id of its own, and is the active one.
    pub fn open(&mut self) -> WindowId {
        self.next += 1;
        let id = WindowId(self.next);
        self.open.push(id);
        id
    }

    /// Window `id` became the active one (it took the keys). `false` when nothing changed: it
    /// was the active one already, or it is not open.
    pub fn activate(&mut self, id: WindowId) -> bool {
        let Some(at) = self.open.iter().position(|open| *open == id) else {
            return false;
        };
        if at + 1 == self.open.len() {
            return false;
        }
        self.open.remove(at);
        self.open.push(id);
        true
    }

    /// Window `id` closes.
    pub fn close(&mut self, id: WindowId) -> CloseOutcome {
        let Some(at) = self.open.iter().position(|open| *open == id) else {
            return CloseOutcome::NotOpen;
        };
        self.open.remove(at);
        match self.open.last() {
            Some(&next) => CloseOutcome::Others { next },
            None => CloseOutcome::Last,
        }
    }

    /// The window active last, if any is open.
    pub fn active(&self) -> Option<WindowId> {
        self.open.last().copied()
    }

    /// The open windows, the one active last first.
    pub fn by_activity(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.open.iter().rev().copied()
    }

    pub fn contains(&self, id: WindowId) -> bool {
        self.open.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}

/// How far down and right of the window it came from a new window opens, in logical pixels.
pub const CASCADE: u32 = 32;

/// Where a new window opens beside the window it came from, whose own place and size (kept
/// while it is maximized too) are `opener`: a [`CASCADE`] step down and right, at its size,
/// never maximized. A step that would leave it partly off the screen the opener is on starts
/// again at that screen's top left corner, a step in, rather than being pushed against the
/// edge time after time. Then it is put on the screens as a window of the last run is
/// ([`placement`]). Where the system does not tell the opener's place (Wayland), the system
/// places the new one too.
pub fn cascade(opener: SavedPlace, screens: &[Screen]) -> Placement {
    let size = opener.size;
    let position = opener.position.map(|corner| {
        let on = screens
            .iter()
            .find(|screen| contains(screen, corner))
            .or(screens.first());
        let scale = on.map_or(1.0, |screen| screen.scale);
        let (step, _) = physical((CASCADE, CASCADE), scale);
        let step = i32::try_from(step).unwrap_or(i32::MAX);
        let next = (corner.0.saturating_add(step), corner.1.saturating_add(step));
        match on {
            Some(screen) if !whole_on(next, size.unwrap_or(DEFAULT_WINDOW), screen) => {
                (screen.x.saturating_add(step), screen.y.saturating_add(step))
            }
            _ => next,
        }
    });
    placement(
        SavedPlace {
            position,
            size,
            maximized: false,
        },
        screens,
    )
}

/// Whether `corner` is on `screen`.
fn contains(screen: &Screen, corner: (i32, i32)) -> bool {
    let inside = |at: i32, start: i32, room: u32| {
        i64::from(at) >= i64::from(start) && i64::from(at) < i64::from(start) + i64::from(room)
    };
    inside(corner.0, screen.x, screen.width) && inside(corner.1, screen.y, screen.height)
}
