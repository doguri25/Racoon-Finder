//! The window of the PDF viewer (VIEW-05, [`PdfWindow`]): the controller of a main window keeps
//! one, and opens it with a file ([`Effect::ShowPdf`](crate::state::Effect::ShowPdf)).
//!
//! What the viewer does is [`PdfViewer`]'s to say. Every key, button and answer of the worker goes
//! through [`Controller::change_pdf`], which gives the viewer the room its window has now, carries
//! out what it asks, and shows it.
//!
//! The window closes with its main window, as the app ends, and as the main window hides behind the
//! tray icon. Its file is let go then, and its password with it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_core::{Os, VPath};
use rf_platform::print::{PRINTS, Prints};
use rf_preview::pdf::{Heading, PageSize};
use rf_vfs::{CancelToken, Vfs};
use slint::winit_030::winit::event::WindowEvent as WinitEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor as _};
use slint::{
    CloseRequestResponse, ComponentHandle as _, Image, Model as _, ModelRc, SharedString, VecModel,
};

use super::composed::Composed;
use super::held_keys::HeldKeys;
use super::persist::{WindowKept, density_number, theme_number};
use super::{Controller, post, with};
use crate::file_reader::FileReader;
use crate::keys::{self, Mods, PdfKey};
use crate::pdf::OpenPdf;
use crate::settings::PdfSettings;
use crate::state::finding::{Tally, Wording};
use crate::state::pdf_pictures::{Pixels, Shown, small_size};
use crate::state::pdf_sheet::{Area, Fit, Room};
use crate::state::pdf_viewer::{
    Bar, Note, PageView, PdfEffect, PdfViewer, Press, Showing, Side, Told, Under,
};
use crate::state::{AppState, ClipboardWork, DOUBLE_CLICK, PickedIn};
use crate::ui_bridge::length;
use crate::windows::WindowId;
use crate::{
    PdfAct, PdfArea, PdfHeadingView, PdfPageView, PdfPicture, PdfShown, PdfSmallView, PdfUnder,
    PdfWindow, ui_bridge, words,
};

mod print;

/// How far apart the presses of a double click are at most, in logical pixels.
const SAME_PLACE: f32 = 5.0;
/// How far beside the screen a page reaches at most, in logical pixels: its edge is not to be seen
/// there.
const BESIDE: f64 = 8.0;

/// The PDF viewer of a main window: its window while it is open, and what outlasts that.
pub(super) struct PdfPlace {
    open: RefCell<Option<Open>>,
    reader: FileReader<OpenPdf>,
    /// What stops the printing, while one goes on.
    printing: RefCell<Option<CancelToken>>,
    /// Where the window was, which every window shares: the settings keep one place.
    pub(super) kept: Rc<RefCell<WindowKept>>,
    /// What the reader tells: the tests have no event loop that would bring it, and take it here.
    #[cfg(test)]
    heard: std::sync::mpsc::Receiver<(u64, Told)>,
}

struct Open {
    window: PdfWindow,
    viewer: PdfViewer,
    /// The pages on the screen and their pictures, a row for each, and what of them is there.
    pages: Rc<VecModel<PdfPageView>>,
    pictures: Rc<VecModel<PdfPicture>>,
    shown: Vec<ShownPage>,
    /// The outline the list at the side has.
    headings: Option<Arc<[Heading]>>,
    /// The list of the small pages: the pages it is of, and the numbers of the pictures in it.
    small: Rc<VecModel<PdfSmallView>>,
    small_of: Option<Arc<[PageSize]>>,
    small_numbers: BTreeMap<usize, u64>,
    presses: Presses,
}

/// A page on the screen, and the numbers of its pictures there.
#[derive(Clone, Copy, Debug)]
struct ShownPage {
    page: usize,
    whole: Option<u64>,
    part: Option<u64>,
}

/// The last press of the button: when and where, and how many there were at that place.
#[derive(Clone, Copy, Debug, Default)]
struct Presses {
    last: Option<(Instant, f32, f32)>,
    count: u8,
}

impl Presses {
    /// The button was pressed at (`x`, `y`): what this makes of the presses before. It is told as it
    /// comes, and not when the button is let go, so that a drag can go on by words or lines.
    fn press(&mut self, x: f32, y: f32) -> Press {
        let now = Instant::now();
        let goes_on = self.last.is_some_and(|(at, from_x, from_y)| {
            let near = (from_x - x).abs() < SAME_PLACE && (from_y - y).abs() < SAME_PLACE;
            near && now.duration_since(at) < DOUBLE_CLICK
        });
        self.last = Some((now, x, y));
        self.count = if goes_on { self.count % 3 + 1 } else { 1 };
        match self.count {
            2 => Press::Twice,
            3 => Press::Thrice,
            _ => Press::Once,
        }
    }
}

/// The field that has the keys while it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Find,
    Page,
    Password { wrong: bool },
}

fn field_of(viewer: &PdfViewer) -> Option<Field> {
    match (viewer.showing(), viewer.bar()) {
        (Showing::Password { wrong }, _) => Some(Field::Password { wrong }),
        (_, Some(Bar::Find)) => Some(Field::Find),
        (_, Some(Bar::Page)) => Some(Field::Page),
        (_, None) => None,
    }
}

impl Open {
    /// Gives the viewer the room its window has now.
    fn fit(&mut self) {
        let window = &self.window;
        self.viewer.set_room(Room {
            width: window.get_room_width().into(),
            height: window.get_room_height().into(),
            dots: window.window().scale_factor().into(),
        });
    }

    /// The window shows `views`. A picture that is there already is left alone: the graphics card
    /// would be given it again.
    fn set_pages(&mut self, views: Vec<PageView>, room: Room) {
        let stays = |page: usize| views.iter().any(|view| view.page == page);
        for row in (0..self.shown.len()).rev() {
            if !stays(self.shown[row].page) {
                self.shown.remove(row);
                self.pages.remove(row);
                self.pictures.remove(row);
            }
        }
        for (row, view) in views.into_iter().enumerate() {
            let is_there = self.shown.get(row).is_some_and(|it| it.page == view.page);
            if !is_there {
                let none = ShownPage {
                    page: view.page,
                    whole: None,
                    part: None,
                };
                self.shown.insert(row, none);
                self.pages.insert(row, PdfPageView::default());
                self.pictures.insert(row, PdfPicture::default());
            }
            let shown = &mut self.shown[row];
            let whole = view.whole.as_ref().map(|(_, number, _)| *number);
            let part = view.part.as_ref().map(|(_, number, _)| *number);
            if (shown.whole, shown.part) != (whole, part) {
                let before = self.pictures.row_data(row).unwrap_or_default();
                let picture = |picture: &Option<(Pixels, u64, Shown)>, had, before| match picture {
                    Some((_, number, _)) if had == Some(*number) => before,
                    Some((pixels, ..)) => Image::from_rgba8(pixels.clone()),
                    None => Image::default(),
                };
                let pictures = PdfPicture {
                    whole: picture(&view.whole, shown.whole, before.whole),
                    part: picture(&view.part, shown.part, before.part),
                };
                self.pictures.set_row_data(row, pictures);
                (shown.whole, shown.part) = (whole, part);
            }
            let before = self.pages.row_data(row).unwrap_or_default();
            let view = page_view(view, &before, room);
            if view != before {
                self.pages.set_row_data(row, view);
            }
        }
    }

    /// The lists at the side show the outline and the small pages of the open file.
    fn set_side(&mut self) {
        let (window, viewer) = (&self.window, &self.viewer);
        let headings = viewer.headings();
        let is_same = |had: &Arc<[Heading]>| Arc::ptr_eq(had, headings);
        if !self.headings.as_ref().is_some_and(is_same) {
            let rows: Vec<PdfHeadingView> = headings.iter().map(heading_view).collect();
            window.set_headings(ModelRc::from(Rc::new(VecModel::from(rows))));
            self.headings = Some(Arc::clone(headings));
        }
        let side = viewer.side();
        window.set_side_shows(side.is_some());
        window.set_side_outline(side == Some(Side::Outline));
        window.set_heading(viewer.heading().map_or(-1, row_number));
        window.set_page(viewer.place().map_or(0, |(page, _)| row_number(page)));
        if side == Some(Side::Pages) {
            self.set_small();
        }
    }

    fn set_small(&mut self) {
        let sizes = self.viewer.sizes();
        let is_same = |had: &Arc<[PageSize]>| sizes.is_some_and(|now| Arc::ptr_eq(had, now));
        if !self.small_of.as_ref().is_some_and(is_same) {
            let sizes = sizes.cloned().unwrap_or_default();
            let rows: Vec<PdfSmallView> = sizes.iter().enumerate().map(small_view).collect();
            self.small.set_vec(rows);
            self.small_of = Some(sizes);
            self.small_numbers.clear();
        }
        let number = |page: usize| self.viewer.small(page).map(|(_, number)| number);
        let gone = |(page, had): (&usize, &u64)| (number(*page) != Some(*had)).then_some(*page);
        let gone: Vec<usize> = self.small_numbers.iter().filter_map(gone).collect();
        for page in gone {
            self.small_numbers.remove(&page);
            self.set_small_picture(page, Image::default());
        }
        for page in self.viewer.listed() {
            let small = self.viewer.small(page);
            let Some((pixels, number)) = small else {
                continue;
            };
            if self.small_numbers.get(&page) != Some(&number) {
                self.set_small_picture(page, Image::from_rgba8(pixels.clone()));
                self.small_numbers.insert(page, number);
            }
        }
    }

    fn set_small_picture(&self, page: usize, picture: Image) {
        if let Some(view) = self.small.row_data(page) {
            self.small
                .set_row_data(page, PdfSmallView { picture, ..view });
        }
    }

    /// The window shows what is under the pointer.
    fn point(&self) {
        let window = &self.window;
        let (x, y) = (window.get_pointer_x(), window.get_pointer_y());
        let (x, y) = (f64::from(x), f64::from(y));
        window.set_under(match self.viewer.under(x, y) {
            Under::Nothing => PdfUnder::Nothing,
            Under::Letters => PdfUnder::Letters,
            Under::Link => PdfUnder::Link,
        });
        let address = self.viewer.address_at(x, y);
        window.set_address(address.unwrap_or_default().into());
    }
}

/// The number of a row for the window; the last there is for one past all.
fn row_number(row: usize) -> i32 {
    i32::try_from(row).unwrap_or(i32::MAX)
}

fn heading_view(heading: &Heading) -> PdfHeadingView {
    PdfHeadingView {
        title: heading.title.as_str().into(),
        level: heading.level.into(),
        leads: heading.to.is_some(),
    }
}

fn small_view((page, size): (usize, &PageSize)) -> PdfSmallView {
    let (width, height) = small_size(*size);
    PdfSmallView {
        number: words::pdf_page_name(page).into(),
        picture: Image::default(),
        width: length(width),
        height: length(height),
    }
}

/// As much of `area` as is on a screen of `room`, or a little beside it: the software renderer
/// counts pixels up to 32,767.
fn cut(area: Area, room: Room) -> PdfArea {
    let side = |from: f64, long: f64, room: f64| {
        let begin = from.max(-BESIDE);
        let end = (from + long).min(room + BESIDE);
        (length(begin), length((end - begin).max(0.0)))
    };
    let (x, width) = side(area.x, area.width, room.width);
    let (y, height) = side(area.y, area.height, room.height);
    PdfArea {
        x,
        y,
        width,
        height,
    }
}

fn shown_view(shown: Shown) -> PdfShown {
    let pixels = |count: u32| i32::try_from(count).unwrap_or(i32::MAX);
    let Shown { area, clip } = shown;
    PdfShown {
        area: PdfArea {
            x: length(area.x),
            y: length(area.y),
            width: length(area.width),
            height: length(area.height),
        },
        left: pixels(clip.left),
        top: pixels(clip.top),
        wide: pixels(clip.width),
        high: pixels(clip.height),
    }
}

/// `view` for the window, in the lists of the areas that `before` has.
fn page_view(view: PageView, before: &PdfPageView, room: Room) -> PdfPageView {
    let areas = |areas: Vec<Area>, before: &ModelRc<PdfArea>| {
        refilled(before, areas.into_iter().map(|area| cut(area, room)))
    };
    let picture = |picture: Option<(Pixels, u64, Shown)>| {
        picture.map_or_else(PdfShown::default, |(_, _, shown)| shown_view(shown))
    };
    PdfPageView {
        name: words::pdf_page_name(view.page).into(),
        words: view.words.into(),
        trouble: view
            .trouble
            .map(words::no_pdf_page)
            .unwrap_or_default()
            .into(),
        area: cut(view.area, room),
        whole: picture(view.whole),
        part: picture(view.part),
        marks: areas(view.marks, &before.marks),
        current: areas(view.current, &before.current),
        picked: areas(view.picked, &before.picked),
    }
}

/// The list `before` with `areas` in it: what shows there is moved, and not made anew.
fn refilled(before: &ModelRc<PdfArea>, areas: impl Iterator<Item = PdfArea>) -> ModelRc<PdfArea> {
    let mut areas = areas.peekable();
    let Some(list) = before.as_any().downcast_ref::<VecModel<PdfArea>>() else {
        return match areas.peek() {
            Some(_) => ModelRc::from(Rc::new(VecModel::from_iter(areas))),
            None => before.clone(),
        };
    };
    let mut count = 0;
    for area in areas {
        match list.row_data(count) {
            Some(had) if had == area => {}
            Some(_) => list.set_row_data(count, area),
            None => list.push(area),
        }
        count += 1;
    }
    while list.row_count() > count {
        list.remove(list.row_count() - 1);
    }
    before.clone()
}

impl PdfPlace {
    /// The viewer of the window `id`, closed; it reads files as `vfs` does, and opens where `kept`
    /// says.
    pub(super) fn new(id: WindowId, vfs: Vfs, kept: Rc<RefCell<WindowKept>>) -> PdfPlace {
        #[cfg(test)]
        let (tell, heard) = std::sync::mpsc::channel();
        PdfPlace {
            open: RefCell::new(None),
            reader: FileReader::new(vfs, move |file, told: Told| {
                #[cfg(test)]
                let _ = tell.send((file, told.clone()));
                post(id, move |c| c.pdf_told(file, told));
            }),
            printing: RefCell::new(None),
            kept,
            #[cfg(test)]
            heard,
        }
    }

    /// The window, while the viewer is open.
    pub(super) fn window(&self) -> Option<PdfWindow> {
        let open = self.open.borrow();
        open.as_ref().map(|open| open.window.clone_strong())
    }
}

/// What the viewer's button `act` does: the same as its key.
fn key_of(act: PdfAct) -> PdfKey {
    match act {
        PdfAct::GoToPage => PdfKey::GoToPage,
        PdfAct::Smaller => PdfKey::Smaller,
        PdfAct::Larger => PdfKey::Larger,
        PdfAct::FitWidth => PdfKey::FitWidth,
        PdfAct::FitPage => PdfKey::FitPage,
        PdfAct::Pairs => PdfKey::Pairs,
        PdfAct::Side => PdfKey::Side,
        PdfAct::Copy => PdfKey::Copy,
        PdfAct::Print => PdfKey::Print,
        PdfAct::Find => PdfKey::Find,
        PdfAct::FindNext => PdfKey::FindNext,
        PdfAct::FindPrevious => PdfKey::FindPrevious,
        PdfAct::Reload => PdfKey::Reload,
        PdfAct::FullScreen => PdfKey::FullScreen,
        PdfAct::CloseBar => PdfKey::Back,
    }
}

impl Controller {
    /// The viewer shows the file `path`, in front: in the window it has, if it is open.
    pub(super) fn show_pdf(&self, path: VPath) {
        if let Some(window) = self.pdf.window() {
            self.change_pdf(|viewer| viewer.reopen(path));
            window.invoke_focus_pages();
            window.window().set_minimized(false);
            window.window().with_winit_window(|winit| {
                winit.set_minimized(false);
                winit.focus_window();
            });
            return;
        }
        let Ok(window) = self.new_pdf_window() else {
            self.pdf_is_closed();
            self.notice(words::pdf_window_failed());
            return;
        };
        let settings = self.state.borrow().as_ref().map(AppState::pdf_settings);
        let (viewer, effects) = PdfViewer::open(path, settings.unwrap_or_default());
        let (pages, pictures) = (Rc::new(VecModel::default()), Rc::new(VecModel::default()));
        let small = Rc::new(VecModel::default());
        window.set_pages(ModelRc::from(pages.clone()));
        window.set_pictures(ModelRc::from(pictures.clone()));
        window.set_small_pages(ModelRc::from(small.clone()));
        *self.pdf.open.borrow_mut() = Some(Open {
            window: window.clone_strong(),
            viewer,
            pages,
            pictures,
            shown: Vec::new(),
            headings: None,
            small,
            small_of: None,
            small_numbers: BTreeMap::new(),
            presses: Presses::default(),
        });
        self.change_pdf(|_| effects);
        if window.show().is_err() {
            self.close_pdf();
            self.notice(words::pdf_window_failed());
        }
    }

    /// Makes the viewer's window, as the photo viewer's is made.
    fn new_pdf_window(&self) -> Result<PdfWindow, slint::PlatformError> {
        let window = ui_bridge::new_pdf_window()?;
        ui_bridge::follow_theme(&window);
        let look = self.look.get();
        window.set_theme_choice(theme_number(look.theme));
        window.set_density(density_number(look.density));
        window.set_font_scale(i32::from(look.font_scale.percent()));
        window.invoke_show_theme();
        window.set_keys(ui_bridge::pdf_keys(Os::CURRENT));
        window.set_prints(PRINTS != Prints::Nothing);
        self.take_pdf_keys(&window);
        self.take_pdf_pointer(&window);
        self.take_pdf_side(&window);
        self.follow_pdf_window(&window);
        self.place_viewer(window.window(), &self.pdf.kept);
        Ok(window)
    }

    /// The keys, the buttons and the fields in `window` are the viewer's.
    fn take_pdf_keys(&self, window: &PdfWindow) {
        let id = self.id;
        window.on_act(move |act| {
            with(id, |c| c.pdf_key(key_of(act)));
        });
        window.on_key(move |text, ctrl, shift, alt, meta, in_field| {
            let mods = Mods {
                ctrl,
                shift,
                alt,
                meta,
            };
            let key = if in_field {
                keys::pdf_field_key(&text, mods, Os::CURRENT)
            } else {
                keys::pdf_key(&text, mods, Os::CURRENT)
            };
            if let Some(key) = key {
                with(id, |c| c.pdf_key(key));
            }
            key.is_some()
        });
        window.on_find_changed(move |text, regex, exact_case| {
            let wording = Wording {
                text: text.into(),
                regex,
                exact_case,
            };
            with(id, |c| c.change_pdf(|viewer| viewer.find(wording)));
        });
        window.on_page_chosen(move |text| {
            with(id, |c| c.move_pdf(|viewer| viewer.go_to_page(&text)));
        });
        window.on_password_given(move |password| {
            with(id, |c| {
                c.change_pdf(|viewer| viewer.unlock(password.into()));
            });
        });
        window.on_note_seen(move || {
            with(id, |c| c.move_pdf(PdfViewer::note_seen));
        });
        window.on_printing_stopped(move || {
            with(id, Controller::stop_printing);
        });
    }

    /// The wheel, the pointer and the bars in `window` are the viewer's.
    fn take_pdf_pointer(&self, window: &PdfWindow) {
        let id = self.id;
        window.on_wheel(move |x, y| {
            with(id, |c| {
                c.move_pdf(|viewer| viewer.wheel(x.into(), y.into()));
            });
        });
        window.on_wheel_zoom(move |delta, x, y| {
            with(id, |c| {
                c.change_pdf(|viewer| viewer.wheel_zoom(delta.into(), x.into(), y.into()));
            });
        });
        window.on_hovered(move |_, _| {
            with(id, |c| {
                if let Some(open) = &*c.pdf.open.borrow() {
                    open.point();
                }
            });
        });
        window.on_pressed(move |x, y, more| {
            with(id, |c| {
                let press = {
                    let mut open = c.pdf.open.borrow_mut();
                    open.as_mut().map(|open| open.presses.press(x, y))
                };
                let press = press.filter(|_| !more).unwrap_or(Press::Once);
                c.move_pdf(|viewer| viewer.press(x.into(), y.into(), more, press));
            });
        });
        window.on_dragged(move |x, y| {
            with(id, |c| {
                c.move_pdf(|viewer| viewer.drag(x.into(), y.into()));
            });
        });
        window.on_released(move |x, y| {
            with(id, |c| {
                c.move_pdf(|viewer| viewer.release(x.into(), y.into()));
            });
        });
        window.on_bar_moved(move |at| {
            with(id, |c| c.move_pdf(|viewer| viewer.bar_to(at.into())));
        });
        window.on_across_moved(move |at| {
            with(id, |c| c.move_pdf(|viewer| viewer.bar_across_to(at.into())));
        });
    }

    /// The lists at the side of `window` are the viewer's.
    fn take_pdf_side(&self, window: &PdfWindow) {
        let id = self.id;
        let row = |index: i32| usize::try_from(index).unwrap_or(0);
        window.on_side_chosen(move |outline| {
            let side = if outline { Side::Outline } else { Side::Pages };
            with(id, |c| c.move_pdf(|viewer| viewer.choose_side(side)));
        });
        window.on_heading_picked(move |index| {
            with(id, |c| {
                c.move_pdf(|viewer| viewer.go_to_heading(row(index)));
            });
        });
        window.on_page_picked(move |index| {
            with(id, |c| {
                c.move_pdf(|viewer| viewer.go_to(row(index)));
            });
        });
        window.on_listed(move |first, count| {
            let pages = row(first)..row(first.saturating_add(count));
            with(id, |c| c.move_pdf(|viewer| viewer.list(pages)));
        });
    }

    /// The viewer follows what becomes of `window`: its size, its place, its end.
    fn follow_pdf_window(&self, window: &PdfWindow) {
        let id = self.id;
        window.on_room_changed(move || {
            with(id, |c| c.move_pdf(|_| {}));
        });
        window.window().on_close_requested(move || {
            with(id, Controller::close_pdf);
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
                    post(id, |c| c.change_pdf(PdfViewer::look_again));
                }
                WinitEvent::Moved(at) => {
                    let corner = (at.x, at.y);
                    with(id, |c| {
                        if let Some(own) = c.pdf.window() {
                            c.viewer_moved(own.window(), &c.pdf.kept, corner);
                        }
                    });
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| {
                        let own = c.pdf.window();
                        let kept = &c.pdf.kept;
                        let on = own.and_then(|own| c.viewer_resized(own.window(), kept, size));
                        if let Some(on) = on {
                            c.move_pdf(|viewer| viewer.full_screen_is(on));
                        }
                    });
                }
                // The window's scale is another once this event is through.
                WinitEvent::ScaleFactorChanged { .. } => {
                    post(id, |c| c.move_pdf(|_| {}));
                }
                WinitEvent::PinchGesture { delta, .. } => {
                    let delta = *delta;
                    with(id, |c| {
                        let Some(own) = c.pdf.window() else {
                            return;
                        };
                        let (x, y) = (own.get_pointer_x(), own.get_pointer_y());
                        c.change_pdf(|viewer| viewer.pinch(delta, x.into(), y.into()));
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    /// A key or a button of the viewer.
    pub(super) fn pdf_key(&self, key: PdfKey) {
        self.change_pdf(|viewer| viewer.key(key));
        // What is written there already is to be replaced. There is no field while no page shows.
        if let Some(window) = self.pdf.window() {
            match key {
                PdfKey::Find if window.get_finds() => window.invoke_focus_find(),
                PdfKey::GoToPage if window.get_asks_page() => window.invoke_focus_page(),
                _ => {}
            }
        }
    }

    /// The worker told `told` of the file numbered `file`.
    pub(super) fn pdf_told(&self, file: u64, told: Told) {
        // Of a file that is not open any more.
        if file == self.pdf.reader.file() {
            self.change_pdf(|viewer| viewer.told(told));
        }
    }

    /// What was picked is on the clipboard, or it is not.
    pub(super) fn pdf_copied(&self, done: bool) {
        self.move_pdf(|viewer| viewer.copied(done));
    }

    /// Changes the open viewer by `change`, which asks for nothing itself.
    fn move_pdf(&self, change: impl FnOnce(&mut PdfViewer)) {
        self.change_pdf(|viewer| {
            change(viewer);
            Vec::new()
        });
    }

    /// Changes the open viewer by `change`, carries out what it asks, and shows it.
    pub(super) fn change_pdf(&self, change: impl FnOnce(&mut PdfViewer) -> Vec<PdfEffect>) {
        let (effects, field, settings) = {
            let mut open = self.pdf.open.borrow_mut();
            let Some(open) = open.as_mut() else {
                return;
            };
            let before = (field_of(&open.viewer), open.viewer.settings());
            open.fit();
            let mut effects = change(&mut open.viewer);
            effects.extend(open.viewer.wants());
            (effects, before.0, before.1)
        };
        for effect in effects {
            match effect {
                PdfEffect::Open(password) => {
                    let path = {
                        let open = self.pdf.open.borrow();
                        open.as_ref().map(|open| open.viewer.path().clone())
                    };
                    if let Some(path) = path {
                        self.pdf.reader.open(path, password);
                    }
                }
                PdfEffect::Ask(ask) => self.pdf.reader.ask(ask),
                PdfEffect::Clipboard(text) => {
                    let work = ClipboardWork::PutPicked(PickedIn::Pdf, text);
                    if !self.clipper.submit(work) {
                        post(self.id, |c| c.pdf_copied(false));
                    }
                }
                // The system may tell the window something at once.
                PdfEffect::Print(file) => {
                    post(self.id, |c| c.print_pdf(file));
                }
                PdfEffect::FullScreen(on) => {
                    // The window system may tell of its new size at once.
                    if let Some(window) = self.pdf.window() {
                        window.window().set_fullscreen(on);
                    }
                }
                PdfEffect::Keep(now) => self.keep_pdf_settings(settings, now),
                PdfEffect::Close => return self.close_pdf(),
            }
        }
        self.draw_pdf(field);
    }

    /// The settings keep what is another in `now` than it was `before`, and only that: another
    /// window may have changed the rest since this viewer opened.
    fn keep_pdf_settings(&self, before: PdfSettings, now: PdfSettings) {
        self.update(|state| {
            let mut kept = state.pdf_settings();
            if now.zoom != before.zoom {
                kept.zoom = now.zoom;
            }
            if now.two_pages != before.two_pages {
                kept.two_pages = now.two_pages;
            }
            if now.side != before.side {
                kept.side = now.side;
            }
            state.set_pdf_settings(kept);
            Vec::new()
        });
    }

    /// The window shows what the viewer says; the keys go to the field that opened since `before`,
    /// or back to the pages.
    fn draw_pdf(&self, before: Option<Field>) {
        let mut open = self.pdf.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        let window = open.window.clone_strong();
        draw_facts(&window, &open.viewer);
        let room = Room {
            width: window.get_room_width().into(),
            height: window.get_room_height().into(),
            dots: 1.0,
        };
        let pages = open.viewer.pages();
        open.set_pages(pages, room);
        open.set_side();
        open.point();

        let viewer = &open.viewer;
        let note = viewer.note();
        window.set_note(note.map(words::pdf_note).unwrap_or_default().into());
        window.set_note_passes(note.is_some_and(Note::passes));
        window.set_note_reloads(note == Some(&Note::Changed));
        window.set_note_stops(matches!(note, Some(Note::Printing(..))));
        let wording = viewer.wording();
        if window.get_find_text() != wording.text.as_str() {
            window.set_find_text(wording.text.as_str().into());
        }
        window.set_regex(wording.regex);
        window.set_exact_case(wording.exact_case);
        let tally = viewer.tally();
        window.set_wrong(matches!(tally, Tally::Wrong | Tally::None));
        window.set_tally(words::text_tally(tally).into());
        window.set_finds(viewer.bar() == Some(Bar::Find));
        window.set_asks_page(viewer.bar() == Some(Bar::Page));
        let field = field_of(viewer);
        if field != before {
            match field {
                Some(Field::Find) => window.invoke_focus_find(),
                Some(Field::Page) => window.invoke_focus_page(),
                Some(Field::Password { .. }) => window.invoke_focus_password(),
                None => window.invoke_focus_pages(),
            }
        }
        // The list that had the keys is gone, and nothing else would hear them.
        if window.get_side_focused() && !window.get_side_shows() {
            window.set_side_focused(false);
            window.invoke_focus_pages();
        }
    }

    /// The viewer says itself in the language of the run again.
    pub(super) fn reword_pdf(&self) {
        if let Some(window) = self.pdf.window() {
            ui_bridge::speak(&window);
        }
        if let Some(open) = &mut *self.pdf.open.borrow_mut() {
            // The list of the small pages has their names.
            open.small_of = None;
        }
        self.move_pdf(|_| {});
    }

    /// The file the viewer shows, while it is open.
    pub(super) fn pdf_file(&self) -> Option<VPath> {
        let open = self.pdf.open.borrow();
        open.as_ref().map(|open| open.viewer.path().clone())
    }

    /// The viewer closes, and lets its file go.
    pub(super) fn close_pdf(&self) {
        self.pdf.reader.close();
        let Some(open) = self.pdf.open.borrow_mut().take() else {
            return;
        };
        self.pdf_is_closed();
        let _ = open.window.hide();
        // One of its own callbacks may have asked: it goes once that is over.
        slint::Timer::single_shot(Duration::ZERO, move || drop(open));
    }

    /// The archive the file was read from is not in use for it any more, unless the viewer opened
    /// again by the time this is told.
    fn pdf_is_closed(&self) {
        post(self.id, |c| {
            c.update(|state| {
                if c.pdf.window().is_none() {
                    state.pdf_closed();
                }
                Vec::new()
            });
        });
    }
}

/// `window` shows what `viewer` says of the file and of how its pages show.
fn draw_facts(window: &PdfWindow, viewer: &PdfViewer) {
    let name = viewer.path().file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    window.set_window_title(words::pdf_window_title(&name).into());
    window.set_name(SharedString::from(name.as_ref()));
    window.set_document_title(viewer.title().unwrap_or_default().into());
    let showing = viewer.showing();
    window.set_reading(showing == Showing::Reading);
    window.set_shown(showing == Showing::Pages);
    window.set_asks_password(matches!(showing, Showing::Password { .. }));
    window.set_wrong_password(showing == Showing::Password { wrong: true });
    window.set_message(match showing {
        Showing::No(why) => words::no_pdf(why).into(),
        _ => SharedString::default(),
    });
    let place = viewer.place();
    let place = place.map_or_else(String::new, |(page, pages)| words::photo_place(page, pages));
    window.set_place(place.into());
    let zoom = viewer.zoom().map(words::photo_zoom);
    window.set_zoom(zoom.unwrap_or_default().into());
    window.set_fits_width(viewer.fit() == Fit::Width);
    window.set_fits_page(viewer.fit() == Fit::Page);
    window.set_pairs(viewer.pairs());
    window.set_has_picked(viewer.has_selection());
    window.set_fills_screen(viewer.full_screen());
    let [down, across] = viewer.bars();
    window.set_bar_at(length(down.0));
    window.set_bar_shows(length(down.1));
    window.set_across_at(length(across.0));
    window.set_across_shows(length(across.1));
}

#[cfg(test)]
mod tests {
    use i_slint_backend_testing::ElementHandle;
    use rf_core::{Entry, EntryKind};
    use rf_platform::print::Printed;
    use rf_preview::pdf::NoPdf;
    use slint::platform::{Key, WindowEvent};

    use super::super::testkit::Bench;
    use super::*;
    use crate::pdf::print::PrintTold;
    use crate::pdf_files::{file_of, numbered};
    use crate::state::pdf_viewer::NoDocument;

    /// A way to close the viewer's window.
    type Close = fn(&Bench, &PdfWindow);

    /// A main window over a folder with `files`, on the testing backend that the test has set up.
    fn bench(files: &[(&str, &[u8])]) -> (Bench, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        std::fs::create_dir(&left).expect("a folder");
        std::fs::create_dir(&right).expect("a folder");
        for (name, bytes) in files {
            std::fs::write(left.join(name), bytes).expect("a file");
        }
        let entries: Vec<Entry> = files
            .iter()
            .map(|(name, _)| Entry::new(*name, EntryKind::File))
            .collect();
        let bench = Bench::new(dir.path(), &left, &right, &entries, (1280.0, 800.0));
        (bench, dir)
    }

    /// The viewer opens with the file at `row` of the left pane; its window.
    fn opened(bench: &Bench, row: usize) -> PdfWindow {
        let c = bench.controller();
        c.update(|state| {
            state.click_row(0, row, false, false);
            Vec::new()
        });
        c.command("view");
        slint::platform::update_timers_and_animations();
        c.pdf.window().expect("the viewer is open")
    }

    /// The reader tells until `done`.
    fn hears(bench: &Bench, done: impl Fn(&PdfWindow) -> bool) {
        let place = &bench.controller().pdf;
        while !place.window().is_some_and(|window| done(&window)) {
            let told = place.heard.recv_timeout(Duration::from_secs(20));
            let (file, told) = told.expect("the reader goes on");
            bench.controller().pdf_told(file, told);
        }
        slint::platform::update_timers_and_animations();
    }

    fn press(window: &PdfWindow, key: impl Into<SharedString>) {
        let text = key.into();
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    fn page(window: &PdfWindow, row: usize) -> PdfPageView {
        window.get_pages().row_data(row).expect("it shows")
    }

    /// Whether every page on the screen is drawn.
    fn drawn(window: &PdfWindow) -> bool {
        let pictures = window.get_pictures();
        pictures.row_count() > 0
            && pictures
                .iter()
                .all(|picture| picture.whole.size().width > 0)
    }

    /// Whether the page the screen is at is called `name`, and all that shows is drawn.
    fn is_at(window: &PdfWindow, place: &str) -> bool {
        window.get_place() == place && drawn(window)
    }

    /// What the settings keep now.
    fn settings(bench: &Bench) -> crate::settings::Settings {
        bench.controller().snapshot().expect("the panes show").0
    }

    #[test]
    fn the_printing_tells_how_far_it_is() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(3))]);
        let window = opened(&bench, 0);
        hears(&bench, drawn);
        let c = bench.controller();
        let stop = CancelToken::new();
        *c.pdf.printing.borrow_mut() = Some(stop.clone());
        c.pdf_printing(PrintTold::At(1, 3));
        assert_eq!(window.get_note(), "인쇄하는 중… 2 / 3쪽");
        assert!(window.get_note_stops() && !window.get_note_passes());
        // Something else is said meanwhile.
        c.pdf_copied(true);
        assert!(!window.get_note_stops() && window.get_note_passes());
        window.invoke_note_seen();
        assert!(window.get_note_stops());
        window.invoke_printing_stopped();
        assert!(stop.is_cancelled());
        c.pdf_printing(PrintTold::Ended(Some(Printed::Not)));
        assert_eq!(window.get_note(), "");
        assert!(c.pdf.printing.borrow().is_none());

        let blank = |blank: &[usize]| {
            let blank = blank.to_vec();
            PrintTold::Ended(Some(Printed::Pages { blank }))
        };
        c.pdf_printing(blank(&[]));
        assert_eq!(window.get_note(), "프린터로 보냈습니다");
        c.pdf_printing(blank(&[1, 4]));
        assert_eq!(
            window.get_note(),
            "그리지 못한 쪽이 있어 빈 쪽으로 인쇄했습니다: 2, 5"
        );
        // The viewer is closed: the main window tells it.
        c.close_pdf();
        c.pdf_printing(PrintTold::Ended(None));
        let told = ElementHandle::find_by_accessible_label(&bench.window, "인쇄하지 못했습니다");
        assert!(told.count() > 0);
    }

    #[test]
    fn a_file_shows_its_pages() {
        i_slint_backend_testing::init_no_event_loop();
        let one = file_of(&[&["하나"]]);
        let (bench, _dir) = bench(&[("a.pdf", &numbered(30)), ("b.pdf", &one)]);
        let window = opened(&bench, 0);
        assert!(window.window().is_visible());
        assert_eq!(window.get_name(), "a.pdf");
        assert!(window.get_window_title().starts_with("a.pdf"));
        assert!(window.get_reading() && !window.get_shown());
        hears(&bench, |window| is_at(window, "1 / 30"));
        assert!(!window.get_reading() && window.get_shown());
        assert_eq!(
            window.get_pages().row_count(),
            window.get_pictures().row_count()
        );
        hears(&bench, |window| page(window, 0).words == "page 1 of 30");
        let first = page(&window, 0);
        assert_eq!(first.name, "1쪽");
        assert!(first.whole.area.width > 100.0 && first.trouble.is_empty());

        // Another file goes on in the window that is open, and an answer of the one before is late.
        let before = bench.controller().pdf.reader.file();
        let same = opened(&bench, 1);
        assert!(std::ptr::eq(same.window(), window.window()));
        assert_eq!(window.get_pages().row_count(), 0);
        let late = Told::Opened(Err(NoDocument::Unavailable));
        bench.controller().pdf_told(before, late);
        assert!(window.get_reading() && window.get_message().is_empty());
        hears(&bench, |window| is_at(window, "1 / 1"));
        assert_eq!(window.get_name(), "b.pdf");
        bench.finish();
    }

    #[test]
    fn the_keys_the_buttons_and_the_search_work_in_the_window() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(30))]);
        let window = opened(&bench, 0);
        hears(&bench, |window| is_at(window, "1 / 30"));
        assert!(window.get_fits_width() && !window.get_pairs());
        window.invoke_act(PdfAct::FitPage);
        assert!(window.get_fits_page() && !window.get_fits_width());
        press(&window, Key::End);
        hears(&bench, |window| is_at(window, "30 / 30"));
        window.invoke_act(PdfAct::Pairs);
        window.invoke_act(PdfAct::Larger);
        assert!(window.get_pairs() && !window.get_fits_page());
        // What was chosen is kept for the next file, and written.
        let kept = settings(&bench).pdf;
        assert!(kept.two_pages && kept.zoom != PdfSettings::default().zoom);

        // The search opens with the keys on its field; what is written there is looked for.
        window.invoke_act(PdfAct::Find);
        slint::platform::update_timers_and_animations();
        assert!(window.get_finds());
        for letter in ["1", "2", " "] {
            press(&window, letter);
        }
        assert_eq!(window.get_find_text(), "12 ");
        hears(&bench, |window| window.get_tally() == "1 / 1");
        hears(&bench, |window| {
            window
                .get_pages()
                .iter()
                .any(|page| page.current.row_count() == 1)
        });
        press(&window, "9");
        hears(&bench, PdfWindow::get_wrong);
        assert_eq!(window.get_tally(), "없음");
        // Esc there closes the search, and the keys are the pages' again.
        press(&window, Key::Escape);
        assert!(!window.get_finds());
        press(&window, Key::Home);
        hears(&bench, |window| is_at(window, "1 / 30"));

        // The number of a page.
        bench.controller().pdf_key(PdfKey::GoToPage);
        slint::platform::update_timers_and_animations();
        assert!(window.get_asks_page());
        press(&window, "9");
        press(&window, Key::Return);
        assert!(!window.get_asks_page());
        // In pairs, the ninth page is the first of its row.
        hears(&bench, |window| is_at(window, "9 / 30"));

        // What the clipboard did not take is said here, and not in the text viewer.
        bench.controller().pdf_copied(false);
        assert_eq!(window.get_note(), words::pdf_note(&Note::NotCopied));
        window.invoke_note_seen();
        assert_eq!(window.get_note(), "");
        bench.finish();
    }

    #[test]
    fn letters_are_picked_with_the_pointer() {
        i_slint_backend_testing::init_no_event_loop();
        let file = file_of(&[&["one two three"]]);
        let (bench, _dir) = bench(&[("a.pdf", &file)]);
        let window = opened(&bench, 0);
        hears(&bench, |window| {
            drawn(window) && !page(window, 0).words.is_empty()
        });
        // In points: the letters are 5 wide, on a line 100 from the top and 50 from the left.
        let area = page(&window, 0).whole.area;
        let at = |x: f32, y: f32| {
            let scale = area.width / 600.0;
            (area.x + x * scale, area.y + y * scale)
        };
        let picked = || {
            let picked = page(&window, 0).picked;
            let scale = area.width / 600.0;
            picked.row_data(0).map_or(0.0, |area| area.width / scale)
        };
        let (x, y) = at(72.0, 97.0);
        window.invoke_pressed(x, y, false);
        window.invoke_released(x, y);
        assert!(!window.get_has_picked());
        // The second press picks the word at once, and a drag goes on by words.
        window.invoke_pressed(x, y, false);
        assert!(window.get_has_picked());
        assert!((picked() - 15.0).abs() < 0.5, "{}", picked());
        let (x, y) = at(100.0, 97.0);
        window.invoke_dragged(x, y);
        assert!((picked() - 45.0).abs() < 0.5, "{}", picked());
        window.invoke_released(x, y);
        // One elsewhere is the first of its own.
        window.invoke_pressed(x, y, false);
        window.invoke_released(x, y);
        assert!(!window.get_has_picked());
        bench.finish();
    }

    /// Whether two pictures are the same pixels, not only the same to look at.
    fn is_same(one: &Image, other: &Image) -> bool {
        let first = |image: &Image| {
            let pixels = image.to_rgba8().expect("pixels");
            pixels.as_bytes().as_ptr()
        };
        first(one) == first(other)
    }

    #[test]
    fn pictures_stay_while_their_pages_move() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(30))]);
        let window = opened(&bench, 0);
        hears(&bench, |window| is_at(window, "1 / 30"));
        let before = window.get_pictures().row_data(0).expect("a page");
        let top = page(&window, 0).whole.area.y;
        window.invoke_wheel(0.0, -60.0);
        assert!((page(&window, 0).whole.area.y - (top - 60.0)).abs() < 0.01);
        let after = window.get_pictures().row_data(0).expect("a page");
        assert!(is_same(&before.whole, &after.whole));

        // A page comes on the screen below it, and the first one goes.
        let high = page(&window, 0).whole.area.height;
        window.invoke_wheel(0.0, -(high - 100.0));
        hears(&bench, |window| {
            page(window, 0).name == "1쪽" && drawn(window)
        });
        assert_eq!(page(&window, 1).name, "2쪽");
        let first = window.get_pictures().row_data(0).expect("a page");
        assert!(is_same(&before.whole, &first.whole));
        let second = window.get_pictures().row_data(1).expect("a page");
        window.invoke_wheel(0.0, -200.0);
        assert_eq!(page(&window, 0).name, "2쪽");
        let moved = window.get_pictures().row_data(0).expect("a page");
        assert!(is_same(&second.whole, &moved.whole));
        bench.finish();
    }

    /// The software renderer has no numbers for places far outside the screen.
    #[test]
    fn a_large_page_is_cut_at_the_screen() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(3))]);
        let window = opened(&bench, 0);
        hears(&bench, |window| is_at(window, "1 / 3"));
        for _ in 0..40 {
            window.invoke_wheel_zoom(120.0, 300.0, 200.0);
        }
        hears(&bench, |window| {
            window.get_zoom() == "800%" && page(window, 0).part.wide > 0
        });
        let (wide, high) = (window.get_room_width(), window.get_room_height());
        let view = page(&window, 0);
        let paper = view.area;
        assert!(paper.x >= -20.0 && paper.y >= -20.0, "{paper:?}");
        assert!(paper.x + paper.width <= wide + 20.0, "{paper:?}");
        assert!(paper.y + paper.height <= high + 20.0, "{paper:?}");
        for area in [view.whole.area, view.part.area] {
            let far = |from: f32, long: f32| from.abs().max((from + long).abs());
            let far = far(area.x, area.width).max(far(area.y, area.height));
            assert!(far < 10_000.0, "{area:?}");
        }
        bench.finish();
    }

    #[test]
    fn the_side_lists_the_pages() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(30))]);
        let window = opened(&bench, 0);
        hears(&bench, |window| is_at(window, "1 / 30"));
        assert!(!window.get_side_shows());
        window.invoke_act(PdfAct::Side);
        slint::platform::update_timers_and_animations();
        // The file has no outline.
        assert!(window.get_side_shows() && !window.get_side_outline());
        assert!(settings(&bench).pdf.side);
        let small = || window.get_small_pages();
        assert_eq!(small().row_count(), 30);
        window.invoke_listed(0, 4);
        hears(&bench, |window| {
            let pages = window.get_small_pages();
            (0..4).all(|page| {
                let page = pages.row_data(page).expect("a page");
                page.picture.size().width > 0
            })
        });
        let page = small().row_data(2).expect("a page");
        assert_eq!(page.number, "3쪽");
        assert!((page.height - 146.0).abs() < 0.01 && page.width < 110.0);
        window.invoke_page_picked(20);
        hears(&bench, |window| is_at(window, "21 / 30"));
        assert_eq!(window.get_page(), 20);
        bench.finish();
    }

    /// What came into the window since is laid out, as when it is drawn.
    fn lay(window: &PdfWindow) {
        for _ in 0..3 {
            press(window, Key::Shift);
        }
    }

    /// The pages the list at the side was asked for.
    fn listed(bench: &Bench) -> std::ops::Range<usize> {
        let open = bench.controller().pdf.open.borrow();
        open.as_ref().expect("it is open").viewer.listed()
    }

    #[test]
    fn the_side_opens_at_the_page_that_is_read() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(30))]);
        let window = opened(&bench, 0);
        hears(&bench, drawn);
        bench.controller().move_pdf(|viewer| viewer.go_to(20));
        window.invoke_act(PdfAct::Side);
        lay(&window);
        assert!(listed(&bench).contains(&20), "{:?}", listed(&bench));
        window.invoke_act(PdfAct::Reload);
        hears(&bench, |window| window.get_side_shows() && drawn(window));
        lay(&window);
        assert!(listed(&bench).contains(&20), "{:?}", listed(&bench));
        bench.finish();
    }

    #[test]
    fn the_pages_have_the_keys_when_the_side_goes() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(30))]);
        let window = opened(&bench, 0);
        hears(&bench, drawn);
        let to_the_list = || {
            for _ in 0..20 {
                if window.get_side_focused() {
                    return;
                }
                press(&window, Key::Tab);
            }
            panic!("the keys do not come to the list");
        };
        // Each system has its own keys for these two.
        let side = || window.invoke_act(PdfAct::Side);
        side();
        to_the_list();
        press(&window, Key::Escape);
        assert!(!window.get_side_focused());
        to_the_list();
        side();
        assert!(!window.get_side_shows() && !window.get_side_focused());
        press(&window, Key::End);
        assert_eq!(window.get_place(), "30 / 30");
        side();
        to_the_list();
        window.invoke_act(PdfAct::Reload);
        hears(&bench, drawn);
        press(&window, Key::Home);
        assert_eq!(window.get_place(), "1 / 30");
        bench.finish();
    }

    /// Each has its three seconds.
    #[test]
    fn a_note_in_the_place_of_another_has_its_time() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(3))]);
        let window = opened(&bench, 0);
        hears(&bench, drawn);
        let later = |by: u64| {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1));
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(by));
        };
        bench.controller().pdf_copied(true);
        later(2000);
        bench.controller().pdf_copied(false);
        later(2000);
        assert_eq!(window.get_note(), words::pdf_note(&Note::NotCopied));
        later(1100);
        assert_eq!(window.get_note(), "");
        bench.finish();
    }

    #[test]
    fn a_long_note_has_more_lines() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(3))]);
        let window = opened(&bench, 0);
        hears(&bench, drawn);
        let height = |note: &Note| {
            let note = words::pdf_note(note);
            window.set_note(note.as_str().into());
            lay(&window);
            let said = ElementHandle::find_by_accessible_label(&window, &note).next();
            said.expect("it shows").size().height
        };
        assert!((height(&Note::Copied) - 40.0).abs() < 0.01);
        let address = |long: usize| {
            let address = format!("https://example.com/{}", "a long way/".repeat(long));
            height(&Note::Web(address))
        };
        let tall = address(25);
        assert!(tall > 48.0, "{tall}");
        // It does not cover the page.
        assert!(address(1000) < tall * 1.5);
        bench.finish();
    }

    /// Another main window's viewer may have changed the rest since this one opened.
    #[test]
    fn only_what_was_chosen_here_is_kept() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(2))]);
        let window = opened(&bench, 0);
        hears(&bench, |window| is_at(window, "1 / 2"));
        let c = bench.controller();
        c.update(|state| {
            let kept = state.pdf_settings();
            state.set_pdf_settings(PdfSettings { side: true, ..kept });
            Vec::new()
        });
        window.invoke_act(PdfAct::Pairs);
        let kept = settings(&bench).pdf;
        assert!(kept.two_pages && kept.side);
        assert!(!window.get_side_shows());
        bench.finish();
    }

    #[test]
    fn a_locked_file_asks_for_its_password() {
        i_slint_backend_testing::init_no_event_loop();
        let locked = include_bytes!("../../../rf-preview/tests/pdf/aes256.pdf");
        let (bench, _dir) = bench(&[("a.pdf", locked)]);
        let window = opened(&bench, 0);
        hears(&bench, PdfWindow::get_asks_password);
        assert!(!window.get_wrong_password() && !window.get_shown());
        // The field has the keys: a password may be a letter that is a key of the viewer.
        press(&window, "x");
        press(&window, Key::Return);
        hears(&bench, PdfWindow::get_wrong_password);
        for letter in ["열", "쇠", " ", "1"] {
            press(&window, letter);
        }
        press(&window, Key::Return);
        hears(&bench, |window| {
            drawn(window) && !page(window, 0).words.is_empty()
        });
        assert_eq!(page(&window, 0).words, "Locked page");
        assert!(!window.get_asks_password());
        // The keys are the pages' again.
        press(&window, Key::Escape);
        assert!(bench.controller().pdf.window().is_none());
        bench.finish();
    }

    /// There is no field to go to while no page shows: the keys stay with the window.
    #[test]
    fn a_file_that_does_not_show_says_why() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", b"no such thing")]);
        let window = opened(&bench, 0);
        hears(&bench, |window| !window.get_message().is_empty());
        let why = NoDocument::Pdf(NoPdf::Broken);
        assert_eq!(window.get_message(), words::no_pdf(why));
        assert!(!window.get_shown() && !window.get_reading());
        bench.controller().pdf_key(PdfKey::Find);
        bench.controller().pdf_key(PdfKey::GoToPage);
        slint::platform::update_timers_and_animations();
        assert!(!window.get_finds() && !window.get_asks_page());
        press(&window, Key::Escape);
        assert!(bench.controller().pdf.window().is_none());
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
            let (bench, _dir) = bench(&[("a.pdf", &numbered(2))]);
            let window = opened(&bench, 0);
            let file = bench.controller().pdf.reader.file();
            close(&bench, &window);
            slint::platform::update_timers_and_animations();
            assert!(!window.window().is_visible(), "{way}");
            let place = &bench.controller().pdf;
            assert!(place.window().is_none(), "{way}");
            assert_ne!(place.reader.file(), file, "{way}");
            bench.finish();
        }
    }

    #[test]
    fn the_window_has_the_app_s_look_and_opens_where_it_was() {
        i_slint_backend_testing::init_no_event_loop();
        let (bench, _dir) = bench(&[("a.pdf", &numbered(2))]);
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

        let c = bench.controller();
        let (own, kept) = (window.window(), &c.pdf.kept);
        c.viewer_moved(own, kept, (30, 40));
        c.viewer_resized(own, kept, slint::LogicalSize::new(800.0, 600.0));
        c.close_pdf();
        let place = settings(&bench).pdf_window_place();
        assert_eq!(
            (place.position, place.size),
            (Some((30, 40)), Some((800, 600)))
        );
        // The text viewer's window has a place of its own.
        assert_eq!(settings(&bench).text_window_place().position, None);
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
        let (bench, _dir) = bench(&[("a.pdf", &numbered(2))]);
        let window = opened(&bench, 0);
        hears(&bench, |window| is_at(window, "1 / 2"));
        window.invoke_act(PdfAct::Side);
        // As a change of the language has it say everything anew.
        bench.controller().reword_pdf();
        assert_eq!(page(&window, 0).name, "1쪽");
        assert_eq!(window.get_small_pages().row_count(), 2);
        bench.finish();
    }
}
