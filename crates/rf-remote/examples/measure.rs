#![allow(clippy::print_stdout, reason = "command-line example")]
//! How long the provider of `remote://` places takes for what people wait for, and how much it asks a
//! server for. The server is a false one in this program, and each of its answers comes as late as one
//! from that far away: what the protocols add of their own is not in here. Nothing is written to a disk.
//!
//! ```text
//! measure
//! ```
//!
//! Take a release build. Threads and memory are told on Linux alone.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{Read, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Scheme, VPath};
use rf_remote::profile::ProfileId;
use rf_remote::provider::RemoteProvider;
use rf_remote::testkit::{FalseServer, FalseServers, Shelf};
use rf_vfs::{CancelToken, MetadataPatch, Provider, RenameMode, WriteMode, working};

type Outcomes<T> = Result<T, Box<dyn Error>>;

const MIB: usize = 1 << 20;
const ROUNDS: u32 = 9;

fn main() -> Outcomes<()> {
    nothing_and_then_one()?;
    lists()?;
    small_files()?;
    a_large_file()?;
    stops()
}

/// A server and what shows it.
struct Desk {
    nas: FalseServer,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

impl Desk {
    fn new() -> Desk {
        let servers = FalseServers::in_real_time();
        let (shelf, id) = Shelf::with("nas");
        Desk {
            nas: servers.server("nas"),
            provider: servers.provider(shelf),
            id,
        }
    }

    /// Lets every answer come so much later.
    fn is_away(&self, late: Duration) {
        self.nas.watch(move |_| thread::sleep(late));
    }

    fn at(&self, path: &str) -> Outcomes<VPath> {
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        Ok(VPath::new(Scheme::Remote, self.id.as_str(), &names)?)
    }

    /// How many items there are, and when the first of them came.
    fn list(&self, dir: &VPath) -> Outcomes<(usize, Duration)> {
        let (begun, mut count, mut first) = (Instant::now(), 0, None);
        let mut take = |batch: Vec<_>| {
            count += batch.len();
            first.get_or_insert_with(|| begun.elapsed());
        };
        self.provider.list(dir, &CancelToken::new(), &mut take)?;
        Ok((count, first.unwrap_or_default()))
    }
}

/// What the program has of `field` in `/proc/self/status`.
fn now(field: &str) -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(field));
    let number = line.and_then(|line| line.trim_start_matches(':').split_whitespace().next());
    number
        .and_then(|number| number.parse().ok())
        .unwrap_or_default()
}

fn nothing_and_then_one() -> Outcomes<()> {
    println!("threads");
    let bare = now("Threads");
    let desk = Desk::new();
    desk.nas.put("a", "x");
    println!("  nobody has connected   {}", now("Threads") - bare);
    desk.list(&desk.at("")?)?;
    println!("  one connection         {}", now("Threads") - bare);
    let begun = Instant::now();
    desk.provider.disconnect(&desk.id);
    while desk.provider.is_at_work() {
        thread::sleep(Duration::from_millis(1));
    }
    println!(
        "  hung up                {}, after {:?}",
        now("Threads") - bare,
        begun.elapsed()
    );
    Ok(())
}

fn lists() -> Outcomes<()> {
    for (count, late) in [(10_000, 5), (200_000, 0)] {
        println!("a folder of {count} items, {late} ms away");
        let desk = Desk::new();
        for number in 0..count {
            desk.nas
                .put(&format!("a/photo of the class {number:06}.jpg"), "");
        }
        desk.is_away(Duration::from_millis(late));
        let (dir, bare) = (desk.at("a")?, now("VmRSS"));
        let begun = Instant::now();
        let (listed, first) = desk.list(&dir)?;
        println!(
            "  seen first             {:?} ({listed}), its first items {first:?}",
            begun.elapsed()
        );
        println!(
            "  kept in memory         {} KB",
            now("VmRSS").saturating_sub(bare)
        );
        let begun = Instant::now();
        for _ in 0..ROUNDS {
            desk.provider.remembered(&dir).ok_or("forgotten")?;
        }
        println!("  entered again          {:?}", begun.elapsed() / ROUNDS);
        let begun = Instant::now();
        desk.list(&dir)?;
        println!("  asked for again        {:?}", begun.elapsed());
    }
    Ok(())
}

/// As a job puts them there: under another name, then with their time, then under their own.
fn small_files() -> Outcomes<()> {
    const COUNT: u32 = 200;
    println!("{COUNT} files of 4 KB, 5 ms away");
    let desk = Desk::new();
    desk.nas.put_folder("a");
    desk.list(&desk.at("a")?)?;
    desk.is_away(Duration::from_millis(5));
    desk.nas.commands();
    let content = vec![7; 4096];
    let begun = Instant::now();
    for number in 0..COUNT {
        let part = desk.at(&format!("a/{number}.part"))?;
        let mut writer = desk
            .provider
            .open_write_sized(&part, WriteMode::CreateNew, 4096)?;
        writer.write_all(&content)?;
        writer.finish()?;
        let mut patch = MetadataPatch::default();
        patch.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        desk.provider.set_metadata(&part, &patch)?;
        let own = desk.at(&format!("a/{number}"))?;
        desk.provider.rename(&part, &own, RenameMode::NoReplace)?;
    }
    println!(
        "  up                     {:?} each",
        begun.elapsed() / COUNT
    );
    tell_commands(&desk, COUNT as usize);
    let begun = Instant::now();
    let mut piece = vec![0; MIB];
    for number in 0..COUNT {
        let file = desk.at(&format!("a/{number}"))?;
        let mut reader = desk.provider.open_read(&file)?;
        while reader.read(&mut piece)? > 0 {}
    }
    println!(
        "  down                   {:?} each",
        begun.elapsed() / COUNT
    );
    tell_commands(&desk, COUNT as usize);
    Ok(())
}

/// How often the server was asked for what, for each of `count` files.
fn tell_commands(desk: &Desk, count: usize) {
    let mut asked: BTreeMap<String, usize> = BTreeMap::new();
    for command in desk.nas.commands() {
        *asked.entry(command).or_default() += 1;
    }
    for (command, times) in asked {
        let (whole, rest) = (times / count, times % count);
        println!("    {command:<20} {whole} each and {rest} more");
    }
}

fn a_large_file() -> Outcomes<()> {
    const LEN: usize = 256 * MIB;
    println!("a file of 256 MiB, without any wait");
    let desk = Desk::new();
    desk.nas.put_folder("a");
    let (file, mut piece) = (desk.at("a/large")?, vec![7; MIB]);
    let begun = Instant::now();
    let mut writer = desk
        .provider
        .open_write_sized(&file, WriteMode::CreateNew, LEN as u64)?;
    for _ in 0..LEN / MIB {
        writer.write_all(&piece)?;
    }
    writer.finish()?;
    println!("  up                     {:?}", begun.elapsed());
    let begun = Instant::now();
    let (mut reader, mut read) = (desk.provider.open_read(&file)?, 0);
    loop {
        match reader.read(&mut piece)? {
            0 => break,
            more => read += more,
        }
    }
    println!("  down                   {:?} ({read} B)", begun.elapsed());
    Ok(())
}

/// How long it takes until somebody gets his thread back from a server that says nothing.
fn stops() -> Outcomes<()> {
    println!("a server that says nothing");
    let mut longest = Duration::ZERO;
    for _ in 0..ROUNDS {
        let desk = Desk::new();
        desk.nas.put("a", "x");
        desk.list(&desk.at("")?)?;
        desk.nas.fall_silent(false);
        let cancel = CancelToken::new();
        let (provider, dir, token) = (Arc::clone(&desk.provider), desk.at("")?, cancel.clone());
        let waiting = thread::spawn(move || {
            let _working = working(&token);
            let ended = provider.list(&dir, &CancelToken::new(), &mut |_| {});
            (ended.is_err(), Instant::now())
        });
        thread::sleep(Duration::from_millis(50));
        let begun = Instant::now();
        cancel.cancel();
        let (is_err, ended) = waiting.join().map_err(|_| "it panicked")?;
        if !is_err {
            return Err("it answered".into());
        }
        longest = longest.max(ended.saturating_duration_since(begun));
    }
    println!("  cancelled              at most {longest:?}");

    let desk = Desk::new();
    desk.nas.put("a", vec![7; MIB]);
    let mut reader = desk.provider.open_read(&desk.at("a")?)?;
    reader.read_exact(&mut [0; 1_000])?;
    desk.nas.fall_silent(false);
    let begun = Instant::now();
    desk.provider.end();
    println!("  the program ends       {:?}", begun.elapsed());
    Ok(())
}
