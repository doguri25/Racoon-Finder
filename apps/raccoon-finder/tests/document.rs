//! A document shown as the app shows it (VIEW-03): by the program itself, which it starts once more,
//! and on Windows by the preview handler of rich text that comes with the system.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use rf_platform::document::{Document, HAS_HANDLERS, Handler, Order, Size, Turn, handler_of};
use rf_preview::Pixels;
use rf_preview::apart::read_with;
use rf_preview::document::{LATEST, News, Show};

/// The app that was built with these tests.
fn app() -> PathBuf {
    let own = std::env::current_exe().expect("a path");
    let name = format!("{}{}", env!("CARGO_PKG_NAME"), std::env::consts::EXE_SUFFIX);
    let app = own.ancestors().skip(1).map(|folder| folder.join(&name));
    let app = app.into_iter().find(|app| app.is_file());
    app.expect("the app is built")
}

/// Rich text: a red line, and as many rows after it as make a few pages.
fn rich_text() -> Vec<u8> {
    let mut text = String::from(
        r"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\colortbl;\red255\green0\blue0;}\f0\fs72\cf1 A document\par\cf0\fs24 ",
    );
    for row in 1..=200 {
        let _ = write!(text, r"Row {row} of the document\par ");
    }
    text.push('}');
    text.into_bytes()
}

fn shown(handler: Handler, copies: &Path) -> (Show, Receiver<News>) {
    let (tell, news) = mpsc::channel();
    let document = Document {
        name: "보고서.rtf".into(),
        bytes: rich_text(),
        handler,
        size: Size::of(600, 700),
        copies: copies.to_path_buf(),
    };
    let on_news = move |news| {
        let _ = tell.send(news);
    };
    (Show::open(document, on_news).expect("started"), news)
}

/// Puts a line in the log, that of a test that passes too.
fn log(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// What a picture looks like, in letters: `#` where it is dark, `r` where it is red.
fn sketch(picture: &Pixels) -> String {
    const CELL: usize = 10;
    let (width, height) = (picture.width as usize, picture.height as usize);
    let at = |x: usize, y: usize| {
        let at = (y * width + x) * 4;
        [picture.rgba[at], picture.rgba[at + 1], picture.rgba[at + 2]]
    };
    let mut lines = String::new();
    for top in (0..height - CELL).step_by(2 * CELL) {
        for left in (0..width - CELL).step_by(CELL) {
            let cell =
                (0..2 * CELL * CELL).map(|n| at(left + n % CELL, (top + n / CELL).min(height - 1)));
            let (mut red, mut dark) = (0, 0);
            for [r, g, b] in cell {
                red += usize::from(r > 180 && g < 120 && b < 120);
                dark += usize::from(r < 120 && g < 120 && b < 120);
            }
            lines.push(match (red, dark) {
                (10.., _) => 'r',
                (_, 6..) => '#',
                _ => '.',
            });
        }
        lines.push('\n');
    }
    lines
}

/// Whether the red line shows. A letter of the others has at most an edge that counts as red, as the
/// screen's points are smoothed.
fn has_title(sketch: &str) -> bool {
    sketch.contains("rrrr")
}

/// Waits for a picture that is `wanted`; an error when the document is over before.
fn picture(news: &Receiver<News>, wanted: impl Fn(&str) -> bool) -> Result<String, News> {
    let begun = Instant::now();
    let mut last = String::new();
    while let Some(left) = (LATEST * 2).checked_sub(begun.elapsed()) {
        match news.recv_timeout(left) {
            Ok(News::Picture(picture)) => {
                last = sketch(&picture);
                if wanted(&last) {
                    return Ok(last);
                }
            }
            Ok(end) => {
                log(&format!("{end:?} after {:?}", begun.elapsed()));
                return Err(end);
            }
            Err(_) => break,
        }
    }
    panic!("no such picture; the last one:\n{last}");
}

#[test]
fn a_document_is_shown_by_a_program_of_its_own() {
    read_with(app());
    let copies = tempfile::tempdir().expect("a folder");
    let left = || std::fs::read_dir(copies.path()).expect("a list").count();
    let handler = handler_of("a.rtf".as_ref());
    assert_eq!(handler.is_some(), HAS_HANDLERS, "Windows shows rich text");
    let Some(handler) = handler else {
        // There, the program says that it cannot.
        let nobody = Handler::of("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}").expect("a class");
        let (_show, news) = shown(nobody, copies.path());
        assert_eq!(news.iter().collect::<Vec<_>>(), [News::Refused]);
        assert_eq!(left(), 0);
        return;
    };
    // The first start of a handler may take a computer that is busy longer than the app waits.
    let (show, news) = (0..3)
        .find_map(|_| {
            let begun = Instant::now();
            let (show, news) = shown(handler.clone(), copies.path());
            let first = picture(&news, has_title).ok()?;
            let took = begun.elapsed();
            log(&format!("the first page after {took:?}:\n{first}"));
            Some((show, news))
        })
        .expect("a first page");

    show.order(Order::Turn(Turn::Pages(1)));
    let second = picture(&news, |sketch| sketch.contains('#') && !has_title(sketch));
    let second = second.expect("it goes on");
    log(&format!("the second:\n{second}"));
    show.order(Order::Turn(Turn::End));
    let last = picture(&news, |sketch| *sketch != second);
    log(&format!("the end:\n{}", last.expect("it goes on")));
    show.order(Order::Turn(Turn::Start));
    picture(&news, has_title).expect("it goes on");

    show.order(Order::Size(Size::of(300, 400)));
    let small = picture(&news, |sketch| {
        sketch.lines().next().is_some_and(|row| row.len() == 29)
    });
    log(&format!("smaller:\n{}", small.expect("it goes on")));

    drop(show);
    let begun = Instant::now();
    // The last who could tell something of it goes.
    while news.recv().is_ok() {}
    log(&format!("it ended after {:?}", begun.elapsed()));
    assert!(begun.elapsed() < Duration::from_secs(12), "by itself");
    let begun = Instant::now();
    while left() > 0 && begun.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(left(), 0, "no copy stays");
}

/// One that is no document of the handler's, or whose handler is not there.
#[test]
fn what_nobody_can_show_fails() {
    read_with(app());
    let copies = tempfile::tempdir().expect("a folder");
    let nobody = Handler::of("{00000000-0000-0000-0000-0000000000AB}").expect("a class");
    let (_show, news) = shown(nobody, copies.path());
    assert_eq!(news.recv_timeout(LATEST), Ok(News::Refused));
}
