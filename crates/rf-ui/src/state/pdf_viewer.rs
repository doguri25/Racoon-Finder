//! What the PDF viewer does (VIEW-05): its keys and buttons, the words that are picked, the search,
//! the password, and which pages its worker draws and reads.
//!
//! Nothing here reads a file or knows the window: the controller (`controller::pdf`) tells how much
//! room the pages have, carries out what comes back ([`PdfEffect`]), and hands in what the worker
//! answers. Where the pages lie is [`Sheet`]'s to say, and which pictures of them are kept
//! [`Pictures`]'.
//!
//! - **What is read.** After every change [`PdfViewer::wants`] says which pages are to be drawn, the
//!   nearest first, and of which the words are to be read: this list takes the place of the one
//!   before.
//! - **Picking** goes by letters, by words from a double click and by lines from a triple one, over
//!   any number of pages, in the order the file writes its words.
//! - **Esc** closes the search, leaves the full screen, then closes the window.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use rf_core::VPath;
use rf_preview::pdf::{Heading, NoPage, NoPdf, PageSize, PageWords, Password, Place, Target};
use rf_preview::text::Hit;

use super::finding::{Finding, Going, Tally, Wording};
use super::pdf_pictures::{
    BUDGET, Drawing, Picture, Pictures, Pixels, Screen, Shown, bytes_of, shown,
};
use super::pdf_sheet::{Area, Fit, Room, Sheet, Spot};
use super::text_search::{Hits, Point, Search};
use crate::keys::PdfKey;
use crate::settings::PdfSettings;

/// The rows of pages that are drawn before they are on the screen: after it, and before it.
const AHEAD: usize = 2;
const BEHIND: usize = 1;
/// The pages whose words are kept.
const KEPT_WORDS: usize = 48;
/// How far an arrow moves the pages, in logical pixels.
const STEP: f64 = 60.0;
/// How far a drag past the edge of the screen moves them at a time.
const DRAGGED: f64 = 24.0;
/// How much larger a notch of the wheel makes the pages, and its delta.
const NOTCH_ZOOM: f64 = 1.1;
const NOTCH: f64 = 60.0;
/// The most places on a page that are marked.
const MOST_MARKS: usize = 1000;
/// How many letters of a page a screen reader is given.
const SPOKEN: usize = 4000;

/// Why a file does not show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoDocument {
    /// It is stored online only: opening it would download it.
    OnlineOnly,
    /// It is in an archive whose password is not known.
    LockedArchive,
    Unavailable,
    /// What the file is.
    Pdf(NoPdf),
}

/// What is known of the open file.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub sizes: Arc<[PageSize]>,
    /// The title it gives itself.
    pub title: Option<String>,
}

/// What is asked about the open file.
#[derive(Clone, Debug)]
pub enum Ask {
    /// These pictures, the most wanted first, in the place of those asked for before.
    Draw(Vec<Drawing>),
    /// The words of these pages, in the same way.
    Words(Vec<usize>),
    /// This search, in the place of the one before.
    Search(Search),
    StopSearch,
    /// The words from the first place to the second.
    Copy(Point, Point),
    /// Whether the file is still the one that was opened.
    Look,
    /// The file itself, to print it.
    Hold,
}

/// The open file, and what opens it.
#[derive(Clone)]
pub struct FileHeld {
    pub bytes: Arc<Vec<u8>>,
    pub password: Option<Password>,
}

impl std::fmt::Debug for FileHeld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileHeld").finish_non_exhaustive()
    }
}

/// What comes of it.
#[derive(Clone, Debug)]
pub enum Told {
    /// The file is open, or why it is not.
    Opened(Result<Document, NoDocument>),
    /// Its outline, once it is read.
    Outline(Arc<[Heading]>),
    Drawn(Drawing, Result<Pixels, NoPage>),
    Words(usize, Result<Arc<PageWords>, NoPage>),
    Found(Hits),
    /// The words for the clipboard.
    Copied(String),
    /// What is picked is more than is copied.
    TooMuch,
    /// Another program has written to the file, or it is gone.
    Stale,
    Held(FileHeld),
}

/// What the viewer asks of its controller.
#[derive(Clone, Debug)]
pub enum PdfEffect {
    /// Opens the file, and closes the one before.
    Open(Option<Password>),
    /// The worker is asked this about the open file.
    Ask(Ask),
    /// This text goes to the clipboard.
    Clipboard(String),
    /// The user is asked how to print this file.
    Print(FileHeld),
    FullScreen(bool),
    /// The settings keep how the pages show.
    Keep(PdfSettings),
    Close,
}

/// What the line under the pages has room for besides the buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Find,
    /// The number of a page to go to.
    Page,
}

/// What the side of the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Outline,
    Pages,
}

/// Something that is said over the pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The file changed since it was opened.
    Changed,
    Copied,
    /// The clipboard does not take it.
    NotCopied,
    /// What is picked is more than is copied.
    TooMuch,
    /// There are no letters to pick: the page is a picture.
    NoLetters,
    /// The address a link leads to, which is not opened.
    Web(String),
    /// So many pages are with the printer, of so many.
    Printing(usize, usize),
    /// All of them are.
    Printed,
    /// All of them are, and these are empty, as they could not be drawn.
    Blank(Vec<usize>),
    NotPrinted,
}

impl Note {
    /// Whether it goes away by itself.
    pub fn passes(&self) -> bool {
        !matches!(
            self,
            Note::Changed | Note::Web(_) | Note::Printing(..) | Note::Blank(_)
        )
    }
}

/// What shows in the place of the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Showing {
    /// The file is being read.
    Reading,
    Pages,
    /// It is locked: its password is asked for, once more when the last one was `wrong`.
    Password {
        wrong: bool,
    },
    No(NoDocument),
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Under {
    Nothing,
    Letters,
    Link,
}

/// How often the button was pressed at one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Once,
    Twice,
    Thrice,
}

/// By what picking goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grain {
    Letter,
    Word,
    Line,
}

/// What is picked: from where it began to where it is now, each a range as long as a grain.
#[derive(Clone, Copy, Debug)]
struct Picked {
    grain: Grain,
    anchor: (Point, Point),
    head: (Point, Point),
}

impl Picked {
    fn range(&self) -> (Point, Point) {
        let from = self.anchor.0.min(self.head.0);
        (from, self.anchor.1.max(self.head.1))
    }
}

/// A page on the screen.
#[derive(Clone, Debug)]
pub struct PageView {
    pub page: usize,
    pub area: Area,
    /// Its pictures, one over the other, by the numbers they have.
    pub whole: Option<(Pixels, u64, Shown)>,
    pub part: Option<(Pixels, u64, Shown)>,
    /// Why it does not show.
    pub trouble: Option<NoPage>,
    /// What was found on it, and the place among it that the search is at.
    pub marks: Vec<Area>,
    pub current: Vec<Area>,
    /// What of it is picked.
    pub picked: Vec<Area>,
    /// Its words, for a screen reader.
    pub words: String,
}

/// The PDF viewer.
#[derive(Debug)]
pub struct PdfViewer {
    path: VPath,
    /// How the pages of the next file show.
    fit: Fit,
    pairs: bool,
    /// The side shows, and what of it was chosen for this file.
    side: bool,
    chosen_side: Option<Side>,
    room: Room,
    opened: Option<Result<Document, NoDocument>>,
    password: Option<Password>,
    sheet: Option<Sheet>,
    pictures: Pictures,
    words: BTreeMap<usize, Arc<PageWords>>,
    /// The pages whose words cannot be read.
    wordless: BTreeSet<usize>,
    headings: Arc<[Heading]>,
    /// The pages the list at the side shows.
    listed: Range<usize>,
    /// What the worker was asked for last and has not answered.
    drawing: Vec<Drawing>,
    reading: Vec<usize>,
    /// The number of the last search.
    numbers: u64,
    picked: Option<Picked>,
    /// Where the mouse was pressed on a page whose words were not read yet: picking begins there
    /// once they are.
    pressed: Option<(Spot, Grain)>,
    /// The link that is held down.
    held_link: Option<Target>,
    finding: Finding,
    /// A place that shows once the words of its page are read.
    awaited: Option<Hit>,
    /// The place that shows once the file is read again, and the page that is read.
    again: Option<(Spot, usize)>,
    bar: Option<Bar>,
    note: Option<Note>,
    /// That the file changed since it was opened, which is told while there is nothing else to say.
    changed: Option<Note>,
    /// How far the printing is, which shows while there is nothing else to say. It goes on when
    /// another file opens.
    printing: Option<Note>,
    full_screen: bool,
}

fn whole_words(words: &PageWords) -> Range<usize> {
    0..words.len()
}

impl PdfViewer {
    /// The viewer of the file `path`.
    pub fn open(path: VPath, settings: PdfSettings) -> (PdfViewer, Vec<PdfEffect>) {
        let viewer = PdfViewer {
            path,
            fit: settings.zoom.into(),
            pairs: settings.two_pages,
            side: settings.side,
            chosen_side: None,
            room: Room {
                width: 0.0,
                height: 0.0,
                dots: 1.0,
            },
            opened: None,
            password: None,
            sheet: None,
            pictures: Pictures::default(),
            words: BTreeMap::new(),
            wordless: BTreeSet::new(),
            headings: Arc::default(),
            listed: 0..0,
            drawing: Vec::new(),
            reading: Vec::new(),
            numbers: 0,
            picked: None,
            pressed: None,
            held_link: None,
            finding: Finding::default(),
            awaited: None,
            again: None,
            bar: None,
            note: None,
            changed: None,
            printing: None,
            full_screen: false,
        };
        (viewer, vec![PdfEffect::Open(None)])
    }

    /// The viewer goes on with the file `path`.
    pub fn reopen(&mut self, path: VPath) -> Vec<PdfEffect> {
        self.path = path;
        self.password = None;
        self.again = None;
        self.bar = None;
        self.chosen_side = None;
        self.finding = Finding::default();
        self.headings = Arc::default();
        self.open_file()
    }

    fn open_file(&mut self) -> Vec<PdfEffect> {
        self.opened = None;
        self.let_pages_go();
        self.note = None;
        self.changed = None;
        self.finding.drop_found();
        vec![PdfEffect::Open(self.password.clone())]
    }

    fn let_pages_go(&mut self) {
        self.sheet = None;
        self.pictures = Pictures::default();
        self.words.clear();
        self.wordless.clear();
        self.drawing.clear();
        self.reading.clear();
        self.picked = None;
        self.pressed = None;
        self.held_link = None;
        self.awaited = None;
    }

    pub fn path(&self) -> &VPath {
        &self.path
    }

    /// How the pages show, as the settings keep it.
    pub fn settings(&self) -> PdfSettings {
        PdfSettings {
            zoom: self.fit.into(),
            two_pages: self.pairs,
            side: self.side,
        }
    }

    fn kept(&self) -> Vec<PdfEffect> {
        vec![PdfEffect::Keep(self.settings())]
    }

    /// The sizes of the pages of the open file.
    pub fn sizes(&self) -> Option<&Arc<[PageSize]>> {
        self.document().map(|document| &document.sizes)
    }

    /// The title the file gives itself.
    pub fn title(&self) -> Option<&str> {
        self.document()?.title.as_deref()
    }

    fn document(&self) -> Option<&Document> {
        self.opened.as_ref()?.as_ref().ok()
    }

    pub fn full_screen(&self) -> bool {
        self.full_screen
    }

    /// The window system took the window into the full screen or out of it.
    pub fn full_screen_is(&mut self, on: bool) {
        self.full_screen = on;
    }

    pub fn bar(&self) -> Option<Bar> {
        self.bar
    }

    pub fn wording(&self) -> &Wording {
        self.finding.wording()
    }

    /// How far the search is.
    pub fn tally(&self) -> Tally {
        self.finding.tally()
    }

    pub fn note(&self) -> Option<&Note> {
        let notes = [&self.note, &self.printing, &self.changed];
        notes.into_iter().flatten().next()
    }

    /// What is said over the pages was read.
    pub fn note_seen(&mut self) {
        if self.note.take().is_none() && self.printing.is_none() {
            self.changed = None;
        }
    }

    /// The words that were copied are on the clipboard, or the clipboard does not take them.
    pub fn copied(&mut self, done: bool) {
        self.note = Some(if done { Note::Copied } else { Note::NotCopied });
    }

    /// `done` pages are with the printer, of `all`.
    pub fn printing(&mut self, done: usize, all: usize) {
        self.printing = Some(Note::Printing(done, all));
    }

    /// The printing is over; `note` tells how it went, unless the user knows.
    pub fn printed(&mut self, note: Option<Note>) {
        self.printing = None;
        self.note = note.or(self.note.take());
    }

    pub fn showing(&self) -> Showing {
        match &self.opened {
            None => Showing::Reading,
            Some(Ok(_)) => Showing::Pages,
            Some(Err(NoDocument::Pdf(NoPdf::Locked))) => Showing::Password { wrong: false },
            Some(Err(NoDocument::Pdf(NoPdf::WrongPassword))) => Showing::Password { wrong: true },
            Some(Err(why)) => Showing::No(*why),
        }
    }

    /// Opens the file with `password`, which was asked for.
    pub fn unlock(&mut self, password: String) -> Vec<PdfEffect> {
        if !matches!(self.showing(), Showing::Password { .. }) {
            return Vec::new();
        }
        self.password = Some(Password::new(password));
        self.open_file()
    }

    /// The pages have `room`.
    pub fn set_room(&mut self, room: Room) {
        self.room = room;
        if let Some(sheet) = &mut self.sheet {
            sheet.set_room(room);
        }
    }

    // --- What the worker does -------------------------------------------------------------------

    /// The worker told something of the file that is open, or was to be.
    pub fn told(&mut self, told: Told) -> Vec<PdfEffect> {
        match told {
            Told::Opened(opened) => return self.opened(opened),
            Told::Outline(headings) => self.headings = headings,
            Told::Drawn(drawing, pixels) => {
                self.drawing.retain(|asked| *asked != drawing);
                self.pictures.came(drawing, pixels);
            }
            Told::Words(page, words) => {
                self.reading.retain(|asked| *asked != page);
                self.words_came(page, words);
            }
            Told::Found(hits) => {
                if let Some(hit) = self.finding.found(hits) {
                    self.show(hit);
                }
            }
            Told::Copied(text) if text.is_empty() => self.note = Some(Note::NoLetters),
            Told::Copied(text) => return vec![PdfEffect::Clipboard(text)],
            Told::TooMuch => self.note = Some(Note::TooMuch),
            Told::Stale => self.changed = Some(Note::Changed),
            Told::Held(file) => return vec![PdfEffect::Print(file)],
        }
        Vec::new()
    }

    fn opened(&mut self, opened: Result<Document, NoDocument>) -> Vec<PdfEffect> {
        self.opened = Some(opened);
        let Some(document) = self.document() else {
            // It may have opened, and be lost since.
            self.let_pages_go();
            return Vec::new();
        };
        let mut sheet = Sheet::new(Arc::clone(&document.sizes), self.fit, self.pairs, self.room);
        if let Some((spot, current)) = self.again.take() {
            sheet.go_back(spot, current);
        }
        self.finding.begin_by(row_of(sheet.pages().max(1) - 1));
        self.sheet = Some(sheet);
        if self.bar == Some(Bar::Find) {
            let effects = self.look(None, false);
            self.finding.stay();
            return effects;
        }
        Vec::new()
    }

    fn words_came(&mut self, page: usize, words: Result<Arc<PageWords>, NoPage>) {
        match words {
            Ok(words) => {
                self.words.insert(page, words);
                self.begin_picking();
            }
            Err(NoPage::Stopped) => return,
            Err(_) => {
                self.wordless.insert(page);
            }
        }
        if let Some(hit) = self.awaited.filter(|hit| page_of(hit.row) == page) {
            self.awaited = None;
            self.show(hit);
        }
    }

    /// The window came to the front: whether the file changed is looked at.
    pub fn look_again(&mut self) -> Vec<PdfEffect> {
        if self.changed.is_some() {
            return Vec::new();
        }
        self.ask(Ask::Look)
    }

    /// `ask` for the open file, if there is one.
    fn ask(&self, ask: Ask) -> Vec<PdfEffect> {
        let is_open = self.document().is_some();
        is_open.then_some(PdfEffect::Ask(ask)).into_iter().collect()
    }

    /// What the worker is asked for now, when that is something else than before.
    pub fn wants(&mut self) -> Vec<PdfEffect> {
        let Some(sheet) = &self.sheet else {
            return Vec::new();
        };
        if self.room.width <= 0.0 || self.room.height <= 0.0 {
            return Vec::new();
        }
        let visible = sheet.visible();
        let current = sheet.current().clamp(visible.start, visible.end.max(1) - 1);
        let mut near: Vec<usize> = visible.clone().collect();
        near.sort_by_key(|page| page.abs_diff(current));
        let ahead = sheet.beside(visible.end.max(1) - 1, AHEAD, false);
        let behind = sheet.beside(visible.start, BEHIND, true);
        let screen = self.screen();
        let size = |page: usize| (sheet.size(page), sheet.drawn_scale(page));
        // As many of those beside the screen as there is memory for: what is let go would be drawn
        // again at once.
        let mut bytes: usize = near
            .iter()
            .map(|page| size(*page))
            .map(|(size, scale)| bytes_of(size, scale))
            .sum();
        let mut beside: Vec<usize> = ahead.chain(behind.rev()).collect();
        beside.retain(|page| {
            let (size, scale) = size(*page);
            bytes = bytes.saturating_add(bytes_of(size, scale));
            bytes <= BUDGET
        });
        let mut drawing = Vec::new();
        for page in &near {
            let area = Some(sheet.area(*page));
            let (size, scale) = size(*page);
            drawing.extend(self.pictures.wanted(*page, size, scale, &screen, area));
        }
        let listed = self.listed();
        for page in listed.clone() {
            let size = sheet.size(page);
            drawing.extend(self.pictures.wanted_small(page, size, self.room.dots));
        }
        for page in &beside {
            let (size, scale) = size(*page);
            drawing.extend(self.pictures.wanted(*page, size, scale, &screen, None));
        }
        let awaited = self.awaited.map(|hit| page_of(hit.row));
        let first = beside.iter().copied().min().unwrap_or(visible.start);
        let last = beside.iter().copied().max().unwrap_or(visible.start);
        let held = first.min(visible.start)..visible.end.max(last + 1);
        let read = awaited.into_iter().chain(near).chain(beside);
        let mut reading: Vec<usize> = Vec::new();
        for page in read {
            let known = self.words.contains_key(&page) || self.wordless.contains(&page);
            if !known && !reading.contains(&page) {
                reading.push(page);
            }
        }
        self.pictures.let_go(&held, &listed, BUDGET);
        self.let_words_go(current, &held);
        let mut effects = Vec::new();
        if drawing != self.drawing {
            self.drawing.clone_from(&drawing);
            effects.push(PdfEffect::Ask(Ask::Draw(drawing)));
        }
        if reading != self.reading {
            self.reading.clone_from(&reading);
            effects.push(PdfEffect::Ask(Ask::Words(reading)));
        }
        effects
    }

    /// The pictures the worker was asked for last and has not told of.
    #[cfg(test)]
    pub fn asked(&self) -> &[Drawing] {
        &self.drawing
    }

    /// Lets go the words of the pages that are farthest from `current`; not of those in `held`,
    /// which would be read again at once.
    fn let_words_go(&mut self, current: usize, held: &Range<usize>) {
        while self.words.len() > KEPT_WORDS {
            let ends = [self.words.keys().next(), self.words.keys().next_back()];
            let ends = ends.into_iter().flatten().copied();
            let ends = ends.filter(|page| !held.contains(page));
            let Some(far) = ends.max_by_key(|page| page.abs_diff(current)) else {
                return;
            };
            self.words.remove(&far);
        }
    }

    fn screen(&self) -> Screen {
        Screen {
            width: self.room.width,
            height: self.room.height,
            dots: self.room.dots,
        }
    }

    // --- Moving ---------------------------------------------------------------------------------

    /// The page that is read, from zero, and how many there are.
    pub fn place(&self) -> Option<(usize, usize)> {
        let sheet = self.sheet.as_ref()?;
        Some((sheet.current(), sheet.pages()))
    }

    /// Where the screen is among the pages, from 0 to 1, and how much of them it shows: down, and
    /// across.
    pub fn bars(&self) -> [(f64, f64); 2] {
        let sheet = self.sheet.as_ref();
        sheet.map_or([(0.0, 1.0); 2], |sheet| [sheet.bar(), sheet.bar_across()])
    }

    pub fn bar_to(&mut self, at: f64) {
        self.moves(|sheet| sheet.bar_to(at));
    }

    pub fn bar_across_to(&mut self, at: f64) {
        self.moves(|sheet| sheet.bar_across_to(at));
    }

    fn moves(&mut self, change: impl FnOnce(&mut Sheet)) {
        // Whoever moves on does not wait any more for a place that was found.
        self.awaited = None;
        self.leave_link();
        if let Some(sheet) = &mut self.sheet {
            change(sheet);
        }
    }

    /// The address of the web that was shown is seen: something else is done.
    fn leave_link(&mut self) {
        if matches!(self.note, Some(Note::Web(_))) {
            self.note = None;
        }
    }

    /// The wheel turned by `x` and `y`, up and to the left when they are more than nothing.
    pub fn wheel(&mut self, x: f64, y: f64) {
        self.moves(|sheet| sheet.move_by(-x, -y));
    }

    /// The wheel turned by `delta` with Ctrl held, at a point of the screen.
    pub fn wheel_zoom(&mut self, delta: f64, x: f64, y: f64) -> Vec<PdfEffect> {
        let times = NOTCH_ZOOM.powf((delta / NOTCH).clamp(-10.0, 10.0));
        self.resize(|sheet| sheet.zoom_by(times, (x, y)))
    }

    /// Two fingers went apart by a part `delta` of how far they were, over a point of the screen.
    pub fn pinch(&mut self, delta: f64, x: f64, y: f64) -> Vec<PdfEffect> {
        self.resize(|sheet| sheet.zoom_by((1.0 + delta).clamp(0.1, 10.0), (x, y)))
    }

    /// Changes how large the pages show, which the settings keep.
    fn resize(&mut self, change: impl FnOnce(&mut Sheet)) -> Vec<PdfEffect> {
        let Some(sheet) = &mut self.sheet else {
            return Vec::new();
        };
        change(sheet);
        let fit = sheet.fit();
        if fit == self.fit {
            return Vec::new();
        }
        self.fit = fit;
        self.kept()
    }

    pub fn fit(&self) -> Fit {
        self.sheet.as_ref().map_or(self.fit, Sheet::fit)
    }

    /// How large the pages show: 1 is 100 %.
    pub fn zoom(&self) -> Option<f64> {
        self.sheet.as_ref().map(Sheet::zoom)
    }

    pub fn pairs(&self) -> bool {
        self.pairs
    }

    /// Goes to the page whose number was written.
    pub fn go_to_page(&mut self, number: &str) {
        let digits: String = number.chars().filter(char::is_ascii_digit).collect();
        if let (Ok(page), Some(_)) = (digits.parse::<usize>(), &self.sheet) {
            self.bar = None;
            self.go_to(page.max(1) - 1);
        }
    }

    /// Goes to the top of a page.
    pub fn go_to(&mut self, page: usize) {
        self.moves(|sheet| sheet.go_to(page, None));
    }

    fn follow(&mut self, target: Target) {
        match target {
            Target::Page { page, top } => self.moves(|sheet| sheet.go_to(page, top)),
            Target::Web(address) => self.note = Some(Note::Web(address)),
        }
    }

    // --- The side -------------------------------------------------------------------------------

    /// What the side of the window shows, while it does.
    pub fn side(&self) -> Option<Side> {
        let usual = if self.headings.is_empty() {
            Side::Pages
        } else {
            Side::Outline
        };
        let shows = self.side && self.sheet.is_some();
        shows.then(|| self.chosen_side.unwrap_or(usual))
    }

    pub fn choose_side(&mut self, side: Side) {
        self.chosen_side = Some(side);
    }

    pub fn headings(&self) -> &Arc<[Heading]> {
        &self.headings
    }

    /// Goes to where a heading leads.
    pub fn go_to_heading(&mut self, index: usize) {
        let target = self.headings.get(index).and_then(|it| it.to.clone());
        if let Some(target) = target {
            self.follow(target);
        }
    }

    /// The heading the page that is read stands under.
    pub fn heading(&self) -> Option<usize> {
        // The left one of a pair, unless the other was gone to.
        let spot = self.sheet.as_ref()?.spot(0.0, STEP)?;
        let page = self.place()?.0.max(spot.page);
        let is_before = |heading: &Heading| match heading.to {
            Some(Target::Page { page: to, top }) => {
                let above = top.is_none_or(|top| top <= spot.y);
                to < page || (to == page && (page > spot.page || above))
            }
            _ => false,
        };
        // Some files have headings out of their order: the last one before the first that is not.
        let mut under = None;
        for (index, heading) in self.headings.iter().enumerate() {
            if is_before(heading) {
                under = Some(index);
            } else if under.is_some() && matches!(heading.to, Some(Target::Page { .. })) {
                break;
            }
        }
        under
    }

    /// The list of the pages at the side shows these.
    pub fn list(&mut self, pages: Range<usize>) {
        self.listed = pages;
    }

    /// Those of them that there are, while the list shows.
    pub fn listed(&self) -> Range<usize> {
        if self.side() != Some(Side::Pages) {
            return 0..0;
        }
        let pages = self.sheet.as_ref().map_or(0, Sheet::pages);
        self.listed.start.min(pages)..self.listed.end.min(pages)
    }

    /// The small picture of `page` for that list, by its number.
    pub fn small(&self, page: usize) -> Option<(&Pixels, u64)> {
        let small = self.pictures.get(page)?.small.as_ref()?;
        Some((&small.pixels, small.number))
    }

    // --- Keys -----------------------------------------------------------------------------------

    /// What `key` does. Moving needs an open file.
    pub fn key(&mut self, key: PdfKey) -> Vec<PdfEffect> {
        match key {
            PdfKey::Close => return vec![PdfEffect::Close],
            PdfKey::Back => return self.back(),
            PdfKey::FullScreen => {
                self.full_screen = !self.full_screen;
                return vec![PdfEffect::FullScreen(self.full_screen)];
            }
            PdfKey::Reload => return self.reload(),
            PdfKey::Side => {
                self.side = !self.side;
                return self.kept();
            }
            _ if self.sheet.is_none() => {}
            PdfKey::Up => self.moves(|sheet| sheet.move_by(0.0, -STEP)),
            PdfKey::Down => self.moves(|sheet| sheet.move_by(0.0, STEP)),
            PdfKey::Left => self.sideways(true),
            PdfKey::Right => self.sideways(false),
            PdfKey::ScreenUp => self.moves(|sheet| sheet.move_screen(true)),
            PdfKey::ScreenDown => self.moves(|sheet| sheet.move_screen(false)),
            PdfKey::PreviousPage => self.moves(|sheet| sheet.move_row(true)),
            PdfKey::NextPage => self.moves(|sheet| sheet.move_row(false)),
            PdfKey::First => self.moves(|sheet| sheet.go_to(0, None)),
            PdfKey::Last => self.moves(|sheet| sheet.go_to(usize::MAX, None)),
            PdfKey::Larger => return self.resize(|sheet| sheet.step(true)),
            PdfKey::Smaller => return self.resize(|sheet| sheet.step(false)),
            PdfKey::ActualSize => return self.resize(|sheet| sheet.set_fit(Fit::Zoom(1.0), None)),
            PdfKey::FitWidth => return self.resize(|sheet| sheet.set_fit(Fit::Width, None)),
            PdfKey::FitPage => return self.resize(|sheet| sheet.set_fit(Fit::Page, None)),
            PdfKey::Pairs => {
                let pairs = !self.pairs;
                self.pairs = pairs;
                self.moves(|sheet| sheet.set_pairs(pairs));
                return self.kept();
            }
            PdfKey::PickAll => self.pick_all(),
            PdfKey::Copy => return self.copy(),
            PdfKey::Print => return self.ask(Ask::Hold),
            PdfKey::Find => return self.open_find(),
            PdfKey::FindNext => return self.turn(false),
            PdfKey::FindPrevious => return self.turn(true),
            PdfKey::GoToPage => {
                let effects = self.close_bar();
                self.bar = Some(Bar::Page);
                return effects;
            }
        }
        Vec::new()
    }

    /// An arrow to the side: the pages move, or turn when they are not wider than the screen.
    fn sideways(&mut self, back: bool) {
        self.moves(|sheet| {
            if sheet.is_wide() {
                sheet.move_by(if back { -STEP } else { STEP }, 0.0);
            } else {
                sheet.move_row(back);
            }
        });
    }

    /// Esc: out of the search, then out of the full screen, then out of the window.
    fn back(&mut self) -> Vec<PdfEffect> {
        if self.bar.is_some() {
            return self.close_bar();
        }
        if self.full_screen {
            self.full_screen = false;
            return vec![PdfEffect::FullScreen(false)];
        }
        vec![PdfEffect::Close]
    }

    /// Reads the file again, at the place that shows.
    fn reload(&mut self) -> Vec<PdfEffect> {
        if let Some(sheet) = &self.sheet {
            self.again = sheet.place().map(|spot| (spot, sheet.current()));
            self.finding.begin_at(self.origin());
        }
        self.open_file()
    }

    // --- Picking --------------------------------------------------------------------------------

    /// What is under a point of the screen.
    pub fn under(&self, x: f64, y: f64) -> Under {
        let Some((spot, words)) = self.words_at(x, y) else {
            return Under::Nothing;
        };
        if link_at(words, spot).is_some() {
            return Under::Link;
        }
        if words.is_empty() {
            Under::Nothing
        } else {
            Under::Letters
        }
    }

    /// The address of the web that a link under a point of the screen leads to.
    pub fn address_at(&self, x: f64, y: f64) -> Option<&str> {
        let (spot, words) = self.words_at(x, y)?;
        match link_at(words, spot)? {
            Target::Web(address) => Some(address),
            Target::Page { .. } => None,
        }
    }

    /// The place on a page under a point of the screen, and the words of that page.
    fn words_at(&self, x: f64, y: f64) -> Option<(Spot, &PageWords)> {
        let sheet = self.sheet.as_ref()?;
        let spot = sheet.spot(x, y).filter(|spot| sheet.has(*spot))?;
        Some((spot, self.words.get(&spot.page)?))
    }

    /// The mouse was pressed at a point of the screen; `more` goes on from what is picked.
    pub fn press(&mut self, x: f64, y: f64, more: bool, press: Press) {
        let link = self.words_at(x, y);
        let link = link.and_then(|(spot, words)| link_at(words, spot).cloned());
        self.held_link = link.filter(|_| !more && press == Press::Once);
        self.leave_link();
        let grain = match press {
            Press::Once => Grain::Letter,
            Press::Twice => Grain::Word,
            Press::Thrice => Grain::Line,
        };
        let head = self.grain_at(x, y, grain);
        self.pressed = None;
        if more && let Some(picked) = &mut self.picked {
            picked.head = head.unwrap_or(picked.head);
            return;
        }
        self.picked = head.map(|head| Picked {
            grain,
            anchor: head,
            head,
        });
        if head.is_none() {
            let spot = self.sheet.as_ref().and_then(|sheet| sheet.spot(x, y));
            self.pressed = spot.map(|spot| (spot, grain));
        }
    }

    /// Picking begins where the mouse was pressed, when the words there are read by now.
    fn begin_picking(&mut self) {
        let Some((spot, grain)) = self.pressed else {
            return;
        };
        if let Some(head) = self.grain_of(spot, grain) {
            self.pressed = None;
            self.picked = Some(Picked {
                grain,
                anchor: head,
                head,
            });
        }
    }

    /// The mouse is at a point of the screen, or beside it, with its button held: what is picked
    /// reaches there. Past an edge the pages move.
    pub fn drag(&mut self, x: f64, y: f64) {
        let past = |at: f64, room: f64| {
            if at < 0.0 {
                -DRAGGED
            } else if at > room {
                DRAGGED
            } else {
                0.0
            }
        };
        let (width, height) = (self.room.width, self.room.height);
        let (aside, down) = (past(x, width), past(y, height));
        if aside.abs() + down.abs() > 0.0 {
            self.moves(|sheet| sheet.move_by(aside, down));
        }
        self.begin_picking();
        let Some(picked) = self.picked else {
            return;
        };
        let (x, y) = (x.clamp(0.0, width.max(0.0)), y.clamp(0.0, height.max(0.0)));
        if let Some(head) = self.grain_at(x, y, picked.grain) {
            self.picked = Some(Picked { head, ..picked });
        }
    }

    /// The button was let go at a point of the screen: a link that was pressed is followed, unless
    /// words were picked from there.
    pub fn release(&mut self, x: f64, y: f64) {
        self.pressed = None;
        let link = self.held_link.take();
        if self.has_selection() {
            return;
        }
        let here = self.words_at(x, y);
        let here = here.and_then(|(spot, words)| link_at(words, spot));
        if let Some(link) = link.filter(|link| here == Some(link)) {
            self.follow(link);
        }
    }

    /// What is picked at a point of the screen when picking goes by `grain`; `None` while the words
    /// of the page there are not known.
    fn grain_at(&self, x: f64, y: f64, grain: Grain) -> Option<(Point, Point)> {
        self.grain_of(self.sheet.as_ref()?.spot(x, y)?, grain)
    }

    fn grain_of(&self, spot: Spot, grain: Grain) -> Option<(Point, Point)> {
        let words = self.words.get(&spot.page)?;
        let row = row_of(spot.page);
        let range = match (grain, words.nearest(spot.x, spot.y)) {
            (Grain::Letter, _) | (_, None) => {
                let at = words.between(spot.x, spot.y);
                at..at
            }
            (Grain::Word, Some(at)) => words.word(at),
            (Grain::Line, Some(at)) => words.line(at),
        };
        let place = |at| Point { row, at };
        Some((place(range.start), place(range.end)))
    }

    pub fn has_selection(&self) -> bool {
        self.picked
            .is_some_and(|picked| picked.range().0 < picked.range().1)
    }

    fn pick_all(&mut self) {
        let Some((_, pages)) = self.place() else {
            return;
        };
        let end = Point {
            row: row_of(pages),
            at: 0,
        };
        let all = (Point::default(), end);
        self.picked = Some(Picked {
            grain: Grain::Line,
            anchor: all,
            head: all,
        });
    }

    fn copy(&mut self) -> Vec<PdfEffect> {
        let Some(picked) = self.picked.filter(|_| self.has_selection()) else {
            return Vec::new();
        };
        let (from, to) = picked.range();
        vec![PdfEffect::Ask(Ask::Copy(from, to))]
    }

    // --- Finding --------------------------------------------------------------------------------

    /// Shows the field of the search, and looks for what is picked when that is within a line, or
    /// for what was looked for last.
    fn open_find(&mut self) -> Vec<PdfEffect> {
        let opens = self.bar != Some(Bar::Find);
        let words = self.picked_words();
        let others = words.filter(|words| *words != self.wording().text);
        if !opens && others.is_none() {
            return Vec::new();
        }
        self.bar = Some(Bar::Find);
        self.finding.begin_at(self.origin());
        if let Some(words) = others {
            self.finding.write_words(words);
        }
        self.look(None, false)
    }

    /// What is picked, when it is a part of one line.
    fn picked_words(&self) -> Option<String> {
        let (from, to) = self.picked?.range();
        let words = self.words.get(&page_of(from.row))?;
        let is_one = from.row == to.row && from.at < to.at;
        let text = is_one.then(|| words.text(from.at..to.at))?;
        (!text.contains('\n')).then_some(text)
    }

    /// Where a search begins: at the place it is at, at what is picked on the screen, or at the
    /// first page there.
    fn origin(&self) -> Point {
        let visible = self.sheet.as_ref().map_or(0..0, Sheet::visible);
        let picked = self.picked.filter(|_| self.has_selection());
        let picked = picked.map(|picked| picked.range().0);
        let hit = self.finding.current().map(|hit| Point::of(&hit));
        hit.or(picked.filter(|from| visible.contains(&page_of(from.row))))
            .unwrap_or(Point {
                row: row_of(self.place().map_or(0, |(page, _)| page)),
                at: 0,
            })
    }

    pub fn close_bar(&mut self) -> Vec<PdfEffect> {
        if self.bar.take() != Some(Bar::Find) {
            return Vec::new();
        }
        self.finding.close();
        self.awaited = None;
        vec![PdfEffect::Ask(Ask::StopSearch)]
    }

    /// The search is written so now.
    pub fn find(&mut self, wording: Wording) -> Vec<PdfEffect> {
        if self.finding.write(wording) {
            self.look(None, false)
        } else {
            Vec::new()
        }
    }

    /// Looks for what is written, from where the search began, or on from `past`.
    fn look(&mut self, past: Option<Hit>, back: bool) -> Vec<PdfEffect> {
        self.numbers += 1;
        self.awaited = None;
        let search = self.finding.look(self.numbers, past, back);
        vec![PdfEffect::Ask(search.map_or(Ask::StopSearch, Ask::Search))]
    }

    /// Goes to the next place that was found, or to the one before.
    fn turn(&mut self, back: bool) -> Vec<PdfEffect> {
        if !self.finding.is_on() {
            let words = self.picked_words();
            let is_same = words.is_none_or(|words| words == self.wording().text);
            let last = self.finding.take_last().filter(|_| is_same);
            if last.is_none() || self.bar == Some(Bar::Find) {
                return self.open_find();
            }
            self.bar = Some(Bar::Find);
            return self.look(last, back);
        }
        match self.finding.turn(back) {
            Going::To(hit) => self.show(hit),
            Going::Look => return self.look(self.finding.current(), back),
            Going::Nowhere => {}
        }
        Vec::new()
    }

    /// Brings a place that was found on the screen: its page at first, when the words of that are
    /// not read yet.
    fn show(&mut self, hit: Hit) {
        let page = page_of(hit.row);
        let covered = self
            .words
            .get(&page)
            .map(|words| words.covered(range_of(&hit)));
        let Some(sheet) = &mut self.sheet else {
            return;
        };
        if let Some(place) = covered.as_deref().and_then(<[Place]>::first) {
            self.awaited = None;
            sheet.show(page, *place);
        } else {
            if !sheet.visible().contains(&page) {
                sheet.go_to(page, None);
            }
            self.awaited = covered.is_none().then_some(hit);
        }
    }

    // --- What shows -----------------------------------------------------------------------------

    /// The pages on the screen.
    pub fn pages(&self) -> Vec<PageView> {
        let Some(sheet) = &self.sheet else {
            return Vec::new();
        };
        sheet.visible().map(|page| self.page(sheet, page)).collect()
    }

    fn page(&self, sheet: &Sheet, page: usize) -> PageView {
        let area = sheet.area(page);
        let screen = self.screen();
        let held = self.pictures.get(page);
        let words = self.words.get(&page);
        let on_screen = |place: &Area| {
            let across = place.x < screen.width && place.x + place.width > 0.0;
            across && place.y < screen.height && place.y + place.height > 0.0
        };
        let areas = |range: Range<usize>| {
            let covered = words.map_or_else(Vec::new, |words| words.covered(range));
            let areas = covered.into_iter().map(|place| sheet.placed(page, place));
            areas.filter(on_screen)
        };
        let is_current = |hit: &Hit| self.finding.current().as_ref() == Some(hit);
        let searched = self.finding.searched();
        let hits = || searched.into_iter().flat_map(|it| it.in_row(row_of(page)));
        let current = hits().filter(|hit| is_current(hit));
        let others = hits().filter(|hit| !is_current(hit));
        let picked = self.picked.map(|picked| picked.range());
        let picked = picked.map_or(0..0, |range| self.picked_on(page, range));
        // A page whose picture is as sharp as its place needs no part over it.
        let part = held.and_then(|held| held.part.as_ref());
        let whole = held.and_then(|held| held.whole.as_ref());
        let scale = sheet.drawn_scale(page);
        let is_sharp = |picture: &Picture| picture.drawing.scale.to_bits() == scale.to_bits();
        let part = part.filter(|part| is_sharp(part));
        let place = |picture: &Picture| {
            let shown = shown(picture, area, &screen);
            (picture.pixels.clone(), picture.number, shown)
        };
        PageView {
            page,
            area,
            whole: whole.map(place),
            part: part.map(place),
            trouble: held.and_then(|held| held.trouble),
            marks: others
                .flat_map(|hit| areas(range_of(hit)))
                .take(MOST_MARKS)
                .collect(),
            current: current.flat_map(|hit| areas(range_of(hit))).collect(),
            picked: areas(picked).collect(),
            words: words.map_or_else(String::new, |words| {
                words.text(0..whole_words(words).end.min(SPOKEN))
            }),
        }
    }

    /// The letters of `page` that are between two places.
    fn picked_on(&self, page: usize, (from, to): (Point, Point)) -> Range<usize> {
        let row = row_of(page);
        let long = self.words.get(&page).map_or(0, |words| words.len());
        if from.row > row || to.row < row {
            return 0..0;
        }
        let begin = if from.row < row { 0 } else { from.at };
        let end = if to.row > row { long } else { to.at.min(long) };
        begin.min(end)..end
    }
}

/// A page as a row of a [`Point`].
fn row_of(page: usize) -> u64 {
    u64::try_from(page).unwrap_or(u64::MAX)
}

fn page_of(row: u64) -> usize {
    usize::try_from(row).unwrap_or(usize::MAX)
}

fn range_of(hit: &Hit) -> Range<usize> {
    hit.at..hit.at + hit.len
}

/// Where the link at `spot` leads.
fn link_at(words: &PageWords, spot: Spot) -> Option<&Target> {
    let within = |link: &&rf_preview::pdf::Link| {
        let across = (link.left..=link.right).contains(&spot.x);
        across && (link.top..=link.bottom).contains(&spot.y)
    };
    words.links.iter().find(within).map(|link| &link.to)
}
