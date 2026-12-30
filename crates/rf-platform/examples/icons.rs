#![allow(clippy::print_stdout, reason = "command-line example")]
//! How long the system takes to give the icons that a list shows: those of the kinds first, then those of
//! items that have their own. Prints one line for each; CI runs it where there is no other machine to try.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rf_platform::icons::{self, Icon, IconKind};

/// Kinds that a folder of documents, pictures and downloads has.
const KINDS: [&str; 20] = [
    "txt", "pdf", "docx", "xlsx", "pptx", "hwp", "jpg", "png", "mp3", "mp4", "zip", "7z", "html",
    "json", "rs", "py", "csv", "svg", "exe", "iso",
];

/// Folders whose items have icons of their own.
const PROGRAMS: [&str; 3] = [
    r"C:\Windows\System32",
    "/System/Applications",
    "/usr/share/applications",
];

fn main() {
    let _stay = icons::stay();
    let kinds: Vec<IconKind> = std::iter::once(IconKind::Folder)
        .chain(KINDS.map(|kind| IconKind::File(Some(kind.to_owned()))))
        .collect();
    for size in [16, 32, 96, 256] {
        for turn in ["first", "again"] {
            let each: Vec<f64> = kinds
                .iter()
                .map(|kind| timed(|| icons::kind_icon(kind, size)))
                .collect();
            tell(&format!("kinds at {size}, {turn}"), &each);
        }
    }
    let items = programs();
    for size in [16, 96] {
        for turn in ["first", "again"] {
            let each: Vec<f64> = items
                .iter()
                .map(|item| timed(|| icons::item_icon(item, size)))
                .collect();
            tell(&format!("programs at {size}, {turn}"), &each);
        }
    }
}

/// Up to 30 of the programs this system has.
fn programs() -> Vec<PathBuf> {
    let is_program = |path: &PathBuf| {
        let kind = path.extension().and_then(|kind| kind.to_str());
        kind.is_some_and(|kind| ["exe", "app", "desktop"].contains(&kind))
    };
    let listed = |folder: &&str| std::fs::read_dir(Path::new(folder)).ok();
    let mut found: Vec<PathBuf> = PROGRAMS
        .iter()
        .filter_map(listed)
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(is_program)
        .collect();
    found.sort();
    found.truncate(30);
    found
}

/// The milliseconds that `ask` takes.
fn timed(ask: impl FnOnce() -> Icon) -> f64 {
    let since = Instant::now();
    let icon = ask();
    let took = since.elapsed().as_secs_f64() * 1000.0;
    if let Icon::Failed(why) = icon {
        println!("  failed: {why}");
    }
    took
}

fn tell(what: &str, each: &[f64]) {
    let sum: f64 = each.iter().sum();
    let longest = each.iter().copied().fold(0.0, f64::max);
    let count = each.len();
    println!("{what}: {count} in {sum:.1} ms, the longest {longest:.1} ms");
}
