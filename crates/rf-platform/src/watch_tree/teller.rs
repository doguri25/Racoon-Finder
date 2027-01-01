//! Who is told of the changes, and until when.

#![cfg_attr(
    not(any(test, windows, target_os = "macos")),
    allow(dead_code, reason = "used where trees are watched; tested on every OS")
)]

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

use super::{Tell, TreeEvent, TreeMark};

/// Calls one [`Tell`], from any thread and one call at a time, and not at all once it is over.
pub(super) struct Teller {
    held: Mutex<Held>,
    over: AtomicBool,
    /// The thread that makes a call just now.
    calling: Mutex<Option<ThreadId>>,
}

/// What a call says.
type Call = (Vec<TreeEvent>, Option<TreeMark>);

struct Held {
    tell: Option<Tell>,
    /// What the first call says, until it is made.
    first: Option<Call>,
}

impl Teller {
    /// `lost` is for a history that cannot be gone on from.
    pub(super) fn new(tell: Tell, lost: bool, mark: Option<TreeMark>) -> Teller {
        let first = if lost {
            vec![TreeEvent::Lost]
        } else {
            Vec::new()
        };
        Teller {
            held: Mutex::new(Held {
                tell: Some(tell),
                first: Some((first, mark)),
            }),
            over: AtomicBool::new(false),
            calling: Mutex::new(None),
        }
    }

    /// Makes the first call, unless an event has come before this: then it was made ahead of that.
    pub(super) fn begin(&self) {
        self.call(None);
    }

    /// Tells `events`, after the first call. With [`TreeEvent::Ended`] it is over.
    pub(super) fn tell(&self, events: Vec<TreeEvent>, mark: Option<TreeMark>) {
        self.call(Some((events, mark)));
    }

    /// Nothing is told once this has returned. It waits for a call that is being made, unless it is made
    /// in that call.
    pub(super) fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
        // In a call of this thread's own what is called is in use, and goes as the call ends.
        if *lock(&self.calling) != Some(std::thread::current().id()) {
            let tell = lock(&self.held).tell.take();
            // It may hold what ends this, as the watch itself.
            drop(tell);
        }
    }

    fn call(&self, then: Option<Call>) {
        let mut held = lock(&self.held);
        *lock(&self.calling) = Some(std::thread::current().id());
        let first = held.first.take();
        for (events, mark) in first.into_iter().chain(then) {
            if self.over.load(Ordering::SeqCst) {
                break;
            }
            if events.last() == Some(&TreeEvent::Ended) {
                self.over.store(true, Ordering::SeqCst);
            }
            if let Some(tell) = &mut held.tell {
                tell(events, mark);
            }
        }
        let over = self.over.load(Ordering::SeqCst);
        let gone = if over { held.tell.take() } else { None };
        // While the next call still waits: it notes its own thread here.
        *lock(&self.calling) = None;
        drop(held);
        // As in `end`.
        drop(gone);
    }
}

/// What is locked; a thread that panicked does not make it unusable.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl fmt::Debug for Teller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Teller")
            .field("over", &self.over)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, OnceLock, TryLockError};
    use std::time::Duration;

    use super::*;

    const MARK: TreeMark = TreeMark {
        event: 7,
        journal: [1; 16],
    };

    fn teller(lost: bool) -> (Teller, Receiver<Call>) {
        let (calls, told) = mpsc::channel();
        let tell = Box::new(move |events, mark| {
            let _ = calls.send((events, mark));
        });
        (Teller::new(tell, lost, Some(MARK)), told)
    }

    fn changed() -> Vec<TreeEvent> {
        vec![TreeEvent::Changed(PathBuf::from("a"))]
    }

    #[test]
    fn the_first_call_comes_before_any_event() {
        let (teller, told) = teller(false);
        // The system was quicker than the one who starts the watch.
        teller.tell(changed(), None);
        teller.begin();
        let calls: Vec<Call> = told.try_iter().collect();
        assert_eq!(calls, [(vec![], Some(MARK)), (changed(), None)]);
    }

    #[test]
    fn a_history_that_is_not_there_is_told_first() {
        let (teller, told) = teller(true);
        teller.begin();
        let calls: Vec<Call> = told.try_iter().collect();
        assert_eq!(calls, [(vec![TreeEvent::Lost], Some(MARK))]);
    }

    #[test]
    fn nothing_is_told_after_the_end() {
        let (teller, told) = teller(false);
        teller.begin();
        assert_eq!(told.try_iter().count(), 1);
        teller.end();
        teller.tell(changed(), None);
        // What it was to be told with is gone too, and with it all that it held.
        assert!(matches!(
            told.recv_timeout(Duration::from_secs(30)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn nothing_follows_ended() {
        let (teller, told) = teller(false);
        teller.tell(vec![TreeEvent::Ended], None);
        teller.tell(changed(), None);
        let calls: Vec<Call> = told.try_iter().collect();
        assert_eq!(
            calls,
            [(vec![], Some(MARK)), (vec![TreeEvent::Ended], None)]
        );
    }

    /// As when the watch is dropped by what it tells.
    #[test]
    fn it_can_be_ended_in_a_call() {
        let itself: Arc<OnceLock<Arc<Teller>>> = Arc::default();
        let (calls, told) = mpsc::channel();
        let known = Arc::clone(&itself);
        let teller = Arc::new(Teller::new(
            Box::new(move |events, _| {
                known.get().unwrap().end();
                calls.send(events).unwrap();
            }),
            false,
            None,
        ));
        itself.set(Arc::clone(&teller)).unwrap();
        std::thread::spawn(move || {
            teller.begin();
            teller.tell(changed(), None);
        });
        assert_eq!(told.recv_timeout(Duration::from_secs(30)), Ok(vec![]));
        assert!(matches!(
            told.recv_timeout(Duration::from_secs(30)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    /// Else the end of one call could wipe out who makes the next, and that one could not end the watch: it
    /// would wait for itself.
    #[test]
    fn who_calls_is_forgotten_before_the_next_can_call() {
        let (calls, told) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let teller = Arc::new(Teller::new(
            Box::new(move |_, _| {
                calls.send(()).unwrap();
                let _ = wait.recv();
            }),
            false,
            None,
        ));
        let caller = std::thread::spawn({
            let teller = Arc::clone(&teller);
            move || teller.begin()
        });
        told.recv_timeout(Duration::from_secs(30)).unwrap();
        // The call ends, and cannot forget its thread while this is held.
        let calling = lock(&teller.calling);
        assert_eq!(*calling, Some(caller.thread().id()));
        drop(go);
        for _ in 0..50 {
            let next = teller.held.try_lock();
            assert!(matches!(next, Err(TryLockError::WouldBlock)));
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(calling);
        caller.join().unwrap();
        assert_eq!(*lock(&teller.calling), None);
    }

    #[test]
    fn the_end_waits_for_a_call_that_is_being_made() {
        let (calls, told) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let done = Arc::new(AtomicBool::new(false));
        let is_done = Arc::clone(&done);
        let teller = Arc::new(Teller::new(
            Box::new(move |_, _| {
                calls.send(()).unwrap();
                let _ = wait.recv();
                done.store(true, Ordering::SeqCst);
            }),
            false,
            None,
        ));
        let caller = std::thread::spawn({
            let teller = Arc::clone(&teller);
            move || teller.begin()
        });
        told.recv_timeout(Duration::from_secs(30)).unwrap();
        let let_it = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(go);
        });
        teller.end();
        assert!(is_done.load(Ordering::SeqCst));
        caller.join().unwrap();
        let_it.join().unwrap();
    }
}
