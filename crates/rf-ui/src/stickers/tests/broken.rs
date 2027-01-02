//! `labels.jsonl` as no app wrote it: cut anywhere, with bytes that are others, with its lines in another
//! order, and left by an app that was stopped while it wrote. What is read of it was there before, on the disk
//! it was on, and what was not touched is read.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write as _};
use std::ops::Range;
use std::process::{Child, Command, Stdio};

use super::file::{FILE, Loaded, load, parse_bytes, text_to_save};
use super::*;

/// Numbers that look like any, the same in each run.
struct Numbers(u64);

impl Numbers {
    /// One below `end`.
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let mixed = mixed ^ (mixed >> 31);
        usize::try_from(mixed % end as u64).expect("a small number")
    }

    fn byte(&mut self) -> u8 {
        u8::try_from(self.below(256)).expect("a byte")
    }
}

/// The disks of [`lines`], each with the word that the names of all its items begin with: no few bytes make
/// one of another.
const DISKS: [(&str, &str); 3] = [("NTFS 1a2b", "first"), ("E", "second"), ("F", "third")];
const FOLDERS: usize = 5;

/// Where the disk `number` has its root, as the file writes it.
fn root_of(number: usize) -> String {
    match number {
        0 => root(),
        1 => other_root(),
        _ => {
            let path = std::env::temp_dir().join("third");
            json(path.to_str().expect("the path is text"))
        }
    }
}

/// The lines of a file, without the first and the last: three disks, whose folders are called the same, each
/// with something in the trash and a line of a later version.
fn lines() -> Vec<String> {
    let mut lines = Vec::new();
    for (number, (id, word)) in DISKS.iter().enumerate() {
        let (root, no) = (root_of(number), number + 1);
        lines.push(format!(
            "{{\"disk\":\"{id}\",\"root\":{root},\"no\":{no},\"ids\":true,\"later\":[1]}}"
        ));
        for folder in 0..FOLDERS {
            let items = (0..=folder % 3).map(|item| {
                let label = Label::ALL[(folder + item) % 7].key();
                format!(
                    "{{\"n\":\"{word} {folder}-{item} 보고서.hwp\",\"l\":\"{label}\",\
                     \"t\":[\"여행\",\"급함 {item}\"],\"f\":\"0a1b\",\"c\":1767139200123456789}}"
                )
            });
            let items: Vec<String> = items.collect();
            let items = items.join(",");
            lines.push(format!(
                "{{\"in\":\"자료 {folder}\",\"on\":{no},\"items\":[{items}]}}"
            ));
        }
        lines.push(format!(
            "{{\"trash\":{{\"in\":\"자료 0\",\"n\":\"{word} 옛것\",\"d\":true,\"at\":1767139200,\
             \"items\":[{{\"n\":\"\",\"l\":\"red\"}},{{\"n\":\"안\",\"t\":[\"여행\"]}}]}},\"on\":{no}}}"
        ));
        lines.push("{\"what a later version has\":{\"a\":1}}".to_owned());
    }
    lines
}

/// Where an item is, by its disk, its folder and its name. One in the trash has the way from there as well.
type Place = (String, String, String);

/// All that `stickers` know, by where it is.
fn known(stickers: &Stickers) -> BTreeMap<Place, Sticker> {
    let mut all = BTreeMap::new();
    for disk in &stickers.disks {
        let id = format!("{:?} {}", disk.id, disk.root_key);
        for (_, folder) in disk.folders.iter() {
            let way = folder.way.to_string_lossy().into_owned();
            for (name, item) in &folder.items {
                let name = name.to_string_lossy().into_owned();
                let place = (id.clone(), way.clone(), name);
                assert_eq!(all.insert(place, item.sticker.clone()), None);
            }
        }
        for trashed in &disk.trashed {
            let way = format!("trash {}", trashed.way.to_string_lossy());
            for (below, item) in &trashed.items {
                let name = Path::new(&trashed.name).join(below);
                let name = name.to_string_lossy().into_owned();
                all.insert((id.clone(), way.clone(), name), item.sticker.clone());
            }
        }
    }
    all
}

/// What is known of `read`, and whether it is told to be damaged; `None` for a file of a later version.
fn read(read: Read) -> Option<(BTreeMap<Place, Sticker>, bool)> {
    match read {
        Read::Whole(stickers) => Some((known(&stickers), false)),
        Read::Damaged { stickers, .. } => Some((known(&stickers), true)),
        Read::Newer => None,
    }
}

/// Where each line of `bytes` is, with its end.
fn spans(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut from = 0;
    let each = bytes.split_inclusive(|byte| *byte == b'\n').map(|line| {
        let span = from..from + line.len();
        from = span.end;
        span
    });
    each.collect()
}

/// What each of the `lines` of [`lines`] says, by where it is, when the disk above it can be read.
fn said(lines: &[String]) -> Vec<BTreeMap<Place, Sticker>> {
    let mut disk = String::new();
    let each = lines.iter().map(|line| {
        if line.contains("\"root\"") {
            disk.clone_from(line);
            return BTreeMap::new();
        }
        known(&whole(&file(&[disk.clone(), line.clone()])))
    });
    each.collect()
}

#[test]
fn cut_anywhere_the_lines_before_are_read() {
    let lines = lines();
    let text = file(&lines);
    let (said, spans) = (said(&lines), spans(text.as_bytes()));
    let all = known(&whole(&text));
    assert_eq!(all.len(), 3 * (9 + 2));
    for cut in (0..text.trim_end().len()).step_by(3) {
        let (left, damaged) = read(parse_bytes(&text.as_bytes()[..cut])).expect("of this version");
        assert!(damaged, "cut at {cut}");
        assert!(
            left.iter()
                .all(|(place, what)| all.get(place) == Some(what))
        );
        let before = spans[1..].iter().zip(&said);
        let before = before.filter(|(span, _)| span.end <= cut);
        let mut must = before.flat_map(|(_, said)| said);
        assert!(
            must.all(|(place, what)| left.get(place) == Some(what)),
            "{cut}"
        );
    }
}

#[test]
fn bytes_that_are_others_cost_their_lines() {
    let lines = lines();
    let text = file(&lines);
    let (said, spans) = (said(&lines), spans(text.as_bytes()));
    // The word of each disk, and the disk that it is.
    let places = known(&whole(&text)).into_keys();
    let word = |name: &str| DISKS.iter().position(|(_, word)| name.starts_with(word));
    let own: BTreeMap<usize, String> = places
        .filter_map(|(disk, _, name)| Some((word(&name)?, disk)))
        .collect();
    assert_eq!(own.len(), DISKS.len());
    let mut numbers = Numbers(7);
    for round in 0..2_000 {
        let mut bytes = text.clone().into_bytes();
        // One byte, a few, or as many as several lines have: any, or all the same.
        let long = [1, 1, 4, 40, 600][numbers.below(5)];
        let from = numbers.below(bytes.len() - long);
        let same = [None, Some(0), Some(0xff), Some(b'\n')][numbers.below(4)];
        for byte in &mut bytes[from..from + long] {
            *byte = same.unwrap_or_else(|| numbers.byte());
        }
        let bad = format!("round {round}: {long} bytes from {from}, {same:?}");
        let Some((left, _)) = read(parse_bytes(&bytes)) else {
            assert!(from < spans[0].end, "{bad}");
            continue;
        };
        // No item is on a disk that was there and is not its own, nor where the line of its own became empty
        // lines, which leave no trace.
        for (disk, _, name) in left.keys() {
            let on = own.iter().find(|(_, one)| *one == disk);
            if let (Some(word), Some((on, _))) = (word(name), on) {
                assert_eq!(*on, word, "{bad}: {name}");
            }
        }
        // What is above it is there, and so is what is below the next disk. A line that lost its end has the
        // next one in it.
        let first = spans.partition_point(|span| span.end <= from);
        let after = spans.partition_point(|span| span.end <= from + long) + 1;
        let is_disk = |line: &usize| lines[line - 1].contains("\"root\"");
        let next = (after..=lines.len()).find(is_disk);
        let after = next.unwrap_or(lines.len() + 1)..=lines.len();
        for line in (1..first).chain(after) {
            let mut must = said[line - 1].iter();
            assert!(
                must.all(|(place, what)| left.get(place) == Some(what)),
                "{bad}: line {line}"
            );
        }
    }
}

/// The lines of a file in any order: a folder is on its own disk or on none, and nothing is lost that is not
/// told of.
#[test]
fn lines_in_another_order_lose_nothing_unsaid() {
    let text = file(&lines());
    let all = known(&whole(&text));
    let mut numbers = Numbers(11);
    for round in 0..300 {
        let mut lines: Vec<&str> = text.lines().collect();
        // With the first and the last one in their places, or not.
        let fixed = usize::from(numbers.below(2) == 0);
        for at in (fixed + 1..lines.len() - fixed).rev() {
            lines.swap(at, fixed + numbers.below(at + 1 - fixed));
        }
        let (left, damaged) =
            read(parse_bytes(lines.join("\n").as_bytes())).expect("this version's");
        assert!(
            left.iter()
                .all(|(place, what)| all.get(place) == Some(what)),
            "round {round}"
        );
        assert!(damaged || left == all, "round {round}");
    }
}

/// Whatever there is, the app goes on with what can be read, the file as it was stays as a copy, and what is
/// written then is whole.
#[test]
fn a_broken_file_is_copied_and_mended() {
    let text = file(&lines());
    let all = known(&whole(&text));
    let half = text.len() / 2;
    let mut mixed: Vec<&str> = text.lines().collect();
    mixed.reverse();
    let mut other = text.clone().into_bytes();
    other[half..half + 50].fill(0);
    let broken = [
        Vec::new(),
        vec![0; 4_096],
        text.as_bytes()[..half].to_vec(),
        // The end of a file that took more blocks than were written.
        [&text.as_bytes()[..half], &[0; 700]].concat(),
        other,
        mixed.join("\n").into_bytes(),
        [0xff; 10].repeat(100),
    ];
    let dir = tempfile::tempdir().expect("a temp dir");
    let dir = dir.path();
    let mut copies = 0;
    for bytes in broken {
        std::fs::write(FILE.path(dir), &bytes).expect("written");
        let loaded = load(dir);
        assert!(loaded.to_repair());
        let Some(News::Damaged(copy)) = &loaded.news else {
            panic!("not told of: {:?}", loaded.news);
        };
        assert_eq!(std::fs::read(copy).expect("the copy"), bytes);
        assert_eq!(std::fs::read(FILE.path(dir)).expect("the file"), bytes);
        copies += 1;
        assert_eq!(files(dir).len(), copies + 1, "each has a copy of its own");
        let left = known(&loaded.stickers);
        assert!(left.len() < all.len());

        FILE.write(dir, &to_text(&loaded.stickers))
            .expect("written");
        let Loaded {
            stickers,
            news: None,
            ..
        } = load(dir)
        else {
            panic!("it is not whole");
        };
        assert_eq!(known(&stickers), left);
    }
}

/// Set for [`saves_until_it_is_stopped`]: the folder it writes to.
const SAVES_TO: &str = "RF_UI_TEST_SAVES_TO";
/// How many items each of its files has.
const SAVED: usize = 3_000;

/// The labels that the save `number` writes.
fn saved(number: usize) -> Stickers {
    let names: Vec<String> = (0..SAVED).map(|item| format!("{item}.hwp")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut all = labeled(Label::ALL[number % 7]);
    all.change(&items("b", &names), &add(&[&format!("save {number}")]));
    all
}

/// An app that is killed while it writes leaves the file of the save before or that of this one, and the
/// next start writes on.
#[test]
fn an_app_that_is_killed_while_it_writes_leaves_a_whole_file() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let dir = dir.path();
    for round in 0..6_usize {
        let mut app = Command::new(std::env::current_exe().expect("this program"))
            .args([
                "stickers::tests::broken::saves_until_it_is_stopped",
                "--exact",
                "--include-ignored",
                "--test-threads=1",
            ])
            .env(SAVES_TO, dir)
            .stdout(Stdio::piped())
            .spawn()
            .expect("the app starts");
        let told = told_of(&mut app, round + 1);
        // Somewhere in the next one, or in one after that.
        std::thread::sleep(Duration::from_millis(3 * round as u64));
        app.kill().expect("it is stopped");
        app.wait().expect("it has ended");

        let loaded = load(dir);
        assert_eq!(loaded.news, None, "round {round}");
        let used = loaded.stickers.used();
        let tags: Vec<(String, usize)> = used
            .tags()
            .map(|(tag, many)| (tag.text().to_owned(), many))
            .collect();
        let [(tag, many)] = &tags[..] else {
            panic!("of one save: {tags:?}");
        };
        let number = tag
            .strip_prefix("save ")
            .and_then(|number| number.parse().ok());
        let number: usize = number.expect("the number of the save");
        assert!(number >= told, "what was told to be saved is");
        assert_eq!(*many, SAVED);
        assert_eq!(
            known(&loaded.stickers),
            known(&whole(&to_text(&saved(number))))
        );
    }
    // What is left of the last write is in nobody's way.
    FILE.write(dir, &to_text(&red())).expect("written");
    assert_eq!(label_of(load(dir).stickers), Some(Label::Red));
    assert!(!FILE.temp_path(dir).exists());
}

/// Waits until `app` has told of `saves` saves. The number of the last one.
fn told_of(app: &mut Child, saves: usize) -> usize {
    let told = BufReader::new(app.stdout.take().expect("what it tells"));
    let numbers = told.lines().filter_map(|line| {
        let line = line.expect("text");
        line.rsplit_once("saved ")?.1.parse().ok()
    });
    numbers.take(saves).last().expect("it saves")
}

/// Run by [`an_app_that_is_killed_while_it_writes_leaves_a_whole_file`] only, in a process of its own;
/// anywhere else it does nothing.
#[test]
#[ignore = "run by an_app_that_is_killed_while_it_writes_leaves_a_whole_file"]
fn saves_until_it_is_stopped() {
    let Some(dir) = std::env::var_os(SAVES_TO) else {
        return;
    };
    // It ends by itself when nobody stops it.
    for number in 0..2_000 {
        let text = text_to_save(Path::new(&dir), &saved(number));
        FILE.write(Path::new(&dir), &text).expect("written");
        // Not through the macros, whose text the test keeps to itself. Nobody may listen any more.
        let mut out = std::io::stdout();
        let _ = writeln!(out, "saved {number}").and_then(|()| out.flush());
    }
}
