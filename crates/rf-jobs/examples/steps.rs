#![allow(clippy::print_stdout, reason = "command-line example")]
//! What each step of copying 10,000 small files costs, one after the other and by eight threads: where the
//! time of the engine goes that `pace` measures as a whole.
//!
//! ```text
//! steps <folder>
//! ```
//!
//! It makes the folder and works in it, and removes what it made. Take a release build.

use std::error::Error;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use rf_core::{Entry, VPath};
use rf_platform::{Block, Direct, medium_of};
use rf_vfs::{LocalProvider, MetadataPatch, Provider, RenameMode, WriteMode};

type Outcomes<T> = Result<T, Box<dyn Error + Send + Sync>>;

const FOLDERS: usize = 100;
const EACH: usize = 100;
/// The files have 1 to 31 KB, 16 on average.
const LARGEST: usize = 32 * 1024;

/// One of the files: where it is, what is known of it, and what it is copied to.
struct Item {
    source: VPath,
    entry: Entry,
    temp: VPath,
    target: VPath,
}

fn main() -> Outcomes<()> {
    let root = std::env::args_os().nth(1).ok_or("usage: steps <folder>")?;
    let root = std::path::absolute(root)?;
    fs::create_dir_all(&root)?;
    println!("on {:?}", medium_of(&root));
    let from = root.join("steps-from");
    fill(&from)?;
    println!(
        "{:44} {:>9} {:>9}",
        "seconds for 10,000 files, by", "1 thread", "8 threads"
    );
    let one = rounds(&root, &from, 1)?;
    let eight = rounds(&root, &from, 8)?;
    for ((step, one), (_, eight)) in one.iter().zip(&eight) {
        println!("{step:44} {one:9.2} {eight:9.2}");
    }
    fs::remove_dir_all(&from)?;
    Ok(())
}

/// What each step took.
type Times = Vec<(&'static str, f64)>;

fn rounds(root: &Path, from: &Path, threads: usize) -> Outcomes<Times> {
    let to = root.join("steps-to");
    let mut times = Times::new();
    let disk = LocalProvider::new();
    let items = items(disk, from, &to)?;
    engine(disk, &items, threads, &mut times)?;
    for folder in fs::read_dir(&to)? {
        disk.sync_dir(&VPath::local(folder?.path())?)?;
    }
    fs::remove_dir_all(&to)?;

    // The other ways to have the content on the disk.
    let mut other = |step, way: &(dyn Fn(&Item) -> Outcomes<()> + Sync)| -> Outcomes<()> {
        for folder in 0..FOLDERS {
            fs::create_dir_all(to.join(format!("{folder:02}")))?;
        }
        timed(step, &items, threads, &mut times, way)?;
        Ok(fs::remove_dir_all(&to)?)
    };
    other("(write, and flush each file)", &|item| {
        let mut file = File::create_new(native(&item.temp)?)?;
        file.write_all(&fs::read(native(&item.source)?)?)?;
        Ok(file.sync_all()?)
    })?;
    other("(write around the cache, and flush none)", &around)?;
    other("(the system copies, and flushes none)", &|item| {
        fs::copy(native(&item.source)?, native(&item.temp)?)?;
        Ok(())
    })?;
    Ok(times)
}

/// The steps of the engine, in its order.
fn engine(disk: LocalProvider, items: &[Item], threads: usize, times: &mut Times) -> Outcomes<()> {
    timed("open and read", items, threads, times, |item| {
        let mut reader = disk.open_read(&item.source)?;
        std::io::copy(&mut reader, &mut std::io::sink())?;
        Ok(())
    })?;
    timed("make, write and close", items, threads, times, |item| {
        let content = fs::read(native(&item.source)?)?;
        let mut writer = disk.open_write(&item.temp, WriteMode::CreateNew)?;
        writer.write_all(&content)?;
        Ok(writer.leave()?)
    })?;
    timed("write out", items, threads, times, |item| {
        disk.write_out(&item.temp)?;
        Ok(())
    })?;
    let last = items.last().ok_or("no files")?;
    timed("flush the drive, once", &items[..1], 1, times, |_| {
        Ok(disk.flush_drive(&last.temp)?)
    })?;
    timed("streams and the like", items, threads, times, |item| {
        Ok(disk.copy_extras(&item.source, &item.temp)?)
    })?;
    timed("times", items, threads, times, |item| {
        let patch = MetadataPatch::times_of(&item.entry);
        Ok(disk.set_metadata(&item.temp, &patch)?)
    })?;
    timed("name", items, threads, times, |item| {
        Ok(disk.rename(&item.temp, &item.target, RenameMode::NoReplace)?)
    })?;
    timed("attributes", items, threads, times, |item| {
        let patch = MetadataPatch::attributes_of(&item.entry);
        Ok(disk.set_metadata(&item.target, &patch)?)
    })?;
    timed("look at it", items, threads, times, |item| {
        disk.stat(&item.target)?;
        Ok(())
    })?;
    timed("flush the 100 folders", items, 1, times, |item| {
        if item.source.file_name() == Some("00.dat".as_ref()) {
            let folder = item.target.parent().ok_or("no folder")?;
            disk.sync_dir(&folder)?;
        }
        Ok(())
    })
}

/// Does `work` for each of `items` with so many threads, and notes how long all of it took.
fn timed(
    step: &'static str,
    items: &[Item],
    threads: usize,
    times: &mut Times,
    work: impl Fn(&Item) -> Outcomes<()> + Sync,
) -> Outcomes<()> {
    let next = AtomicUsize::new(0);
    let hand = || -> Outcomes<()> {
        while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
            work(item).map_err(|error| format!("{step}: {}: {error}", item.source))?;
        }
        Ok(())
    };
    let begun = Instant::now();
    thread::scope(|scope| -> Outcomes<()> {
        let hands: Vec<_> = (0..threads).map(|_| scope.spawn(hand)).collect();
        for hand in hands {
            hand.join().map_err(|_| "a thread panicked")??;
        }
        Ok(())
    })?;
    times.push((step, begun.elapsed().as_secs_f64()));
    Ok(())
}

/// Writes the file around the memory of the system, whole blocks of it, and cuts it to its length.
fn around(item: &Item) -> Outcomes<()> {
    let content = fs::read(native(&item.source)?)?;
    let file = File::create_new(native(&item.temp)?)?;
    let mut block = Block::new(LARGEST);
    block[..content.len()].copy_from_slice(&content);
    let whole = content.len().next_multiple_of(4096);
    if Direct::new(&file, true)?
        .write(&file, &block[..whole])?
        .is_none()
    {
        (&file).write_all(&content)?;
    }
    Ok(file.set_len(content.len().try_into()?)?)
}

fn native(path: &VPath) -> Outcomes<PathBuf> {
    path.to_extended_length()
        .ok_or_else(|| "no local path".into())
}

fn items(disk: LocalProvider, from: &Path, to: &Path) -> Outcomes<Vec<Item>> {
    let mut items = Vec::new();
    for folder in 0..FOLDERS {
        let folder = format!("{folder:02}");
        fs::create_dir_all(to.join(&folder))?;
        for file in 0..EACH {
            let at = |root: &Path, end| {
                VPath::local(root.join(&folder).join(format!("{file:02}.{end}")))
            };
            let source = at(from, "dat")?;
            items.push(Item {
                entry: disk.stat(&source)?,
                source,
                temp: at(to, "part")?,
                target: at(to, "dat")?,
            });
        }
    }
    Ok(items)
}

/// Files of bytes that no disk makes smaller.
fn fill(root: &Path) -> Outcomes<()> {
    let mut noise = 0x9e37_79b9_7f4a_7c15_u64;
    for folder in 0..FOLDERS {
        let path = root.join(format!("{folder:02}"));
        fs::create_dir_all(&path)?;
        for file in 0..EACH {
            let mut content = vec![0; 1024 * (1 + (folder * 7 + file * 13) % 31)];
            for word in content.as_chunks_mut().0 {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                *word = noise.to_le_bytes();
            }
            fs::write(path.join(format!("{file:02}.dat")), content)?;
        }
    }
    Ok(())
}
