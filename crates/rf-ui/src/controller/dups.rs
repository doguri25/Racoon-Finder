//! The window that finds duplicate files (DUP-01 to DUP-03, [`DupsWindow`]): the controller of a main
//! window keeps one, and opens it with the folders to look in
//! ([`Effect::FindDups`](crate::state::Effect::FindDups)).
//!
//! What it does is [`Duplicates`]'s to say. Every key, button and answer of the worker goes through
//! [`Controller::change_dups`], which carries out what it asks, and shows it. The worker looks for the
//! duplicates and puts together what the job is to do; the job is one of the main window's. The preview has
//! a worker of its own, as that of the main window goes on showing what is chosen there.
//!
//! The window closes with its main window, as the viewers do ([`super::text`]). A job it started goes on.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use jiff::tz::TimeZone;
use rf_core::{Entry, EntryKind, Os, VPath};
use rf_jobs::{DedupeAct, JobEvent, JobReport};
use rf_platform::trash::trash_supported;
use rf_platform::{system_folders, trash_folders};
use rf_sync::dups::{Ask, By, File, Keep, Refused, Stage};
use rf_vfs::{CancelToken, Vfs};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor as _};
use slint::{
    CloseRequestResponse, ComponentHandle as _, Model, ModelNotify, ModelRc, ModelTracker,
    SharedString, VecModel,
};

use super::composed::Composed;
use super::held_keys::HeldKeys;
use super::newest::{Job, Newest, Outcome};
use super::persist::{WindowKept, density_number, theme_number};
use super::previewer::Previewer;
use super::{Controller, post, with};
use crate::dups::{
    Act, Asked, Chosen, Duplicates, DupsEffect, LEAST, Line, Now, Question, Table, Terms,
};
use crate::format::{
    file_icon, folder_label, format_size, format_time_in, location_text, short_path,
};
use crate::jobs::{JobEffect, Started, fraction, part_done};
use crate::keys::{self, DupsKey, Mods};
use crate::preview::{PREVIEW_DELAY, Previewed, make_preview};
use crate::state::{AppState, Effect};
use crate::ui_bridge::{self, PreviewModels};
use crate::windows::WindowId;
use crate::words::DupsLine;
use crate::{ConfirmView, DupsAct, DupsChoice, DupsMenu, DupsRow, DupsWindow, words};

/// The search of a main window: its window while it is open, and what outlasts that.
pub(super) struct DupsPlace {
    open: RefCell<Option<Open>>,
    worker: Newest<Errand, (u64, Answer)>,
    /// The number of the errand the worker has last: what comes of another is not looked at.
    errand: Cell<u64>,
    previewer: Previewer,
    /// Where the window was, which every window shares: the settings keep one place.
    pub(super) kept: Rc<RefCell<WindowKept>>,
    /// What the workers tell: the tests have no event loop that would bring it, and take it here.
    #[cfg(test)]
    heard: std::sync::mpsc::Receiver<(u64, Option<Answer>)>,
    #[cfg(test)]
    made: std::sync::mpsc::Receiver<Previewed>,
}

struct Open {
    window: DupsWindow,
    dups: Rc<RefCell<Duplicates>>,
    rows: Rc<Rows>,
    folders: Rc<VecModel<SharedString>>,
    preview: PreviewModels,
    /// What each line of the menu that is open does.
    choices: Vec<Choice>,
    /// The number of the question, another for each.
    asked: i32,
    asks: Option<Question>,
}

/// What a line of a menu of the window does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Choice {
    Add(VPath),
    Least(u64),
    Keep(Keep),
    /// Only what is in a folder stays. It was `asked` for by a path that may be a link; `real` is where its
    /// files are.
    KeepIn {
        asked: VPath,
        real: VPath,
    },
    KeepAll,
    Move(VPath),
    Key(DupsKey),
    KeepAlone,
}

/// Something for the worker.
struct Errand {
    number: u64,
    task: Task,
}

enum Task {
    Find(Terms),
    Gather { chosen: Box<Chosen>, act: Act },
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
    Asked(Asked),
}

/// The lines of the table as the window asks for them.
struct Rows {
    dups: Rc<RefCell<Duplicates>>,
    zone: TimeZone,
    /// How the table looked when the window was last told of it.
    told: Cell<(u64, u64, u64)>,
    notify: ModelNotify,
}

impl Rows {
    /// Tells the window what is new. Nothing may be changing the table meanwhile: the window reads it at
    /// once.
    fn tell(&self) {
        let now = self.dups.borrow().looks();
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
    type Data = DupsRow;

    fn row_count(&self) -> usize {
        self.dups.borrow().table().map_or(0, Table::len)
    }

    fn row_data(&self, line: usize) -> Option<DupsRow> {
        let dups = self.dups.borrow();
        let table = dups.table()?;
        Some(match table.line(line)? {
            Line::Head(head) => DupsRow {
                head: true,
                name: words::dups_head(&head, table.by()).into(),
                spoken: words::dups_head_going(&head).into(),
                going: if head.going > 0 { 2 } else { 0 },
                ..DupsRow::default()
            },
            Line::File { file, going } => file_view(file, going, &self.zone),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// `file`, which is to go or not, as the window shows it, with its date in `zone`.
fn file_view(file: &File, going: bool, zone: &TimeZone) -> DupsRow {
    let name = file.path.file_name().unwrap_or_default();
    let place = file.path.parent().as_ref().map(location_text);
    let place = place.unwrap_or_default();
    let time = file.modified.map(|at| format_time_in(at, zone));
    let time = time.unwrap_or_default();
    let size = format_size(file.size);
    let names = match file.other_names {
        0 => String::new(),
        names => words::dups_other_names(names),
    };
    let spoken: Vec<&str> = [&names, &place, &time, &size]
        .into_iter()
        .map(String::as_str)
        .filter(|said| !said.is_empty())
        .collect();
    DupsRow {
        head: false,
        icon: file_icon(&Entry::new(name, EntryKind::File)).into(),
        going: i32::from(going),
        spoken: spoken.join(", ").into(),
        name: name.to_string_lossy().as_ref().into(),
        names: names.into(),
        place: place.into(),
        time: time.into(),
        size: size.into(),
    }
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
        Task::Find(terms) => {
            let Terms {
                folders,
                by,
                least,
                everything,
            } = terms;
            let ask = Ask {
                folders,
                by,
                least,
                never: trash_folders(),
                system: system_folders(),
                everything,
            };
            let found = rf_sync::dups::find(&ask, vfs, cancel, &|stage| tell(number, stage));
            let table = found.map(|found| Table::new(found, by, &trash_supported));
            Answer::Table(Box::new(table))
        }
        Task::Gather { chosen, act } => Answer::Asked(match act {
            Act::Trash => chosen.thin(DedupeAct::Trash),
            Act::Link => chosen.thin(DedupeAct::Link),
            Act::Move(to) => chosen.moves(&to),
        }),
    };
    (!cancel.is_cancelled()).then_some((number, answer))
}

impl DupsPlace {
    /// The search of the window `id`, closed; it reads folders as `vfs` does, and opens where `kept` says.
    pub(super) fn new(id: WindowId, vfs: Vfs, kept: Rc<RefCell<WindowKept>>) -> DupsPlace {
        #[cfg(test)]
        let (tell, heard) = std::sync::mpsc::channel();
        #[cfg(test)]
        let (show, made) = std::sync::mpsc::channel();
        let files = vfs.clone();
        let work = move |errand: Errand, cancel: &CancelToken| {
            do_errand(errand, &vfs, cancel, |number, stage| {
                post(id, move |c| c.dups_go_on(number, stage));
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
            post(id, move |c| c.dups_told(number, answer));
        };
        DupsPlace {
            open: RefCell::new(None),
            worker: Newest::new("rf-ui-dups", Duration::ZERO, work, deliver),
            errand: Cell::new(0),
            previewer: Previewer::new(
                PREVIEW_DELAY,
                move |request, cancel| make_preview(request, &files, cancel),
                move |previewed| {
                    #[cfg(test)]
                    let _ = show.send(previewed);
                    #[cfg(not(test))]
                    post(id, move |c| c.dup_previewed(previewed));
                },
            ),
            kept,
            #[cfg(test)]
            heard,
            #[cfg(test)]
            made,
        }
    }

    /// The window, while it is open.
    pub(super) fn window(&self) -> Option<DupsWindow> {
        let open = self.open.borrow();
        open.as_ref().map(|open| open.window.clone_strong())
    }

    /// The folders that are looked in, while the window is open.
    pub(super) fn folders(&self) -> Vec<VPath> {
        let open = self.open.borrow();
        let folders = open.as_ref().map(|open| {
            let dups = open.dups.borrow();
            dups.terms().folders.clone()
        });
        folders.unwrap_or_default()
    }
}

impl Controller {
    /// The window that finds duplicates in `folders`, in front. One that is open looks in them too.
    pub(super) fn show_dups(&self, folders: Vec<VPath>) {
        if let Some(window) = self.dups.window() {
            self.change_dups_only(|dups| dups.add(folders));
            window.window().set_minimized(false);
            window.window().with_winit_window(|winit| {
                winit.set_minimized(false);
                winit.focus_window();
            });
            return;
        }
        let Ok(window) = self.new_dups_window() else {
            self.notice(words::dups_window_failed());
            return;
        };
        let dups = Rc::new(RefCell::new(Duplicates::new(folders)));
        let rows = Rc::new(Rows {
            dups: Rc::clone(&dups),
            zone: self.tz.borrow().clone(),
            told: Cell::default(),
            notify: ModelNotify::default(),
        });
        let folders = Rc::new(VecModel::default());
        window.set_rows(ModelRc::from(Rc::clone(&rows)));
        window.set_folders(ModelRc::from(Rc::clone(&folders)));
        *self.dups.open.borrow_mut() = Some(Open {
            preview: PreviewModels::of(&window),
            window: window.clone_strong(),
            dups,
            rows,
            folders,
            choices: Vec::new(),
            asked: 0,
            asks: None,
        });
        self.draw_dups();
        if window.show().is_err() {
            self.close_dups();
            self.notice(words::dups_window_failed());
        }
    }

    /// Makes the window, as the viewers' are made.
    fn new_dups_window(&self) -> Result<DupsWindow, slint::PlatformError> {
        let window = ui_bridge::new_dups_window()?;
        ui_bridge::follow_theme(&window);
        let look = self.look.get();
        window.set_theme_choice(theme_number(look.theme));
        window.set_density(density_number(look.density));
        window.set_font_scale(i32::from(look.font_scale.percent()));
        window.invoke_show_theme();
        window.set_keys(ui_bridge::dups_keys(Os::CURRENT));
        self.take_dups_input(&window);
        self.take_dups_table_input(&window);
        self.follow_dups_window(&window);
        self.place_viewer(window.window(), &self.dups.kept);
        Ok(window)
    }

    /// The keys and the buttons of `window` are the search's.
    fn take_dups_input(&self, window: &DupsWindow) {
        let id = self.id;
        window.on_act(move |act| {
            with(id, |c| {
                c.change_dups(|dups| match act {
                    DupsAct::Everything => {
                        dups.look_everywhere(!dups.terms().everything);
                        Vec::new()
                    }
                    DupsAct::Find => dups.find(),
                    DupsAct::Stop => dups.stop(),
                    DupsAct::Link => {
                        dups.ask(Act::Link);
                        Vec::new()
                    }
                    DupsAct::Trash => {
                        dups.ask(Act::Trash);
                        Vec::new()
                    }
                });
            });
        });
        window.on_by_chosen(move |which| {
            let by = match which {
                1 => By::NameAndSize,
                2 => By::Name,
                _ => By::Content,
            };
            with(id, |c| c.change_dups_only(|dups| dups.find_by(by)));
        });
        window.on_folder_removed(move |which| {
            with(id, |c| {
                c.change_dups_only(|dups| {
                    if let Ok(which) = usize::try_from(which) {
                        dups.remove(which);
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
            let key = keys::dups_key(&text, mods, Os::CURRENT);
            if let Some(key) = key {
                with(id, |c| c.dups_key(key));
            }
            key.is_some()
        });
        window.on_answered(move |yes| {
            with(id, |c| c.change_dups(|dups| dups.answered(yes)));
        });
        window.on_note_seen(move || {
            with(id, |c| c.change_dups_only(Duplicates::note_seen));
        });
        window.on_room_changed(move || {
            with(id, |c| c.change_dups_only(|_| ()));
        });
    }

    /// The rows of `window` and its menus.
    fn take_dups_table_input(&self, window: &DupsWindow) {
        let id = self.id;
        window.on_row_pressed(move |line, box_too| {
            with(id, |c| {
                c.change_dups_only(|dups| {
                    if let Ok(line) = usize::try_from(line) {
                        dups.press(line, box_too);
                    }
                });
            });
        });
        window.on_row_opened(move |line| {
            with(id, |c| {
                c.change_dups(|dups| {
                    if let Ok(line) = usize::try_from(line) {
                        dups.press(line, false);
                    }
                    dups.show()
                });
            });
        });
        window.on_menu_asked(move |menu, line, x, y| {
            with(id, |c| {
                if let Ok(line) = usize::try_from(line) {
                    c.change_dups_only(|dups| dups.press(line, false));
                }
                if let Some(window) = c.fill_dups_menu(menu) {
                    window.invoke_show_menu(x, y);
                }
            });
        });
        window.on_choice_made(move |which| {
            with(id, |c| c.dups_choice(which));
        });
    }

    /// What becomes of `window`: its place, its size, its end.
    fn follow_dups_window(&self, window: &DupsWindow) {
        let id = self.id;
        window.window().on_close_requested(move || {
            with(id, Controller::close_dups);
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
                        if let Some(own) = c.dups.window() {
                            c.viewer_moved(own.window(), &c.dups.kept, corner);
                        }
                    });
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| {
                        if let Some(own) = c.dups.window() {
                            c.viewer_resized(own.window(), &c.dups.kept, size);
                        }
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// A key of the window; the line the keys are on shows after it.
    fn dups_key(&self, key: DupsKey) {
        let Some(window) = self.dups.window() else {
            return;
        };
        let page = usize::try_from(window.get_page()).unwrap_or(1);
        self.change_dups(|dups| dups.key(key, page));
        if matches!(key, DupsKey::Move(_)) && window.get_current() >= 0 {
            window.invoke_show_line(window.get_current());
        }
    }

    /// Gives the window the lines of `menu`. `None` when there are none, now.
    fn fill_dups_menu(&self, menu: DupsMenu) -> Option<DupsWindow> {
        let at_hand = match menu {
            DupsMenu::Add | DupsMenu::Move => {
                let state = self.state.borrow();
                state.as_ref()?.folders_at_hand()
            }
            _ => Vec::new(),
        };
        let mut open = self.dups.open.borrow_mut();
        let open = open.as_mut()?;
        let dups = open.dups.borrow();
        let choices = match menu {
            DupsMenu::Line => line_choices(&dups),
            DupsMenu::Pick => pick_choices(&dups),
            _ if !dups.can_change() => Vec::new(),
            DupsMenu::Add => {
                let new = |folder: &VPath| !dups.terms().folders.contains(folder);
                at_hand.into_iter().filter(new).map(Choice::Add).collect()
            }
            DupsMenu::Least => LEAST.into_iter().map(Choice::Least).collect(),
            DupsMenu::Move => at_hand.into_iter().map(Choice::Move).collect(),
        };
        if choices.is_empty() {
            return None;
        }
        let views: Vec<DupsChoice> = choices
            .iter()
            .map(|choice| choice_view(choice, &dups))
            .collect();
        open.window.set_choices(ModelRc::new(VecModel::from(views)));
        open.choices = choices;
        Some(open.window.clone_strong())
    }

    /// The line `which` of the menu was chosen.
    fn dups_choice(&self, which: i32) {
        let choice = {
            let open = self.dups.open.borrow();
            let choices = open.as_ref().map(|open| &open.choices);
            let which = usize::try_from(which).ok();
            choices.and_then(|choices| choices.get(which?).cloned())
        };
        let Some(choice) = choice else {
            return;
        };
        if let Choice::Key(key) = choice {
            return self.dups_key(key);
        }
        self.change_dups_only(|dups| match choice {
            Choice::Add(folder) => dups.add(vec![folder]),
            Choice::Least(least) => dups.leave_out_below(least),
            Choice::Keep(keep) => dups.keep(&keep),
            Choice::KeepIn { real, .. } => dups.keep(&Keep::In(real)),
            Choice::KeepAll => dups.keep_all(),
            Choice::Move(to) => dups.ask(Act::Move(to)),
            Choice::KeepAlone => dups.keep_alone(),
            Choice::Key(_) => {}
        });
    }

    /// How far the errand `number` of the worker is.
    fn dups_go_on(&self, number: u64, stage: Stage) {
        if number == self.dups.errand.get() {
            self.change_dups_only(|dups| dups.stage(stage));
        }
    }

    /// What came of the errand `number`; `None` when it failed.
    fn dups_told(&self, number: u64, answer: Option<Answer>) {
        if number != self.dups.errand.get() {
            return;
        }
        let is_table = matches!(answer, Some(Answer::Table(_)));
        self.change_dups(|dups| match answer {
            Some(Answer::Table(table)) => {
                dups.told(*table);
                Vec::new()
            }
            Some(Answer::Asked(asked)) => dups.gathered(Some(asked)),
            None => {
                dups.failed();
                Vec::new()
            }
        });
        if is_table && let Some(window) = self.dups.window() {
            window.invoke_show_top();
            if window.get_can_pick() {
                window.invoke_focus_table();
            }
        }
    }

    /// The previews' worker made what the preview shows.
    fn dup_previewed(&self, previewed: Previewed) {
        self.change_dups(|dups| dups.previewed(previewed));
    }

    /// A job started: it may be the one the window asked for.
    pub(super) fn dups_started(&self, started: &Started) {
        if let Some(spec) = &started.spec {
            self.change_dups_only(|dups| dups.job_started(spec, started.id));
        }
    }

    /// What `event` says of the window's job, but for its end.
    pub(super) fn dups_follow(&self, event: &JobEvent) {
        match event {
            JobEvent::Progress { id, progress } => {
                let part = part_done(progress);
                self.change_dups_only(|dups| dups.job_goes_on(*id, part));
            }
            JobEvent::State { id, state } => {
                self.change_dups_only(|dups| dups.job_is(*id, *state));
            }
            _ => {}
        }
    }

    /// A job ended.
    pub(super) fn dups_job_ended(&self, report: &JobReport) {
        let mut moved = false;
        self.change_dups_only(|dups| {
            let looks = |dups: &Duplicates| dups.table().map(Table::looks);
            let before = looks(dups);
            dups.job_ended(report);
            moved = looks(dups) != before;
        });
        // The lines before that of the keys may be gone, and it with them out of sight.
        if moved
            && let Some(window) = self.dups.window()
            && window.get_current() >= 0
        {
            window.invoke_show_line(window.get_current());
        }
    }

    /// Changes the search by `change`, which asks nothing of others.
    fn change_dups_only(&self, change: impl FnOnce(&mut Duplicates)) {
        self.change_dups(|dups| {
            change(dups);
            Vec::new()
        });
    }

    /// Changes the search that is open by `change`, carries out what it asks, and shows it.
    fn change_dups(&self, change: impl FnOnce(&mut Duplicates) -> Vec<DupsEffect>) {
        let (dups, roomy) = {
            let open = self.dups.open.borrow();
            let Some(open) = open.as_ref() else {
                return;
            };
            (Rc::clone(&open.dups), open.window.get_roomy())
        };
        let mut effects = change(&mut dups.borrow_mut());
        {
            let mut dups = dups.borrow_mut();
            dups.has_room(roomy);
            effects.extend(dups.follow_preview());
        }
        for effect in effects {
            match effect {
                DupsEffect::Find(terms) => self.send_dups(Task::Find(terms)),
                DupsEffect::Gather { chosen, act } => {
                    self.send_dups(Task::Gather { chosen, act });
                }
                DupsEffect::Stop => self.dups.worker.stop(),
                DupsEffect::Submit(asked) => {
                    self.update(|state| state.thin_dups(asked));
                    // It has its number by now, unless it was not to start.
                    dups.borrow_mut().not_started();
                }
                DupsEffect::Cancel(job) => {
                    self.apply(vec![Effect::Job(JobEffect::Cancel(job))]);
                }
                DupsEffect::Preview(request) => {
                    // Without a thread it comes back as one that cannot be shown.
                    let _ = self.dups.previewer.preview(request);
                }
                DupsEffect::StopPreview => self.dups.previewer.stop(),
                DupsEffect::Show(path) => {
                    self.update(|state| state.show_dup(&path));
                    self.show_main_window();
                }
                DupsEffect::Menu => {
                    self.draw_dups();
                    if let Some(window) = self.dups.window() {
                        window.invoke_ask_menu_of_line(window.get_current());
                    }
                }
                DupsEffect::Close => return self.close_dups(),
            }
        }
        self.draw_dups();
    }

    /// Gives `task` to the worker, in the place of what it does.
    fn send_dups(&self, task: Task) {
        let number = self.dups.errand.get() + 1;
        self.dups.errand.set(number);
        // Without a thread it comes back as failed.
        let _ = self.dups.worker.submit(Errand { number, task });
    }

    /// The window shows what the search says.
    fn draw_dups(&self) {
        let show_extensions = {
            let state = self.state.borrow();
            state.as_ref().is_none_or(AppState::show_extensions)
        };
        let mut open = self.dups.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        let dups = Rc::clone(&open.dups);
        let dups = dups.borrow();
        open.show_terms(&dups);
        open.show_progress(&dups);
        let window = &open.window;
        window.set_can_change(dups.can_change());
        window.set_can_find(dups.can_find());
        let table = dups.table();
        window.set_can_pick(dups.can_change() && table.is_some_and(|table| !table.is_empty()));
        window.set_can_act(dups.can_act());
        window.set_can_link(dups.can_link());
        let note = dups.note().map(words::dups_note);
        window.set_note(note.unwrap_or_default().into());
        let current = table.and_then(Table::current);
        let current = current.and_then(|line| i32::try_from(line).ok());
        window.set_current(current.unwrap_or(-1));
        let zone = self.tz.borrow();
        let preview = open.preview.view(dups.preview(), show_extensions, &zone);
        window.set_preview(preview);
        open.show_question(dups.question());
        open.rows.tell();
    }

    /// The window speaks the language of the run.
    pub(super) fn reword_dups(&self) {
        if let Some(window) = self.dups.window() {
            ui_bridge::speak(&window);
            window.set_date_width(ui_bridge::date_width());
            if let Some(open) = self.dups.open.borrow_mut().as_mut() {
                // Everything Rust says is said again.
                open.asks = None;
                open.rows.told.set((0, 0, 0));
            }
            self.draw_dups();
        }
    }

    /// The window closes; what it waits for is stopped, but no job.
    pub(super) fn close_dups(&self) {
        let open = self.dups.open.borrow_mut().take();
        self.dups.worker.stop();
        self.dups.previewer.stop();
        self.dups.errand.set(self.dups.errand.get() + 1);
        if let Some(open) = open {
            let _ = open.window.hide();
            // It may be one of its own callbacks that closes it.
            slint::Timer::single_shot(Duration::ZERO, move || drop(open));
        }
    }
}

/// What can be done with the line the keys are on.
fn line_choices(dups: &Duplicates) -> Vec<Choice> {
    let line = dups.table().and_then(|table| table.line(table.current()?));
    let mut choices = Vec::new();
    if dups.can_change() && line.is_some() {
        choices.push(Choice::Key(DupsKey::Toggle));
        if matches!(line, Some(Line::File { .. })) {
            choices.push(Choice::KeepAlone);
        }
    }
    if line.is_some() {
        choices.push(Choice::Key(DupsKey::Show));
    }
    choices
}

/// The rules by which files are chosen.
fn pick_choices(dups: &Duplicates) -> Vec<Choice> {
    if !dups.can_change() || dups.table().is_none_or(Table::is_empty) {
        return Vec::new();
    }
    let mut choices = vec![
        Choice::Keep(Keep::Oldest),
        Choice::Keep(Keep::Newest),
        Choice::Keep(Keep::ShortestPath),
    ];
    let folders = dups.found_in();
    // One folder alone holds them all.
    if folders.len() > 1 {
        let within = folders.into_iter();
        choices.extend(within.map(|(asked, real)| Choice::KeepIn {
            asked: asked.clone(),
            real: real.clone(),
        }));
    }
    choices.push(Choice::KeepAll);
    choices
}

/// The line of `choice` in a menu.
fn choice_view(choice: &Choice, dups: &Duplicates) -> DupsChoice {
    /// The letters of a folder's place there is room for.
    const PLACE: usize = 28;
    let said = |line| words::dups_line(line).to_owned();
    // Two folders may have one name.
    let place = |folder: &VPath| {
        let above = folder.parent().as_ref().map(location_text);
        short_path(&above.unwrap_or_default(), PLACE)
    };
    let (title, keys) = match choice {
        Choice::Add(folder) | Choice::Move(folder) => (folder_label(folder), place(folder)),
        Choice::KeepIn { asked, .. } => (words::dups_keep(&Keep::In(asked.clone())), place(asked)),
        Choice::Least(least) => (words::dups_least(*least), String::new()),
        Choice::Keep(keep) => (words::dups_keep(keep), String::new()),
        Choice::KeepAll => (said(DupsLine::KeepAll), String::new()),
        Choice::KeepAlone => (said(DupsLine::KeepAlone), String::new()),
        Choice::Key(key) => {
            let line = dups.table().and_then(|table| table.line(table.current()?));
            let goes = match line {
                Some(Line::File { going, .. }) => going,
                Some(Line::Head(head)) => head.going > 0,
                None => false,
            };
            let title = match key {
                DupsKey::Show => said(DupsLine::Show),
                _ if goes => said(DupsLine::Let),
                _ => said(DupsLine::Choose),
            };
            (title, keys::dups_shortcut(*key, Os::CURRENT))
        }
    };
    DupsChoice {
        title: title.into(),
        keys: keys.into(),
    }
}

impl Open {
    /// Where is looked and for what.
    fn show_terms(&self, dups: &Duplicates) {
        let window = &self.window;
        let terms = dups.terms();
        window.set_window_title(words::dups_window_title().into());
        let folders: Vec<SharedString> = terms
            .folders
            .iter()
            .map(|folder| location_text(folder).into())
            .collect();
        if !self.folders.iter().eq(folders.iter().cloned()) {
            self.folders.set_vec(folders);
        }
        window.set_by(match terms.by {
            By::Content => 0,
            By::NameAndSize => 1,
            By::Name => 2,
        });
        window.set_least(words::dups_least(terms.least).into());
        window.set_everything(terms.everything);
        window.set_outdated(dups.is_outdated());
    }

    /// How far the search is or the job, and what came of them.
    fn show_progress(&self, dups: &Duplicates) {
        let window = &self.window;
        let now = dups.now();
        let message = words::dups_message(dups).unwrap_or_default();
        window.set_message(message.into());
        let stage = match now {
            Now::Finding(stage) => Some(*stage),
            _ => None,
        };
        window.set_finding(stage.is_some());
        window.set_stage(stage.map(words::dups_stage).unwrap_or_default().into());
        window.set_stage_part(match stage {
            // A large file takes longer than a small one.
            Some(Stage::Comparing {
                bytes, of_bytes, ..
            }) => fraction(bytes, of_bytes),
            _ => -1.0,
        });
        let table = dups.table();
        window.set_foot(words::dups_foot(now, table.map(Table::sums)).into());
        let missed = table.map(|table| &table.dups().missed);
        window.set_missed(missed.map(words::dups_missed).unwrap_or_default().into());
        let some = missed.map(|missed| {
            let lines = missed
                .some
                .iter()
                .map(|(path, kind)| words::dups_missed_one(&location_text(path), *kind));
            // Lines of their own in the hint, which reads them as marked text.
            lines.collect::<Vec<String>>().join("\n\n")
        });
        window.set_missed_some(some.unwrap_or_default().into());
        window.set_job_part(match now {
            Now::Working { done, .. } => *done,
            _ => -1.0,
        });
        window.set_busy(dups.is_busy());
        window.set_can_stop(dups.can_stop());
    }

    /// What is asked over the window, or nothing.
    fn show_question(&mut self, question: Option<&Question>) {
        if self.asks.as_ref() == question {
            return;
        }
        self.asks = question.cloned();
        if let Some(question) = question {
            self.asked = self.asked.wrapping_add(1);
            let (title, lines, button) = words::dups_question(question, Os::CURRENT);
            self.window.set_question(ConfirmView {
                serial: self.asked,
                title: title.into(),
                message: lines.join("\n").into(),
                ok_text: button.into(),
                ..ConfirmView::default()
            });
        }
        self.window.set_asks(question.is_some());
    }
}

#[cfg(test)]
mod tests;
