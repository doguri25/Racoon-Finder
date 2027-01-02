//! How long the window is kept by what is done to the labels of 100,000 items, and how long a worker is at
//! it. These measure, and decide nothing: see `stickers/tests/measure.rs`, which says how they are run.

use std::cell::Cell;

use super::*;
use crate::stickers::tests::measure::{SHAPES, Times, folder_of, name_of, very_many_on};

type Sent = Mutex<Vec<(Instant, Posted)>>;

/// What the workers handed over, as the window took it.
struct Taken {
    /// How long the longest piece kept the window.
    longest: Duration,
    /// When the last one was handed over.
    last: Option<Instant>,
}

/// Does what the workers hand over until `is_done`.
fn take_all(c: &Controller, sent: &Sent, is_done: impl Fn() -> bool) -> Taken {
    let (mut longest, mut last) = (Duration::ZERO, None);
    let asked = Instant::now();
    while !is_done() {
        assert!(asked.elapsed() < WAIT, "nothing more comes");
        let works = std::mem::take(&mut *sent.lock().expect("no test panicked"));
        for (when, work) in works {
            let since = Instant::now();
            work(c);
            longest = longest.max(since.elapsed());
            last = Some(when);
        }
        std::thread::yield_now();
    }
    Taken { longest, last }
}

/// Each of `all` on a thread of its own, since a thread has one platform for its windows.
fn each<T: Send + 'static>(all: impl IntoIterator<Item = T>, measure: fn(T)) {
    for one in all {
        let thread = std::thread::spawn(move || measure(one));
        thread.join().expect("it measures");
    }
}

/// All rows of a folder get a label, which one undo takes off again.
#[test]
#[ignore = "measures, and decides nothing"]
fn very_many_rows_are_labelled() {
    each([10_000, 100_000], rows_are_labelled);
}

/// Labels go with a job that moved all 100,000 items, and with one that has nothing to do with them.
#[test]
#[ignore = "measures, and decides nothing"]
fn a_job_with_very_many_items_is_followed() {
    each(SHAPES, a_job_is_followed);
}

fn rows_are_labelled(many: usize) {
    static SENT: Sent = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let names: Vec<String> = (0..many).map(name_of).collect();
    // A worker looks at each of them afterwards.
    for name in &names {
        std::fs::write(dir.path().join(name), "").expect("a file");
    }
    let bench = bench_with(&dir, &names);
    let c = bench.controller();
    c.stickers.back.set(|_, work| {
        let mut sent = SENT.lock().expect("no test panicked");
        sent.push((Instant::now(), work));
    });
    c.update(|state| {
        let (all, paging) = (Command::SelectAll, Paging { line: 1, page: 10 });
        let effects = state.key(all, Mods::NONE, paging, Instant::now());
        effects.unwrap_or_default()
    });
    let [mut all, mut ask_for, mut longest] = [(); 3].map(|()| Times::default());
    let [mut undone, mut undo, mut longest_undo] = [(); 3].map(|()| Times::default());
    for _ in 0..9 {
        let since = Instant::now();
        ask_for.of(|| ask(c, StickerAsk::Label(Some(Label::Red))));
        longest.add(take_all(c, &SENT, || count(c, Label::Red) == many).longest);
        all.add(since.elapsed());
        let since = Instant::now();
        undo.of(|| c.update(AppState::undo));
        longest_undo.add(take_all(c, &SENT, || count(c, Label::Red) == 0).longest);
        undone.add(since.elapsed());
    }
    println!("--- {many} rows, all chosen");
    ask_for.tell("window: a label is asked for");
    longest.tell("window: what the worker made is taken");
    all.tell("from the key to the label");
    undo.tell("window: an undo is asked for");
    longest_undo.tell("window: what the worker made is taken");
    undone.tell("from the key to the end of the undo");
    bench.finish();
}

fn a_job_is_followed((folders, each): (usize, usize)) {
    static SENT: Sent = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers.back.set(|_, work| {
        let mut sent = SENT.lock().expect("no test panicked");
        sent.push((Instant::now(), work));
    });
    let below = dir.path().strip_prefix(std::env::temp_dir());
    let below = below.expect("in there").to_str().expect("a plain name");
    let (here, there) = (format!("{below}/home"), format!("{below}/away"));
    let disks = c
        .loader
        .disks_at(vec![at(below)], &Snapshot(Arc::default()), WAIT);
    let known = very_many_on(disks.first().expect("its disk"), &here, folders, each);
    c.stickers.change(move |all| *all = known);
    c.share_stickers();
    // Nothing is moved in truth: a worker that looks finds a file at either place.
    for (top, number) in [&here, &there]
        .into_iter()
        .flat_map(|top| (0..folders).map(move |number| (top, number)))
    {
        let folder = at(&folder_of(top, number));
        let folder = folder.as_local().expect("a local path");
        std::fs::create_dir_all(folder).expect("a folder");
        for item in 0..each {
            std::fs::write(folder.join(name_of(item)), "").expect("a file");
        }
    }
    let report = |from: &str, to: &str| {
        let moves = (0..folders).flat_map(|number| {
            let (from, to) = (folder_of(from, number), folder_of(to, number));
            let names = (0..each).map(name_of);
            names.map(move |name| (at(&format!("{from}/{name}")), at(&format!("{to}/{name}"))))
        });
        moved(moves)
    };
    // There, and back again.
    let reports = [report(&here, &there), report(&there, &here)];
    let [mut heard, mut worker, mut taken, mut looks, mut other] =
        [(); 5].map(|()| Times::default());
    for round in 0..8 {
        let report = Arc::clone(&reports[round % 2]);
        let since = Instant::now();
        heard.of(|| c.labels_follow(report, later()));
        let turned = take_all(c, &SENT, || c.stickers.turns.borrow().is_empty());
        taken.add(turned.longest);
        worker.add(turned.last.expect("a worker did it") - since);
        // Then another one looks at each of them, and tells it bit by bit.
        let quiet = Duration::from_millis(500);
        let heard = Cell::new(Instant::now());
        looks.add(
            take_all(c, &SENT, || {
                if !SENT.lock().expect("no test panicked").is_empty() {
                    heard.set(Instant::now());
                }
                heard.get().elapsed() > quiet
            })
            .longest,
        );

        let (from, to) = (format!("other/{round}.txt"), format!("other/{round} b.txt"));
        let report = a_move(&from, &to);
        other.of(|| c.labels_follow(report, later()));
    }
    assert_eq!(c.stickers.all().used().items(), folders * each);
    println!("--- {folders} folders with {each} items, all moved");
    heard.tell("window: the job is heard of");
    worker.tell("worker: the labels go along");
    taken.tell("window: what it made is taken");
    looks.tell("window: what was seen of 2,000 of them is taken, at most");
    other.tell("window: a file without a label is renamed");
    bench.finish();
}
