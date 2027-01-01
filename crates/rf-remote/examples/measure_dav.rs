#![allow(clippy::print_stdout, reason = "command-line example")]
//! How long `WebDAV` takes for what people wait for, from the provider down to the socket. The server is a
//! false one in this program, which keeps all in memory, and each of its answers comes as late as one from
//! that far away.
//!
//! ```text
//! measure_dav
//! ```
//!
//! Take a release build. Memory is told on Linux alone, and what the server takes for itself is in it.

#[allow(dead_code, reason = "the tests use more of it")]
#[path = "../tests/common/httpd.rs"]
mod httpd;

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{Read, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use httpd::{Httpd, Shape};
use rf_core::{Scheme, VPath};
use rf_remote::profile::{Print, ProfileId, Service};
use rf_remote::provider::{Question, RemoteProvider};
use rf_remote::testkit::{PASSWORD, Shelf, profile_of};
use rf_vfs::{CancelToken, Provider, RenameMode, WriteMode, working};

type Outcomes<T> = Result<T, Box<dyn Error>>;

const MIB: usize = 1 << 20;

fn main() -> Outcomes<()> {
    memory()?;
    lists()?;
    small_files()?;
    a_large_file()?;
    stops()
}

/// A server and what shows it.
struct Desk {
    nas: Httpd,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

impl Desk {
    fn new(tls: bool) -> Outcomes<Desk> {
        let nas = if tls {
            Httpd::with_tls(Shape::Apache, false)
        } else {
            Httpd::new(Shape::Apache)
        };
        let shelf = Arc::new(Shelf::default());
        let mut profile = profile_of("127.0.0.1");
        profile.service = Service::Dav { tls };
        profile.port = nas.port;
        profile.plain_agreed = true;
        shelf.save(&profile, Some(PASSWORD));
        let provider = RemoteProvider::new(Arc::clone(&shelf) as _);
        let id = profile.id;
        if tls {
            let root = VPath::new(Scheme::Remote, id.as_str(), &[])?;
            let _ = provider.list(&root, &CancelToken::new(), &mut |_| {});
            let print: Option<Print> = match provider.question(&id) {
                Some(Question::Unverified(print)) => Some(print),
                _ => None,
            };
            shelf.edit(&id, |profile| profile.trusted = print);
        }
        Ok(Desk { nas, provider, id })
    }

    fn at(&self, path: &str) -> Outcomes<VPath> {
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        Ok(VPath::new(Scheme::Remote, self.id.as_str(), &names)?)
    }

    fn list(&self, dir: &VPath) -> Outcomes<usize> {
        let mut count = 0;
        let mut take = |batch: Vec<_>| count += batch.len();
        self.provider.list(dir, &CancelToken::new(), &mut take)?;
        Ok(count)
    }

    /// How often the server was asked for what since somebody last wanted to know, for each of `count`
    /// files.
    fn tell_methods(&self, count: usize) {
        let mut asked: BTreeMap<String, usize> = BTreeMap::new();
        for method in self.nas.methods() {
            *asked.entry(method).or_default() += 1;
        }
        for (method, times) in asked {
            let (whole, rest) = (times / count, times % count);
            println!("    {method:<20} {whole} each and {rest} more");
        }
    }
}

/// What the program has of `field` in `/proc/self/status`, in KB.
fn now(field: &str) -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(field));
    let number = line.and_then(|line| line.trim_start_matches(':').split_whitespace().next());
    number
        .and_then(|number| number.parse().ok())
        .unwrap_or_default()
}

fn memory() -> Outcomes<()> {
    for tls in [false, true] {
        println!("memory, {}", if tls { "HTTPS" } else { "HTTP" });
        let desk = Desk::new(tls)?;
        desk.nas.put("large", vec![7; MIB]);
        let bare = now("VmRSS");
        desk.list(&desk.at("")?)?;
        println!("  one connection         {} KB", now("VmRSS") - bare);
        // The server has each of these files twice while it sends it.
        for number in 0..20 {
            let mut reader = desk.provider.open_read(&desk.at("large")?)?;
            reader.read_to_end(&mut Vec::with_capacity(MIB))?;
            let file = desk.at(&format!("{}", number % 2))?;
            let mut writer =
                desk.provider
                    .open_write_sized(&file, WriteMode::Truncate, MIB as u64)?;
            writer.write_all(&vec![7; MIB])?;
            writer.finish()?;
        }
        let most = now("VmRSS") - bare;
        println!("  after 40 files of 1 MiB {most} KB, with what the server holds");
    }
    Ok(())
}

fn lists() -> Outcomes<()> {
    for late in [5, 30] {
        println!("a folder of 10000 items, {late} ms away");
        let desk = Desk::new(false)?;
        for number in 0..10_000 {
            desk.nas
                .put(&format!("a/photo of the class {number:06}.jpg"), "");
        }
        desk.nas.is_late(Duration::from_millis(late));
        let dir = desk.at("a")?;
        for (what, asks) in [("seen first  ", 1_u32), ("asked again ", 5)] {
            let (begun, mut count) = (Instant::now(), 0);
            for _ in 0..asks {
                count = desk.list(&dir)?;
            }
            println!("  {what}           {:?} ({count})", begun.elapsed() / asks);
        }
    }
    Ok(())
}

/// As a job puts them there: under another name, and then under their own.
fn small_files() -> Outcomes<()> {
    for (count, late, is_told) in [
        (1_000, 5, true),
        (1_000, 5, false),
        (200, 30, true),
        (200, 30, false),
    ] {
        let len = if is_told { "told" } else { "not told" };
        println!("{count} files of 4 KB, {late} ms away, their length is {len}");
        let desk = Desk::new(false)?;
        desk.nas.put_folder("a");
        desk.list(&desk.at("a")?)?;
        desk.nas.is_late(Duration::from_millis(late));
        let content = vec![7; 4096];
        desk.nas.methods();
        let begun = Instant::now();
        for number in 0..count {
            let part = desk.at(&format!("a/{number}.part"))?;
            let mut writer = if is_told {
                desk.provider
                    .open_write_sized(&part, WriteMode::CreateNew, 4096)?
            } else {
                desk.provider.open_write(&part, WriteMode::CreateNew)?
            };
            writer.write_all(&content)?;
            writer.finish()?;
            let own = desk.at(&format!("a/{number}"))?;
            desk.provider.rename(&part, &own, RenameMode::NoReplace)?;
        }
        println!("  up                     {:?}", begun.elapsed());
        desk.tell_methods(count);
        desk.nas.methods();
        let begun = Instant::now();
        let mut piece = vec![0; MIB];
        for number in 0..count {
            let file = desk.at(&format!("a/{number}"))?;
            let mut reader = desk.provider.open_read(&file)?;
            while reader.read(&mut piece)? > 0 {}
        }
        println!("  down                   {:?}", begun.elapsed());
        desk.tell_methods(count);
        println!("  connections            {}", desk.nas.connections());
    }
    Ok(())
}

fn a_large_file() -> Outcomes<()> {
    const LEN: usize = 256 * MIB;
    for tls in [false, true] {
        let over = if tls { "HTTPS" } else { "HTTP" };
        println!("a file of 256 MiB over {over}, without any wait");
        let desk = Desk::new(tls)?;
        let (file, mut piece) = (desk.at("large")?, vec![7; MIB]);
        for is_told in [true, false] {
            let begun = Instant::now();
            let mut writer = if is_told {
                let len = LEN as u64;
                desk.provider
                    .open_write_sized(&file, WriteMode::Truncate, len)?
            } else {
                desk.provider.open_write(&file, WriteMode::Truncate)?
            };
            for _ in 0..LEN / MIB {
                writer.write_all(&piece)?;
            }
            writer.finish()?;
            let len = if is_told { "told    " } else { "not told" };
            println!("  up, length {len}    {:?}", begun.elapsed());
        }
        let begun = Instant::now();
        let (mut reader, mut read) = (desk.provider.open_read(&file)?, 0);
        loop {
            match reader.read(&mut piece)? {
                0 => break,
                more => read += more,
            }
        }
        println!("  down                   {:?} ({read} B)", begun.elapsed());
    }
    Ok(())
}

/// How long it takes until somebody gets his thread back from a server that says nothing.
fn stops() -> Outcomes<()> {
    println!("a server that says nothing");
    let mut longest = [Duration::ZERO; 2];
    for _ in 0..9 {
        for (sends, longest) in [false, true].into_iter().zip(&mut longest) {
            let desk = Desk::new(false)?;
            desk.nas.put("a", "x");
            desk.list(&desk.at("")?)?;
            desk.nas.is_late(Duration::from_secs(3));
            let cancel = CancelToken::new();
            let (provider, token) = (Arc::clone(&desk.provider), cancel.clone());
            let (dir, file) = (desk.at("")?, desk.at("b")?);
            let waiting = thread::spawn(move || {
                let _working = working(&token);
                let ended = if sends {
                    let writer = provider.open_write_sized(&file, WriteMode::CreateNew, 0);
                    writer.and_then(rf_vfs::WriteStream::finish)
                } else {
                    provider.list(&dir, &CancelToken::new(), &mut |_| {})
                };
                (ended.is_err(), Instant::now())
            });
            thread::sleep(Duration::from_millis(50));
            let begun = Instant::now();
            cancel.cancel();
            let (is_err, ended) = waiting.join().map_err(|_| "it panicked")?;
            if !is_err {
                return Err("it answered".into());
            }
            *longest = ended.saturating_duration_since(begun).max(*longest);
        }
    }
    println!("  a list is cancelled    after {:?} at most", longest[0]);
    println!("  a file is cancelled    after {:?} at most", longest[1]);
    Ok(())
}
