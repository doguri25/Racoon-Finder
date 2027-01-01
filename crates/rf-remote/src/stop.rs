//! What ends a call that waits for a server: somebody cancelled it, or it took too long.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

/// Why a connection was ended from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    Cancelled,
    Slow,
    /// The connection is not wanted any more: it lay idle, or the app goes.
    Ended,
}

/// Ends what a connection waits for. A session tells it how ([`on_pull`](Self::on_pull)): by closing its
/// socket, or by dropping the future of a channel. Whoever pulls it takes the session for lost.
///
/// From then on nothing of the session may wait: not the call that runs, nor one that comes after it, nor
/// dropping it.
#[derive(Clone, Default)]
pub(crate) struct Stop(Arc<Mutex<Line>>);

#[derive(Default)]
struct Line {
    why: Option<Why>,
    next: u64,
    ends: Vec<(u64, End)>,
}

type End = Arc<dyn Fn() + Send + Sync>;

impl Stop {
    pub(crate) fn why(&self) -> Option<Why> {
        self.line(|line| line.why)
    }

    /// Ends it, for `why` unless it was ended before.
    pub(crate) fn pull(&self, why: Why) {
        let ends: Vec<End> = self.line(|line| {
            line.why.get_or_insert(why);
            line.ends.iter().map(|(_, end)| Arc::clone(end)).collect()
        });
        for end in ends {
            end();
        }
    }

    /// Has `end` called when this is pulled, which is at once when it was before. It is not called any
    /// more once the answer is dropped. It must not wait.
    pub(crate) fn on_pull(&self, end: impl Fn() + Send + Sync + 'static) -> OnPull {
        let end: End = Arc::new(end);
        let (number, was_pulled) = self.line(|line| {
            line.next += 1;
            line.ends.push((line.next, Arc::clone(&end)));
            (line.next, line.why.is_some())
        });
        if was_pulled {
            end();
        }
        OnPull {
            stop: self.clone(),
            number,
        }
    }

    fn line<T>(&self, use_it: impl FnOnce(&mut Line) -> T) -> T {
        use_it(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl fmt::Debug for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Stop").field(&self.why()).finish()
    }
}

/// Until it is dropped, something is called when a [`Stop`] is pulled.
#[derive(Debug)]
#[must_use = "it is called for as long as this is held"]
pub(crate) struct OnPull {
    stop: Stop,
    number: u64,
}

impl Drop for OnPull {
    fn drop(&mut self) {
        let mine = |(number, _): &(u64, End)| *number == self.number;
        let end = self.stop.line(|line| {
            let at = line.ends.iter().position(mine)?;
            Some(line.ends.swap_remove(at))
        });
        // What it holds may have a `Stop` in it, whose lock is free only now.
        drop(end);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn what_waits_is_ended_once_it_is_pulled() {
        let (stop, called) = (Stop::default(), Arc::new(AtomicU32::new(0)));
        let count = |by: u32| {
            let called = Arc::clone(&called);
            move || {
                called.fetch_add(by, Ordering::Relaxed);
            }
        };
        let first = stop.on_pull(count(1));
        let gone = stop.on_pull(count(10));
        drop(gone);
        assert_eq!(stop.why(), None);

        stop.clone().pull(Why::Slow);
        assert_eq!(called.load(Ordering::Relaxed), 1);
        // The first reason stands.
        stop.pull(Why::Cancelled);
        assert_eq!(stop.why(), Some(Why::Slow));

        // Too late to wait for it.
        drop(first);
        let _late = stop.on_pull(count(100));
        assert_eq!(called.load(Ordering::Relaxed), 102);
    }
}
