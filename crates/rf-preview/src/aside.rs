//! Work on a thread that one can do without.
//!
//! What draws a file someone else wrote may go one call deeper for each thing inside another, and a
//! stack that overflows ends the program where a panic would not; and nothing stops it in the
//! middle. So it runs on a thread of its own, whose stack is large enough, and past some time nobody
//! waits for it any more. While [`MOST_LOST`] such threads run on, no other is started.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rf_vfs::CancelToken;

use crate::guarded;

/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How many threads may run on with what nobody waits for, and how long the next work waits for one
/// of them to end.
const MOST_LOST: u32 = 2;
const PATIENCE: Duration = Duration::from_secs(2);

/// The threads that run on with what nobody waits for.
static LOST: AtomicU32 = AtomicU32::new(0);

/// Why nothing came of the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GivenUp {
    /// The [`CancelToken`] stopped it.
    Stopped,
    /// It took too long, or too much runs on already.
    Late,
    /// It panicked, or there is no thread for it.
    Failed,
}

/// What `make` makes on a thread with a stack of `stack` bytes, unless it takes longer than `latest`
/// or `cancel` stops it: it runs on then, and nobody waits for it.
pub fn aside<T: Send + 'static>(
    stack: usize,
    latest: Duration,
    cancel: &CancelToken,
    make: impl FnOnce() -> T + Send + 'static,
) -> Result<T, GivenUp> {
    let started = Instant::now();
    while LOST.load(Ordering::Relaxed) >= MOST_LOST {
        if cancel.is_cancelled() {
            return Err(GivenUp::Stopped);
        }
        if started.elapsed() > PATIENCE {
            return Err(GivenUp::Late);
        }
        thread::sleep(LOOK);
    }
    // Without room: what is sent is taken, or the sender learns that nobody waits.
    let (tell, hear) = mpsc::sync_channel(0);
    thread::Builder::new()
        .name("drawing".to_owned())
        .stack_size(stack)
        .spawn(move || {
            if tell.send(guarded(make)).is_err() {
                LOST.fetch_sub(1, Ordering::Relaxed);
            }
        })
        .map_err(|_| GivenUp::Failed)?;
    let started = Instant::now();
    let given_up = loop {
        match hear.recv_timeout(LOOK) {
            Ok(made) => return made.ok_or(GivenUp::Failed),
            Err(RecvTimeoutError::Disconnected) => return Err(GivenUp::Failed),
            Err(RecvTimeoutError::Timeout) if cancel.is_cancelled() => break GivenUp::Stopped,
            Err(RecvTimeoutError::Timeout) if started.elapsed() > latest => break GivenUp::Late,
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    // Before `hear` goes, which is what the thread learns it from.
    LOST.fetch_add(1, Ordering::Relaxed);
    Err(given_up)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STACK: usize = 256 * 1024;
    const LATEST: Duration = Duration::from_secs(15);

    /// Something that does not end until what is given with it is dropped.
    fn endless() -> (mpsc::Sender<()>, impl FnOnce() + Send) {
        let (end, ended) = mpsc::channel::<()>();
        (end, move || {
            let _ = ended.recv();
        })
    }

    #[test]
    fn what_does_not_end_is_given_up() {
        let cancel = CancelToken::new();
        let lost = || LOST.load(Ordering::Relaxed);
        let soon = Duration::from_millis(100);
        assert_eq!(aside(STACK, LATEST, &cancel, || 1), Ok(1));
        let panics = || panic!("a bug of the library's");
        assert_eq!(
            aside::<()>(STACK, LATEST, &cancel, panics),
            Err(GivenUp::Failed)
        );

        let (first, never) = endless();
        assert_eq!(aside(STACK, soon, &cancel, never), Err(GivenUp::Late));
        assert_eq!(lost(), 1);
        // One that is stopped is not waited for either.
        let (second, never) = endless();
        let stopped = CancelToken::new();
        let stop = stopped.clone();
        let stopping = thread::spawn(move || {
            thread::sleep(soon);
            stop.cancel();
        });
        let started = Instant::now();
        assert_eq!(aside(STACK, LATEST, &stopped, never), Err(GivenUp::Stopped));
        assert!(started.elapsed() < LATEST / 2);
        stopping.join().expect("a thread");
        assert_eq!(lost(), 2);

        // Enough of them run on: the next waits a while for one to end.
        assert_eq!(aside(STACK, LATEST, &cancel, || 1), Err(GivenUp::Late));
        assert_eq!(aside(STACK, LATEST, &stopped, || 1), Err(GivenUp::Stopped));
        let ending = thread::spawn(move || {
            thread::sleep(soon);
            drop(first);
        });
        assert_eq!(aside(STACK, LATEST, &cancel, || 1), Ok(1));
        ending.join().expect("a thread");
        assert_eq!(lost(), 1);
        drop(second);
        while lost() > 0 {
            thread::sleep(LOOK);
        }
    }
}
