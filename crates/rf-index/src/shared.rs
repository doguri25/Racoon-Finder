//! A store that several threads share ([`Shared`]).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::store::Store;

/// How long who wants to write lets others in first.
const PATIENCE: Duration = Duration::from_millis(2);

/// A store behind its lock. Who writes much does it in short pieces, and between two of them those who wait
/// have their turn. The lock alone does not see to that: it is free for an instant, and taken again before
/// any of them is awake, a hundred times in a row.
#[derive(Debug)]
pub(crate) struct Shared {
    store: RwLock<Store>,
    /// How many wait to look at it.
    waiting: AtomicUsize,
}

impl Shared {
    pub(crate) fn new(store: Store) -> Shared {
        Shared {
            store: RwLock::new(store),
            waiting: AtomicUsize::new(0),
        }
    }

    pub(crate) fn read(&self) -> RwLockReadGuard<'_, Store> {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        let store = self.store.read().unwrap_or_else(PoisonError::into_inner);
        self.waiting.fetch_sub(1, Ordering::Relaxed);
        store
    }

    pub(crate) fn write(&self) -> RwLockWriteGuard<'_, Store> {
        self.write_after(PATIENCE)
    }

    /// Waits until all are in who wait to look, `patience` at most, and then for the store itself.
    fn write_after(&self, patience: Duration) -> RwLockWriteGuard<'_, Store> {
        if self.waiting.load(Ordering::Relaxed) > 0 {
            let start = Instant::now();
            while self.waiting.load(Ordering::Relaxed) > 0 && start.elapsed() < patience {
                thread::yield_now();
            }
        }
        self.store.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    #[test]
    fn who_waits_to_look_comes_before_the_next_write() {
        let store = Shared::new(Store::new("top".into()));
        for _ in 0..200 {
            let has_looked = AtomicBool::new(false);
            thread::scope(|scope| {
                let first = store.write();
                scope.spawn(|| {
                    let _store = store.read();
                    has_looked.store(true, Ordering::Relaxed);
                });
                while store.waiting.load(Ordering::Relaxed) == 0 {
                    thread::yield_now();
                }
                drop(first);
                // So long that it is never the time that ends it.
                let _next = store.write_after(Duration::from_mins(10));
                assert!(has_looked.load(Ordering::Relaxed));
            });
        }
    }
}
