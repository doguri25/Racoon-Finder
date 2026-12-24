//! The window that compares two folders (SYNC-01 to SYNC-04, [`CompareWindow`]): the controller of a
//! main window keeps one, and opens it with two folders
//! ([`Effect::Compare`](crate::state::Effect::Compare)).
//!
//! What it does is [`Comparing`]'s to say. Every key, button and answer of the worker goes through
//! [`Controller::change_compare`], which carries out what it asks, and shows it. The worker compares the
//! folders and puts together what the job is to do; the job is one of the main window's, as any copy is.
//!
//! The window closes with its main window, as the viewers do ([`super::text`]). A job it started goes on.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use rf_core::{Entry, Os, VPath};
use rf_jobs::preflight::FsKind;
use rf_jobs::{JobEvent, JobReport};
use rf_platform::trash::trash_supported;
use rf_sync::{Act, Ask, Choice, Compared, Found, Mode, Plan, Refused, Side, Stage, Work};
use rf_vfs::{CancelToken, NameFolding, Vfs};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor as _};
use slint::{
    CloseRequestResponse, ComponentHandle as _, Model, ModelNotify, ModelRc, ModelTracker, VecModel,
};

use super::composed::Composed;
use super::held_keys::HeldKeys;
use super::newest::{Job, Newest, Outcome};
use super::persist::{WindowKept, density_number, theme_number};
use super::{Controller, post, with};
use crate::compare::{CompareEffect, Comparing, Kind, Line, Now, Question, Request, Table};
use crate::format::{file_icon, folder_label, format_size, format_time_in, grouped, location_text};
use crate::jobs::{JobEffect, Started, fraction, part_done};
use crate::keys::{self, CompareKey, Mods};
use crate::state::Effect;
use crate::windows::WindowId;
use crate::{
    CompareAct, CompareChoice, CompareDoes, CompareKind, CompareRow, CompareSign, CompareWindow,
    ConfirmView, ui_bridge, words,
};

/// The comparison of a main window: its window while it is open, and what outlasts that.
pub(super) struct ComparePlace {
    open: RefCell<Option<Open>>,
    worker: Newest<Errand, (u64, Answer)>,
    /// The number of the errand the worker has last: what comes of another is not looked at.
    errand: Cell<u64>,
    /// Where the window was, which every window shares: the settings keep one place.
    pub(super) kept: Rc<RefCell<WindowKept>>,
    /// What the worker tells: the tests have no event loop that would bring it, and take it here.
    #[cfg(test)]
    heard: std::sync::mpsc::Receiver<(u64, Option<Answer>)>,
}

struct Open {
    window: CompareWindow,
    comparing: Rc<RefCell<Comparing>>,
    rows: Rc<Rows>,
    kinds: Rc<VecModel<CompareKind>>,
    /// The kinds of the buttons, in their order.
    shown_kinds: Vec<Kind>,
    /// What each line of the menu that is open does.
    choices: Vec<MenuAct>,
    /// The number of the question, another for each.
    asked: i32,
    asks: Option<Question>,
}

/// What a line of the menu of the picked rows does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAct {
    Choose(Choice),
    Show,
}

/// Something for the worker.
struct Errand {
    number: u64,
    task: Task,
}

enum Task {
    Compare(Request),
    Work { compared: Arc<Compared>, plan: Plan },
}

impl Job for Errand {
    type Ticket = u64;

    fn slot(&self) -> u64 {
        0
    }

    fn ticket(&self) -> u64 {
        self.number
    }
}

/// What the worker found.
enum Answer {
    Table(Box<Result<Table, Refused>>),
    Work(Box<Work>),
}

/// The lines of the table as the window asks for them.
struct Rows {
    comparing: Rc<RefCell<Comparing>>,
    zone: TimeZone,
    /// How the table looked when the window was last told of it.
    told: Cell<(u64, u64, u64)>,
    notify: ModelNotify,
}

impl Rows {
    /// Tells the window what is new. Nothing may be changing the table meanwhile: the window reads it at
    /// once.
    fn tell(&self) {
        let now = self.comparing.borrow().look();
        let before = self.told.replace(now);
        if (now.0, now.1) != (before.0, before.1) {
            self.notify.reset();
        } else if now != before {
            for line in 0..self.row_count() {
                self.notify.row_changed(line);
            }
        }
    }
}

impl Model for Rows {
    type Data = CompareRow;

    fn row_count(&self) -> usize {
        self.comparing.borrow().table().map_or(0, Table::len)
    }

    fn row_data(&self, line: usize) -> Option<CompareRow> {
        let comparing = self.comparing.borrow();
        let table = comparing.table()?;
        let place = table.place(line)?;
        Some(row_view(&table.line(line)?, &place, &self.zone))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn sign_of(kind: Kind) -> CompareSign {
    match kind {
        Kind::OnlyLeft => CompareSign::OnlyLeft,
        Kind::LeftNewer => CompareSign::LeftNewer,
        Kind::Differs => CompareSign::Differs,
        Kind::RightNewer => CompareSign::RightNewer,
        Kind::OnlyRight => CompareSign::OnlyRight,
        Kind::Trouble => CompareSign::Trouble,
        Kind::Same => CompareSign::Same,
    }
}

/// `line`, which is at `place`, as the window shows it, with its dates in `zone`.
fn row_view(line: &Line<'_>, place: &str, zone: &TimeZone) -> CompareRow {
    let row = line.row;
    let some = row.left.as_ref().or(row.right.as_ref());
    let icon = some.map_or("file", |found| {
        file_icon(&Entry::new(row.name.clone(), found.kind))
    });
    let is_dir = row.is_dir();
    let size = |found: &Option<Found>| match found {
        Some(found) if !is_dir => format_size(found.size),
        _ => String::new(),
    };
    let time = |found: &Option<Found>| {
        let modified = found.as_ref().and_then(|found| found.modified);
        let modified = modified.filter(|_| !is_dir);
        modified.map_or_else(String::new, |at| format_time_in(at, zone))
    };
    let does = match line.act {
        Act::ToRight => CompareDoes::ToRight,
        Act::ToLeft => CompareDoes::ToLeft,
        Act::DeleteLeft | Act::DeleteRight => CompareDoes::Delete,
        Act::Leave => CompareDoes::Nothing,
        Act::Choose => CompareDoes::Choose,
    };
    // Of a folder that both have, and of what is alike or cannot be told, there is nothing to choose.
    let acts = !line.shared && !matches!(line.kind, Kind::Same | Kind::Trouble);
    let act = if acts {
        words::compare_act(line.act)
    } else {
        ""
    };
    let note = row.trouble.map(words::compare_trouble).unwrap_or_default();
    let kind = if line.shared {
        ""
    } else {
        words::compare_kind(line.kind)
    };
    let spoken: Vec<&str> = [kind, act, note.as_str()]
        .into_iter()
        .filter(|said| !said.is_empty())
        .collect();
    CompareRow {
        name: row.name.to_string_lossy().as_ref().into(),
        depth: i32::from(row.depth),
        icon: icon.into(),
        folds: line.can_fold,
        folded: line.folded,
        picked: line.picked,
        left_size: size(&row.left).into(),
        left_time: time(&row.left).into(),
        right_size: size(&row.right).into(),
        right_time: time(&row.right).into(),
        sign: if line.shared {
            CompareSign::Folder
        } else {
            sign_of(line.kind)
        },
        does,
        act: act.into(),
        by_hand: line.by_hand && acts,
        spoken: spoken.join(", ").into(),
        place: place.into(),
        note: note.into(),
    }
}

/// How the names of `left` and `right` are told apart: two that are one name on either side are one. On a
/// disk of a kind that is not known they are told apart as the system usually does.
fn folding_of(left: &VPath, right: &VPath, vfs: &Vfs) -> NameFolding {
    let of = |path: &VPath| {
        let provider = vfs.provider(path).ok()?;
        let kind = FsKind::from_fs_name(provider.fs_name(path).as_deref());
        (kind != FsKind::Other).then(|| kind.folding())
    };
    let usual = NameFolding::of(Os::CURRENT);
    let both = [left, right].map(|path| of(path).unwrap_or(usual));
    let looseness = |folding: &NameFolding| (folding.ignores_case(), folding.ignores_form());
    both.into_iter().max_by_key(looseness).unwrap_or(usual)
}

/// Does `errand` on the worker's thread, and tells `tell` how far it is.
fn do_errand(
    errand: Errand,
    vfs: &Vfs,
    cancel: &CancelToken,
    tell: impl Fn(u64, Stage) + Sync,
) -> Option<(u64, Answer)> {
    let number = errand.number;
    let answer = match errand.task {
        Task::Compare(request) => {
            let Request {
                left,
                right,
                content,
                mode,
            } = request;
            let trash = [&left, &right].map(trash_supported);
            let ask = Ask {
                folding: folding_of(&left, &right, vfs),
                left,
                right,
                content,
            };
            let compared = rf_sync::compare(&ask, vfs, cancel, &|stage| tell(number, stage));
            let table = compared.map(|compared| Table::new(compared, mode, trash));
            Answer::Table(Box::new(table))
        }
        Task::Work { compared, plan } => Answer::Work(Box::new(plan.work(&compared))),
    };
    (!cancel.is_cancelled()).then_some((number, answer))
}

impl ComparePlace {
    /// The comparison of the window `id`, closed; it reads folders as `vfs` does, and opens where `kept`
    /// says.
    pub(super) fn new(id: WindowId, vfs: Vfs, kept: Rc<RefCell<WindowKept>>) -> ComparePlace {
        #[cfg(test)]
        let (tell, heard) = std::sync::mpsc::channel();
        let work = move |errand: Errand, cancel: &CancelToken| {
            do_errand(errand, &vfs, cancel, |number, stage| {
                post(id, move |c| c.compare_goes_on(number, stage));
            })
        };
        let deliver = move |outcome: Outcome<u64, (u64, Answer)>| {
            let (number, answer) = match outcome {
                Outcome::Done((number, answer)) => (number, Some(answer)),
                Outcome::Failed(number) => (number, None),
            };
            #[cfg(test)]
            let _ = tell.send((number, answer));
            #[cfg(not(test))]
            post(id, move |c| c.compare_told(number, answer));
        };
        ComparePlace {
            open: RefCell::new(None),
            worker: Newest::new("rf-ui-compare", Duration::ZERO, work, deliver),
            errand: Cell::new(0),
            kept,
            #[cfg(test)]
            heard,
        }
    }

    /// The window, while it is open.
    pub(super) fn window(&self) -> Option<CompareWindow> {
        let open = self.open.borrow();
        open.as_ref().map(|open| open.window.clone_strong())
    }

    /// The two folders, while the window is open.
    pub(super) fn folders(&self) -> Option<[VPath; 2]> {
        let open = self.open.borrow();
        let comparing = open.as_ref()?.comparing.borrow();
        Some([Side::Left, Side::Right].map(|side| comparing.folder(side).clone()))
    }
}

impl Controller {
    /// The folders `left` and `right` are compared, in front: in the window there is, if one is open. What
    /// that shows of the same two stays.
    pub(super) fn show_compare(&self, left: VPath, right: VPath) {
        if let Some(window) = self.compare.window() {
            self.change_compare(|comparing| comparing.go_to(left, right));
            window.invoke_focus_table();
            window.window().set_minimized(false);
            window.window().with_winit_window(|winit| {
                winit.set_minimized(false);
                winit.focus_window();
            });
            return;
        }
        let Ok(window) = self.new_compare_window() else {
            self.notice(words::compare_window_failed());
            return;
        };
        let (comparing, effects) = Comparing::new(left, right);
        let comparing = Rc::new(RefCell::new(comparing));
        let rows = Rc::new(Rows {
            comparing: Rc::clone(&comparing),
            zone: self.tz.borrow().clone(),
            told: Cell::default(),
            notify: ModelNotify::default(),
        });
        let kinds = Rc::new(VecModel::default());
        window.set_rows(ModelRc::from(Rc::clone(&rows)));
        window.set_kinds(ModelRc::from(Rc::clone(&kinds)));
        *self.compare.open.borrow_mut() = Some(Open {
            window: window.clone_strong(),
            comparing,
            rows,
            kinds,
            shown_kinds: Vec::new(),
            choices: Vec::new(),
            asked: 0,
            asks: None,
        });
        self.change_compare(|_| effects);
        if window.show().is_err() {
            self.close_compare();
            self.notice(words::compare_window_failed());
        }
    }

    /// Makes the window, as the viewers' are made.
    fn new_compare_window(&self) -> Result<CompareWindow, slint::PlatformError> {
        let window = ui_bridge::new_compare_window()?;
        ui_bridge::follow_theme(&window);
        let look = self.look.get();
        window.set_theme_choice(theme_number(look.theme));
        window.set_density(density_number(look.density));
        window.set_font_scale(i32::from(look.font_scale.percent()));
        window.invoke_show_theme();
        window.set_keys(ui_bridge::compare_keys(Os::CURRENT));
        self.take_compare_input(&window);
        self.take_table_input(&window);
        self.follow_compare_window(&window);
        self.place_viewer(window.window(), &self.compare.kept);
        Ok(window)
    }

    /// The keys and the buttons of `window` are the comparison's.
    fn take_compare_input(&self, window: &CompareWindow) {
        let id = self.id;
        window.on_act(move |act| {
            with(id, |c| {
                c.change_compare(|comparing| match act {
                    CompareAct::Swap => comparing.swap(),
                    CompareAct::Keep => {
                        let (keeps, _) = comparing.keeps();
                        comparing.keep(!keeps);
                        Vec::new()
                    }
                    CompareAct::Again => comparing.again(),
                    CompareAct::Stop => comparing.stop(),
                    CompareAct::Sync => comparing.sync(),
                });
            });
        });
        window.on_basis_chosen(move |which| {
            with(id, |c| {
                c.change_compare(|comparing| comparing.compare_by(which == 1));
            });
        });
        window.on_mode_chosen(move |which| {
            let mode = match which {
                1 => Mode::Mirror,
                2 => Mode::Both,
                _ => Mode::Update,
            };
            with(id, |c| {
                c.change_compare_only(|comparing| comparing.go_by(mode));
            });
        });
        window.on_kind_toggled(move |which| {
            with(id, |c| {
                let kind = c.compare_kind_at(which);
                c.change_compare_only(|comparing| {
                    if let Some(kind) = kind {
                        comparing.show(kind, !comparing.shows().has(kind));
                    }
                });
            });
        });
        window.on_key(move |text, ctrl, shift, alt, meta| {
            let mods = Mods {
                ctrl,
                shift,
                alt,
                meta,
            };
            let key = keys::compare_key(&text, mods, Os::CURRENT);
            if let Some(key) = key {
                with(id, |c| c.compare_key(key));
            }
            key.is_some()
        });
        window.on_answered(move |yes| {
            with(id, |c| {
                c.change_compare(|comparing| comparing.answered(yes));
            });
        });
        window.on_note_seen(move || {
            with(id, |c| c.change_compare_only(Comparing::note_seen));
        });
    }

    /// The rows of `window` and the menu of what is picked.
    fn take_table_input(&self, window: &CompareWindow) {
        let id = self.id;
        window.on_row_pressed(move |line, more, through| {
            with(id, |c| {
                c.change_compare_only(|comparing| {
                    if let Ok(line) = usize::try_from(line) {
                        comparing.click(line, more, through);
                    }
                });
            });
        });
        window.on_fold_toggled(move |line| {
            with(id, |c| {
                c.change_compare_only(|comparing| {
                    if let Ok(line) = usize::try_from(line) {
                        comparing.fold(line);
                    }
                });
            });
        });
        window.on_row_opened(move |line| {
            with(id, |c| {
                c.change_compare(|comparing| {
                    usize::try_from(line).map_or_else(|_| Vec::new(), |line| comparing.open(line))
                });
            });
        });
        window.on_menu_asked(move |line, x, y| {
            with(id, |c| {
                c.change_compare_only(|comparing| {
                    if let Ok(line) = usize::try_from(line) {
                        comparing.press_for_menu(line);
                    }
                });
                if let Some(window) = c.fill_compare_menu() {
                    window.invoke_show_menu(x, y);
                }
            });
        });
        window.on_choice_made(move |which| {
            with(id, |c| c.compare_choice(which));
        });
    }

    /// What becomes of `window`: its place, its size, its end.
    fn follow_compare_window(&self, window: &CompareWindow) {
        let id = self.id;
        window.window().on_close_requested(move || {
            with(id, Controller::close_compare);
            CloseRequestResponse::HideWindow
        });
        let mut held = HeldKeys::default();
        let mut composed = Composed::default();
        window.window().on_winit_window_event(move |window, event| {
            held.before(window, event);
            if composed.before(window, event) {
                return EventResult::PreventDefault;
            }
            match event {
                WinitEvent::Focused(true) => {
                    with(id, Controller::look_at_system_theme);
                }
                WinitEvent::Moved(at) => {
                    let corner = (at.x, at.y);
                    with(id, |c| {
                        if let Some(own) = c.compare.window() {
                            c.viewer_moved(own.window(), &c.compare.kept, corner);
                        }
                    });
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| {
                        if let Some(own) = c.compare.window() {
                            c.viewer_resized(own.window(), &c.compare.kept, size);
                        }
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// The kind of the button `which` of the window.
    fn compare_kind_at(&self, which: i32) -> Option<Kind> {
        let open = self.compare.open.borrow();
        let which = usize::try_from(which).ok()?;
        open.as_ref()?.shown_kinds.get(which).copied()
    }

    /// A key of the window; the line the keys are on shows after it.
    pub(super) fn compare_key(&self, key: CompareKey) {
        let Some(window) = self.compare.window() else {
            return;
        };
        let page = usize::try_from(window.get_page()).unwrap_or(1);
        self.change_compare(|comparing| comparing.key(key, page));
        let moves = matches!(
            key,
            CompareKey::Move(..) | CompareKey::Fold | CompareKey::Unfold
        );
        if moves && window.get_current() >= 0 {
            window.invoke_show_line(window.get_current());
        }
    }

    /// Gives the window the menu of what is picked: only what can be done with some of it. `None` when
    /// nothing can be, now.
    fn fill_compare_menu(&self) -> Option<CompareWindow> {
        let mut open = self.compare.open.borrow_mut();
        let open = open.as_mut()?;
        let comparing = open.comparing.borrow();
        if !comparing.is_still() || !comparing.table()?.has_picked() {
            return None;
        }
        let offers = comparing.offers();
        let key = |key: CompareKey| keys::compare_shortcut(key, Os::CURRENT);
        let mut acts = Vec::new();
        for (can, choice, own_key) in [
            (offers.to_right, Choice::ToRight, CompareKey::ToRight),
            (offers.to_left, Choice::ToLeft, CompareKey::ToLeft),
            (offers.delete, Choice::Delete, CompareKey::Delete),
        ] {
            if can {
                acts.push((MenuAct::Choose(choice), key(own_key)));
            }
        }
        if !acts.is_empty() {
            acts.push((MenuAct::Choose(Choice::Leave), key(CompareKey::Skip)));
            acts.push((MenuAct::Choose(Choice::Planned), String::new()));
        }
        acts.push((MenuAct::Show, key(CompareKey::Show)));
        let choices: Vec<CompareChoice> = acts
            .iter()
            .map(|(act, keys)| CompareChoice {
                title: match act {
                    MenuAct::Choose(choice) => words::compare_menu(*choice),
                    MenuAct::Show => words::compare_menu_show(),
                }
                .into(),
                keys: keys.into(),
            })
            .collect();
        open.window
            .set_choices(ModelRc::new(VecModel::from(choices)));
        open.choices = acts.into_iter().map(|(act, _)| act).collect();
        Some(open.window.clone_strong())
    }

    /// The line `which` of the menu was chosen.
    fn compare_choice(&self, which: i32) {
        let act = {
            let open = self.compare.open.borrow();
            let choices = open.as_ref().map(|open| &open.choices);
            let which = usize::try_from(which).ok();
            choices.and_then(|choices| choices.get(which?).copied())
        };
        match act {
            Some(MenuAct::Choose(choice)) => {
                self.change_compare_only(|comparing| comparing.choose(choice));
            }
            Some(MenuAct::Show) => self.compare_key(CompareKey::Show),
            None => {}
        }
    }

    /// How far the errand `number` of the worker is.
    fn compare_goes_on(&self, number: u64, stage: Stage) {
        if number == self.compare.errand.get() {
            self.change_compare_only(|comparing| comparing.stage(stage));
        }
    }

    /// What came of the errand `number`; `None` when it failed.
    fn compare_told(&self, number: u64, answer: Option<Answer>) {
        if number != self.compare.errand.get() {
            return;
        }
        let is_table = matches!(answer, Some(Answer::Table(_)));
        self.change_compare(|comparing| match answer {
            Some(Answer::Table(table)) => {
                comparing.told(*table);
                Vec::new()
            }
            Some(Answer::Work(work)) => comparing.planned(Some(*work)),
            None => {
                comparing.failed();
                Vec::new()
            }
        });
        if is_table && let Some(window) = self.compare.window() {
            window.invoke_show_top();
        }
    }

    /// A job started: it may be the one the window asked for.
    pub(super) fn compare_started(&self, started: &Started) {
        if let Some(spec) = &started.spec {
            self.change_compare_only(|comparing| comparing.job_started(spec, started.id));
        }
    }

    /// What `event` says of the window's job, but for its end.
    pub(super) fn compare_follows(&self, event: &JobEvent) {
        match event {
            JobEvent::Progress { id, progress } => {
                let part = part_done(progress);
                self.change_compare_only(|comparing| comparing.job_goes_on(*id, part));
            }
            JobEvent::State { id, state } => {
                self.change_compare_only(|comparing| comparing.job_is(*id, *state));
            }
            _ => {}
        }
    }

    /// A job ended.
    pub(super) fn compare_ended(&self, report: &JobReport) {
        self.change_compare(|comparing| comparing.job_ended(report));
    }

    /// Changes the comparison by `change`, which asks nothing of others.
    fn change_compare_only(&self, change: impl FnOnce(&mut Comparing)) {
        self.change_compare(|comparing| {
            change(comparing);
            Vec::new()
        });
    }

    /// Changes the comparison that is open by `change`, carries out what it asks, and shows it.
    fn change_compare(&self, change: impl FnOnce(&mut Comparing) -> Vec<CompareEffect>) {
        let comparing = {
            let open = self.compare.open.borrow();
            let Some(open) = open.as_ref() else {
                return;
            };
            Rc::clone(&open.comparing)
        };
        let effects = change(&mut comparing.borrow_mut());
        for effect in effects {
            match effect {
                CompareEffect::Compare(request) => self.send_compare(Task::Compare(request)),
                CompareEffect::Work { compared, plan } => {
                    self.send_compare(Task::Work { compared, plan });
                }
                CompareEffect::Stop => self.compare.worker.stop(),
                CompareEffect::Submit(asked) => {
                    self.update(|state| state.sync_folders(asked));
                    // It has its number by now, unless it was not to start.
                    comparing.borrow_mut().not_started();
                }
                CompareEffect::Cancel(job) => {
                    self.apply(vec![Effect::Job(JobEffect::Cancel(job))]);
                }
                CompareEffect::Show(places) => {
                    self.update(|state| state.show_compared(places));
                    self.show_main_window();
                }
                CompareEffect::Menu => {
                    self.draw_compare();
                    if let Some(window) = self.fill_compare_menu() {
                        window.invoke_show_menu_of_line(window.get_current());
                    }
                }
                CompareEffect::Close => return self.close_compare(),
            }
        }
        self.draw_compare();
    }

    /// Gives `task` to the worker, in the place of what it does.
    fn send_compare(&self, task: Task) {
        let number = self.compare.errand.get() + 1;
        self.compare.errand.set(number);
        // Without a thread it comes back as failed.
        let _ = self.compare.worker.submit(Errand { number, task });
    }

    /// The window shows what the comparison says.
    fn draw_compare(&self) {
        let mut open = self.compare.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        let comparing = Rc::clone(&open.comparing);
        let comparing = comparing.borrow();
        let window = open.window.clone_strong();
        let folder = |side| {
            let folder = comparing.folder(side);
            (folder_label(folder), location_text(folder))
        };
        let (left, left_place) = folder(Side::Left);
        let (right, right_place) = folder(Side::Right);
        window.set_window_title(words::compare_window_title(&left, &right).into());
        window.set_left_name(left.into());
        window.set_left_place(left_place.into());
        window.set_right_name(right.into());
        window.set_right_place(right_place.into());
        window.set_basis(i32::from(comparing.by_content()));
        window.set_mode(match comparing.mode() {
            Mode::Update => 0,
            Mode::Mirror => 1,
            Mode::Both => 2,
        });
        window.set_mode_says(words::compare_mode_says(comparing.mode()).into());
        open.show_kinds(&comparing);

        let now = comparing.now();
        let table = comparing.table();
        let message = words::compare_message(now, table).unwrap_or_default();
        window.set_message(message.into());
        let stage = match now {
            Now::Comparing(stage) => Some(*stage),
            _ => None,
        };
        window.set_comparing(stage.is_some());
        window.set_stage(stage.map(words::compare_stage).unwrap_or_default().into());
        window.set_stage_part(match stage {
            Some(Stage::Comparing { files, of, .. }) => fraction(files, of),
            _ => -1.0,
        });
        window.set_foot(words::compare_foot(now, comparing.sums()).into());
        window.set_job_part(match now {
            Now::Syncing { done, .. } => *done,
            _ => -1.0,
        });
        window.set_busy(comparing.is_busy());
        window.set_can_stop(comparing.can_stop());
        window.set_can_sync(comparing.can_sync());
        let (keeps, can_keep) = comparing.keeps();
        window.set_keeps(keeps);
        window.set_can_keep(can_keep);
        let note = comparing.note().map(words::compare_note);
        window.set_note(note.unwrap_or_default().into());
        let current = table.and_then(Table::current);
        let current = current.and_then(|line| i32::try_from(line).ok());
        window.set_current(current.unwrap_or(-1));
        open.show_question(comparing.question());
        open.rows.tell();
    }

    /// The window speaks the language of the run.
    pub(super) fn reword_compare(&self) {
        if let Some(window) = self.compare.window() {
            ui_bridge::speak(&window);
            ui_bridge::size_dates(&window);
            {
                let mut open = self.compare.open.borrow_mut();
                if let Some(open) = open.as_mut() {
                    // Everything Rust says is said again.
                    open.shown_kinds.clear();
                    open.asks = None;
                    open.rows.told.set((0, 0, 0));
                }
            }
            self.draw_compare();
        }
    }

    /// The window closes; what it waits for is stopped, but no job.
    pub(super) fn close_compare(&self) {
        let open = self.compare.open.borrow_mut().take();
        self.compare.worker.stop();
        self.compare.errand.set(self.compare.errand.get() + 1);
        if let Some(open) = open {
            let _ = open.window.hide();
            // It may be one of its own callbacks that closes it.
            slint::Timer::single_shot(Duration::ZERO, move || drop(open));
        }
    }
}

impl Open {
    /// The buttons of the kinds there are rows of.
    fn show_kinds(&mut self, comparing: &Comparing) {
        let table = comparing.table();
        let count = |kind| table.map_or(0, |table| table.count(kind));
        let kinds = Kind::ALL.into_iter().filter(|kind| count(*kind) > 0);
        let kinds: Vec<Kind> = kinds.collect();
        let views: Vec<CompareKind> = kinds
            .iter()
            .map(|kind| CompareKind {
                sign: sign_of(*kind),
                name: words::compare_kind(*kind).into(),
                count: grouped(count(*kind)).into(),
                shown: comparing.shows().has(*kind),
            })
            .collect();
        let text: String = views
            .iter()
            .flat_map(|view| [view.name.as_str(), view.count.as_str()])
            .collect();
        self.window.set_kinds_text(text.into());
        if self.shown_kinds == kinds {
            for (at, view) in views.into_iter().enumerate() {
                if self.kinds.row_data(at).as_ref() != Some(&view) {
                    self.kinds.set_row_data(at, view);
                }
            }
        } else {
            self.shown_kinds = kinds;
            self.kinds.set_vec(views);
        }
    }

    /// What is asked over the window, or nothing.
    fn show_question(&mut self, question: Option<&Question>) {
        if self.asks.as_ref() == question {
            return;
        }
        self.asks = question.copied();
        if let Some(question) = question {
            self.asked = self.asked.wrapping_add(1);
            let (title, lines) = words::compare_question(question, Os::CURRENT);
            self.window.set_question(ConfirmView {
                serial: self.asked,
                title: title.into(),
                message: lines.join("\n").into(),
                ok_text: words::compare_sync().into(),
                danger: question.is_grave(),
                ..ConfirmView::default()
            });
        }
        self.window.set_asks(question.is_some());
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    use rf_jobs::{JobId, Outcome, Progress, Totals};
    use slint::SharedString;
    use slint::platform::{Key, WindowEvent};
    use tempfile::TempDir;

    use super::super::testkit::Bench;
    use super::*;
    use crate::settings::WindowPlace;
    use crate::state::{LEFT, RIGHT};

    /// A main window over the folders `left` and `right` of a temporary one, with files that each hold
    /// their name.
    fn bench(left: &[&str], right: &[&str]) -> (Bench, TempDir) {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let sides = ["left", "right"].map(|name| dir.path().join(name));
        for (side, names) in sides.iter().zip([left, right]) {
            fs::create_dir(side).expect("a folder");
            for name in names {
                write(side, name);
            }
        }
        let bench = Bench::new(dir.path(), &sides[0], &sides[1], &[], (1280.0, 800.0));
        (bench, dir)
    }

    fn write(folder: &Path, name: &str) {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        fs::write(path, name).expect("a file");
    }

    /// The worker's next answer is told.
    fn hears(bench: &Bench) {
        let told = bench
            .controller()
            .compare
            .heard
            .recv_timeout(Duration::from_secs(20));
        let (number, answer) = told.expect("the worker goes on");
        bench.controller().compare_told(number, answer);
        slint::platform::update_timers_and_animations();
    }

    /// The window over the two panes, with the folders compared.
    fn opened(bench: &Bench) -> CompareWindow {
        bench.controller().command("compare-folders");
        slint::platform::update_timers_and_animations();
        let window = bench.controller().compare.window().expect("the window");
        assert!(window.get_comparing() && window.get_busy() && window.get_can_stop());
        hears(bench);
        assert!(!window.get_comparing());
        window
    }

    fn press(window: &CompareWindow, key: impl Into<SharedString>) {
        let text = key.into();
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    fn rows(window: &CompareWindow) -> Vec<CompareRow> {
        window.get_rows().iter().collect()
    }

    /// The names of the rows, with what is to be done with each.
    fn acts(window: &CompareWindow) -> Vec<String> {
        let rows = rows(window);
        rows.iter()
            .map(|row| format!("{}: {}", row.name, row.act))
            .collect()
    }

    /// The job that the window waits for.
    fn running(bench: &Bench) -> JobId {
        let open = bench.controller().compare.open.borrow();
        let comparing = open.as_ref().expect("the window").comparing.borrow();
        match comparing.now() {
            Now::Syncing { job: Some(id), .. } => *id,
            now => panic!("no job: {now:?}"),
        }
    }

    /// The job of the window ended, as the engine tells of it once it did.
    fn job_ends(bench: &Bench) {
        let controller = bench.controller();
        let until = Instant::now() + Duration::from_secs(20);
        while controller.jobs.engine().undo_history().is_empty() {
            assert!(Instant::now() < until, "the job goes on");
            std::thread::sleep(Duration::from_millis(5));
        }
        let id = running(bench);
        let [left, right] = controller.compare.folders().expect("the folders");
        let spec = rf_jobs::JobSpec::Sync(Box::new(rf_jobs::SyncSpec {
            left,
            right,
            work: Work::default(),
            trash: [false; 2],
            errors: rf_jobs::ErrorPolicy::Continue,
            verify: rf_jobs::Verify::No,
        }));
        let mut report = JobReport::new(id, &spec);
        report.outcome = Outcome::Completed;
        controller.job_event(JobEvent::Finished {
            id,
            report: Arc::new(report),
        });
        slint::platform::update_timers_and_animations();
    }

    #[test]
    fn the_folders_of_the_panes_are_compared_and_made_alike() {
        let (bench, dir) = bench(&["both", "in/new", "longer"], &["both", "in/x", "z"]);
        // The two that both have are of one time.
        let when = std::time::SystemTime::now();
        for side in ["left", "right"] {
            let file = fs::File::options()
                .write(true)
                .open(dir.path().join(side).join("both"));
            file.expect("the file")
                .set_modified(when)
                .expect("its time");
        }
        let window = opened(&bench);
        assert!(window.window().is_visible());
        assert_eq!(
            (window.get_left_name(), window.get_right_name()),
            ("left".into(), "right".into())
        );
        assert!(window.get_window_title().starts_with("left ↔ right"));
        assert_eq!(
            acts(&window),
            [
                "in: ",
                "new: 오른쪽으로 복사",
                "x: 그대로 두기",
                "longer: 오른쪽으로 복사",
                "z: 그대로 두기",
            ]
        );
        let longer = &rows(&window)[3];
        assert_eq!(
            (longer.left_size.as_str(), longer.right_size.as_str()),
            ("6 바이트", "")
        );
        assert!(!longer.left_time.is_empty() && longer.right_time.is_empty());
        assert_eq!(longer.spoken, "왼쪽에만, 오른쪽으로 복사");
        assert_eq!(
            (longer.icon.as_str(), rows(&window)[0].icon.as_str()),
            ("file", "folder")
        );
        assert_eq!(window.get_foot(), "오른쪽으로 2개 (12 바이트)");
        let kinds: Vec<(String, String, bool)> = window
            .get_kinds()
            .iter()
            .map(|kind| (kind.name.into(), kind.count.into(), kind.shown))
            .collect();
        assert_eq!(
            kinds,
            [
                ("왼쪽에만", "2", true),
                ("오른쪽에만", "2", true),
                ("같음", "1", false)
            ]
            .map(|(name, count, shown)| (name.to_owned(), count.to_owned(), shown))
        );

        window.invoke_act(CompareAct::Sync);
        assert!(window.get_busy() && !window.get_can_sync());
        assert_eq!(window.get_foot(), "할 일을 모으는 중…");
        hears(&bench);
        assert_eq!(window.get_foot(), "동기화하는 중… 0%");
        assert!(window.get_can_stop());
        let id = running(&bench);
        let total = Totals {
            files: 2,
            dirs: 0,
            bytes: 12,
        };
        let done = Totals {
            files: 1,
            dirs: 0,
            bytes: 3,
        };
        let progress = Progress {
            done,
            total,
            ..Progress::default()
        };
        bench
            .controller()
            .job_event(JobEvent::Progress { id, progress });
        assert_eq!(window.get_foot(), "동기화하는 중… 25%");
        job_ends(&bench);
        for name in ["in/new", "longer"] {
            assert!(dir.path().join("right").join(name).exists(), "{name}");
        }
        // They are compared again.
        assert_eq!(window.get_note(), "동기화를 마쳤습니다");
        hears(&bench);
        assert_eq!(acts(&window), ["in: ", "x: 그대로 두기", "z: 그대로 두기"]);
        assert_eq!(window.get_foot(), "할 일이 없습니다");
        assert!(!window.get_can_sync());
    }

    #[test]
    fn the_keys_and_the_buttons_choose_what_is_done() {
        let (bench, _dir) = bench(&["a", "b"], &["c"]);
        let window = opened(&bench);
        window.invoke_kind_toggled(0);
        assert_eq!(acts(&window), ["c: 그대로 두기"]);
        window.invoke_kind_toggled(0);
        window.invoke_mode_chosen(1);
        assert_eq!(window.get_mode(), 1);
        assert_eq!(
            acts(&window),
            ["a: 오른쪽으로 복사", "b: 오른쪽으로 복사", "c: 삭제"]
        );
        window.show().expect("the window shows");
        press(&window, Key::DownArrow);
        press(&window, Key::DownArrow);
        assert_eq!(window.get_current(), 1);
        press(&window, Key::Space);
        let row = &rows(&window)[1];
        assert!(row.picked && row.by_hand && row.act == "그대로 두기");
        // The menu has what can be done with it, and shows the keys.
        window.invoke_menu_asked(2, 20.0, 20.0);
        let titles: Vec<String> = window
            .get_choices()
            .iter()
            .map(|choice| choice.title.into())
            .collect();
        assert_eq!(
            titles,
            [
                "왼쪽으로 복사",
                "삭제",
                "그대로 두기",
                "방식대로 하기",
                "패널에서 보기"
            ]
        );
        window.invoke_choice_made(0);
        assert_eq!(acts(&window)[2], "c: 왼쪽으로 복사");
        window.invoke_choice_made(3);
        assert_eq!(acts(&window)[2], "c: 삭제");
        // What is deleted is asked about first.
        window.invoke_act(CompareAct::Sync);
        slint::platform::update_timers_and_animations();
        assert!(window.get_asks());
        let asked = window.get_question();
        assert_eq!(asked.title, "동기화하면서 1개를 삭제할까요?");
        assert_eq!(asked.ok_text, "동기화");
        press(&window, Key::Escape);
        assert!(!window.get_asks() && window.get_can_sync());

        window.invoke_basis_chosen(1);
        assert_eq!((window.get_basis(), window.get_comparing()), (1, true));
        window.invoke_act(CompareAct::Stop);
        assert_eq!(window.get_message(), "비교를 중지했습니다");
        assert_eq!(rows(&window), []);
        window.invoke_act(CompareAct::Swap);
        while window.get_comparing() {
            hears(&bench);
        }
        assert_eq!(window.get_left_name(), "right");
        press(&window, Key::Escape);
        assert!(bench.controller().compare.window().is_none());
    }

    #[test]
    fn an_item_shows_in_the_panes_and_other_folders_take_the_window() {
        let (bench, dir) = bench(&["in/new", "one/x"], &["in/old", "two/x"]);
        let window = opened(&bench);
        window.invoke_row_pressed(1, false, false);
        window.invoke_row_opened(1);
        let at = |side: usize| {
            let state = bench.controller().state.borrow();
            state
                .as_ref()
                .map(|state| state.panes()[side].active_tab().location().clone())
        };
        let path = |way: &str| VPath::local(dir.path().join(way)).ok();
        assert_eq!((at(LEFT), at(RIGHT)), (path("left/in"), path("right")));
        // The window goes on with the folders that the panes show then.
        bench.controller().command("compare-folders");
        assert_eq!(
            (window.get_left_name(), window.get_right_name()),
            ("in".into(), "right".into())
        );
        assert!(window.get_comparing());
        while window.get_comparing() {
            hears(&bench);
        }
        assert_eq!(rows(&window).len(), 3);
    }

    #[test]
    fn the_window_goes_with_the_disk_of_its_folders_and_with_the_main_window() {
        let (bench, dir) = bench(&["a"], &["b"]);
        let controller = bench.controller();
        let window = opened(&bench);
        let folders = controller.compare.folders().expect("the folders");
        assert_eq!(
            Some(&folders[1]),
            VPath::local(dir.path().join("right")).ok().as_ref()
        );
        // Its place and its size are kept.
        let size = slint::PhysicalSize::new(900, 640);
        window.window().set_size(size);
        controller.viewer_moved(window.window(), &controller.compare.kept, (30, 40));
        controller.viewer_resized(
            window.window(),
            &controller.compare.kept,
            slint::LogicalSize::new(900.0, 640.0),
        );
        let kept = controller.snapshot().expect("the settings").0;
        let wanted = WindowPlace::new(Some((30, 40)), (900, 640));
        assert_eq!(kept.compare_window, Some(wanted));
        controller.hide_window();
        assert!(controller.compare.window().is_none());
        assert!(!window.window().is_visible());
        // What the worker tells then is told to nobody.
        controller.compare_told(controller.compare.errand.get(), None);
    }

    #[test]
    fn a_folder_that_is_not_there_is_said() {
        let (bench, dir) = bench(&["a"], &[]);
        fs::remove_dir(dir.path().join("right")).expect("removed");
        let window = opened(&bench);
        assert_eq!(
            window.get_message(),
            "오른쪽 폴더를 읽지 못했습니다: 찾을 수 없습니다"
        );
        assert!(!window.get_can_sync() && !window.get_busy());
    }
}
