#![allow(clippy::print_stderr, reason = "command-line tool")]

//! Writes a release's list of files, `update.json`, to stdout: the version, then each file's
//! name, SHA-256 and size, sorted by name. The bytes are `Manifest::to_json`'s, the form that
//! `Manifest::verified` reads, and the same files always give the same bytes.
//!
//! `cargo run -p rf-update --example update-list -- <version> <file>...`
//!
//! The release job (`.github/workflows/demo.yml`, job `release`) runs it on the release's files
//! and signs what it writes with `openssl pkeyutl -sign -rawin` (`update.json.sig`).

use std::io::{self, Write};
use std::process::ExitCode;

use rf_update::{Manifest, Version};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let version = args
        .next()
        .and_then(|text| text.to_str().and_then(Version::parse));
    let files: Vec<_> = args.collect();
    let Some(version) = version.filter(|_| !files.is_empty()) else {
        eprintln!("usage: update-list <x.y.z> <file>...");
        return ExitCode::FAILURE;
    };
    let json = match Manifest::of_files(version, &files) {
        Ok(manifest) => manifest.to_json(),
        Err(e) => {
            eprintln!("update-list: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_all(&json).and_then(|()| out.flush()) {
        eprintln!("update-list: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
