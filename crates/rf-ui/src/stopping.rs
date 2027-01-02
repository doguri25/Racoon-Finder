//! Workers that use the network and were told to stop, for the one who waits for them: curl is not to
//! outlive the app.

use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// Workers that were told to stop. Each ends its channel as it ends.
#[derive(Debug, Default)]
pub struct Stopping(Vec<Receiver<()>>);

impl Stopping {
    pub fn new(workers: Vec<Receiver<()>>) -> Stopping {
        Stopping(workers)
    }

    /// These and `others`, to wait for all of them at once.
    #[must_use]
    pub fn and(mut self, others: Stopping) -> Stopping {
        self.0.extend(others.0);
        self
    }

    /// Waits for the workers to end, `bound` at most in all, and says whether they all did; one
    /// that did not is noted in the log. Blocks: the end's worker.
    pub fn wait(self, bound: Duration) -> bool {
        let until = Instant::now() + bound;
        let ended = self.0.into_iter().all(|done| {
            let left = until.saturating_duration_since(Instant::now());
            matches!(
                done.recv_timeout(left),
                Ok(()) | Err(RecvTimeoutError::Disconnected)
            )
        });
        if !ended {
            log("what used the network had not stopped as the app ended");
        }
        ended
    }
}

/// Whether the worker of `done` has not ended yet.
pub(crate) fn is_running(done: &Receiver<()>) -> bool {
    matches!(done.try_recv(), Err(TryRecvError::Empty))
}

#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log(line: &str) {
    eprintln!("{line}");
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// A worker that does not end holds the end no longer than the bound; one that ended, or
    /// was never there, not at all. All of them have the one bound together.
    #[test]
    fn a_worker_that_does_not_stop_is_waited_for_no_longer_than_the_bound() {
        let long = Duration::from_secs(60);
        let (_running, done) = mpsc::channel::<()>();
        let (ended, done_too) = mpsc::channel::<()>();
        assert!(is_running(&done) && is_running(&done_too));
        drop(ended);
        assert!(!is_running(&done_too));
        let started = Instant::now();
        let both = Stopping::new(vec![done_too]).and(Stopping::new(vec![done]));
        assert!(!both.wait(Duration::from_millis(50)));
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert!(Stopping::default().and(Stopping::default()).wait(long));
        assert!(started.elapsed() < long);
    }
}
