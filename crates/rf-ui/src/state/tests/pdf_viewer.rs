//! What the PDF viewer does (`state/pdf_viewer.rs`), with files whose pages are drawn and read step
//! by step as its worker does (`pdf.rs`).

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use rf_core::VPath;
use rf_preview::pdf::{NoPage, NoPdf, Password};
use rf_vfs::{CancelToken, Vfs};
use tempfile::TempDir;

use crate::file_reader::{OpenFile as _, Tell};
use crate::keys::PdfKey;
use crate::pdf::OpenPdf;
use crate::pdf_files::{Make, add_to, file_of, file_with, numbered};
use crate::settings::{PdfSettings, PdfZoom};
use crate::state::finding::{Tally, Wording};
use crate::state::pdf_pictures::{Drawing, Kind};
use crate::state::pdf_sheet::{Area, Fit, Room};
use crate::state::pdf_viewer::{
    Bar, NoDocument, Note, PageView, PdfEffect, PdfViewer, Press, Showing, Side, Told, Under,
};

/// At 100 %: a page of 600 by 800 points is 800 by 1067 pixels.
const ACTUAL: PdfSettings = PdfSettings {
    zoom: PdfZoom::Percent(100),
    two_pages: false,
    side: false,
};

/// A viewer of a file, in a room of 800 by 600, and its worker.
struct Desk {
    dir: TempDir,
    viewer: PdfViewer,
    file: Option<OpenPdf>,
    /// What the worker tells between its steps.
    heard: Receiver<Told>,
    tell: Tell<Told>,
    /// What the worker told and the viewer has not heard yet.
    told: Vec<Told>,
    /// The effects that are none of the worker's.
    others: Vec<PdfEffect>,
    /// The pages that were drawn whole.
    drawn: Vec<usize>,
}

impl Desk {
    fn new(bytes: &[u8]) -> Desk {
        Desk::with(bytes, ACTUAL)
    }

    /// The viewer has read all it wants at first.
    fn with(bytes: &[u8], settings: PdfSettings) -> Desk {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("a.pdf");
        std::fs::write(&path, bytes).expect("written");
        let path = VPath::local(path).expect("a path");
        let (viewer, effects) = PdfViewer::open(path, settings);
        let (tell, heard) = channel();
        let tell = Mutex::new(tell);
        let mut desk = Desk {
            dir,
            viewer,
            file: None,
            heard,
            tell: Arc::new(move |told| {
                let _ = tell.lock().expect("the lock").send(told);
            }),
            told: Vec::new(),
            others: Vec::new(),
            drawn: Vec::new(),
        };
        desk.viewer.set_room(Room {
            width: 800.0,
            height: 600.0,
            dots: 1.0,
        });
        desk.carry_out(effects);
        desk.settle();
        desk
    }

    fn carry_out(&mut self, effects: Vec<PdfEffect>) {
        for effect in effects {
            match effect {
                PdfEffect::Open(password) => {
                    let (path, cancel) = (self.viewer.path(), CancelToken::new());
                    let vfs = Vfs::with_local();
                    self.told.clear();
                    self.file = OpenPdf::open(path, password, &vfs, &cancel, &self.tell);
                }
                PdfEffect::Ask(ask) => {
                    if let Some(file) = &mut self.file {
                        file.ask(ask);
                    }
                }
                other => self.others.push(other),
            }
        }
    }

    /// Changes the viewer; the worker hears what it wants, and does nothing meanwhile.
    fn act(&mut self, change: impl FnOnce(&mut PdfViewer) -> Vec<PdfEffect>) {
        let effects = change(&mut self.viewer);
        self.carry_out(effects);
        let effects = self.viewer.wants();
        self.carry_out(effects);
    }

    fn does(&mut self, change: impl FnOnce(&mut PdfViewer)) {
        self.act(|viewer| {
            change(viewer);
            Vec::new()
        });
        self.settle();
    }

    fn key(&mut self, key: PdfKey) {
        self.act(|viewer| viewer.key(key));
        self.settle();
    }

    /// The worker takes a step; whether it had something to do.
    fn step(&mut self) -> bool {
        let told = self.file.as_mut().and_then(OpenPdf::step);
        let some = told.is_some();
        self.told.extend(told.into_iter().flatten());
        self.told.extend(self.heard.try_iter());
        some
    }

    /// The viewer hears what the worker told.
    fn hear(&mut self) {
        for told in std::mem::take(&mut self.told) {
            if let Told::Drawn(drawing, _) = &told
                && drawing.kind == Kind::Whole
            {
                self.drawn.push(drawing.page);
            }
            self.act(|viewer| viewer.told(told));
        }
    }

    /// The worker does all that is asked of it, and the viewer hears of it.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            let some = self.step();
            if !some && self.told.is_empty() {
                return;
            }
            self.hear();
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

    fn place(&self) -> usize {
        self.viewer.place().expect("it is open").0
    }

    fn page(&self, page: usize) -> PageView {
        let mut pages = self.viewer.pages().into_iter();
        pages.find(|view| view.page == page).expect("on the screen")
    }

    /// The point of the screen at `x`, `y` of `page`, in points.
    fn point(&self, page: usize, x: f64, y: f64) -> (f64, f64) {
        let area = self.page(page).area;
        let scale = area.width / 600.0;
        (area.x + x * scale, area.y + y * scale)
    }

    /// Drags from one place of a page to another, in points.
    fn drag(&mut self, from: (usize, f64, f64), to: (usize, f64, f64), press: Press) {
        let (x, y) = self.point(from.0, from.1, from.2);
        self.does(|viewer| viewer.press(x, y, false, press));
        let (x, y) = self.point(to.0, to.1, to.2);
        self.does(|viewer| viewer.drag(x, y));
        self.does(|viewer| viewer.release(x, y));
    }

    /// What the clipboard gets for Ctrl+C.
    fn copied(&mut self) -> Option<String> {
        self.others.clear();
        self.key(PdfKey::Copy);
        self.others.drain(..).find_map(|effect| match effect {
            PdfEffect::Clipboard(text) => Some(text),
            _ => None,
        })
    }
}

#[test]
fn only_the_pages_near_the_screen_are_asked_for() {
    let mut desk = Desk::new(&numbered(30));
    assert_eq!(desk.viewer.showing(), Showing::Pages);
    assert_eq!(desk.viewer.place(), Some((0, 30)));
    assert_eq!(desk.drawn, [0, 1, 2]);
    let view = desk.page(0);
    let (pixels, _, shown) = view.whole.expect("it is drawn");
    assert_eq!((pixels.width(), pixels.height()), (800, 1067));
    assert_eq!(shown.area, view.area);
    assert_eq!((view.trouble, view.words.as_str()), (None, "page 1 of 30"));

    // The page that is gone to comes before those beside it.
    desk.drawn.clear();
    desk.key(PdfKey::Last);
    assert_eq!(desk.drawn, [29, 28]);
    desk.drawn.clear();
    desk.does(|viewer| viewer.go_to_page(" 12쪽"));
    assert_eq!(desk.place(), 11);
    assert_eq!(desk.drawn, [11, 12, 13, 10]);
    // What is there is not drawn again.
    desk.drawn.clear();
    desk.does(|viewer| viewer.wheel(0.0, -200.0));
    desk.does(|viewer| viewer.wheel(0.0, 200.0));
    assert_eq!(desk.drawn.len(), 0);
}

#[test]
fn a_late_picture_is_not_shown_in_another_place() {
    let mut desk = Desk::new(&numbered(30));
    // Two sizes one after the other, before the worker has drawn the first.
    desk.act(|viewer| viewer.key(PdfKey::Larger));
    desk.step();
    desk.act(|viewer| viewer.key(PdfKey::Larger));
    desk.hear();
    let view = desk.page(0);
    let (pixels, _, shown) = view.whole.expect("the one of the size before");
    assert_eq!(pixels.width(), 880);
    // It is stretched to where the page is now.
    assert_eq!(shown.area, view.area);
    assert!((view.area.width - 1000.0).abs() < 1.0);
    desk.settle();
    assert_eq!(desk.page(0).whole.expect("drawn").0.width(), 1000);

    // What was drawn of a file before says nothing of this one.
    let path = desk.viewer.path().clone();
    desk.act(|viewer| viewer.reopen(path));
    assert_eq!(desk.viewer.pages().len(), 0);
    desk.settle();
    assert!(desk.page(0).whole.is_some());
}

#[test]
fn a_page_is_drawn_in_part_when_it_is_large() {
    let mut desk = Desk::new(&numbered(3));
    desk.act(|viewer| viewer.wheel_zoom(1e9, 0.0, 0.0));
    for _ in 0..3 {
        desk.act(|viewer| viewer.wheel_zoom(1e9, 0.0, 0.0));
    }
    desk.settle();
    assert_eq!(desk.viewer.zoom(), Some(8.0));
    let view = desk.page(0);
    assert!(view.whole.is_some());
    let (pixels, _, shown) = view.part.expect("what shows is sharp");
    assert!(pixels.width() >= 800 && pixels.height() >= 600);
    assert!((shown.area.width - f64::from(pixels.width())).abs() < 1e-6);
    // At a size it is drawn whole at again, no part lies over it.
    desk.key(PdfKey::ActualSize);
    let view = desk.page(0);
    assert!(view.part.is_none() && view.whole.is_some());
}

#[test]
fn letters_words_and_lines_are_picked() {
    let file = file_of(&[&["one two three", "four five"], &["six seven"], &["eight"]]);
    let mut desk = Desk::new(&file);
    assert_eq!(desk.copied(), None);
    // Letters are 5 points wide, on a line 100 points from the top.
    desk.drag((0, 70.5, 97.0), (0, 85.5, 97.0), Press::Once);
    assert_eq!(desk.copied().as_deref(), Some("two"));
    assert_eq!(desk.viewer.note(), None);
    let picked = desk.page(0).picked;
    assert!(matches!(picked[..], [Area { width, .. }] if (width - 20.0).abs() < 0.1));
    // Back over where it began.
    desk.drag((0, 70.5, 97.0), (0, 50.5, 97.0), Press::Once);
    assert_eq!(desk.copied().as_deref(), Some("one "));
    desk.drag((0, 72.0, 97.0), (0, 72.0, 97.0), Press::Twice);
    assert_eq!(desk.copied().as_deref(), Some("two"));
    desk.drag((0, 72.0, 97.0), (0, 95.0, 97.0), Press::Twice);
    assert_eq!(desk.copied().as_deref(), Some("two three"));
    desk.drag((0, 72.0, 97.0), (0, 72.0, 97.0), Press::Thrice);
    assert_eq!(desk.copied().as_deref(), Some("one two three"));
    // Shift goes on from where it began.
    let (x, y) = desk.point(0, 95.0, 117.0);
    desk.does(|viewer| viewer.press(x, y, true, Press::Once));
    assert_eq!(desk.copied().as_deref(), Some("one two three\nfour five"));
    // A click picks nothing, and lets go what was.
    desk.drag((0, 300.0, 300.0), (0, 300.0, 300.0), Press::Once);
    assert!(!desk.viewer.has_selection());
    assert_eq!(desk.copied(), None);
}

#[test]
fn picking_goes_over_pages_and_past_the_edge() {
    let file = file_of(&[&["one two three", "four five"], &["six seven"], &["eight"]]);
    let settings = PdfSettings {
        zoom: PdfZoom::Percent(25),
        ..ACTUAL
    };
    let mut desk = Desk::with(&file, settings);
    desk.drag((0, 75.5, 117.0), (1, 65.5, 97.0), Press::Once);
    assert_eq!(desk.copied().as_deref(), Some("five\nsix"));
    desk.key(PdfKey::PickAll);
    let all = "one two three\nfour five\nsix seven\neight";
    assert_eq!(desk.copied().as_deref(), Some(all));
    assert_eq!(desk.page(0).picked.len(), 2);

    // The pages move while the pointer is past the edge, and what comes is picked.
    let mut desk = Desk::new(&file);
    let (x, y) = desk.point(0, 0.0, 97.0);
    desk.does(|viewer| viewer.press(x, y, false, Press::Once));
    for _ in 0..200 {
        desk.does(|viewer| viewer.drag(790.0, 700.0));
    }
    assert_eq!(desk.place(), 2);
    assert_eq!(desk.copied().as_deref(), Some(all));
}

#[test]
fn a_page_without_letters_says_so() {
    let mut make = Make::new();
    make.page("1 0 0 rg 50 100 100 100 re f", "", "");
    let mut desk = Desk::new(&make.done());
    let (x, y) = desk.point(0, 100.0, 650.0);
    assert_eq!(desk.viewer.under(x, y), Under::Nothing);
    desk.key(PdfKey::PickAll);
    assert_eq!(desk.copied(), None);
    assert_eq!(desk.viewer.note(), Some(&Note::NoLetters));
    // Ctrl+C alone asks nothing.
    desk.does(PdfViewer::note_seen);
    desk.does(|viewer| viewer.press(x, y, false, Press::Once));
    assert_eq!(desk.copied(), None);
    assert_eq!(desk.viewer.note(), None);
}

#[test]
fn what_is_found_is_shown_and_marked() {
    let lines: Vec<String> = (1..=40)
        .map(|page| format!("page {page} has a word"))
        .collect();
    let pages: Vec<[&str; 2]> = lines.iter().map(|line| [line.as_str(), "word"]).collect();
    let pages: Vec<&[&str]> = pages.iter().map(<[&str; 2]>::as_slice).collect();
    let mut desk = Desk::new(&file_of(&pages));
    desk.does(|viewer| viewer.go_to_page("10"));
    desk.key(PdfKey::Find);
    assert_eq!(desk.viewer.bar(), Some(Bar::Find));
    desk.find("word");
    assert_eq!(desk.viewer.tally(), Tally::All(19, 80));
    assert_eq!(desk.place(), 9);
    let view = desk.page(9);
    assert_eq!((view.current.len(), view.marks.len()), (1, 1));
    assert!(view.current[0].y < view.marks[0].y);
    desk.key(PdfKey::FindNext);
    desk.key(PdfKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(21, 80));
    assert_eq!(desk.place(), 10);
    for _ in 0..3 {
        desk.key(PdfKey::FindPrevious);
    }
    assert_eq!(desk.viewer.tally(), Tally::All(18, 80));
    assert_eq!(desk.place(), 8);
    // Round the ends of the file.
    desk.find("page 1 has");
    assert_eq!((desk.viewer.tally(), desk.place()), (Tally::All(1, 1), 0));
    desk.find("page 40 ");
    assert_eq!((desk.viewer.tally(), desk.place()), (Tally::All(1, 1), 39));
    desk.key(PdfKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(1, 1));
    desk.find("nowhere");
    assert_eq!(desk.viewer.tally(), Tally::None);
    // Esc closes it, and its key goes on from there.
    desk.find("page 7 ");
    desk.key(PdfKey::Back);
    assert_eq!(
        (desk.viewer.bar(), desk.viewer.tally()),
        (None, Tally::Nothing)
    );
    assert_eq!(desk.page(6).current.len(), 0);
    desk.key(PdfKey::FindNext);
    assert_eq!((desk.viewer.tally(), desk.place()), (Tally::All(1, 1), 6));
}

#[test]
fn a_search_back_finds_the_nearest_before() {
    let mut desk = Desk::new(&numbered(25));
    desk.does(|viewer| viewer.go_to_page("13"));
    desk.key(PdfKey::Find);
    desk.find("page 1");
    // 13, and 1, 10 to 19.
    assert_eq!((desk.viewer.tally(), desk.place()), (Tally::All(5, 11), 12));
    desk.key(PdfKey::Back);
    desk.key(PdfKey::FindPrevious);
    assert_eq!((desk.viewer.tally(), desk.place()), (Tally::All(4, 11), 11));
    for _ in 0..4 {
        desk.key(PdfKey::FindPrevious);
    }
    assert_eq!(
        (desk.viewer.tally(), desk.place()),
        (Tally::All(11, 11), 18)
    );
    // What is picked is looked for as it is.
    desk.key(PdfKey::Back);
    desk.drag((18, 50.5, 97.0), (18, 72.0, 97.0), Press::Once);
    desk.key(PdfKey::Find);
    assert_eq!(desk.viewer.wording().text, "page");
    assert_eq!(desk.viewer.tally(), Tally::All(19, 25));
}

/// Two pages of `lines` each with a link on the first to the second, one to the web, and an outline.
fn linked() -> Vec<u8> {
    let pages: [&[&str]; 3] = [&["go on", "web", "plain"], &["here"], &["last"]];
    file_with(&pages, |make, pages| {
        let link = |top: u32, does: &str| {
            let (low, high) = (800 - top - 5, 800 - top + 10);
            format!("<< /Type /Annot /Subtype /Link /Rect [50 {low} 90 {high}] {does} >>")
        };
        let on = link(100, &format!("/Dest [{} 0 R /XYZ 0 500 0]", pages[1]));
        let web = link(120, "/A << /S /URI /URI (https://example.com/) >>");
        add_to(make, pages[0], &format!("/Annots [{on} {web}]"));
        let top = make.next();
        make.object(format!(
            "<< /First {} 0 R /Last {} 0 R /Count 3 >>",
            top + 1,
            top + 3
        ));
        for (at, (title, top_at)) in [("One", 700), ("Two", 500), ("Three", 700)]
            .iter()
            .enumerate()
        {
            let next = if at < 2 {
                format!("/Next {} 0 R", top + at + 2)
            } else {
                String::new()
            };
            make.object(format!(
                "<< /Title ({title}) {next} /Dest [{} 0 R /XYZ 0 {top_at} 0] >>",
                pages[at]
            ));
        }
        make.root = format!("/Outlines {top} 0 R");
    })
}

#[test]
fn links_and_headings_lead_to_their_places() {
    let mut desk = Desk::new(&linked());
    let click = |desk: &mut Desk, x: f64, y: f64| {
        desk.drag((0, x, y), (0, x, y), Press::Once);
    };
    let (x, y) = desk.point(0, 60.0, 97.0);
    assert_eq!(desk.viewer.under(x, y), Under::Link);
    let (x, y) = desk.point(0, 60.0, 137.0);
    assert_eq!(desk.viewer.under(x, y), Under::Letters);
    // The web is named, not gone to.
    let (x, y) = desk.point(0, 60.0, 117.0);
    assert_eq!(desk.viewer.address_at(x, y), Some("https://example.com/"));
    click(&mut desk, 60.0, 117.0);
    let address = Note::Web("https://example.com/".to_owned());
    assert_eq!((desk.viewer.note(), desk.place()), (Some(&address), 0));
    // It stays until something else is done.
    assert!(!address.passes());
    desk.does(|viewer| viewer.wheel(0.0, -1.0));
    assert_eq!(desk.viewer.note(), None);
    desk.key(PdfKey::First);
    // Picking the words of a link does not follow it.
    desk.drag((0, 50.5, 97.0), (0, 64.0, 97.0), Press::Once);
    assert_eq!((desk.copied().as_deref(), desk.place()), (Some("go "), 0));
    click(&mut desk, 60.0, 97.0);
    assert_eq!(desk.place(), 1);
    // 300 points from its top.
    assert!((desk.point(1, 0.0, 300.0).1 - 12.0).abs() < 1.5);

    // The outline is the side, when there is one.
    assert_eq!(desk.viewer.side(), None);
    desk.key(PdfKey::Side);
    assert_eq!(desk.viewer.side(), Some(Side::Outline));
    let titles: Vec<&str> = desk
        .viewer
        .headings()
        .iter()
        .map(|it| it.title.as_str())
        .collect();
    assert_eq!(titles, ["One", "Two", "Three"]);
    assert_eq!(desk.viewer.heading(), Some(1));
    desk.does(|viewer| viewer.go_to_heading(2));
    assert_eq!((desk.place(), desk.viewer.heading()), (2, Some(2)));
    desk.does(|viewer| viewer.go_to_heading(0));
    assert_eq!((desk.place(), desk.viewer.heading()), (0, Some(0)));
    desk.does(|viewer| viewer.go_to_heading(9));
    assert_eq!(desk.place(), 0);
    // Of two pages beside each other, the heading of the one that was gone to.
    desk.key(PdfKey::Pairs);
    for heading in [1, 2] {
        desk.does(|viewer| viewer.go_to_heading(heading));
        assert_eq!(desk.place(), heading);
        assert_eq!(desk.viewer.heading(), Some(heading));
    }
}

#[test]
fn the_list_of_the_pages_has_small_pictures() {
    let mut desk = Desk::new(&numbered(30));
    desk.key(PdfKey::Side);
    assert_eq!(desk.viewer.side(), Some(Side::Pages));
    assert!(matches!(
        desk.others[..],
        [PdfEffect::Keep(PdfSettings { side: true, .. })]
    ));
    desk.does(|viewer| viewer.list(20..26));
    assert!(desk.viewer.small(19).is_none() && desk.viewer.small(26).is_none());
    let (small, _) = desk.viewer.small(25).expect("drawn");
    assert_eq!((small.width(), small.height()), (110, 146));
    desk.does(|viewer| viewer.list(28..40));
    assert!(desk.viewer.small(29).is_some());
    // Closed, it wants none.
    desk.key(PdfKey::Side);
    desk.does(|viewer| viewer.list(5..9));
    assert!(desk.viewer.small(6).is_none());
}

#[test]
fn a_locked_file_asks_for_its_password() {
    let locked = include_bytes!("../../../../rf-preview/tests/pdf/aes256.pdf");
    let mut desk = Desk::new(locked);
    assert_eq!(desk.viewer.showing(), Showing::Password { wrong: false });
    desk.act(|viewer| viewer.unlock("other".to_owned()));
    desk.settle();
    assert_eq!(desk.viewer.showing(), Showing::Password { wrong: true });
    desk.act(|viewer| viewer.unlock("열쇠 1".to_owned()));
    desk.settle();
    assert_eq!(desk.viewer.showing(), Showing::Pages);
    assert_eq!(desk.page(0).words, "Locked page");
    // Reading it again needs no asking, another file does.
    desk.key(PdfKey::Reload);
    assert_eq!(desk.viewer.showing(), Showing::Pages);
    let path = desk.viewer.path().clone();
    desk.act(|viewer| viewer.reopen(path));
    desk.settle();
    assert_eq!(desk.viewer.showing(), Showing::Password { wrong: false });
    // Nobody reads it in a log.
    let (_, effects) = PdfViewer::open(desk.viewer.path().clone(), ACTUAL);
    assert!(matches!(effects[..], [PdfEffect::Open(None)]));
    let secret = PdfEffect::Open(Some(Password::new("열쇠 1".to_owned())));
    assert!(!format!("{secret:?} {:?}", desk.viewer).contains("열쇠"));
}

#[test]
fn a_file_that_does_not_open_says_why() {
    let desk = Desk::new(b"no pdf at all");
    let broken = Showing::No(NoDocument::Pdf(NoPdf::Broken));
    assert_eq!(desk.viewer.showing(), broken);
    let mut desk = Desk::new(&numbered(2));
    std::fs::remove_file(desk.dir.path().join("a.pdf")).expect("removed");
    // It shows on, and says that it is gone when the window comes to the front.
    desk.act(PdfViewer::look_again);
    let told = desk.heard.recv().expect("it is told");
    desk.act(|viewer| viewer.told(told));
    assert_eq!(desk.viewer.showing(), Showing::Pages);
    assert_eq!(desk.viewer.note(), Some(&Note::Changed));
    assert!(desk.viewer.look_again().is_empty());
    desk.key(PdfKey::Reload);
    assert_eq!(desk.viewer.showing(), Showing::No(NoDocument::Unavailable));
    // What needs a file does nothing.
    for key in [
        PdfKey::Down,
        PdfKey::Last,
        PdfKey::Larger,
        PdfKey::Pairs,
        PdfKey::Find,
    ] {
        desk.key(key);
    }
    assert_eq!((desk.viewer.bar(), desk.viewer.place()), (None, None));
}

#[test]
fn the_file_is_given_out_to_be_printed() {
    let locked = include_bytes!("../../../../rf-preview/tests/pdf/aes256.pdf");
    let mut desk = Desk::new(locked);
    desk.key(PdfKey::Print);
    assert_eq!(desk.others.len(), 0);
    desk.act(|viewer| viewer.unlock("열쇠 1".to_owned()));
    desk.settle();
    desk.key(PdfKey::Print);
    let Some(PdfEffect::Print(file)) = desk.others.pop() else {
        panic!("nothing is printed");
    };
    assert_eq!(file.bytes.as_slice(), locked);
    assert_eq!(file.password.as_ref().map(Password::text), Some("열쇠 1"));
    // It tells neither of them to a log.
    assert_eq!(format!("{file:?}"), "FileHeld { .. }");

    // How far it is shows while there is nothing else to say, whichever file is open.
    desk.does(|viewer| viewer.printing(0, 1));
    let printing = Note::Printing(0, 1);
    assert_eq!(desk.viewer.note(), Some(&printing));
    desk.does(|viewer| viewer.copied(true));
    assert_eq!(desk.viewer.note(), Some(&Note::Copied));
    desk.key(PdfKey::Reload);
    assert_eq!(desk.viewer.note(), Some(&printing));
    desk.does(|viewer| viewer.printed(None));
    assert_eq!(desk.viewer.note(), None);
}

#[test]
fn reading_again_keeps_the_place_and_the_search() {
    let mut desk = Desk::new(&numbered(20));
    desk.does(|viewer| viewer.go_to_page("8"));
    desk.key(PdfKey::Find);
    desk.find("page");
    desk.does(|viewer| viewer.wheel(0.0, -300.0));
    let before = desk.page(7).area;
    std::fs::write(desk.dir.path().join("a.pdf"), numbered(21)).expect("written");
    desk.key(PdfKey::Reload);
    assert_eq!(desk.viewer.place(), Some((7, 21)));
    let after = desk.page(7).area;
    assert!((after.y - before.y).abs() < 1.5, "{after:?} {before:?}");
    assert_eq!(desk.viewer.tally(), Tally::All(8, 21));
}

/// The same with pages beside each other, and where they are wider than the screen.
#[test]
fn reading_again_keeps_the_place_sideways() {
    for pairs in [false, true] {
        let settings = PdfSettings {
            zoom: PdfZoom::Percent(300),
            two_pages: pairs,
            side: false,
        };
        let mut desk = Desk::with(&numbered(20), settings);
        desk.does(|viewer| viewer.go_to(7));
        for (across, down) in [(1.0, -500.0), (0.3, -1700.0), (0.0, -900.0)] {
            desk.does(|viewer| viewer.bar_across_to(across));
            desk.does(|viewer| viewer.wheel(0.0, down));
            let look = |desk: &Desk| {
                let pages = desk.viewer.pages();
                let look = |view: &PageView| (view.page, view.area);
                (desk.place(), pages.iter().map(look).collect::<Vec<_>>())
            };
            let (page, before) = look(&desk);
            desk.key(PdfKey::Reload);
            let (now, after) = look(&desk);
            assert_eq!((now, after.len()), (page, before.len()));
            for (one, other) in before.iter().zip(&after) {
                let far = (one.1.x - other.1.x).abs() + (one.1.y - other.1.y).abs();
                assert!(one.0 == other.0 && far <= 2.0, "{one:?} {other:?}");
            }
        }
    }
}

/// The search began on a page that is not there any more.
#[test]
fn a_shorter_file_is_searched_from_its_end() {
    let mut desk = Desk::new(&numbered(20));
    desk.does(|viewer| viewer.go_to_page("18"));
    desk.key(PdfKey::Find);
    desk.find("page");
    assert_eq!(desk.viewer.tally(), Tally::All(18, 20));
    std::fs::write(desk.dir.path().join("a.pdf"), numbered(5)).expect("written");
    desk.key(PdfKey::Reload);
    assert_eq!(desk.viewer.place(), Some((4, 5)));
    assert_eq!(desk.viewer.tally(), Tally::All(5, 5));
    desk.key(PdfKey::FindNext);
    assert_eq!(desk.viewer.tally(), Tally::All(1, 5));
}

/// More of them than there are pages whose words are kept.
#[test]
fn many_small_pages_on_the_screen_are_read_once() {
    let small = "/MediaBox [0 0 100 100]";
    let mut make = Make::new();
    let (font, write) = make.font("page 0123456789", false);
    for page in 1..=150 {
        let content = format!(
            "BT /F 9 Tf 9 50 Td {} Tj ET",
            write(&format!("page {page}"))
        );
        make.page(&content, &format!("/Font << /F {font} 0 R >>"), small);
    }
    let settings = PdfSettings {
        zoom: PdfZoom::Percent(10),
        two_pages: true,
        side: false,
    };
    let mut desk = Desk::with(&make.done(), settings);
    desk.does(|viewer| {
        viewer.set_room(Room {
            width: 1900.0,
            height: 950.0,
            dots: 1.0,
        });
    });
    for _ in 0..10 {
        desk.key(PdfKey::NextPage);
    }
    let pages = desk.viewer.pages();
    assert!(pages.len() > 60, "{}", pages.len());
    assert!(pages.iter().all(|view| view.words.starts_with("page ")));
    desk.key(PdfKey::Find);
    desk.find("page 100");
    assert_eq!(desk.viewer.tally(), Tally::All(1, 1));
}

/// What passes is said first, then how far the printing is, and that the file changed stays.
#[test]
fn a_file_that_changed_says_so_after_the_rest() {
    let mut desk = Desk::new(&numbered(2));
    desk.does(|viewer| {
        viewer.printing(0, 2);
        assert_eq!(viewer.told(Told::Stale).len(), 0);
        viewer.copied(true);
    });
    let printing = Note::Printing(0, 2);
    assert_eq!(desk.viewer.note(), Some(&Note::Copied));
    desk.does(PdfViewer::note_seen);
    assert_eq!(desk.viewer.note(), Some(&printing));
    assert_eq!(desk.viewer.look_again().len(), 0);
    desk.does(|viewer| viewer.printed(Some(Note::Printed)));
    assert_eq!(desk.viewer.note(), Some(&Note::Printed));
    desk.does(PdfViewer::note_seen);
    assert_eq!(desk.viewer.note(), Some(&Note::Changed));
    // Closed, it comes again when the window does.
    desk.does(PdfViewer::note_seen);
    assert_eq!(desk.viewer.note(), None);
    assert_eq!(desk.viewer.look_again().len(), 1);
    desk.does(|viewer| drop(viewer.told(Told::Stale)));
    desk.key(PdfKey::Reload);
    assert_eq!(desk.viewer.note(), None);
}

#[test]
fn a_reader_that_is_lost_leaves_no_pages() {
    let mut desk = Desk::new(&numbered(3));
    assert_eq!(desk.viewer.pages().len(), 1);
    let lost = NoDocument::Unavailable;
    desk.act(|viewer| viewer.told(Told::Opened(Err(lost))));
    assert_eq!(desk.viewer.showing(), Showing::No(lost));
    assert_eq!((desk.viewer.pages().len(), desk.viewer.place()), (0, None));
}

/// The rest of the page shows on, less sharp.
#[test]
fn a_part_that_cannot_be_drawn_leaves_its_page() {
    let mut desk = Desk::new(&numbered(2));
    // What is told is told by the test from now on.
    desk.file = None;
    for _ in 0..2 {
        desk.act(|viewer| viewer.wheel_zoom(600.0, 400.0, 300.0));
    }
    let is_part = |drawing: &&Drawing| matches!(drawing.kind, Kind::Part(_));
    let asked = desk.viewer.asked();
    let part = *asked.iter().find(is_part).expect("a part is asked for");
    desk.act(|viewer| viewer.told(Told::Drawn(part, Err(NoPage::TooMuch))));
    let view = &desk.viewer.pages()[0];
    assert_eq!((view.trouble, view.whole.is_some()), (None, true));
    assert!(view.part.is_none());
    // It is not asked for again as the page moves.
    desk.act(|viewer| {
        viewer.wheel(0.0, -2000.0);
        Vec::new()
    });
    assert_ne!(desk.viewer.asked(), []);
    assert_eq!(desk.viewer.asked().iter().find(is_part), None);
}

#[test]
fn picking_begins_before_the_words_are_read() {
    let mut desk = Desk::new(&numbered(30));
    let does = |desk: &mut Desk, change: &dyn Fn(&mut PdfViewer)| {
        desk.act(|viewer| {
            change(viewer);
            Vec::new()
        });
    };
    // The worker does nothing meanwhile.
    does(&mut desk, &|viewer| viewer.go_to(20));
    let (from, to) = (desk.point(20, 10.0, 100.0), desk.point(20, 500.0, 100.0));
    does(&mut desk, &|viewer| {
        viewer.press(from.0, from.1, false, Press::Once);
    });
    does(&mut desk, &|viewer| viewer.drag(to.0, to.1));
    assert!(!desk.viewer.has_selection());
    desk.settle();
    desk.does(|viewer| viewer.drag(to.0, to.1));
    desk.does(|viewer| viewer.release(to.0, to.1));
    assert_eq!(desk.copied().as_deref(), Some("page 21 of 30"));
    // What is picked stays when it cannot go on yet.
    does(&mut desk, &|viewer| viewer.go_to(10));
    does(&mut desk, &|viewer| {
        viewer.press(from.0, from.1, true, Press::Once);
    });
    does(&mut desk, &|viewer| viewer.release(from.0, from.1));
    desk.settle();
    assert_eq!(desk.copied().as_deref(), Some("page 21 of 30"));
    // Whoever let go has picked nothing.
    does(&mut desk, &|viewer| viewer.go_to(16));
    does(&mut desk, &|viewer| {
        viewer.press(from.0, from.1, false, Press::Once);
    });
    does(&mut desk, &|viewer| viewer.release(from.0, from.1));
    desk.settle();
    desk.does(|viewer| viewer.drag(to.0, to.1));
    assert!(!desk.viewer.has_selection());
}

#[test]
fn how_the_pages_show_is_kept() {
    let mut desk = Desk::with(&numbered(9), PdfSettings::default());
    assert_eq!(desk.viewer.fit(), Fit::Width);
    desk.does(|viewer| viewer.go_to_page("5"));
    for key in [
        PdfKey::FitPage,
        PdfKey::Larger,
        PdfKey::Pairs,
        PdfKey::ActualSize,
    ] {
        desk.key(key);
    }
    let kept = |zoom, two_pages| PdfSettings {
        zoom,
        two_pages,
        side: false,
    };
    let told: Vec<PdfSettings> = desk
        .others
        .drain(..)
        .filter_map(|effect| match effect {
            PdfEffect::Keep(settings) => Some(settings),
            _ => None,
        })
        .collect();
    let expected = [
        kept(PdfZoom::Page, false),
        kept(PdfZoom::Percent(67), false),
        kept(PdfZoom::Percent(67), true),
        kept(PdfZoom::Percent(100), true),
    ];
    assert_eq!(told, expected);
    assert!(desk.viewer.pairs());
    assert_eq!(desk.place(), 4);
    // Esc: the full screen, then the window.
    desk.key(PdfKey::FullScreen);
    desk.key(PdfKey::Back);
    desk.key(PdfKey::Back);
    let [on, off, close] = &desk.others[..] else {
        panic!("{:?}", desk.others);
    };
    assert!(matches!(on, PdfEffect::FullScreen(true)));
    assert!(matches!(off, PdfEffect::FullScreen(false)));
    assert!(matches!(close, PdfEffect::Close));
}

#[test]
fn a_page_that_takes_too_much_says_so_and_the_others_show() {
    // A form that draws the next one ten times, and that the next.
    let mut make = Make::new();
    make.page("1 0 0 rg 0 0 9 9 re f", "", "");
    let mut inner = make.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 600 800]",
        b"0 0 9 9 re f",
    );
    for _ in 0..12 {
        let more = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] \
             /Resources << /XObject << /X {inner} 0 R >> >>"
        );
        inner = make.stream(&more, "/X Do ".repeat(10).as_bytes());
    }
    make.page("/X Do", &format!("/XObject << /X {inner} 0 R >>"), "");
    make.page("1 0 0 rg 0 0 9 9 re f", "", "");
    let mut desk = Desk::new(&make.done());
    desk.does(|viewer| viewer.go_to_page("2"));
    let view = desk.page(1);
    assert_eq!(
        (view.trouble, view.whole.is_none()),
        (Some(NoPage::TooMuch), true)
    );
    desk.key(PdfKey::Last);
    assert!(desk.page(2).whole.is_some());
}

/// The room of the tests that do anything: pages are drawn slowly without the optimizer.
const SMALL: Room = Room {
    width: 250.0,
    height: 150.0,
    dots: 1.0,
};

/// Numbers that look drawn by lot, the same on every run.
struct Draw(u64);

impl Draw {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).expect("small") % end
    }

    fn length(&mut self, end: u16) -> f64 {
        let share = u16::try_from(self.below(1000)).expect("small");
        f64::from(share) / 999.0 * f64::from(end)
    }

    fn act(&mut self, desk: &mut Desk) {
        const KEYS: [PdfKey; 25] = [
            PdfKey::Up,
            PdfKey::Down,
            PdfKey::Left,
            PdfKey::Right,
            PdfKey::ScreenUp,
            PdfKey::ScreenDown,
            PdfKey::PreviousPage,
            PdfKey::NextPage,
            PdfKey::First,
            PdfKey::Last,
            PdfKey::GoToPage,
            PdfKey::Larger,
            PdfKey::Smaller,
            PdfKey::ActualSize,
            PdfKey::FitWidth,
            PdfKey::FitPage,
            PdfKey::Pairs,
            PdfKey::Side,
            PdfKey::PickAll,
            PdfKey::Copy,
            PdfKey::Find,
            PdfKey::FindNext,
            PdfKey::FindPrevious,
            PdfKey::Reload,
            PdfKey::Back,
        ];
        let (x, y) = (self.length(300) - 25.0, self.length(200) - 25.0);
        let press = [Press::Once, Press::Twice, Press::Thrice][self.below(3)];
        match self.below(10) {
            0..=3 => {
                let key = KEYS[self.below(KEYS.len())];
                desk.act(|viewer| viewer.key(key));
            }
            4 => {
                let more = self.below(3) == 0;
                desk.does(|viewer| {
                    viewer.press(x, y, more, press);
                    viewer.drag(y, x);
                    viewer.release(y, x);
                });
            }
            5 => desk.does(|viewer| viewer.wheel(x - 125.0, (y - 75.0) * 9.0)),
            6 => {
                let at = self.length(1);
                desk.does(|viewer| viewer.bar_to(at));
            }
            7 => {
                let by = self.length(240) - 120.0;
                desk.act(|viewer| viewer.wheel_zoom(by, x, y));
            }
            8 => {
                let (from, heading) = (self.below(9), self.below(4));
                desk.does(|viewer| {
                    viewer.list(from..from + 3);
                    viewer.go_to_heading(heading);
                });
            }
            _ => {
                let looked_for = ["e", "last", "(", "", "zzz", "[a-e]+"][self.below(6)];
                let wording = Wording {
                    text: looked_for.to_owned(),
                    regex: self.below(2) == 0,
                    exact_case: false,
                };
                desk.act(|viewer| viewer.find(wording));
            }
        }
    }
}

/// Whatever is done, in whatever order the worker answers: the pages of the screen lie on it one
/// after the other, and once the worker is done each has its picture and its words.
#[test]
fn any_use_ends_with_the_pages_drawn_where_they_are() {
    let mut draw = Draw(0x9e37_79b9_7f4a_7c15);
    let files = [linked(), numbered(1), numbered(12)];
    for round in 0..12 {
        let settings = PdfSettings {
            zoom: PdfZoom::Percent(30),
            ..ACTUAL
        };
        let mut desk = Desk::with(&files[round % 3], settings);
        desk.does(|viewer| viewer.set_room(SMALL));
        for _ in 0..30 {
            draw.act(&mut desk);
            if draw.below(3) > 0 {
                desk.step();
                desk.hear();
            } else if draw.below(3) == 0 {
                desk.settle();
            }
            if draw.below(12) == 0 {
                let (width, height) = (draw.length(300), draw.length(200));
                let dots = [1.0, 1.5][draw.below(2)];
                desk.act(|viewer| {
                    viewer.set_room(Room {
                        width,
                        height,
                        dots,
                    });
                    Vec::new()
                });
            }
        }
        desk.does(|viewer| viewer.set_room(SMALL));
        let views = desk.viewer.pages();
        assert!(!views.is_empty(), "{round}");
        let mut below = f64::MIN;
        for view in views {
            let area = view.area;
            assert!(
                area.y < SMALL.height && area.y + area.height > 0.0,
                "{round}: {area:?}"
            );
            assert!(view.whole.is_some() && view.trouble.is_none(), "{round}");
            assert!(!view.words.is_empty(), "{round}");
            if !desk.viewer.pairs() {
                assert!(area.y >= below, "{round}: {area:?}");
                below = area.y + area.height;
            }
            // Where the page is, is where its picture is.
            let (pixels, _, shown) = view.part.or(view.whole).expect("one of them");
            let wide = shown.area.width / f64::from(shown.clip.width);
            assert!((0.99..1.01).contains(&wide), "{round}: {wide}");
            assert!(shown.clip.left + shown.clip.width <= pixels.width());
            assert!(shown.clip.top + shown.clip.height <= pixels.height());
        }
        for (at, shows) in desk.viewer.bars() {
            assert!((0.0..=1.0).contains(&at) && (0.0..=1.0).contains(&shows));
        }
    }
}

/// Bytes that are no PDF file here and there.
#[test]
fn any_use_of_damaged_files_ends() {
    let mut draw = Draw(0x2545_f491_4f6c_dd1d);
    let mut opened = 0;
    for round in 0..16 {
        let mut bytes = if round % 2 == 0 {
            linked()
        } else {
            numbered(5)
        };
        for _ in 0..=draw.below(12) {
            let at = draw.below(bytes.len());
            let byte = u8::try_from(draw.below(256)).expect("a byte");
            match draw.below(3) {
                0 => bytes.insert(at, byte),
                1 => drop(bytes.drain(at..(at + draw.below(20)).min(bytes.len()))),
                _ => bytes[at] = byte,
            }
        }
        let mut desk = Desk::new(&bytes);
        opened += usize::from(desk.viewer.showing() == Showing::Pages);
        desk.does(|viewer| viewer.set_room(SMALL));
        for _ in 0..10 {
            draw.act(&mut desk);
            if draw.below(2) == 0 {
                desk.settle();
            }
            let _ = (desk.viewer.pages(), desk.viewer.heading());
        }
        desk.settle();
    }
    assert!(opened > 8, "{opened}");
}
