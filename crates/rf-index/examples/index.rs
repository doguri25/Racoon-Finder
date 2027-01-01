//! Walks the drives of this computer as the app does, and says how long that takes, how many names there
//! are, and how much memory they need. It says no name.
//!
//! `cargo run --release -p rf-index --example index -- [--system] [--shelf FOLDER] [FOLDER]...`
//!
//! With folders it walks those instead of the drives, each as a disk of its own. With a shelf it writes the
//! snapshots there at the end, starts again from them, and deletes them.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "command-line example"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{env, fs, process};

use rf_index::{
    AnyOf, Ask, Disk, Doing, Ending, Index, Keeper, LeaveOut, Order, Part, Place, PlaceState,
    Places, Setup, SystemClock, folded, places_of_this_pc,
};
use rf_vfs::CancelToken;

/// What was asked for.
#[derive(Default)]
struct Wish {
    system_too: bool,
    shelf: Option<PathBuf>,
    folders: Vec<PathBuf>,
}

fn main() {
    let Some(wish) = wish() else {
        eprintln!("index [--system] [--shelf FOLDER] [FOLDER]...");
        process::exit(2);
    };
    let before = memory("VmRSS:");
    let (keeper, changed) = start(&wish);
    let began = Instant::now();
    until_walked(&keeper, &changed);
    let took = began.elapsed();

    let (states, others) = keeper.state();
    for (number, state) in (1..).zip(&states) {
        let (items, closed) = (state.items, state.closed);
        println!("place {number}: {items} items, {closed} folders that could not be read");
    }
    let items: usize = states.iter().map(|state| state.items).sum();
    println!("{} drives are not searched", others.len());
    let silent = states.iter().filter(|state| is_silent(state)).count();
    println!("{silent} drives do not say what they are");
    println!("{items} items in {:.1} s", took.as_secs_f64());
    let index = keeper.index();
    println!("memory: {} MB for the names", index.bytes() >> 20);
    if let (Some(before), Some(now)) = (before, memory("VmRSS:")) {
        let more = now.saturating_sub(before) >> 20;
        println!("memory: {more} MB more in the whole process");
    }
    if let Some(most) = memory("VmHWM:") {
        println!("memory: {} MB at most until now", most >> 20);
    }
    for word in ["a", "report", "no such name"] {
        search(&index, word);
    }
    drop(index);

    let Some(shelf) = &wish.shelf else {
        return;
    };
    let began = Instant::now();
    let is_saved = keeper.end(Ending::Save, Duration::from_mins(10));
    let size = size_of_all(shelf) >> 20;
    let took = began.elapsed().as_secs_f64();
    println!("ended in {took:.2} s: {size} MB on the disk ({is_saved})");
    drop(keeper);
    let began = Instant::now();
    let (keeper, _changed) = start(&wish);
    while keeper.index().bytes() == 0 || keeper.state().0.iter().all(|state| state.items == 0) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let took = began.elapsed().as_secs_f64();
    println!("there again after {took:.2} s");
    let began = Instant::now();
    let is_gone = keeper.end(Ending::Forget, Duration::from_mins(1));
    let took = began.elapsed().as_secs_f64();
    println!("deleted in {took:.2} s ({is_gone})");
}

fn wish() -> Option<Wish> {
    let mut wish = Wish::default();
    let mut told = env::args_os().skip(1);
    while let Some(word) = told.next() {
        if word == "--system" {
            wish.system_too = true;
        } else if word == "--shelf" {
            wish.shelf = Some(told.next()?.into());
        } else if word.to_string_lossy().starts_with("--") {
            return None;
        } else {
            wish.folders.push(fs::canonicalize(word).ok()?);
        }
    }
    Some(wish)
}

/// Starts a keeper, and gives what is told whenever its state is another.
fn start(wish: &Wish) -> (Keeper, Receiver<()>) {
    let (tell, changed) = mpsc::channel();
    let keeper = Keeper::start(Setup {
        system_too: wish.system_too,
        recent: wish.folders.clone(),
        left_out: Vec::new(),
        places: if wish.folders.is_empty() {
            places_of_this_pc
        } else {
            these
        },
        ground: Arc::new(Disk),
        sentry: Arc::new(Disk),
        clock: Arc::new(SystemClock::default()),
        shelf: wish.shelf.clone(),
        wait: Duration::ZERO,
        by_hand: true,
        changed: Box::new(move || {
            // Nobody listens any more at the end.
            let _ = tell.send(());
        }),
    });
    (keeper, changed)
}

/// The folders that were given, as places.
fn these(_system_too: bool, folders: &[PathBuf]) -> Places {
    let place = |folder: &PathBuf| Place {
        root: folder.clone(),
        shown: folder.display().to_string(),
        volume: String::new(),
        disk: None,
        slow: false,
        first: Vec::new(),
        leave_out: LeaveOut::default(),
    };
    Places {
        searched: folders.iter().map(place).collect(),
        ..Places::default()
    }
}

fn until_walked(keeper: &Keeper, changed: &Receiver<()>) {
    let is_walked = || {
        let states = keeper.state().0;
        let is_done = |state: &PlaceState| state.doing == Doing::Following || is_silent(state);
        !states.is_empty() && states.iter().all(is_done)
    };
    while !is_walked() && changed.recv().is_ok() {}
}

/// Whether nothing is known of it: what has answered before is waited for.
fn is_silent(state: &PlaceState) -> bool {
    state.doing == Doing::Silent && state.items == 0
}

fn search(index: &Index, word: &str) {
    let has = AnyOf {
        parts: vec![Part::Has(folded(word))],
        not: false,
    };
    let ask = Ask {
        all: vec![has],
        hidden: true,
        ..Ask::default()
    };
    let began = Instant::now();
    let found = index.search(&ask, Order::Best, 1_000, &CancelToken::new());
    let took = began.elapsed().as_secs_f64() * 1_000.0;
    let total = found.map_or(0, |found| found.total);
    println!("searched in {took:.1} ms: {total} found");
}

fn size_of_all(shelf: &Path) -> u64 {
    let entries = fs::read_dir(shelf).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}

/// The memory of this process in bytes, as Linux calls it: what is in use, or was at most. `None` where
/// only the system's own tools tell it.
fn memory(what: &str) -> Option<u64> {
    let told = fs::read_to_string("/proc/self/status").ok()?;
    let line = told.lines().find_map(|line| line.strip_prefix(what))?;
    let kilobytes: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kilobytes << 10)
}
