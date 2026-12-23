#![allow(clippy::print_stdout, reason = "command-line example")]
//! How fast the engine copies from one folder to another, in each of the ways it could, and next to what
//! the system has for that. The numbers in `docs/superpowers/plans` are from here.
//!
//! ```text
//! pace <source-dir> <target-dir> [<GB> [<rounds>]]
//! ```
//!
//! It makes a file of so many GB (2 by default, none for 0) and 10,000 small ones in the source folder, copies them
//! to the target folder again and again, each way in turn, and removes all of it. Then it moves as many
//! from one folder of the source folder to another and back, each file on its own. Both folders are made.
//! Only what the app and the system do themselves may be a clone, where the disk can have files share their
//! blocks. Take a release build.

use std::error::Error;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_jobs::testkit::{Fault, FaultyProvider};
use rf_jobs::{
    ExecEnv, JobId, JobSpec, LargeFiles, NonInteractive, Outcome, TransferMode, TransferOptions,
    TransferSpec, Verify, execute,
};
use rf_platform::{Block, Direct, medium_of};
use rf_vfs::Vfs;

type Outcomes<T> = Result<T, Box<dyn Error>>;

const MIB: usize = 1 << 20;
/// The parts of a GB that the large file is written in.
const PARTS: u32 = 128;
const PART: usize = 8 * MIB;
const FOLDERS: usize = 100;
const EACH: usize = 100;

/// What is timed: its name, and what it does.
struct Way<'a> {
    name: String,
    copy: Box<dyn Fn() -> Outcomes<()> + 'a>,
}

fn main() -> Outcomes<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(from), Some(to)) = (args.next(), args.next()) else {
        return Err("usage: pace <source-dir> <target-dir> [<GB> [<rounds>]]".into());
    };
    let mut number = |usual: u32| match args.next() {
        Some(given) => given.to_string_lossy().parse(),
        None => Ok(usual),
    };
    let (gigabytes, rounds) = (number(2)?, number(3)?);
    let (from, to) = (std::path::absolute(from)?, std::path::absolute(to)?);
    fs::create_dir_all(&from)?;
    fs::create_dir_all(&to)?;
    println!("from {:?} to {:?}", medium_of(&from), medium_of(&to));

    if gigabytes > 0 {
        let large = from.join("pace-large.bin");
        fill(&large, gigabytes)?;
        println!("\nOne file of {gigabytes} GB, MB/s:");
        in_turn(&large_ways(&large, &to), rounds, &to, |time| {
            f64::from(gigabytes * 1024) / time.as_secs_f64()
        })?;
        fs::remove_file(&large)?;
    }

    let small = from.join("pace-small");
    fill_small(&small)?;
    println!("\n{} files of 16 KB, seconds:", FOLDERS * EACH);
    in_turn(&small_ways(&small, &to), rounds, &to, |time| {
        time.as_secs_f64()
    })?;
    fs::remove_dir_all(&small)?;

    let (here, there) = (from.join("pace-here"), from.join("pace-there"));
    fs::create_dir_all(&here)?;
    fs::create_dir_all(&there)?;
    for file in 0..FOLDERS * EACH {
        fs::write(here.join(format!("{file:04}.dat")), "small")?;
    }
    println!("\n{} files moved on their disk, seconds:", FOLDERS * EACH);
    let moves = [way("each on its own", || move_all(&here, &there))];
    in_turn(&moves, 2 * rounds, &to, |time| time.as_secs_f64())?;
    fs::remove_dir_all(&here)?;
    fs::remove_dir_all(&there)?;
    Ok(())
}

/// Moves each file of `one` to `other`, or of `other` to `one` when they are there.
fn move_all(one: &Path, other: &Path) -> Outcomes<()> {
    let at_one = fs::read_dir(one)?.next().is_some();
    let (from, to) = if at_one { (one, other) } else { (other, one) };
    let paths = fs::read_dir(from)?.map(|item| Ok(VPath::local(item?.path())?));
    let files: Vec<VPath> = paths.collect::<Outcomes<_>>()?;
    let vfs = Vfs::with_local();
    run(&vfs, TransferMode::Move, &files, to, LargeFiles::default())
}

fn large_ways<'a>(large: &'a Path, to: &'a Path) -> Vec<Way<'a>> {
    let rule = |ahead, direct, block| LargeFiles {
        ahead,
        direct,
        block,
    };
    let never = u64::MAX;
    let mut ways = vec![
        way("the disk is read alone", move || read(large)),
        way("the disk is written alone", move || {
            write(&to.join("alone.bin"), large)
        }),
        way("the system copies", move || {
            fs::copy(large, to.join("copy.bin"))?;
            Ok(File::options()
                .write(true)
                .open(to.join("copy.bin"))?
                .sync_all()?)
        }),
        app(large, to),
        engine("without a clone", large, to, LargeFiles::default()),
        engine("one after the other", large, to, rule(never, never, None)),
        engine("read ahead", large, to, rule(0, never, None)),
    ];
    for size in [1, 4, 8, 16] {
        let around = rule(0, 0, Some(size * MIB));
        ways.push(engine(&format!("around, {size} MB"), large, to, around));
    }
    let around = rule(never, 0, Some(16 * MIB));
    ways.push(engine("around, 16 MB, not ahead", large, to, around));
    ways
}

fn small_ways<'a>(small: &'a Path, to: &'a Path) -> Vec<Way<'a>> {
    let mut ways = vec![
        app(small, to),
        engine("without a clone", small, to, LargeFiles::default()),
    ];
    let mut others: Vec<(&str, Vec<String>)> = Vec::new();
    let (source, target) = (small.display(), to.join("small"));
    let (source, target) = (source.to_string(), target.display().to_string());
    let words = |words: &[&str]| words.iter().map(|&word| word.to_owned()).collect();
    if cfg!(windows) {
        others.push((
            "robocopy",
            words(&["robocopy", &source, &target, "/E", "/NP", "/NFL", "/NDL"]),
        ));
        // The copy engine of the Explorer, without its window.
        let explorer = format!(
            "$to = New-Item -ItemType Directory -Force '{target}'; \
             (New-Object -ComObject Shell.Application).NameSpace($to.FullName)\
             .CopyHere('{source}', 0x614)"
        );
        others.push((
            "Explorer",
            words(&["powershell", "-NoProfile", "-Command", &explorer]),
        ));
    } else {
        others.push(("cp -R", words(&["cp", "-R", &source, &target])));
        let kept = format!("cp -R '{source}' '{target}' && sync");
        others.push(("cp -R, and sync", words(&["sh", "-c", &kept])));
    }
    if cfg!(target_os = "macos") {
        others.push(("ditto", words(&["ditto", &source, &target])));
    }
    for (name, command) in others {
        ways.push(way(name, move || system(&command, to)));
    }
    ways
}

fn way<'a>(name: &str, copy: impl Fn() -> Outcomes<()> + 'a) -> Way<'a> {
    Way {
        name: name.to_owned(),
        copy: Box::new(copy),
    }
}

/// The engine with all it has.
fn app<'a>(source: &'a Path, to: &'a Path) -> Way<'a> {
    way("as the app does", move || {
        let (vfs, sources) = (Vfs::with_local(), [VPath::local(source)?]);
        run(
            &vfs,
            TransferMode::Copy,
            &sources,
            to,
            LargeFiles::default(),
        )
    })
}

/// The engine, which copies `source` as `rule` says, and never clones it.
fn engine<'a>(name: &str, source: &'a Path, to: &'a Path, rule: LargeFiles) -> Way<'a> {
    way(name, move || {
        // The provider of the tests is that of the app without the clones, and is told what the disk is.
        let disk = FaultyProvider::local(vec![Fault::Medium(medium_of(to))]);
        let sources = [VPath::local(source)?];
        run(&disk.vfs(), TransferMode::Copy, &sources, to, rule)
    })
}

fn run(
    vfs: &Vfs,
    mode: TransferMode,
    sources: &[VPath],
    to: &Path,
    rule: LargeFiles,
) -> Outcomes<()> {
    let options = TransferOptions {
        verify: Verify::No,
        ..TransferOptions::default()
    };
    let to = VPath::local(to)?;
    let spec = TransferSpec::into_dir(mode, sources, &to, options)?;
    let env = ExecEnv::new(vfs, &NonInteractive).large_files(rule);
    let report = execute(JobId::generate(), &JobSpec::Transfer(spec), &env);
    if report.outcome == Outcome::Completed {
        Ok(())
    } else {
        Err(format!("{:?}: {:?}", report.outcome, report.failures).into())
    }
}

/// Runs a program of the system, and looks whether all the small files are in `to` then. What it returns
/// says little: robocopy gives 1 when all went well.
fn system(command: &[String], to: &Path) -> Outcomes<()> {
    let (program, words) = command.split_first().ok_or("no program")?;
    Command::new(program)
        .args(words)
        .stdout(Stdio::null())
        .status()?;
    let count = count(to)?;
    if count == FOLDERS * EACH {
        Ok(())
    } else {
        Err(format!("{program} copied {count} files").into())
    }
}

fn count(folder: &Path) -> Outcomes<usize> {
    let mut files = 0;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        files += if entry.file_type()?.is_dir() {
            count(&entry.path())?
        } else {
            1
        };
    }
    Ok(files)
}

/// Does each of `ways` in turn, `rounds` times, and prints the median of what `shown` makes of its times
/// and all of them. The target folder is empty before each.
fn in_turn(
    ways: &[Way<'_>],
    rounds: u32,
    to: &Path,
    shown: impl Fn(Duration) -> f64,
) -> Outcomes<()> {
    let mut times = vec![Vec::new(); ways.len()];
    for _ in 0..rounds {
        for (way, times) in ways.iter().zip(&mut times) {
            let begun = Instant::now();
            let done = (way.copy)();
            times.push(begun.elapsed());
            done.map_err(|error| format!("{}: {error}", way.name))?;
            empty(to)?;
        }
    }
    for (way, times) in ways.iter().zip(&times) {
        let mut sorted = times.clone();
        sorted.sort();
        let all: Vec<_> = times
            .iter()
            .map(|&time| format!("{:.2}", shown(time)))
            .collect();
        let median = shown(sorted[sorted.len() / 2]);
        println!("{:28} {median:9.2}   ({})", way.name, all.join(" "));
    }
    Ok(())
}

fn empty(folder: &Path) -> Outcomes<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Bytes that no disk makes smaller.
struct Noise(u64);

impl Noise {
    fn fill(&mut self, into: &mut [u8]) {
        for word in into.as_chunks_mut().0 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            *word = self.0.to_le_bytes();
        }
    }
}

fn fill(path: &Path, gigabytes: u32) -> Outcomes<()> {
    let mut file = File::create(path)?;
    let (mut noise, mut part) = (Noise(0x9e37_79b9_7f4a_7c15), vec![0; PART]);
    for _ in 0..gigabytes * PARTS {
        noise.fill(&mut part);
        file.write_all(&part)?;
    }
    Ok(file.sync_all()?)
}

/// Files of 1 to 31 KB, 16 KB on average.
fn fill_small(root: &Path) -> Outcomes<()> {
    let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
    for folder in 0..FOLDERS {
        let folder_path: PathBuf = root.join(format!("{folder:02}"));
        fs::create_dir_all(&folder_path)?;
        for file in 0..EACH {
            let mut content = vec![0; 1024 * (1 + (folder * 7 + file * 13) % 31)];
            noise.fill(&mut content);
            fs::write(folder_path.join(format!("{file:02}.dat")), content)?;
        }
    }
    Ok(())
}

/// Reads the file around the memory of the system, a part at a time.
fn read(path: &Path) -> Outcomes<()> {
    let mut file = File::open(path)?;
    let (mut direct, mut part) = (Direct::new(&file, false)?, Block::new(PART));
    loop {
        match direct.read(&file, &mut part)? {
            Some(0) => return Ok(()),
            Some(_) => {}
            None => {
                while file.read(&mut part)? > 0 {}
                return Ok(());
            }
        }
    }
}

/// Writes a file as large as `like` around the memory of the system, a part at a time.
fn write(path: &Path, like: &Path) -> Outcomes<()> {
    let mut file = File::create(path)?;
    let (mut direct, mut part) = (Direct::new(&file, true)?, Block::new(PART));
    Noise(0x9e37_79b9_7f4a_7c15).fill(&mut part);
    let mut left = fs::metadata(like)?.len();
    while left > 0 {
        let written = match direct.write(&file, &part)? {
            Some(written) => written,
            None => file.write(&part)?,
        };
        left = left.saturating_sub(written.try_into()?);
    }
    Ok(file.sync_all()?)
}
