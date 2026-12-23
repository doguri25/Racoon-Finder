//! What the text viewer does (`state/text_viewer.rs`), with a file that is read step by step as its
//! worker does (`text.rs`), and with letters of 10 by 20.

use std::fmt::Write as _;
use std::io::Write as _;

use rf_core::VPath;
use rf_preview::shown::Tone;
use rf_preview::text::{TextError, Way};
use rf_vfs::{CancelToken, Vfs};
use tempfile::TempDir;

use crate::file_reader::OpenFile as _;
use crate::keys::TextKey;
use crate::settings::TextSettings;
use crate::state::finding::{Tally, Wording};
use crate::state::text_lines::Widths;
use crate::state::text_viewer::{
    Bar, FileFacts, NoText, Note, Showing, TextEffect, TextViewer, Told,
};
use crate::text::{self, OpenText};

/// A viewer of a file, in a room of 40 letters by 10 lines, and its worker.
struct Desk {
    dir: TempDir,
    viewer: TextViewer,
    file: Option<OpenText>,
    /// What the worker told and the viewer has not heard yet.
    told: Vec<Told>,
    /// The effects that are none of the worker's.
    others: Vec<TextEffect>,
}

impl Desk {
    fn new(bytes: &[u8]) -> Desk {
        Desk::with(bytes, TextSettings::default())
    }

    fn with(bytes: &[u8], settings: TextSettings) -> Desk {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("a.txt");
        std::fs::write(&path, bytes).expect("written");
        let path = VPath::local(path).expect("a path");
        // Every character is half as wide as it is high.
        let widths = Widths::new(Box::new(|text| {
            0.5 * f32::from(u16::try_from(text.chars().count()).expect("short"))
        }));
        let (viewer, effects) = TextViewer::open(path, settings, widths);
        let mut desk = Desk {
            dir,
            viewer,
            file: None,
            told: Vec::new(),
            others: Vec::new(),
        };
        desk.act(|viewer| viewer.room(400.0, 200.0, 20.0, |size| size));
        desk.carry_out(effects);
        desk
    }

    /// A viewer of `count` lines, "line 1" and so on, that has read what it wants.
    fn of_lines(count: usize) -> Desk {
        let mut text = String::new();
        for line in 1..=count {
            let _ = writeln!(text, "line {line}");
        }
        let mut desk = Desk::new(text.as_bytes());
        desk.settle();
        desk
    }

    fn carry_out(&mut self, effects: Vec<TextEffect>) {
        for effect in effects {
            match effect {
                TextEffect::Open(encoding) => {
                    let path = self.viewer.path();
                    let opened =
                        text::open(path, encoding, &Vfs::with_local(), &CancelToken::new());
                    let facts = opened.as_ref().map(OpenText::facts).map_err(|why| *why);
                    self.file = opened.ok();
                    self.told = vec![Told::Opened(facts)];
                }
                TextEffect::Ask(ask) => {
                    if let Some(file) = &mut self.file {
                        file.ask(ask);
                    }
                }
                other => self.others.push(other),
            }
        }
    }

    /// Changes the viewer; the worker does nothing meanwhile.
    fn act(&mut self, change: impl FnOnce(&mut TextViewer) -> Vec<TextEffect>) {
        let effects = change(&mut self.viewer);
        self.carry_out(effects);
    }

    fn key(&mut self, key: TextKey) {
        self.act(|viewer| viewer.key(key));
        self.settle();
    }

    /// The worker does all that is asked of it, and the viewer hears of it.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            for told in std::mem::take(&mut self.told) {
                self.act(|viewer| viewer.told(told));
            }
            match self.file.as_mut().and_then(OpenText::step) {
                Some(told) => self.told.extend(told),
                None if self.told.is_empty() => return,
                None => {}
            }
        }
        panic!("the viewer asks without end");
    }

    fn find(&mut self, text: &str) {
        let wording = Wording {
            text: text.to_owned(),
            ..Wording::default()
        };
        self.act(|viewer| viewer.find(wording));
        self.settle();
    }

    /// The lines of the screen.
    fn lines(&self) -> Vec<String> {
        let lines = self.viewer.lines();
        lines.into_iter().map(|line| line.piece.text).collect()
    }

    /// The first line of the screen, and its last.
    fn ends(&self) -> (String, String) {
        let lines = self.lines();
        let end = |line: Option<&String>| line.cloned().unwrap_or_default();
        (end(lines.first()), end(lines.last()))
    }

    fn numbers(&self) -> Vec<Option<u64>> {
        let lines = self.viewer.lines();
        lines.into_iter().map(|line| line.number).collect()
    }

    fn shows(&self, first: usize) {
        let expected = (format!("line {first}"), format!("line {}", first + 9));
        assert_eq!(self.ends(), expected);
    }

    /// What the clipboard gets for Ctrl+C.
    fn copied(&mut self) -> Option<String> {
        self.others.clear();
        self.key(TextKey::Copy);
        match self.others.pop() {
            Some(TextEffect::Clipboard(text)) => {
                self.viewer.copied(true);
                Some(text)
            }
            _ => None,
        }
    }
}

#[test]
fn the_first_rows_show_before_the_file_is_counted() {
    let mut desk = Desk::new("가\n나\n".repeat(3_000_000).as_bytes());
    assert_eq!(desk.viewer.showing(), Showing::Reading);
    // Open, and the rows: two steps of the worker.
    for _ in 0..2 {
        let told = desk.told.pop().expect("something is told");
        desk.act(|viewer| viewer.told(told));
        let told = desk.file.as_mut().and_then(OpenText::step);
        desk.told = told.expect("something to do");
    }
    assert_eq!(desk.viewer.showing(), Showing::Text);
    assert_eq!(desk.numbers()[..3], [Some(1), Some(2), Some(3)]);
    assert!(desk.viewer.facts().is_some_and(|facts| !facts.counted));
    // Its end shows at once too; the numbers come later.
    desk.told.clear();
    desk.act(|viewer| viewer.key(TextKey::Last));
    let told = desk.file.as_mut().and_then(OpenText::step).expect("rows");
    for told in told {
        desk.act(|viewer| viewer.told(told));
    }
    assert_eq!(desk.ends(), ("가".to_owned(), "나".to_owned()));
    assert_eq!(desk.numbers(), [None; 10]);
    desk.settle();
    assert_eq!(desk.numbers()[9], Some(6_000_000));
}

#[test]
fn keys_and_the_wheel_move_by_lines() {
    let mut desk = Desk::of_lines(1000);
    desk.shows(1);
    desk.key(TextKey::Up);
    desk.shows(1);
    desk.key(TextKey::Down);
    desk.shows(2);
    desk.key(TextKey::PageDown);
    desk.shows(11);
    desk.key(TextKey::PageUp);
    desk.shows(2);
    // A notch of the wheel is three lines; a touchpad's small steps add up.
    desk.act(|viewer| viewer.wheel(0.0, -60.0));
    desk.shows(5);
    for _ in 0..5 {
        desk.act(|viewer| viewer.wheel(0.0, -4.0));
    }
    desk.shows(6);
    desk.act(|viewer| viewer.wheel(0.0, 60.0));
    desk.shows(3);
    // Far on, past what was read first.
    for _ in 0..60 {
        desk.key(TextKey::PageDown);
    }
    desk.shows(543);
    desk.key(TextKey::Last);
    desk.shows(991);
    desk.key(TextKey::Down);
    desk.shows(991);
    desk.key(TextKey::PageUp);
    desk.shows(982);
    desk.key(TextKey::First);
    desk.shows(1);
}

#[test]
fn rows_that_are_not_read_leave_the_old_ones() {
    let mut desk = Desk::of_lines(1000);
    desk.act(|viewer| viewer.bar_to(0.5));
    desk.shows(1);
    // The next question takes the place of this one: its answer comes too late.
    let late = desk.file.as_mut().and_then(OpenText::step).expect("rows");
    desk.act(|viewer| viewer.key(TextKey::Last));
    for told in late {
        desk.act(|viewer| viewer.told(told));
    }
    desk.shows(1);
    desk.settle();
    desk.shows(991);
    assert_eq!(desk.viewer.place().0.to_bits(), 1.0_f64.to_bits());
    desk.act(|viewer| viewer.bar_to(0.5));
    desk.settle();
    let (at, shows) = desk.viewer.place();
    assert!((at - 0.5).abs() < 0.01, "at {at}");
    assert!((shows - 0.01).abs() < 0.001, "shows {shows}");
    desk.act(|viewer| viewer.bar_to(0.0));
    desk.settle();
    desk.shows(1);
    assert_eq!(desk.viewer.place().0.to_bits(), 0.0_f64.to_bits());
    desk.act(|viewer| viewer.bar_to(1.0));
    desk.settle();
    desk.shows(991);
}

#[test]
fn a_file_shorter_than_the_screen_does_not_move() {
    let mut desk = Desk::of_lines(4);
    for key in [TextKey::Down, TextKey::PageDown, TextKey::Last] {
        desk.key(key);
        assert_eq!(desk.lines(), ["line 1", "line 2", "line 3", "line 4"]);
        let (at, shows) = desk.viewer.place();
        assert_eq!(
            (at.to_bits(), shows.to_bits()),
            (0.0_f64.to_bits(), 1.0_f64.to_bits())
        );
    }
}

#[test]
fn a_line_is_gone_to_by_its_number() {
    let mut desk = Desk::of_lines(1000);
    desk.key(TextKey::GoToLine);
    assert_eq!(desk.viewer.bar(), Some(Bar::Line));
    assert!(!desk.viewer.has_misread());
    desk.act(|viewer| viewer.go_to_line("없는 수"));
    assert_eq!(desk.viewer.bar(), Some(Bar::Line));
    assert!(desk.viewer.has_misread());
    desk.act(|viewer| viewer.go_to_line("6,00"));
    desk.settle();
    assert_eq!(desk.viewer.bar(), None);
    assert!(!desk.viewer.has_misread());
    // A third from the top, and picked.
    desk.shows(597);
    assert_eq!(desk.copied().as_deref(), Some("line 600\n"));
    // On the screen already: it stays where it is.
    desk.act(|viewer| viewer.go_to_line("598"));
    desk.settle();
    desk.shows(597);
    // Past the end: the last one.
    for number in ["99999999", "999999999999999999999999999999"] {
        desk.key(TextKey::First);
        desk.act(|viewer| viewer.go_to_line(number));
        desk.settle();
        desk.shows(991);
        assert_eq!(desk.copied().as_deref(), Some("line 1000\n"));
    }
    desk.act(|viewer| viewer.go_to_line("0"));
    desk.settle();
    desk.shows(1);
}

#[test]
fn letters_words_and_lines_are_picked() {
    let mut desk = Desk::new("하나 둘\tthree\r\n넷 다섯\r\n여섯".as_bytes());
    desk.settle();
    assert_eq!(desk.copied(), None);
    // From the second letter of the first line to the first of the second.
    desk.viewer.press(12.0, 5.0, false, false);
    assert_eq!(desk.copied(), None);
    desk.act(|viewer| viewer.drag(11.0, 25.0, 200.0));
    assert_eq!(desk.copied().as_deref(), Some("나 둘\tthree\r\n넷"));
    assert_eq!(desk.viewer.note(), Some(Note::Copied));
    let picked: Vec<_> = desk.viewer.lines().iter().map(|line| line.picked).collect();
    // To the end of the text, and some more for the end of the line.
    assert_eq!(picked, [Some((10.0, 130.0)), Some((0.0, 10.0)), None]);
    // Backwards, from there with Shift.
    desk.viewer.press(1.0, 1.0, true, false);
    assert_eq!(desk.copied().as_deref(), Some("하"));
    // Words from a double click on: the one it began with stays.
    desk.viewer.press(100.0, 5.0, false, true);
    assert_eq!(desk.copied().as_deref(), Some("three"));
    desk.act(|viewer| viewer.drag(35.0, 5.0, 200.0));
    assert_eq!(desk.copied().as_deref(), Some("둘\tthree"));
    // Lines by their numbers, with what ends them.
    desk.viewer.press(-10.0, 25.0, false, false);
    assert_eq!(desk.copied().as_deref(), Some("넷 다섯\r\n"));
    desk.key(TextKey::PickDown);
    assert_eq!(desk.copied().as_deref(), Some("넷 다섯\r\n여섯"));
    desk.key(TextKey::PickUp);
    desk.key(TextKey::PickUp);
    assert_eq!(
        desk.copied().as_deref(),
        Some("하나 둘\tthree\r\n넷 다섯\r\n")
    );
    desk.key(TextKey::PickAll);
    assert_eq!(
        desk.copied().as_deref(),
        Some("하나 둘\tthree\r\n넷 다섯\r\n여섯")
    );
    // Under the last line: the end of the text.
    desk.viewer.press(4.0, 45.0, false, false);
    desk.act(|viewer| viewer.drag(0.0, 199.0, 200.0));
    assert_eq!(desk.copied().as_deref(), Some("여섯"));
}

#[test]
fn picking_goes_on_past_the_edge() {
    let mut desk = Desk::of_lines(1000);
    desk.viewer.press(0.0, 5.0, false, false);
    for _ in 0..300 {
        desk.act(|viewer| viewer.drag(50.0, 230.0, 200.0));
        desk.settle();
    }
    desk.shows(301);
    let copied = desk.copied().expect("something is picked");
    assert!(copied.starts_with("line 1\nline 2\n"));
    assert!(copied.ends_with("\nline 309\nline "), "{copied}");
    // Shift and the arrows bring what they pick on the screen.
    desk.viewer.press(-1.0, 199.0, false, false);
    for _ in 0..5 {
        desk.key(TextKey::PickDown);
    }
    let copied = desk.copied().expect("something is picked");
    assert_eq!(copied.lines().count(), 6);
    assert!(desk.lines().contains(&"line 315".to_owned()));
}

#[test]
fn too_much_is_not_copied() {
    let mut desk = Desk::new(&b"0123456789abcde\n".repeat(4 * 1024 * 1024 + 1));
    desk.settle();
    desk.key(TextKey::PickAll);
    assert_eq!(desk.copied(), None);
    assert_eq!(desk.viewer.note(), Some(Note::TooMuch(64 * 1024 * 1024)));
    // The letters of bytes are more than the bytes.
    let mut desk = Desk::new(&vec![0; 4 * 1024 * 1024 + 17]);
    desk.settle();
    desk.key(TextKey::PickAll);
    assert_eq!(desk.copied(), None);
    assert_eq!(desk.viewer.note(), Some(Note::TooMuch(4 * 1024 * 1024)));
}

#[test]
fn what_is_found_is_shown_and_marked() {
    let mut desk = Desk::of_lines(1000);
    desk.act(|viewer| viewer.bar_to(0.5));
    desk.settle();
    desk.key(TextKey::Find);
    assert_eq!(desk.viewer.bar(), Some(Bar::Find));
    // The first from the top of the screen on, of 9, 90 to 99 and 900 to 999.
    desk.find("LINE 9");
    assert_eq!(desk.viewer.tally(), Tally::All(12, 111));
    desk.shows(897);
    let marks: Vec<_> = desk
        .viewer
        .lines()
        .iter()
        .map(|line| line.marks.clone())
        .collect();
    assert_eq!(marks[3], [(0.0, 60.0, true)]);
    assert_eq!(marks[4], [(0.0, 60.0, false)]);
    assert_eq!(marks[2], []);
    desk.key(TextKey::FindPrevious);
    assert_eq!(desk.viewer.tally(), Tally::All(11, 111));
    assert!(desk.lines().contains(&"line 99".to_owned()));
    for _ in 0..10 {
        desk.key(TextKey::FindPrevious);
    }
    assert_eq!(desk.viewer.tally(), Tally::All(1, 111));
    assert!(desk.lines().contains(&"line 9".to_owned()));
    // Round the start of the file.
    desk.key(TextKey::FindPrevious);
    assert_eq!(desk.viewer.tally(), Tally::All(111, 111));
    assert!(desk.lines().contains(&"line 999".to_owned()));
    desk.key(TextKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(1, 111));
    desk.find("없는 말");
    assert_eq!(desk.viewer.tally(), Tally::None);
    desk.find("");
    assert_eq!(desk.viewer.tally(), Tally::Nothing);
    desk.act(|viewer| {
        viewer.find(Wording {
            text: "(".to_owned(),
            regex: true,
            exact_case: false,
        })
    });
    assert_eq!(desk.viewer.tally(), Tally::Wrong);
    // Esc: the search first, then the window.
    desk.others.clear();
    desk.key(TextKey::Back);
    assert_eq!(desk.viewer.bar(), None);
    assert_eq!(desk.others.len(), 0);
    desk.key(TextKey::Back);
    assert!(matches!(desk.others[..], [TextEffect::Close]));
}

#[test]
fn a_search_goes_on_where_more_is_than_is_counted() {
    let mut desk = Desk::new("가나 가\n".repeat(60_000).as_bytes());
    desk.settle();
    desk.key(TextKey::Find);
    desk.find("가");
    assert_eq!(desk.viewer.tally(), Tally::Many(100_000));
    // Before the first: what follows the last place of the file is looked for anew.
    desk.key(TextKey::FindPrevious);
    let last = desk.viewer.lines().pop().expect("a last line");
    assert_eq!(last.number, Some(60_000));
    assert_eq!(last.marks, [(0.0, 10.0, false), (30.0, 10.0, true)]);
    desk.key(TextKey::FindPrevious);
    let last = desk.viewer.lines().pop().expect("a last line");
    assert_eq!(last.marks, [(30.0, 10.0, false), (0.0, 10.0, true)]);
}

#[test]
fn long_lines_are_wrapped_or_go_past_the_edge() {
    let long = format!("{} end\nnext\n", "0123456789 ".repeat(8));
    let mut desk = Desk::new(long.as_bytes());
    desk.settle();
    let part = "0123456789 0123456789 0123456789 ";
    assert_eq!(
        desk.lines(),
        [part, part, "0123456789 0123456789  end", "next"]
    );
    assert_eq!(desk.numbers(), [Some(1), None, None, Some(2)]);
    desk.key(TextKey::Wrap);
    assert!(matches!(desk.others[..], [TextEffect::KeepWrap(false)]));
    assert_eq!(desk.lines().len(), 2);
    for _ in 0..20 {
        desk.key(TextKey::Right);
    }
    // No further than where half the room is empty.
    let line = desk.viewer.lines().swap_remove(0);
    assert!(line.piece.text.ends_with(" end"), "{line:?}");
    assert!(line.piece.text.len() < 25, "{line:?}");
    // What is found is brought on the screen.
    desk.key(TextKey::Find);
    desk.find("next");
    assert_eq!(desk.viewer.lines()[1].marks, [(0.0, 40.0, true)]);
    desk.key(TextKey::Wrap);
    assert_eq!(desk.lines().len(), 4);
}

#[test]
fn the_size_of_the_text_changes_and_the_top_stays() {
    let mut desk = Desk::of_lines(1000);
    desk.act(|viewer| viewer.go_to_line("500"));
    desk.settle();
    desk.shows(497);
    for _ in 0..10 {
        desk.key(TextKey::Larger);
    }
    desk.act(|viewer| viewer.room(400.0, 200.0, 20.0, |size| size));
    desk.settle();
    assert_eq!(desk.viewer.settings().zoom, 200);
    assert_eq!(desk.ends(), ("line 497".to_owned(), "line 501".to_owned()));
    for _ in 0..40 {
        desk.key(TextKey::Smaller);
    }
    assert_eq!(desk.viewer.settings().zoom, 50);
    desk.act(|viewer| viewer.room(400.0, 200.0, 20.0, |size| size));
    desk.settle();
    assert_eq!(desk.ends(), ("line 497".to_owned(), "line 516".to_owned()));
    desk.key(TextKey::ActualSize);
    assert_eq!(desk.viewer.settings().zoom, 100);
}

#[test]
fn another_encoding_keeps_the_place() {
    let mut text = String::new();
    for line in 1..=1000 {
        let _ = writeln!(text, "{line}번째 줄");
    }
    let (bytes, ..) = encoding_rs::EUC_KR.encode(&text);
    let mut desk = Desk::new(&bytes);
    desk.settle();
    assert_eq!(desk.lines()[0], "1번째 줄");
    desk.act(|viewer| viewer.go_to_line("700"));
    desk.settle();
    assert_eq!(desk.lines()[3], "700번째 줄");
    desk.act(|viewer| viewer.choose(Way::In(encoding_rs::WINDOWS_1252)));
    desk.settle();
    assert!(desk.lines()[3].starts_with("700¹ø"), "{:?}", desk.lines());
    desk.act(|viewer| viewer.choose(Way::Told));
    desk.settle();
    assert_eq!(desk.lines()[3], "700번째 줄");
}

#[test]
fn a_log_that_has_grown_is_told_and_read_again() {
    let mut desk = Desk::of_lines(100);
    desk.key(TextKey::Last);
    desk.act(TextViewer::look_again);
    desk.settle();
    assert_eq!(desk.viewer.note(), None);
    let path = desk.dir.path().join("a.txt");
    let mut log = std::fs::File::options()
        .append(true)
        .open(&path)
        .expect("it opens");
    log.write_all(b"line 101\nline 102\n").expect("written");
    drop(log);
    desk.act(TextViewer::look_again);
    desk.settle();
    assert_eq!(desk.viewer.note(), Some(Note::Changed));
    desk.shows(91);
    // At its end: F5 goes to the end that it has now.
    desk.key(TextKey::Reload);
    assert_eq!(desk.viewer.note(), None);
    desk.shows(93);
    desk.act(|viewer| viewer.go_to_line("50"));
    desk.settle();
    desk.key(TextKey::Reload);
    desk.shows(47);
}

#[test]
fn a_file_that_is_no_text_shows_its_bytes_and_an_empty_one_says_so() {
    let mut desk = Desk::new(b"\x7fELF\0\0\0\x01\0");
    desk.settle();
    assert_eq!(desk.viewer.showing(), Showing::Text);
    assert!(desk.viewer.is_bytes() && !desk.viewer.wraps());
    assert!(desk.lines()[0].starts_with("7f 45 4c 46 00 00 00 01  00 "));
    // It can be shown as text all the same, whose long lines are wrapped again.
    desk.act(|viewer| viewer.choose(Way::In(encoding_rs::WINDOWS_1252)));
    desk.settle();
    assert_eq!(desk.viewer.showing(), Showing::Text);
    assert_eq!(desk.lines(), ["␡ELF␀␀␀␁␀"]);
    assert!(!desk.viewer.is_bytes() && desk.viewer.wraps());
    for empty in [&b""[..], b"\xEF\xBB\xBF"] {
        let mut desk = Desk::new(empty);
        desk.settle();
        assert_eq!(desk.viewer.showing(), Showing::Empty);
        desk.key(TextKey::Last);
        desk.key(TextKey::Find);
        desk.find("a");
        assert_eq!(desk.viewer.tally(), Tally::None);
    }
    std::fs::remove_file(desk.dir.path().join("a.txt")).expect("removed");
    desk.key(TextKey::Reload);
    assert_eq!(desk.viewer.showing(), Showing::No(NoText::Unavailable));
}

/// Numbers that seem to be drawn, the same ones each time.
struct Draw(u64);

impl Draw {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % end as u64).expect("small")
    }

    /// A length from 0 to `end`, by tenths.
    fn length(&mut self, end: u16) -> f32 {
        let tenths = self.below(usize::from(end) * 10 + 1);
        f32::from(u16::try_from(tenths).expect("small")) / 10.0
    }

    /// The lines of a text: short ones and long ones, of many kinds of characters.
    fn lines(&mut self) -> Vec<String> {
        const PIECES: [&str; 12] = [
            "a",
            " ",
            "가나",
            "word ",
            "\t",
            "👨\u{200d}👩\u{200d}👧",
            "e\u{301}",
            "漢字",
            "log",
            "(",
            "0123456789",
            "\u{1100}\u{1161}",
        ];
        let count = 1 + self.below(60);
        (0..count)
            .map(|_| {
                let long = if self.below(12) == 0 { 400 } else { 12 };
                let pieces = self.below(long);
                (0..pieces)
                    .map(|_| PIECES[self.below(PIECES.len())])
                    .collect()
            })
            .collect()
    }

    /// Something a person does in the viewer.
    fn act(&mut self, desk: &mut Desk) {
        const KEYS: [TextKey; 18] = [
            TextKey::Up,
            TextKey::Down,
            TextKey::PageUp,
            TextKey::PageDown,
            TextKey::First,
            TextKey::Last,
            TextKey::Left,
            TextKey::Right,
            TextKey::PickUp,
            TextKey::PickDown,
            TextKey::PickAll,
            TextKey::Copy,
            TextKey::Find,
            TextKey::FindNext,
            TextKey::FindPrevious,
            TextKey::Wrap,
            TextKey::Larger,
            TextKey::Smaller,
        ];
        let (x, y) = (self.length(500) - 50.0, self.length(300) - 50.0);
        let (more, twice) = (self.below(3) == 0, self.below(3) == 0);
        match self.below(9) {
            0..=3 => {
                let key = KEYS[self.below(KEYS.len())];
                desk.act(|viewer| viewer.key(key));
            }
            4 => desk.act(|viewer| {
                viewer.press(x, y, more, twice);
                viewer.drag(y, x, 200.0)
            }),
            5 => desk.act(|viewer| viewer.wheel(x - 200.0, (y - 100.0) * 3.0)),
            6 => {
                let at = f64::from(self.length(1));
                desk.act(|viewer| viewer.bar_to(at));
            }
            7 => {
                let number = self.below(70).to_string();
                desk.act(|viewer| viewer.go_to_line(&number));
            }
            _ => {
                let looked_for = ["log", "가", "(", "", "zzz", "[a-e]+"][self.below(6)];
                let wording = Wording {
                    text: looked_for.to_owned(),
                    regex: more,
                    exact_case: twice,
                };
                desk.act(|viewer| viewer.find(wording));
            }
        }
    }
}

/// Whatever is done, in whatever order the worker answers, the screen shows lines of the file that
/// follow one another, as many as it has room for.
#[test]
fn any_use_of_any_text_leaves_the_lines_in_their_order() {
    let mut draw = Draw(0x9e37_79b9_7f4a_7c15);
    for round in 0..250 {
        let lines = draw.lines();
        let end = ["\n", "\r\n"][draw.below(2)];
        let text = lines.join(end);
        let mut desk = Desk::new(text.as_bytes());
        for step in 0..60 {
            draw.act(&mut desk);
            // The worker does some of what is asked of it, and the window may have another size.
            if draw.below(3) > 0 {
                desk.settle();
            } else if let Some(told) = desk.file.as_mut().and_then(OpenText::step) {
                desk.told.extend(told);
            }
            if draw.below(15) == 0 {
                let (width, height) = (draw.length(600), draw.length(400));
                desk.act(|viewer| viewer.room(width, height, 20.0, |size| size));
            }
            let (at, shows) = desk.viewer.place();
            assert!((0.0..=1.0).contains(&at), "{round} {step}: {at}");
            assert!((0.0..=1.0).contains(&shows), "{round} {step}: {shows}");
        }
        desk.act(|viewer| viewer.room(400.0, 200.0, 20.0, |size| size));
        desk.settle();
        if text.is_empty() {
            assert_eq!(desk.viewer.showing(), Showing::Empty);
            continue;
        }
        let shown = desk.viewer.lines();
        assert!(!shown.is_empty(), "{round}");
        let mut before = None;
        for line in &shown {
            let Some(number) = line.number else { continue };
            assert!(before.is_none_or(|before| number == before + 1), "{round}");
            before = Some(number);
            let own = &lines[usize::try_from(number - 1).expect("small")];
            let piece = line.piece.text.trim_end();
            assert!(
                own.contains('\t') || own.contains(piece),
                "{round}: {piece}"
            );
        }
        // The first line and the last are reached, and all of it is copied as it is.
        desk.key(TextKey::First);
        assert_eq!(desk.viewer.lines()[0].number, Some(1), "{round}");
        desk.key(TextKey::Last);
        let last = desk.numbers().into_iter().flatten().last();
        // A line end at the end of the file begins no other line.
        let ended = lines.len() > 1 && lines.last().is_some_and(String::is_empty);
        let whole = u64::try_from(lines.len() - usize::from(ended)).expect("few");
        let counted = desk.viewer.facts().map(|facts| facts.lines);
        assert_eq!(counted, Some(whole), "{round}");
        assert!(last.is_none_or(|last| last == whole), "{round}: {last:?}");
        desk.key(TextKey::PickAll);
        assert_eq!(desk.copied().as_deref(), Some(text.as_str()), "{round}");
    }
}

impl Desk {
    /// The viewer hears `told`, and the worker does nothing meanwhile.
    fn tell(&mut self, told: Told) {
        self.act(|viewer| viewer.told(told));
    }

    /// The bytes of the file are these from now on.
    fn write(&self, bytes: &[u8]) {
        std::fs::write(self.dir.path().join("a.txt"), bytes).expect("written");
    }
}

#[test]
fn a_question_that_has_no_answer_is_not_waited_for() {
    // Of the first rows: nothing shows, and nothing will.
    let mut desk = Desk::new(b"one\ntwo\n");
    let told = desk.told.pop().expect("it is open");
    desk.tell(told);
    desk.tell(Told::Failed(TextError::Gone, None));
    assert_eq!(desk.viewer.showing(), Showing::Reading);
    desk.tell(Told::Failed(TextError::Gone, Some(1)));
    assert_eq!(desk.viewer.showing(), Showing::No(NoText::Unavailable));
    // While some shows, that stays, and what could not be done is told.
    let mut desk = Desk::of_lines(1000);
    desk.act(|viewer| viewer.go_to_line("500"));
    desk.tell(Told::Failed(TextError::Changed, None));
    desk.settle();
    desk.shows(497);
    assert_eq!(desk.viewer.note(), Some(Note::Changed));
}

#[test]
fn the_numbers_come_whatever_else_is_asked_meanwhile() {
    let mut desk = Desk::of_lines(2_000);
    let facts = desk.viewer.facts().expect("open");
    // Its end, as it shows before the file is counted.
    desk.act(|viewer| viewer.key(TextKey::Last));
    let uncounted = FileFacts {
        counted: false,
        ..facts
    };
    let rows = desk.file.as_mut().and_then(OpenText::step).expect("rows");
    for told in rows {
        let Told::Rows {
            number,
            mut rows,
            at,
            ..
        } = told
        else {
            panic!("the rows were asked for");
        };
        for row in &mut rows {
            row.line = None;
        }
        desk.tell(Told::Rows {
            number,
            rows,
            at,
            facts: uncounted,
        });
    }
    assert_eq!(desk.numbers(), [None; 10]);
    // The wheel asks for more rows just as the count ends.
    desk.act(|viewer| viewer.wheel(0.0, 300.0));
    desk.tell(Told::Facts(facts));
    desk.settle();
    assert!(
        desk.numbers().iter().all(Option::is_some),
        "{:?}",
        desk.numbers()
    );
}

#[test]
fn a_line_that_is_waited_for_is_let_go_by_moving_on() {
    let mut desk = Desk::of_lines(1000);
    desk.act(|viewer| viewer.go_to_line("900"));
    desk.act(|viewer| viewer.wheel(0.0, -60.0));
    desk.settle();
    desk.shows(4);
    // Near the end of the bar is not at its end.
    desk.act(|viewer| viewer.bar_to(0.995));
    desk.settle();
    assert_ne!(desk.ends().1, "line 1000");
}

#[test]
fn another_file_and_the_start_begin_at_the_left_edge() {
    let mut desk = Desk::new(
        format!("{}\n", "0123456789".repeat(20))
            .repeat(50)
            .as_bytes(),
    );
    desk.settle();
    desk.key(TextKey::Wrap);
    let far = |desk: &mut Desk| {
        for _ in 0..5 {
            desk.key(TextKey::Right);
        }
        assert!(!desk.lines()[0].starts_with("0123456789"));
    };
    far(&mut desk);
    desk.key(TextKey::First);
    assert!(desk.lines()[0].starts_with("0123456789"));
    far(&mut desk);
    // The same part of the lines shows in another size.
    let before = desk.lines()[0].chars().next();
    desk.key(TextKey::Larger);
    desk.act(|viewer| viewer.room(400.0, 200.0, 20.0, |size| size));
    assert_eq!(desk.lines()[0].chars().next(), before);
    let path = desk.viewer.path().clone();
    desk.act(|viewer| viewer.reopen(path));
    desk.settle();
    assert!(desk.lines()[0].starts_with("0123456789"));
}

#[test]
fn reading_again_keeps_the_place_and_the_search() {
    let mut desk = Desk::of_lines(1000);
    desk.key(TextKey::Find);
    desk.find("line 5");
    desk.key(TextKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(2, 111));
    // The wheel took the screen elsewhere: it stays there, and the search at its place.
    for _ in 0..20 {
        desk.act(|viewer| viewer.wheel(0.0, -600.0));
        desk.settle();
    }
    let ends = desk.ends();
    desk.key(TextKey::Reload);
    assert_eq!(desk.ends(), ends);
    assert_eq!(desk.viewer.tally(), Tally::All(2, 111));
    desk.key(TextKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(3, 111));
    // Twice, before the first time showed anything.
    desk.act(|viewer| viewer.go_to_line("700"));
    desk.settle();
    let ends = desk.ends();
    desk.act(|viewer| viewer.key(TextKey::Reload));
    desk.act(|viewer| viewer.key(TextKey::Reload));
    desk.settle();
    assert_eq!(desk.ends(), ends);
}

#[test]
fn a_search_goes_on_after_esc() {
    let mut desk = Desk::of_lines(1000);
    desk.key(TextKey::Find);
    desk.find("line 7");
    desk.key(TextKey::FindNext);
    desk.key(TextKey::Back);
    assert_eq!(desk.viewer.bar(), None);
    desk.key(TextKey::FindNext);
    assert_eq!(desk.viewer.bar(), Some(Bar::Find));
    assert_eq!(desk.viewer.tally(), Tally::All(3, 111));
    desk.key(TextKey::Back);
    desk.key(TextKey::FindPrevious);
    assert_eq!(desk.viewer.tally(), Tally::All(2, 111));
}

#[test]
fn what_is_picked_is_looked_for_as_it_is() {
    let mut desk = Desk::new(b"(a) b\nab\n(a)\n");
    desk.settle();
    desk.key(TextKey::Find);
    desk.act(|viewer| {
        viewer.find(Wording {
            text: "a.*b".to_owned(),
            regex: true,
            exact_case: false,
        })
    });
    desk.settle();
    assert_eq!(desk.viewer.tally(), Tally::All(1, 2));
    desk.key(TextKey::Back);
    desk.viewer.press(0.0, 5.0, false, false);
    desk.act(|viewer| viewer.drag(29.0, 5.0, 200.0));
    desk.key(TextKey::Find);
    assert!(!desk.viewer.wording().regex);
    assert_eq!(desk.viewer.wording().text, "(a)");
    assert_eq!(desk.viewer.tally(), Tally::All(1, 2));
}

#[test]
fn a_search_begins_at_the_screen() {
    let mut desk = Desk::of_lines(1000);
    // A press picks nothing, and what was picked is far from what shows.
    desk.viewer.press(5.0, 5.0, false, true);
    desk.act(|viewer| viewer.go_to_line("500"));
    desk.settle();
    desk.viewer.press(5.0, 5.0, false, false);
    desk.key(TextKey::Last);
    desk.key(TextKey::Find);
    desk.find("line");
    assert_eq!(desk.viewer.tally(), Tally::All(991, 1000));
}

#[test]
fn letters_that_are_picked_go_on_by_lines() {
    let mut desk = Desk::of_lines(1000);
    desk.viewer.press(20.0, 25.0, false, false);
    desk.act(|viewer| viewer.drag(40.0, 25.0, 200.0));
    assert_eq!(desk.copied().as_deref(), Some("ne"));
    desk.key(TextKey::PickDown);
    assert_eq!(desk.copied().as_deref(), Some("line 2\nline 3\n"));
    // From a screen that is far away it comes back first, and then goes on.
    desk.key(TextKey::Last);
    desk.key(TextKey::PickDown);
    assert!(
        desk.lines().contains(&"line 3".to_owned()),
        "{:?}",
        desk.lines()
    );
    desk.key(TextKey::PickDown);
    assert_eq!(desk.copied().as_deref(), Some("line 2\nline 3\nline 4\n"));
}

/// There may be thousands of places in a line that is not wrapped: only those in sight have marks.
#[test]
fn only_marks_in_sight_are_made() {
    let mut desk = Desk::new("a ".repeat(2_000).as_bytes());
    desk.settle();
    desk.key(TextKey::Wrap);
    desk.key(TextKey::Find);
    desk.find("a");
    assert_eq!(desk.viewer.tally(), Tally::All(1, 2_000));
    let marks = desk.viewer.lines().swap_remove(0).marks;
    assert!((20..=22).contains(&marks.len()), "{}", marks.len());
}

/// A file that cannot be read on: what was found so far is not all there is.
#[test]
fn a_search_that_is_cut_short_does_not_say_all() {
    let mut desk = Desk::of_lines(1_000_000);
    desk.write(b"line\n");
    desk.key(TextKey::Find);
    desk.find("0");
    assert_eq!(desk.viewer.tally(), Tally::Nothing);
    assert_eq!(desk.viewer.note(), Some(Note::Changed));
}

#[test]
fn a_long_line_is_searched_from_any_place_in_it() {
    let text = format!("{:0>94}needle", "").repeat(30_000);
    for back in [false, true] {
        let mut desk = Desk::new(text.as_bytes());
        // Its middle, before the line is counted.
        for _ in 0..2 {
            for told in std::mem::take(&mut desk.told) {
                desk.tell(told);
            }
            let told = desk.file.as_mut().and_then(OpenText::step);
            desk.told = told.expect("something to do");
        }
        desk.told.clear();
        desk.act(|viewer| viewer.bar_to(0.7));
        let told = desk.file.as_mut().and_then(OpenText::step).expect("rows");
        for told in told {
            desk.tell(told);
        }
        desk.act(|viewer| viewer.key(TextKey::Find));
        desk.find("needle");
        assert!(
            matches!(desk.viewer.tally(), Tally::All(_, 30_000)),
            "{:?}",
            desk.viewer.tally()
        );
        desk.key(if back {
            TextKey::FindPrevious
        } else {
            TextKey::FindNext
        });
        assert!(matches!(desk.viewer.tally(), Tally::All(_, 30_000)));
    }
}

/// What a link leads to is what is looked at: the link itself does not change.
#[cfg(unix)]
#[test]
fn a_link_to_a_log_tells_that_the_log_has_grown() {
    use super::super::text_viewer::Ask;

    let desk = Desk::new(b"one\n");
    let link = desk.dir.path().join("link.txt");
    std::os::unix::fs::symlink(desk.dir.path().join("a.txt"), &link).expect("a link");
    let link = VPath::local(link).expect("a path");
    let vfs = Vfs::with_local();
    let mut open = text::open(&link, Way::Told, &vfs, &CancelToken::new()).expect("it opens");
    while open.step().is_some() {}
    open.ask(Ask::Look);
    let look = |open: &mut OpenText| match open.step().as_deref() {
        Some([Told::Facts(facts)]) => facts.stale,
        told => panic!("{told:?}"),
    };
    assert!(!look(&mut open));
    desk.write(b"one\ntwo\n");
    open.ask(Ask::Look);
    assert!(look(&mut open));
}

/// Bytes that are no text of the encoding they are read in, and another one from time to time.
#[test]
fn any_use_of_damaged_texts_ends() {
    let encodings = [
        encoding_rs::UTF_8,
        encoding_rs::UTF_16LE,
        encoding_rs::UTF_16BE,
        encoding_rs::EUC_KR,
        encoding_rs::SHIFT_JIS,
        encoding_rs::GB18030,
        encoding_rs::BIG5,
        encoding_rs::EUC_JP,
        encoding_rs::WINDOWS_1252,
    ];
    let mut draw = Draw(0x2545_f491_4f6c_dd1d);
    for round in 0..60 {
        let text = draw.lines().join("\r\n");
        let mut bytes = if draw.below(2) == 0 {
            text.into_bytes()
        } else {
            encoding_rs::EUC_KR.encode(&text).0.into_owned()
        };
        for _ in 0..=draw.below(30) {
            let at = draw.below(bytes.len().max(1));
            let byte = u8::try_from(draw.below(256)).expect("a byte");
            match draw.below(3) {
                0 => bytes.insert(at, byte),
                1 => drop(bytes.drain(at..(at + draw.below(20)).min(bytes.len()))),
                _ if at < bytes.len() => bytes[at] = byte,
                _ => {}
            }
        }
        let mut desk = Desk::new(&bytes);
        for _ in 0..40 {
            draw.act(&mut desk);
            if draw.below(6) == 0 {
                let encoding = encodings[draw.below(encodings.len())];
                desk.act(|viewer| viewer.choose(Way::In(encoding)));
            } else if draw.below(12) == 0 {
                desk.act(|viewer| viewer.choose(Way::Bytes));
            }
            if draw.below(3) > 0 {
                desk.settle();
            }
            let numbers: Vec<u64> = desk.numbers().into_iter().flatten().collect();
            let step = if desk.viewer.is_bytes() { 16 } else { 1 };
            let one_by_one = numbers.windows(2).all(|two| two[0] + step == two[1]);
            assert!(one_by_one, "{round}: {numbers:?}");
        }
        desk.settle();
        let end = desk.viewer.facts().map_or(0, |facts| facts.end);
        let length = u64::try_from(bytes.len()).expect("short");
        assert!(end <= length, "{round}");
    }
}

/// The marks of a line of the screen: where they begin and end, in letters, and which is current.
fn marks(desk: &Desk, line: usize) -> Vec<(f32, f32, bool)> {
    let lines = desk.viewer.lines();
    let mark = |&(x, width, current): &(f32, f32, bool)| (x / 10.0, (x + width) / 10.0, current);
    lines[line].marks.iter().map(mark).collect()
}

#[test]
fn a_file_shows_its_bytes() {
    let mut bytes = vec![0_u8; 100_000];
    bytes[0x1234..0x1238].copy_from_slice(b"\xff\xd8AB");
    bytes[0x122f] = b'x';
    let mut desk = Desk::new(&bytes);
    desk.act(|viewer| viewer.room(800.0, 200.0, 20.0, |size| size));
    desk.settle();
    let of = |row: u64| Some(16 * row);
    assert_eq!(desk.numbers()[..3], [of(0), of(1), of(2)]);
    assert!((desk.viewer.numbers_width() - 80.0).abs() < 0.1);
    // The place is written as it shows, or as programmers write it.
    for place in ["1234", " 0x1234 ", "0000 1234", "0X1234", "00001234h"] {
        desk.key(TextKey::First);
        desk.act(|viewer| viewer.go_to_line(place));
        desk.settle();
        assert_eq!(desk.numbers()[3], Some(0x1230), "{place}");
        let row = "00 00 00 00 ff d8 41 42  00 00 00 00 00 00 00 00  ......AB........";
        assert_eq!(
            desk.copied().as_deref(),
            Some(&*format!("{row}\n")),
            "{place}"
        );
    }
    for place in ["xyz", "", "0x", "+20", "12:34"] {
        desk.key(TextKey::GoToLine);
        assert!(!desk.viewer.has_misread(), "{place}");
        desk.act(|viewer| viewer.go_to_line(place));
        assert_eq!(desk.numbers()[3], Some(0x1230), "{place}");
        assert!(desk.viewer.has_misread(), "{place}");
        assert_eq!(desk.viewer.bar(), Some(Bar::Line), "{place}");
    }
    // Past the end there is the last row.
    for place in ["ffffffff", "ffffffffffffffff", "fffffffffffffffff"] {
        desk.key(TextKey::First);
        desk.act(|viewer| viewer.go_to_line(place));
        desk.settle();
        assert_eq!(desk.numbers()[9], Some(99_984), "{place}");
    }
    // They are not wrapped, whatever the settings say, and that stays as it was.
    desk.key(TextKey::Wrap);
    assert!(!desk.viewer.wraps() && desk.viewer.settings().wrap);
}

#[test]
fn bytes_show_from_their_left_edge() {
    let long = "abcdefghij".repeat(400);
    let settings = TextSettings {
        wrap: false,
        ..TextSettings::default()
    };
    let mut desk = Desk::with(format!("{long}\n{long}\n").as_bytes(), settings);
    desk.settle();
    for _ in 0..30 {
        desk.key(TextKey::Right);
    }
    desk.act(|viewer| viewer.choose(Way::Bytes));
    desk.settle();
    assert!(
        desk.lines()[0].starts_with("61 62 63"),
        "{:?}",
        desk.lines()
    );
    // Read in another encoding, a text stays where it is.
    desk.act(|viewer| viewer.choose(Way::Told));
    desk.settle();
    desk.key(TextKey::Right);
    let before = desk.lines();
    desk.act(|viewer| viewer.choose(Way::In(encoding_rs::WINDOWS_1252)));
    desk.settle();
    assert_eq!(desk.lines(), before);
}

#[test]
fn to_the_bytes_and_back_leads_to_the_same_place() {
    let mut text = String::new();
    for line in 1..=5000 {
        let _ = writeln!(text, "{line}");
    }
    let mut desk = Desk::new(text.as_bytes());
    desk.settle();
    desk.act(|viewer| viewer.go_to_line("3000"));
    desk.settle();
    let lines = desk.lines();
    let mut bytes = Vec::new();
    for round in 0..4 {
        desk.act(|viewer| viewer.choose(Way::Bytes));
        desk.settle();
        bytes.push(desk.numbers());
        desk.act(|viewer| viewer.choose(Way::Told));
        desk.settle();
        assert_eq!(desk.lines(), lines, "{round}");
    }
    assert!(bytes.iter().all(|rows| *rows == bytes[0]));
    // Once somebody goes on among the bytes, the text goes there too.
    desk.act(|viewer| viewer.choose(Way::Bytes));
    desk.settle();
    desk.key(TextKey::PageDown);
    desk.act(|viewer| viewer.choose(Way::Told));
    desk.settle();
    assert_ne!(desk.lines(), lines);
}

#[test]
fn picked_bytes_are_looked_for_whole() {
    let mut bytes = vec![0_u8; 1000];
    for at in [0x20, 0x90] {
        bytes[at..at + 6].copy_from_slice(b"JF\x01\x02IF");
    }
    let mut desk = Desk::new(&bytes);
    desk.act(|viewer| viewer.room(800.0, 200.0, 20.0, |size| size));
    desk.settle();
    // From the middle of the third row: half of a byte, digits and letters, letters without a
    // shape.
    for (from, to, wanted) in [
        (10.0, 160.0, "4a 46 01 02 49 46"),
        (30.0, 80.0, "46 01"),
        (500.0, 560.0, "4a 46 01 02 49 46"),
    ] {
        desk.key(TextKey::Back);
        desk.viewer.press(from, 45.0, false, false);
        desk.act(|viewer| viewer.drag(to, 45.0, 200.0));
        desk.key(TextKey::Find);
        assert_eq!(desk.viewer.wording().text, wanted);
        assert_eq!(desk.viewer.tally(), Tally::All(1, 2), "{wanted}");
    }
}

#[test]
fn marks_do_not_lie_over_each_other() {
    let mut desk = Desk::new(&[0; 10_000]);
    desk.act(|viewer| viewer.room(800.0, 200.0, 20.0, |size| size));
    desk.settle();
    desk.key(TextKey::Find);
    desk.find("00 00 00");
    desk.key(TextKey::Last);
    for _ in 0..3 {
        desk.key(TextKey::FindPrevious);
        let mut currents = 0;
        for line in 0..10 {
            let mut marks = marks(&desk, line);
            marks.sort_by(|a, b| a.0.total_cmp(&b.0));
            currents += marks.iter().filter(|mark| mark.2).count();
            for pair in marks.windows(2) {
                assert!(pair[0].1 <= pair[1].0, "{line}: {marks:?}");
            }
        }
        assert!(currents > 0);
    }
}

#[test]
fn bytes_are_found_and_marked_with_their_letters() {
    let mut bytes = vec![0_u8; 10_000];
    // The second one goes on in the next row.
    bytes[0x20..0x23].copy_from_slice(b"JFI");
    bytes[0x4e..0x51].copy_from_slice(b"JFI");
    let mut desk = Desk::new(&bytes);
    desk.act(|viewer| viewer.room(800.0, 200.0, 20.0, |size| size));
    desk.settle();
    desk.key(TextKey::Find);
    for wanted in ["4a 46 49", "jfi"] {
        desk.find(wanted);
        assert_eq!(desk.viewer.tally(), Tally::All(1, 2), "{wanted}");
        let current = [(0.0, 8.0, true), (50.0, 53.0, false)];
        assert_eq!(marks(&desk, 2), current, "{wanted}");
        let first = [(43.0, 48.0, false), (64.0, 66.0, false)];
        assert_eq!(marks(&desk, 4), first, "{wanted}");
        let rest = [(0.0, 2.0, false), (50.0, 51.0, false)];
        assert_eq!(marks(&desk, 5), rest, "{wanted}");
    }
    desk.key(TextKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(2, 2));
    let current: Vec<bool> = marks(&desk, 5).iter().map(|mark| mark.2).collect();
    assert_eq!(current, [true, false]);
    // As text, what was written is looked for in the text, from the same place on.
    desk.act(|viewer| viewer.choose(Way::In(encoding_rs::WINDOWS_1252)));
    desk.settle();
    assert_eq!(desk.viewer.tally(), Tally::All(2, 2));
    desk.find("4a 46 49");
    assert_eq!(desk.viewer.tally(), Tally::None);
}

#[test]
fn the_rows_on_the_screen_have_their_colours() {
    // By its first line: the name says nothing.
    let mut desk = Desk::new(b"#!/usr/bin/env python3\nif x: # why\n\ty = 1\n");
    desk.settle();
    let lines = desk.viewer.lines();
    let tones = |line: usize| {
        let mut from = 0;
        let piece = &lines[line].piece;
        let part = |(to, tone): &(usize, Tone)| {
            let part = &piece.text[from..*to];
            from = *to;
            (part, *tone)
        };
        piece.tones.iter().map(part).collect::<Vec<_>>()
    };
    assert_eq!(
        tones(1),
        [
            ("if", Tone::Keyword),
            (" x: ", Tone::Plain),
            ("# why", Tone::Comment),
        ]
    );
    assert_eq!(tones(2), [("    y = ", Tone::Plain), ("1", Tone::Number)]);
}
