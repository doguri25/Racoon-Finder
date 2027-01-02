#![allow(clippy::print_stdout, reason = "command-line example")]
//! Prints the drives, and again each time that disks came or went: to try it with a stick, a card, a disc, a
//! share and a locked disk, on a computer that has them. It runs until it is stopped (Ctrl+C).

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use rf_platform::comings::listen;
use rf_platform::{Found, ListedRoot, Look};

/// A disk is told several times as it comes: what comes this close is one.
const TOGETHER: Duration = Duration::from_millis(200);
/// How long the drives are waited for that do not answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// Why the drives are to be printed again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum News {
    Disks,
    Answer,
}

fn main() {
    let (tell, told) = mpsc::channel();
    let changes = tell.clone();
    // It is there until the loop is over.
    let on_change = move || {
        let _ = changes.send(News::Disks);
    };
    let _listening = match listen(on_change) {
        Ok(listening) => listening,
        Err(error) => {
            println!("nobody listens: {error}");
            return;
        }
    };
    let prints = std::thread::spawn(move || print_drives(&tell, &told));
    run();
    let _ = prints.join();
}

fn print_drives(tell: &Sender<News>, told: &Receiver<News>) {
    let start = Instant::now();
    let begin = || {
        let answers = tell.clone();
        let look = Look::begin(move || {
            let _ = answers.send(News::Answer);
        });
        look.wait(PATIENCE);
        look
    };
    let mut look = begin();
    let mut shown = look.found();
    print(&shown);
    while let Ok(first) = told.recv() {
        let mut changes = usize::from(first == News::Disks);
        while let Ok(next) = told.recv_timeout(TOGETHER) {
            changes += usize::from(next == News::Disks);
        }
        if changes > 0 {
            look = begin();
        }
        let found = look.found();
        if changes > 0 || found != shown {
            let passed = start.elapsed().as_secs_f32();
            println!("after {passed:.1} s, with {changes} changes told:");
            print(&found);
            shown = found;
        }
    }
}

fn print(found: &Found) {
    for drive in &found.roots {
        let space = drive.space.map_or(0, |space| space.total >> 20);
        println!("  {} ({space} MB)", drive.root.path);
    }
    let others = |what: &str, drives: &[ListedRoot]| {
        for drive in drives {
            println!("  {} {what}", drive.path);
        }
    };
    others("cannot be read", &found.unreadable);
    others("does not answer", &found.silent);
}

/// macOS tells of disks on the main thread, in the loop of an app.
#[cfg(target_os = "macos")]
fn run() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if let Some(main) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main).run();
    }
}

#[cfg(not(target_os = "macos"))]
fn run() {}
