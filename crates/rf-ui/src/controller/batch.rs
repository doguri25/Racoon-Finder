//! The worker of the window that gives many items new names (REN-02): it says what the rules, as they
//! are, make of the names ([`plan`]), and reads the files when a rule asks for what they tell. A rule
//! that changes stops the work for the rules as they were; the look at the folders ([`Look`]) is made
//! once for each window and stays.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use jiff::tz::TimeZone;
use rf_rename::{Rule, Variable};
use rf_vfs::{CancelToken, Vfs};
use slint::TimerMode;

use super::newest::{Job, Newest, Outcome};
use super::{Controller, post, with};
use crate::batch::{Batch, BatchModels, Chosen, Look, Planned, RuleKind, plan};
use crate::facts::{FactsPool, Known, ReadFacts, read_facts};
use crate::state::AppState;
use crate::state::batch_menus::{kinds_menu, presets_menu, variables_menu};
use crate::state::menu::MenuItem;
use crate::windows::WindowId;
use crate::{BatchView, MainWindow};

/// How often what was read of the files goes into the plan.
const HARVEST: Duration = Duration::from_millis(200);

/// The rules of a window, for the worker.
struct PlanJob {
    id: u64,
    number: u64,
    rules: Vec<Rule>,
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
    look: OnceLock<Look>,
    known: Known,
    cancel: CancelToken,
}

/// The window that is open.
struct Followed {
    id: u64,
    window: Arc<Open>,
    /// The number of the rules that the worker got last.
    number: u64,
    /// Reads the files, while a rule asks for what they tell and some are not read.
    pool: Option<FactsPool>,
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.window.cancel.cancel();
    }
}

type Found = Outcome<(u64, u64), Planned>;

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
                move |job, token| work(&job, &vfs, token)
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
            if open.take().is_some() {
                self.worker.stop();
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
                }),
                number: 0,
                pool: None,
            });
        }
        let Some(open) = open.as_mut() else {
            return;
        };
        if open.number != batch.number {
            open.number = batch.number;
            self.submit(open, batch.rules());
        }
        let waits = batch.is_current() && batch.problems.is_empty();
        let preview = batch.preview.as_ref().filter(|_| waits);
        if preview.is_some_and(|preview| preview.counts.reading > 0) && open.pool.is_none() {
            open.pool = self.reads(&open.window);
        }
    }

    /// Reads the files of `window` that were not read yet. With all the threads that may read held by
    /// others nothing is read, and the next look asks again.
    fn reads(&self, window: &Open) -> Option<FactsPool> {
        let missing = window.known.missing(window.chosen.rows.iter());
        if missing.is_empty() {
            return None;
        }
        let pool = FactsPool::new(window.chosen.paths.clone(), &self.read);
        if pool.nobody_reads() {
            return None;
        }
        pool.rest(missing);
        Some(pool)
    }

    fn submit(&self, open: &Followed, rules: Vec<Rule>) {
        // Without a worker the job comes back as failed.
        let _ = self.worker.submit(PlanJob {
            id: open.id,
            number: open.number,
            rules,
            window: Arc::clone(&open.window),
        });
    }

    /// Whether files are read, or wait for a thread that reads them.
    fn waits(&self, batch: Option<&Batch>) -> bool {
        let reading = |batch: &Batch| {
            let preview = batch.preview.as_ref();
            preview.is_some_and(|preview| preview.counts.reading > 0)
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

/// What the rules of `job` make of its names; `None` once `token` or the window's own says that nobody
/// waits for it.
fn work(job: &PlanJob, vfs: &Vfs, token: &CancelToken) -> Option<Planned> {
    let window = &job.window;
    // The look goes on while other rules come: they need it too.
    let look = window
        .look
        .get_or_init(|| Look::at(&window.chosen, vfs, &window.zone, &window.cancel));
    let stop = || token.is_cancelled() || window.cancel.is_cancelled();
    let found = plan(&job.rules, &window.chosen, look, &window.known, stop)?;
    Some(Planned {
        id: job.id,
        number: job.number,
        found,
    })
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
        match found {
            Some(Outcome::Done(planned)) => self.update(|state| state.batch_planned(planned)),
            Some(Outcome::Failed((id, number))) => self.update(|state| {
                state.batch_failed(id, number);
                Vec::new()
            }),
            None => {}
        }
    }

    /// Has the worker answer once more for the same rules with what was read of the files since.
    fn harvest_names(&self) {
        let news = {
            let mut open = self.batch.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            let told = open.pool.as_ref().map(FactsPool::take_ready);
            let told = told.unwrap_or_default();
            let news = !told.is_empty();
            open.window.known.learn(told);
            if open.pool.as_ref().is_some_and(FactsPool::is_idle) {
                open.pool = None;
            }
            news
        };
        if news {
            let state = self.state.borrow();
            let batch = state.as_ref().and_then(AppState::batch);
            let open = self.batch.open.borrow();
            if let (Some(batch), Some(open)) = (batch, open.as_ref())
                && batch.id == open.id
            {
                self.batch.submit(open, batch.rules());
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
