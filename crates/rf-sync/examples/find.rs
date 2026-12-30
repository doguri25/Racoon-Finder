//! Measures the search for files that are alike: `find FOLDER [FILES]` makes `FILES` small files (100 000
//! by default) in a new folder below `FOLDER`, every tenth of them the copy of another, looks for them by
//! each way, and takes them away again.

#![expect(clippy::print_stdout, reason = "it is a program for a terminal")]

use std::path::Path;
use std::time::Instant;

use rf_core::VPath;
use rf_sync::dups::{Ask, By, find};
use rf_vfs::{CancelToken, Vfs};

fn main() {
    let mut args = std::env::args().skip(1);
    let above = args.next().expect("a folder");
    let files: usize = args
        .next()
        .map_or(100_000, |it| it.parse().expect("a number"));
    let dir = Path::new(&above).join(format!("find-{}", std::process::id()));
    make(&dir, files);
    let vfs = Vfs::with_local();
    for (by, name) in [
        (By::NameAndSize, "name and size"),
        (By::Name, "name"),
        (By::Content, "content"),
        (By::Content, "content, again"),
    ] {
        let ask = Ask {
            folders: vec![VPath::local(&dir).expect("a path")],
            by,
            least: 1,
            never: Vec::new(),
            system: Vec::new(),
            everything: false,
        };
        let began = Instant::now();
        let found = find(&ask, &vfs, &CancelToken::new(), &|_| {}).expect("a search");
        println!(
            "by {name}: {} files, {} groups in {:.0} ms",
            found.files,
            found.groups.len(),
            began.elapsed().as_secs_f64() * 1000.0
        );
    }
    std::fs::remove_dir_all(&dir).expect("the folder goes");
}

/// `files` files in folders of a thousand. Each tenth is of the bytes, the size and the name of the one
/// before it, in a folder beside.
fn make(dir: &Path, files: usize) {
    for at in 0..files {
        let folder = dir.join(format!("{}", at / 1000));
        let beside = folder.join("beside");
        if at % 1000 == 0 {
            std::fs::create_dir_all(&beside).expect("a folder");
        }
        let is_copy = at % 10 == 9;
        let of = if is_copy { at - 1 } else { at };
        let within = if is_copy { &beside } else { &folder };
        let text = format!("{of:0width$}", width = 1000 + of % 3000);
        std::fs::write(within.join(format!("file {of}.txt")), text).expect("a file");
    }
}
