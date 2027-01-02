//! The worker of the window that gives many items new names (REN-02): it says what the rules, as they
//! are, make of the names ([`plan`]), or looks at names that came whole ([`plan_given`]), and reads the
//! files when a rule asks for what they tell. A rule that changes stops the work for the rules as they
//! were; the look at the folders ([`Look`]) is made once for each window and stays. It has a thread of
//! its own, as a folder may take long to answer: until then the names show, and 적용 waits.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;
use rf_core::Os;
use rf_rename::{Outcome, Rule, Variable};
use rf_vfs::{CancelToken, Vfs};
use slint::TimerMode;

use super::newest::{Job, Newest, Outcome as Answer};
use super::{Controller, post, with};
use crate::batch::{
    Batch, BatchModels, Chosen, Given, Look, Planned, Preview, RuleKind, plan, plan_given,
};
use crate::facts::{FactsPool, Known, ReadFacts, read_facts};
use crate::keys::{BatchKey, Mods, batch_key};
use crate::state::AppState;
use crate::state::batch_menus::{kinds_menu, presets_menu, variables_menu};
use crate::state::menu::MenuItem;
use crate::windows::WindowId;
use crate::{BatchView, MainWindow};

/// How often what was read of the files goes into the plan.
const HARVEST: Duration = Duration::from_millis(200);
/// How long after the window opened an answer waits for the look at the folders: most have answered by
/// then, and the names are worked out once.
const FOLDERS: Duration = Duration::from_millis(250);

/// What the worker makes the new names of.
enum Makes {
    Rules(Vec<Rule>),
    /// They came whole, and are looked at alone.
    Given(Arc<Given>),
}

impl Makes {
    fn of(batch: &Batch) -> Makes {
        match batch.given() {
            Some(given) => Makes::Given(Arc::clone(given)),
            None => Makes::Rules(batch.rules()),
        }
    }
}

/// The rules of a window, or the names that came whole, for the worker.
struct PlanJob {
    id: u64,
    number: u64,
    makes: Makes,
    window: Arc<Open>,
}

impl Job for PlanJob {
    /// The window and the number of its rules.
    type Ticket = (u64, u64);

    fn slot(&self) -> u64 {
        0
    }

    fn ticket(&self) -> (u64, u64) {
        (self.id, self.number)
    }
}

/// What the work for one window keeps from one change of its rules to the next.
struct Open {
    chosen: Arc<Chosen>,
    zone: TimeZone,
    look: OnceLock<Arc<Look>>,
    known: Known,
    cancel: CancelToken,
    since: Instant,
}

/// The window that is open.
struct Followed {
    id: u64,
    window: Arc<Open>,
    /// The number of the rules that the worker got last.
    number: u64,
    /// The worker has not answered for them yet.
    asked: bool,
    /// Something was read of the files that no answer knows of.
    news: bool,
    /// Reads the files, while a rule asks for what they tell and some are not read.
    pool: Option<FactsPool>,
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.window.cancel.cancel();
    }
}

type Found = Answer<(u64, u64), Planned>;

/// The worker, and the window it works for.
pub(super) struct BatchPlace {
    worker: Newest<PlanJob, Planned>,
    /// What it found last, until the controller takes it.
    found: Arc<Mutex<Option<Found>>>,
    open: RefCell<Option<Followed>>,
    read: ReadFacts,
    harvest: slint::Timer,
    models: BatchModels,
}

impl BatchPlace {
    pub(super) fn new(id: WindowId) -> BatchPlace {
        let vfs = Vfs::with_local();
        let found: Arc<Mutex<Option<Found>>> = Arc::default();
        let place = Arc::clone(&found);
        let worker = Newest::new(
            "rf-ui-names",
            Duration::ZERO,
            {
                let vfs = vfs.clone();
                move |job, token| work(&job, &vfs, id, token)
            },
            move |outcome| {
                *place.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
                post(id, Controller::take_plan);
            },
        );
        BatchPlace {
            worker,
            found,
            open: RefCell::new(None),
            read: Arc::new(move |path, cancel| read_facts(&vfs, path, cancel)),
            harvest: slint::Timer::default(),
            models: BatchModels::default(),
        }
    }

    /// The window as `batch` is now.
    pub(super) fn view(&self, batch: &Batch) -> BatchView {
        self.models.view(batch)
    }

    /// Has the worker answer for `batch`, the window as it is, when its rules are others than those it
    /// got last, and the files read when an answer waits for what they tell. Without a window all of
    /// that ends.
    fn follow(&self, batch: Option<&Batch>, zone: impl FnOnce() -> TimeZone) {
        let mut open = self.open.borrow_mut();
        let Some(batch) = batch else {
            if let Some(open) = open.take() {
                self.worker.stop();
                free_elsewhere((open, self.models.let_go()));
            }
            return;
        };
        if open.as_ref().is_none_or(|open| open.id != batch.id) {
            *open = Some(Followed {
                id: batch.id,
                window: Arc::new(Open {
                    chosen: Arc::clone(&batch.chosen),
                    zone: zone(),
                    look: OnceLock::new(),
                    known: Known::default(),
                    cancel: CancelToken::new(),
                    since: Instant::now(),
                }),
                number: 0,
                asked: false,
                news: false,
                pool: None,
            });
        }
        let Some(open) = open.as_mut() else {
            return;
        };
        if open.number != batch.number {
            open.number = batch.number;
            self.submit(open, Makes::of(batch));
        }
        let answered = batch.is_current() && batch.problems.is_empty() && !open.asked;
        let Some(preview) = batch.preview.as_ref().filter(|_| answered) else {
            return;
        };
        if preview.counts.reading == 0 {
            // No rule asks for what the rest of the files tell.
            open.pool = None;
        } else if open.pool.is_none() && !open.news {
            open.pool = self.reads(&open.window, preview);
        }
        let seen = open.window.look.get().is_some_and(|look| look.is_seen());
        if preview.counts.looking && seen {
            self.submit(open, Makes::of(batch));
        }
    }

    /// Reads the files of `window` that `preview` waits for. With all the threads that may read held by
    /// others nothing is read, and the next look asks again.
    fn reads(&self, window: &Open, preview: &Preview) -> Option<FactsPool> {
        let pool = FactsPool::new(window.chosen.paths.clone(), &self.read);
        if pool.nobody_reads() {
            return None;
        }
        let rows = window.chosen.rows.iter().zip(&preview.rows);
        let waiting = rows.filter(|(_, plan)| plan.outcome == Outcome::Reading);
        pool.rest(waiting.map(|(row, _)| Arc::clone(row)).collect());
        Some(pool)
    }

    fn submit(&self, open: &mut Followed, makes: Makes) {
        open.asked = true;
        open.news = false;
        // Without a worker the job comes back as failed.
        let _ = self.worker.submit(PlanJob {
            id: open.id,
            number: open.number,
            makes,
            window: Arc::clone(&open.window),
        });
    }

    /// Whether files are read, or wait for a thread that reads them.
    fn waits(&self, batch: Option<&Batch>) -> bool {
        let reading = |batch: &Batch| {
            let preview = batch.preview.as_ref();
            batch.problems.is_empty() && preview.is_some_and(|preview| preview.counts.reading > 0)
        };
        self.open.borrow().is_some() && batch.is_some_and(reading)
    }
}

impl std::fmt::Debug for BatchPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatchPlace")
            .field("worker", &self.worker)
            .field("open", &self.open.borrow().as_ref().map(|open| open.id))
            .finish_non_exhaustive()
    }
}

/// What becomes of the names of `job`; `None` once `token` or the window's own says that nobody
/// waits for it.
fn work(job: &PlanJob, vfs: &Vfs, id: WindowId, token: &CancelToken) -> Option<Planned> {
    let window = &job.window;
    let look = window.look.get_or_init(|| {
        let look = Arc::new(Look::of(&window.chosen, &window.zone));
        look_apart(&look, vfs, id, &window.cancel);
        look
    });
    let stop = || token.is_cancelled() || window.cancel.is_cancelled();
    while !look.is_seen() && !stop() && window.since.elapsed() < FOLDERS {
        std::thread::sleep(Duration::from_millis(2));
    }
    let found = match &job.makes {
        Makes::Rules(rules) => plan(rules, &window.chosen, look, &window.known, stop)?,
        Makes::Given(given) => Ok(plan_given(given, &window.chosen, look, stop)?),
    };
    Some(Planned {
        id: job.id,
        number: job.number,
        found,
    })
}

/// Looks at the folders of `look` on a thread of its own, for the app window `id`: it goes on while other
/// rules come, which need it too, and ends by itself where a folder never answers.
fn look_apart(look: &Arc<Look>, vfs: &Vfs, id: WindowId, cancel: &CancelToken) {
    let run = {
        let (look, vfs, cancel) = (Arc::clone(look), vfs.clone(), cancel.clone());
        move || {
            look.see(&vfs, &cancel);
            post(id, Controller::follow_batch);
        }
    };
    let thread = std::thread::Builder::new().name("rf-ui-names-look".to_owned());
    if thread.spawn(run).is_err() {
        look.see(vfs, cancel);
    }
}

/// Frees `what` on a thread of its own: the names of 100,000 items would hold the window up.
fn free_elsewhere(what: impl Send + 'static) {
    // Without a thread it is freed here.
    let _ = std::thread::Builder::new()
        .name("rf-ui-names-free".to_owned())
        .spawn(move || drop(what));
}

/// One of the menus of the window ([`crate::state::batch_menus`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BatchMenu {
    /// The kinds of rules, under 규칙 추가.
    Kinds,
    /// The variables, and where in the text of the field one goes, in bytes.
    Variables { at: usize },
    /// The kept lists of rules.
    Presets,
}

/// The callbacks of the window: the text of a field, what else was done in it, and 적용.
pub(super) fn connect(window: &MainWindow, id: WindowId) {
    let change = move |change: &dyn Fn(&mut Batch)| {
        with(id, |c| {
            c.update(|state| {
                state.change_batch(change);
                Vec::new()
            });
        });
    };
    window.on_batch_edited(move |field, text| {
        let Ok(at) = usize::try_from(field) else {
            return;
        };
        change(&|batch| {
            if let Some(field) = batch.field(at) {
                batch.type_text(field, &text);
            }
        });
    });
    window.on_batch_acted(move |name, value| {
        let Ok(at) = usize::try_from(value) else {
            return;
        };
        change(&|batch| match name.as_str() {
            "choose" => batch.choose(at),
            "toggle" => batch.flip(at),
            "remove" => batch.remove(),
            "up" => batch.shift(true),
            "down" => batch.shift(false),
            "row" => batch.go_to_row(at),
            "next" => batch.go_to_trouble(),
            "edit" => batch.edit(at),
            "done" => batch.finish_edit(),
            "back" => batch.drop_edit(),
            "drop" => batch.take_back(),
            "part" => {
                if let Some(field) = batch.field(at / PARTS) {
                    batch.choose_of(field, at % PARTS);
                }
            }
            "flip" => {
                if let Some(field) = batch.field(at) {
                    batch.flip_box(field);
                }
            }
            _ => {}
        });
    });
    window.on_batch_name_typed(move |text| change(&|batch| batch.type_name(&text)));
    window.on_batch_opens_row(|text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        batch_key(&text, mods, Os::CURRENT) == Some(BatchKey::Edit)
    });
    window.on_batch_accepted(move || {
        with(id, |c| c.update(AppState::batch_confirmed));
    });
}

/// How the window says a part of a field in one number: so many for each field before it.
const PARTS: usize = 100;

impl Controller {
    /// The items of `menu` as it opens.
    pub(super) fn batch_menu(&self, menu: BatchMenu) -> Vec<MenuItem> {
        let state = self.state.borrow();
        let Some(state) = state.as_ref().filter(|state| state.batch().is_some()) else {
            return Vec::new();
        };
        match menu {
            BatchMenu::Kinds => kinds_menu(),
            BatchMenu::Variables { .. } => variables_menu(),
            BatchMenu::Presets => presets_menu(state.rename_settings(), state.batch_can_keep()),
        }
    }

    /// Does what the item `id` of `menu` says.
    pub(super) fn batch_menu_chosen(&self, menu: BatchMenu, id: &str) {
        let (what, at) = id.split_once(':').unwrap_or((id, ""));
        let at = at.parse::<usize>().ok();
        self.update(|state| {
            match (what, at) {
                ("kind", Some(kind)) => state.change_batch(|batch| {
                    if let Some(kind) = RuleKind::ALL.get(kind) {
                        batch.add(*kind);
                    }
                }),
                ("variable", Some(variable)) => {
                    if let (BatchMenu::Variables { at }, Some(variable)) =
                        (menu, Variable::ALL.get(variable))
                    {
                        state.change_batch(|batch| batch.insert(*variable, at));
                    }
                }
                ("last", _) => state.batch_taken(None),
                ("preset", Some(at)) => state.batch_taken(Some(at)),
                ("forget", Some(at)) => state.preset_removed(at),
                ("keep", _) => state.batch_keep(),
                _ => {}
            }
            Vec::new()
        });
    }

    /// Lets the worker of the names follow the window as it is after a change of the state.
    pub(super) fn follow_batch(&self) {
        let state = self.state.borrow();
        let Some(state) = state.as_ref() else {
            return;
        };
        let batch = state.batch();
        self.batch.follow(batch, || state.time_zone());
        if !self.batch.waits(batch) {
            self.batch.harvest.stop();
        } else if !self.batch.harvest.running() {
            let id = self.id;
            let harvest = &self.batch.harvest;
            harvest.start(TimerMode::Repeated, HARVEST, move || {
                with(id, Controller::harvest_names);
            });
        }
    }

    /// Takes what the worker found into the window.
    fn take_plan(&self) {
        let found = &self.batch.found;
        let found = found.lock().unwrap_or_else(PoisonError::into_inner).take();
        let answers = match &found {
            Some(Answer::Done(planned)) => Some((planned.id, planned.number)),
            Some(Answer::Failed(ticket)) => Some(*ticket),
            None => None,
        };
        if let Some(open) = self.batch.open.borrow_mut().as_mut() {
            open.asked &= answers != Some((open.id, open.number));
        }
        match found {
            Some(Answer::Done(planned)) => {
                let mut before = None;
                self.update(|state| {
                    before = state.batch().and_then(|batch| batch.preview.clone());
                    state.batch_planned(planned)
                });
                free_elsewhere(before);
            }
            Some(Answer::Failed((id, number))) => self.update(|state| {
                state.batch_failed(id, number);
                Vec::new()
            }),
            None => self.follow_batch(),
        }
    }

    /// Has the worker answer once more for the same rules with what was read of the files since. While
    /// it works on an answer that waits: with very many names that takes longer than from one harvest
    /// to the next, and none would come before the last file is read.
    fn harvest_names(&self) {
        let submits = {
            let mut open = self.batch.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            let told = open.pool.as_ref().map(FactsPool::take_ready);
            let told = told.unwrap_or_default();
            open.news |= !told.is_empty();
            open.window.known.learn(told);
            if open.pool.as_ref().is_some_and(FactsPool::is_idle) {
                open.pool = None;
            }
            open.news && !open.asked
        };
        if submits {
            let state = self.state.borrow();
            let batch = state.as_ref().and_then(AppState::batch);
            let mut open = self.batch.open.borrow_mut();
            if let (Some(batch), Some(open)) = (batch, open.as_mut())
                && batch.id == open.id
            {
                self.batch.submit(open, Makes::of(batch));
            }
        } else {
            self.follow_batch();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use rf_core::{Entry, EntryKind};
    use rf_rename::{Act, Letters, Part};
    use slint::Model;

    use super::super::testkit::Bench;
    use super::*;
    use crate::{BatchRow, BatchRowKind};

    /// A picture of `width` pixels, which is a file of its own length.
    fn picture(folder: &Path, name: &str, width: u8) -> Entry {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend([width, 0, 9, 0, 0, 0, 0]);
        std::fs::write(folder.join(name), &bytes).expect("a file");
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = 13;
        entry
    }

    /// Lets the timers run until `done`, taking what the worker found as the event loop of the app
    /// would have it taken.
    fn until(bench: &Bench, what: &str, done: impl Fn(&Bench) -> bool) {
        let since = Instant::now();
        while !done(bench) {
            assert!(since.elapsed() < Duration::from_secs(20), "{what}");
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            bench.controller().take_plan();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn rows(bench: &Bench) -> Vec<BatchRow> {
        bench.window.get_batch_view().rows.iter().collect()
    }

    fn becomes(bench: &Bench) -> Vec<String> {
        let rows = rows(bench).into_iter();
        rows.map(|row| format!("{}{}{}", row.before, row.part, row.after))
            .collect()
    }

    /// The bench with the window open over the pictures `a.gif` (30 pixels wide) and `b.gif` (10).
    fn opened(dir: &Path) -> Bench {
        let folder = dir.join("그림");
        std::fs::create_dir(&folder).expect("a folder");
        let entries = [picture(&folder, "a.gif", 30), picture(&folder, "b.gif", 10)];
        let bench = Bench::new(dir, &folder, dir, &entries, (1200.0, 800.0));
        for command in ["select-all", "rename"] {
            bench.controller().command(command);
        }
        assert_eq!(rows(&bench).len(), 2);
        bench
    }

    /// The window as the user meets it: a rule from the menu, its text, the variable from the menu, and
    /// what comes of the names, also of what the files tell.
    #[test]
    fn the_names_follow_the_rules_and_what_the_files_tell() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        assert_eq!(controller.batch_menu(BatchMenu::Kinds).len(), 9);
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:1");
        bench.window.invoke_batch_edited(0, "여행 ".into());
        until(&bench, "the worker answers", |bench| {
            rows(bench)[0].kind == BatchRowKind::Trouble
        });
        let view = bench.window.get_batch_view();
        assert!(view.warns && view.has_trouble && !view.ok_enabled);
        assert!(controller.batch.open.borrow().is_some());
        assert!(
            controller
                .batch
                .open
                .borrow()
                .as_ref()
                .is_some_and(|open| open.pool.is_none())
        );

        // The width of the pictures, which nobody read yet.
        let width = Variable::ALL.iter().position(|one| *one == Variable::Width);
        let width = format!("variable:{}", width.expect("a variable"));
        let at = "여행 ".len();
        controller.batch_menu_chosen(BatchMenu::Variables { at }, &width);
        until(&bench, "the files are read", |bench| {
            becomes(bench) == ["여행 30.gif", "여행 10.gif"]
        });
        let view = bench.window.get_batch_view();
        assert!(view.ok_enabled && !view.warns);
        until(&bench, "nothing is left to read", |bench| {
            !bench.controller().batch.harvest.running()
        });

        // Closed, nothing works for it any more.
        controller.update(AppState::dialog_cancelled);
        assert!(controller.batch.open.borrow().is_none());
        assert_eq!(controller.batch_menu(BatchMenu::Presets).len(), 0);
        bench.finish();
    }

    /// What is read of the files while the worker works on an answer waits for that answer, and then
    /// for the next one: an answer that others stop over and over would never come.
    #[test]
    fn an_answer_comes_before_the_next_is_asked_for() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:1");
        bench.window.invoke_batch_edited(0, "{width}".into());
        let asked = |bench: &Bench| {
            let open = bench.controller().batch.open.borrow();
            open.as_ref().is_some_and(|open| open.asked)
        };
        let reads = |bench: &Bench| {
            let open = bench.controller().batch.open.borrow();
            open.as_ref().is_some_and(|open| open.pool.is_some())
        };
        assert!(asked(&bench) && !reads(&bench), "nobody knows what to read");
        until(&bench, "the files are read for the answer", reads);
        // The rules change, and the files are told meanwhile: that is asked for once the answer came.
        bench
            .window
            .invoke_batch_edited(0, "{width}x{height}".into());
        assert!(asked(&bench));
        let since = Instant::now();
        while !bench
            .controller()
            .batch
            .open
            .borrow()
            .as_ref()
            .is_some_and(|open| open.news)
        {
            assert!(
                since.elapsed() < Duration::from_secs(20),
                "the files are read"
            );
            i_slint_backend_testing::mock_elapsed_time(HARVEST);
            assert!(asked(&bench), "the answer is not taken yet");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(becomes(&bench).len(), 2);
        until(&bench, "the names are told", |bench| {
            becomes(bench) == ["30x9.gif", "10x9.gif"]
        });
        assert!(!asked(&bench));
        bench.finish();
    }

    /// A folder that does not answer keeps nobody from seeing the names; once it does, 적용 that waited
    /// gives them.
    #[test]
    fn the_names_show_while_the_folder_is_looked_at() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        until(&bench, "the first answer", |bench| {
            let open = bench.controller().batch.open.borrow();
            open.as_ref().is_some_and(|open| !open.asked)
        });
        // The window works on with a look that nobody has finished.
        let look = {
            let mut open = controller.batch.open.borrow_mut();
            let open = open.as_mut().expect("the window is open");
            let look = Arc::new(Look::of(&open.window.chosen, &TimeZone::UTC));
            open.window = Arc::new(Open {
                chosen: Arc::clone(&open.window.chosen),
                zone: TimeZone::UTC,
                look: OnceLock::from(Arc::clone(&look)),
                known: Known::default(),
                cancel: CancelToken::new(),
                since: Instant::now(),
            });
            look
        };
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:1");
        bench.window.invoke_batch_edited(0, "{n} 여행".into());
        until(&bench, "the names are told", |bench| {
            becomes(bench) == ["1 여행.gif", "2 여행.gif"]
        });
        let view = bench.window.get_batch_view();
        assert!(view.ok_enabled && !view.warns && !view.says.is_empty());
        bench.window.invoke_batch_accepted();
        assert!(!bench.window.get_batch_view().ok_enabled, "it waits");
        assert!(controller.batch.open.borrow().is_some());

        look.see(&Vfs::with_local(), &CancelToken::new());
        controller.follow_batch();
        let folder = dir.path().join("그림");
        until(&bench, "the job gives the names", |_| {
            folder.join("1 여행.gif").exists() && folder.join("2 여행.gif").exists()
        });
        bench.finish();
    }

    /// The files are read no more once no rule asks for what they tell.
    #[test]
    fn the_files_are_left_alone_when_no_rule_asks_for_them() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:1");
        bench.window.invoke_batch_edited(0, "{width}".into());
        let reads = |bench: &Bench| {
            let open = bench.controller().batch.open.borrow();
            open.as_ref().is_some_and(|open| open.pool.is_some())
        };
        until(&bench, "the files are read", reads);
        // Half a word: they are not asked for while it cannot be followed.
        bench.window.invoke_batch_edited(0, "{widt".into());
        until(&bench, "the rule is wrong", |bench| {
            bench.window.get_batch_view().warns
        });
        assert!(!controller.batch.harvest.running());
        bench.window.invoke_batch_edited(0, "{n}".into());
        until(&bench, "the names are told", |bench| {
            becomes(bench) == ["1.gif", "2.gif"]
        });
        assert!(!reads(&bench) && !controller.batch.harvest.running());
        bench.finish();
    }

    /// Names that came whole go the way of those that rules make: the worker looks at them, a row that is
    /// written by hand is looked at again, and the job gives them.
    #[test]
    fn names_that_came_whole_are_looked_at_and_given() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        let window = || {
            let state = bench.controller().state.borrow();
            let batch = state.as_ref().and_then(AppState::batch);
            batch.expect("the window").clone()
        };
        // The answer for the rules is still on its way.
        let names = vec![Some("봄.gif".to_owned()), Some("봄.gif".to_owned())];
        let id = window().id;
        controller.update(|state| {
            assert!(state.batch_given(id, Given { names }));
            Vec::new()
        });
        until(&bench, "the worker answers", |bench| {
            becomes(bench) == ["봄.gif", "봄.gif"]
        });
        let view = bench.window.get_batch_view();
        assert!(view.given && view.has_trouble && !view.ok_enabled);
        assert!(view.note.contains("F2") && !view.can_add);
        assert_eq!((view.fields.row_count(), view.editing), (0, -1));
        // The menu of the lists of rules keeps nothing of them.
        let menu = controller.batch_menu(BatchMenu::Presets);
        let keep = menu.iter().find(|item| item.id.as_str() == "keep");
        assert!(keep.is_some_and(|item| !item.enabled));

        let act = |name: &str, value: i32| bench.window.invoke_batch_acted(name.into(), value);
        act("edit", 1);
        let view = bench.window.get_batch_view();
        assert_eq!((view.editing, view.edit_text.as_str()), (1, "봄.gif"));
        assert_eq!(view.edit_end, 3);
        bench.window.invoke_batch_name_typed("여름.gif".into());
        act("back", 0);
        assert_eq!(bench.window.get_batch_view().editing, -1);
        assert!(window().is_current(), "nothing was changed");
        act("edit", 1);
        bench.window.invoke_batch_name_typed("여름.gif".into());
        act("done", 0);
        until(&bench, "the worker answers again", |bench| {
            becomes(bench) == ["봄.gif", "여름.gif"]
        });
        assert!(bench.window.get_batch_view().ok_enabled);
        bench.window.invoke_batch_accepted();
        let folder = dir.path().join("그림");
        until(&bench, "the job gives the names", |_| {
            folder.join("봄.gif").exists() && folder.join("여름.gif").exists()
        });
        assert!(controller.batch.open.borrow().is_none());
        bench.finish();
    }

    /// 제안 버리기 brings the rules back, and the worker answers for them once more.
    #[test]
    fn without_the_proposal_the_rules_make_the_names() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:1");
        bench.window.invoke_batch_edited(0, "{n}".into());
        controller.update(|state| {
            let id = state.batch().expect("the window").id;
            let names = vec![Some("봄.gif".to_owned()), None];
            assert!(state.batch_given(id, Given { names }));
            Vec::new()
        });
        until(&bench, "the worker answers", |bench| {
            becomes(bench) == ["봄.gif", "b.gif"]
        });
        bench.window.invoke_batch_acted("drop".into(), 0);
        let view = bench.window.get_batch_view();
        assert!(!view.given && view.note.is_empty() && view.can_add);
        assert_eq!(
            view.fields.iter().next().map(|field| field.text),
            Some("{n}".into())
        );
        until(&bench, "the rules make the names", |bench| {
            becomes(bench) == ["1.gif", "2.gif"]
        });
        bench.finish();
    }

    #[test]
    fn what_is_done_in_the_window_reaches_the_rules() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a folder");
        let bench = opened(dir.path());
        let controller = bench.controller();
        let rules = |bench: &Bench| -> Vec<Rule> {
            let state = bench.controller().state.borrow();
            let batch = state.as_ref().and_then(AppState::batch);
            batch.expect("the window").rules()
        };
        let act = |name: &str, value: i32| bench.window.invoke_batch_acted(name.into(), value);
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:5");
        controller.batch_menu_chosen(BatchMenu::Kinds, "kind:7");
        // The second rule: its first box; then the first: upper letters, of the extension.
        act("flip", 0);
        act("choose", 0);
        act("part", 1);
        act("part", 101);
        act("down", 0);
        act("toggle", 0);
        // What no such window says changes nothing.
        for (name, value) in [("flip", 99), ("part", -1), ("choose", -1), ("other", 0)] {
            act(name, value);
        }
        let tidy = Rule {
            on: false,
            act: Act::Tidy {
                spaces: false,
                signs: true,
            },
        };
        let case = Rule::new(Act::Case {
            to: Letters::Upper,
            part: Part::Extension,
        });
        assert_eq!(rules(&bench), [tidy, case]);
        until(&bench, "the worker answers", |bench| {
            becomes(bench) == ["a.GIF", "b.GIF"]
        });
        act("row", 1);
        assert_eq!(bench.window.get_batch_view().row, 1);

        // 적용 hands them to a job, which gives the names.
        bench.window.invoke_batch_accepted();
        let folder = dir.path().join("그림");
        let named = |name: &str| {
            let files = std::fs::read_dir(&folder).expect("the folder");
            files.flatten().any(|file| file.file_name() == name)
        };
        until(&bench, "the job gives the names", |_| {
            named("a.GIF") && named("b.GIF")
        });
        assert!(controller.batch.open.borrow().is_none());
        bench.finish();
    }
}
