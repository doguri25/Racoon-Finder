//! The window of the photo viewer (VIEW-04, [`PhotoWindow`]): the controller of a main window
//! keeps one, and opens it with the pictures of a pane ([`Effect::ShowPhotos`]).
//!
//! What the viewer does is [`Viewer`]'s to say. Every key, button, answer of the worker and tick of
//! the time goes through [`Controller::change_photo`], which gives the viewer the room its window
//! has now, carries out what it asks, shows it, and sets the timer for when it changes next.
//!
//! The window closes with its main window, as the app ends, and as the main window hides behind the
//! tray icon. Closed, nothing of it is kept but its place: the photos and their textures take much
//! memory.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rf_core::{Os, VPath};
use rf_vfs::Vfs;
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor as _};
use slint::{
    CloseRequestResponse, ComponentHandle as _, Model as _, ModelRc, SharedString, VecModel,
};

use super::held_keys::HeldKeys;
use super::persist::{WindowKept, density_number, theme_number};
use super::photo_reader::PhotoReader;
use super::{Controller, post, with};
use crate::keys::{self, Mods, ViewerKey};
use crate::photo;
use crate::settings::PhotoSettings;
use crate::state::photo::{Photos, Pixels, Read};
use crate::state::viewer::{HELD_BYTES, Piece, Showing, Viewer, ViewerEffect};
use crate::windows::WindowId;
use crate::{PhotoAct, PhotoFact, PhotoTile, PhotoWindow, ui_bridge, words};

/// The photo viewer of a main window: its window while it is open, and what outlasts that.
pub(super) struct PhotoPlace {
    open: RefCell<Option<Open>>,
    reader: PhotoReader,
    /// Runs until the viewer changes by itself ([`Viewer::due`]).
    timer: slint::Timer,
    /// The number of the last viewer that was opened: answers of an older one are not its.
    number: Cell<u64>,
    /// Where the window was, which every window shares: the settings keep one place.
    pub(super) kept: Rc<RefCell<WindowKept>>,
}

struct Open {
    window: PhotoWindow,
    viewer: Viewer,
    /// The pixels the window has, by the number of their viewer.
    pixels: Option<(u64, Piece)>,
    /// The pieces of the photo it shows.
    tiles: Rc<VecModel<PhotoTile>>,
    /// The photo whose facts it has.
    facts: Option<(u64, usize)>,
    /// Its time stood still because it was minimised.
    unseen: bool,
}

impl Open {
    /// The window has `pixels` now, which are `piece` of the photos.
    fn set_pixels(&mut self, pixels: &Pixels, piece: Piece) {
        let pixels = photo::turned(pixels, piece.quarters);
        let part = |of: u32, whole: u32| ui_bridge::length(f64::from(of) / f64::from(whole));
        let tiles: Vec<PhotoTile> = photo::tiles(&pixels)
            .into_iter()
            .map(|tile| PhotoTile {
                x: part(tile.x, pixels.width()),
                y: part(tile.y, pixels.height()),
                width: part(tile.pixels.width(), pixels.width()),
                height: part(tile.pixels.height(), pixels.height()),
                pixels: slint::Image::from_rgba8(tile.pixels),
            })
            .collect();
        // In the images the window has already, where it can: an animation makes none anew.
        if tiles.len() == self.tiles.row_count() {
            for (row, tile) in tiles.into_iter().enumerate() {
                self.tiles.set_row_data(row, tile);
            }
        } else {
            self.tiles.set_vec(tiles);
        }
        self.pixels = Some((self.viewer.number(), piece));
    }
}

impl PhotoPlace {
    /// The viewer of the window `id`, closed; it reads files as `vfs` does, and opens where `kept`
    /// says.
    pub(super) fn new(id: WindowId, vfs: Vfs, kept: Rc<RefCell<WindowKept>>) -> PhotoPlace {
        PhotoPlace {
            open: RefCell::new(None),
            reader: PhotoReader::new(
                move |path, cancel| photo::read_photo(path, &vfs, cancel),
                move |viewer, index, read| {
                    post(id, move |c| c.photo_read(viewer, index, read));
                },
            ),
            timer: slint::Timer::default(),
            number: Cell::new(0),
            kept,
        }
    }

    /// The window, while the viewer is open.
    pub(super) fn window(&self) -> Option<PhotoWindow> {
        let open = self.open.borrow();
        open.as_ref().map(|open| open.window.clone_strong())
    }
}

/// What the viewer's button `act` does: the same as its key.
fn key_of(act: PhotoAct) -> ViewerKey {
    match act {
        PhotoAct::Previous => ViewerKey::Previous,
        PhotoAct::Next => ViewerKey::Next,
        PhotoAct::Smaller => ViewerKey::Smaller,
        PhotoAct::Larger => ViewerKey::Larger,
        PhotoAct::Fit => ViewerKey::Fit,
        PhotoAct::Actual => ViewerKey::Actual,
        PhotoAct::TurnLeft => ViewerKey::TurnLeft,
        PhotoAct::TurnRight => ViewerKey::TurnRight,
        PhotoAct::Slideshow => ViewerKey::Slideshow,
        PhotoAct::Facts => ViewerKey::Facts,
        PhotoAct::FullScreen => ViewerKey::FullScreen,
    }
}

impl Controller {
    /// What 보기 ▸ 설정 ▸ 사진 says; `None` before the panes show.
    pub(super) fn photo_settings(&self) -> Option<PhotoSettings> {
        let state = self.state.borrow();
        state.as_ref().map(crate::state::AppState::photo_settings)
    }

    /// The slideshow shows each photo for `seconds` from now on, one of the menu's times.
    pub(super) fn slideshow_chosen(&self, seconds: i32) {
        let Ok(slideshow) = u16::try_from(seconds) else {
            return;
        };
        self.change_photo_settings(|settings| settings.slideshow = slideshow);
        self.change_photo(|_| Vec::new());
    }

    /// Changes what 보기 ▸ 설정 ▸ 사진 says.
    pub(super) fn change_photo_settings(&self, change: impl FnOnce(&mut PhotoSettings)) {
        self.update(|state| {
            let mut settings = state.photo_settings();
            change(&mut settings);
            state.set_photo_settings(settings);
            Vec::new()
        });
    }

    fn slideshow_time(&self) -> Duration {
        let settings = self.photo_settings().unwrap_or_default();
        Duration::from_secs(settings.slideshow.into())
    }

    /// The viewer shows `photos`, in front ([`Effect::ShowPhotos`](crate::state::Effect::ShowPhotos)):
    /// in the window it has, if it is open.
    pub(super) fn show_photos(&self, photos: Photos) {
        let place = &self.photos;
        let number = place.number.get() + 1;
        place.number.set(number);
        if place.open.borrow().is_some() {
            self.change_photo(|viewer| viewer.reopen(number, photos));
            if let Some(window) = place.window() {
                window.window().set_minimized(false);
                window.window().with_winit_window(|winit| {
                    winit.set_minimized(false);
                    winit.focus_window();
                });
            }
            return;
        }
        let Ok(window) = self.new_photo_window() else {
            self.notice(words::photo_window_failed());
            return;
        };
        let (viewer, effects) = Viewer::open(number, photos, self.slideshow_time(), HELD_BYTES);
        let tiles = Rc::new(VecModel::default());
        window.set_tiles(ModelRc::from(tiles.clone()));
        *place.open.borrow_mut() = Some(Open {
            window: window.clone_strong(),
            viewer,
            pixels: None,
            tiles,
            facts: None,
            unseen: false,
        });
        self.change_photo(|_| effects);
        if window.show().is_err() {
            self.close_photos();
            self.notice(words::photo_window_failed());
        }
    }

    /// Makes the viewer's window, as the job panel's own is made: with the look of the main window,
    /// where it was last.
    fn new_photo_window(&self) -> Result<PhotoWindow, slint::PlatformError> {
        let id = self.id;
        let window = ui_bridge::new_photo_window()?;
        ui_bridge::follow_theme(&window);
        let look = self.look.get();
        window.set_theme_choice(theme_number(look.theme));
        window.set_density(density_number(look.density));
        window.set_font_scale(i32::from(look.font_scale.percent()));
        window.invoke_show_theme();
        window.set_keys(ui_bridge::photo_keys(Os::CURRENT));
        window.set_behind(ui_bridge::see_through_pattern());
        window.on_act(move |act| {
            with(id, |c| c.photo_key(key_of(act)));
        });
        window.on_key(move |text, ctrl, shift, alt, meta| {
            let mods = Mods {
                ctrl,
                shift,
                alt,
                meta,
            };
            let key = keys::viewer_key(&text, mods, Os::CURRENT);
            if let Some(key) = key {
                with(id, |c| c.photo_key(key));
            }
            key.is_some()
        });
        window.on_wheel(move |x, y, delta| {
            let (x, y, delta) = (f64::from(x), f64::from(y), f64::from(delta));
            with(id, |c| {
                c.change_photo(|viewer| {
                    viewer.wheel(x, y, delta);
                    Vec::new()
                });
            });
        });
        window.on_dragged(move |x, y| {
            with(id, |c| {
                c.change_photo(|viewer| {
                    viewer.pan(x.into(), y.into());
                    Vec::new()
                });
            });
        });
        window.on_room_changed(move || {
            with(id, |c| c.change_photo(|_| Vec::new()));
        });
        window.window().on_close_requested(move || {
            with(id, Controller::close_photos);
            CloseRequestResponse::HideWindow
        });
        let mut held = HeldKeys::default();
        window.window().on_winit_window_event(move |window, event| {
            held.before(window, event);
            match event {
                WinitEvent::Focused(true) => {
                    with(id, Controller::look_at_system_theme);
                    post(id, Controller::photo_seen);
                }
                // The window knows that it is no longer minimised once this event is through.
                WinitEvent::Occluded(false) => post(id, Controller::photo_seen),
                WinitEvent::Moved(at) => {
                    let corner = (at.x, at.y);
                    with(id, |c| {
                        if let Some(own) = c.photos.window() {
                            c.viewer_moved(own.window(), &c.photos.kept, corner);
                        }
                    });
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| {
                        let own = c.photos.window();
                        let kept = &c.photos.kept;
                        let on = own.and_then(|own| c.viewer_resized(own.window(), kept, size));
                        if let Some(on) = on {
                            c.photo_full_screen_is(on);
                        }
                    });
                    post(id, Controller::photo_seen);
                }
                // The window's scale is another once this event is through.
                WinitEvent::ScaleFactorChanged { .. } => {
                    post(id, |c| c.change_photo(|_| Vec::new()));
                }
                WinitEvent::PinchGesture { delta, .. } => {
                    let delta = *delta;
                    with(id, |c| c.pinch_photo(delta));
                }
                _ => {}
            }
            EventResult::Propagate
        });
        self.place_viewer(window.window(), &self.photos.kept);
        Ok(window)
    }

    /// A key or a button of the viewer.
    pub(super) fn photo_key(&self, key: ViewerKey) {
        self.change_photo(|viewer| viewer.key(key, Instant::now()));
    }

    /// Two fingers on a touchpad moved apart by `delta` of what is between them.
    fn pinch_photo(&self, delta: f64) {
        let Some(window) = self.photos.window() else {
            return;
        };
        let at = (window.get_pointer_x(), window.get_pointer_y());
        self.change_photo(|viewer| {
            viewer.pinch(at.0.into(), at.1.into(), delta);
            Vec::new()
        });
    }

    /// The worker read the photo numbered `index` of the viewer numbered `viewer`.
    pub(super) fn photo_read(&self, viewer: u64, index: usize, read: Read) {
        self.change_photo(|open| open.answered(viewer, index, read, Instant::now()));
    }

    /// The number of the last viewer that was opened.
    pub(super) fn last_viewer(&self) -> u64 {
        self.photos.number.get()
    }

    /// Changes the open viewer by `change`, carries out what it asks, and shows it.
    pub(super) fn change_photo(&self, change: impl FnOnce(&mut Viewer) -> Vec<ViewerEffect>) {
        let every = self.slideshow_time();
        let effects = {
            let mut open = self.photos.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            let window = &open.window;
            open.viewer.room(
                window.get_room_width().into(),
                window.get_room_height().into(),
                window.window().scale_factor().into(),
            );
            open.viewer.set_every(every);
            change(&mut open.viewer)
        };
        for effect in effects {
            match effect {
                ViewerEffect::Read(request) => self.photos.reader.read(request),
                ViewerEffect::StopReading => self.photos.reader.stop(),
                ViewerEffect::FullScreen(on) => {
                    // The window system may tell of its new size at once.
                    if let Some(window) = self.photos.window() {
                        window.window().set_fullscreen(on);
                    }
                }
                ViewerEffect::ScrollFacts { down } => {
                    if let Some(window) = self.photos.window() {
                        window.invoke_scroll_facts(down);
                    }
                }
                ViewerEffect::Close => return self.close_photos(),
            }
        }
        self.draw_photo();
        self.wait_for_photo();
    }

    /// The timer runs until the viewer changes by itself. While the window is minimised nothing
    /// does, and the photo on screen has its whole time once it is seen again.
    fn wait_for_photo(&self) {
        let due = self.photos.open.borrow_mut().as_mut().and_then(|open| {
            let minimized = open.window.window().is_minimized();
            if open.unseen && !minimized {
                open.viewer.seen_again(Instant::now());
            }
            open.unseen = minimized;
            open.viewer.due().filter(|_| !minimized)
        });
        let Some(due) = due else {
            return self.photos.timer.stop();
        };
        let id = self.id;
        let wait = due.saturating_duration_since(Instant::now());
        self.photos
            .timer
            .start(slint::TimerMode::SingleShot, wait, move || {
                with(id, Controller::photo_due);
            });
    }

    /// The time the timer waited for came.
    fn photo_due(&self) {
        let window = self.photos.window();
        if window.is_some_and(|window| window.window().is_minimized()) {
            self.wait_for_photo();
        } else {
            self.change_photo(|viewer| viewer.tick(Instant::now()));
        }
    }

    /// The window may be seen again after it was minimised: its time goes on.
    fn photo_seen(&self) {
        let unseen = self.photos.open.borrow().as_ref().map(|open| open.unseen);
        if unseen == Some(true) {
            self.change_photo(|_| Vec::new());
        }
    }

    /// The window shows what the viewer says.
    fn draw_photo(&self) {
        let mut open = self.photos.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        let window = open.window.clone_strong();
        let viewer = &open.viewer;
        let (number, photos, view) = (viewer.number(), viewer.photos(), viewer.view());
        let name = photos.path().file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        window.set_window_title(words::photo_window_title(&name).into());
        window.set_name(SharedString::from(name.as_ref()));
        window.set_place(words::photo_place(photos.at(), photos.count()).into());
        window.set_several(photos.count() > 1);
        window.set_slideshow(viewer.slideshow());
        window.set_fills_screen(viewer.full_screen());
        window.set_shows_facts(viewer.shows_facts());
        let showing = viewer.showing();
        window.set_reading(matches!(showing, Showing::Reading));
        window.set_shown(matches!(showing, Showing::Photo { .. }));
        match showing {
            // What showed before stays until the window says that the photo is being read.
            Showing::Reading => {
                window.set_message(SharedString::default());
                window.set_moves(false);
            }
            Showing::Photo {
                pixels,
                piece,
                placed,
                loaded,
            } => {
                window.set_see_through(loaded.see_through);
                if open.facts != Some((number, piece.index)) {
                    let facts: Vec<PhotoFact> = words::photo_facts(loaded)
                        .into_iter()
                        .map(|(label, value)| PhotoFact {
                            label: label.into(),
                            value: value.into(),
                        })
                        .collect();
                    window.set_facts(ModelRc::from(Rc::new(VecModel::from(facts))));
                    open.facts = Some((number, piece.index));
                }
                window.set_photo_x(ui_bridge::length(placed.x));
                window.set_photo_y(ui_bridge::length(placed.y));
                window.set_photo_width(ui_bridge::length(placed.width));
                window.set_photo_height(ui_bridge::length(placed.height));
                window.set_zoom(words::photo_zoom(view.zoom()).into());
                window.set_fits(view.fits());
                window.set_moves(view.moves());
                window.set_message(SharedString::default());
                if open.pixels != Some((number, piece)) {
                    let pixels = pixels.clone();
                    open.set_pixels(&pixels, piece);
                }
            }
            Showing::No(why) => {
                open.tiles.set_vec(Vec::new());
                window.set_see_through(false);
                window.set_facts(ModelRc::default());
                window.set_zoom(SharedString::default());
                window.set_moves(false);
                window.set_message(words::no_photo(why).into());
                (open.pixels, open.facts) = (None, None);
            }
        }
    }

    /// The viewer says itself in the language of the run again.
    pub(super) fn reword_photos(&self) {
        if let Some(open) = self.photos.open.borrow_mut().as_mut() {
            ui_bridge::speak(&open.window);
            open.facts = None;
        }
        self.draw_photo();
    }

    /// The photo the viewer shows, while it is open.
    pub(super) fn photo_file(&self) -> Option<VPath> {
        let open = self.photos.open.borrow();
        open.as_ref()
            .map(|open| open.viewer.photos().path().clone())
    }

    /// The viewer closes: its photos go, and what is being read stops.
    pub(super) fn close_photos(&self) {
        self.photos.reader.stop();
        self.photos.timer.stop();
        let Some(open) = self.photos.open.borrow_mut().take() else {
            return;
        };
        // What the photos were read from is not in use any more, unless it opened again by then.
        post(self.id, |c| {
            c.update(|state| {
                if c.photos.window().is_none() {
                    state.photos_closed();
                }
                Vec::new()
            });
        });
        let _ = open.window.hide();
        // One of its own callbacks may have asked: it goes once that is over.
        slint::Timer::single_shot(Duration::ZERO, move || drop(open));
    }

    /// The window system took the viewer's window into the full screen or out of it, or gave it
    /// another size, as it tells with every size.
    pub(super) fn photo_full_screen_is(&self, on: bool) {
        self.change_photo(|viewer| {
            viewer.full_screen_is(on);
            Vec::new()
        });
    }
}

#[cfg(test)]
mod tests {
    use rf_core::{Entry, EntryKind};
    use slint::platform::{Key, WindowEvent};

    use super::super::testkit::{Bench, white};
    use super::*;
    use crate::state::photo::NoPhoto;

    /// A way to close the viewer's window.
    type Close = fn(&Bench, &PhotoWindow);

    const NAMES: [&str; 3] = ["1.png", "2.jpg", "3.gif"];

    /// What the settings keep now.
    fn settings(bench: &Bench) -> crate::settings::Settings {
        bench.controller().snapshot().expect("the panes show").0
    }

    /// A main window whose left folder has three pictures, and the folder it lives in, on the
    /// testing backend the test has set up.
    fn bench() -> (Bench, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        std::fs::create_dir(&left).expect("a folder");
        std::fs::create_dir(&right).expect("a folder");
        let entries = NAMES.map(|name| Entry::new(name, EntryKind::File));
        let bench = Bench::new(dir.path(), &left, &right, &entries, (1280.0, 800.0));
        (bench, dir)
    }

    /// The viewer opens with the pictures; its window.
    fn opened(bench: &Bench) -> PhotoWindow {
        bench.open_photos(&NAMES);
        bench.photo_window().expect("the viewer is open")
    }

    fn press(window: &PhotoWindow, key: impl Into<SharedString>) {
        let text = key.into();
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    }

    /// The size of the picture the window has; nothing without one.
    fn pixels(window: &PhotoWindow) -> (u32, u32) {
        let tile = window.get_tiles().row_data(0);
        tile.map_or((0, 0), |tile| {
            let size = tile.pixels.size();
            (size.width, size.height)
        })
    }

    /// What the viewer says: the photo's name, its place in the list and why it does not show.
    fn says(window: &PhotoWindow) -> [String; 3] {
        [window.get_name(), window.get_place(), window.get_message()].map(Into::into)
    }

    #[test]
    fn the_viewer_shows_each_photo_as_it_is_read() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench();
        let window = opened(&bench);
        assert!(window.window().is_visible());
        assert_eq!(says(&window), ["1.png", "1 / 3", ""]);
        assert!(window.get_window_title().starts_with("1.png"));
        assert!(window.get_reading() && !window.get_shown() && window.get_several());

        bench.photo_is_read(0, 200, 100);
        assert!(!window.get_reading() && window.get_shown() && window.get_fits());
        assert_eq!(pixels(&window), (200, 100));
        assert_eq!(
            (window.get_photo_width(), window.get_photo_height()),
            (200.0, 100.0)
        );
        assert_eq!(window.get_zoom(), "100%");
        // In the middle of its room.
        let middle = window.get_photo_x() + window.get_photo_width() / 2.0;
        assert!((middle - window.get_room_width() / 2.0).abs() < 0.01);

        // The keys and the buttons do the same.
        press(&window, Key::RightArrow);
        assert_eq!(says(&window), ["2.jpg", "2 / 3", ""]);
        assert!(window.get_reading());
        bench.photo_came(1, Err(NoPhoto::Unavailable));
        assert_eq!(says(&window)[2], words::no_photo(NoPhoto::Unavailable));
        assert!(!window.get_shown() && !window.get_reading());
        assert_eq!(pixels(&window), (0, 0));
        window.invoke_act(PhotoAct::Previous);
        assert_eq!(says(&window), ["1.png", "1 / 3", ""]);
        assert!(window.get_shown());
        window.invoke_act(PhotoAct::TurnRight);
        assert_eq!(pixels(&window), (100, 200));
        window.invoke_act(PhotoAct::Larger);
        assert_eq!(window.get_zoom(), "125%");
        bench.finish();
    }

    #[test]
    fn another_opening_goes_on_in_the_window_that_is_open() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench();
        let window = opened(&bench);
        window.invoke_act(PhotoAct::Facts);
        let first = bench.controller().last_viewer();
        bench.open_photos(&["2.jpg", "3.gif"]);
        let same = bench.photo_window().expect("it is open");
        assert!(std::ptr::eq(same.window(), window.window()));
        assert_eq!(says(&window), ["2.jpg", "1 / 2", ""]);
        assert!(window.get_shows_facts());
        // An answer for the first is none for this one.
        bench.controller().photo_read(first, 0, Ok(white(9, 9)));
        assert!(window.get_reading());
        bench.photo_is_read(0, 40, 30);
        assert_eq!(pixels(&window), (40, 30));
        // The same photo of another list is another photo: its pixels are set anew.
        bench.open_photos(&["3.gif"]);
        bench.photo_is_read(0, 50, 30);
        assert_eq!(pixels(&window), (50, 30));
        bench.finish();
    }

    #[test]
    fn the_viewer_closes_with_its_window() {
        i_slint_backend_testing::init_no_event_loop();
        let ways: [(&str, Close); 5] = [
            ("the main window hides or closes", |b, _| {
                b.controller().hide_window();
            }),
            ("the app ends", |b, _| b.controller().close_for_end()),
            ("it goes behind the tray icon", |b, _| b.to_tray()),
            // The first ends the slideshow.
            ("Esc", |_, window| {
                press(window, Key::Escape);
                assert!(!window.get_slideshow() && window.window().is_visible());
                press(window, Key::Escape);
            }),
            ("its close button", |_, window| {
                window.window().dispatch_event(WindowEvent::CloseRequested);
            }),
        ];
        for (way, close) in ways {
            let (bench, _dir) = bench();
            let window = opened(&bench);
            bench.photo_is_read(0, 20, 10);
            window.invoke_act(PhotoAct::Slideshow);
            close(&bench, &window);
            assert!(bench.photo_window().is_none(), "{way}");
            assert!(!window.window().is_visible(), "{way}");
            assert!(!bench.controller().photos.timer.running(), "{way}");
            // What was still being read comes to nothing, and it opens again.
            bench.photo_is_read(1, 20, 10);
            assert!(bench.photo_window().is_none(), "{way}");
            bench.finish();
        }
    }

    #[test]
    fn the_viewer_has_the_look_of_the_app_and_keeps_its_place() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench();
        bench.window.invoke_theme_chosen(2);
        let window = opened(&bench);
        assert_eq!(window.get_theme_choice(), 2);
        bench.window.invoke_theme_chosen(1);
        bench.window.invoke_density_chosen(2);
        bench.window.invoke_font_scale_chosen(130);
        let look = (
            window.get_theme_choice(),
            window.get_density(),
            window.get_font_scale(),
        );
        assert_eq!(look, (1, 2, 130));

        let c = bench.controller();
        let (own, kept) = (window.window(), &c.photos.kept);
        c.viewer_moved(own, kept, (30, 40));
        c.viewer_resized(own, kept, slint::LogicalSize::new(800.0, 600.0));
        c.close_photos();
        let place = settings(&bench).photo_window_place();
        assert_eq!(
            (place.position, place.size),
            (Some((30, 40)), Some((800, 600)))
        );
        // The next one opens there, as large.
        let window = opened(&bench);
        let size = window
            .window()
            .size()
            .to_logical(window.window().scale_factor());
        assert_eq!((size.width, size.height), (800.0, 600.0));
        bench.finish();
    }

    #[test]
    fn the_menu_sets_what_the_viewer_does() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench();
        assert_eq!(settings(&bench).photos, PhotoSettings::default());
        bench.window.invoke_command("toggle-photos-on-open".into());
        assert!(settings(&bench).photos.on_open);
        let window = opened(&bench);
        for index in 0..2 {
            bench.photo_is_read(index, 20, 10);
        }
        window.invoke_act(PhotoAct::Slideshow);
        assert!(window.get_slideshow());
        // The timer waits for the new time at once.
        bench.controller().slideshow_chosen(10);
        assert_eq!(settings(&bench).photos.slideshow, 10);
        let waits = bench.controller().photos.timer.interval();
        assert!(waits > Duration::from_secs(8), "{waits:?}");
        bench.finish();
    }

    #[test]
    fn a_long_photo_shows_in_pieces() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench();
        let window = opened(&bench);
        let long = photo::LONGEST_PIECE * 2;
        bench.photo_is_read(0, 4, long);
        let tiles = |window: &PhotoWindow| window.get_tiles().iter().collect::<Vec<_>>();
        let down = tiles(&window);
        assert_eq!(down.len(), 3);
        let whole = |length: f32| (length - 1.0).abs() < 1e-6;
        assert!(down.iter().all(|tile| tile.x == 0.0 && whole(tile.width)));
        assert!(down[0].y == 0.0 && down[1].y < 0.5 && down[2].y > 0.9);
        assert!((down[2].y + down[2].height - 1.0).abs() < 1e-6);
        window.invoke_act(PhotoAct::TurnLeft);
        assert!(tiles(&window).iter().all(|tile| whole(tile.height)));
        bench.finish();
    }

    #[test]
    fn a_minimised_viewer_stands_still_and_comes_back() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench();
        let window = opened(&bench);
        for index in 0..3 {
            bench.photo_is_read(index, 20, 10);
        }
        window.invoke_act(PhotoAct::Slideshow);
        let c = bench.controller();
        assert!(c.photos.timer.running());
        window.window().set_minimized(true);
        c.photo_due();
        assert!(!c.photos.timer.running());
        assert_eq!(says(&window)[1], "1 / 3");
        window.window().set_minimized(false);
        c.photo_seen();
        assert!(c.photos.timer.running());
        assert_eq!(says(&window)[1], "1 / 3");
        // Another photo of the main window brings it up.
        window.window().set_minimized(true);
        bench.open_photos(&["2.jpg"]);
        assert!(!window.window().is_minimized());
        bench.finish();
    }
}
