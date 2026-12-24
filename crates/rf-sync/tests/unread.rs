//! What cannot be read is not taken for missing: nothing is planned on its account.

mod common;

use std::sync::Arc;

use common::{Two, picture};
use rf_core::{Entry, EntryKind, Error, Result, Scheme, VPath};
use rf_sync::Side::{Left, Right};
use rf_sync::{Mode, Plan, Refused};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, LocalProvider, Mount, Provider,
    ReadStream, RenameMode, Vfs, WatchHandle, WatchSink, WriteMode, WriteStream,
};

/// The disk, but for one folder or file that it does not give.
#[derive(Debug)]
struct Fails {
    /// The name of what cannot be read.
    name: &'static str,
    /// The drive goes as it is read.
    drive_goes: bool,
    /// What cannot be read of the folder is passed over, and the list ends as if it were whole.
    silent: bool,
}

impl Fails {
    fn fails(&self, path: &VPath) -> Result<()> {
        if path.file_name().is_some_and(|name| name == self.name) {
            let why = std::io::ErrorKind::PermissionDenied.into();
            return Err(Error::io("list", path.clone(), why));
        }
        Ok(())
    }
}

impl Provider for Fails {
    fn scheme(&self) -> Scheme {
        Scheme::Local
    }
    fn capabilities(&self, path: &VPath) -> Capabilities {
        LocalProvider.capabilities(path)
    }
    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        // Some of what is in it comes before the error.
        let mut one = true;
        LocalProvider.list(dir, cancel, &mut |mut batch| {
            // As it is listed when nothing can be told of it but its name.
            for entry in batch.iter_mut().filter(|entry| entry.name == "bare") {
                *entry = Entry::new(entry.name.clone(), entry.kind);
            }
            if self.fails(dir).is_ok() {
                sink(batch);
            } else if std::mem::take(&mut one) {
                sink(batch.into_iter().take(1).collect());
            }
        })?;
        if self.silent {
            return Ok(());
        }
        self.fails(dir)
    }
    fn stat(&self, path: &VPath) -> Result<Entry> {
        LocalProvider.stat(path)
    }
    fn stat_target(&self, path: &VPath) -> Result<Entry> {
        LocalProvider.stat_target(path)
    }
    fn create_dir(&self, _: &VPath) -> Result<()> {
        unreachable!("a comparison writes nothing")
    }
    fn create_file(&self, _: &VPath) -> Result<()> {
        unreachable!("a comparison writes nothing")
    }
    fn rename(&self, _: &VPath, _: &VPath, _: RenameMode) -> Result<()> {
        unreachable!("a comparison writes nothing")
    }
    fn delete(&self, _: &VPath, _: DeleteMode) -> Result<Deleted> {
        unreachable!("a comparison writes nothing")
    }
    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
        self.fails(path)?;
        LocalProvider.open_read(path)
    }
    fn open_write(&self, _: &VPath, _: WriteMode) -> Result<Box<dyn WriteStream>> {
        unreachable!("a comparison writes nothing")
    }
    fn space(&self, path: &VPath) -> Result<Option<DiskSpace>> {
        LocalProvider.space(path)
    }
    fn mount(&self, path: &VPath) -> Option<Mount> {
        LocalProvider.mount(path)
    }
    fn is_mounted(&self, mount: &Mount) -> bool {
        !self.drive_goes && LocalProvider.is_mounted(mount)
    }
    fn watch(&self, _: &VPath, _: WatchSink) -> Result<WatchHandle> {
        unreachable!("a comparison looks once")
    }
}

fn on(disk: Fails) -> Vfs {
    let mut vfs = Vfs::with_local();
    vfs.register(Arc::new(disk));
    vfs
}

#[test]
fn a_folder_that_cannot_be_read_takes_nothing_with_it() {
    for there in [Left, Right] {
        let two = Two::new();
        two.put(there, "up/closed/a", "", 0)
            .put(there, "up/closed/b", "", 0)
            .put(there, "up/gone", "", 0)
            .put(there.other(), "file", "", 0);
        // The other side has the folder with more in it, and then has none of it.
        for beside in [true, false] {
            let folder = two.folder(there.other()).join("up");
            if beside {
                two.put(there.other(), "up/closed/c", "", 0);
            } else {
                std::fs::remove_dir_all(folder).unwrap();
            }
            let vfs = on(Fails {
                name: "closed",
                drive_goes: false,
                silent: false,
            });
            let compared = two.try_compare(&vfs).unwrap();
            let rows = picture(&compared);
            let closed: Vec<_> = rows.iter().filter(|r| r.starts_with("up/closed")).collect();
            assert_eq!(closed.len(), 1, "{rows:?}");
            assert!(closed[0].contains("Unread("), "{rows:?}");
            for mode in [Mode::Update, Mode::Mirror, Mode::Both] {
                let plan = Plan::of(&compared, mode);
                let work = plan.work(&compared);
                let closed = |path: &VPath| {
                    let path = path.as_local().unwrap();
                    path.ends_with("closed") || path.ends_with("up")
                };
                assert!(!work.deletes.iter().any(|it| closed(&it.path)));
                assert!(!work.copies.iter().any(|it| closed(&it.from)));
                assert_eq!(plan.sums(&compared).troubles, 1);
                // What is deleted is counted as it is done: the folder above stays.
                let deleted = u64::try_from(work.deletes.len()).unwrap();
                assert_eq!(plan.sums(&compared).deletes(), deleted);
            }
        }
    }
}

#[test]
fn a_drive_that_goes_ends_the_comparison() {
    let two = Two::new();
    two.put(Left, "closed/a", "", 0).put(Right, "b", "", 0);
    let vfs = on(Fails {
        name: "closed",
        drive_goes: true,
        silent: false,
    });
    // Both sides are on it: either may be the first to see that.
    assert!(matches!(two.try_compare(&vfs), Err(Refused::Io(_, _))));
}

/// A list passes over what is not there any more by the time it is looked at: that of the last folder may
/// end short without an error, and what is missing in it is on the drive.
#[test]
fn a_drive_that_goes_without_a_word_ends_the_comparison_too() {
    let two = Two::new();
    two.both("a", "", 0).both("b", "", 0);
    let vfs = on(Fails {
        name: "left",
        drive_goes: true,
        silent: true,
    });
    assert!(matches!(two.try_compare(&vfs), Err(Refused::Io(_, _))));
}

#[test]
fn files_that_nothing_is_known_of_are_not_alike() {
    let mut two = Two::new();
    two.put(Left, "bare", "one", 0).put(Right, "bare", "two", 0);
    for (content, name, says) in [
        (false, "", "bare Differs"),
        (true, "", "bare Differs Changing"),
        (true, "bare", "bare Differs Unread(Left, PermissionDenied)"),
    ] {
        two.ask.content = content;
        let vfs = on(Fails {
            name,
            drive_goes: false,
            silent: false,
        });
        assert_eq!(picture(&two.try_compare(&vfs).unwrap()), [says]);
    }
}

#[test]
fn a_compared_folder_that_cannot_be_read_is_an_error() {
    for (name, side) in [("left", Left), ("right", Right)] {
        let two = Two::new();
        two.both("a", "", 0);
        let vfs = on(Fails {
            name,
            drive_goes: false,
            silent: false,
        });
        match two.try_compare(&vfs) {
            Err(Refused::Io(told, _)) => assert_eq!(told, side),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_file_that_cannot_be_read_is_not_taken_for_another() {
    let mut two = Two::new();
    two.ask.content = true;
    two.both("closed", "abc", 0).both("open", "abc", 0);
    let vfs = on(Fails {
        name: "closed",
        drive_goes: false,
        silent: false,
    });
    let compared = two.try_compare(&vfs).unwrap();
    assert_eq!(
        picture(&compared),
        ["closed Same Unread(Left, PermissionDenied)", "open Same"]
    );
    assert_eq!(
        compared.rows[0].left.as_ref().unwrap().kind,
        EntryKind::File
    );
    assert!(Plan::of(&compared, Mode::Mirror).work(&compared).is_empty());
}
