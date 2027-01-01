#![allow(clippy::print_stdout, reason = "command-line example")]
//! How long FTP and FTPS take for what people wait for, with the server of the tests, which is in this
//! program. Each of its answers comes as late as one from that far away, and a connection for data costs as
//! much as it would there. Nothing is written to a disk.
//!
//! ```text
//! measure_ftp
//! ```
//!
//! Take a release build.

use std::error::Error;
use std::io::{Read, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Scheme, VPath};
use rf_remote::profile::{Print, Profile, ProfileId, Service};
use rf_remote::provider::RemoteProvider;
use rf_remote::testkit::{Shelf, profile_of};
use rf_vfs::{CancelToken, MetadataPatch, Provider, RenameMode, WriteMode, working};
use sha2::{Digest, Sha256};

#[path = "../tests/common/ftpd.rs"]
mod ftpd;

use ftpd::{Break, Ftpd, Habit, PASSWORD, USER};

type Outcomes<T> = Result<T, Box<dyn Error>>;

const MIB: usize = 1 << 20;

fn main() -> Outcomes<()> {
    lists()?;
    small_files()?;
    a_large_file()?;
    stops()
}

/// A server and what shows it.
struct Desk {
    server: Ftpd,
    provider: Arc<RemoteProvider>,
    id: ProfileId,
}

impl Desk {
    fn new(service: Service, habits: &[Habit]) -> Desk {
        let server = Ftpd::start(habits);
        let (shelf, id) = Shelf::with("127.0.0.1");
        let [certificate, _] = ftpd::certificates();
        let profile = Profile {
            id: id.clone(),
            service,
            port: server.port,
            user: USER.to_owned(),
            plain_agreed: true,
            trusted: Some(Print(Sha256::digest(&certificate).into())),
            ..profile_of("127.0.0.1")
        };
        shelf.save(&profile, Some(PASSWORD));
        Desk {
            server,
            provider: RemoteProvider::new(shelf),
            id,
        }
    }

    fn at(&self, path: &str) -> Outcomes<VPath> {
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        Ok(VPath::new(Scheme::Remote, self.id.as_str(), &names)?)
    }
}

fn lists() -> Outcomes<()> {
    for (name, habits) in [("MLSD", &[][..]), ("LIST", &[Habit::NoFacts])] {
        for late in [5, 30] {
            let desk = Desk::new(Service::Ftps, habits);
            for number in 0..10_000 {
                desk.server
                    .put(format!("/a/photo of the class {number:05}.jpg"), "x");
            }
            desk.server.set_late(Duration::from_millis(late));
            let dir = desk.at("a")?;
            println!("a folder of 10,000 items with {name}, {late} ms away");
            for what in ["signed in, and there ", "again                "] {
                let (begun, mut count, mut first) = (Instant::now(), 0, None);
                desk.provider
                    .list(&dir, &CancelToken::new(), &mut |batch: Vec<_>| {
                        count += batch.len();
                        first.get_or_insert_with(|| begun.elapsed());
                    })?;
                let took = begun.elapsed();
                let first = first.unwrap_or_default();
                println!("  {what}  {took:?} ({count}), its first items {first:?}");
            }
        }
    }
    Ok(())
}

/// As a job puts them there: under another name, then with their time, then under their own.
fn small_files() -> Outcomes<()> {
    const COUNT: u32 = 1_000;
    for (name, habits) in [("MLSD", &[][..]), ("LIST", &[Habit::NoFacts])] {
        println!("{COUNT} files of 4 KB with FTPS and {name}, 5 ms away, one after another");
        let desk = Desk::new(Service::Ftps, habits);
        desk.server.put_folder("/a");
        desk.server.set_late(Duration::from_millis(5));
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
        println!("  up                     {:?}", begun.elapsed());
        let commands = desk.server.commands();
        for verb in [
            "EPSV", "STOR", "MLST", "MFMT", "RNFR", "CWD", "SIZE", "LIST",
        ] {
            let count = commands
                .iter()
                .filter(|line| line.starts_with(verb))
                .count();
            println!("    {verb:<20} {count}");
        }
        let (begun, mut piece) = (Instant::now(), vec![0; MIB]);
        for number in 0..COUNT {
            let mut reader = desk.provider.open_read(&desk.at(&format!("a/{number}"))?)?;
            while reader.read(&mut piece)? > 0 {}
        }
        println!("  down                   {:?}", begun.elapsed());
    }
    Ok(())
}

fn a_large_file() -> Outcomes<()> {
    const LEN: usize = 1024 * MIB;
    for service in [Service::Ftps, Service::Ftp] {
        println!("a file of 1 GiB, {service:?}, without any wait");
        let desk = Desk::new(service, &[Habit::KeepsNoContent]);
        let speed = |took: Duration| LEN as u128 / took.as_micros().max(1);
        let (file, mut piece) = (desk.at("large")?, vec![7; MIB]);
        let begun = Instant::now();
        let mut writer = desk
            .provider
            .open_write_sized(&file, WriteMode::CreateNew, LEN as u64)?;
        for _ in 0..LEN / MIB {
            writer.write_all(&piece)?;
        }
        writer.finish()?;
        let took = begun.elapsed();
        println!("  up                     {took:?}, {} MB/s", speed(took));
        let (begun, mut count) = (Instant::now(), 0);
        let mut reader = desk.provider.open_read(&file)?;
        loop {
            match reader.read(&mut piece)? {
                0 => break,
                read => count += read,
            }
        }
        let took = begun.elapsed();
        println!(
            "  down                   {took:?}, {} MB/s ({count} B)",
            speed(took)
        );
    }
    Ok(())
}

/// How long it takes until somebody gets his thread back from a server that says nothing.
fn stops() -> Outcomes<()> {
    println!("cancelled, at most of 9 times each");
    for service in [Service::Ftps, Service::Ftp] {
        for what in ["list", "download", "upload"] {
            let mut longest = Duration::ZERO;
            for _ in 0..9 {
                longest = longest.max(stop(service, what)?);
            }
            println!("  {service:?} {what}: {longest:?}");
        }
    }
    Ok(())
}

fn stop(service: Service, what: &'static str) -> Outcomes<Duration> {
    let desk = Desk::new(service, &[]);
    desk.server.put("/a", vec![7; MIB]);
    desk.server.breaks(Some(Break::FallsSilent));
    let cancel = CancelToken::new();
    let (provider, token) = (Arc::clone(&desk.provider), cancel.clone());
    let (top, from, to) = (desk.at("")?, desk.at("a")?, desk.at("b")?);
    let waiting = thread::spawn(move || {
        let _working = working(&token);
        let is_done = match what {
            "list" => provider
                .list(&top, &CancelToken::new(), &mut |_| {})
                .is_ok(),
            "download" => provider
                .open_read(&from)
                .is_ok_and(|mut reader| reader.read_to_end(&mut Vec::new()).is_ok()),
            _ => provider
                .open_write(&to, WriteMode::CreateNew)
                .is_ok_and(|mut writer| writer.write_all(&vec![7; 64 * MIB]).is_ok()),
        };
        (is_done, Instant::now())
    });
    thread::sleep(Duration::from_millis(200));
    let begun = Instant::now();
    cancel.cancel();
    let (is_done, ended) = waiting.join().map_err(|_| "it panicked")?;
    let took = ended.checked_duration_since(begun).filter(|_| !is_done);
    Ok(took.ok_or("it did not wait")?)
}
