//! Linux: the kernel marks `/proc/self/mountinfo`, which lists what is mounted, each time that changes,
//! and `poll` waits for the mark. A second file, which the end writes to, wakes the thread for that.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;

use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use rustix::io::{Errno, write};

use super::{Hearer, OnChange};

/// What is mounted for this process, as the kernel lists it.
const MOUNTS: &str = "/proc/self/mountinfo";

pub(super) struct Listening {
    /// Written to, it ends the thread.
    end: Arc<OwnedFd>,
    hearer: Hearer,
}

pub(super) fn listen(on_change: OnChange) -> io::Result<Listening> {
    // The kernel counts the changes from when the list is opened.
    hear(File::open(MOUNTS)?, on_change)
}

/// Calls `on_change` each time `mounts` is marked.
fn hear(mounts: impl AsFd + Send + 'static, on_change: OnChange) -> io::Result<Listening> {
    let end = Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?);
    let ends = Arc::clone(&end);
    let hearer = Hearer::start(move || {
        while matches!(wait(&mounts, &ends), Ok(Heard::Change)) {
            on_change();
        }
    })?;
    Ok(Listening { end, hearer })
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = write(&self.end, &1_u64.to_ne_bytes());
        self.hearer.wait();
    }
}

/// What a wait ended with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Change,
    End,
}

/// Waits until `mounts` is marked, or `end` is written to, which counts for more. The kernel takes its mark
/// away as it tells of it, so that each change is told once.
fn wait(mounts: &impl AsFd, end: &impl AsFd) -> io::Result<Heard> {
    let marks = PollFlags::PRI | PollFlags::ERR;
    let mut files = [PollFd::new(mounts, marks), PollFd::new(end, PollFlags::IN)];
    loop {
        match poll(&mut files, None) {
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
            Ok(_) if !files[1].revents().is_empty() => return Ok(Heard::End),
            Ok(_) if files[0].revents().intersects(marks) => return Ok(Heard::Change),
            // Anything else would come again and again.
            Ok(_) => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    use rf_core::VPath;

    use super::*;
    use crate::{Look, RootKind, listed_roots, mounted_roots};

    /// Longer than anything here takes that is not to hang.
    const LONG: Duration = Duration::from_secs(60);

    /// A file that is marked as the kernel marks the list: `POLLERR`. It is the end of a pipe that
    /// nobody reads from, and stays marked.
    fn marked() -> io::PipeWriter {
        let (reads, writes) = io::pipe().expect("a pipe");
        drop(reads);
        writes
    }

    #[test]
    fn a_mark_and_the_end_are_told_apart() {
        let end = || eventfd(0, EventfdFlags::CLOEXEC).expect("an eventfd");
        let over = end();
        write(&over, &1_u64.to_ne_bytes()).expect("the end");
        // The end is heard beside what is not marked, and counts for more than a mark.
        let (_reads, calm) = io::pipe().expect("a pipe");
        let list = File::open(MOUNTS).expect("the list of the mounts");
        assert_eq!(wait(&marked(), &end()).expect("a wait"), Heard::Change);
        assert_eq!(wait(&calm, &over).expect("a wait"), Heard::End);
        assert_eq!(wait(&list, &over).expect("a wait"), Heard::End);
        assert_eq!(wait(&marked(), &over).expect("a wait"), Heard::End);
    }

    #[test]
    fn a_mark_calls_until_the_end() {
        let (told, hears) = mpsc::sync_channel(1);
        let on_change = move || {
            let _ = told.try_send(());
        };
        let listening = hear(marked(), Box::new(on_change)).expect("somebody listens");
        for _ in 0..3 {
            hears.recv_timeout(LONG).expect("a change");
        }
        drop(listening);
        while hears.recv_timeout(LONG).is_ok() {}
        assert_eq!(hears.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    /// A volume in memory where the desktops mount sticks; gone with this.
    struct Stick(PathBuf);

    impl Stick {
        fn new(name: &str) -> Stick {
            let stick = Stick(Path::new("/mnt").join(name));
            std::fs::create_dir(&stick.0).expect("a folder to mount on");
            stick
        }

        fn ran(&self, program: &str, args: &[&str]) {
            let run = Command::new(program).args(args).arg(&self.0).status();
            assert!(run.expect("a program of the system").success(), "{program}");
        }
    }

    impl Drop for Stick {
        fn drop(&mut self) {
            let _ = Command::new("umount").arg("-q").arg(&self.0).status();
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    /// Waits for a change after which `is_so`: others of this machine may be told before.
    fn told_until(hears: &Receiver<()>, what: &str, is_so: impl Fn() -> bool) {
        loop {
            hears.recv_timeout(LONG).expect(what);
            if is_so() {
                return;
            }
        }
    }

    #[test]
    #[ignore = "mounts a volume, which only root may"]
    fn a_stick_is_told_as_it_comes_and_as_it_goes() {
        let stick = Stick::new("USB-heard");
        let root = VPath::local(&stick.0).expect("a path");
        let kind = RootKind::Volume("USB-heard".into());
        let (told, hears) = mpsc::channel();
        let listening = super::super::listen(move || {
            let _ = told.send(());
        });
        let listening = listening.expect("somebody listens");
        let is_listed = || listed_roots().iter().any(|at| at.path == root);
        for _ in 0..3 {
            assert!(!is_listed());
            stick.ran("mount", &["-t", "tmpfs", "-o", "size=16m", "tmpfs"]);
            told_until(&hears, "the stick came", is_listed);
            assert!(mounted_roots().iter().any(|at| at.kind == kind));
            let look = Look::begin(|| {});
            assert!(look.wait(LONG));
            let found = look.found();
            let found = found.roots.iter().find(|found| found.root.path == root);
            let space = found.expect("the stick").space.expect("its space");
            assert_eq!(space.total, 16 << 20);
            stick.ran("umount", &[]);
            told_until(&hears, "the stick went", || !is_listed());
            assert!(mounted_roots().iter().all(|at| at.kind != kind));
        }
        drop(listening);
        while hears.recv_timeout(LONG).is_ok() {}
        assert_eq!(hears.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
