//! The window that shows what takes the room of a disk or of a folder ([`UsageWindow`]): the controller of a
//! main window keeps one, and opens it for what is asked for
//! ([`Effect::ShowUsage`](crate::state::Effect::ShowUsage)).
//!
//! What it does is [`Usage`]'s to say. Every key, button and answer of the worker goes through
//! [`Controller::change_usage`], which carries out what it asks, and shows it. The worker counts, and reads
//! what was counted: here the tiles are laid out and the lines of the folder that shows are said, which are
//! a few hundred at most, and only when they are others than before. Its threads are [`workers`]'.
//!
//! The window closes with its main window, as the viewers do ([`super::text`]), and with the disk it is for.

mod workers;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::Rc;
use std::time::Duration;

use rf_core::{Os, VPath};
use rf_vfs::{NameFolding, is_within};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor as _};
use slint::{
    CloseRequestResponse, ComponentHandle as _, Model, ModelNotify, ModelRc, ModelTracker,
    SharedString, VecModel,
};

use super::composed::Composed;
use super::held_keys::HeldKeys;
use super::persist::{WindowKept, density_number, theme_number};
use super::{Controller, post, spawn_worker, with};
use crate::counting::desk::Desk;
use crate::files::Files;
use crate::format::{folder_label, format_size};
use crate::keys::{self, Mods, UsageKey};
use crate::light::hue::Hue;
use crate::settings::Motion;
use crate::state::{AppState, is_on};
use crate::ui_bridge;
use crate::usage::{Answer, Do, Rest, Row, Stage, Subject, Tile, Usage, UsageEffect};
use crate::windows::{self, WindowId};
use crate::{UsageAct, UsageKind, UsageRow, UsageTile, UsageWindow, words};

pub(super) use workers::Reads;
use workers::{Ticket, Work, Workers};

/// How much larger than the window the picture of a folder begins at the most, as it comes back from one of
/// its tiles: that of a tiny one would begin with nothing to be seen.
const MOST_LARGER: f32 = 12.0;

/// The count of a main window: its window while it is open, and what outlasts that.
pub(super) struct UsagePlace {
    open: RefCell<Option<Open>>,
    workers: Workers,
    /// The number of the window that opened last: the errands of each begin with the same one.
    serial: Cell<u64>,
    /// The system lets things move. Nothing does until it has said so.
    moves: Cell<bool>,
    /// Where the window was, which every window shares: the settings keep one place.
    pub(super) kept: Rc<RefCell<WindowKept>>,
    /// What the worker tells: the tests have no event loop that would bring it, and take it here.
    #[cfg(test)]
    heard: std::sync::mpsc::Receiver<(Ticket, Option<Answer>)>,
}

struct Open {
    window: UsageWindow,
    usage: Usage,
    serial: u64,
    way: Rc<VecModel<SharedString>>,
    tiles: Rc<VecModel<UsageTile>>,
    rows: Rc<Lines>,
    legend: Rc<VecModel<UsageKind>>,
    /// What shows, as it was drawn last.
    drawn: Option<Drawn>,
}

/// The lines of the list as the window asks for them: only those in sight are put into words.
#[derive(Default)]
struct Lines {
    rows: RefCell<Vec<Row>>,
    rest: Cell<Rest>,
    notify: ModelNotify,
}

impl Lines {
    fn are(&self, rows: &[Row], rest: Rest) -> bool {
        self.rest.get() == rest && *self.rows.borrow() == rows
    }

    /// Shows `rows`, and that there are the `rest`. The window is told what is another one than before, so
    /// that the rest of the list stays as it is.
    fn show(&self, rows: &[Row], rest: Rest) {
        let count = self.row_count();
        let others: Vec<usize> = {
            let before = self.rows.borrow();
            let all = 0..rows.len().max(before.len()) + 1;
            all.filter(|at| before.get(*at) != rows.get(*at)).collect()
        };
        *self.rows.borrow_mut() = rows.to_vec();
        self.rest.set(rest);
        let now = self.row_count();
        if now < count {
            self.notify.row_removed(now, count - now);
        } else if now > count {
            self.notify.row_added(count, now - count);
        }
        let both = count.min(now);
        // The last line may be that of the rest, which is none of the rows.
        let others = others.into_iter().filter(|at| at + 1 < both);
        for at in others.chain(both.checked_sub(1)) {
            self.notify.row_changed(at);
        }
    }
}

impl Model for Lines {
    type Data = UsageRow;

    fn row_count(&self) -> usize {
        self.rows.borrow().len() + usize::from(self.rest.get().items > 0)
    }

    fn row_data(&self, line: usize) -> Option<UsageRow> {
        let rows = self.rows.borrow();
        match rows.get(line) {
            Some(row) => Some(row_view(row)),
            None => (line < self.row_count()).then(|| rest_view(self.rest.get())),
        }
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The folder that shows, and its picture.
struct Drawn {
    folder: VPath,
    /// How many folders lead to it, with itself.
    levels: usize,
    /// The row that was chosen.
    cursor: usize,
    width: f32,
    height: f32,
    tiles: Vec<Tile>,
}

/// What the windows read for their counts, whichever they are.
pub(super) fn all_reads() -> Vec<Reads> {
    let reads = RefCell::new(Vec::new());
    windows::for_each(|c| reads.borrow_mut().push(c.usage.workers.reads.clone()));
    reads.into_inner()
}

impl UsagePlace {
    /// The count of the window `id`, closed; it reads the folders of `files`, with `desk`, and opens where
    /// `kept` says.
    pub(super) fn new(
        id: WindowId,
        files: &Files,
        desk: &Desk,
        kept: Rc<RefCell<WindowKept>>,
    ) -> UsagePlace {
        #[cfg(test)]
        let (tell, heard) = std::sync::mpsc::channel();
        let so_far = move |ticket, answer| post(id, move |c| c.usage_told(ticket, answer));
        #[cfg(not(test))]
        let done = so_far;
        #[cfg(test)]
        let done = move |ticket, answer| {
            let _ = tell.send((ticket, answer));
        };
        UsagePlace {
            open: RefCell::new(None),
            workers: Workers::new(files.readable(), desk.clone(), so_far, done),
            serial: Cell::new(0),
            moves: Cell::new(false),
            kept,
            #[cfg(test)]
            heard,
        }
    }

    /// The window, while it is open.
    pub(super) fn window(&self) -> Option<UsageWindow> {
        let open = self.open.borrow();
        open.as_ref().map(|open| open.window.clone_strong())
    }

    /// The folder or the drive that is counted, while the window is open.
    pub(super) fn folder(&self) -> Option<VPath> {
        let open = self.open.borrow();
        open.as_ref()
            .map(|open| open.usage.subject().folder.clone())
    }

    /// Whether the window is open for something on one of the volumes mounted at `roots`, be it by way of a
    /// link.
    pub(super) fn is_on(&self, roots: &[VPath]) -> bool {
        let open = self.open.borrow();
        let mut names = open.iter().flat_map(|open| open.usage.names());
        names.any(|name| is_on(name, roots))
    }
}

impl Controller {
    /// The window that shows what takes the room of `subject`, in front. One that is open turns to it, and
    /// goes back to the whole of what it is for already.
    pub(super) fn show_usage(&self, subject: Subject) {
        if let Some(window) = self.usage.window() {
            self.change_usage(|usage| {
                if *usage.subject() == subject {
                    usage.act(Do::To(0))
                } else {
                    usage.turn_to(subject)
                }
            });
            window.window().set_minimized(false);
            window.window().with_winit_window(|winit| {
                winit.set_minimized(false);
                winit.focus_window();
            });
            return;
        }
        let Ok(window) = self.new_usage_window() else {
            self.notice(words::usage_window_failed());
            return;
        };
        let (usage, effects) = Usage::new(subject);
        let serial = self.usage.serial.get() + 1;
        self.usage.serial.set(serial);
        *self.usage.open.borrow_mut() = Some(Open::new(&window, usage, serial));
        self.change_usage(|_| effects);
        if window.show().is_err() {
            self.close_usage();
            self.notice(words::usage_window_failed());
        }
    }

    /// Makes the window, as the viewers' are made.
    fn new_usage_window(&self) -> Result<UsageWindow, slint::PlatformError> {
        let window = ui_bridge::new_usage_window()?;
        ui_bridge::follow_theme(&window);
        let look = self.look.get();
        window.set_theme_choice(theme_number(look.theme));
        window.set_density(density_number(look.density));
        window.set_font_scale(i32::from(look.font_scale.percent()));
        window.invoke_show_theme();
        window.set_keys(ui_bridge::usage_keys(Os::CURRENT));
        self.take_usage_input(&window);
        self.follow_usage_window(&window);
        self.place_viewer(window.window(), &self.usage.kept);
        Ok(window)
    }

    /// The keys, the buttons and the pointer of `window` are the count's.
    fn take_usage_input(&self, window: &UsageWindow) {
        let id = self.id;
        window.on_act(move |act| {
            let what = match act {
                UsageAct::Up => Do::Up,
                UsageAct::Again => Do::CountAgain,
                UsageAct::Stop => Do::Stop,
                UsageAct::Show => Do::ShowInPane,
            };
            with(id, |c| c.usage_does(what));
        });
        window.on_key(move |text, ctrl, shift, alt, meta| {
            let mods = Mods {
                ctrl,
                shift,
                alt,
                meta,
            };
            let key = keys::usage_key(&text, mods, Os::CURRENT);
            if let Some(key) = key {
                with(id, |c| c.usage_key(key));
            }
            key.is_some()
        });
        // `what` is done with a line, or with one of the folders above.
        let does = move |what: fn(usize) -> Do| {
            move |line: i32| {
                if let Ok(line) = usize::try_from(line) {
                    with(id, |c| c.usage_does(what(line)));
                }
            }
        };
        window.on_way_chosen(does(Do::To));
        window.on_tile_pressed(does(Do::Enter));
        window.on_row_pressed(does(Do::Choose));
        window.on_row_opened(move |line| {
            if let Ok(line) = usize::try_from(line) {
                with(id, |c| {
                    c.usage_does(Do::Choose(line));
                    c.usage_key(UsageKey::Enter);
                });
            }
        });
        window.on_menu_asked(move |line, x, y| {
            let Ok(line) = usize::try_from(line) else {
                return;
            };
            with(id, |c| {
                c.usage_does(Do::Choose(line));
                if let Some(window) = c.usage.window() {
                    window.invoke_show_menu(x, y);
                }
            });
        });
        window.on_room_changed(move || {
            with(id, Controller::draw_usage);
        });
    }

    /// What becomes of `window`: its place, its size, its end.
    fn follow_usage_window(&self, window: &UsageWindow) {
        let id = self.id;
        window.window().on_close_requested(move || {
            with(id, Controller::close_usage);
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
                    with(id, |c| {
                        c.look_at_system_theme();
                        c.ask_usage_moves();
                    });
                }
                WinitEvent::Moved(at) => {
                    let corner = (at.x, at.y);
                    with(id, |c| {
                        if let Some(own) = c.usage.window() {
                            c.viewer_moved(own.window(), &c.usage.kept, corner);
                        }
                    });
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| {
                        if let Some(own) = c.usage.window() {
                            c.viewer_resized(own.window(), &c.usage.kept, size);
                        }
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// Asks the system whether apps should move less, on a worker: on Linux its answer may take a moment.
    fn ask_usage_moves(&self) {
        let id = self.id;
        spawn_worker(id, "rf-ui-signals", move || {
            let moves = !rf_platform::desktop::reduced_motion();
            post(id, move |c| c.usage.moves.set(moves));
        });
    }

    /// A key of the window; the line it chose shows after it.
    fn usage_key(&self, key: UsageKey) {
        let Some(window) = self.usage.window() else {
            return;
        };
        let what = match key {
            UsageKey::Up => Do::Move(-1),
            UsageKey::Down => Do::Move(1),
            UsageKey::PageUp => Do::Move(-window.get_page()),
            UsageKey::PageDown => Do::Move(window.get_page()),
            UsageKey::First => Do::Move(i32::MIN),
            UsageKey::Last => Do::Move(i32::MAX),
            UsageKey::Enter => {
                let open = self.usage.open.borrow();
                let usage = open.as_ref().map(|open| &open.usage);
                let on = usage.and_then(|usage| usage.rows().get(usage.cursor()).zip(Some(usage)));
                match on {
                    // What is no folder cannot be entered: it shows where it is.
                    Some((row, usage)) if row.dir => Do::Enter(usage.cursor()),
                    Some(_) => Do::ShowInPane,
                    None => return,
                }
            }
            UsageKey::Leave => Do::Up,
            UsageKey::Show => Do::ShowInPane,
            UsageKey::Again => Do::CountAgain,
            UsageKey::Menu => {
                if window.get_current() >= 0 {
                    window.invoke_show_line(window.get_current());
                    window.invoke_ask_menu_of_line(window.get_current());
                }
                return;
            }
            UsageKey::Close => return self.close_usage(),
        };
        self.usage_does(what);
        if matches!(what, Do::Move(_)) && window.get_current() >= 0 {
            window.invoke_show_line(window.get_current());
        }
    }

    fn usage_does(&self, what: Do) {
        self.change_usage(|usage| usage.act(what));
    }

    /// What came of the errand `number` of the window `serial`, or how far it is; `None` when it failed.
    fn usage_told(&self, (serial, number): Ticket, answer: Option<Answer>) {
        let is_it = |open: &Open| open.serial == serial;
        let says_where = matches!(answer, Some(Answer::At(_)));
        if !self.usage.open.borrow().as_ref().is_some_and(is_it) {
            return;
        }
        self.change_usage(|usage| {
            match answer {
                Some(answer) => usage.answer(number, answer),
                None => usage.failed(number),
            }
            Vec::new()
        });
        // By way of a link it may have been opened for a disk that every window has let go of by now.
        let ejecting = |state: &AppState| state.ejecting();
        let going = self.state.borrow().as_ref().map(ejecting);
        if says_where && self.usage.is_on(&going.unwrap_or_default()) {
            self.close_usage();
            self.notice(words::eject_under_way());
        }
    }

    /// Something in `folders` has changed on the disk: what shows of it is not true any more.
    pub(super) fn usage_touched(&self, folders: &[VPath]) {
        let changes = {
            let mut open = self.usage.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            let before = open.usage.note().changed;
            open.usage.touched(folders);
            open.usage.note().changed != before
        };
        if changes {
            self.draw_usage();
        }
    }

    /// Changes the count that is open by `change`, carries out what it asks, and shows it.
    fn change_usage(&self, change: impl FnOnce(&mut Usage) -> Vec<UsageEffect>) {
        let (serial, effects) = {
            let mut open = self.usage.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            (open.serial, change(&mut open.usage))
        };
        for effect in effects {
            match effect {
                UsageEffect::Work(errand) => self.usage.workers.submit(Work { serial, errand }),
                UsageEffect::Stop => self.usage.workers.stop(),
                UsageEffect::Show(path) => {
                    self.update(|state| state.show_used(&path));
                    self.show_main_window();
                }
            }
        }
        self.draw_usage();
    }

    /// The window shows what the count says.
    fn draw_usage(&self) {
        let moves = self.usage.moves.get() && self.look.get().motion != Motion::Still;
        if let Some(open) = self.usage.open.borrow_mut().as_mut() {
            open.draw(moves);
        }
    }

    /// The window speaks the language of the run.
    pub(super) fn reword_usage(&self) {
        if let Some(window) = self.usage.window() {
            ui_bridge::speak(&window);
            if let Some(open) = self.usage.open.borrow_mut().as_mut() {
                // Everything Rust says is said again.
                open.drawn = None;
                open.rows.notify.reset();
            }
            self.draw_usage();
        }
    }

    /// The window closes, and its count ends.
    pub(super) fn close_usage(&self) {
        let open = self.usage.open.borrow_mut().take();
        if let Some(open) = open {
            self.usage.workers.stop();
            let _ = open.window.hide();
            // It may be one of its own callbacks that closes it.
            slint::Timer::single_shot(Duration::ZERO, move || drop(open));
        }
    }
}

/// Whether the job that changed `items` changed something in `root`, or `root` itself with what it is in.
pub(super) fn changes_in(items: &[VPath], root: &VPath) -> bool {
    let folding = NameFolding::of(Os::CURRENT);
    items.iter().any(|item| {
        let item = item.outermost();
        is_within(&item, root, folding) || is_within(root, &item, folding)
    })
}

impl Open {
    fn new(window: &UsageWindow, usage: Usage, serial: u64) -> Open {
        let open = Open {
            window: window.clone_strong(),
            usage,
            serial,
            way: Rc::default(),
            tiles: Rc::default(),
            rows: Rc::default(),
            legend: Rc::default(),
            drawn: None,
        };
        window.set_way(ModelRc::from(Rc::clone(&open.way)));
        window.set_tiles(ModelRc::from(Rc::clone(&open.tiles)));
        window.set_rows(ModelRc::from(Rc::clone(&open.rows)));
        window.set_legend(ModelRc::from(Rc::clone(&open.legend)));
        open
    }

    fn draw(&mut self, moves: bool) {
        self.draw_count();
        self.draw_folder(moves);
        let has_rows = !self.usage.rows().is_empty();
        let cursor = i32::try_from(self.usage.cursor()).unwrap_or(-1);
        self.window.set_current(if has_rows { cursor } else { -1 });
    }

    /// What the window is for, what goes on, and what there is to say of it.
    fn draw_count(&self) {
        let (window, usage) = (&self.window, &self.usage);
        let title = words::usage_window_title(&folder_label(&usage.subject().folder));
        window.set_window_title(one_line(&title));
        let way = words::usage_way(usage);
        refill(&self.way, way.iter().map(|name| one_line(name)).collect());
        let (stage, note) = (usage.stage(), usage.note());
        let busy = usage.is_busy();
        // While a folder is entered, what shows is that of the one before.
        if !busy {
            window.set_sum(words::usage_sum(usage).into());
        }
        window.set_stage(one_line(&words::usage_stage(stage)));
        window.set_busy(busy);
        window.set_counting(matches!(stage, Stage::Counting(_)));
        window.set_part(usage.progress().unwrap_or(-1.0));
        window.set_can_up(way.len() > 1 || matches!(stage, Stage::Entering { .. }));
        window.set_changed_since(note.changed);
        let message = words::usage_message(usage).unwrap_or_default();
        // Without a picture it is said in the place of that.
        let ended = matches!(stage, Stage::Stopped | Stage::Failed) && message.is_empty();
        let ended = ended.then(|| words::usage_stage(stage));
        window.set_ended(ended.unwrap_or_default().into());
        window.set_message(message.into());
        window.set_note(words::usage_note(usage).into());
        window.set_show_title(words::usage_show_in_pane().into());
    }

    /// The folder that shows, as tiles and as a list. What is as it was stays.
    fn draw_folder(&mut self, moves: bool) {
        let (window, usage) = (&self.window, &self.usage);
        let (rows, rest) = (usage.rows(), usage.rest_of_rows());
        let (width, height) = (window.get_picture_width(), window.get_picture_height());
        let (folder, levels, cursor) = (usage.folder(), usage.way().len(), usage.cursor());
        let before = self.drawn.as_ref();
        let turns = before.is_none_or(|it| it.folder != *folder || it.levels != levels);
        let same_rows = before.is_some() && !turns && self.rows.are(rows, rest);
        let same_size =
            before.is_some_and(|it| is_same(it.width, width) && is_same(it.height, height));
        if same_rows && same_size {
            if let Some(drawn) = &mut self.drawn {
                drawn.cursor = cursor;
            }
            return;
        }
        let tiles = usage.tiles(width, height);
        if !same_rows {
            self.rows.show(rows, rest);
        }
        let beyond = usage.rest_of(&tiles);
        let views = tiles.iter().map(|tile| tile_view(tile, rows, beyond));
        refill(&self.tiles, views.collect());
        refill(&self.legend, legend(&tiles, rows));
        let from = before
            .filter(|_| turns)
            .and_then(|before| comes_from(before, &tiles, usage, width, height));
        if turns {
            let [x, y, wide, high] = from.unwrap_or([0.0, 0.0, width, height]);
            window.invoke_come(x, y, wide, high, moves && from.is_some());
        }
        let goes_to = i32::try_from(cursor).unwrap_or(0);
        self.drawn = Some(Drawn {
            folder: folder.clone(),
            levels,
            cursor,
            width,
            height,
            tiles,
        });
        if turns {
            window.invoke_show_top();
            window.invoke_show_line(goes_to);
        }
    }
}

/// Whether two lengths are the same to the eye.
fn is_same(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.5
}

/// Where the picture `tiles` of the folder that shows now begins to come from `before`: out of the tile of the
/// folder that was entered, or from where the folder that was left is as large as the window. `None` when
/// neither led here.
fn comes_from(
    before: &Drawn,
    tiles: &[Tile],
    usage: &Usage,
    width: f32,
    height: f32,
) -> Option<[f32; 4]> {
    // What has no tile of its own is in the last one.
    let tile_of = |tiles: &[Tile], row: usize| {
        let own = tiles.iter().find(|tile| tile.item == Some(row));
        let rest = tiles.iter().find(|tile| tile.item.is_none());
        own.or(rest).copied()
    };
    let levels = usage.way().len();
    let above = levels.checked_sub(2).and_then(|at| usage.way().nth(at));
    if levels == before.levels + 1 && above == Some(&before.folder) {
        let tile = tile_of(&before.tiles, before.cursor)?;
        return Some([tile.x, tile.y, tile.width, tile.height]);
    }
    let folding = NameFolding::of(Os::CURRENT);
    if levels < before.levels && is_within(&before.folder, usage.folder(), folding) {
        let tile = tile_of(tiles, usage.cursor())?;
        let larger = |whole: f32, part: f32| (whole / part.max(1.0)).min(MOST_LARGER);
        let (wide, high) = (larger(width, tile.width), larger(height, tile.height));
        return Some([
            width / 2.0 - (tile.x + tile.width / 2.0) * wide,
            height / 2.0 - (tile.y + tile.height / 2.0) * high,
            width * wide,
            height * high,
        ]);
    }
    None
}

/// Puts `items` into `model`. What is the same stays, and the pointer on it.
fn refill<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    while model.row_count() > items.len() {
        model.remove(model.row_count() - 1);
    }
    for (at, item) in items.into_iter().enumerate() {
        match model.row_data(at) {
            Some(before) if before == item => {}
            Some(_) => model.set_row_data(at, item),
            None => model.push(item),
        }
    }
}

/// `text` in one line, whatever a name in it has.
fn one_line(text: &str) -> SharedString {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    text.replace(breaks, " ").into()
}

fn shown_name(name: &OsStr) -> SharedString {
    one_line(&name.to_string_lossy())
}

/// The place of `hue` among the colors of the theme.
fn kind_number(hue: Hue) -> i32 {
    let at = Hue::ALL.iter().position(|one| *one == hue);
    at.and_then(|at| i32::try_from(at).ok()).unwrap_or(0)
}

/// The icon of an item: a folder's, or that of its kind.
fn icon(row: &Row) -> &'static str {
    match row.hue {
        _ if row.dir => "folder",
        Hue::Picture => "image",
        Hue::Video => "video",
        Hue::Sound => "audio",
        Hue::Document => "document",
        Hue::Archive => "archive",
        Hue::Folder | Hue::Code | Hue::Other => "file",
    }
}

/// What fills an item. Of a folder in which nothing does, nothing is known.
fn kind_name(row: &Row) -> SharedString {
    if row.hue == Hue::Folder {
        return SharedString::default();
    }
    words::usage_kind(row.hue).into()
}

fn row_view(row: &Row) -> UsageRow {
    UsageRow {
        rest: false,
        name: shown_name(&row.name),
        icon: icon(row).into(),
        size: words::usage_size(&row.sum).into(),
        share: words::usage_share(row.share).into(),
        part: row.share,
        kind: kind_number(row.hue),
        kind_name: kind_name(row),
        folder: row.dir,
        spoken: one_line(&words::usage_row(row)),
    }
}

/// The last line, for the items that are not listed.
fn rest_view(rest: Rest) -> UsageRow {
    let name: SharedString = words::usage_rest(rest.items).into();
    UsageRow {
        rest: true,
        spoken: name.clone(),
        name,
        size: format_size(rest.bytes).into(),
        ..UsageRow::default()
    }
}

/// `tile`, which is one of `rows`, or stands for the `beyond`. Its edges are whole pixels.
fn tile_view(tile: &Tile, rows: &[Row], beyond: Rest) -> UsageTile {
    let (x, y) = (tile.x.round(), tile.y.round());
    let place = UsageTile {
        line: -1,
        x,
        y,
        width: (tile.x + tile.width).round() - x,
        height: (tile.y + tile.height).round() - y,
        ..UsageTile::default()
    };
    let row = tile.item.and_then(|item| rows.get(item).zip(Some(item)));
    let Some((row, item)) = row else {
        let (name, size) = (words::usage_rest(beyond.items), format_size(beyond.bytes));
        return UsageTile {
            tip: format!("{name} · {size}").into(),
            name: name.into(),
            size: size.into(),
            ..place
        };
    };
    UsageTile {
        line: i32::try_from(item).unwrap_or(-1),
        name: shown_name(&row.name),
        icon: icon(row).into(),
        size: words::usage_size(&row.sum).into(),
        share: words::usage_share(row.share).into(),
        kind: kind_number(row.hue),
        kind_name: kind_name(row),
        folder: row.dir,
        tip: one_line(&words::usage_row(row)),
        ..place
    }
}

/// The kinds among `tiles`, each once and always in the same order.
fn legend(tiles: &[Tile], rows: &[Row]) -> Vec<UsageKind> {
    let has = |hue: &Hue| {
        let mut shown = tiles.iter().filter_map(|tile| rows.get(tile.item?));
        shown.any(|row| row.hue == *hue)
    };
    let kinds = Hue::ALL.into_iter().filter(has);
    kinds
        .map(|hue| UsageKind {
            kind: kind_number(hue),
            name: words::usage_kind(hue).into(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
