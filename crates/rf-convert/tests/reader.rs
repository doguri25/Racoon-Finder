//! Documents read by a program of its own, as the app has it done: this test is that program too.
//!
//! It has its own `main` (`harness = false`), for that one begins as the app does. It says what it did as
//! libtest would, takes a part of a test's name, and has no ignored tests.

#![expect(
    clippy::print_stdout,
    reason = "a test of its own: it tells what it did, as libtest would"
)]

#[path = "small/files.rs"]
mod files;

use std::ffi::OsString;
use std::fs;
use std::panic::catch_unwind;
use std::process::{Command, ExitCode};

use rf_convert::{DocumentText, NoText, Place, TextKind, TextReader};
use rf_vfs::CancelToken;

/// Says to this program that it is the one that [`without_a_place`] starts.
const INNER: &str = "--without-a-place";

type Test = (&'static str, fn());

const TESTS: [Test; 4] = [
    ("each_kind_is_read", each_kind),
    ("what_cannot_be_read_does_not_end_it", not_read),
    ("a_document_that_is_stopped_is_left", stopped),
    ("nothing_is_written_to_the_disk", without_a_place),
];

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = rf_preview::apart::begin(&args).or_else(|| rf_convert::begin(&args)) {
        return code;
    }
    if args.first().is_some_and(|first| first == INNER) {
        each_kind();
        return ExitCode::SUCCESS;
    }
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if args.iter().any(|arg| arg == "--list" || arg == "--ignored") {
        return ExitCode::SUCCESS;
    }
    let (mut passed, mut failed) = (0, 0);
    for (name, test) in TESTS {
        // What follows an option, as `--test-threads 4`, is no name.
        let mut names = args
            .iter()
            .filter(|arg| !arg.starts_with('-') && arg.parse::<u32>().is_err());
        let is_wanted = names.clone().next().is_none() || names.any(|part| name.contains(part));
        if !is_wanted {
            continue;
        }
        let is_well = catch_unwind(test).is_ok();
        println!("test {name} ... {}", if is_well { "ok" } else { "FAILED" });
        if is_well {
            passed += 1;
        } else {
            failed += 1;
        }
    }
    println!("\ntest result: {passed} passed; {failed} failed");
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn read(reader: &mut TextReader, bytes: Vec<u8>, kind: TextKind) -> Result<DocumentText, NoText> {
    reader.read(bytes, kind, true, 1000, &CancelToken::new())
}

fn each_kind() {
    let mut reader = TextReader::new();
    let first = |text: Result<DocumentText, NoText>| {
        let piece = text.expect("text").pieces.swap_remove(0);
        (piece.place, piece.text)
    };
    for (bytes, kind, place) in [
        (
            files::hwp(&["안녕"], None),
            TextKind::Hangul,
            Place::Page(1),
        ),
        (files::hwpx(&["안녕"]), TextKind::Hangul, Place::Page(1)),
        (files::docx("안녕"), TextKind::Word, Place::Body),
        (files::pptx("안녕"), TextKind::Slides, Place::Slide(1)),
        ("안녕".into(), TextKind::Plain, Place::Body),
    ] {
        let text = read(&mut reader, bytes, kind);
        assert_eq!(first(text), (place, "안녕".to_owned()), "{kind:?}");
    }
    let text = read(&mut reader, files::xlsx("12"), TextKind::Sheet);
    assert_eq!(first(text), (Place::Sheet("A".to_owned()), "12".to_owned()));
    let locked = include_bytes!("../../rf-preview/tests/pdf/owner.pdf").to_vec();
    assert_eq!(
        first(read(&mut reader, locked, TextKind::Pdf)).0,
        Place::Page(1)
    );
}

fn not_read() {
    let mut reader = TextReader::new();
    let locked = files::hwp(&["비밀"], Some("열려라"));
    let whole = files::docx("안녕");
    let cut = whole[..whole.len() / 2].to_vec();
    for (bytes, why) in [
        (locked, NoText::Password),
        (b"rubbish".to_vec(), NoText::Kind),
        (cut, NoText::Damaged),
    ] {
        assert_eq!(read(&mut reader, bytes, TextKind::Word), Err(why));
    }
    let text = read(&mut reader, whole, TextKind::Word).expect("text");
    assert_eq!(text.pieces[0].text, "안녕");
}

fn stopped() {
    let mut reader = TextReader::new();
    let cancel = CancelToken::new();
    cancel.cancel();
    let text = reader.read(files::docx("안녕"), TextKind::Word, true, 1000, &cancel);
    assert_eq!(text, Err(NoText::Stopped));
    let text = read(&mut reader, files::docx("안녕"), TextKind::Word);
    assert!(text.is_ok());
}

/// Reads each kind once more in a folder with nothing in it, and where no file can be made that is to
/// stand somewhere for a while.
fn without_a_place() {
    let folder = tempfile::tempdir().expect("a folder");
    let nowhere = folder.path().join("nowhere");
    let own = std::env::current_exe().expect("this program");
    let mut inner = Command::new(own);
    inner.arg(INNER).current_dir(folder.path());
    for name in ["TMPDIR", "TMP", "TEMP"] {
        inner.env(name, &nowhere);
    }
    assert!(inner.status().expect("it ran").success());
    let left = fs::read_dir(folder.path()).expect("a folder").count();
    assert_eq!(left, 0);
}
