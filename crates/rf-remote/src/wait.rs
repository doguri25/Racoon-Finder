//! Time: how much of it a server gets for what, and how long one that is gone is left alone.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// What a server may take to answer the door, and then to let somebody in. Each is counted in all: a
/// server that gives a byte now and then would hold on to a read for ever.
pub(crate) const CONNECT: Duration = Duration::from_secs(10);
pub(crate) const LOGIN: Duration = Duration::from_secs(10);

/// What it may take for a short command, and for a list.
pub(crate) const COMMAND: Duration = Duration::from_secs(30);
pub(crate) const LISTING: Duration = Duration::from_secs(120);

/// How much a server copies in a second at least, or takes in of a file that has come.
const COPIES: u64 = 10 * 1024 * 1024;

/// What it may take for something that it does by itself with a whole file of `size` bytes. Nothing is heard
/// of it before its end: it copies the file, or hands it on to another server that stands behind it.
pub(crate) fn whole_file(size: u64) -> Duration {
    COMMAND + Duration::from_secs(size / COPIES)
}

/// A transfer has to move [`STEADY`] bytes in this time.
pub(crate) const STALLED: Duration = Duration::from_secs(30);
const STEADY: u64 = 4 * 1024;

/// How long somebody waits for a connection while no other one moves anything.
pub(crate) const QUEUE: Duration = Duration::from_secs(30);

/// How often who waits for a connection is told that something still comes on it.
pub(crate) const TOLD: Duration = Duration::from_secs(1);

/// How long a server that took no more connections is not asked for another one. Others may have gone then.
pub(crate) const FULL: Duration = Duration::from_secs(60);

/// How long a connection is kept that nobody uses.
pub(crate) const IDLE: Duration = Duration::from_secs(120);

/// After lying idle for so long, a connection is asked whether it lives before it is used: a change is not
/// said twice, and one that died without a word would take all the time of a command to be found dead.
pub(crate) const DOUBTFUL: Duration = Duration::from_secs(10);
/// What it may take for an answer to that.
pub(crate) const PROOF: Duration = Duration::from_secs(5);

/// What all that is cleaned up after a cancel may take together.
pub(crate) const CLEANUP: Duration = Duration::from_secs(2);

/// How often what waits is looked at.
pub(crate) const GLANCE: Duration = Duration::from_millis(100);

/// The longest pause between two tries to connect.
const LONGEST: Duration = Duration::from_secs(60);

/// How long a server is left alone that could not be reached `failures` times in a row: 1, 2, 4 … 60
/// seconds.
pub(crate) fn pause(failures: u32) -> Duration {
    let doubled = failures.saturating_sub(1).min(6);
    Duration::from_secs(1 << doubled).min(LONGEST)
}

/// The time. A test lets some of it pass.
#[derive(Clone, Debug, Default)]
pub(crate) struct Clock {
    /// By how many milliseconds it is ahead.
    ahead: Arc<AtomicU64>,
    /// The time it is ahead of, where that is not the real one.
    since: Option<Instant>,
}

impl Clock {
    pub(crate) fn now(&self) -> Instant {
        let ahead = Duration::from_millis(self.ahead.load(Ordering::Acquire));
        self.since.unwrap_or_else(Instant::now) + ahead
    }

    /// One that stands still.
    #[cfg(any(test, feature = "testkit"))]
    pub(crate) fn still() -> Clock {
        Clock {
            since: Some(Instant::now()),
            ..Clock::default()
        }
    }

    #[cfg(any(test, feature = "testkit"))]
    pub(crate) fn let_pass(&self, time: Duration) {
        let time = u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        self.ahead.fetch_add(time, Ordering::AcqRel);
    }
}

/// Whether a transfer moves. Only the time counts that its calls take: one whose owner does something
/// else for a while is not slow.
#[derive(Debug, Default)]
pub(crate) struct Flow {
    waited: Duration,
    moved: u64,
}

impl Flow {
    /// What the next call may take.
    pub(crate) fn left(&self) -> Duration {
        STALLED.saturating_sub(self.waited)
    }

    /// Takes note of a call. `false` when the transfer is too slow to go on.
    pub(crate) fn passed(&mut self, time: Duration, bytes: u64) -> bool {
        self.waited += time;
        self.moved += bytes;
        if self.moved >= STEADY {
            *self = Flow::default();
        }
        self.waited < STALLED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_get_longer() {
        let pauses: Vec<u64> = (1..=9).map(|failures| pause(failures).as_secs()).collect();
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(pause(u32::MAX), LONGEST);
    }

    #[test]
    fn a_large_file_has_more_time() {
        assert_eq!(whole_file(0), COMMAND);
        assert_eq!(whole_file(1_000 * COPIES).as_secs(), 1_030);
    }

    #[test]
    fn a_transfer_that_drips_is_too_slow() {
        let second = Duration::from_secs(1);
        let mut flow = Flow::default();
        for _ in 0..29 {
            assert!(flow.passed(second, 1));
        }
        assert_eq!(flow.left(), second);
        assert!(!flow.passed(second, 1));

        // One that is slow and steady goes on for ever.
        let mut flow = Flow::default();
        for _ in 0..1_000 {
            assert!(flow.passed(10 * second, 1_500));
        }
    }
}
