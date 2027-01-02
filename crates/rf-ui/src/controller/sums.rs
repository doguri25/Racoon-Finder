//! How large the folders of the lists are (META-06) on the controller's side: when they are counted, and
//! what the windows show of it.
//!
//! The windows share one desk ([`Desk`]), which decides what is read on which disk when. A pane asks it for
//! the folders of its list as soon as that is there, when the list has a use for their sizes
//! ([`Tab::sizes_folders`]): a short list asks at once, so that it comes with the sizes that are known
//! already, and a long one on a worker. After that what has changed and what came on screen is seen every
//! [`SUMS_BATCH`], and the answers are taken every [`SUMS_HARVEST`]. Only the rows on screen are drawn again
//! then; the whole window is when an order by size changes, which is once for a list.
//!
//! Nothing is counted by itself while the system saves power, and nothing goes on for a pane that shows
//! another list, or for a window that hides. The setting `[sizes]` says what is counted by itself.
//!
//! A theme of light with trails shows by these how large an item is, and the others by a bar below the
//! size, unless the user wants the bars ([`Controller::dress_bars`]).

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rf_core::{EntryKind, VPath};
use rf_jobs::JobReport;
use rf_vfs::Change;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, TimerMode};

use super::usage::changes_in;
use super::{Controller, post, spawn_worker, with};
use crate::collections::row_path;
use crate::counting::desk::{Counted, Desk, Turn, Why};
use crate::loader::LoadEvent;
use crate::pane::{Pane, Tab, ToCount};
use crate::places::{Place, PlaceKind};
use crate::settings::AutoSizes;
use crate::state::pane_menus::{SumFacts, SumList};
use crate::state::{AppState, LEFT, RIGHT, changed_items};
use crate::windows;

/// How long the controller gathers the changes of what shows before it asks for more.
const SUMS_BATCH: Duration = Duration::from_millis(100);
/// How often it takes what was counted.
const SUMS_HARVEST: Duration = Duration::from_millis(200);
/// How soon it goes on when that was more than it takes at once.
const SUMS_SOON: Duration = Duration::from_millis(20);
/// The most answers it takes at once, for all lists together.
const TAKEN_AT_ONCE: usize = 2_048;
/// The most folders that are looked up on this thread.
const FEW: usize = 200;
/// The rows a pane is taken to show before its list has told which ones it does.
const FIRST_SCREEN: usize = 64;
/// The most folders a change is followed in one by one.
const FOLLOWED: usize = 1_000;

/// Says whether the system saves power. It may take a moment.
type SavesPower = Arc<dyn Fn() -> bool + Send + Sync>;

/// What the controller has the folders of the lists counted with.
pub(super) struct Counter {
    /// The windows have it in common.
    pub(super) desk: Desk,
    /// The first and the last row each pane shows, as its list last told.
    ranges: [Cell<(usize, usize)>; 2],
    /// Which rows were put first last, and of which listing.
    first: [Cell<Option<(u64, usize, usize)>>; 2],
    rounds: RefCell<Vec<Round>>,
    batch: slint::Timer,
    harvest: slint::Timer,
    soon: slint::Timer,
    /// `None` for what the system says, which only a real window asks.
    saves_power: RefCell<Option<SavesPower>>,
    /// The theme has trails.
    trailed: Cell<bool>,
    /// Jobs are at work, as this window told the desk.
    works: Cell<bool>,
}

/// The folders of a list that were asked for together. The tab whose turn it is waits for them, whatever
/// listing of its folder it shows by now.
struct Round {
    turn: u64,
    heard: Arc<Mutex<Heard>>,
}

/// What the desk told of them, on any thread, and nobody has taken yet.
#[derive(Default)]
struct Heard {
    told: VecDeque<Counted>,
    /// What the desk counts them for: they are let go with it.
    turn: Option<Arc<Turn>>,
    gone: bool,
}

fn heard_in(heard: &Mutex<Heard>) -> MutexGuard<'_, Heard> {
    heard.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Round {
    /// Takes at most `most` of what was told. Whether there is more.
    fn take(&self, most: usize) -> (Vec<Counted>, bool) {
        let mut heard = heard_in(&self.heard);
        let some = heard.told.len().min(most);
        let mut told: Vec<Counted> = heard.told.drain(..some).collect();
        // No thread has it any more, and none has asked the desk: there was none to be had.
        if told.is_empty() && heard.turn.is_none() && Arc::strong_count(&self.heard) == 1 {
            told.push(Counted::Ended);
        }
        (told, !heard.told.is_empty())
    }

    fn turn(&self) -> Option<Arc<Turn>> {
        heard_in(&self.heard).turn.clone()
    }
}

impl Drop for Round {
    fn drop(&mut self) {
        let mut heard = heard_in(&self.heard);
        heard.gone = true;
        let turn = heard.turn.take();
        // The desk may be telling of one right now.
        drop(heard);
        drop(turn);
    }
}

impl Counter {
    pub(super) fn new(desk: Desk) -> Counter {
        let screen = || Cell::new((0, FIRST_SCREEN - 1));
        Counter {
            desk,
            ranges: [screen(), screen()],
            first: [Cell::new(None), Cell::new(None)],
            rounds: RefCell::new(Vec::new()),
            batch: slint::Timer::default(),
            harvest: slint::Timer::default(),
            soon: slint::Timer::default(),
            saves_power: RefCell::new(None),
            trailed: Cell::new(false),
            works: Cell::new(false),
        }
    }

    /// The list of pane `side` shows the rows `first..=last` now (the empty range: none).
    pub(super) fn shows(&self, side: usize, first: usize, last: usize) {
        self.ranges[side].set((first, last));
    }

    /// Ends what was asked for lists that do not show, or that do not wait for it any more. `shown` are the
    /// tabs on screen.
    fn let_go(&self, state: &AppState, shown: &[(usize, &Tab)]) {
        let waits = |round: &Round| shown.iter().any(|(_, tab)| tab.sums().has(round.turn));
        let gone: Vec<Round> = {
            let mut rounds = self.rounds.borrow_mut();
            let (kept, gone) = rounds.drain(..).partition(waits);
            *rounds = kept;
            gone
        };
        let waits = |tab: &&Tab| gone.iter().any(|round| tab.sums().has(round.turn));
        tabs_of(state)
            .filter(waits)
            .for_each(|tab| tab.sums().let_go());
    }

    /// The turns that are waited for.
    fn turns(&self) -> Vec<u64> {
        self.rounds.borrow().iter().map(|one| one.turn).collect()
    }
}

impl fmt::Debug for Counter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Counter")
            .field("rounds", &self.rounds.borrow().len())
            .finish_non_exhaustive()
    }
}

/// How the folders of a list are asked for, on any thread.
struct Asking {
    desk: Desk,
    auto: AutoSizes,
    saves_power: SavesPower,
    heard: Arc<Mutex<Heard>>,
}

impl Asking {
    /// Asks the desk for `folders`, which `asked` has left.
    fn ask(self, asked: &ToCount, folders: Vec<VPath>) {
        if asked.why() == Why::Shown && (self.saves_power)() {
            asked.leave(true);
            return;
        }
        if !asked.begin(folders.len()) {
            return;
        }
        let heard = Arc::clone(&self.heard);
        let turn = self.desk.ask(folders, asked.why(), move |one| {
            heard_in(&heard).told.push_back(one);
        });
        let turn = Arc::new(turn);
        let mut heard = heard_in(&self.heard);
        if !heard.gone {
            heard.turn = Some(Arc::clone(&turn));
        }
        // Where nobody waits for it any more this was the only one.
        drop(heard);
    }

    /// Looks up what is known of the folders of `asked`. Those that are to be counted.
    fn look_up(&self, asked: &ToCount) -> Vec<VPath> {
        let folders = asked.look_up(&self.desk);
        if !folders.is_empty() && asked.why() == Why::Shown && self.auto == AutoSizes::Off {
            asked.leave(false);
            return Vec::new();
        }
        folders
    }
}

/// The tabs of both panes.
fn tabs_of(state: &AppState) -> impl Iterator<Item = &Tab> {
    state.panes().iter().flat_map(Pane::tabs)
}

/// What `event`, which the disk told of the list of `folder`, says of sizes that were counted before. On the
/// thread that lists.
pub(super) fn follow_disk(desk: &Desk, folder: &VPath, event: &LoadEvent) {
    match event {
        LoadEvent::Listed { .. } => desk.opened(folder),
        LoadEvent::Changes { changes, .. } => {
            // The rows of a list of items of many places are called by their paths.
            let place = |name: &OsStr| {
                let path = row_path(name).or_else(|| folder.join(name).ok());
                path.filter(|path| path.as_local().is_some())
            };
            let folders = changes.iter().flat_map(|change| match change {
                Change::Upsert(entry) if entry.kind != EntryKind::Dir => [None, None],
                Change::Upsert(entry) => [place(&entry.name), None],
                Change::Removed(name) => [place(name), None],
                Change::Renamed { from, to } => [place(from), place(&to.name)],
            });
            let folders: Vec<VPath> = folders.flatten().collect();
            if folder.as_local().is_some() {
                desk.touched(std::slice::from_ref(folder));
            }
            desk.changed(&folders);
        }
        _ => {}
    }
}

/// The items that the job of `report` changed are to be counted again, with all they are in and all that is
/// in them: it may have put items anywhere in a folder that was there. From any thread, before the windows
/// hear of its end.
pub(super) fn follow_job(report: &JobReport) {
    let items = changed_items(report);
    windows::post_active(move |c| c.sums_touched(items));
}

/// Has the lists of all windows ask anew for the folders of a volume that `desk` finds to be another one. They
/// hear of it before the list of that one comes, which is sent after it was found.
pub(super) fn follow_swaps(desk: &Desk) {
    desk.when_swapped(|root| {
        windows::post_active(move |_| Controller::sums_changed(|tab| tab.swapped(&root)));
    });
}

impl Controller {
    /// The tabs on screen, and the pane of each.
    fn counted_tabs<'a>(&self, state: &'a AppState) -> Vec<(usize, &'a Tab)> {
        if state.background() || state.folders_rest() || !self.may_count() {
            return Vec::new();
        }
        let sides = [LEFT, RIGHT].into_iter();
        let shown = sides.filter(|side| state.layout().shows(*side, state.active()));
        let tabs = shown.map(|side| (side, state.panes()[side].active_tab()));
        tabs.filter(|(_, tab)| !state.is_being_ejected(tab.location()))
            .collect()
    }

    /// A window of the tests' backend counts nothing but when a test says so.
    fn may_count(&self) -> bool {
        self.counter.saves_power.borrow().is_some()
            || self
                .window
                .upgrade()
                .is_some_and(|window| window.window().with_winit_window(|_| ()).is_some())
    }

    /// Sees [`SUMS_BATCH`] from now what the lists need of the sizes of their folders, unless that is to be
    /// seen already.
    pub(super) fn schedule_sums(&self) {
        let id = self.id;
        if !self.counter.batch.running() {
            let batch = &self.counter.batch;
            batch.start(TimerMode::SingleShot, SUMS_BATCH, move || {
                with(id, Controller::ask_sums);
            });
        }
    }

    /// A list that has just come asks at once: what is known of its folders shows with it, and gives them
    /// their places.
    pub(super) fn ask_sums_of_new(&self, state: &AppState) {
        for (side, tab) in self.counted_tabs(state) {
            if tab.sums().is_new() {
                self.count_for(side, tab);
            }
        }
        self.follow_sums();
    }

    /// Has the folders counted that the lists on screen need, those on screen first, and lets the others go.
    fn ask_sums(&self) {
        {
            let state = self.state.borrow();
            let Some(state) = state.as_ref() else {
                return;
            };
            let shown = self.counted_tabs(state);
            for (_, tab) in shown.iter().filter(|(_, tab)| !tab.sizes_folders()) {
                // The column went, or the order by it.
                tab.sums().let_go_of_shown();
            }
            self.counter.let_go(state, &shown);
            for (side, tab) in shown {
                // One that came from another window waits for nothing there.
                tab.sums().let_go_but(&self.counter.turns());
                self.count_for(side, tab);
                self.put_first(side, tab);
            }
        }
        self.show_sums();
        self.follow_sums();
    }

    /// Takes what is told while something is waited for.
    fn follow_sums(&self) {
        let (id, harvest) = (self.id, &self.counter.harvest);
        if self.counter.rounds.borrow().is_empty() {
            harvest.stop();
        } else if !harvest.running() {
            harvest.start(TimerMode::Repeated, SUMS_HARVEST, move || {
                with(id, Controller::harvest_sums);
            });
        }
    }

    /// Asks for what is to be counted by itself of the folders of `tab`, which pane `side` shows.
    fn count_for(&self, side: usize, tab: &Tab) {
        let (first, last) = self.counter.ranges[side].get();
        if let Some(asked) = tab.to_count(first, last) {
            self.counter.first[side].set(Some((tab.generation(), first, last)));
            self.ask_for(asked);
        }
    }

    /// Asks for the folders of `asked`.
    fn ask_for(&self, asked: ToCount) {
        let heard = Arc::default();
        self.counter.rounds.borrow_mut().push(Round {
            turn: asked.turn(),
            heard: Arc::clone(&heard),
        });
        let told = self.counter.saves_power.borrow().clone();
        let asking = Asking {
            desk: self.counter.desk.clone(),
            auto: self.settings.borrow().sizes.auto,
            saves_power: told.unwrap_or_else(|| Arc::new(rf_platform::desktop::saves_power)),
            heard,
        };
        let few = (asked.len() <= FEW).then(|| asking.look_up(&asked));
        if few.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        // The system may take a moment to say whether it saves power, and the desk to take a long list.
        spawn_worker(self.id, "rf-ui-sums", move || {
            let folders = few.unwrap_or_else(|| asking.look_up(&asked));
            if !folders.is_empty() {
                asking.ask(&asked, folders);
            }
        });
    }

    /// Those of the folders of `tab` that came on screen in pane `side` go before the others.
    fn put_first(&self, side: usize, tab: &Tab) {
        let (first, last) = self.counter.ranges[side].get();
        let now = Some((tab.generation(), first, last));
        if self.counter.first[side].get() == now || !tab.sums().is_counting() {
            return;
        }
        let rounds = self.counter.rounds.borrow();
        let of = rounds.iter().filter(|round| tab.sums().has(round.turn));
        let turns: Option<Vec<_>> = of.map(Round::turn).collect();
        // One that is still being asked for is seen to the next time.
        let Some(turns) = turns else {
            self.schedule_sums();
            return;
        };
        self.counter.first[side].set(now);
        let folders = tab.waiting_on_screen(first, last);
        if folders.is_empty() {
            return;
        }
        let desk = self.counter.desk.clone();
        // It goes through all that waits.
        spawn_worker(self.id, "rf-ui-sums", move || {
            for turn in turns {
                desk.first(&turn, &folders);
            }
        });
    }

    /// Gives the tabs what was told of their folders.
    pub(super) fn harvest_sums(&self) {
        let is_more = {
            let mut state = self.state.borrow_mut();
            let Some(state) = state.as_mut() else {
                return;
            };
            let rounds = self.counter.rounds.borrow();
            let most = (TAKEN_AT_ONCE / rounds.len().max(1)).max(1);
            let mut is_more = false;
            for round in rounds.iter() {
                let (told, more) = round.take(most);
                let waits = state.folders_counted(round.turn, told);
                is_more |= more && waits;
            }
            is_more
        };
        // A round of which all was told is over.
        let over: Vec<Round> = {
            let state = self.state.borrow();
            let waits = |round: &Round| {
                let mut tabs = state.iter().flat_map(tabs_of);
                tabs.any(|tab| tab.sums().has(round.turn))
            };
            let mut rounds = self.counter.rounds.borrow_mut();
            let (kept, over) = rounds.drain(..).partition(waits);
            *rounds = kept;
            over
        };
        drop(over);
        self.show_sums();
        self.follow_sums();
        if is_more {
            let id = self.id;
            let soon = &self.counter.soon;
            soon.start(TimerMode::SingleShot, SUMS_SOON, move || {
                with(id, Controller::harvest_sums);
            });
        }
    }

    /// Shows what the tabs know by now: in the rows on screen and in the status lines, or in the whole window
    /// when that puts the rows in another order.
    fn show_sums(&self) {
        let is_sorted_anew = {
            let state = self.state.borrow();
            let Some(state) = state.as_ref() else {
                return;
            };
            let sides = [LEFT, RIGHT].into_iter();
            let mut tabs = sides.map(|side| state.panes()[side].active_tab());
            tabs.any(Tab::is_sized_anew)
        };
        if is_sorted_anew {
            self.update(|_| Vec::new());
            return;
        }
        let (Some(window), state) = (self.window.upgrade(), self.state.borrow()) else {
            return;
        };
        let Some(state) = state.as_ref() else {
            return;
        };
        for side in [LEFT, RIGHT] {
            let tab = state.panes()[side].active_tab();
            self.panes[side].show_sums(tab);
            crate::ui_bridge::show_counting(&window, side, tab);
        }
    }

    /// Each of `items` is another one than it was, or has changed somewhere below: the sizes of these, of all
    /// they are in and of all that is in them are old ones.
    pub(super) fn sums_touched(&self, items: Vec<VPath>) {
        if items.is_empty() {
            return;
        }
        // What the windows of 디스크 사용량 are for.
        let mut counted = Vec::new();
        windows::for_each(|c| counted.extend(c.usage.folder()));
        if items.len() <= FOLLOWED {
            counted.retain(|folder| changes_in(&items, folder));
            windows::for_each(|c| c.usage_touched(&counted));
            self.counter.desk.changed(&items);
            let within: HashSet<VPath> = items.iter().cloned().collect();
            Controller::sums_changed(|tab| {
                tab.changed_below(Some(&items));
                tab.changed_within(&within);
            });
            return;
        }
        let (id, desk) = (self.id, self.counter.desk.clone());
        spawn_worker(id, "rf-ui-sums", move || {
            desk.changed(&items);
            counted.retain(|folder| changes_in(&items, folder));
            // Any folder that was counted may be another one.
            post(id, move |_| {
                windows::for_each(|c| c.usage_touched(&counted));
                Controller::sums_changed(|tab| tab.changed_below(None));
            });
        });
    }

    /// `tell` tells every list of every window what is another way now: what there is to count of it is asked
    /// for.
    pub(super) fn sums_changed(tell: impl Fn(&Tab)) {
        windows::for_each(|c| {
            if let Some(state) = c.state.borrow().as_ref() {
                tabs_of(state).for_each(&tell);
            }
            c.schedule_sums();
        });
    }

    /// The list of the tab whose listing is `generation` has changed on the disk: so has what the lists of
    /// the folders above it show.
    pub(super) fn sums_follow_list(&self, generation: u64) {
        let folder = {
            let state = self.state.borrow();
            let mut tabs = state.iter().flat_map(tabs_of);
            let tab = tabs.find(|tab| tab.generation() == generation);
            tab.map(|tab| tab.location().clone())
        };
        if let Some(folder) = folder.filter(|folder| folder.as_local().is_some()) {
            let folder = [folder];
            Controller::sums_changed(|tab| tab.changed_below(Some(&folder)));
            windows::for_each(|c| c.usage_touched(&folder));
        }
    }

    /// The window shows its folders from now on: it follows the setting, and the jobs that run already.
    pub(super) fn sums_join(&self) {
        self.follow_auto();
        self.dress_bars(self.counter.trailed.get());
        self.sums_rest();
    }

    /// Nothing is counted by itself while a job is at work. One that waits for somebody, or for its turn, is
    /// not.
    pub(super) fn sums_rest(&self) {
        let works = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(AppState::jobs_at_work);
        if self.counter.works.replace(works) != works {
            self.counter.desk.rest(works);
        }
    }

    /// The window shows or came to the front: power may not be saved any more.
    pub(super) fn sums_wake(&self) {
        if let Some(state) = self.state.borrow().as_ref() {
            let tabs = tabs_of(state);
            tabs.for_each(|tab| tab.sums().wake());
        }
        self.schedule_sums();
    }

    /// The drives among `before` that are none of `now` are gone: nothing there is counted any more, and
    /// what was known of them is not true of one that comes in their place.
    pub(super) fn sums_leave(&self, before: &[Place], now: &[Place]) {
        let drives = |places: &[Place]| -> Vec<VPath> {
            let drives = places.iter().filter(|it| it.kind == PlaceKind::Drive);
            drives.map(|it| it.path.clone()).collect()
        };
        let now = drives(now);
        for gone in drives(before).iter().filter(|it| !now.contains(it)) {
            self.counter.desk.leave(gone);
            let gone = std::slice::from_ref(gone);
            if self.usage.is_on(gone) {
                self.close_usage();
            }
        }
    }

    /// Whether the items show how large they are as bars.
    fn bars(&self) -> bool {
        let wanted = self.settings.borrow().sizes.bars;
        wanted.unwrap_or(!self.counter.trailed.get())
    }

    /// The theme has trails (`trailed`), or none: they do what the bars do, which the user may want all the
    /// same. The list never has both.
    pub(super) fn dress_bars(&self, trailed: bool) {
        self.counter.trailed.set(trailed);
        let bars = self.bars();
        for pane in &self.panes {
            pane.show_bars(bars);
        }
    }

    /// What the menus say of the sizes of the folders in pane `side`.
    pub(super) fn sum_facts(&self, side: usize) -> SumFacts {
        let mut facts = SumFacts {
            auto: self.settings.borrow().sizes.auto,
            bars: self.bars(),
            ..SumFacts::default()
        };
        if let Some(state) = self.state.borrow().as_ref() {
            let tab = state.panes()[side].active_tab();
            if tab.has_folders_to_count() {
                facts.list = if tab.sums().is_counting() {
                    SumList::Counting
                } else {
                    SumList::Idle
                };
                facts.chosen = tab.has_selected_folder();
            }
        }
        facts
    }

    /// The item `what` of the menu 폴더 크기 was chosen for pane `side`, or the button of its status line.
    pub(super) fn sums_chosen(&self, side: usize, what: &str) {
        let auto = match what {
            "local" => AutoSizes::Local,
            "everywhere" => AutoSizes::Everywhere,
            "off" => AutoSizes::Off,
            "bars" => return self.turn_bars(),
            "stop" => return self.stop_sums(side),
            "chosen" | "again" => return self.count_asked(side, what == "chosen"),
            _ => return,
        };
        if self.settings.borrow().sizes.auto == auto {
            return;
        }
        self.settings.borrow_mut().sizes.auto = auto;
        self.plan_save();
        self.follow_auto();
        Controller::sums_changed(|tab| tab.sums().start_over());
    }

    /// The desk counts what shows where the setting says.
    pub(super) fn follow_auto(&self) {
        let auto = self.settings.borrow().sizes.auto;
        self.counter
            .desk
            .set_everywhere(auto == AutoSizes::Everywhere);
    }

    /// The bars come or go in every window. Where that is what the theme does by itself, it is left to it.
    fn turn_bars(&self) {
        let wanted = !self.bars();
        let by_itself = wanted != self.counter.trailed.get();
        self.settings.borrow_mut().sizes.bars = (!by_itself).then_some(wanted);
        self.plan_save();
        windows::for_each(|c| c.dress_bars(c.counter.trailed.get()));
    }

    fn stop_sums(&self, side: usize) {
        if let Some(state) = self.state.borrow().as_ref() {
            state.panes()[side].active_tab().sums().stop();
        }
        // The rounds have nobody who waits for them now.
        self.harvest_sums();
    }

    /// Counts the folders of pane `side` that are selected (`chosen`), or all of its list, now and whatever
    /// the setting says.
    fn count_asked(&self, side: usize, chosen: bool) {
        {
            let state = self.state.borrow();
            let Some(state) = state.as_ref() else {
                return;
            };
            let tab = state.panes()[side].active_tab();
            let (first, last) = self.counter.ranges[side].get();
            if let Some(asked) = tab.to_count_for_user(first, last, chosen) {
                self.ask_for(asked);
            }
        }
        self.show_sums();
        self.follow_sums();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use rf_core::Entry;
    use rf_jobs::{
        DeleteMethod, DeleteSpec, ErrorPolicy, JobEvent, JobId, JobSpec, TransferMode,
        TransferOptions, TransferSpec,
    };
    use rf_platform::eject::EjectError;
    use slint::Model;

    use super::super::testkit::Bench;
    use super::*;
    use crate::FileRow;
    use crate::format::format_size;
    use crate::settings::ThemeChoice;
    use crate::state::Column;

    /// The folder `top` with a folder `big` of 4,096 bytes, one below another, a folder `small` of 1,024
    /// and a file `file` of 2,048, which the left pane shows, and `big`, which the right one does.
    fn bench(dir: &Path) -> Bench {
        i_slint_backend_testing::init_no_event_loop();
        let top = dir.join("top");
        for (way, bytes) in [
            ("big/one", 3_072),
            ("big/below/two", 1_024),
            ("small/three", 1_024),
            ("file", 2_048),
        ] {
            let path = way
                .split('/')
                .fold(top.clone(), |path, name| path.join(name));
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            std::fs::write(path, vec![0; bytes]).expect("a file");
        }
        let bench = Bench::new(dir, &top, &top.join("big"), &entries(), (1200.0, 800.0));
        crate::ui_bridge::follow_theme(&bench.window);
        bench
    }

    /// What the left pane lists.
    fn entries() -> Vec<Entry> {
        let mut file = Entry::new("file", EntryKind::File);
        file.size = 2_048;
        let folders = ["big", "small"].map(|name| Entry::new(name, EntryKind::Dir));
        [folders.to_vec(), vec![file]].concat()
    }

    /// From now on the folders are counted, as they are in a real window. Whether power is saved is what
    /// `saved` says.
    fn counts(bench: &Bench, saved: &Arc<Mutex<bool>>) {
        let c = bench.controller();
        let saved = Arc::clone(saved);
        c.counter
            .saves_power
            .replace(Some(Arc::new(move || *saved.lock().expect("a flag"))));
        c.schedule_sums();
    }

    /// Lets the timers run until `done`, for as long as a slow computer may take.
    fn until(bench: &Bench, what: &str, done: impl Fn(&Bench) -> bool) {
        let since = Instant::now();
        while !done(bench) {
            assert!(since.elapsed() < Duration::from_secs(20), "{what}");
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn rows(bench: &Bench) -> Vec<FileRow> {
        bench.window.get_left_pane().rows.iter().collect()
    }

    fn row(bench: &Bench, name: &str) -> FileRow {
        let mut rows = rows(bench).into_iter();
        rows.find(|row| row.name == name).expect("a row")
    }

    fn generation(bench: &Bench, side: usize) -> u64 {
        let state = bench.controller().state.borrow();
        let panes = state.as_ref().expect("a state").panes();
        panes[side].active_tab().generation()
    }

    fn names(bench: &Bench) -> Vec<String> {
        rows(bench).iter().map(|row| row.name.to_string()).collect()
    }

    /// All folders of the left pane were counted.
    fn is_counted(bench: &Bench) -> bool {
        let of = |name| row(bench, name).size;
        of("big") == format_size(4_096).as_str() && of("small") == format_size(1_024).as_str()
    }

    /// Nothing is waited for, and nothing wakes the window.
    fn is_idle(bench: &Bench) -> bool {
        let counter = &bench.controller().counter;
        counter.rounds.borrow().is_empty() && !counter.harvest.running()
    }

    /// The folders of the left pane, asked for by hand: what is told of them is up to the test.
    fn ask_by_hand(bench: &Bench) -> ToCount {
        let state = bench.controller().state.borrow();
        let tab = state.as_ref().expect("a state").panes()[LEFT].active_tab();
        let asked = tab.to_count(0, 9).expect("some to count");
        assert!(asked.begin(2));
        asked
    }

    /// The left pane is told of the folders it asked for by hand.
    fn tell(bench: &Bench, asked: &ToCount, told: Vec<Counted>) {
        let c = bench.controller();
        let mut state = c.state.borrow_mut();
        let state_of = state.as_mut().expect("a state");
        assert!(state_of.folders_counted(asked.turn(), told));
        drop(state);
        c.show_sums();
    }

    fn counted(dir: &Path, name: &str, bytes: u64) -> Counted {
        let folder = VPath::local(dir.join("top").join(name)).expect("a path");
        let sum = crate::counting::tests::sum(bytes, 1, 0);
        Counted::Done(folder, sum)
    }

    #[test]
    fn the_folders_of_a_list_are_counted_and_their_rows_say_it() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
        assert!(is_idle(&bench), "a window that nobody sees counts nothing");
        assert_eq!(row(&bench, "big").size, "");

        counts(&bench, &Arc::default());
        until(&bench, "the folders are counted", is_counted);
        until(&bench, "nothing is left to wait for", is_idle);
        let spoken = row(&bench, "small").size_spoken;
        assert!(spoken.contains(format_size(1_024).as_str()), "{spoken}");
        assert_eq!(bench.window.get_left_pane().counting, "");

        // An order by size has them in their places.
        bench.window.invoke_sort(0, Column::Size.number(), false);
        assert_eq!(names(&bench), ["small", "big", "file"]);
        bench.window.invoke_sort(0, Column::Size.number(), false);
        assert_eq!(names(&bench), ["big", "small", "file"]);
        bench.finish();
    }

    #[test]
    fn the_bars_come_once_all_is_counted() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let parts = |bench: &Bench| ["big", "small", "file"].map(|name| row(bench, name).part);
        bench.controller().dress_bars(false);
        bench.window.invoke_sort(0, Column::Size.number(), false);
        bench.window.invoke_sort(0, Column::Size.number(), false);
        let asked = ask_by_hand(&bench);
        let before = names(&bench);

        let began = VPath::local(dir.path().join("top").join("big")).expect("a path");
        tell(&bench, &asked, vec![Counted::Began(began)]);
        assert_eq!(row(&bench, "big").size, "…");
        // The status line tells of it once it takes a moment.
        assert_eq!(bench.window.get_left_pane().counting, "");
        for _ in 0..3 {
            tell(&bench, &asked, Vec::new());
        }
        let text = bench.window.get_left_pane().counting;
        assert_eq!(text, crate::words::folders_counting(0, 2).as_str());
        tell(&bench, &asked, vec![counted(dir.path(), "small", 8_192)]);
        assert_eq!(row(&bench, "small").size, format_size(8_192).as_str());
        assert_eq!(parts(&bench), [0.0; 3], "one is still to come");
        assert_eq!(names(&bench), before, "no row moves meanwhile");

        let big = counted(dir.path(), "big", 4_096);
        tell(&bench, &asked, vec![big, Counted::Ended]);
        assert_eq!(parts(&bench), [0.5, 1.0, 0.25]);
        assert_eq!(names(&bench), ["small", "big", "file"]);
        assert_eq!(bench.window.get_left_pane().counting, "");

        // What changes now keeps its place, and its bar is another one.
        let c = bench.controller();
        let big = VPath::local(dir.path().join("top").join("big")).expect("a path");
        Controller::sums_changed(|tab| tab.changed_below(Some(std::slice::from_ref(&big))));
        c.show_sums();
        assert!(row(&bench, "big").size_stale);
        let asked = ask_by_hand(&bench);
        let big = counted(dir.path(), "big", 16_384);
        tell(&bench, &asked, vec![big, Counted::Ended]);
        assert_eq!(parts(&bench), [1.0, 0.5, 0.125]);
        assert_eq!(names(&bench), ["small", "big", "file"]);
        bench.finish();
    }

    /// A stick may come under the letter of another before the sidebar has seen that either went. The one that
    /// is there is that of the test; the one before is made up.
    #[test]
    fn the_sizes_of_the_disk_before_do_not_stay_on_screen() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let sizes = |bench: &Bench| ["big", "small"].map(|name| row(bench, name).size.to_string());
        let asked = ask_by_hand(&bench);
        let big = counted(dir.path(), "big", 4_096);
        let small = counted(dir.path(), "small", 1_024);
        tell(&bench, &asked, vec![big, small, Counted::Ended]);
        let before = [4_096, 1_024].map(format_size);
        assert_eq!(sizes(&bench), before);

        let c = bench.controller();
        let desk = &c.counter.desk;
        let top = VPath::local(dir.path().join("top")).expect("a path");
        // Once it is known which disk is there, it is the same one.
        desk.on_volume(&top);
        desk.on_volume(&top);
        windows::run_posted();
        c.show_sums();
        assert_eq!(sizes(&bench), before);
        desk.was_on(&top, "the one before");
        desk.on_volume(&top);
        windows::run_posted();
        c.show_sums();
        assert_eq!(sizes(&bench), ["", ""]);
        assert_eq!(ask_by_hand(&bench).len(), 2, "both are to be counted");
        bench.finish();
    }

    /// The loader of the windows minds which disk a list is of before it comes.
    #[test]
    fn a_list_comes_without_the_sizes_of_the_disk_before() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let c = bench.controller();
        let desk = c.counter.desk.clone();
        let top = VPath::local(dir.path().join("top")).expect("a path");
        let big = top.join("big").expect("a name");
        desk.was_on(&top, "the one before");
        let sum = crate::counting::tests::sum(4_096, 1, 0);
        desk.hold(&top).keep(vec![(big.clone(), sum)]);
        assert_eq!(desk.known(&big), Some((sum, false)));
        let (tell, told) = std::sync::mpsc::channel();
        let request = crate::loader::LoadRequest {
            generation: 1,
            path: top,
            sort: rf_vfs::SortSpec::default(),
            deep: None,
            aside: crate::pane::Aside::default(),
            kept: None,
            stickers: crate::loader::Snapshot::default(),
        };
        let _ticket = c.loader.request(request, move |event| {
            if matches!(event, LoadEvent::Listed { .. }) {
                let _ = tell.send(desk.known(&big));
            }
        });
        let known = told.recv_timeout(Duration::from_secs(20));
        assert_eq!(known.expect("a list"), None);
        bench.finish();
    }

    /// The trails show how large an item is by the cube root.
    #[test]
    fn a_theme_with_trails_has_no_bars_and_its_folders_have_trails() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let c = bench.controller();
        let choose = |theme| {
            c.choose_theme(theme);
            slint::platform::update_timers_and_animations();
        };
        choose(ThemeChoice::Firefly);
        assert_eq!(row(&bench, "big").share, 0.0);
        assert_eq!(row(&bench, "file").share, 1.0, "a file waits for no folder");
        let asked = ask_by_hand(&bench);
        let big = counted(dir.path(), "big", 2_048_000);
        let small = counted(dir.path(), "small", 2_048_000 / 8);
        tell(&bench, &asked, vec![big, small, Counted::Ended]);
        let shares = |bench: &Bench| ["big", "small", "file"].map(|name| row(bench, name).share);
        let parts = |bench: &Bench| ["big", "small", "file"].map(|name| row(bench, name).part);
        let near = |found: [f32; 3], wanted: [f32; 3]| {
            let close = |(a, b): (f32, f32)| (a - b).abs() < 0.001;
            assert!(found.into_iter().zip(wanted).all(close), "{found:?}");
        };
        near(shares(&bench), [1.0, 0.5, 0.1]);
        near(parts(&bench), [0.0; 3]);
        assert!(!c.sum_facts(LEFT).bars);

        // A theme without trails has the bars, by the sizes as they are.
        choose(ThemeChoice::Dark);
        near(shares(&bench), [0.0; 3]);
        near(parts(&bench), [1.0, 0.125, 0.001]);
        assert!(c.sum_facts(LEFT).bars);
        assert_eq!(bench.settings().sizes.bars, None, "nobody has chosen");
        // One of light without trails too.
        choose(ThemeChoice::Aurora);
        near(parts(&bench), [1.0, 0.125, 0.001]);
        bench.finish();
    }

    #[test]
    fn bars_switched_on_put_the_trails_out() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let beside = bench.beside();
        let c = bench.controller();
        c.choose_theme(ThemeChoice::Firefly);
        slint::platform::update_timers_and_animations();
        c.sums_chosen(LEFT, "bars");
        assert_eq!(bench.settings().sizes.bars, Some(true));
        assert!(c.sum_facts(LEFT).bars);
        // Those of files wait for the folders too: the largest of the list may be one of them.
        let asked = ask_by_hand(&bench);
        let big = counted(dir.path(), "big", 4_096);
        let small = counted(dir.path(), "small", 1_024);
        tell(&bench, &asked, vec![big, small, Counted::Ended]);
        for (name, part) in [("big", 1.0), ("small", 0.25), ("file", 0.5)] {
            let row = row(&bench, name);
            assert_eq!((row.part, row.share), (part, 0.0), "{name}");
        }
        // Every window has them.
        let facts = windows::with_window(&beside.window, |c| c.sum_facts(LEFT));
        assert!(facts.expect("the other window").bars);

        // Off again is what the theme does by itself: the setting goes with the theme.
        c.sums_chosen(LEFT, "bars");
        assert_eq!(bench.settings().sizes.bars, None);
        assert_eq!(row(&bench, "big").part, 0.0);
        assert!(row(&bench, "big").share > 0.9);
        // Switched off where the theme has them, they stay off.
        c.choose_theme(ThemeChoice::Light);
        slint::platform::update_timers_and_animations();
        assert!(row(&bench, "big").part > 0.0);
        c.sums_chosen(LEFT, "bars");
        assert_eq!(bench.settings().sizes.bars, Some(false));
        assert_eq!(row(&bench, "big").part, 0.0);
        bench.finish();
    }

    #[test]
    fn nothing_is_counted_while_power_is_saved() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let saved = Arc::new(Mutex::new(true));
        counts(&bench, &saved);
        let c = bench.controller();
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        assert!(!is_idle(&bench), "the system is asked");
        until(&bench, "nobody waits", is_idle);
        assert_eq!(row(&bench, "big").size, "");
        // The files have their bars: nothing more is to come.
        c.dress_bars(false);
        assert_eq!(row(&bench, "file").part, 1.0);

        // The user may ask for it.
        c.sums_chosen(LEFT, "again");
        until(&bench, "the folders are counted", is_counted);
        until(&bench, "nobody waits", is_idle);
        bench.finish();
    }

    #[test]
    fn they_are_counted_once_power_is_not_saved_any_more() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let saved = Arc::new(Mutex::new(true));
        counts(&bench, &saved);
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        until(&bench, "nobody waits", is_idle);
        assert_eq!(row(&bench, "big").size, "");
        // The window comes to the front again.
        *saved.lock().expect("a flag") = false;
        bench.controller().sums_wake();
        until(&bench, "the folders are counted", is_counted);
        bench.finish();
    }

    #[test]
    fn leaving_the_folder_stops_the_count() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        counts(&bench, &Arc::default());
        let rounds = |bench: &Bench| bench.controller().counter.turns();
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        // That of the pane on the right is empty.
        assert_eq!(rounds(&bench).len(), 1);
        let left = rounds(&bench)[0];
        let heard = Arc::clone(&bench.controller().counter.rounds.borrow()[0].heard);
        let other = VPath::local(dir.path()).expect("a path");
        bench.controller().update(|state| state.go_to(other));
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        assert!(!rounds(&bench).contains(&left));
        assert!(is_idle(&bench));
        // The desk is told, whether it had been asked by then or not.
        assert!(heard_in(&heard).gone && heard_in(&heard).turn.is_none());
        bench.finish();
    }

    #[test]
    fn a_list_that_has_no_use_for_the_sizes_any_more_is_not_counted() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        counts(&bench, &Arc::default());
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        assert!(!is_idle(&bench));
        let size = |bench: &Bench| {
            let c = bench.controller();
            c.update(|state| state.toggle_column(LEFT, Column::Size));
            i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        };
        size(&bench);
        assert!(is_idle(&bench));
        // Shown again, the column fills.
        size(&bench);
        until(&bench, "the folders are counted", is_counted);
        bench.finish();
    }

    #[test]
    fn what_a_job_or_the_disk_changed_is_counted_again() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        counts(&bench, &Arc::default());
        until(&bench, "the folders are counted", is_counted);
        until(&bench, "nobody waits", is_idle);
        let c = bench.controller();
        let stale = |name| row(&bench, name).size_stale;
        assert!(!stale("big") && !stale("small"));
        let known = |name: &str| {
            let folder = VPath::local(dir.path().join("top").join(name)).expect("a path");
            c.counter.desk.known(&folder).expect("it was counted").1
        };

        // A copy into `small`, as the engine tells of its end.
        let at = |name: &str| VPath::local(dir.path().join("top").join(name)).expect("a path");
        let options = TransferOptions::default();
        let copy = TransferSpec::into_dir(TransferMode::Copy, &[at("file")], &at("small"), options);
        let spec = JobSpec::Transfer(copy.expect("a transfer"));
        follow_job(&JobReport::new(JobId(1), &spec));
        windows::run_posted();
        c.show_sums();
        assert!(stale("small") && known("small"));
        assert!(!stale("big") && !known("big"));
        // What it was shows, dim, and a screen reader hears that too.
        let small = row(&bench, "small");
        assert_eq!(small.size, format_size(1_024).as_str());
        assert!(small.size_spoken.contains(','), "{}", small.size_spoken);

        // Something in the folder on the right, which the disk told of.
        let generation = generation(&bench, RIGHT);
        let changes = vec![Change::Upsert(Entry::new("new", EntryKind::File))];
        let event = LoadEvent::Changes {
            generation,
            changes,
        };
        follow_disk(&c.counter.desk, &at("big"), &event);
        assert!(known("big"));
        c.sums_follow_list(generation);
        c.show_sums();
        assert!(stale("big"));
        bench.finish();
    }

    /// What is below a folder was counted with it, and is not read again while it is taken to be as it was.
    #[test]
    fn what_a_job_merged_into_or_took_away_is_not_known_any_more_all_the_way_down() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        counts(&bench, &Arc::default());
        let c = bench.controller();
        // The pane on the right shows what is in `big`.
        c.loaded(LoadEvent::Changes {
            generation: generation(&bench, RIGHT),
            changes: vec![Change::Upsert(Entry::new("below", EntryKind::Dir))],
        });
        let below = |bench: &Bench| {
            let rows = bench.window.get_right_pane().rows;
            let below = rows.iter().find(|row| row.name == "below");
            below.expect("a row")
        };
        until(&bench, "the folders are counted", |bench| {
            is_counted(bench) && below(bench).size == format_size(1_024).as_str()
        });
        until(&bench, "nobody waits", is_idle);
        let at = |way: &[&str]| {
            let top = dir.path().join("top");
            VPath::local(way.iter().fold(top, |path, name| path.join(name))).expect("a path")
        };
        let is_good = |way: &[&str]| {
            let known = c.counter.desk.known(&at(way));
            known.is_some_and(|(_, stale)| !stale)
        };
        assert!(is_good(&["big"]) && is_good(&["big", "below"]) && is_good(&["small"]));
        assert!(!below(&bench).size_stale);

        // Another `big` is copied here: what is in it goes into the one that is there.
        let another = VPath::local(dir.path().join("elsewhere").join("big")).expect("a path");
        let options = TransferOptions::default();
        let copy = TransferSpec::into_dir(TransferMode::Copy, &[another], &at(&[]), options);
        let spec = JobSpec::Transfer(copy.expect("a transfer"));
        follow_job(&JobReport::new(JobId(1), &spec));
        windows::run_posted();
        c.show_sums();
        assert!(!is_good(&["big"]) && !is_good(&["big", "below"]));
        assert!(row(&bench, "big").size_stale && below(&bench).size_stale);
        assert!(is_good(&["small"]) && !row(&bench, "small").size_stale);

        // What comes later in the place of one that was deleted is not what that was.
        let delete = DeleteSpec {
            paths: vec![at(&["small"])],
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        };
        follow_job(&JobReport::new(JobId(2), &JobSpec::Delete(delete)));
        windows::run_posted();
        assert!(!is_good(&["small"]));
        bench.finish();
    }

    /// As when its watch has lost track of it, or the window comes to the front in a collection.
    #[test]
    fn a_count_the_user_asked_for_goes_on_when_the_app_lists_the_folder_again() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let c = bench.controller();
        c.sums_chosen(LEFT, "off");
        counts(&bench, &Arc::default());
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        until(&bench, "nobody waits", is_idle);

        c.sums_chosen(LEFT, "again");
        let old = generation(&bench, LEFT);
        c.update(|state| {
            state.loaded(LoadEvent::Rescan { generation: old });
            Vec::new()
        });
        let now = generation(&bench, LEFT);
        assert_ne!(now, old);
        // Meanwhile the window looks once more at what it waits for.
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        c.loaded(LoadEvent::Listed {
            generation: now,
            entries: entries(),
        });
        until(&bench, "the folders are counted", is_counted);
        until(&bench, "nobody waits", is_idle);
        assert!(!row(&bench, "big").size_stale);
        bench.finish();
    }

    #[test]
    fn nothing_is_counted_by_itself_while_a_job_runs() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let c = bench.controller();
        bench.copy_runs("file");
        counts(&bench, &Arc::default());
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        assert!(!is_idle(&bench), "they are asked for");
        // For longer than the desk waits before it begins. Without the job all would be counted by then.
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(1) {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            std::thread::sleep(Duration::from_millis(5));
            let sizes = ["big", "small"].map(|name| row(&bench, name).size);
            assert_eq!(sizes, ["", ""], "the job is at work");
        }
        let source = VPath::local(dir.path().join("top").join("file")).expect("a path");
        let to = VPath::local(dir.path().join("top").join("big")).expect("a path");
        let options = TransferOptions::default();
        let copy = TransferSpec::into_dir(TransferMode::Copy, &[source], &to, options);
        let spec = JobSpec::Transfer(copy.expect("a transfer"));
        let id = JobId(1);
        let report = Arc::new(JobReport::new(id, &spec));
        c.job_event(JobEvent::Finished { id, report });
        until(&bench, "the folders are counted", is_counted);
        until(&bench, "nobody waits", is_idle);
        assert!(!c.counter.works.get());
        bench.finish();
    }

    #[test]
    fn a_disk_that_stays_after_all_is_counted_again() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let c = bench.controller();
        // As while a job works: nothing is read yet.
        c.counter.desk.rest(true);
        counts(&bench, &Arc::default());
        let is_asked = |bench: &Bench| {
            let rounds = bench.controller().counter.rounds.borrow();
            !rounds.is_empty() && rounds.iter().all(|round| round.turn().is_some())
        };
        until(&bench, "they are asked for", is_asked);
        let roots = [VPath::local(dir.path()).expect("a path")];
        let disk = c.ejects.begin(&roots, "usb").expect("it goes");
        c.let_go_of(&roots);
        c.counter.desk.rest(false);
        // It hears of that before any timer runs: what is left there is not asked for again meanwhile.
        let since = Instant::now();
        while !is_idle(&bench) {
            assert!(since.elapsed() < Duration::from_secs(20), "they are left");
            std::thread::sleep(Duration::from_millis(5));
            c.harvest_sums();
        }
        assert!(!is_counted(&bench));
        // A file there is in use.
        c.eject_answered(disk, "usb", Err(EjectError::Stays));
        until(&bench, "the folders are counted", is_counted);
        bench.finish();
    }

    #[test]
    fn the_menu_says_where_folders_are_counted() {
        let dir = tempfile::tempdir().expect("a folder");
        let bench = bench(dir.path());
        let c = bench.controller();
        assert_eq!(c.sum_facts(LEFT).auto, AutoSizes::Local);
        assert_eq!(c.sum_facts(LEFT).list, SumList::Idle);
        c.sums_chosen(LEFT, "off");
        assert_eq!(bench.settings().sizes.auto, AutoSizes::Off);
        counts(&bench, &Arc::default());
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        until(&bench, "nobody waits", is_idle);
        assert_eq!(row(&bench, "big").size, "");

        // Those that are selected, when the user says so.
        assert!(!c.sum_facts(LEFT).chosen);
        bench.window.invoke_row_clicked(0, 0, false, false, false);
        assert!(c.sum_facts(LEFT).chosen);
        c.sums_chosen(LEFT, "chosen");
        assert_eq!(c.sum_facts(LEFT).list, SumList::Counting);
        let big = format_size(4_096);
        until(&bench, "it is counted", |bench| {
            row(bench, "big").size == big.as_str()
        });
        until(&bench, "nobody waits", is_idle);
        assert_eq!(row(&bench, "small").size, "");

        // Counted by itself again, the others follow.
        c.sums_chosen(LEFT, "local");
        until(&bench, "all are counted", is_counted);
        until(&bench, "nobody waits", is_idle);
        assert_eq!(c.sum_facts(LEFT).list, SumList::Idle);

        // Stopped while it counts, it is over at once.
        c.sums_chosen(LEFT, "again");
        assert_eq!(c.sum_facts(LEFT).list, SumList::Counting);
        bench.window.invoke_view_command(0, "sizes-stop".into());
        assert_eq!(c.sum_facts(LEFT).list, SumList::Idle);
        assert!(is_idle(&bench));
        assert!(is_counted(&bench), "what was known stays");
        // This list does not go on by itself, until the user says where folders are counted.
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        assert!(is_idle(&bench));
        c.sums_chosen(LEFT, "everywhere");
        i_slint_backend_testing::mock_elapsed_time(SUMS_BATCH);
        assert!(!is_idle(&bench));
        bench.finish();
    }
}
