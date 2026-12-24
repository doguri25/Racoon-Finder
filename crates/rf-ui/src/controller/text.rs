//! The window of the text viewer (VIEW-06, [`TextWindow`]): the controller of a main window keeps
//! one, and opens it with a file ([`Effect::ShowText`](crate::state::Effect::ShowText)).
//!
//! What the viewer does is [`TextViewer`]'s to say. Every key, button and answer of the worker goes
//! through [`Controller::change_text`], which gives the viewer the room its window has now, carries
//! out what it asks, and shows it.
//!
//! The window closes with its main window, as the app ends, and as the main window hides behind the
//! tray icon. Its file is let go then.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use encoding_rs::Encoding;
use rf_core::{Os, VPath};
use rf_preview::shown::Tone;
use rf_preview::text::Way;
use rf_vfs::Vfs;
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor as _};
use slint::{
    CloseRequestResponse, ComponentHandle as _, Model as _, ModelRc, SharedString, VecModel,
};

use super::composed::Composed;
use super::held_keys::HeldKeys;
use super::persist::{WindowKept, density_number, theme_number};
use super::{Controller, post, with};
use crate::file_reader::FileReader;
use crate::keys::{self, Mods, TextKey};
use crate::marks::{Tones, toned};
use crate::settings::TextSettings;
use crate::state::finding::{Tally, Wording};
use crate::state::text_lines::Widths;
use crate::state::text_viewer::{Bar, Note, ScreenLine, Showing, TextEffect, TextViewer, Told};
use crate::state::{AppState, ClipboardWork, DOUBLE_CLICK, PickedIn};
use crate::text::OpenText;
use crate::windows::WindowId;
use crate::{TextAct, TextLineView, TextMark, TextWindow, Theme, theme, ui_bridge, words};

/// The encodings to choose from, after the one that the app finds out. After them there are the
/// bytes.
static ENCODINGS: [&Encoding; 8] = [
    encoding_rs::UTF_8,
    encoding_rs::EUC_KR,
    encoding_rs::SHIFT_JIS,
    encoding_rs::GB18030,
    encoding_rs::BIG5,
    encoding_rs::WINDOWS_1252,
    encoding_rs::UTF_16LE,
    encoding_rs::UTF_16BE,
];

/// How far apart the two presses of a double click are at most, in logical pixels.
const SAME_PLACE: f32 = 5.0;

/// The text viewer of a main window: its window while it is open, and what outlasts that.
pub(super) struct TextPlace {
    open: RefCell<Option<Open>>,
    reader: FileReader<OpenText>,
    /// Where the window was, which every window shares: the settings keep one place.
    pub(super) kept: Rc<RefCell<WindowKept>>,
    /// What the reader tells: the tests have no event loop that would bring it, and take it here.
    #[cfg(test)]
    heard: std::sync::mpsc::Receiver<(u64, Told)>,
}

struct Open {
    window: TextWindow,
    viewer: TextViewer,
    lines: Rc<VecModel<TextLineView>>,
    /// The first item of the list of the encodings, which names the one the app found out.
    listed: String,
    /// The colors of the words, of the theme the window shows.
    tones: Tones,
    /// When and where the text was pressed last: another press there soon is a double click.
    pressed: Option<(Instant, f32, f32)>,
}

impl Open {
    /// Gives the viewer the room its window has now.
    fn fit(&mut self) -> Vec<TextEffect> {
        let window = &self.window;
        window.set_digits_width(self.viewer.numbers_width());
        self.viewer.room(
            window.get_room_width(),
            window.get_room_height(),
            window.get_base_size(),
            theme::line,
        )
    }

    /// Whether a press at (`x`, `y`) of the text is the second one of a double click. It is told
    /// as it comes, and not when the button is let go, so that a drag can go on by words.
    fn is_second_press(&mut self, x: f32, y: f32) -> bool {
        let now = Instant::now();
        let is_second = self.pressed.take().is_some_and(|(at, from_x, from_y)| {
            let near = (from_x - x).abs() < SAME_PLACE && (from_y - y).abs() < SAME_PLACE;
            near && now.duration_since(at) < DOUBLE_CLICK
        });
        if !is_second {
            self.pressed = Some((now, x, y));
        }
        is_second
    }

    /// The window shows `lines`, in the texts it has already. A line that is as it was is left
    /// alone, and so are its marks: there may be hundreds in one.
    fn set_lines(&self, lines: Vec<ScreenLine>) {
        let count = lines.len();
        let bytes = self.viewer.is_bytes();
        for (row, line) in lines.into_iter().enumerate() {
            let before = self.lines.row_data(row);
            let number = match line.number {
                Some(place) if bytes => format!("{place:08x}"),
                Some(number) => number.to_string(),
                None => String::new(),
            };
            let marks = before.as_ref().map(|line| &line.marks);
            let line = TextLineView {
                number: number.into(),
                ..line_view(line, &self.tones, marks)
            };
            match before {
                Some(before) if before == line => {}
                Some(_) => self.lines.set_row_data(row, line),
                None => self.lines.push(line),
            }
        }
        while self.lines.row_count() > count {
            self.lines.remove(self.lines.row_count() - 1);
        }
    }
}

/// `line` for the window but for its number, in the colors of `tones` and with the marks `before`
/// when they are the same.
fn line_view(line: ScreenLine, tones: &Tones, before: Option<&ModelRc<TextMark>>) -> TextLineView {
    let mark = |&(x, width, _): &(f32, f32, bool)| TextMark { x, width };
    let marks: Vec<TextMark> = line.marks.iter().map(mark).collect();
    let before = before.filter(|before| before.iter().eq(marks.iter().cloned()));
    let current = line.marks.iter().find(|(.., current)| *current);
    let (picked_x, picked_width) = line.picked.unwrap_or_default();
    let piece = line.piece;
    let colored = piece.tones.iter().any(|(_, tone)| *tone != Tone::Plain);
    let marked = colored.then(|| toned(&piece.text, &piece.tones, tones));
    TextLineView {
        number: SharedString::default(),
        text: piece.text.into(),
        marked: marked.unwrap_or_default(),
        colored,
        x: piece.x,
        marks: match before {
            Some(before) => before.clone(),
            None if marks.is_empty() => ModelRc::default(),
            None => ModelRc::from(Rc::new(VecModel::from(marks))),
        },
        current: current.map(mark).unwrap_or_default(),
        picked_x,
        picked_width,
    }
}

impl TextPlace {
    /// The viewer of the window `id`, closed; it reads files as `vfs` does, and opens where `kept`
    /// says.
    pub(super) fn new(id: WindowId, vfs: Vfs, kept: Rc<RefCell<WindowKept>>) -> TextPlace {
        #[cfg(test)]
        let (tell, heard) = std::sync::mpsc::channel();
        TextPlace {
            open: RefCell::new(None),
            reader: FileReader::new(vfs, move |file, told: Told| {
                #[cfg(test)]
                let _ = tell.send((file, told.clone()));
                post(id, move |c| c.text_told(file, told));
            }),
            kept,
            #[cfg(test)]
            heard,
        }
    }

    /// The window, while the viewer is open.
    pub(super) fn window(&self) -> Option<TextWindow> {
        let open = self.open.borrow();
        open.as_ref().map(|open| open.window.clone_strong())
    }
}

/// What the viewer's button `act` does: the same as its key.
fn key_of(act: TextAct) -> TextKey {
    match act {
        TextAct::Find => TextKey::Find,
        TextAct::FindNext => TextKey::FindNext,
        TextAct::FindPrevious => TextKey::FindPrevious,
        TextAct::Wrap => TextKey::Wrap,
        TextAct::Smaller => TextKey::Smaller,
        TextAct::Larger => TextKey::Larger,
        TextAct::Reload => TextKey::Reload,
        TextAct::FullScreen => TextKey::FullScreen,
        TextAct::CloseBar => TextKey::Back,
    }
}

/// The colors of the words in the theme that `window` shows.
fn tones_of(window: &TextWindow) -> Tones {
    Tones::of(&ui_bridge::shown_theme(window))
}

/// How wide characters are in the font of `window`, at a size of one.
fn widths_of(window: &TextWindow) -> Widths {
    let window = window.as_weak();
    Widths::new(Box::new(move |text| {
        let Some(window) = window.upgrade() else {
            return 0.0;
        };
        window.set_probe_text(text.into());
        window.get_probe_width() / 100.0
    }))
}

impl Controller {
    /// The viewer shows the file `path`, in front: in the window it has, if it is open.
    pub(super) fn show_text(&self, path: VPath) {
        if let Some(window) = self.text.window() {
            self.change_text(|viewer| viewer.reopen(path));
            window.invoke_focus_text();
            window.window().set_minimized(false);
            window.window().with_winit_window(|winit| {
                winit.set_minimized(false);
                winit.focus_window();
            });
            return;
        }
        let Ok(window) = self.new_text_window() else {
            self.text_is_closed();
            self.notice(words::text_window_failed());
            return;
        };
        let settings = self.state.borrow().as_ref().map(AppState::text_settings);
        let widths = widths_of(&window);
        let (viewer, effects) = TextViewer::open(path, settings.unwrap_or_default(), widths);
        let lines = Rc::new(VecModel::default());
        window.set_lines(ModelRc::from(lines.clone()));
        let tones = tones_of(&window);
        *self.text.open.borrow_mut() = Some(Open {
            window: window.clone_strong(),
            viewer,
            lines,
            listed: String::new(),
            tones,
            pressed: None,
        });
        self.change_text(|_| effects);
        if window.show().is_err() {
            self.close_text();
            self.notice(words::text_window_failed());
        }
    }

    /// Makes the viewer's window, as the photo viewer's is made.
    fn new_text_window(&self) -> Result<TextWindow, slint::PlatformError> {
        let window = ui_bridge::new_text_window()?;
        ui_bridge::follow_theme(&window);
        let look = self.look.get();
        window.set_theme_choice(theme_number(look.theme));
        window.set_density(density_number(look.density));
        window.set_font_scale(i32::from(look.font_scale.percent()));
        window.invoke_show_theme();
        window.set_keys(ui_bridge::text_keys(Os::CURRENT));
        self.take_text_input(&window);
        self.follow_text_window(&window);
        self.place_viewer(window.window(), &self.text.kept);
        Ok(window)
    }

    /// The keys, the buttons and the pointer in `window` are the viewer's.
    fn take_text_input(&self, window: &TextWindow) {
        let id = self.id;
        window.on_act(move |act| {
            with(id, |c| c.text_key(key_of(act)));
        });
        window.on_key(move |text, ctrl, shift, alt, meta, in_field| {
            let mods = Mods {
                ctrl,
                shift,
                alt,
                meta,
            };
            let key = if in_field {
                keys::text_field_key(&text, mods, Os::CURRENT)
            } else {
                keys::text_key(&text, mods, Os::CURRENT)
            };
            if let Some(key) = key {
                with(id, |c| c.text_key(key));
            }
            key.is_some()
        });
        window.on_wheel(move |x, y| {
            with(id, |c| c.change_text(|viewer| viewer.wheel(x, y)));
        });
        window.on_pressed(move |x, y, more| {
            with(id, |c| {
                let twice = {
                    let mut open = c.text.open.borrow_mut();
                    let twice = open.as_mut().is_some_and(|open| open.is_second_press(x, y));
                    twice && !more
                };
                c.change_text(|viewer| {
                    viewer.press(x, y, more, twice);
                    Vec::new()
                });
            });
        });
        window.on_dragged(move |x, y| {
            with(id, |c| {
                let height = c.text.window().map_or(0.0, |own| own.get_room_height());
                c.change_text(|viewer| viewer.drag(x, y, height));
            });
        });
        window.on_bar_moved(move |at| {
            with(id, |c| c.change_text(|viewer| viewer.bar_to(at.into())));
        });
        window.on_find_changed(move |text, regex, exact_case| {
            let wording = Wording {
                text: text.into(),
                regex,
                exact_case,
            };
            with(id, |c| c.change_text(|viewer| viewer.find(wording)));
        });
        window.on_line_chosen(move |text| {
            with(id, |c| c.text_line_chosen(&text));
        });
        window.on_encoding_picked(move |index| {
            let index = usize::try_from(index).unwrap_or(0);
            let way = match index.checked_sub(1) {
                None => Way::Told,
                Some(index) => ENCODINGS.get(index).copied().map_or(Way::Bytes, Way::In),
            };
            with(id, |c| c.change_text(|viewer| viewer.choose(way)));
        });
        window.on_note_seen(move || {
            with(id, |c| {
                c.change_text(|viewer| {
                    viewer.note_seen();
                    Vec::new()
                });
            });
        });
    }

    /// The viewer follows what becomes of `window`: its size, its font, its place, its end.
    fn follow_text_window(&self, window: &TextWindow) {
        let id = self.id;
        window.on_room_changed(move || {
            with(id, |c| c.change_text(|_| Vec::new()));
        });
        window.global::<Theme<'_>>().on_given(move || {
            with(id, |c| {
                if let Some(open) = c.text.open.borrow_mut().as_mut() {
                    open.tones = tones_of(&open.window);
                }
                c.change_text(|_| Vec::new());
            });
        });
        window.on_font_changed(move || {
            with(id, |c| {
                let widths = c.text.window().map(|own| widths_of(&own));
                c.change_text(|viewer| {
                    if let Some(widths) = widths {
                        viewer.measure_anew(widths);
                    }
                    Vec::new()
                });
            });
        });
        window.window().on_close_requested(move || {
            with(id, Controller::close_text);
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
                    post(id, |c| c.change_text(TextViewer::look_again));
                }
                WinitEvent::Moved(at) => {
                    let corner = (at.x, at.y);
                    with(id, |c| {
                        if let Some(own) = c.text.window() {
                            c.viewer_moved(own.window(), &c.text.kept, corner);
                        }
                    });
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| {
                        let own = c.text.window();
                        let kept = &c.text.kept;
                        let on = own.and_then(|own| c.viewer_resized(own.window(), kept, size));
                        if let Some(on) = on {
                            c.change_text(|viewer| {
                                viewer.full_screen_is(on);
                                Vec::new()
                            });
                        }
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// A key or a button of the viewer.
    pub(super) fn text_key(&self, key: TextKey) {
        self.change_text(|viewer| viewer.key(key));
        // What is written there already is to be replaced. There is no field while no text shows.
        if let Some(window) = self.text.window() {
            match key {
                TextKey::Find if window.get_finds() => window.invoke_focus_find(),
                TextKey::GoToLine if window.get_asks_line() => window.invoke_focus_line(),
                _ => {}
            }
        }
    }

    /// The number of a line was written: the viewer goes there, or waits for a number.
    fn text_line_chosen(&self, text: &str) {
        self.change_text(|viewer| viewer.go_to_line(text));
    }

    /// The worker told `told` of the file numbered `file`.
    pub(super) fn text_told(&self, file: u64, told: Told) {
        // Of a file that is not open any more.
        if file == self.text.reader.file() {
            self.change_text(|viewer| viewer.told(told));
        }
    }

    /// What was picked is on the clipboard, or it is not.
    pub(super) fn text_copied(&self, done: bool) {
        self.change_text(|viewer| {
            viewer.copied(done);
            Vec::new()
        });
    }

    /// Changes the open viewer by `change`, carries out what it asks, and shows it.
    pub(super) fn change_text(&self, change: impl FnOnce(&mut TextViewer) -> Vec<TextEffect>) {
        let (effects, before) = {
            let mut open = self.text.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            let before = open.viewer.bar();
            let mut effects = open.fit();
            effects.extend(change(&mut open.viewer));
            // Another size of the text, or more digits in the numbers of its lines.
            effects.extend(open.fit());
            (effects, before)
        };
        for effect in effects {
            match effect {
                TextEffect::Open(encoding) => {
                    let path = {
                        let open = self.text.open.borrow();
                        open.as_ref().map(|open| open.viewer.path().clone())
                    };
                    if let Some(path) = path {
                        self.text.reader.open(path, encoding);
                    }
                }
                TextEffect::Ask(ask) => self.text.reader.ask(ask),
                TextEffect::Clipboard(text) => {
                    let work = ClipboardWork::PutPicked(PickedIn::Text, text);
                    if !self.clipper.submit(work) {
                        post(self.id, |c| c.text_copied(false));
                    }
                }
                TextEffect::FullScreen(on) => {
                    // The window system may tell of its new size at once.
                    if let Some(window) = self.text.window() {
                        window.window().set_fullscreen(on);
                    }
                }
                TextEffect::ShowEncodings => {
                    if let Some(window) = self.text.window() {
                        window.invoke_show_encodings();
                    }
                }
                TextEffect::KeepWrap(wrap) => self.keep_text_settings(|settings| {
                    settings.wrap = wrap;
                }),
                TextEffect::KeepZoom(zoom) => self.keep_text_settings(|settings| {
                    settings.zoom = zoom;
                }),
                TextEffect::Close => return self.close_text(),
            }
        }
        self.draw_text(before);
    }

    /// Changes what the settings keep of the viewer, and only that: another window may have changed
    /// the rest since this viewer opened.
    fn keep_text_settings(&self, change: impl FnOnce(&mut TextSettings)) {
        self.update(|state| {
            let mut settings = state.text_settings();
            change(&mut settings);
            state.set_text_settings(settings);
            Vec::new()
        });
    }

    /// The window shows what the viewer says; the keys go to the field that opened since `before`,
    /// or back to the text.
    fn draw_text(&self, before: Option<Bar>) {
        let mut open = self.text.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        let window = open.window.clone_strong();
        let viewer = &open.viewer;
        let name = viewer.path().file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        window.set_window_title(words::text_window_title(&name).into());
        window.set_name(SharedString::from(name.as_ref()));
        let showing = viewer.showing();
        window.set_reading(showing == Showing::Reading);
        window.set_shown(showing == Showing::Text);
        window.set_message(match showing {
            Showing::Reading | Showing::Text => SharedString::default(),
            Showing::Empty => words::empty_text().into(),
            Showing::No(why) => words::no_text(why).into(),
        });
        let facts = viewer.facts();
        let lines = facts.filter(|_| showing == Showing::Text);
        let lines = lines.map_or_else(String::new, |facts| words::text_lines(&facts));
        window.set_facts(lines.into());
        let (size, line_height) = viewer.sizes();
        window.set_text_size(size);
        window.set_line_height(line_height);
        let (at, shows) = viewer.place();
        window.set_bar_at(ui_bridge::length(at));
        window.set_bar_shows(ui_bridge::length(shows));
        open.set_lines(viewer.lines());

        window.set_bytes(viewer.is_bytes());
        window.set_wraps(viewer.wraps());
        window.set_zoom(format!("{}%", viewer.settings().zoom).into());
        window.set_fills_screen(viewer.full_screen());
        let note = viewer.note();
        window.set_note(note.map(words::text_note).unwrap_or_default().into());
        window.set_note_passes(note.is_some_and(Note::passes));
        window.set_note_reloads(note == Some(Note::Changed));

        let way = viewer.way();
        let found = facts.map(|facts| {
            if facts.bytes {
                words::text_encoding_bytes()
            } else {
                words::text_encoding(facts.encoding)
            }
        });
        let automatic = words::text_encoding_auto(found.filter(|_| way == Way::Told));
        let (shown, at) = match way {
            Way::Told => (found, 0),
            Way::In(chosen) => {
                let at = ENCODINGS.iter().position(|one| *one == chosen);
                (
                    Some(words::text_encoding(chosen)),
                    at.map_or(0, |at| at + 1),
                )
            }
            Way::Bytes => (Some(words::text_encoding_bytes()), ENCODINGS.len() + 1),
        };
        window.set_encoding(shown.unwrap_or(&automatic).into());
        window.set_encoding_chosen(i32::try_from(at).unwrap_or(0));
        if open.listed != automatic {
            let names = std::iter::once(SharedString::from(&automatic))
                .chain(ENCODINGS.map(|one| words::text_encoding(one).into()))
                .chain([words::text_encoding_bytes().into()]);
            let names: Vec<SharedString> = names.collect();
            window.set_encodings(ModelRc::from(Rc::new(VecModel::from(names))));
            open.listed = automatic;
        }

        let wording = open.viewer.wording();
        if window.get_find_text() != wording.text.as_str() {
            window.set_find_text(wording.text.as_str().into());
        }
        window.set_regex(wording.regex);
        window.set_exact_case(wording.exact_case);
        let tally = open.viewer.tally();
        window.set_wrong(matches!(tally, Tally::Wrong | Tally::None));
        window.set_tally(words::text_tally(tally).into());
        let bar = open.viewer.bar();
        window.set_finds(bar == Some(Bar::Find));
        window.set_asks_line(bar == Some(Bar::Line));
        window.set_line_wrong(open.viewer.has_misread());
        if bar != before {
            match bar {
                Some(Bar::Find) => window.invoke_focus_find(),
                Some(Bar::Line) => window.invoke_focus_line(),
                None => window.invoke_focus_text(),
            }
        }
    }

    /// The viewer says itself in the language of the run again.
    pub(super) fn reword_text(&self) {
        if let Some(window) = self.text.window() {
            ui_bridge::speak(&window);
        }
        self.change_text(|_| Vec::new());
    }

    /// The file the viewer shows, while it is open.
    pub(super) fn text_file(&self) -> Option<VPath> {
        let open = self.text.open.borrow();
        open.as_ref().map(|open| open.viewer.path().clone())
    }

    /// The viewer closes, and lets its file go.
    pub(super) fn close_text(&self) {
        self.text.reader.close();
        let Some(open) = self.text.open.borrow_mut().take() else {
            return;
        };
        self.text_is_closed();
        let _ = open.window.hide();
        // One of its own callbacks may have asked: it goes once that is over.
        slint::Timer::single_shot(Duration::ZERO, move || drop(open));
    }

    /// The archive the text was read from is not in use for it any more, unless the viewer opened
    /// again by the time this is told.
    fn text_is_closed(&self) {
        post(self.id, |c| {
            c.update(|state| {
                if c.text.window().is_none() {
                    state.text_closed();
                }
                Vec::new()
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use rf_core::{Entry, EntryKind};
    use slint::platform::{Key, WindowEvent};

    use super::super::testkit::Bench;
    use super::*;
    use crate::state::text_viewer::NoText;

    /// A way to close the viewer's window.
    type Close = fn(&Bench, &TextWindow);

    /// A main window over a folder with `files`, on the testing backend that the test has set up.
    fn bench(files: &[(&str, &str)]) -> (Bench, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        std::fs::create_dir(&left).expect("a folder");
        std::fs::create_dir(&right).expect("a folder");
        for (name, text) in files {
            std::fs::write(left.join(name), text).expect("a file");
        }
        let entries: Vec<Entry> = files
            .iter()
            .map(|(name, _)| Entry::new(*name, EntryKind::File))
            .collect();
        let bench = Bench::new(dir.path(), &left, &right, &entries, (1280.0, 800.0));
        (bench, dir)
    }

    /// The viewer opens with the file at `row` of the left pane; its window.
    fn opened(bench: &Bench, row: usize) -> TextWindow {
        let c = bench.controller();
        c.update(|state| {
            state.click_row(0, row, false, false);
            Vec::new()
        });
        c.command("view");
        slint::platform::update_timers_and_animations();
        c.text.window().expect("the viewer is open")
    }

    /// The reader tells until `done`.
    fn hears(bench: &Bench, done: impl Fn(&TextWindow) -> bool) {
        let place = &bench.controller().text;
        while !place.window().is_some_and(|window| done(&window)) {
            let told = place.heard.recv_timeout(Duration::from_secs(20));
            let (file, told) = told.expect("the reader goes on");
            bench.controller().text_told(file, told);
        }
        slint::platform::update_timers_and_animations();
    }

    fn press(window: &TextWindow, key: impl Into<SharedString>) {
        let text = key.into();
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    /// The lines the window shows, with their numbers.
    fn lines(window: &TextWindow) -> Vec<(String, String)> {
        let lines = window.get_lines();
        lines
            .iter()
            .map(|line| (line.number.into(), line.text.into()))
            .collect()
    }

    fn first(window: &TextWindow) -> String {
        lines(window)
            .first()
            .map(|(number, _)| number.clone())
            .unwrap_or_default()
    }

    /// What the settings keep now.
    fn settings(bench: &Bench) -> crate::settings::Settings {
        bench.controller().snapshot().expect("the panes show").0
    }

    fn many() -> String {
        (1..=500).fold(String::new(), |mut text, line| {
            let _ = writeln!(text, "줄 {line}");
            text
        })
    }

    #[test]
    fn a_file_shows_with_its_name_its_lines_and_their_numbers() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.txt", "하나\n둘"), ("b.txt", &many()), ("c.txt", "")]);
        let window = opened(&bench, 0);
        assert!(window.window().is_visible());
        assert_eq!(window.get_name(), "a.txt");
        assert!(window.get_window_title().starts_with("a.txt"));
        assert!(window.get_reading() && !window.get_shown());
        hears(&bench, |window| window.get_facts() == "2줄");
        assert!(!window.get_reading() && window.get_shown());
        let expected = [("1", "하나"), ("2", "둘")];
        assert_eq!(
            lines(&window),
            expected.map(|(number, text)| (number.to_owned(), text.to_owned()))
        );
        assert_eq!(window.get_encoding(), "UTF-8");
        assert_eq!(
            window.get_encodings().row_data(0).unwrap_or_default(),
            "자동 (UTF-8)"
        );
        assert_eq!(window.get_encodings().row_count(), ENCODINGS.len() + 2);

        // Another file goes on in the window that is open, and an answer of the one before is late.
        let before = bench.controller().text.reader.file();
        let same = opened(&bench, 1);
        assert!(std::ptr::eq(same.window(), window.window()));
        bench
            .controller()
            .text_told(before, Told::Opened(Err(NoText::Unavailable)));
        assert!(window.get_reading() && window.get_note().is_empty());
        hears(&bench, |window| window.get_facts() == "500줄");
        assert_eq!(
            (window.get_name().as_str(), first(&window).as_str()),
            ("b.txt", "1")
        );
        // There is a row for each line the room holds, and no more than one that is cut off.
        let rows = window.get_room_height() / window.get_line_height();
        let shown = f32::from(u16::try_from(lines(&window).len()).expect("few"));
        assert!((rows..rows + 1.0).contains(&shown) || (shown - rows).abs() < 1.0);

        opened(&bench, 2);
        hears(&bench, |window| !window.get_reading());
        assert_eq!(window.get_message(), words::empty_text());
        assert!(!window.get_shown() && lines(&window).is_empty());
        bench.finish();
    }

    #[test]
    fn the_keys_the_buttons_and_the_search_work_in_the_window() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("b.txt", &many())]);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "500줄");
        press(&window, Key::DownArrow);
        assert_eq!(first(&window), "2");
        window.invoke_act(TextAct::Larger);
        assert_eq!(window.get_zoom(), "110%");
        assert!(window.get_text_size() > window.get_base_size());
        assert!(window.get_wraps());
        window.invoke_act(TextAct::Wrap);
        assert!(!window.get_wraps());
        // What was chosen is kept for the next file, and written.
        let kept = settings(&bench).text;
        assert_eq!((kept.wrap, kept.zoom), (false, 110));

        // The search opens with the keys on its field; what is written there is looked for.
        window.invoke_act(TextAct::Find);
        slint::platform::update_timers_and_animations();
        assert!(window.get_finds());
        for letter in ["2", "3", "4"] {
            press(&window, letter);
        }
        let marked = |window: &TextWindow| {
            let lines = window.get_lines();
            let marked = lines.iter().find(|line| line.marks.row_count() > 0);
            marked.map(|line| (line.number, line.marks.row_data(0), line.current))
        };
        hears(&bench, |window| marked(window).is_some());
        assert_eq!(window.get_tally(), "1 / 1");
        let (number, mark, current) = marked(&window).expect("it is in sight");
        assert_eq!(number, "234");
        assert!(mark.is_some_and(|mark| mark == current && mark.width > 0.0));
        press(&window, "9");
        hears(&bench, TextWindow::get_wrong);
        assert_eq!(window.get_tally(), "없음");
        // Esc there closes the search, and the keys are the text's again.
        press(&window, Key::Escape);
        assert!(!window.get_finds());
        assert_eq!(marked(&window), None);
        press(&window, Key::Home);
        hears(&bench, |window| first(window) == "1");

        // The number of a line.
        bench.controller().text_key(TextKey::GoToLine);
        slint::platform::update_timers_and_animations();
        assert!(window.get_asks_line());
        press(&window, "9");
        press(&window, "0");
        press(&window, Key::Return);
        assert!(!window.get_asks_line());
        hears(&bench, |window| {
            lines(window).iter().any(|(number, _)| number == "90")
        });

        // What the clipboard did not take is said.
        bench.controller().text_copied(false);
        assert_eq!(window.get_note(), words::text_note(Note::NotCopied));
        assert!(!window.get_note_reloads());
        window.invoke_note_seen();
        assert_eq!(window.get_note(), "");
        bench.finish();
    }

    /// The second press of a double click picks the word at once, and a drag goes on by words.
    #[test]
    fn two_presses_pick_a_word() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.txt", "one two three")]);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "1줄");
        let picked = || {
            let line = window.get_lines().row_data(0).expect("a line");
            (line.picked_x, line.picked_width)
        };
        window.invoke_pressed(1.0, 5.0, false);
        assert!(picked().1 < 0.1);
        window.invoke_pressed(3.0, 6.0, false);
        let word = picked().1;
        assert!(word > 10.0, "{word}");
        // Into the second word, wherever its letters are in this font.
        window.invoke_dragged(word * 5.0 / 3.0, 5.0);
        let words = picked().1;
        assert!((words - word * 7.0 / 3.0).abs() < 1.0, "{word} {words}");
        // The third press is the first of another one, and so is one elsewhere.
        window.invoke_pressed(3.0, 6.0, false);
        assert!(picked().1 < 0.1);
        window.invoke_pressed(word * 5.0 / 3.0, 5.0, false);
        assert!(picked().1 < 0.1);
        bench.finish();
    }

    #[test]
    fn what_is_as_it_was_is_not_drawn_anew() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("b.txt", &many())]);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "500줄");
        window.invoke_act(TextAct::Find);
        window.invoke_find_changed("줄".into(), false, false);
        hears(&bench, |window| window.get_tally() == "1 / 500");
        let before: Vec<_> = window.get_lines().iter().collect();
        assert!(before[1].marks.row_count() == 1 && before[1].current.width == 0.0);
        assert!(before[0].current.width > 0.0);
        window.invoke_note_seen();
        // The same models, not only the same marks in them.
        assert!(window.get_lines().iter().eq(before.iter().cloned()));
        window.invoke_act(TextAct::FindNext);
        let after: Vec<_> = window.get_lines().iter().collect();
        assert!(after[0].marks == before[0].marks && after[0].current.width == 0.0);
        assert!(after[1].current.width > 0.0);
        bench.finish();
    }

    /// Another main window's viewer may have changed the rest since this one opened.
    #[test]
    fn only_what_was_chosen_here_is_kept() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.txt", "하나")]);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "1줄");
        let c = bench.controller();
        c.keep_text_settings(|settings| settings.zoom = 150);
        window.invoke_act(TextAct::Wrap);
        let kept = settings(&bench).text;
        assert_eq!((kept.wrap, kept.zoom), (false, 150));
        c.keep_text_settings(|settings| settings.wrap = true);
        window.invoke_act(TextAct::Larger);
        let kept = settings(&bench).text;
        assert_eq!((kept.wrap, kept.zoom), (true, 110));
        bench.finish();
    }

    /// The words of a program have the colors of the theme, and those of another one once it is
    /// chosen; a line without any is as it was.
    #[test]
    fn the_words_have_the_colors_of_the_theme() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.rs", "let a = 1;\na b\n")]);
        bench.window.invoke_theme_chosen(1);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "2줄");
        let line = |row| window.get_lines().row_data(row).expect("a line");
        assert!(line(0).colored && !line(1).colored);
        let light = line(0).marked;
        bench.window.invoke_theme_chosen(2);
        slint::platform::update_timers_and_animations();
        assert_ne!(line(0).marked, light);
        assert_eq!(line(0).text, "let a = 1;");
        let parts = [(3, Tone::Keyword), (8, Tone::Plain), (9, Tone::Number)];
        let parts = [&parts[..], &[(10, Tone::Plain)]].concat();
        let dark = Tones::of(&theme::Builtin::Dark.tokens());
        assert_eq!(line(0).marked, toned("let a = 1;", &parts, &dark));
        bench.finish();
    }

    #[test]
    fn what_is_found_stays_marked_over_the_colors() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.rs", "let let_go = 1;\n")]);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "1줄");
        let marked = window.get_lines().row_data(0).expect("a line").marked;
        window.invoke_act(TextAct::Find);
        window.invoke_find_changed("let".into(), false, false);
        hears(&bench, |window| window.get_tally() == "1 / 2");
        let line = window.get_lines().row_data(0).expect("a line");
        assert!(line.colored && line.marked == marked);
        assert_eq!(line.marks.row_count(), 2);
        assert!(line.current.width > 0.0);
        bench.finish();
    }

    /// A drive that is ejected is let go of by its viewers, and by no others (MACX-04).
    #[test]
    fn the_viewer_of_a_file_on_an_ejected_drive_closes() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, dir) = bench(&[("a.txt", "하나")]);
        opened(&bench, 0);
        let folder = |name: &str| VPath::local(dir.path().join(name)).expect("a local path");
        let ejects = |name: &str| {
            bench
                .controller()
                .eject(vec![folder(name)], name.to_owned());
            crate::windows::run_posted();
        };
        ejects("right");
        assert!(bench.controller().text.window().is_some());
        ejects("left");
        assert!(bench.controller().text.window().is_none());
        bench.finish();
    }

    /// There is no field to go to while no text shows: the keys stay with the window.
    #[test]
    fn the_keys_work_where_no_text_shows() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, dir) = bench(&[("a.txt", "하나")]);
        let window = opened(&bench, 0);
        std::fs::remove_file(dir.path().join("left").join("a.txt")).expect("removed");
        let c = bench.controller();
        c.text_told(c.text.reader.file(), Told::Opened(Err(NoText::Unavailable)));
        hears(&bench, |window| !window.get_reading());
        bench.controller().text_key(TextKey::Find);
        bench.controller().text_key(TextKey::GoToLine);
        slint::platform::update_timers_and_animations();
        assert!(!window.get_finds() && !window.get_asks_line());
        press(&window, "a");
        press(&window, Key::Escape);
        assert!(bench.controller().text.window().is_none());
        bench.finish();
    }

    #[test]
    fn a_file_that_is_no_text_shows_its_bytes_and_another_encoding_reads_it() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, dir) = bench(&[("a.bin", ""), ("b.txt", "")]);
        let left = dir.path().join("left");
        std::fs::write(left.join("a.bin"), [0u8, 1, 2, 3, 0, 0, 9, 8]).expect("a file");
        // 한글, in the encoding of Korean Windows, and too short to be sure of.
        std::fs::write(left.join("b.txt"), [0xc7u8, 0xd1, 0xb1, 0xdb]).expect("a file");
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "8바이트");
        assert!(window.get_shown() && window.get_bytes() && !window.get_wraps());
        let shown = lines(&window);
        assert_eq!(shown[0].0, "00000000");
        assert!(shown[0].1.starts_with("00 01 02 03 00 00 09 08  "));
        // It chose that itself: another file is read as it is.
        let bytes = words::text_encoding_bytes();
        assert_eq!(window.get_encoding(), bytes);
        assert_eq!(window.get_encoding_chosen(), 0);
        let first = window.get_encodings().row_data(0).unwrap_or_default();
        assert_eq!(first, words::text_encoding_auto(Some(bytes)));
        let last = window.get_encodings().row_count() - 1;
        opened(&bench, 1);
        window.invoke_encoding_picked(i32::try_from(last).expect("a few"));
        hears(&bench, |window| window.get_facts() == "4바이트");
        assert_eq!(window.get_encoding_chosen(), 9);
        assert!(window.get_bytes());
        window.invoke_encoding_picked(2);
        hears(&bench, |window| window.get_facts() == "1줄");
        assert_eq!(lines(&window)[0].1, "한글");
        assert!(!window.get_bytes() && window.get_wraps());
        assert_eq!(window.get_encoding_chosen(), 2);
        assert_eq!(
            window.get_encodings().row_data(0).unwrap_or_default(),
            "자동"
        );
        window.invoke_encoding_picked(0);
        assert_eq!(window.get_encoding_chosen(), 0);
        bench.finish();
    }

    #[test]
    fn a_locked_archive_says_so() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.txt", "하나")]);
        let window = opened(&bench, 0);
        let c = bench.controller();
        c.text_told(c.text.reader.file(), Told::Opened(Err(NoText::Locked)));
        assert_eq!(window.get_message(), words::no_text(NoText::Locked));
        bench.finish();
    }

    #[test]
    fn the_viewer_closes_with_its_window() {
        i_slint_backend_testing::init_no_event_loop();
        let ways: [(&str, Close); 4] = [
            ("the main window hides", |b, _| b.controller().hide_window()),
            ("its close button", |_, w| {
                w.window().dispatch_event(WindowEvent::CloseRequested);
            }),
            ("Esc", |_, w| press(w, Key::Escape)),
            ("the app ends", |b, _| b.controller().close_for_end()),
        ];
        for (way, close) in ways {
            let (bench, _dir) = bench(&[("a.txt", "하나")]);
            let window = opened(&bench, 0);
            let file = bench.controller().text.reader.file();
            close(&bench, &window);
            slint::platform::update_timers_and_animations();
            assert!(!window.window().is_visible(), "{way}");
            let place = &bench.controller().text;
            assert!(place.window().is_none(), "{way}");
            assert_ne!(place.reader.file(), file, "{way}");
            bench.finish();
        }
    }

    #[test]
    fn the_window_has_the_app_s_look_and_opens_where_it_was() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.txt", "하나")]);
        bench.window.invoke_theme_chosen(2);
        let window = opened(&bench, 0);
        assert_eq!(window.get_theme_choice(), 2);
        bench.window.invoke_theme_chosen(1);
        bench.window.invoke_density_chosen(2);
        bench.window.invoke_font_scale_chosen(130);
        slint::platform::update_timers_and_animations();
        let look = (
            window.get_theme_choice(),
            window.get_density(),
            window.get_font_scale(),
        );
        assert_eq!(look, (1, 2, 130));
        // The text grows with the app's.
        assert!((window.get_text_size() - window.get_base_size()).abs() < 0.01);

        let c = bench.controller();
        let (own, kept) = (window.window(), &c.text.kept);
        c.viewer_moved(own, kept, (30, 40));
        c.viewer_resized(own, kept, slint::LogicalSize::new(800.0, 600.0));
        c.close_text();
        let place = settings(&bench).text_window_place();
        assert_eq!(
            (place.position, place.size),
            (Some((30, 40)), Some((800, 600)))
        );
        // The photo viewer's window has a place of its own.
        assert_eq!(settings(&bench).photo_window_place().position, None);
        let window = opened(&bench, 0);
        let size = window
            .window()
            .size()
            .to_logical(window.window().scale_factor());
        assert_eq!((size.width, size.height), (800.0, 600.0));
        bench.finish();
    }

    #[test]
    fn the_viewer_speaks_the_language_of_the_app() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.txt", "하나")]);
        let window = opened(&bench, 0);
        hears(&bench, |window| window.get_facts() == "1줄");
        // As a change of the language has it say everything anew.
        bench.controller().reword_text();
        assert_eq!(window.get_facts(), "1줄");
        assert_eq!(window.get_encodings().row_count(), ENCODINGS.len() + 2);
        bench.finish();
    }
}
