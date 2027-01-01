//! A flag that tells a long-running operation to stop.
//!
//! Most calls of a provider take no token: a disk answers soon enough, and whoever calls looks at the
//! token between two calls. A server may not answer for a long time, so the thread that works for
//! somebody says so once ([`working`]), and a provider that waits for a network looks there
//! ([`CancelToken::current`]).

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rf_core::{Error, Result};

/// A cancellation flag shared between the caller and the operation it started.
///
/// Clones share one flag: cancelling any clone cancels them all. The operation polls the
/// token (at least between batches of work); cancelling never interrupts a call that is
/// already in progress, but for one that waits for a server ([`working`]). A token cannot be reset,
/// so a new operation takes a new token.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> CancelToken {
        CancelToken::default()
    }

    /// Cancels this token and every clone of it.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// The token that cancels what this thread is doing now, as [`working`] said. `None` when nobody
    /// said so, and then nothing ends a call early.
    pub fn current() -> Option<CancelToken> {
        CURRENT
            .try_with(|current| current.borrow().clone())
            .ok()
            .flatten()
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// The flag itself, for a library that looks at one. It is for looking at alone.
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }

    /// `Err(Error::Cancelled)` once the token is cancelled, so an operation can write
    /// `cancel.check()?` between steps.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<CancelToken>> = const { RefCell::new(None) };
}

/// Says that what this thread does from now on is cancelled by `cancel`, until the answer is dropped;
/// then it is what it was before. It is for this thread alone, and so is the answer:
///
/// ```compile_fail
/// fn another_thread(_: impl Send) {}
/// another_thread(rf_vfs::working(&rf_vfs::CancelToken::new()));
/// ```
#[must_use = "it lasts for as long as it is held"]
pub fn working(cancel: &CancelToken) -> Working {
    Working {
        before: CURRENT.replace(Some(cancel.clone())),
        of_this_thread: PhantomData,
    }
}

/// While it is held, [`CancelToken::current`] gives the token of this thread's work.
#[derive(Debug)]
pub struct Working {
    before: Option<CancelToken>,
    of_this_thread: PhantomData<*const ()>,
}

impl Drop for Working {
    fn drop(&mut self) {
        let before = self.before.take();
        // The thread may be ending, and then there is nothing to go back to.
        let _ = CURRENT.try_with(|current| current.replace(before));
    }
}
