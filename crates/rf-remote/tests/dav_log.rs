//! What becomes of the password where others write logs. This is a test of its own: a program has one log.

#![cfg(feature = "dav")]

#[allow(dead_code, reason = "another test uses more of it")]
#[path = "common/httpd.rs"]
mod httpd;

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use httpd::{Habit, Httpd, LOGIN, Shape};
use rf_core::{Error, Scheme, VPath};
use rf_remote::profile::Service;
use rf_remote::provider::RemoteProvider;
use rf_remote::testkit::{PASSWORD, Shelf, profile_of};
use rf_vfs::{CancelToken, DeleteMode, Provider, RenameMode, WriteMode};

/// Keeps all that anybody writes.
struct Log(Mutex<String>);

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = format!("{} {}\n", record.target(), record.args());
        self.0.lock().unwrap().push_str(&line);
    }

    fn flush(&self) {}
}

static LOG: Log = Log(Mutex::new(String::new()));

#[test]
fn a_password_is_in_no_log_and_in_no_error() {
    log::set_logger(&LOG).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let nas = Httpd::new(Shape::Nextcloud);
    nas.put("a", "one");
    let shelf = Arc::new(Shelf::default());
    let mut profile = profile_of("127.0.0.1");
    profile.service = Service::Dav { tls: false };
    profile.port = nas.port;
    profile.plain_agreed = true;
    shelf.save(&profile, Some(PASSWORD));
    let provider = RemoteProvider::new(Arc::clone(&shelf) as _);
    let at = |name: &str| VPath::new(Scheme::Remote, profile.id.as_str(), &[name]).unwrap();

    let mut told = Vec::<Error>::new();
    let mut all = |habit: Option<Habit>| {
        nas.is_good_again();
        if let Some(habit) = habit {
            nas.has(habit);
        }
        let root = profile.root();
        let listed = provider.list(&root, &CancelToken::new(), &mut |_| {});
        told.extend(listed.err());
        let read = provider.open_read(&at("a")).map(|mut reader| {
            let read = reader.read_to_end(&mut Vec::new());
            told.extend(read.err().map(|error| Error::io("read", at("a"), error)));
        });
        told.extend(read.err());
        let put = provider
            .open_write_sized(&at("b"), WriteMode::CreateNew, 3)
            .and_then(|mut writer| {
                let written = writer.write_all(b"two");
                written.map_err(|error| Error::io("write", at("b"), error))?;
                writer.finish()
            });
        told.extend(put.err());
        let renamed = provider.rename(&at("b"), &at("c"), RenameMode::NoReplace);
        told.extend(renamed.err());
        let deleted = provider.delete(&at("c"), DeleteMode::Permanent);
        told.extend(deleted.err());
    };
    all(None);
    all(Some(Habit::WantsNoFiles));
    all(Some(Habit::WantsPaths));
    all(Some(Habit::BreaksOff));
    // From here on it does not know the password any more.
    all(Some(Habit::OnlyDigest));
    assert!(nas.asked().len() > 10);
    assert!(told.len() >= 4, "{told:?}");

    let log = LOG.0.lock().unwrap();
    // It is there, and it tells everything else.
    assert!(log.contains("PROPFIND") && log.contains("ureq"));
    let (_, packed) = LOGIN.split_once(' ').unwrap();
    for secret in [PASSWORD, packed] {
        assert!(!log.contains(secret));
        for error in &told {
            let words = format!("{error} {error:?} {provider:?}");
            assert!(!words.contains(secret));
        }
    }
    // Nor is there anything of what the server says in an error.
    for error in &told {
        assert!(!format!("{error} {error:?}").contains("secret plans"));
    }
}
