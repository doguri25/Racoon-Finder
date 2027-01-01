//! The connections to the servers: who gets which, and what is done on them.
//!
//! One connection is for the short commands, so that a folder opens while files go up and down, and two
//! are for those files. A server that takes fewer gets fewer: then somebody waits, and a reader that
//! rests in the middle of its file fetches the rest of it out of the way ([`crate::streams`]).
//!
//! No lock is held while a server is waited for, nor while the [`Book`] or whoever shows the servers is
//! asked. The work is done on the threads of the callers.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rf_core::{Error, RemoteProblem, Secret, VPath};
use rf_vfs::CancelToken;

use crate::answers::Fault;
use crate::keeper::{Watch, Watched};
use crate::names::Spelling;
use crate::profile::{Login, Print, Profile, ProfileId, id_of, root_of};
use crate::provider::{Book, Link};
use crate::seen::Seen;
use crate::server::{Asked, Give, Idle, Learned, Queued, Refusal, Server, Use};
use crate::session::{Found, Opened, Opens, Question, Session, Target};
use crate::stop::{Stop, Why};
use crate::streams::Reader;
use crate::wait::{CLEANUP, COMMAND, CONNECT, Clock, DOUBTFUL, LISTING, LOGIN, PROOF, QUEUE};

/// How often somebody who waits for a connection looks around.
const LOOK: Duration = Duration::from_millis(50);

/// For how long what came last from a server proves that it is there.
const FRESH: Duration = Duration::from_secs(3);

/// How long the end waits for what it has ended.
const LAST: Duration = Duration::from_secs(1);

/// Told when a server is there or is no more.
pub(crate) type Tell = Arc<dyn Fn(&ProfileId) + Send + Sync>;

/// A place as the server writes it: what an [`At`] is of.
pub(crate) type Way = Vec<Vec<u8>>;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // It is held for a few assignments, none of which leaves something half changed.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Pool {
    book: Arc<dyn Book>,
    opens: Box<dyn Opens>,
    pub(crate) clock: Clock,
    /// Where `watched` is locked too, this comes first.
    pub(crate) state: Mutex<State>,
    /// Told when a connection comes back or is no more.
    changed: Condvar,
    pub(crate) watched: Mutex<Watched>,
    pub(crate) seen: Mutex<Seen>,
    /// The files that are to be replaced only while they have this tag.
    pub(crate) tags: Mutex<HashMap<VPath, String>>,
    tell: Mutex<Option<Tell>>,
    /// The number of the last connection.
    last: AtomicU64,
}

impl fmt::Debug for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pool")
    }
}

#[derive(Default)]
pub(crate) struct State {
    has_ended: bool,
    pub(crate) servers: HashMap<ProfileId, Server>,
    /// What a person has to decide before a connection can be tested, where nobody has tried to make it since.
    asked: HashMap<ProfileId, Question>,
    cleanups: Vec<Cleanup>,
}

/// What a cancelled piece of work has used of the time it has to clean up after itself.
struct Cleanup {
    work: CancelToken,
    used: Duration,
    last: Instant,
}

fn is_same(one: &CancelToken, other: &CancelToken) -> bool {
    Arc::ptr_eq(&one.flag(), &other.flag())
}

/// One thing that somebody wants of a server. It may take many commands.
pub(crate) struct Call {
    pool: Arc<Pool>,
    pub(crate) id: ProfileId,
    tokens: Vec<CancelToken>,
    /// Of work that was cancelled before this began: it cleans up, until then.
    cleans: Option<(CancelToken, Instant)>,
    since: Instant,
}

impl fmt::Debug for Call {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Call")
    }
}

impl Call {
    /// Fails once it is cancelled, or has cleaned up for long enough.
    pub(crate) fn check(&self) -> Result<(), Fault> {
        let is_over = |(_, until): &(CancelToken, Instant)| self.pool.clock.now() >= *until;
        let is_cancelled = self.tokens.iter().any(CancelToken::is_cancelled);
        if is_cancelled || self.cleans.as_ref().is_some_and(is_over) {
            return Err(Fault::Cancelled);
        }
        Ok(())
    }

    /// How much there is of `time`.
    fn within(&self, time: Duration) -> Duration {
        let now = self.pool.clock.now();
        let left = |(_, until): &(CancelToken, Instant)| until.saturating_duration_since(now);
        self.cleans
            .as_ref()
            .map_or(time, |cleans| left(cleans).min(time))
    }

    /// What `fault` is to who has called.
    fn told(&self, fault: Fault) -> Fault {
        match fault {
            // What was cut short is not slow.
            Fault::Server(RemoteProblem::Slow) if self.cleans.is_some() => Fault::Cancelled,
            Fault::Server(RemoteProblem::Lost) if self.pool.has_ended() => Fault::Cancelled,
            fault => fault,
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        let Some((work, _)) = &self.cleans else {
            return;
        };
        let now = self.pool.clock.now();
        let mut state = self.pool.state();
        let mut cleanups = state.cleanups.iter_mut();
        if let Some(cleanup) = cleanups.find(|cleanup| is_same(&cleanup.work, work)) {
            cleanup.used += now.saturating_duration_since(self.since);
            cleanup.last = now;
        }
    }
}

impl Pool {
    pub(crate) fn new(book: Arc<dyn Book>, opens: Box<dyn Opens>, clock: Clock) -> Arc<Pool> {
        Arc::new(Pool {
            book,
            opens,
            clock,
            state: Mutex::default(),
            changed: Condvar::new(),
            watched: Mutex::default(),
            seen: Mutex::default(),
            tags: Mutex::default(),
            tell: Mutex::new(None),
            last: AtomicU64::new(0),
        })
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.state().has_ended
    }

    pub(crate) fn on_change(&self, tell: Tell) {
        *lock(&self.tell) = Some(tell);
    }

    pub(crate) fn tell(&self, id: &ProfileId) {
        let tell = lock(&self.tell).clone();
        if let Some(tell) = tell {
            tell(id);
        }
    }

    /// Changes what is known of the server `id`, and tells of it where that shows.
    pub(crate) fn change<T>(
        &self,
        id: &ProfileId,
        change: impl FnOnce(&mut Server) -> T,
    ) -> Option<T> {
        let mut state = self.state();
        let server = state.servers.get_mut(id)?;
        let before = server.link;
        let answer = change(server);
        let shows = server.link != before;
        drop(state);
        self.changed.notify_all();
        if shows {
            self.tell(id);
        }
        Some(answer)
    }

    /// What is known of the server `id`, if anything was asked of it in this run.
    pub(crate) fn look_at<T>(&self, id: &ProfileId, look: impl FnOnce(&Server) -> T) -> Option<T> {
        self.state().servers.get(id).map(look)
    }

    /// Does something with the server of `id`. It is a new one where nothing was asked of it yet, and where
    /// it became another connection since.
    pub(crate) fn with_server<T>(
        &self,
        id: &ProfileId,
        work: impl FnOnce(&mut Server) -> T,
    ) -> Result<(T, Arc<Profile>), Fault> {
        let profile = self.book.profile(id).ok_or(io::ErrorKind::NotFound)?;
        let mut state = self.state();
        if state.has_ended {
            return Err(Fault::Cancelled);
        }
        let servers = state.servers.entry(id.clone());
        let server = servers.or_insert_with(|| Server::new(Arc::clone(&profile)));
        let before = server.link;
        let mut old = Vec::new();
        let is_another = !server.follow(&profile);
        if is_another {
            old = server.hang_up();
            *server = Server::new(Arc::clone(&profile));
        }
        let answer = work(server);
        let shows = server.link != before;
        drop(state);
        drop(old);
        if is_another {
            self.forget_lists(id);
            self.changed.notify_all();
        }
        if shows {
            self.tell(id);
        }
        Ok((answer, profile))
    }

    fn forget_lists(&self, id: &ProfileId) {
        lock(&self.seen).changed(&root_of(id));
    }

    /// Something is wanted of the server that `path` is on: by this thread, and with `own` by whoever holds
    /// that too.
    pub(crate) fn call(
        self: &Arc<Self>,
        path: &VPath,
        own: Option<&CancelToken>,
    ) -> Result<Call, Fault> {
        let id = id_of(path).ok_or(io::ErrorKind::NotFound)?;
        if own.is_some_and(CancelToken::is_cancelled) {
            return Err(Fault::Cancelled);
        }
        let since = self.clock.now();
        let (mut tokens, mut cleans) = (Vec::from_iter(own.cloned()), None);
        match CancelToken::current() {
            Some(work) if work.is_cancelled() => {
                let until = since + self.left_to_clean(&work, since);
                cleans = Some((work, until));
            }
            work => tokens.extend(work),
        }
        Ok(Call {
            pool: Arc::clone(self),
            id,
            tokens,
            cleans,
            since,
        })
    }

    /// As [`call`](Self::call), for the next piece of a file: nobody cleans up with one.
    pub(crate) fn call_for_piece(self: &Arc<Self>, path: &VPath) -> Result<Call, Fault> {
        let call = self.call(path, None)?;
        match call.cleans {
            Some(_) => Err(Fault::Cancelled),
            None => Ok(call),
        }
    }

    fn left_to_clean(&self, work: &CancelToken, now: Instant) -> Duration {
        let mut state = self.state();
        // The token is held here, so that no other one gets its address meanwhile.
        let is_recent = |cleanup: &Cleanup| now < cleanup.last + 30 * CLEANUP;
        state.cleanups.retain(is_recent);
        let mut cleanups = state.cleanups.iter();
        if let Some(cleanup) = cleanups.find(|cleanup| is_same(&cleanup.work, work)) {
            return CLEANUP.saturating_sub(cleanup.used);
        }
        state.cleanups.push(Cleanup {
            work: work.clone(),
            used: Duration::ZERO,
            last: now,
        });
        CLEANUP
    }

    /// Gets a connection that lives, or makes one. With `is_fresh` only a new one will do: the one before was
    /// found dead, and those that lay beside it are no better.
    pub(crate) fn lease(
        self: &Arc<Self>,
        call: &Call,
        what_for: Use,
        mut is_fresh: bool,
    ) -> Result<Lease, Fault> {
        loop {
            let taken = self.take(call, what_for, is_fresh);
            let mut lease = taken.inspect_err(|_| self.was_in_vain(&call.id))?;
            match lease.is_alive(call) {
                Ok(true) => return Ok(lease),
                Ok(false) => lease.was_stale(),
                Err(fault) => {
                    lease.done();
                    return Err(fault);
                }
            }
            is_fresh = true;
        }
    }

    /// Somebody gets no connection to the server `id`. Where the last one was found dead, he was to make the
    /// next, and nobody has heard of it yet.
    fn was_in_vain(&self, id: &ProfileId) {
        let now = self.clock.now();
        self.change(id, |server| server.ended(now, None, true));
    }

    fn take(
        self: &Arc<Self>,
        call: &Call,
        what_for: Use,
        mut is_fresh: bool,
    ) -> Result<Lease, Fault> {
        let mut since = self.clock.now();
        let mut queued = None;
        loop {
            call.check()?;
            let asked = Asked {
                number: self.last.fetch_add(1, Ordering::Relaxed) + 1,
                what_for,
                now: self.clock.now(),
                may_open: call.cleans.is_none(),
            };
            let mut old = Vec::new();
            let (given, profile) = self.with_server(&call.id, |server| {
                if is_fresh {
                    old.append(&mut server.idle);
                }
                (server.give(asked, &mut old), Arc::clone(&server.queue))
            })?;
            drop(old);
            is_fresh = false;
            match given {
                (Give::This(mut idle), _) => {
                    let mut lease = Lease::new(call, asked.number, idle.stop.clone());
                    lease.session = idle.session.take();
                    lease.idle_for = Some(asked.now.saturating_duration_since(idle.since));
                    lease.has_worked = idle.has_worked;
                    return Ok(lease);
                }
                (Give::Open { stop, spare }, _) => {
                    let mut lease = Lease::new(call, asked.number, stop);
                    let is_there = self.open(call, &profile, &mut lease)?;
                    if is_there && !spare {
                        return Ok(lease);
                    }
                    lease.done();
                }
                (Give::Stuck(fault), _) => {
                    self.was_tried(&call.id, Some(fault));
                    return Err(fault);
                }
                (Give::Wait, queue) => {
                    queued.get_or_insert_with(|| Queued::new(queue, what_for));
                    self.wait(call, what_for, asked.now, &mut since)?;
                }
            }
        }
    }

    /// Makes the connection of `lease`. `false` when the server takes no more of them, and another one will
    /// be free some time.
    fn open(
        self: &Arc<Self>,
        call: &Call,
        profile: &Profile,
        lease: &mut Lease,
    ) -> Result<bool, Fault> {
        let typed = self.look_at(&call.id, |server| server.typed.clone());
        let typed = typed.flatten().and_then(|typed| profile.opened(&typed));
        let secret = || typed.or_else(|| self.book.secret(profile));
        let learned = Learned::default();
        let opened = self.connect(profile, secret, &call.tokens, &lease.stop, &learned);
        self.was_tried(&call.id, opened.as_ref().err().map(|refusal| refusal.fault));
        let (now, number) = (self.clock.now(), lease.number);
        let known = self.change(&call.id, |server| match &opened {
            Ok(session) => Ok(server.arrived(number, session.can(), &learned)),
            Err(refusal) => {
                let question = learned.question.get();
                let refused = server.refused(number, refusal, question, now);
                refused.map(|()| false)
            }
        });
        match (known, opened) {
            (Some(Ok(true)), Ok(session)) => {
                lease.session = Some(session);
                Ok(true)
            }
            (Some(Ok(false)), Err(_)) => Ok(false),
            (Some(Err(fault)), _) => Err(call.told(fault)),
            // Somebody hung up meanwhile. What was made goes with the lease.
            (_, opened) => {
                lease.session = opened.ok();
                Err(call.told(RemoteProblem::Lost.into()))
            }
        }
    }

    /// The server `id` lets somebody in, or not, which is `fault`. That is later than what a test had to ask,
    /// unless somebody did not want to wait for it.
    fn was_tried(&self, id: &ProfileId, fault: Option<Fault>) {
        if fault != Some(Fault::Cancelled) {
            self.state().asked.remove(id);
        }
    }

    fn connect(
        self: &Arc<Self>,
        profile: &Profile,
        secret: impl FnOnce() -> Option<Secret>,
        tokens: &[CancelToken],
        stop: &Stop,
        learned: &Learned,
    ) -> Result<Box<dyn Session>, Refusal> {
        if profile.service.is_plain() && !profile.plain_agreed {
            learned.question.set(Some(Question::Plain));
            return Err(RemoteProblem::NotTrusted.into());
        }
        if matches!(&profile.login, Login::KeyFile(path) if path.as_os_str().is_empty()) {
            return Err(RemoteProblem::BadKeyFile.into());
        }
        let secret = match profile.login {
            Login::Guest => None,
            Login::Password | Login::KeyFile(_) => secret(),
        };
        // A person is asked who the server is before a password for it.
        let is_known = profile.trusted.is_some() || profile.service.is_plain();
        if secret.is_none() && profile.login == Login::Password && is_known {
            return Err(RemoteProblem::LoginNeeded.into());
        }
        let watch = self.watch(stop, tokens, CONNECT);
        let watch = watch.map_err(|error| Refusal::of(&error, None))?;
        let target = Target {
            profile,
            secret: secret.as_ref(),
            found: &WayIn {
                learned,
                watch: &watch,
            },
        };
        let opened = self.opens.open(&target, stop);
        drop(watch);
        match (opened, stop.why()) {
            (Ok(session), None) => Ok(session),
            (Ok(_), why) => Err(Refusal::of(&io::ErrorKind::ConnectionAborted.into(), why)),
            (Err(error), why) => Err(Refusal::of(&error, why)),
        }
    }

    /// Connects with what is not kept yet, does `work` and hangs up.
    pub(crate) fn try_out<T>(
        self: &Arc<Self>,
        profile: &Profile,
        secret: Option<&Secret>,
        cancel: &CancelToken,
        work: impl FnOnce(&mut dyn Session) -> io::Result<T>,
    ) -> Result<(T, Option<Print>), Fault> {
        if self.has_ended() || cancel.is_cancelled() {
            return Err(Fault::Cancelled);
        }
        let (stop, learned) = (Stop::default(), Learned::default());
        let tokens = [cancel.clone()];
        let opened = self.connect(profile, || secret.cloned(), &tokens, &stop, &learned);
        let mut state = self.state();
        match learned.question.get() {
            Some(question) => drop(state.asked.insert(profile.id.clone(), question)),
            None => drop(state.asked.remove(&profile.id)),
        }
        drop(state);
        let mut idle = Idle {
            session: Some(opened.map_err(|refusal| refusal.fault)?),
            stop,
            since: self.clock.now(),
            has_worked: false,
        };
        let Some(session) = &mut idle.session else {
            return Err(Fault::Cancelled);
        };
        let work = || work(&mut **session);
        let (_, done) = self.guarded(&idle.stop, &tokens, LISTING, work);
        Ok((done?, learned.trusted.get()))
    }

    /// Waits a moment for a connection to come back, or gets a reader that rests to give its own away. At
    /// `told` there was none to be had. What has become of it since then is looked at before anybody gives up.
    pub(crate) fn wait(
        self: &Arc<Self>,
        call: &Call,
        what_for: Use,
        told: Instant,
        since: &mut Instant,
    ) -> Result<(), Fault> {
        let needs_a_file_to_end =
            self.look_at(&call.id, |server| server.needs_a_file_to_end(what_for));
        if needs_a_file_to_end == Some(true) {
            for reader in self.readers(&call.id) {
                if reader.step_aside(call)? {
                    return Ok(());
                }
            }
        }
        let state = self.state();
        let Some(server) = state.servers.get(&call.id) else {
            return Ok(());
        };
        if server.is_busy() {
            *since = told;
        }
        *since = server.moved_at.map_or(*since, |moved| moved.max(*since));
        if told.saturating_duration_since(*since) >= QUEUE {
            return Err(call.told(RemoteProblem::Slow.into()));
        }
        drop(self.changed.wait_timeout(state, LOOK));
        Ok(())
    }

    /// The files of the server `id` that are being read.
    pub(crate) fn readers(&self, id: &ProfileId) -> Vec<Arc<Reader>> {
        let mut state = self.state();
        let Some(server) = state.servers.get_mut(id) else {
            return Vec::new();
        };
        server.readers.retain(|reader| reader.strong_count() > 0);
        server.readers.iter().filter_map(Weak::upgrade).collect()
    }

    pub(crate) fn add_reader(&self, id: &ProfileId, reader: &Weak<Reader>) {
        if let Some(server) = self.state().servers.get_mut(id) {
            let readers = &mut server.readers;
            // A job reads many files one after another.
            readers.retain(|known| known.strong_count() > 0);
            if !readers.iter().any(|known| known.ptr_eq(reader)) {
                readers.push(Weak::clone(reader));
            }
        }
    }

    /// Something has come from the server `id`, or went there.
    pub(crate) fn moved(&self, id: &ProfileId) {
        let now = self.clock.now();
        if let Some(server) = self.state().servers.get_mut(id) {
            server.moved_at = Some(now);
        }
    }

    /// Does one thing that waits for a server. It is ended when it takes longer than `time`, or when one of
    /// `tokens` is cancelled. Gives the time it took as well.
    fn guarded<T>(
        self: &Arc<Self>,
        stop: &Stop,
        tokens: &[CancelToken],
        time: Duration,
        work: impl FnOnce() -> io::Result<T>,
    ) -> (Duration, Result<T, Fault>) {
        let begun = self.clock.now();
        let watch = match self.watch(stop, tokens, time) {
            Ok(watch) => watch,
            Err(error) => return (Duration::ZERO, Err(Fault::of(&error, None))),
        };
        let done = work();
        drop(watch);
        let took = self.clock.now().saturating_duration_since(begun);
        (took, done.map_err(|error| Fault::of(&error, stop.why())))
    }

    /// Does one short thing or a list on the connection for that, within `time`. What only `reads` and has
    /// given nothing yet is done once more on a new connection when the one that lay there is found dead.
    /// A change is not: who knows whether it was made.
    pub(crate) fn ask<T>(
        self: &Arc<Self>,
        call: &Call,
        time: Duration,
        reads: &Cell<bool>,
        mut work: impl FnMut(&mut dyn Session) -> io::Result<T>,
    ) -> Result<T, Fault> {
        let mut is_fresh = false;
        loop {
            let mut lease = self.lease(call, Use::Command, is_fresh)?;
            let was_idle = lease.idle_for.is_some();
            let done = lease.run(call, time, &mut work);
            let is_lost = done.as_ref().err() == Some(&Fault::Server(RemoteProblem::Lost));
            if is_lost && was_idle && reads.get() && !is_fresh {
                lease.was_stale();
                is_fresh = true;
                continue;
            }
            lease.done();
            return done;
        }
    }

    /// Has the server copy a file by itself, within `time`. That takes as long as a file on its way, and has
    /// a connection of those: nothing is heard of it before its end, and a folder is to open meanwhile.
    pub(crate) fn copy<T>(
        self: &Arc<Self>,
        call: &Call,
        time: Duration,
        work: impl FnOnce(&mut dyn Session) -> io::Result<T>,
    ) -> Result<T, Fault> {
        let mut lease = self.lease(call, Use::File, false)?;
        lease.is_silent_for_long();
        let copied = lease.run(call, time, work);
        lease.done();
        copied
    }

    pub(crate) fn state_of(&self, id: &ProfileId) -> Link {
        self.look_at(id, |server| server.link).unwrap_or(Link::Off)
    }

    pub(crate) fn question(&self, id: &ProfileId) -> Option<Question> {
        let state = self.state();
        // A try that came after the test has taken away what that had to ask.
        let asked = state.asked.get(id).copied();
        asked.or_else(|| state.servers.get(id)?.question)
    }

    pub(crate) fn address(&self, id: &ProfileId) -> Option<IpAddr> {
        self.look_at(id, |server| server.address).flatten()
    }

    pub(crate) fn profile(&self, id: &ProfileId) -> Option<Arc<Profile>> {
        self.book.profile(id)
    }

    pub(crate) fn lives(&self, id: &ProfileId) -> bool {
        self.look_at(id, |server| server.living() > 0) == Some(true)
    }

    /// Whether the server `id` is there or asks for a person, as far as that is known without asking it.
    pub(crate) fn is_ready(&self, id: &ProfileId) -> Option<bool> {
        let now = self.clock.now();
        let is_fresh = |moved: Instant| now < moved + FRESH;
        self.look_at(id, |server| server.is_ready(now, is_fresh))
            .flatten()
    }

    pub(crate) fn try_now(&self, id: &ProfileId) {
        let now = self.clock.now();
        self.change(id, |server| server.try_now(now));
    }

    /// Takes the password that somebody has typed for the server `id`, for this run.
    pub(crate) fn type_in(&self, id: &ProfileId, secret: &Secret) -> Result<(), Fault> {
        self.with_server(id, |server| {
            server.typed = Some(server.profile.sealed(secret));
            server.may_sign_in_again();
        })?;
        Ok(())
    }

    pub(crate) fn forget_typed(&self, id: &ProfileId) {
        self.change(id, |server| server.typed = None);
    }

    /// Hangs up, and forgets all that is known of the server `id`.
    pub(crate) fn disconnect(&self, id: &ProfileId) {
        let mut state = self.state();
        state.asked.remove(id);
        let server = state.servers.remove(id);
        drop(state);
        self.changed.notify_all();
        let Some(mut server) = server else {
            return;
        };
        let was = server.link;
        drop(server.hang_up());
        self.opens.hang_up(Some(&server.profile));
        self.forget_lists(id);
        self.wake_keeper();
        if was != Link::Off {
            self.tell(id);
        }
    }

    /// Hangs up everywhere, and nothing connects any more. What still waits is given a moment to come back.
    pub(crate) fn end(&self) {
        let mut state = self.state();
        state.has_ended = true;
        let servers = state.servers.values_mut();
        let old: Vec<Idle> = servers.flat_map(Server::hang_up).collect();
        drop(state);
        drop(old);
        self.end_calls();
        self.opens.hang_up(None);
        self.changed.notify_all();
        self.wake_keeper();
        let begun = Instant::now();
        while self.has_calls() && begun.elapsed() < LAST {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

struct WayIn<'a> {
    learned: &'a Learned,
    watch: &'a Watch,
}

impl Found for WayIn<'_> {
    fn met(&self, address: IpAddr) {
        self.learned.address.set(Some(address));
        self.watch.give(LOGIN);
    }

    fn ask(&self, question: Question) {
        self.learned.question.set(Some(question));
    }

    fn trusts(&self, print: Print) {
        self.learned.trusted.set(Some(print));
    }
}

/// A connection in somebody's hands. Dropped before it is [`done`](Self::done), it is closed.
pub(crate) struct Lease {
    pool: Arc<Pool>,
    id: ProfileId,
    number: u64,
    /// Not there while a file is on its way with it.
    session: Option<Box<dyn Session>>,
    stop: Stop,
    /// For how long it had lain there. None for a new one.
    idle_for: Option<Duration>,
    has_worked: bool,
    /// What it is of no use after.
    broke: Option<Fault>,
    is_over: bool,
}

impl fmt::Debug for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Lease")
    }
}

impl Lease {
    fn new(call: &Call, number: u64, stop: Stop) -> Lease {
        Lease {
            pool: Arc::clone(&call.pool),
            id: call.id.clone(),
            number,
            session: None,
            stop,
            idle_for: None,
            has_worked: false,
            broke: None,
            is_over: false,
        }
    }

    pub(crate) fn was_idle(&self) -> bool {
        self.idle_for.is_some()
    }

    pub(crate) fn stop(&self) -> Stop {
        self.stop.clone()
    }

    /// Whether it is still of use. One that has lain there for long is asked.
    fn is_alive(&mut self, call: &Call) -> Result<bool, Fault> {
        if self.idle_for.is_none_or(|idle_for| idle_for < DOUBTFUL) {
            return Ok(true);
        }
        match self.run(call, PROOF, |session| session.greet()) {
            Err(Fault::Cancelled) => Err(Fault::Cancelled),
            _ => Ok(self.broke.is_none()),
        }
    }

    /// Does one command, within `time`.
    pub(crate) fn run<T>(
        &mut self,
        call: &Call,
        time: Duration,
        work: impl FnOnce(&mut dyn Session) -> io::Result<T>,
    ) -> Result<T, Fault> {
        call.check()?;
        let Some(session) = &mut self.session else {
            return Err(RemoteProblem::Lost.into());
        };
        let work = || work(&mut **session);
        let (_, done) = self
            .pool
            .guarded(&self.stop, &call.tokens, call.within(time), work);
        self.was_told(call, done)
    }

    /// Does something with the file that is on its way with it, as [`run`](Self::run). Gives the time it
    /// took as well.
    pub(crate) fn run_on<T>(
        &mut self,
        call: &Call,
        time: Duration,
        work: impl FnOnce() -> io::Result<T>,
    ) -> (Duration, Result<T, Fault>) {
        let (took, done) = self
            .pool
            .guarded(&self.stop, &call.tokens, call.within(time), work);
        (took, self.was_told(call, done))
    }

    fn was_told<T>(&mut self, call: &Call, done: Result<T, Fault>) -> Result<T, Fault> {
        match done {
            Err(fault) if fault.ends_connection() => self.broke = Some(fault),
            _ => self.has_worked = true,
        }
        done.map_err(|fault| call.told(fault))
    }

    /// Sends a file on its way with it. Where that fails and it is still of use, it stays as it was.
    pub(crate) fn begin<T>(
        &mut self,
        call: &Call,
        work: impl FnOnce(Box<dyn Session>) -> Opened<T>,
    ) -> Result<T, Fault> {
        call.check()?;
        let Some(session) = self.session.take() else {
            return Err(RemoteProblem::Lost.into());
        };
        let mut left = None;
        let (_, begun) = self.run_on(call, COMMAND, || {
            work(session).map_err(|(error, session)| {
                left = session;
                error
            })
        });
        self.session = left;
        begun
    }

    /// The server works on a whole file now. Until this is given back, who waits for a connection knows that
    /// something goes on, though nothing is heard of it.
    pub(crate) fn is_silent_for_long(&self) {
        self.pool
            .change(&self.id, |server| server.copies(self.number));
    }

    /// The file has come or gone, and it is free again.
    pub(crate) fn take_back(&mut self, session: Box<dyn Session>) {
        self.session = Some(session);
    }

    /// Something was wrong with what came.
    pub(crate) fn is_not_used_again(&mut self, problem: RemoteProblem) {
        self.broke = Some(problem.into());
    }

    /// Gives it back.
    pub(crate) fn done(mut self) {
        self.go_back();
    }

    /// It was found dead where it lay. Another one is made at once, so nobody hears of it.
    pub(crate) fn was_stale(mut self) {
        self.stop.pull(Why::Ended);
        self.is_over = true;
        let number = self.number;
        self.pool
            .change(&self.id, |server| server.was_stale(number));
    }

    fn go_back(&mut self) {
        if std::mem::replace(&mut self.is_over, true) {
            return;
        }
        let is_of_use = self.broke.is_none() && self.stop.why().is_none();
        if !is_of_use || self.session.is_none() {
            self.stop.pull(Why::Ended);
        }
        let (number, now) = (self.number, self.pool.clock.now());
        let (fault, has_worked) = (self.broke, self.has_worked);
        let mut idle = self.session.take().map(|session| Idle {
            session: Some(session),
            stop: self.stop.clone(),
            since: now,
            has_worked,
        });
        let others = self.pool.change(&self.id, |server| {
            // Somebody may have hung up meanwhile. Then it is not known any more, and ends below.
            let at = server.out.iter().position(|out| out.number == number)?;
            let is_last = server.out.swap_remove(at).is_last;
            match idle.take_if(|_| is_of_use && !is_last) {
                Some(idle) => server.came_back(idle),
                None if !is_last && server.is_shut_out(fault) => return Some(server.shut_out(now)),
                None => server.ended(now, fault, has_worked),
            }
            None
        });
        drop(others);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.is_over {
            self.stop.pull(Why::Ended);
            self.go_back();
        }
    }
}

impl Pool {
    /// How the names of the server `id` are written.
    pub(crate) fn spelling(&self, id: &ProfileId) -> Result<Arc<Mutex<Spelling>>, Fault> {
        let (spelling, _) = self.with_server(id, |server| Arc::clone(&server.spelling))?;
        Ok(spelling)
    }
}

/// The error of `op` on `path`.
pub(crate) fn told(op: &'static str, path: &VPath) -> impl Fn(Fault) -> Error {
    move |fault| fault.into_error(op, path)
}
