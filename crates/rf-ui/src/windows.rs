//! The app's windows (LAY-07): every main window open on the thread of the event loop, each
//! with its controller, in the order they were active in ([`WindowList`]). The windows share
//! one job engine, one saver of the settings, the notifications and the tray icon; each keeps
//! its own panes, tabs, dialogs and menus. A window's callbacks find their own controller by
//! its [`WindowId`] ([`with`]); what the app hears from outside a window (the engine's events,
//! a second start's request, the end of the loop) goes to every window, or to the one that was
//! active last ([`with_active`]).
//!
//! It also keeps the record of the drag of rows in flight (DND-01, 창↔창): the window a drag of
//! its rows leaves as the system's drag notes what it carries ([`take_off`]) before the system
//! takes it, and forgets it as the system tells its end ([`landed`]). Another window the drag
//! comes over reads the registry's record ([`flight`]), which it shares, and never calls into
//! the window it came from, which may be inside the system's loop of that drag, its state free
//! but its stack not.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::ComponentHandle as _;

use crate::MainWindow;
use crate::controller::Controller;
use crate::state::Flight;
use crate::state::windows::WindowList;
pub use crate::state::windows::{CloseOutcome, WindowId};

thread_local! {
    static WINDOWS: Windows = Windows::default();
}

/// The windows of this thread: their ids in the order they were active in, and each one's
/// window and controller, which the list keeps alive until the window closes.
#[derive(Default)]
struct Windows {
    list: RefCell<WindowList>,
    open: RefCell<Vec<Open>>,
    /// The window the start puts in front of the others ([`set_start_front`]), and whether it
    /// has come to the front since.
    front: Cell<Option<(WindowId, bool)>>,
    /// The drag of rows a window carries out as the system's drag, until the system tells its
    /// end ([`take_off`], [`landed`]). Shared, not copied, with the windows it passes over.
    flight: RefCell<Option<Rc<Flight>>>,
}

/// One window of the list.
struct Open {
    id: WindowId,
    /// Keeps the window alive: its controller holds it weakly. `None` for a window that someone
    /// else holds (the tests' benches).
    window: Option<MainWindow>,
    controller: Rc<Controller>,
}

/// A new id for a window that is about to open, the active one from now on. The window joins
/// the list with [`insert`].
pub fn reserve() -> WindowId {
    WINDOWS.with(|windows| windows.list.borrow_mut().open())
}

/// The window `id` ([`reserve`]) opens with `controller`; `window` is kept alive with it until
/// it closes ([`close`]), unless `None`.
pub fn insert(id: WindowId, window: Option<&MainWindow>, controller: Rc<Controller>) {
    WINDOWS.with(|windows| {
        windows.open.borrow_mut().push(Open {
            id,
            window: window.map(slint::ComponentHandle::clone_strong),
            controller,
        });
    });
}

/// The controller of the window `id`, when it is open.
fn controller(id: WindowId) -> Option<Rc<Controller>> {
    WINDOWS.with(|windows| {
        windows
            .open
            .borrow()
            .iter()
            .find(|open| open.id == id)
            .map(|open| Rc::clone(&open.controller))
    })
}

/// A handle on the controller of the window `id` that does not keep it: it no longer upgrades
/// once the window has closed and nothing else holds its controller.
#[cfg(test)]
pub fn weak(id: WindowId) -> Option<std::rc::Weak<Controller>> {
    controller(id).map(|controller| Rc::downgrade(&controller))
}

/// Calls `f` with the controller of the window `id`; `None`, without calling it, when that
/// window is not open (before it opens, after it closes, or on another thread). The list is
/// not borrowed while `f` runs, so that `f` may open or close windows.
pub fn with<R>(id: WindowId, f: impl FnOnce(&Controller) -> R) -> Option<R> {
    let controller = controller(id)?;
    Some(f(&controller))
}

/// Calls `f` with the controller of `window`; `None`, without calling it, when that window is not
/// open.
pub fn with_window<R>(window: &MainWindow, f: impl FnOnce(&Controller) -> R) -> Option<R> {
    let controller = WINDOWS.with(|windows| {
        let is_it = |open: &&Open| {
            let shown = open.window.as_ref();
            shown.is_some_and(|shown| std::ptr::eq(shown.window(), window.window()))
        };
        let open = windows.open.borrow();
        open.iter()
            .find(is_it)
            .map(|open| Rc::clone(&open.controller))
    })?;
    Some(f(&controller))
}

/// The window that was active last, of those open.
pub fn active() -> Option<WindowId> {
    WINDOWS.with(|windows| {
        let open = windows.open.borrow();
        let list = windows.list.borrow();
        list.by_activity()
            .find(|id| open.iter().any(|open| open.id == *id))
    })
}

/// Calls `f` with the controller of the window that was active last; `None` when no window is
/// open.
pub fn with_active<R>(f: impl FnOnce(&Controller) -> R) -> Option<R> {
    with(active()?, f)
}

/// Calls `f` with every window's controller, the one active last first. Windows that open or
/// close while it runs are not taken in or left out.
pub fn for_each(mut f: impl FnMut(&Controller)) {
    let controllers: Vec<Rc<Controller>> = WINDOWS.with(|windows| {
        let open = windows.open.borrow();
        let list = windows.list.borrow();
        list.by_activity()
            .filter_map(|id| open.iter().find(|open| open.id == id))
            .map(|open| Rc::clone(&open.controller))
            .collect()
    });
    for controller in &controllers {
        f(controller);
    }
}

/// The ids of the open windows, the one active last first.
pub fn by_activity() -> Vec<WindowId> {
    WINDOWS.with(|windows| {
        let open = windows.open.borrow();
        let list = windows.list.borrow();
        list.by_activity()
            .filter(|id| open.iter().any(|open| open.id == *id))
            .collect()
    })
}

/// The ids of the open windows in the order they opened: the order the settings keep them in.
pub fn in_order() -> Vec<WindowId> {
    WINDOWS.with(|windows| windows.open.borrow().iter().map(|open| open.id).collect())
}

/// The ids of the open windows other than `id`, the one active last first.
pub fn others(id: WindowId) -> Vec<WindowId> {
    WINDOWS.with(|windows| {
        let open = windows.open.borrow();
        let list = windows.list.borrow();
        list.by_activity()
            .filter(|other| *other != id && open.iter().any(|open| open.id == *other))
            .collect()
    })
}

/// How many windows are open.
pub fn count() -> usize {
    WINDOWS.with(|windows| windows.open.borrow().len())
}

/// The window `id` became the active one (it took the focus, or the user used it).
pub fn activate(id: WindowId) {
    WINDOWS.with(|windows| {
        windows.list.borrow_mut().activate(id);
    });
}

/// The start opened several windows and puts `id`, the one that was active at the last end, in
/// front of them with the keys. Until the user changes the front, a window that comes to the
/// front by itself (the job panel's own window, which a window opens as it finds its folders,
/// after `id` came forward) leaves the keys to `id`, and its own main window does not become
/// the active one ([`start_front`]).
pub fn set_start_front(id: WindowId) {
    WINDOWS.with(|windows| windows.front.set(Some((id, false))));
}

/// The window the start puts in front ([`set_start_front`]), while it is open and the user has
/// not changed the front since: pressed a key or a mouse button in a window ([`user_pressed`]),
/// or brought another main window forward after this one came there ([`came_forward`]).
pub fn start_front() -> Option<WindowId> {
    let (id, _) = WINDOWS.with(|windows| windows.front.get())?;
    let open = WINDOWS.with(|windows| windows.open.borrow().iter().any(|open| open.id == id));
    open.then_some(id)
}

/// The user pressed a key or a mouse button in a window: the front is theirs from now on.
pub fn user_pressed() {
    WINDOWS.with(|windows| windows.front.set(None));
}

/// The main window `id` came to the front with the keys (winit's `Focused`). The window the
/// start puts in front does as the start asks; another, after it, does as the user asks (a
/// click on its title bar, the system's keys that switch windows): the front is the user's from
/// now on. Before it, another is the system's, as the windows show one after another.
pub fn came_forward(id: WindowId) {
    WINDOWS.with(|windows| {
        let front = match windows.front.get() {
            Some((front, _)) if front == id => Some((front, true)),
            Some((_, true)) => None,
            before => before,
        };
        windows.front.set(front);
    });
}

/// The window `id` closes: it leaves the list, and its controller and window go once nothing
/// else holds them. Says whether others remain, and which of them was active last.
pub fn close(id: WindowId) -> CloseOutcome {
    let (outcome, gone) = WINDOWS.with(|windows| {
        let outcome = windows.list.borrow_mut().close(id);
        let mut open = windows.open.borrow_mut();
        let gone = open
            .iter()
            .position(|open| open.id == id)
            .map(|at| open.remove(at));
        (outcome, gone)
    });
    // Dropped on the next turn of the event loop, with nothing borrowed: the window's own
    // callback that closed it may still be running.
    if let Some(gone) = gone {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || drop(gone));
    }
    outcome
}

/// Every window leaves the list, as the app ends: their controllers stop their listings and
/// watches.
pub fn clear() {
    let gone = WINDOWS.with(|windows| {
        let mut list = windows.list.borrow_mut();
        // Closed one by one: an id is never given twice, not even after this.
        let ids: Vec<WindowId> = list.by_activity().collect();
        for id in ids {
            list.close(id);
        }
        windows.front.set(None);
        windows.flight.take();
        windows.open.take()
    });
    drop(gone);
}

/// A drag of rows of the window `flight.window` goes out as the system's drag: the other
/// windows find what it carries in `flight` while it is in flight ([`flight`]). It takes the
/// place of any earlier one, whose end the system no longer tells.
pub fn take_off(flight: Flight) {
    WINDOWS.with(|windows| *windows.flight.borrow_mut() = Some(Rc::new(flight)));
}

/// The system's drag that carries the drag of rows `id` is over, dropped or not: the record of
/// it goes. Nothing for the end of an earlier drag, which comes late.
pub fn landed(id: u64) {
    WINDOWS.with(|windows| {
        windows
            .flight
            .borrow_mut()
            .take_if(|flight| flight.id == id);
    });
}

/// The drag of rows that a window of the app carries out as the system's drag, while it is in
/// flight ([`take_off`]); `None` when none is. The record itself, not a copy of its items: the
/// system asks every few tens of milliseconds while a drag moves.
pub fn flight() -> Option<Rc<Flight>> {
    WINDOWS.with(|windows| windows.flight.borrow().clone())
}

/// Posts `f` to the event loop, for the window that is active then; nothing when the loop has
/// ended or no window is open.
pub fn post_active(f: impl FnOnce(&Controller) + Send + 'static) {
    post_to_loop(move || {
        with_active(f);
    });
}

/// Posts `f` to the event loop, for the window `id`, or, once that one has closed, for the
/// window active then: the answer of a worker to a request from outside, which any window may
/// take. Nothing when the loop has ended or no window is open (the app ends).
pub fn post_or_active(id: WindowId, f: impl FnOnce(&Controller) + Send + 'static) {
    post_to_loop(move || {
        let open = Some(id).filter(|id| controller(*id).is_some());
        if let Some(id) = open.or_else(active) {
            with(id, f);
        }
    });
}

/// Posts `f` to the event loop, whatever windows are open then, none included: the answer of a
/// worker that the app asked for, not a window. Nothing when the loop has ended.
pub fn post_app(f: impl FnOnce() + Send + 'static) {
    post_to_loop(f);
}

/// Posts `f` to the event loop, for every window open then.
pub fn post_all(f: impl Fn(&Controller) + Send + 'static) {
    post_to_loop(move || for_each(|controller| f(controller)));
}

/// Runs `f` on the thread of the event loop as it turns; nothing when the loop has ended.
#[cfg(not(test))]
fn post_to_loop(f: impl FnOnce() + Send + 'static) {
    // An error means the event loop has ended; there is no window left to update.
    let _ = slint::invoke_from_event_loop(f);
}

/// The tests have no event loop: what is posted waits on the thread that posted it until
/// [`run_posted`].
#[cfg(test)]
fn post_to_loop(f: impl FnOnce() + Send + 'static) {
    POSTED.with(|posted| posted.borrow_mut().push(Box::new(f)));
}

#[cfg(test)]
thread_local! {
    /// What [`post_active`] and [`post_all`] posted on this thread, in order.
    static POSTED: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

/// Runs what [`post_active`] and [`post_all`] posted on this thread, in order, as the event
/// loop's next turn would.
#[cfg(test)]
pub fn run_posted() {
    for f in POSTED.take() {
        f();
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use rf_core::VPath;
    use rf_jobs::TransferMode;

    use super::{clear, flight, landed, take_off};
    use crate::pick::PickRequest;
    use crate::state::Flight;
    use crate::state::windows::WindowList;

    /// The window a drag passes over reads the record of the drag in flight at each step the
    /// system tells (every few tens of milliseconds): it reads the record itself, not a copy of
    /// all its items.
    #[test]
    fn the_record_of_the_drag_in_flight_is_read_without_a_copy_of_its_items() {
        clear();
        let folder = VPath::local(std::env::temp_dir()).expect("a local path");
        take_off(Flight {
            window: WindowList::default().open(),
            id: 7,
            request: PickRequest {
                mode: TransferMode::Move,
                sources: vec![folder.join("x.txt").expect("a plain name")],
                file_bytes: 1,
                folder_count: 0,
                other_count: 0,
                from_dir: folder,
                archives: None,
            },
            from_collection: false,
        });
        let (once, again) = (flight().expect("in flight"), flight().expect("in flight"));
        assert!(Rc::ptr_eq(&once, &again));
        landed(8);
        assert!(flight().is_some(), "the end of another drag leaves it");
        landed(7);
        assert!(flight().is_none());
    }
}
