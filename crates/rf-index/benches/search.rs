//! How long a search takes among a million names and three million, how long who asks may have to wait for
//! who writes, and what the names take. It fails where a limit is broken.
//!
//! The names are made here, always the same ones: folders in folders, with documents of a school in Korean
//! and English, pictures of a camera, and the many small files of programs. `cargo bench -p rf-index --bench
//! search` runs all.
#![allow(clippy::print_stdout, reason = "it is run on a command line")]

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rf_index::snapshot::{self, Header};
use rf_index::{AnyOf, Ask, Index, Item, ItemId, ItemKind, Order, Part, Store, StoreId, folded};
use rf_vfs::CancelToken;

const MILLION: usize = 1_000_000;
/// How many the app shows.
const SHOWN: usize = 1_000;

/// Numbers in no order, always the same ones.
struct Chance(u64);

impl Chance {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % end as u64).expect("below a usize")
    }

    fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

const WORDS: [&str; 24] = [
    "보고서",
    "회의록",
    "가정통신문",
    "수업 자료",
    "학급 운영",
    "평가 계획",
    "사진",
    "명단",
    "계획서",
    "안내문",
    "report",
    "minutes",
    "invoice",
    "summary",
    "draft",
    "notes",
    "budget",
    "Photo",
    "index",
    "config",
    "module",
    "test_case",
    "readme",
    "library",
];
const ENDINGS: [&str; 14] = [
    "hwp", "hwpx", "pdf", "docx", "xlsx", "jpg", "png", "txt", "js", "d.ts", "json", "py", "dll",
    "map",
];

fn name(chance: &mut Chance) -> String {
    let ending = chance.one(&ENDINGS);
    let number = chance.below(10_000);
    match chance.below(10) {
        0..3 => format!(
            "{} {} {number}.{ending}",
            2_015 + number % 12,
            chance.one(&WORDS)
        ),
        3..5 => format!("IMG_2026{number:04}_{:06}.jpg", chance.below(999_999)),
        5..8 => format!(
            "{}-{}{number}.{ending}",
            chance.one(&WORDS),
            chance.one(&WORDS)
        ),
        _ => format!("{:016x}.{ending}", chance.0),
    }
}

fn item(name: String, kind: ItemKind, chance: &mut Chance) -> Item {
    let day = |at: usize| Some(UNIX_EPOCH + Duration::from_secs(1_500_000_000 + at as u64 * 7_919));
    Item {
        name: OsString::from(name),
        kind,
        // One of a thousand is too large for the column.
        size: match chance.below(1_000) {
            0 => 5 << 30,
            size => size as u64 * 4_099,
        },
        modified: day(chance.below(40_000)),
        created: day(chance.below(40_000)),
        hidden: chance.below(50) == 0,
        away: false,
    }
}

/// A store of about `count` items, 40 in a folder.
fn store(count: usize) -> Store {
    let mut chance = Chance(0x9e37_79b9_7f4a_7c15);
    let mut store = Store::new(root());
    let mut folders = vec![store.root_id()];
    let mut next = 0;
    while store.len() < count {
        let folder = folders[next];
        next += 1;
        let items = (0..40).map(|at| {
            if at < 3 {
                let name = format!("{} {}", chance.one(&WORDS), chance.below(100_000));
                item(name, ItemKind::Folder, &mut chance)
            } else {
                item(name(&mut chance), ItemKind::File, &mut chance)
            }
        });
        let items = items.collect();
        folders.extend(store.set_folder(folder, items));
    }
    // As it is when it was read: without what the vectors keep for more.
    store.packed()
}

fn root() -> PathBuf {
    PathBuf::from(if cfg!(windows) { r"T:\home" } else { "/home" })
}

fn words(parts: &[Part]) -> Ask {
    Ask {
        all: parts
            .iter()
            .map(|part| AnyOf {
                parts: vec![part.clone()],
                not: false,
            })
            .collect(),
        ..Ask::default()
    }
}

fn has(text: &str) -> Part {
    Part::Has(folded(text))
}

/// What is measured, each against its limit.
#[derive(Default)]
struct Report {
    is_broken: bool,
}

impl Report {
    fn tell(&mut self, name: &str, value: f64, unit: &str, limit: Option<f64>, more: &str) {
        let verdict = match limit {
            Some(limit) if value > limit => {
                self.is_broken = true;
                format!("over the limit of {limit} {unit}")
            }
            Some(limit) => format!("limit {limit} {unit}"),
            None => String::new(),
        };
        println!("{name:<22} {value:>9.2} {unit}  {verdict}  {more}");
    }

    /// The middle one of 15 times that `ask` takes, and the longest.
    fn search(&mut self, name: &str, index: &Index, ask: &Ask, limit: Option<f64>) {
        let mut times = Vec::new();
        let mut total = 0;
        for _ in 0..15 {
            let start = Instant::now();
            let found = index
                .search(ask, Order::Best, SHOWN, &CancelToken::new())
                .expect("it was not cancelled");
            times.push(millis(start.elapsed()));
            total = found.total;
        }
        times.sort_by(f64::total_cmp);
        let more = format!("{total} found, the longest {:.2} ms", times[14]);
        self.tell(name, times[7], "ms", limit, &more);
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

#[expect(clippy::cast_precision_loss, reason = "a size to be shown")]
fn megabytes(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}

/// The longest that somebody waits for the store while `write` goes on.
fn longest_wait(index: &Index, id: StoreId, write: impl FnOnce()) -> Duration {
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let waits = scope.spawn(|| {
            let mut longest = Duration::ZERO;
            while !done.load(Ordering::Relaxed) {
                let start = Instant::now();
                index.read(id, |_| ()).expect("a store");
                longest = longest.max(start.elapsed());
            }
            longest
        });
        write();
        done.store(true, Ordering::Relaxed);
        waits.join().expect("no panic")
    })
}

fn many(count: usize, word: &str) -> Vec<Item> {
    let mut chance = Chance(7);
    (0..count)
        .map(|at| item(format!("{word} {at}.hwp"), ItemKind::File, &mut chance))
        .collect()
}

/// The longest that a folder of 100,000 items keeps others waiting when it is written, and that one with a
/// million does when it gets another name.
fn writes(report: &mut Report, index: &Index, id: StoreId) {
    let new = |name: &str| {
        let mut chance = Chance(1);
        let folder = item(name.to_owned(), ItemKind::Folder, &mut chance);
        index.change(id, |store| store.put(store.root_id(), folder))
    };
    let big: ItemId = new("big").flatten().expect("a folder");
    let set = |items| {
        index.set_folder(id, big, items).expect("a store");
    };
    // All of it new, then all of it other, then all gone. What else the computer does makes some waits
    // longer, but not those of every round: of the longest in each, the shortest is what the writing does.
    let rounds: Vec<Duration> = (0..5)
        .map(|_| {
            let items = [many(100_000, "One"), many(100_000, "Two"), Vec::new()];
            let waits = items.map(|items| longest_wait(index, id, || set(items)));
            waits.into_iter().max().unwrap_or_default()
        })
        .collect();
    let least = rounds.iter().min().map_or(0.0, |wait| millis(*wait));
    let most = rounds.iter().max().map_or(0.0, |wait| millis(*wait));
    let more = format!("in the worst of {} rounds {most:.2} ms", rounds.len());
    report.tell("index/longest_write", least, "ms", Some(20.0), &more);

    let longest = longest_wait(index, id, || set(many(MILLION, "Many")));
    report.tell(
        "index/longest_write_1m",
        millis(longest),
        "ms",
        Some(20.0),
        "",
    );
    let mut longest = Duration::ZERO;
    for at in 0..9 {
        let mut chance = Chance(at + 1);
        let new = item(format!("New {at}"), ItemKind::File, &mut chance);
        let start = Instant::now();
        index.change(id, |store| store.put(big, new));
        longest = longest.max(start.elapsed());
    }
    report.tell(
        "index/put_in_1m",
        millis(longest),
        "ms",
        None,
        "one more in that folder",
    );
    let mut folder = big;
    let mut longest = Duration::ZERO;
    for name in ["other", "big"] {
        let start = Instant::now();
        folder = index
            .change(id, |store| {
                store.rename(folder, store.root_id(), OsStr::new(name))
            })
            .flatten()
            .expect("a folder");
        longest = longest.max(start.elapsed());
    }
    report.tell(
        "index/rename_of_1m",
        millis(longest),
        "ms",
        None,
        "a folder with 1,000,000 items right in it",
    );
    let start = Instant::now();
    index.change(id, |store| store.remove(folder));
    report.tell(
        "index/remove_of_1m",
        millis(start.elapsed()),
        "ms",
        None,
        "",
    );
    let start = Instant::now();
    let packed = index.read(id, Store::packed).expect("a store");
    report.tell(
        "store/packed",
        millis(start.elapsed()),
        "ms",
        None,
        "with a million gone, while others may ask",
    );
    index.swap(id, packed);
}

/// How long a search goes on that is to stop, whenever that comes.
fn stops(report: &mut Report, index: &Index) {
    let mut longest = Duration::ZERO;
    for order in [Order::Best, Order::Path] {
        for after in (0..40).map(|at| Duration::from_millis(at * 5)) {
            let cancel = CancelToken::new();
            let asked = cancel.clone();
            let stopped = thread::scope(|scope| {
                let search = scope.spawn(move || {
                    index.search(&Ask::default(), order, SHOWN, &asked);
                    Instant::now()
                });
                thread::sleep(after);
                let start = Instant::now();
                cancel.cancel();
                let end = search.join().expect("no panic");
                end.saturating_duration_since(start)
            });
            longest = longest.max(stopped);
        }
    }
    report.tell(
        "search/3m_stop",
        millis(longest),
        "ms",
        None,
        "the longest that one goes on",
    );
}

fn snapshots(report: &mut Report, store: &Store) {
    let folder = tempfile::tempdir().expect("a folder");
    let file = snapshot::file_for(folder.path(), store.root());
    let header = Header {
        root: store.root().to_owned(),
        volume: "disk".into(),
        rules: 1,
        left_out: 0,
        checked: Some(SystemTime::now()),
        mark: None,
        closed: Vec::new(),
    };
    let start = Instant::now();
    let bytes = snapshot::write(store, &header, &file).expect("written");
    let more = format!(
        "{:.1} MB",
        megabytes(usize::try_from(bytes).expect("a size"))
    );
    report.tell(
        "snapshot/1m_write",
        millis(start.elapsed()),
        "ms",
        None,
        &more,
    );
    let mut times: Vec<f64> = (0..7)
        .map(|_| {
            let start = Instant::now();
            let (read, _) = snapshot::read(&file, "disk", 1).expect("a store");
            let time = millis(start.elapsed());
            assert_eq!(read.len(), store.len());
            time
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let more = format!("the longest {:.1} ms", times[6]);
    report.tell("snapshot/1m_read", times[3], "ms", Some(300.0), &more);
}

fn main() -> ExitCode {
    // `cargo test --benches` runs it too, and that is no time to measure.
    if !std::env::args().any(|arg| arg == "--bench") {
        return ExitCode::SUCCESS;
    }
    let mut report = Report::default();
    let million = store(MILLION);
    report.tell(
        "store/1m_bytes",
        megabytes(million.bytes()),
        "MB",
        Some(100.0),
        "",
    );
    snapshots(&mut report, &million);

    let index = Index::new();
    let id = index.add(million);
    let limit = Some(50.0);
    report.search("search/1m_report", &index, &words(&[has("보고서")]), limit);
    report.search("search/1m_a", &index, &words(&[has("a")]), limit);
    let path = words(&[Part::InPath(folded("보고서"))]);
    report.search("search/1m_path", &index, &path, limit);
    let all = Ask {
        hidden: true,
        ..words(&[has("a")])
    };
    // Without what is hidden is the harder one: it is found out for each folder.
    report.search(
        "search/1m_a_hidden",
        &index,
        &words(&[has("a"), has("hwp")]),
        limit,
    );
    report.search("search/1m_a_all", &index, &all, limit);
    report.search("search/1m_nothing", &index, &Ask::default(), None);
    let slash = words(&[Part::InPath(folded("보고서 1/회의록"))]);
    report.search("search/1m_slash", &index, &slash, limit);
    let like = words(&[Part::Like(["2026", "보고서", ".hwp"].map(folded).to_vec())]);
    report.search("search/1m_pattern", &index, &like, limit);
    // A list of paths that was copied and pasted: it finds nothing, but that has to be quick and take little.
    let pasted: Vec<Part> = (0..10_000)
        .map(|at| Part::InPath(folded(&format!("/home/보고서 {at}/notes {at}.txt"))))
        .collect();
    report.search("search/1m_pasted_paths", &index, &words(&pasted), limit);
    // The most of them that are looked for in the paths, each for every item.
    let most = Ask {
        all: vec![AnyOf {
            parts: pasted[..61].to_vec(),
            not: false,
        }],
        ..Ask::default()
    };
    report.search("search/1m_any_of_61", &index, &most, None);
    writes(&mut report, &index, id);
    index.clear();

    let three = store(3 * MILLION);
    report.tell("store/3m_bytes", megabytes(three.bytes()), "MB", None, "");
    let index = Index::new();
    index.add(three);
    report.search(
        "search/3m_worst",
        &index,
        &words(&[has("e"), has("a"), has("o")]),
        None,
    );
    stops(&mut report, &index);
    let start = Instant::now();
    let cancel = CancelToken::new();
    index.search(&Ask::default(), Order::Path, SHOWN, &cancel);
    let more = "everything, by the paths";
    report.tell(
        "search/3m_by_path",
        millis(start.elapsed()),
        "ms",
        None,
        more,
    );
    if report.is_broken {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
