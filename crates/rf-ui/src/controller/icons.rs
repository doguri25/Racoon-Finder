//! The system's icons (THEME-08) on the controller's side: what asks for those that show, and what puts
//! those that came on the screen.
//!
//! A window asks for the icons that its panes, its preview and its properties window lack
//! [`ICON_BATCH`] after what shows changed (a redraw, a scroll), the kinds' before the items' own, and
//! takes what came every [`ICON_HARVEST`] while its [`IconPool`] works. The icons go on the
//! [`IconShelf`] that all windows share, and each window draws the rows that show them. The first
//! answer for a kind may tell that its items have icons of their own, which are asked for then. What could
//! not be had is asked for once more a while later, when it still shows.
//!
//! With 보기 ▸ 설정 ▸ 시스템 아이콘 보이기 off the pool is let go and the shelf is emptied: the app's
//! line icons show, as they do until an icon comes and for what has none.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use rf_core::{Entry, VPath};
use slint::{ComponentHandle, TimerMode};

use super::{Controller, MainWindow, with};
use crate::icons::{
    AGAIN, Came, IconOf, IconPool, IconShelf, IconSource, IconWant, Whereabouts, has_badge,
    physical,
};
use crate::state::{AppState, LEFT, RIGHT};
use crate::ui_bridge::{PaneModels, whereabouts_of};

/// How long the controller gathers the changes of what shows before it asks.
const ICON_BATCH: Duration = Duration::from_millis(30);
/// How often it takes what came while the pool works.
const ICON_HARVEST: Duration = Duration::from_millis(50);
/// The sides of the icon of the preview, of quick look and of the properties window, in logical pixels
/// (as their screens have them).
const PREVIEW_SIDE: u32 = 64;
const QUICK_LOOK_SIDE: u32 = 96;
const PROPERTIES_SIDE: u32 = 28;

/// The icons' part of the controller.
pub(super) struct Iconer {
    shelf: Rc<IconShelf>,
    /// What the pool asks; until it is known (and in the tests of the controller), and once the app is
    /// being removed, no icon is asked for.
    source: RefCell<Option<IconSource>>,
    pool: RefCell<Option<IconPool>>,
    /// What the pool was asked for last.
    asked: RefCell<Vec<IconWant>>,
    /// How often this window's folders were asked for anew ([`AppState::refreshes`]).
    refreshes: Cell<u64>,
    batch: slint::Timer,
    harvest: slint::Timer,
    /// Asks again for what could not be had.
    retry: slint::Timer,
}

impl Iconer {
    pub(super) fn new(shelf: Rc<IconShelf>, source: Option<IconSource>) -> Iconer {
        Iconer {
            shelf,
            source: RefCell::new(source),
            pool: RefCell::new(None),
            asked: RefCell::default(),
            refreshes: Cell::new(0),
            batch: slint::Timer::default(),
            harvest: slint::Timer::default(),
            retry: slint::Timer::default(),
        }
    }

    /// The icons that all windows share, and what asks for them.
    pub(super) fn shared(&self) -> (Rc<IconShelf>, Option<IconSource>) {
        (Rc::clone(&self.shelf), self.source.borrow().clone())
    }

    /// The models of the two panes, which show the icons of the shelf.
    pub(super) fn panes(&self) -> [PaneModels; 2] {
        [LEFT, RIGHT].map(|_| {
            let pane = PaneModels::default();
            pane.set_icons(Rc::clone(&self.shelf));
            pane
        })
    }

    /// No icon is asked for from now on.
    pub(super) fn stop(&self) {
        self.source.borrow_mut().take();
        self.rest();
    }

    /// Lets the threads go until something is wanted again.
    fn rest(&self) {
        self.pool.borrow_mut().take();
        self.asked.borrow_mut().clear();
        self.batch.stop();
        self.harvest.stop();
        self.retry.stop();
    }
}

impl std::fmt::Debug for Iconer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Iconer")
            .field("shelf", &self.shelf)
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl Controller {
    /// Follows what the state says of the icons: whether they show, and that a folder was asked for
    /// anew.
    pub(super) fn follow_icons(&self, state: &AppState) {
        let refreshes = state.refreshes();
        if self.icons.refreshes.replace(refreshes) != refreshes {
            self.icons.shelf.ask_anew();
        }
        if self.icons.shelf.set_on(state.system_icons()) {
            self.each_window(|window| {
                for pane in &window.panes {
                    pane.icons_turned();
                }
            });
        }
    }

    /// Asks for the icons that show [`ICON_BATCH`] from now.
    pub(super) fn schedule_icons(&self) {
        let id = self.id;
        if self.icons.source.borrow().is_some() && !self.icons.batch.running() {
            self.icons
                .batch
                .start(TimerMode::SingleShot, ICON_BATCH, move || {
                    with(id, Controller::ask_icons);
                });
        }
    }

    /// Hands the pool the icons that show and are not here.
    fn ask_icons(&self) {
        let id = self.id;
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(source) = self.icons.source.borrow().clone() else {
            return;
        };
        let state = self.state.borrow();
        let Some(state) = state.as_ref() else {
            return;
        };
        if !state.system_icons() {
            self.icons.rest();
            return;
        }
        let wants = self.icon_wants(state, window.window().scale_factor());
        let mut pool = self.icons.pool.borrow_mut();
        if pool.is_none() && wants.is_empty() {
            return;
        }
        let pool = pool.get_or_insert_with(|| IconPool::new(source));
        let mut asked = self.icons.asked.borrow_mut();
        if *asked == wants && !pool.is_idle() {
            return;
        }
        pool.want(wants.clone());
        let any = !wants.is_empty();
        *asked = wants;
        if any && !self.icons.harvest.running() {
            self.icons
                .harvest
                .start(TimerMode::Repeated, ICON_HARVEST, move || {
                    with(id, Controller::harvest_icons);
                });
        }
    }

    /// The icons that show in this window at `scale` and are not here: those of the kinds first, which
    /// most rows need.
    fn icon_wants(&self, state: &AppState, scale: f32) -> Vec<IconWant> {
        let mut wants = Vec::new();
        for side in [LEFT, RIGHT] {
            let tab = state.panes()[side].active_tab();
            // A pane that is not shown asks for nothing, nor does one of a drive that is being ejected.
            if !state.layout().shows(side, state.active()) || state.is_being_ejected(tab.location())
            {
                continue;
            }
            self.panes[side].fit_icons(tab.view().mode, scale);
            wants.extend(self.panes[side].icon_wants());
        }
        let shelf = &self.icons.shelf;
        let tab = state.panes()[state.active()].active_tab();
        if let Some(shown) = state.preview()
            && !state.is_being_ejected(tab.location())
        {
            let size = physical(preview_side(state), scale);
            wants.extend(shelf.wants(shown.entry, whereabouts_of(tab), size));
        }
        if let Some((entry, path)) = properties_item(state)
            && !state.is_being_ejected(path)
        {
            let size = physical(PROPERTIES_SIDE, scale);
            wants.extend(shelf.wants(entry, itself(path), size));
        }
        let mut seen = HashSet::new();
        wants.retain(|want| seen.insert(want.clone()));
        wants.sort_by_key(|want| matches!(want.of, IconOf::Item(_)));
        wants
    }

    /// Puts the icons that came on the shelf and on the screen of every window; stops looking once
    /// the pool is idle.
    fn harvest_icons(&self) {
        let (came, is_idle) = {
            let pool = self.icons.pool.borrow();
            let Some(pool) = pool.as_ref() else {
                self.icons.harvest.stop();
                return;
            };
            let came = pool.take_ready();
            (came, pool.is_idle())
        };
        if is_idle {
            self.icons.harvest.stop();
        }
        if came.is_empty() {
            return;
        }
        let of: HashSet<IconOf> = came.iter().map(|ready| ready.want.of.clone()).collect();
        // Those of a kind may have their own, which can be asked for now.
        let more = came.iter().any(|ready| ready.own);
        if came.iter().any(|ready| matches!(ready.came, Came::Failed)) {
            self.retry_icons();
        }
        for ready in came {
            self.icons.shelf.put(ready);
        }
        self.each_window(|window| {
            for pane in &window.panes {
                pane.tell_icons(&of);
            }
            let state = window.state.borrow();
            if let (Some(state), Some(shown)) = (state.as_ref(), window.window.upgrade()) {
                window.show_item_icons(&shown, state);
            }
        });
        if more {
            self.schedule_icons();
        }
    }

    /// Asks once more for what still shows without its icon when that may be had again.
    fn retry_icons(&self) {
        let id = self.id;
        let after = AGAIN + Duration::from_secs(1);
        self.icons
            .retry
            .start(TimerMode::SingleShot, after, move || {
                with(id, Controller::schedule_icons);
            });
    }

    /// Shows the icon of the item of the preview, and that of the properties window.
    pub(super) fn show_item_icons(&self, window: &MainWindow, state: &AppState) {
        let shelf = &self.icons.shelf;
        let scale = window.window().scale_factor();
        let tab = state.panes()[state.active()].active_tab();
        let preview = state.preview().and_then(|shown| {
            let size = physical(preview_side(state), scale);
            shelf.icon(shown.entry, whereabouts_of(tab), size)
        });
        window.set_preview_icon(preview.unwrap_or_default());
        let leads_on = |entry: Option<&Entry>| entry.is_some_and(has_badge);
        window.set_preview_leads_on(leads_on(state.preview().map(|shown| shown.entry)));
        let properties = properties_item(state);
        let icon = properties.and_then(|(entry, path)| {
            let size = physical(PROPERTIES_SIDE, scale);
            shelf.icon(entry, itself(path), size)
        });
        window.set_properties_icon(icon.unwrap_or_default());
        window.set_properties_leads_on(leads_on(properties.map(|(entry, _)| entry)));
    }
}

/// The side of the icon of the preview's item: quick look's is larger.
fn preview_side(state: &AppState) -> u32 {
    if state.quick_look_open() {
        QUICK_LOOK_SIDE
    } else {
        PREVIEW_SIDE
    }
}

/// The one item of the properties window, once it was read, and where it is.
fn properties_item(state: &AppState) -> Option<(&Entry, &VPath)> {
    let item = state.properties()?.single()?;
    Some((item.entry.as_ref()?, &item.path))
}

/// The item at `path`, which may be on no disk.
fn itself(path: &VPath) -> Whereabouts<'_> {
    path.as_local()
        .map_or(Whereabouts::Nowhere, Whereabouts::Itself)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use rf_core::EntryKind;
    use rf_platform::icons::IconKind;
    use slint::{Model, SharedPixelBuffer};

    use super::super::testkit::Bench;
    use super::*;
    use crate::state::ViewMode;

    /// The icons' sizes tell which they are: those of the kinds are as large as they were asked for,
    /// an item's own is a pixel smaller.
    fn source(asked: &Arc<Mutex<Vec<IconWant>>>) -> IconSource {
        let asked = Arc::clone(asked);
        Arc::new(move |want: &IconWant| {
            asked.lock().expect("the list").push(want.clone());
            let (side, own) = match &want.of {
                IconOf::Kind(IconKind::File(Some(ext))) => (want.size, ext == "exe"),
                IconOf::Kind(_) => (want.size, false),
                IconOf::Item(_) => (want.size - 1, false),
            };
            (Came::Icon(SharedPixelBuffer::new(side, side)), own)
        })
    }

    fn file(folder: &Path, name: &str) -> Entry {
        std::fs::write(folder.join(name), b"x").expect("a file");
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = 1;
        entry
    }

    /// Lets the timers run until `done`, for as long as a slow computer may take.
    fn until(what: &str, done: impl Fn() -> bool) {
        let since = Instant::now();
        while !done() {
            assert!(since.elapsed() < Duration::from_secs(20), "{what}");
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn widths(bench: &Bench) -> Vec<u32> {
        let rows = bench.window.get_left_pane().rows;
        rows.iter().map(|row| row.own_icon.size().width).collect()
    }

    /// The bench's controller asks `source`.
    fn asks(bench: &Bench, source: IconSource) {
        *bench.controller().icons.source.borrow_mut() = Some(source);
        bench.controller().schedule_icons();
    }

    #[test]
    fn the_rows_show_the_icons_of_their_kinds_and_then_their_own() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("아이콘");
        std::fs::create_dir(&folder).expect("a folder");
        let names = ["a.exe", "b.txt", "c.txt"];
        let entries = names.map(|name| file(&folder, name));
        let bench = Bench::new(dir.path(), &folder, dir.path(), &entries, (1200.0, 800.0));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
        assert_eq!(widths(&bench), [0, 0, 0], "nobody to ask");

        let asked = Arc::default();
        asks(&bench, source(&asked));
        until("the icons come", || widths(&bench) == [15, 16, 16]);
        until("nothing is left to do", || {
            !bench.controller().icons.harvest.running()
        });
        let kinds = |asked: &Mutex<Vec<IconWant>>| {
            let asked = asked.lock().expect("the list");
            let of = |want: &&IconWant| matches!(want.of, IconOf::Kind(IconKind::File(_)));
            asked.iter().filter(of).count()
        };
        assert_eq!(kinds(&asked), 2, "one for a kind");

        // A larger view asks for larger ones, once.
        bench
            .controller()
            .update(|state| state.set_view_mode(LEFT, ViewMode::MediumIcons));
        until("the larger ones come", || widths(&bench) == [47, 48, 48]);
        asked.lock().expect("the list").clear();
        bench
            .controller()
            .update(|state| state.set_view_mode(LEFT, ViewMode::Details));
        assert_eq!(widths(&bench), [15, 16, 16], "they are still here");
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
        assert_eq!(asked.lock().expect("the list").len(), 0);

        // Off, there are none, and on again they are asked for anew.
        bench.window.invoke_command("toggle-system-icons".into());
        assert_eq!(widths(&bench), [0, 0, 0]);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(2));
        assert!(!bench.settings().system_icons, "it is to be kept");
        assert!(bench.controller().icons.pool.borrow().is_none());
        bench.window.invoke_command("toggle-system-icons".into());
        until("they come again", || widths(&bench) == [15, 16, 16]);
        bench.finish();
    }

    #[test]
    fn the_preview_has_the_icon_of_its_item() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("아이콘");
        std::fs::create_dir(&folder).expect("a folder");
        let entries = [file(&folder, "a.exe"), file(&folder, "b.txt")];
        let bench = Bench::new(dir.path(), &folder, dir.path(), &entries, (1200.0, 800.0));
        asks(&bench, source(&Arc::default()));
        until("the icons come", || widths(&bench) == [15, 16]);
        let width = || bench.window.get_preview_icon().size().width;
        if !bench.window.get_show_preview() {
            bench.window.invoke_command("toggle-preview".into());
        }
        // The cursor is on the first row.
        until("the preview's comes", || width() == PREVIEW_SIDE - 1);
        bench.finish();
    }
}
