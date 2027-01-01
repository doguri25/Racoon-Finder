//! The thread that looks after the connections: it ends what waits for too long or was cancelled, and closes
//! what nobody uses. There is one while there is a connection, and none for who connects to nothing.

use std::io;
use std::sync::{Arc, Weak};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use rf_vfs::CancelToken;

use crate::pool::{Pool, lock};
use crate::server::Server;
use crate::stop::{Stop, Why};
use crate::wait::{GLANCE, IDLE};

/// How long it sleeps while nobody waits for anything.
const DOZE: Duration = Duration::from_secs(1);

/// What waits for a server now.
#[derive(Default)]
pub(crate) struct Watched {
    calls: Vec<Waiting>,
    last: u64,
    /// The thread that looks at them, while there is one.
    thread: Option<Thread>,
    dozes: bool,
}

struct Waiting {
    number: u64,
    stop: Stop,
    tokens: Vec<CancelToken>,
    until: Instant,
}

impl Waiting {
    /// Why it has to end now, if it has to.
    fn is_due(&self, now: Instant) -> Option<Why> {
        if self.tokens.iter().any(CancelToken::is_cancelled) {
            return Some(Why::Cancelled);
        }
        (now >= self.until).then_some(Why::Slow)
    }
}

/// While it is held, a call is looked at.
pub(crate) struct Watch {
    pool: Arc<Pool>,
    number: u64,
}

impl Watch {
    /// The call has `time` from now on.
    pub(crate) fn give(&self, time: Duration) {
        let until = self.pool.clock.now() + time;
        let mut watched = lock(&self.pool.watched);
        let mut calls = watched.calls.iter_mut();
        if let Some(call) = calls.find(|call| call.number == self.number) {
            call.until = until;
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut watched = lock(&self.pool.watched);
        watched.calls.retain(|call| call.number != self.number);
    }
}

impl Pool {
    /// Has `stop` pulled when `time` is over or one of `tokens` is cancelled, until the answer is dropped.
    pub(crate) fn watch(
        self: &Arc<Self>,
        stop: &Stop,
        tokens: &[CancelToken],
        time: Duration,
    ) -> io::Result<Watch> {
        let until = self.clock.now() + time;
        let mut watched = lock(&self.watched);
        if watched.thread.is_none() {
            let pool = Arc::downgrade(self);
            let named = thread::Builder::new().name("rf-remote".to_owned());
            let started = named.spawn(move || keep(&pool))?;
            watched.thread = Some(started.thread().clone());
        } else if watched.dozes
            && let Some(thread) = &watched.thread
        {
            thread.unpark();
        }
        watched.dozes = false;
        watched.last += 1;
        let number = watched.last;
        watched.calls.push(Waiting {
            number,
            stop: stop.clone(),
            tokens: tokens.to_vec(),
            until,
        });
        drop(watched);
        if self.has_ended() {
            // The end may have looked at the calls before this was one.
            stop.pull(Why::Ended);
        }
        Ok(Watch {
            pool: Arc::clone(self),
            number,
        })
    }

    /// Does what the thread is for. Gives how long it may sleep then, or `None` when there is nothing left
    /// to look after.
    fn look_after(&self) -> Option<Duration> {
        let now = self.clock.now();
        let watched = lock(&self.watched);
        let due = |call: &Waiting| Some((call.stop.clone(), call.is_due(now)?));
        let due: Vec<(Stop, Why)> = watched.calls.iter().filter_map(due).collect();
        drop(watched);
        for (stop, why) in due {
            stop.pull(why);
        }
        self.close_idle(now);

        let state = self.state();
        let is_used = |server: &Server| !server.idle.is_empty() || !server.out.is_empty();
        let has_any = state.servers.values().any(is_used);
        let mut watched = lock(&self.watched);
        if !watched.calls.is_empty() {
            return Some(GLANCE);
        }
        watched.dozes = has_any;
        if has_any {
            return Some(DOZE);
        }
        watched.thread = None;
        None
    }

    fn close_idle(&self, now: Instant) {
        let mut state = self.state();
        let (mut old, mut shows) = (Vec::new(), Vec::new());
        for (id, server) in &mut state.servers {
            let (before, count) = (server.link, server.idle.len());
            old.extend(server.idle.extract_if(.., |idle| now >= idle.since + IDLE));
            if server.idle.len() < count {
                server.ended(now, None, true);
            }
            if server.link != before {
                shows.push(id.clone());
            }
        }
        drop(state);
        drop(old);
        for id in shows {
            self.tell(&id);
        }
    }

    /// Ends all that waits for a server.
    pub(crate) fn end_calls(&self) {
        let watched = lock(&self.watched);
        let calls: Vec<Stop> = watched.calls.iter().map(|call| call.stop.clone()).collect();
        drop(watched);
        for stop in calls {
            stop.pull(Why::Ended);
        }
    }

    pub(crate) fn has_calls(&self) -> bool {
        !lock(&self.watched).calls.is_empty()
    }

    /// Has the thread look at once whether there is anything left for it.
    pub(crate) fn wake_keeper(&self) {
        if let Some(thread) = &lock(&self.watched).thread {
            thread.unpark();
        }
    }

    /// Whether there is such a thread.
    pub(crate) fn has_keeper(&self) -> bool {
        lock(&self.watched).thread.is_some()
    }
}

fn keep(pool: &Weak<Pool>) {
    while let Some(pool) = pool.upgrade() {
        let Some(time) = pool.look_after() else {
            return;
        };
        // While it sleeps, the pool may go.
        drop(pool);
        thread::park_timeout(time);
    }
}
