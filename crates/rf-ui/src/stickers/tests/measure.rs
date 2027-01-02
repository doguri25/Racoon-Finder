//! How long the labels and tags of very many items take, and how much memory. These measure, and decide
//! nothing: docs/perf has what they gave. One at a time, since each wants the machine for itself:
//! `cargo test --release -p rf-ui --lib -- measure --ignored --nocapture --test-threads 1`.

use std::process::Command;
use std::time::Instant;

use rf_core::FileId;

use super::file::{FILE, load};
use super::*;
use crate::search::{SearchLabel, Sought};
use crate::stickers::disks::DiskSeen;
use crate::stickers::meet::Met;
use crate::stickers::sought::Most;

/// How long the same thing took each time.
#[derive(Default)]
pub(crate) struct Times(Vec<Duration>);

impl Times {
    pub(crate) fn of<R>(&mut self, does: impl FnOnce() -> R) -> R {
        let since = Instant::now();
        let gave = does();
        self.0.push(since.elapsed());
        gave
    }

    pub(crate) fn add(&mut self, time: Duration) {
        self.0.push(time);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Says what is called `what`: the one in the middle, the shortest and the longest.
    pub(crate) fn tell(mut self, what: &str) {
        self.0.sort();
        let of = |at: usize| self.0[at].as_secs_f64() * 1_000.0;
        let last = self.0.len() - 1;
        println!(
            "{what}: {:.2} ms ({:.2} to {:.2}, {} times)",
            of(last / 2),
            of(0),
            of(last),
            last + 1
        );
    }
}

/// How many items have a label, and the folders they are in.
pub(crate) const SHAPES: [(usize, usize); 3] = [(10_000, 10), (100_000, 1), (1, 100_000)];

/// The folder `number` of those, below `top`.
pub(crate) fn folder_of(top: &str, number: usize) -> String {
    format!("{top}/프로젝트 {:02}/자료 {number}", number % 40)
}

pub(crate) fn name_of(number: usize) -> String {
    format!("2026학년도 보고서 {number:06}.hwp")
}

/// Labels and tags for `each` items in every one of `folders` folders below `top`. All were looked at.
pub(crate) fn very_many(top: &str, folders: usize, each: usize) -> Stickers {
    let disk = DiskSeen::new(Some("one".to_owned()), at(""), true);
    very_many_on(&disk, top, folders, each)
}

/// [`very_many`] that are on `disk`.
pub(crate) fn very_many_on(disk: &DiskSeen, top: &str, folders: usize, each: usize) -> Stickers {
    let mut all = Stickers::default();
    all.disk_seen(disk);
    for number in 0..folders {
        let folder = folder_of(top, number);
        let names: Vec<String> = (0..each).map(name_of).collect();
        for (at, label) in Label::ALL.into_iter().enumerate() {
            let of = (number + at) % 7;
            let names = names.iter().skip(of).step_by(7).map(String::as_str);
            let names: Vec<&str> = names.collect();
            if !names.is_empty() {
                let change = Change {
                    label: LabelChange::Give(label),
                    add: vec![tag("2026학년도"), tag("보고서")],
                    drop: Vec::new(),
                };
                all.change(&items(&folder, &names), &change);
            }
        }
        let met = names.iter().enumerate().map(|(item, name)| Met::Renewed {
            path: at(&format!("{folder}/{name}")),
            proof: proof(number * each + item),
            as_of: None,
        });
        all.meet_them(met.collect());
    }
    assert_eq!(all.used().items(), folders * each);
    all
}

pub(crate) fn proof(number: usize) -> Proof {
    Proof {
        file: Some(FileId(number as u128 + 0x0010_0000)),
        made: Some(UNIX_EPOCH + Duration::from_nanos(1_767_139_200_123_456_700 + number as u64)),
    }
}

/// Set for [`reads_it_alone`]: the folder it reads from.
const READS_FROM: &str = "RF_UI_TEST_READS_FROM";

#[test]
#[ignore = "measures, and decides nothing"]
fn the_file_of_very_many() {
    for (folders, each) in SHAPES {
        let all = very_many("home", folders, each);
        let dir = tempfile::tempdir().expect("a temp dir");
        let dir = dir.path();
        let [mut writes, mut reads, mut clones] = [(); 3].map(|()| Times::default());
        for _ in 0..9 {
            writes.of(|| FILE.write(dir, &to_text(&all)).expect("written"));
            let loaded = reads.of(|| load(dir));
            assert_eq!(loaded.stickers.used(), all.used());
            clones.of(|| drop(all.clone()));
        }
        let size = std::fs::metadata(FILE.path(dir)).expect("a file").len();
        println!("--- {folders} folders with {each} items, {size} bytes");
        reads.tell("read");
        writes.tell("write");
        clones.tell("a copy of it");
        let alone = Command::new(std::env::current_exe().expect("this program"))
            .args([
                "stickers::tests::measure::reads_it_alone",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(READS_FROM, dir)
            .status();
        assert!(alone.expect("it starts").success());
    }
}

/// Run by [`the_file_of_very_many`], in a process that did nothing before.
#[test]
#[ignore = "run by the_file_of_very_many"]
fn reads_it_alone() {
    let Some(dir) = std::env::var_os(READS_FROM) else {
        return;
    };
    let before = memory();
    let loaded = load(Path::new(&dir));
    let after = memory();
    println!("memory: {} KB", after.saturating_sub(before));
    drop(loaded);
}

/// The memory of this process in KB, where the system says it in a file.
fn memory() -> usize {
    let said = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = said.lines().find_map(|line| line.strip_prefix("VmRSS:"));
    let number = line.and_then(|line| line.trim().split(' ').next()?.parse().ok());
    number.unwrap_or(0)
}

/// What the thread of the windows does of what workers found out, with labels for 100,000 items.
#[test]
#[ignore = "measures, and decides nothing"]
fn what_is_found_out_about_very_many() {
    for (folders, each) in SHAPES {
        println!("--- {folders} folders with {each} items");
        let all = very_many("home", folders, each);
        let [mut met, mut seen, mut since] = [(); 3].map(|()| Times::default());
        for round in 0..9 {
            let mut now = all.clone();
            let some = (0..2_000).map(|number| {
                let number = (number + round * 2_000) % (folders * each);
                let (folder, item) = (number / each, number % each);
                Met::Renewed {
                    path: at(&format!("{}/{}", folder_of("home", folder), name_of(item))),
                    proof: proof(number + 7),
                    as_of: None,
                }
            });
            let some: Vec<Met> = some.collect();
            met.of(|| now.meet_them(some));
            let disk = DiskSeen::new(Some("one".to_owned()), at(""), true);
            seen.of(|| now.disk_seen(&disk));

            // 900 of them have no label any more, which a list of what was found by it has to follow.
            let off = (0..900).map(|number| {
                let number = number * (folders * each / 900);
                let (folder, item) = (number / each, number % each);
                items(&folder_of("home", folder), &[&name_of(item)])
            });
            let off: Vec<Targets> = off.flatten().collect();
            let change = Change {
                label: LabelChange::TakeOff,
                ..Change::default()
            };
            now.change(&off, &change);
            let sought = Sought {
                label: SearchLabel::Some,
                tags: Vec::new(),
            };
            // As the list asks; beyond that it is searched again.
            let most = Most {
                items: 10_000,
                others: 1_000,
            };
            let others = since.of(|| now.sought_since(&all, &at("home"), &sought, most));
            assert!(others.is_none_or(|others| others.len() == 900));
        }
        met.tell("2,000 looks of a worker are taken in");
        seen.tell("a disk is seen once more");
        since.tell("900 items without their label are found");
    }
}
