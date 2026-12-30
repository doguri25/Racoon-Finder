//! Two folders for a test, and what comparing them shows.
#![allow(dead_code, reason = "each test file uses some of it")]

pub mod odd;

use std::fs::{self, File};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use rf_core::VPath;
use rf_sync::{Ask, Compared, Refused, Side, compare};
use rf_vfs::{CancelToken, NameFolding, Vfs};
use tempfile::TempDir;

pub struct Two {
    pub root: TempDir,
    pub ask: Ask,
}

/// `seconds` after a moment all tests take for the first.
pub fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds)
}

impl Two {
    pub fn new() -> Two {
        let root = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            fs::create_dir(root.path().join(name)).unwrap();
            VPath::local(root.path().join(name)).unwrap()
        };
        let ask = Ask {
            left: folder("left"),
            right: folder("right"),
            folding: NameFolding::Exact,
            content: false,
        };
        Two { root, ask }
    }

    pub fn folder(&self, side: Side) -> PathBuf {
        self.root.path().join(match side {
            Side::Left => "left",
            Side::Right => "right",
        })
    }

    /// A file of `side` that was changed at `seconds`; the folders on the way are made.
    pub fn put(&self, side: Side, path: &str, text: &str, seconds: u64) -> &Two {
        let path = self.folder(side).join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(at(seconds)).unwrap();
        self
    }

    /// The same file on both sides.
    pub fn both(&self, path: &str, text: &str, seconds: u64) -> &Two {
        self.put(Side::Left, path, text, seconds)
            .put(Side::Right, path, text, seconds)
    }

    pub fn dir(&self, side: Side, path: &str) -> &Two {
        fs::create_dir_all(self.folder(side).join(path)).unwrap();
        self
    }

    pub fn try_compare(&self, vfs: &Vfs) -> Result<Compared, Refused> {
        compare(&self.ask, vfs, &CancelToken::new(), &|_| {})
    }

    pub fn compared(&self) -> Compared {
        self.try_compare(&Vfs::with_local()).unwrap()
    }

    /// Each row as `folder/name State`, with what is the matter with it.
    pub fn rows(&self) -> Vec<String> {
        picture(&self.compared())
    }
}

pub fn picture(compared: &Compared) -> Vec<String> {
    let row = |(at, row): (usize, &rf_sync::Row)| {
        let mut way = vec![row.name.to_str().unwrap()];
        let mut above = row.parent;
        while let Some(folder) = above {
            way.push(compared.rows[folder].name.to_str().unwrap());
            above = compared.rows[folder].parent;
        }
        way.reverse();
        assert_eq!(usize::from(row.depth) + 1, way.len());
        assert!(row.end > at && row.end <= compared.rows.len());
        let trouble = row.trouble.map(|it| format!(" {it:?}")).unwrap_or_default();
        format!("{} {:?}{trouble}", way.join("/"), row.state)
    };
    compared.rows.iter().enumerate().map(row).collect()
}
