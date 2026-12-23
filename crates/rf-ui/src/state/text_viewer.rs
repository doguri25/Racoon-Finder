//! What the text viewer does (VIEW-06): its keys and buttons, the lines that are picked, the
//! search, the encoding, and which rows of the file its worker reads.
//!
//! Nothing here reads a file or knows the window: the controller (`controller::text`) tells how
//! much room the text has, carries out what comes back ([`TextEffect`]), and hands in what the
//! worker answers.
//!
//! - **What is read.** The rows of some screens around the one that shows ([`Sheet`]), asked for by
//!   their place in the file. Until they come, what was there stays. One question is open at a
//!   time: an answer to an older one is dropped.
//! - **Picking** goes by characters, by words from a double click, and by lines from their
//!   numbers. It is kept by places in the file, so it reaches over any length of it.
//! - **Esc** closes the search, leaves the full screen, then closes the window.

use std::ops::Range;

use encoding_rs::Encoding;
use rf_core::VPath;
use rf_preview::shown::hex;
use rf_preview::text::{Hit, Row, TextError, Way};
use rf_vfs::CancelToken;
use unicode_segmentation::UnicodeSegmentation as _;

use super::finding::{Finding, Going, Tally, Wording};
use super::text_lines::{Piece, Widths};
use super::text_search::{Hits, Point, Search};
use super::text_sheet::{Line, Room, Sheet};
use crate::keys::TextKey;
use crate::settings::{TEXT_ZOOMS, TextSettings};

/// The screens of rows that are read before the one that shows, and after it.
const AROUND: usize = 3;
/// The largest step of the size of the text, in percent of the app's.
const ZOOM_STEP: u16 = 10;
/// What is copied at most, in bytes of the file; and of one that shows its bytes, which take more
/// letters than they are.
const MOST_COPIED: u64 = 64 * 1024 * 1024;
const MOST_BYTES_COPIED: u64 = 4 * 1024 * 1024;
/// How far the wheel's delta moves by a line, in logical pixels: a notch is 60, three lines.
const DELTA_OF_LINE: f32 = 20.0;
/// How far an arrow moves a text that is not wrapped, in letters.
const LETTERS: f32 = 8.0;
/// How far a drag past its side moves it at a time.
const DRAGGED_LETTERS: f32 = 3.0;

/// Why a file does not show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoText {
    /// It is stored online only: opening it would download it.
    OnlineOnly,
    /// It is in an archive whose password is not known.
    Locked,
    /// It is in an archive, and too large to be unpacked into the memory.
    TooLarge,
    Unavailable,
}

/// Where the rows that are asked for are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Around the row that begins at this byte.
    Row(u64),
    /// Around the row that has this byte in it.
    Byte(u64),
    /// Around the line with this number, from 1; the last one, when there are fewer.
    Line(u64),
    /// Before the end of the file.
    End,
}

/// Rows a worker reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadRows {
    /// The number of the question: it comes back with the answer.
    pub number: u64,
    pub place: Place,
    /// How many rows are wanted before the one that is asked for, and from it on.
    pub around: usize,
}

/// What is known of the open file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFacts {
    /// It shows its bytes, and is read in no encoding.
    pub bytes: bool,
    pub encoding: &'static Encoding,
    /// Where its text begins and ends.
    pub start: u64,
    pub end: u64,
    /// The lines that were counted so far, and whether those are all.
    pub lines: u64,
    pub counted: bool,
    /// Another program has written to it.
    pub stale: bool,
}

/// What is asked about the open file.
#[derive(Clone, Debug)]
pub enum Ask {
    /// These rows, in the place of those asked for before.
    Rows(ReadRows),
    /// This search, in the place of the one before.
    Search(Search),
    StopSearch,
    /// The text from the first place to the second.
    Copy(Point, Point),
    /// Whether the file is still the one that was opened.
    Look,
}

/// What comes of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// The file is open, or why it is not.
    Opened(Result<FileFacts, NoText>),
    /// The rows of the question numbered `number`; the one that was asked for is `at` among them.
    Rows {
        number: u64,
        rows: Vec<Row>,
        at: usize,
        facts: FileFacts,
    },
    /// The lines are counted, or the file was looked at.
    Facts(FileFacts),
    Found(Hits),
    /// The text for the clipboard.
    Copied(String),
    /// The file cannot be read on; the question with this number, if one was open, has no answer.
    Failed(TextError, Option<u64>),
}

/// What the viewer asks of its controller.
#[derive(Clone, Debug)]
pub enum TextEffect {
    /// Opens the file, read in this way, and closes the one before.
    Open(Way),
    /// The worker is asked this about the open file.
    Ask(Ask),
    /// This text goes to the clipboard.
    Clipboard(String),
    FullScreen(bool),
    /// The list of the encodings opens.
    ShowEncodings,
    /// Long lines are wrapped from now on, or not: the settings keep it.
    KeepWrap(bool),
    /// The size of the text, in percent: the settings keep it.
    KeepZoom(u16),
    Close,
}

/// What the line under the text has room for besides the buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    Find,
    /// The number of a line to go to.
    Line,
}

/// Something that is said beside the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// The file changed since it was opened.
    Changed,
    /// It cannot be read any more.
    Gone,
    /// What is picked is more than this many bytes of the file, which is too much to copy.
    TooMuch(u64),
    Copied,
    /// The clipboard does not take it.
    NotCopied,
}

impl Note {
    /// Whether it goes away by itself.
    pub fn passes(self) -> bool {
        !matches!(self, Note::Changed | Note::Gone)
    }
}

/// What is to show once the rows that were asked for are there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    /// What was at the top.
    Keep,
    /// The row that was asked for, at the top.
    Top,
    /// The end of the file, at the foot.
    End,
    /// This place.
    Show(Point),
    /// The line that was asked for, picked.
    Line,
}

/// By what picking goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grain {
    Character,
    Word,
    Row,
}

/// What is picked: from where it began to where it is now, each a range as long as a grain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// What shows in the place of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Showing {
    /// The file is being read.
    Reading,
    Text,
    /// The file has nothing in it.
    Empty,
    No(NoText),
}

/// A line of the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenLine {
    /// The number of its line in the file, where that begins and is known; among bytes, the place
    /// of the first one of the row.
    pub number: Option<u64>,
    pub piece: Piece,
    /// What was found in it: where it begins, how long it is, and whether it is the current one.
    pub marks: Vec<(f32, f32, bool)>,
    /// What of it is picked: where that begins and how long it is.
    pub picked: Option<(f32, f32)>,
}

/// The text viewer.
#[derive(Debug)]
pub struct TextViewer {
    path: VPath,
    settings: TextSettings,
    /// How the file is to be read, by its encoding or as bytes.
    way: Way,
    opened: Option<Result<FileFacts, NoText>>,
    sheet: Sheet,
    /// The last number of a question, and the question that is open.
    numbers: u64,
    asked: Option<(u64, Place, Goal)>,
    /// The rows that are held were read when all lines were counted, and have their numbers.
    numbered: bool,
    /// What shows once a file is open again: a share of the file, or its end.
    again: Option<Place>,
    /// Where the row at the top was asked for when the way to read the file last changed. A row of
    /// text and one of bytes seldom begin at the same place: to and fro would lead upwards.
    came_from: Option<u64>,
    /// What of a line the wheel turned.
    rolled: f32,
    picked: Option<Picked>,
    finding: Finding,
    bar: Option<Bar>,
    /// What was written for the number of a line is none.
    misread: bool,
    note: Option<Note>,
    full_screen: bool,
}

impl TextViewer {
    /// The viewer of the file `path`, with characters as wide as `widths` says.
    pub fn open(
        path: VPath,
        settings: TextSettings,
        widths: Widths,
    ) -> (TextViewer, Vec<TextEffect>) {
        let viewer = TextViewer {
            path,
            settings,
            way: Way::Told,
            opened: None,
            sheet: Sheet::new(widths, settings.wrap),
            numbers: 0,
            asked: None,
            numbered: false,
            again: None,
            came_from: None,
            rolled: 0.0,
            picked: None,
            finding: Finding::default(),
            bar: None,
            misread: false,
            note: None,
            full_screen: false,
        };
        (viewer, vec![TextEffect::Open(Way::Told)])
    }

    /// The viewer goes on with the file `path`.
    pub fn reopen(&mut self, path: VPath) -> Vec<TextEffect> {
        self.path = path;
        self.way = Way::Told;
        self.again = None;
        self.came_from = None;
        self.bar = None;
        self.finding = Finding::default();
        self.sheet.to_left_edge();
        self.open_file()
    }

    fn open_file(&mut self) -> Vec<TextEffect> {
        self.opened = None;
        self.asked = None;
        self.picked = None;
        self.note = None;
        self.finding.drop_found();
        self.sheet.put(Vec::new(), 0..0);
        vec![TextEffect::Open(self.way)]
    }

    pub fn path(&self) -> &VPath {
        &self.path
    }

    pub fn settings(&self) -> TextSettings {
        self.settings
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

    /// Whether what was written for the number of a line is none.
    pub fn has_misread(&self) -> bool {
        self.misread
    }

    pub fn wording(&self) -> &Wording {
        self.finding.wording()
    }

    pub fn note(&self) -> Option<Note> {
        self.note
    }

    /// What is said beside the text was read.
    pub fn note_seen(&mut self) {
        self.note = None;
    }

    /// The text that was copied is on the clipboard, or the clipboard does not take it.
    pub fn copied(&mut self, done: bool) {
        self.note = Some(if done { Note::Copied } else { Note::NotCopied });
    }

    /// How the file was chosen to be read.
    pub fn way(&self) -> Way {
        self.way
    }

    /// The file shows its bytes.
    pub fn is_bytes(&self) -> bool {
        self.facts().is_some_and(|facts| facts.bytes)
    }

    /// Long lines are wrapped. Rows of bytes never are: they stand under each other.
    pub fn wraps(&self) -> bool {
        self.settings.wrap && !self.is_bytes()
    }

    /// What is known of the file, once it is open.
    pub fn facts(&self) -> Option<FileFacts> {
        self.opened.and_then(Result::ok)
    }

    pub fn has_selection(&self) -> bool {
        self.picked
            .is_some_and(|picked| picked.range().0 < picked.range().1)
    }

    /// The text has `room`: how large the app's text is, and how high a line of a size.
    pub fn room(
        &mut self,
        width: f32,
        height: f32,
        size: f32,
        line: fn(f32) -> f32,
    ) -> Vec<TextEffect> {
        let size = size * f32::from(self.settings.zoom) / 100.0;
        let changed = self.sheet.set_room(Room {
            width: width.max(0.0),
            height: height.max(0.0),
            size,
            line: line(size),
        });
        if changed { self.fill() } else { Vec::new() }
    }

    /// The worker told something of the file that is open, or was to be.
    pub fn told(&mut self, told: Told) -> Vec<TextEffect> {
        match told {
            Told::Opened(opened) => self.opened(opened),
            Told::Rows {
                number,
                rows,
                at,
                facts,
            } => self.rows_came(number, rows, at, facts),
            Told::Facts(facts) => self.counted(facts),
            Told::Found(hits) => self.found(hits),
            Told::Copied(text) => vec![TextEffect::Clipboard(text)],
            Told::Failed(error, question) => {
                self.failed(error, question);
                Vec::new()
            }
        }
    }

    /// The file is open, or why it is not.
    fn opened(&mut self, opened: Result<FileFacts, NoText>) -> Vec<TextEffect> {
        self.opened = Some(opened);
        let Ok(facts) = opened else {
            return Vec::new();
        };
        if self.sheet.wraps() != self.wraps() {
            self.sheet.set_wraps(self.wraps());
        }
        if self.finding.look_in_bytes(facts.bytes) {
            // Rows of bytes are short: far to the right there is nothing.
            self.sheet.to_left_edge();
        }
        let (place, goal) = match self.again.take() {
            Some(Place::End) => (Place::End, Goal::End),
            Some(place) => (place, Goal::Top),
            None => (Place::Byte(facts.start), Goal::Top),
        };
        let mut effects = self.ask(place, goal);
        if self.bar == Some(Bar::Find) {
            effects.extend(self.look(None, false));
            self.finding.stay();
        }
        effects
    }

    /// Asks for the rows around `place`, for `goal`.
    fn ask(&mut self, place: Place, goal: Goal) -> Vec<TextEffect> {
        self.numbers += 1;
        self.asked = Some((self.numbers, place, goal));
        vec![TextEffect::Ask(Ask::Rows(ReadRows {
            number: self.numbers,
            place,
            around: self.around(),
        }))]
    }

    /// How many rows are held before what shows, and after it.
    fn around(&self) -> usize {
        AROUND * (self.sheet.whole_lines() + 1)
    }

    /// Asks for more rows, when what shows is near the first or the last of them, or for the numbers
    /// of their lines, once those are counted.
    fn fill(&mut self) -> Vec<TextEffect> {
        let counted = self.facts().is_some_and(|facts| facts.counted);
        let unnumbered = counted && !self.numbered && !self.sheet.is_empty();
        let wants = unnumbered || self.sheet.is_short(self.sheet.whole_lines());
        if self.asked.is_some() || !wants {
            return Vec::new();
        }
        self.ask(Place::Row(self.sheet.top().row), Goal::Keep)
    }

    /// The worker read `rows`, for the question numbered `number`; the one that was asked for is
    /// `at` among them.
    fn rows_came(
        &mut self,
        number: u64,
        rows: Vec<Row>,
        at: usize,
        facts: FileFacts,
    ) -> Vec<TextEffect> {
        let Some((_, place, goal)) = self.asked.filter(|(asked, ..)| *asked == number) else {
            return Vec::new();
        };
        self.asked = None;
        self.facts_are(facts);
        self.numbered = facts.counted;
        let top = self.sheet.top();
        let asked_for = rows.get(at).map(|row| (row.start, row.next));
        self.sheet.put(rows, facts.start..facts.end);
        let begin = |row| Point { row, at: 0 };
        match goal {
            Goal::Keep => self.sheet.stand_on(top),
            Goal::Top => {
                if let Some((start, _)) = asked_for {
                    self.sheet.stand_on(begin(start));
                }
            }
            Goal::End => self.sheet.to_end(),
            Goal::Show(point) => {
                self.sheet.stand_on(top);
                self.sheet.show(point);
            }
            Goal::Line => {
                if let Some((start, next)) = asked_for {
                    self.sheet.stand_on(top);
                    self.sheet.show(begin(start));
                    let line = (begin(start), begin(next));
                    self.picked = Some(Picked {
                        grain: Grain::Row,
                        anchor: line,
                        head: line,
                    });
                }
            }
        }
        // Not again for the same rows: there is no more of the file than what came.
        if goal == Goal::Keep && place == Place::Row(self.sheet.top().row) {
            Vec::new()
        } else {
            self.fill()
        }
    }

    fn facts_are(&mut self, facts: FileFacts) {
        // Once: whoever closes what is said of it has read it.
        let known = self.facts().is_some_and(|before| before.stale);
        self.opened = Some(Ok(facts));
        if facts.stale && !known {
            self.note = Some(Note::Changed);
        }
    }

    /// The worker counted on; the lines that have no number yet get theirs once it is through.
    fn counted(&mut self, facts: FileFacts) -> Vec<TextEffect> {
        self.facts_are(facts);
        self.fill()
    }

    /// The file could not be read on, nor `question` be answered.
    fn failed(&mut self, error: TextError, question: Option<u64>) {
        if error == TextError::Cancelled {
            return;
        }
        if self
            .asked
            .is_some_and(|(asked, ..)| Some(asked) == question)
        {
            self.asked = None;
            // There is nothing to show, and nothing more comes.
            if self.sheet.is_empty() {
                self.opened = Some(Err(NoText::Unavailable));
            }
        }
        self.note = match error {
            TextError::Changed => Some(Note::Changed),
            TextError::Gone => Some(Note::Gone),
            TextError::Cancelled => self.note,
        };
    }

    /// The window came to the front: whether the file changed is looked at.
    pub fn look_again(&mut self) -> Vec<TextEffect> {
        match self.facts() {
            Some(facts) if !facts.stale => vec![TextEffect::Ask(Ask::Look)],
            _ => Vec::new(),
        }
    }

    // --- Moving ---------------------------------------------------------------------------------

    fn move_by(&mut self, count: usize, back: bool) -> Vec<TextEffect> {
        // Whoever moves on does not wait any more for a line that is not counted up to.
        if matches!(self.asked, Some((_, Place::Line(_), _))) {
            self.asked = None;
        }
        self.sheet.move_by(count, back);
        self.fill()
    }

    /// The wheel turned by `x` and `y`, up and to the left when they are more than nothing.
    pub fn wheel(&mut self, x: f32, y: f32) -> Vec<TextEffect> {
        self.sheet.move_sideways(-x);
        if (y > 0.0) == (self.rolled < 0.0) {
            self.rolled = 0.0;
        }
        self.rolled += y / DELTA_OF_LINE;
        let lines = self.rolled.trunc();
        self.rolled -= lines;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a wheel turns by few lines"
        )]
        let count = lines.abs().min(1e4) as usize;
        if count == 0 {
            return Vec::new();
        }
        self.move_by(count, lines > 0.0)
    }

    /// The bar beside the text was taken to `at`, from 0 to 1.
    pub fn bar_to(&mut self, at: f64) -> Vec<TextEffect> {
        if at >= 1.0 {
            return self.go_to_end();
        }
        self.ask(Place::Byte(self.sheet.byte_of_bar(at)), Goal::Top)
    }

    fn go_to_end(&mut self) -> Vec<TextEffect> {
        self.ask(Place::End, Goal::End)
    }

    fn go_to_start(&mut self) -> Vec<TextEffect> {
        self.sheet.to_left_edge();
        let start = self.facts().map_or(0, |facts| facts.start);
        self.ask(Place::Byte(start), Goal::Top)
    }

    /// Shows `point`, which is read when it is not held.
    fn show(&mut self, point: Point) -> Vec<TextEffect> {
        if self.sheet.has(point) {
            self.sheet.show(point);
            self.asked = None;
            return self.fill();
        }
        self.ask(Place::Row(point.row), Goal::Show(point))
    }

    /// Goes to the line whose number was written, when it is one; among bytes, to the one whose
    /// place was, in hexadecimal digits as the places show. One past the end leads to the end.
    pub fn go_to_line(&mut self, number: &str) -> Vec<TextEffect> {
        let place = if self.is_bytes() {
            let digits: String = number.split_whitespace().collect();
            let digits = digits.to_ascii_lowercase();
            let digits = digits.strip_prefix("0x").unwrap_or(&digits);
            let digits = digits.strip_suffix('h').unwrap_or(digits);
            number_of(digits, 16).map(Place::Byte)
        } else {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            number_of(&digits, 10).map(|line| Place::Line(line.max(1)))
        };
        if self.facts().is_none() {
            return Vec::new();
        }
        let Some(place) = place else {
            self.misread = true;
            return Vec::new();
        };
        self.bar = None;
        self.misread = false;
        self.ask(place, Goal::Line)
    }

    // --- Keys -----------------------------------------------------------------------------------

    /// What `key` does. Moving needs an open file.
    pub fn key(&mut self, key: TextKey) -> Vec<TextEffect> {
        let page = self.sheet.whole_lines().saturating_sub(1).max(1);
        let is_open = self.facts().is_some();
        match key {
            TextKey::Close => vec![TextEffect::Close],
            TextKey::Back => self.back(),
            TextKey::FullScreen => {
                self.full_screen = !self.full_screen;
                vec![TextEffect::FullScreen(self.full_screen)]
            }
            TextKey::Wrap if self.is_bytes() => Vec::new(),
            TextKey::Wrap => self.set(TextSettings {
                wrap: !self.settings.wrap,
                ..self.settings
            }),
            TextKey::Larger => self.zoom(self.settings.zoom.saturating_add(ZOOM_STEP)),
            TextKey::Smaller => self.zoom(self.settings.zoom.saturating_sub(ZOOM_STEP)),
            TextKey::ActualSize => self.zoom(100),
            TextKey::Reload => self.reload(),
            TextKey::Encodings => vec![TextEffect::ShowEncodings],
            _ if !is_open => Vec::new(),
            TextKey::Up => self.move_by(1, true),
            TextKey::Down => self.move_by(1, false),
            TextKey::PageUp => self.move_by(page, true),
            TextKey::PageDown => self.move_by(page, false),
            TextKey::First => self.go_to_start(),
            TextKey::Last => self.go_to_end(),
            TextKey::Left => self.move_letters(-LETTERS),
            TextKey::Right => self.move_letters(LETTERS),
            TextKey::PickUp => self.pick_on(true),
            TextKey::PickDown => self.pick_on(false),
            TextKey::PickAll => {
                self.pick_all();
                Vec::new()
            }
            TextKey::Copy => self.copy(),
            TextKey::Find => self.open_find(),
            TextKey::FindNext => self.turn(false),
            TextKey::FindPrevious => self.turn(true),
            TextKey::GoToLine => {
                let effects = self.close_bar();
                self.bar = Some(Bar::Line);
                self.misread = false;
                effects
            }
        }
    }

    fn move_letters(&mut self, letters: f32) -> Vec<TextEffect> {
        self.sheet.move_sideways(letters * 0.6 * self.sheet.size());
        Vec::new()
    }

    /// Esc: out of the search, then out of the full screen, then out of the window.
    fn back(&mut self) -> Vec<TextEffect> {
        if self.bar.is_some() {
            return self.close_bar();
        }
        if self.full_screen {
            self.full_screen = false;
            return vec![TextEffect::FullScreen(false)];
        }
        vec![TextEffect::Close]
    }

    fn zoom(&mut self, zoom: u16) -> Vec<TextEffect> {
        let zoom = zoom.clamp(*TEXT_ZOOMS.start(), *TEXT_ZOOMS.end());
        self.set(TextSettings {
            zoom,
            ..self.settings
        })
    }

    /// The settings are `settings`; the next [`Self::room`] lays the text out by them.
    fn set(&mut self, settings: TextSettings) -> Vec<TextEffect> {
        if settings == self.settings {
            return Vec::new();
        }
        let mut effects = Vec::new();
        if settings.wrap != self.settings.wrap {
            self.sheet.set_wraps(settings.wrap);
            effects.push(TextEffect::KeepWrap(settings.wrap));
        }
        if settings.zoom != self.settings.zoom {
            effects.push(TextEffect::KeepZoom(settings.zoom));
        }
        self.settings = settings;
        effects.extend(self.fill());
        effects
    }

    /// Reads the file again from its start, at the place that shows; at the end, when that shows:
    /// a log has grown there.
    fn reload(&mut self) -> Vec<TextEffect> {
        let (at, shows) = self.sheet.bar();
        if self.sheet.is_empty() {
            // It was to be read already, and did not show yet: it goes on to the same place.
            let asked = self.asked.map(|(_, place, _)| place);
            self.again = self.again.or(asked);
        } else {
            self.again = Some(if at >= 1.0 && shows < 1.0 {
                Place::End
            } else {
                Place::Byte(self.top_place())
            });
            self.finding.begin_at(self.origin());
        }
        self.open_file()
    }

    /// The place in the file at the top of the screen: the one that was asked for, as long as the
    /// row it is in is there.
    fn top_place(&self) -> u64 {
        let top = self.sheet.top().row;
        let row = self.sheet.rows().find(|row| row.start == top);
        let within = |at: &u64| row.is_some_and(|row| (row.start..row.next).contains(at));
        self.came_from.filter(within).unwrap_or(top)
    }

    /// Reads the file in this `way`, at the place that shows.
    pub fn choose(&mut self, way: Way) -> Vec<TextEffect> {
        self.way = way;
        if !self.sheet.is_empty() {
            self.came_from = Some(self.top_place());
        }
        let effects = self.reload();
        // The same row has other bytes in its text now.
        self.finding.rows_changed();
        effects
    }

    // --- Picking --------------------------------------------------------------------------------

    /// The mouse was pressed at a point of the text's room, `x` below 0 on the numbers; `more`
    /// goes on from what is picked, and `twice` picks a word.
    pub fn press(&mut self, x: f32, y: f32, more: bool, twice: bool) {
        let grain = if x < 0.0 {
            Grain::Row
        } else if twice {
            Grain::Word
        } else {
            Grain::Character
        };
        if self.sheet.is_empty() {
            return;
        }
        let head = self.grain_at(x, y, grain);
        self.picked = match self.picked {
            Some(picked) if more => Some(Picked { head, ..picked }),
            _ => Some(Picked {
                grain,
                anchor: head,
                head,
            }),
        };
    }

    /// The mouse is at a point of the text's room, or beside it, with its button held: what is
    /// picked reaches there. Above and under the text it moves by a line, and beside a text that
    /// is not wrapped it moves sideways.
    pub fn drag(&mut self, x: f32, y: f32, height: f32) -> Vec<TextEffect> {
        let Some(picked) = self.picked else {
            return Vec::new();
        };
        let effects = if y < 0.0 {
            self.move_by(1, true)
        } else if y > height {
            self.move_by(1, false)
        } else {
            Vec::new()
        };
        if picked.grain != Grain::Row {
            if x < 0.0 {
                self.move_letters(-DRAGGED_LETTERS);
            } else if x > self.sheet.width() {
                self.move_letters(DRAGGED_LETTERS);
            }
        }
        let y = y.clamp(0.0, (height - 1.0).max(0.0));
        let head = self.grain_at(x, y, picked.grain);
        self.picked = Some(Picked { head, ..picked });
        effects
    }

    /// What is picked at a point of the text's room when picking goes by `grain`.
    fn grain_at(&self, x: f32, y: f32, grain: Grain) -> (Point, Point) {
        let point = match grain {
            Grain::Word => self.sheet.character_at(x, y),
            Grain::Character | Grain::Row => self.sheet.point_at(x, y),
        };
        let row = self.sheet.rows().find(|row| row.start == point.row);
        match (grain, row) {
            (Grain::Word, Some(row)) => {
                let word = word_at(&row.text, point.at);
                let place = |at| Point { row: row.start, at };
                (place(word.start), place(word.end))
            }
            (Grain::Row, Some(row)) => whole_row(row),
            _ => (point, point),
        }
    }

    /// Picks the next line with those that are picked, or the one before (Shift with an arrow);
    /// when nothing is, the one that was pressed last, or the first one of the screen.
    fn pick_on(&mut self, back: bool) -> Vec<TextEffect> {
        let whole = |start: u64| {
            let mut rows = self.sheet.rows();
            rows.find(|row| row.start == start).map(whole_row)
        };
        let (anchor, head) = match self.picked {
            Some(picked) if self.has_selection() => {
                let start = picked.head.0.row;
                let rows: Vec<&Row> = self.sheet.rows().collect();
                let Some(at) = rows.iter().position(|row| row.start == start) else {
                    // Far from what shows: it comes on the screen first.
                    return self.show(picked.head.0);
                };
                let next = if back {
                    rows.get(at.saturating_sub(1))
                } else {
                    rows.get(at + 1).or(rows.get(at))
                };
                // What was picked by letters or words is picked by lines from now on.
                let row = Point {
                    row: picked.anchor.0.row,
                    at: 0,
                };
                let anchor = whole(row.row).unwrap_or((row, picked.anchor.1));
                (Some(anchor), next.map(|row| whole_row(row)))
            }
            pressed => {
                let pressed = pressed.map(|picked| picked.head.0);
                let pressed = pressed.filter(|point| self.sheet.shows(*point));
                (None, whole(pressed.unwrap_or(self.sheet.top()).row))
            }
        };
        let Some(head) = head else {
            return Vec::new();
        };
        self.picked = Some(Picked {
            grain: Grain::Row,
            anchor: anchor.unwrap_or(head),
            head,
        });
        self.show(head.0)
    }

    fn pick_all(&mut self) {
        let Some(facts) = self.facts() else {
            return;
        };
        let place = |row| Point { row, at: 0 };
        let all = (place(facts.start), place(facts.end));
        self.picked = Some(Picked {
            grain: Grain::Row,
            anchor: all,
            head: all,
        });
    }

    fn copy(&mut self) -> Vec<TextEffect> {
        let Some(picked) = self.picked.filter(|_| self.has_selection()) else {
            return Vec::new();
        };
        let (from, to) = picked.range();
        let most = if self.is_bytes() {
            MOST_BYTES_COPIED
        } else {
            MOST_COPIED
        };
        if to.row - from.row > most {
            self.note = Some(Note::TooMuch(most));
            return Vec::new();
        }
        vec![TextEffect::Ask(Ask::Copy(from, to))]
    }

    // --- Finding --------------------------------------------------------------------------------

    /// Shows the field of the search, and looks for what is picked when that is within a line, or
    /// for what was looked for last.
    fn open_find(&mut self) -> Vec<TextEffect> {
        let opens = self.bar != Some(Bar::Find);
        let words = self.picked_words();
        let others = words.filter(|(_, words)| *words != self.wording().text);
        if !opens && others.is_none() {
            return Vec::new();
        }
        self.bar = Some(Bar::Find);
        if let Some((from, words)) = others {
            self.finding.begin_at(from);
            self.finding.write_words(words);
        } else {
            self.finding.begin_at(self.origin());
        }
        self.look(None, false)
    }

    /// What is picked, when it is a part of one row, and where it begins. Among bytes, those whose
    /// digits or letters are picked, a half of one too.
    fn picked_words(&self) -> Option<(Point, String)> {
        let (from, to) = self.picked?.range();
        let row = self.sheet.rows().find(|row| row.start == from.row)?;
        if self.is_bytes() && from.row == to.row && from.at < to.at {
            let all: Vec<u8> = hex::bytes(&row.text).collect();
            let within = hex::within(from.at..to.at, all.len());
            let from = Point {
                row: row.start,
                at: hex::column(within.start),
            };
            let picked = all.get(within)?;
            let digits: Vec<String> = picked.iter().map(|byte| format!("{byte:02x}")).collect();
            return (!digits.is_empty()).then(|| (from, digits.join(" ")));
        }
        let words = (from.row == to.row).then(|| row.text.get(from.at..to.at))?;
        let words = words.filter(|words| !words.is_empty())?;
        Some((from, words.to_owned()))
    }

    /// Where a search begins: at the place it is at, at what is picked on the screen, or at the
    /// top of that.
    fn origin(&self) -> Point {
        let hit = self.finding.current();
        let picked = self.picked.filter(|_| self.has_selection());
        let picked = picked.map(|picked| picked.range().0);
        hit.map(|hit| Point::of(&hit))
            .or(picked.filter(|from| self.sheet.shows(*from)))
            .unwrap_or_else(|| self.sheet.top())
    }

    pub fn close_bar(&mut self) -> Vec<TextEffect> {
        let was = self.bar.take();
        if was != Some(Bar::Find) {
            return Vec::new();
        }
        self.finding.close();
        vec![TextEffect::Ask(Ask::StopSearch)]
    }

    /// The search is written so now.
    pub fn find(&mut self, wording: Wording) -> Vec<TextEffect> {
        if self.finding.write(wording) {
            self.look(None, false)
        } else {
            Vec::new()
        }
    }

    /// Looks for what is written, from where the search began, or on from `past`.
    fn look(&mut self, past: Option<Hit>, back: bool) -> Vec<TextEffect> {
        self.numbers += 1;
        let search = self.finding.look(self.numbers, past, back);
        let ask = search.map_or(Ask::StopSearch, Ask::Search);
        vec![TextEffect::Ask(ask)]
    }

    /// The worker found something.
    fn found(&mut self, hits: Hits) -> Vec<TextEffect> {
        match self.finding.found(hits) {
            Some(hit) => self.show(Point::of(&hit)),
            None => Vec::new(),
        }
    }

    /// Goes to the next place that was found, or to the one before.
    pub fn turn(&mut self, back: bool) -> Vec<TextEffect> {
        if !self.finding.is_on() {
            // Nothing is looked for: what is picked is, or the search that was closed goes on, or
            // what is written next is looked for.
            let words = self.picked_words();
            let is_same = words.is_none_or(|(_, words)| words == self.wording().text);
            let last = self.finding.take_last().filter(|_| is_same);
            if last.is_none() || self.bar == Some(Bar::Find) {
                return self.open_find();
            }
            self.bar = Some(Bar::Find);
            return self.look(last, back);
        }
        match self.finding.turn(back) {
            Going::To(hit) => self.show(Point::of(&hit)),
            Going::Look => self.look(self.finding.current(), back),
            Going::Nowhere => Vec::new(),
        }
    }

    /// How far the search is.
    pub fn tally(&self) -> Tally {
        self.finding.tally()
    }

    // --- What shows -----------------------------------------------------------------------------

    pub fn showing(&self) -> Showing {
        match self.opened {
            None => Showing::Reading,
            Some(Err(why)) => Showing::No(why),
            Some(Ok(facts)) if facts.start >= facts.end => Showing::Empty,
            Some(Ok(_)) if self.sheet.is_empty() => Showing::Reading,
            Some(Ok(_)) => Showing::Text,
        }
    }

    /// Where the screen is in the file, from 0 to 1, and how much of the file it shows.
    pub fn place(&self) -> (f64, f64) {
        self.sheet.bar()
    }

    /// How many digits the longest number of a line may have: four at least; among bytes, the
    /// longest place.
    fn digits(&self) -> usize {
        if let Some(facts) = self.facts().filter(|facts| facts.bytes) {
            return format!("{:08x}", facts.end).len();
        }
        let last = self.sheet.rows().rev().find_map(|row| row.line);
        let lines = self
            .facts()
            .map_or(0, |facts| facts.lines)
            .max(last.unwrap_or(0));
        lines.to_string().len().max(4)
    }

    /// The characters are as wide as `widths` says from now on: the font is another one.
    pub fn measure_anew(&mut self, widths: Widths) {
        self.sheet.measure_anew(widths);
    }

    /// How wide the longest number of a line may be.
    pub fn numbers_width(&self) -> f32 {
        self.sheet.width_of(&"0".repeat(self.digits()))
    }

    /// How large the characters are, and how high a line is.
    pub fn sizes(&self) -> (f32, f32) {
        (self.sheet.size(), self.sheet.line_height())
    }

    /// The lines of the screen, from the top.
    pub fn lines(&self) -> Vec<ScreenLine> {
        let picked = self.picked.map(|picked| picked.range());
        let bytes = self.is_bytes().then(|| self.found_bytes());
        let marks = |row: &Row| match &bytes {
            Some(found) => byte_marks(row, found),
            None => self.marks(row),
        };
        self.sheet
            .lines()
            .map(|line| self.screen_line(line, picked, marks(line.row)))
            .collect()
    }

    fn screen_line(
        &self,
        line: Line<'_>,
        picked: Option<(Point, Point)>,
        marks: Vec<(Range<usize>, bool)>,
    ) -> ScreenLine {
        let Line { row, laid, line } = line;
        let span = laid.span(line);
        let (left, width) = (self.sheet.left(), self.sheet.width());
        let ends = |range: Range<usize>| {
            let from = laid.x_of(line, range.start.max(span.start));
            let to = laid.x_of(line, range.end.min(span.end));
            (from - left, to - left)
        };
        // Within the room: what is far outside has no place on a screen.
        let place = |(from, to): (f32, f32)| {
            let (from, to) = (from.clamp(-2.0, width), to.clamp(-2.0, width));
            (from, to - from)
        };
        let is_last = line + 1 == laid.count();
        let picked = picked.and_then(|(from, to)| {
            let begin = if from.row < row.start { 0 } else { from.at };
            let past = to.row > row.start;
            let end = if past { row.text.len() } else { to.at };
            let outside = from.row > row.start || to.row < row.start;
            if outside || begin > span.end || end < span.start || (begin, past) == (end, false) {
                return None;
            }
            let (x, long) = place(ends(begin..end));
            // The end of the line is picked too: some more shows for it.
            let more = if past && is_last {
                0.5 * self.sheet.size()
            } else {
                0.0
            };
            (long + more > 0.0).then_some((x, long + more))
        });
        ScreenLine {
            number: if self.is_bytes() {
                Some(row.start)
            } else {
                row.line.filter(|_| row.first && line == 0)
            },
            piece: laid.piece(row, line, left, width),
            marks: marks
                .into_iter()
                .filter(|(range, _)| range.start < span.end && range.end > span.start)
                .map(|(range, current)| (ends(range), current))
                .filter(|((from, to), _)| *to > 0.0 && *from < width)
                .map(|(ends, current)| {
                    let (x, long) = place(ends);
                    (x, long, current)
                })
                .collect(),
            picked,
        }
    }

    /// What was found in `row`, and whether each is the current place.
    fn marks(&self, row: &Row) -> Vec<(Range<usize>, bool)> {
        let Some(searched) = self.finding.searched() else {
            return Vec::new();
        };
        let current = searched.current().filter(|hit| hit.row == row.start);
        let mut marks: Vec<_> = searched
            .pattern()
            .places_in(&row.text)
            .into_iter()
            .filter(|range| current.is_none_or(|hit| hit.at != range.start))
            .map(|range| (range, false))
            .collect();
        if let Some(hit) = current {
            // In a long line it may go on in the next row.
            marks.push((hit.at..(hit.at + hit.len).min(row.text.len()), true));
        }
        marks
    }

    /// The places among the bytes that are held where what is looked for is, the current one first.
    fn found_bytes(&self) -> Vec<(Range<u64>, bool)> {
        let Some(searched) = self.finding.searched() else {
            return Vec::new();
        };
        let current = searched.current().map(|hit| {
            let from = hit.row + hex::place(hit.at) as u64;
            from..from + hit.len as u64
        });
        let mut rows = self.sheet.rows();
        let start = rows.next().map_or(0, |row| row.start);
        let rows = self.sheet.rows();
        let bytes: Vec<u8> = rows.flat_map(|row| hex::bytes(&row.text)).collect();
        let pattern = searched.pattern();
        let found = pattern.places_in_bytes(&bytes, 0, &CancelToken::new());
        let found = found.unwrap_or_default().into_iter();
        let found = found.map(|place| start + place.start as u64..start + place.end as u64);
        // Those of the screen are counted from its first byte, the current one from where it was
        // found: among bytes that are all the same, they may lie over each other.
        let apart = |place: &Range<u64>| {
            let is_apart = |it: &Range<u64>| place.end <= it.start || it.end <= place.start;
            current.as_ref().is_none_or(is_apart)
        };
        let others = found.filter(apart);
        let others = others.map(|place| (place, false)).collect::<Vec<_>>();
        let current = current.map(|place| (place, true));
        current.into_iter().chain(others).collect()
    }
}

/// What of `row` is in the places `found`: the digits of the bytes, and their letters.
fn byte_marks(row: &Row, found: &[(Range<u64>, bool)]) -> Vec<(Range<usize>, bool)> {
    let in_row = |at: u64| usize::try_from(at - row.start).unwrap_or(hex::WIDE);
    let within = found
        .iter()
        .filter(|(place, _)| place.start < row.next && place.end > row.start);
    within
        .flat_map(|(place, is_current)| {
            let from = in_row(place.start.max(row.start));
            let last = in_row(place.end.min(row.next) - 1);
            let digits = hex::column(from)..hex::column(last) + 2;
            let letters = hex::LETTERS + from..hex::LETTERS + last + 1;
            [(digits, *is_current), (letters, false)]
        })
        .collect()
}

/// The number that `digits` write; the largest there is for one larger than that.
fn number_of(digits: &str, radix: u32) -> Option<u64> {
    let mut number = (!digits.is_empty()).then_some(0_u64)?;
    for digit in digits.chars() {
        let digit = digit.to_digit(radix)?;
        number = number
            .saturating_mul(radix.into())
            .saturating_add(digit.into());
    }
    Some(number)
}

/// The whole of `row`, with what ends its line.
fn whole_row(row: &Row) -> (Point, Point) {
    let place = |row| Point { row, at: 0 };
    (place(row.start), place(row.next))
}

/// The word of `text` with the character at byte `at`; the last one, past its end.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let words = text.split_word_bound_indices();
    let mut words = words.map(|(start, word)| start..start + word.len());
    let end = text.len()..text.len();
    let mut last = None;
    words
        .find(|word| {
            last = Some(word.clone());
            word.contains(&at)
        })
        .or(last)
        .unwrap_or(end)
}
