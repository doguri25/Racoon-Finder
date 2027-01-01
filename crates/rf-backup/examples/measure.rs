#![allow(clippy::print_stdout, reason = "command-line example")]
//! How long a backup takes to be written and read and files to be put in the place of others, how large
//! it gets, and how much memory a hostile one takes. The numbers in `docs/superpowers/plans` are from
//! here.
//!
//! ```text
//! measure <dir>
//! ```
//!
//! The folder is made when it is not there, and what is written to it is removed again. Take a release
//! build. The memory is told on Linux alone.

use std::error::Error;
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use rf_backup::swap::{Dirs, Files, Kept, Next, Why, apply, shown, stage};
use rf_backup::{
    At, Backup, Collection, FORMAT, Item, Labelled, Labels, MOST_KINDS, MOST_LABELLED, MOST_LISTED,
    MOST_TAGS, Manifest, Part, Place, System, Worn, read, read_file, write,
};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

type Outcomes<T> = Result<T, Box<dyn Error>>;

const ROUNDS: usize = 9;
const MIB: usize = 1 << 20;

fn main() -> Outcomes<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args[..] {
        [dir] => {
            fs::create_dir_all(dir)?;
            sizes_and_times()?;
            swaps(Path::new(dir))?;
            hostile(Path::new(dir))
        }
        // One of the hostile files, in a program of its own.
        [_, file] => {
            let bare = peak();
            let took = Instant::now();
            let read = read_file(Path::new(file), 3);
            println!(
                "  {:<22} {:>5} MB (at most {} MB), {:?}",
                read.map_or_else(|bad| bad.to_string(), |_| "taken".to_owned()),
                peak().saturating_sub(bare),
                peak(),
                took.elapsed()
            );
            Ok(())
        }
        _ => Err("measure <dir>".into()),
    }
}

/// The middle one of [`ROUNDS`] times that `what` took.
fn timed(mut what: impl FnMut() -> Outcomes<Duration>) -> Outcomes<Duration> {
    let mut times = (0..ROUNDS).map(|_| what()).collect::<Outcomes<Vec<_>>>()?;
    times.sort_unstable();
    Ok(times[ROUNDS / 2])
}

fn place(text: String) -> Place {
    Place::from(text)
}

/// The number of a tag.
fn tag(number: usize) -> u16 {
    u16::try_from(number % MOST_KINDS).unwrap_or_default()
}

/// A backup with `labelled` items of `tags` tags each in folders of `each`, and `listed` in collections.
fn backup(labelled: usize, tags: usize, each: usize, listed: usize) -> Backup {
    let deep = "known:documents/2026학년도 2학기 수업 자료/3학년 2반/국어과 프로젝트 학습";
    let folder = |folder: usize| Labelled {
        at: At::Folder(place(format!("{deep}/단원 {folder} 활동지와 사진"))),
        items: (0..each)
            .map(|item| Worn {
                name: format!("{folder}-{item} 모둠 활동 결과 사진과 설명.hwpx"),
                dir: false,
                label: (item % 2 == 0).then(|| "red".to_owned()),
                tags: (0..tags)
                    .map(|at| tag(folder * 7 + item + at * 19))
                    .collect(),
            })
            .collect(),
    };
    let item = |item: usize| Item {
        at: place(format!(
            "{deep}/단원 {} 활동지와 사진/{item} 수업 계획.hwpx",
            item % 500
        )),
        dir: false,
    };
    Backup {
        manifest: Manifest {
            format: FORMAT,
            settings: 3,
            app: "1.0.0".to_owned(),
            system: System::Windows,
            made: 1_798_761_600,
            parts: Part::ALL.to_vec(),
        },
        settings: Some(
            "[[folder_views]]\nfolder = 'known:documents/수업'\nsort = \"name\"\n".repeat(200),
        ),
        theme: Some("accent = \"#aabbcc\"\n".repeat(60)),
        collections: vec![Collection {
            name: "수업 자료".to_owned(),
            items: (0..listed).map(item).collect(),
        }],
        labels: Labels {
            names: [("red".to_owned(), "급함".to_owned())].into(),
            tags: (0..MOST_KINDS)
                .map(|tag| format!("단원{tag} 평가"))
                .collect(),
            folders: (0..labelled / each).map(folder).collect(),
        },
    }
}

fn sizes_and_times() -> Outcomes<()> {
    for (what, backup) in [
        ("usual", backup(500, 2, 10, 100)),
        ("the largest", backup(MOST_LABELLED, 2, 100, MOST_LISTED)),
        (
            "the largest with every tag there can be",
            backup(MOST_LABELLED, MOST_TAGS, 100, MOST_LISTED),
        ),
    ] {
        let mut bytes = Vec::new();
        let writing = timed(|| {
            bytes.clear();
            let took = Instant::now();
            write(&backup, &mut bytes)?;
            Ok(took.elapsed())
        })?;
        let reading = timed(|| {
            let took = Instant::now();
            let back = read(&bytes, 3)?;
            let took = took.elapsed();
            assert_eq!(back, backup, "it reads back");
            Ok(took)
        })?;
        println!(
            "{what}: {} KB, written in {writing:?}, read in {reading:?}",
            bytes.len() / 1024
        );
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes))?;
        for at in 0..zip.len() {
            let file = zip.by_index(at)?;
            println!("  {:<18} {:>6} KB", file.name()?, file.size() / 1024);
        }
    }
    Ok(())
}

/// As the app writes its files.
fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    let mut file = File::create(&temp)?;
    file.write_all(bytes)?;
    rf_platform::sync_file(&file)?;
    drop(file);
    fs::rename(&temp, path)?;
    path.parent().map_or(Ok(()), rf_platform::sync_dir)
}

fn swaps(dir: &Path) -> Outcomes<()> {
    let (config, data) = (dir.join("config"), dir.join("data"));
    fs::create_dir_all(&config)?;
    fs::create_dir_all(&data)?;
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    let start = |what: &str| {
        let took = timed(|| {
            let took = Instant::now();
            assert!(apply(&dirs, 0, &put).is_none(), "there is nothing to do");
            Ok(took.elapsed())
        })?;
        println!("a start with nothing to do, {what}: {took:?}");
        Outcomes::Ok(())
    };
    start("never any")?;
    for (what, list, labels) in [
        ("1 MB", 200 << 10, 800 << 10),
        ("36 MB", 12 << 20, 24 << 20),
    ] {
        let mut round = 0;
        let took = timed(|| {
            round += 1;
            let bytes = |len: usize| Some(format!("{round}").repeat(len).into_bytes());
            let files: Files = vec![
                (Kept::Settings, bytes(30 << 10)),
                (Kept::Collections, bytes(list)),
                (Kept::Theme, bytes(1 << 10)),
                (Kept::Labels, bytes(labels)),
            ];
            let next = Next {
                why: Why::Restore,
                files,
                took: None,
            };
            stage(&dirs, &next, &|| true, &put)?;
            let took = Instant::now();
            let applied = apply(&dirs, 0, &put);
            let took = took.elapsed();
            assert_eq!(applied, Some(rf_backup::swap::Applied::Done(Why::Restore)));
            shown(&dirs)?;
            Ok(took)
        })?;
        println!("{what} put in the place of as much: {took:?}");
    }
    start("with three states kept")?;
    fs::remove_dir_all(&config)?;
    fs::remove_dir_all(&data)?;
    Ok(())
}

/// The most memory this program had, in MB.
fn peak() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    let kilobytes = line.and_then(|line| line.trim().trim_end_matches(" kB").parse::<u64>().ok());
    kilobytes.unwrap_or_default() / 1024
}

/// `one` with commas between, so often that it has `len` bytes or a little less.
fn filled(one: &str, len: usize) -> String {
    many(one, len / (one.len() + 1))
}

fn many(one: &str, times: usize) -> String {
    let mut all = format!("{one},").repeat(times);
    all.pop();
    all
}

/// Letters that do not pack well, the same ones every time.
fn noise(len: usize) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut seed = 1_u64;
    let letter = |_| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        char::from(LETTERS[usize::try_from(seed % 64).unwrap_or_default()])
    };
    (0..len).map(letter).collect()
}

/// What a hostile file is called here, and its collections and labels.
type Hostile = (&'static str, String, String);

fn hostile_files() -> Vec<Hostile> {
    let way = many("\"a\"", 1_000);
    let way = format!(r#"{{"disk":"a","root":"linux:/","way":[{way}]}}"#);
    let item = |name: &str, tags: usize| {
        let tags = many("0", tags);
        format!(r#"{{"in":0,"name":"{name}","tags":[{tags}]}}"#)
    };
    let labels = |folders: &str, items: &str| {
        format!(r#"{{"names":[],"tags":["a"],"folders":[{folders}],"items":[{items}]}}"#)
    };
    let list = |items: &str| format!(r#"{{"names":["a"],"items":[{items}]}}"#);
    let at = |len: usize| format!(r#"{{"in":0,"at":"{}"}}"#, "a".repeat(len));
    let full_list = list(&many(&at(640), MOST_LISTED));
    let (one, short) = (many(&way, 1), list(""));

    // As many of everything as there can be, in a file that is as large as one can be.
    let names = noise(180 * MOST_LABELLED);
    let items: Vec<String> = (0..MOST_LABELLED)
        .map(|at| item(&names[at * 180..][..180], MOST_TAGS))
        .collect();
    let full = labels(&many(&way, 500), &items.join(","));
    let no_end = labels(&many(&way, 501), &many(&item("", MOST_TAGS), 150_000));
    let escapes = labels(&one, &item(&"\\u0041".repeat(5 * MIB), 0));
    vec![
        ("as full as can be", full_list.clone(), full),
        ("lists without end", full_list, no_end),
        (
            "items without end",
            list(&filled(&at(0), 31 * MIB)),
            labels("", ""),
        ),
        ("one name of escapes", short.clone(), escapes),
        (
            "one long name",
            short.clone(),
            labels(&one, &item(&"a".repeat(31 * MIB), 0)),
        ),
        ("brackets without end", short.clone(), "[".repeat(31 * MIB)),
        ("noise", short, noise(20 * MIB)),
    ]
}

fn hostile(dir: &Path) -> Outcomes<()> {
    println!("hostile files, each read by a program of its own:");
    let path = dir.join("hostile.rfbackup");
    let manifest = r#"{"format":1,"settings":3,"app":"1","system":"linux","made":0,"parts":["settings","look","collections","labels"]}"#;
    for (what, list, labels) in hostile_files() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in [
            ("manifest.json", manifest),
            ("settings.toml", &"a".repeat(4 * MIB)),
            ("theme.toml", &"a".repeat(64 << 10)),
            ("collections.json", &list),
            ("labels.json", &labels),
        ] {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(text.as_bytes())?;
        }
        let bytes = zip.finish()?.into_inner();
        fs::write(&path, &bytes)?;
        println!(" {what}, {} KB:", bytes.len() / 1024);
        Command::new(std::env::current_exe()?)
            .arg("read")
            .arg(&path)
            .status()?;
    }
    fs::remove_file(&path)?;
    Ok(())
}
