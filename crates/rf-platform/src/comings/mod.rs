//! Hears that disks come and go while the app runs: a stick that is plugged in, a card, a disc, a disk
//! image, a share that is connected, and each of them as it goes.
//!
//! It says only that the volumes of the system may have changed, and who hears it looks for itself
//! ([`Look`](crate::Look)). One disk may be told several times, and a disk that is told may not be ready
//! to be read yet. No disk is asked anything here, and nothing runs while nothing changes: the app waits
//! in the tray for days.
//!
//! - **Windows:** a window that is never shown, on a thread of its own. The system tells all top-level
//!   windows of a volume that came or went (`WM_DEVICECHANGE`), and File Explorer, where it runs, what
//!   became of the drives that it shows.
//! - **macOS:** the notifications of `NSWorkspace`, on the main thread.
//! - **Linux:** the kernel marks the list of what is mounted when it changes, and a thread waits for that.

use std::fmt;
use std::io;
use std::marker::PhantomData;
#[cfg(any(windows, target_os = "linux"))]
use std::{sync::mpsc, thread, time::Duration};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use self::linux as imp;
#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(windows)]
use self::windows as imp;

/// What is called for each change.
type OnChange = Box<dyn Fn() + Send>;

/// Hears of disks for as long as it lives ([`listen`]).
///
/// Dropping it ends that: a call that is under way is waited for, a second at most, and none begins
/// afterwards.
pub struct Listening {
    _backend: imp::Listening,
    /// It ends where it began, on every system: macOS calls on that thread.
    _here: PhantomData<*const ()>,
}

impl fmt::Debug for Listening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Listening").finish_non_exhaustive()
    }
}

/// Calls `on_change` each time the volumes of the system may have changed, until the [`Listening`] goes.
/// What changes after this has returned is told: who looks for the drives afterwards misses none.
///
/// Call it on the main thread, whose event loop has to run: macOS tells of disks there alone. There
/// `on_change` is called on that thread too, and on Windows and Linux on one of this module's own. So it
/// must only pass the word on, and never wait for the thread that drops the [`Listening`].
///
/// # Errors
/// When the system does not let it listen; on macOS also on another thread than the main one.
pub fn listen(on_change: impl Fn() + Send + 'static) -> io::Result<Listening> {
    Ok(Listening {
        _backend: imp::listen(Box::new(on_change))?,
        _here: PhantomData,
    })
}

/// The thread that hears, and how its end is waited for.
#[cfg(any(windows, target_os = "linux"))]
struct Hearer {
    /// Closed once the thread is through.
    through: mpsc::Receiver<()>,
}

#[cfg(any(windows, target_os = "linux"))]
impl Hearer {
    /// How long its end is waited for. It takes no time, unless who is called holds the thread up.
    const PATIENCE: Duration = Duration::from_secs(1);

    fn start(hears: impl FnOnce() + Send + 'static) -> io::Result<Hearer> {
        let (open, through) = mpsc::channel();
        thread::Builder::new()
            .name("rf-platform-comings".to_owned())
            .spawn(move || {
                hears();
                drop(open);
            })?;
        Ok(Hearer { through })
    }

    /// Waits for the end of the thread, which has been told to end.
    fn wait(&self) {
        let _ = self.through.recv_timeout(Hearer::PATIENCE);
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    use std::io;

    use super::OnChange;

    pub(super) struct Listening;

    pub(super) fn listen(_on_change: OnChange) -> io::Result<Listening> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;

    use super::*;

    /// Longer than anything here takes that is not to hang.
    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn it_ends_without_a_change_and_can_begin_again() {
        for _ in 0..3 {
            let (told, hears) = mpsc::channel();
            let listening = listen(move || {
                let _ = told.send(());
            });
            let listening = listening.expect("somebody listens");
            let other = listen(|| {}).expect("another listens beside it");
            drop(listening);
            // What was called is gone, so that nothing can call it any more. A disk of this machine may
            // have been told before.
            let end = loop {
                match hears.recv_timeout(LONG) {
                    Ok(()) => {}
                    Err(end) => break end,
                }
            };
            assert_eq!(end, RecvTimeoutError::Disconnected);
            drop(other);
        }
    }

    #[test]
    fn who_holds_the_thread_up_does_not_hold_up_the_end() {
        let (free, held) = mpsc::channel::<()>();
        let hearer = Hearer::start(move || {
            let _ = held.recv();
        });
        let hearer = hearer.expect("a thread");
        let start = Instant::now();
        hearer.wait();
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
        // And where nobody does, the end is there at once: the channel is closed.
        drop(free);
        assert_eq!(
            hearer.through.recv_timeout(LONG),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
