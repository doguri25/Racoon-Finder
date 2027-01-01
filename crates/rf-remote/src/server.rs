//! What is known of one server in this run: its connections, who waits for one, and how the last try to
//! connect has ended.

use std::cell::Cell;
use std::io;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use rf_core::{RemoteProblem, Secret};

use crate::answers::Fault;
use crate::names::Spelling;
use crate::pool::lock;
use crate::profile::{Print, Profile, Service};
use crate::provider::Link;
use crate::rename::Unfinished;
use crate::session::{Can, Question, Session};
use crate::stop::{Stop, Why};
use crate::streams::Reader;
use crate::wait::{FULL, IDLE, pause};

/// The most connections to one server: one for short commands and two for files.
pub(crate) const MOST: usize = 3;

/// How many short commands go before a file that waits for the same connection.
const GO_FIRST: usize = 4;

/// What a connection is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Command,
    File,
}

pub(crate) struct Server {
    pub(crate) profile: Arc<Profile>,
    pub(crate) idle: Vec<Idle>,
    pub(crate) out: Vec<Out>,
    pub(crate) queue: Arc<Queue>,
    /// How many short commands have gone first since a file waits.
    gone_first: usize,
    /// How many connections it takes, as far as that is known, and since when it takes no more.
    most: usize,
    full_since: Option<Instant>,
    /// Whether that stays so when the last connection is gone.
    is_most_kept: bool,
    pub(crate) link: Link,
    /// What the last try to connect ended with, while that is said again without another try.
    stuck: Option<Stuck>,
    failures: u32,
    /// Whether there was a connection to it in this run.
    was_reached: bool,
    /// The password that somebody has typed for this run, sealed.
    pub(crate) typed: Option<Secret>,
    pub(crate) question: Option<Question>,
    pub(crate) trusted: Option<Print>,
    pub(crate) address: Option<IpAddr>,
    pub(crate) can: Option<Can>,
    /// When something last came from it or went to it, if nothing was lost since.
    pub(crate) moved_at: Option<Instant>,
    pub(crate) spelling: Arc<Mutex<Spelling>>,
    /// The files of it that are being read.
    pub(crate) readers: Vec<Weak<Reader>>,
    pub(crate) renames: Vec<Unfinished>,
}

/// A connection that nobody uses.
pub(crate) struct Idle {
    /// None once it was taken out.
    pub(crate) session: Option<Box<dyn Session>>,
    pub(crate) stop: Stop,
    pub(crate) since: Instant,
    /// Whether anything was ever done on it.
    pub(crate) has_worked: bool,
}

impl Drop for Idle {
    fn drop(&mut self) {
        if self.session.is_some() {
            // So that no goodbye is waited for.
            self.stop.pull(Why::Ended);
        }
    }
}

/// A connection that somebody uses, or is making.
pub(crate) struct Out {
    pub(crate) number: u64,
    what_for: Use,
    pub(crate) stop: Stop,
    is_open: bool,
    /// Whether the server works on a whole file by itself on it.
    is_copying: bool,
    /// Whether it is closed when it comes back: its login has shown to be wrong.
    pub(crate) is_last: bool,
}

/// Those who wait for a connection.
#[derive(Default)]
pub(crate) struct Queue {
    commands: AtomicUsize,
    files: AtomicUsize,
}

impl Queue {
    fn of(&self, what_for: Use) -> &AtomicUsize {
        match what_for {
            Use::Command => &self.commands,
            Use::File => &self.files,
        }
    }

    fn has(&self, what_for: Use) -> bool {
        self.of(what_for).load(Ordering::Relaxed) > 0
    }
}

/// One who waits for a connection, for as long as this is held.
pub(crate) struct Queued {
    queue: Arc<Queue>,
    what_for: Use,
}

impl Queued {
    pub(crate) fn new(queue: Arc<Queue>, what_for: Use) -> Queued {
        queue.of(what_for).fetch_add(1, Ordering::Relaxed);
        Queued { queue, what_for }
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        let waiting = self.queue.of(self.what_for);
        waiting.fetch_sub(1, Ordering::Relaxed);
    }
}

struct Stuck {
    problem: RemoteProblem,
    /// Whether it may be otherwise after a while, so that a job waits for it.
    passes: bool,
    /// Until when it is said again. None: until somebody changes something.
    until: Option<Instant>,
}

impl Stuck {
    fn holds(&self, now: Instant) -> bool {
        self.until.is_none_or(|until| now < until)
    }
}

/// Somebody who wants a connection.
#[derive(Clone, Copy)]
pub(crate) struct Asked {
    pub(crate) number: u64,
    pub(crate) what_for: Use,
    pub(crate) now: Instant,
    /// Whether a new one may be made for him.
    pub(crate) may_open: bool,
}

/// What there is for him.
pub(crate) enum Give {
    This(Idle),
    /// He is to make one. With `spare` it is then laid by, and he asks again.
    Open {
        stop: Stop,
        spare: bool,
    },
    Stuck(Fault),
    Wait,
}

impl Server {
    pub(crate) fn new(profile: Arc<Profile>) -> Server {
        Server {
            spelling: Arc::new(Mutex::new(Spelling::new(profile.names, false))),
            profile,
            idle: Vec::new(),
            out: Vec::new(),
            queue: Arc::default(),
            gone_first: 0,
            most: MOST,
            full_since: None,
            is_most_kept: false,
            link: Link::Off,
            stuck: None,
            failures: 0,
            was_reached: false,
            typed: None,
            question: None,
            trusted: None,
            address: None,
            can: None,
            moved_at: None,
            readers: Vec::new(),
            renames: Vec::new(),
        }
    }

    /// How many connections there are, but for those that are over when they come back.
    pub(crate) fn living(&self) -> usize {
        let living = self.out.iter().filter(|out| out.is_open && !out.is_last);
        self.idle.len() + living.count()
    }

    pub(crate) fn is_opening(&self) -> bool {
        self.out.iter().any(|out| !out.is_open)
    }

    /// The server is about to work on a whole file by itself on the connection `number`, until that is given
    /// back.
    pub(crate) fn copies(&mut self, number: u64) {
        let out = self.out.iter_mut().find(|out| out.number == number);
        if let Some(out) = out {
            out.is_copying = true;
        }
    }

    /// Whether something goes on that has a time of its own, and of which nothing is heard before its end.
    pub(crate) fn is_busy(&self) -> bool {
        self.out.iter().any(|out| !out.is_open || out.is_copying)
    }

    fn used(&self, what_for: Use) -> usize {
        let used = self.out.iter().filter(|out| out.what_for == what_for);
        used.count()
    }

    /// Whether only the end of a file would make room for `what_for`.
    pub(crate) fn needs_a_file_to_end(&self, what_for: Use) -> bool {
        !self.is_opening()
            && match what_for {
                Use::Command => self.used(Use::Command) == 0 && self.out.len() >= self.most,
                Use::File => self.used(Use::File) > 0,
            }
    }

    fn has_room(&self, what_for: Use) -> bool {
        let fits = match what_for {
            Use::Command => self.used(Use::Command) == 0,
            Use::File => self.used(Use::File) < (self.most - 1).clamp(1, MOST - 1),
        };
        fits && self.out.len() < self.most && (self.most > 1 || self.is_turn_of(what_for))
    }

    /// With one connection for all, the short commands go first: they are over soon, and somebody looks at
    /// the screen. But not for ever, as with two panels that take turns.
    fn is_turn_of(&self, what_for: Use) -> bool {
        let is_files = self.gone_first >= GO_FIRST && self.queue.has(Use::File);
        match what_for {
            Use::Command => !is_files,
            Use::File => is_files || !self.queue.has(Use::Command),
        }
    }

    /// Finds a connection for who has `asked`. What has lain idle for too long goes to `old`.
    pub(crate) fn give(&mut self, asked: Asked, old: &mut Vec<Idle>) -> Give {
        let Asked {
            number,
            what_for,
            now,
            may_open,
        } = asked;
        old.extend(self.idle.extract_if(.., |idle| now >= idle.since + IDLE));
        if self.full_since.is_some_and(|since| now >= since + FULL) {
            self.may_take_more();
        }
        if self.living() == 0 {
            if !may_open {
                return Give::Stuck(Fault::Cancelled);
            }
            if let Some(stuck) = self.stuck.as_ref().filter(|stuck| stuck.holds(now)) {
                return Give::Stuck(stuck.problem.into());
            }
        }
        if !self.has_room(what_for) {
            return Give::Wait;
        }
        // A second file takes nothing from the short commands: there is one more connection first, or it
        // is known that there is none to be had.
        let left = self.idle.len() + self.used(Use::Command);
        let spare = may_open && what_for == Use::File && self.used(Use::File) > 0 && left < 2;
        if !spare && let Some(idle) = self.idle.pop() {
            self.take_turn(what_for);
            self.out.push(Out {
                number,
                what_for,
                stop: idle.stop.clone(),
                is_open: true,
                is_copying: false,
                is_last: false,
            });
            return Give::This(idle);
        }
        if self.is_opening() || !may_open {
            return Give::Wait;
        }
        self.take_turn(what_for);
        let stop = Stop::default();
        self.out.push(Out {
            number,
            what_for,
            stop: stop.clone(),
            is_open: false,
            is_copying: false,
            is_last: false,
        });
        Give::Open { stop, spare }
    }

    fn take_turn(&mut self, what_for: Use) {
        self.gone_first = match what_for {
            Use::Command if self.queue.has(Use::File) => self.gone_first + 1,
            Use::Command | Use::File => 0,
        };
    }

    /// The connection `number` is made. `false` when nobody wants it any more.
    pub(crate) fn arrived(&mut self, number: u64, can: Can, learned: &Learned) -> bool {
        let Some(out) = self.out.iter_mut().find(|out| out.number == number) else {
            return false;
        };
        out.is_open = true;
        if out.is_last {
            // It has signed in with what was wrong on another one meanwhile.
            return true;
        }
        self.was_reached = true;
        self.stuck = None;
        self.question = None;
        self.link = Link::On;
        self.trusted = learned.trusted.get();
        self.address = learned.address.get().or(self.address);
        self.can = Some(can);
        if can.says_utf8 {
            lock(&self.spelling).is_said_to_be_utf8();
        }
        true
    }

    /// The connection `number` could not be made, for `refusal`. `Ok` when one that is there will do.
    pub(crate) fn refused(
        &mut self,
        number: u64,
        refusal: &Refusal,
        question: Option<Question>,
        now: Instant,
    ) -> Result<(), Fault> {
        use RemoteProblem as Problem;

        let Some(at) = self.out.iter().position(|out| out.number == number) else {
            return Err(Problem::Lost.into());
        };
        self.out.swap_remove(at);
        let Fault::Server(problem) = refusal.fault else {
            // Somebody did not want to wait. It says nothing of the server.
            self.ended(now, None, true);
            return Err(refusal.fault);
        };
        let living = self.living();
        if living > 0 && (refusal.passes || problem == Problem::LoginRefused) {
            // It is full. The password is right, or nobody would be in there.
            self.most = living;
            self.full_since = Some(now);
            self.is_most_kept |= problem == Problem::LoginRefused;
            return Ok(());
        }
        let problem = match problem {
            // Without a network no name is found either.
            Problem::NoHost | Problem::NotThatService if self.was_reached && refusal.passes => {
                Problem::Lost
            }
            problem => problem,
        };
        self.question = question;
        if living == 0 && !self.needs_somebody() {
            self.leave_alone(problem, refusal.passes, now);
        }
        Err(problem.into())
    }

    /// Whether nothing goes on before a person has given another login.
    fn needs_somebody(&self) -> bool {
        use RemoteProblem::{LoginNeeded, LoginRefused};

        let stuck = self.stuck.as_ref();
        stuck.is_some_and(|stuck| matches!(stuck.problem, LoginNeeded | LoginRefused))
    }

    /// Whether `fault` of a connection says that its login was wrong all the time. With `WebDAV` the login goes
    /// along with everything that is asked, and servers that let everybody read look at it only when something
    /// is changed. With the others it was right when the connection was made.
    pub(crate) fn is_shut_out(&self, fault: Option<Fault>) -> bool {
        let is_told_late = matches!(self.profile.service, Service::Dav { .. });
        is_told_late && fault == Some(RemoteProblem::LoginRefused.into())
    }

    /// Nothing more is begun with the login that there was: each time it is sent may count as another try. Gives
    /// the connections that nobody uses. What is under way comes to its end.
    pub(crate) fn shut_out(&mut self, now: Instant) -> Vec<Idle> {
        self.moved_at = None;
        self.leave_alone(RemoteProblem::LoginRefused, false, now);
        for out in &mut self.out {
            out.is_last = true;
        }
        std::mem::take(&mut self.idle)
    }

    /// Nobody tries to connect for a while.
    fn leave_alone(&mut self, problem: RemoteProblem, passes: bool, now: Instant) {
        use RemoteProblem::{LoginNeeded, LoginRefused};

        self.failures = self.failures.saturating_add(1);
        let until = now + pause(self.failures);
        // A wrong password does not become right, and each try counts where somebody is shut out after
        // a few.
        let needs_somebody = matches!(problem, LoginNeeded | LoginRefused);
        self.stuck = Some(Stuck {
            problem,
            passes,
            until: (!needs_somebody).then_some(until),
        });
        self.link = if passes {
            Link::Lost { again_at: until }
        } else {
            Link::Off
        };
    }

    /// Something was done on a connection, which is free again.
    pub(crate) fn came_back(&mut self, idle: Idle) {
        if idle.has_worked {
            self.moved_at = Some(idle.since);
            self.failures = 0;
        }
        self.idle.push(idle);
    }

    /// A connection is no more, for `fault` where something was wrong with it. One that broke at its first
    /// command counts as one that could not be made: else a server that lets everybody in and hangs up is
    /// never left alone.
    pub(crate) fn ended(&mut self, now: Instant, fault: Option<Fault>, has_worked: bool) {
        use RemoteProblem::{Lost, Slow};

        let problem = match fault {
            Some(Fault::Server(problem)) => Some(problem),
            _ => None,
        };
        if problem.is_some() {
            self.moved_at = None;
        }
        if self.living() > 0 || self.is_opening() {
            return;
        }
        self.may_take_more();
        if self.needs_somebody() {
            return;
        }
        match problem.filter(|problem| matches!(problem, Lost | Slow)) {
            Some(problem) if !has_worked => self.leave_alone(problem, true, now),
            Some(_) => self.link = Link::Lost { again_at: now },
            None if self.link == Link::On => self.link = Link::Off,
            None => {}
        }
    }

    /// The connection `number`, which had lain idle, was found dead, and another one is made at once.
    /// Nobody has to hear of it.
    pub(crate) fn was_stale(&mut self, number: u64) {
        self.out.retain(|out| out.number != number);
        self.moved_at = None;
        if self.living() == 0 {
            self.may_take_more();
        }
    }

    fn may_take_more(&mut self) {
        if !self.is_most_kept {
            self.most = MOST;
            self.full_since = None;
        }
    }

    /// Ends every connection, and gives those that lay idle.
    pub(crate) fn hang_up(&mut self) -> Vec<Idle> {
        for out in self.out.drain(..) {
            out.stop.pull(Why::Ended);
        }
        self.link = Link::Off;
        std::mem::take(&mut self.idle)
    }

    /// Takes over what somebody has changed in the profile. `false` when it is another connection now.
    pub(crate) fn follow(&mut self, profile: &Arc<Profile>) -> bool {
        if Arc::ptr_eq(&self.profile, profile) {
            return true;
        }
        if !profile.connects_like(&self.profile) {
            return false;
        }
        let has_agreed = profile.trusted != self.profile.trusted
            || profile.plain_agreed != self.profile.plain_agreed;
        let asks = |stuck: &Stuck| stuck.problem == RemoteProblem::NotTrusted;
        if has_agreed && self.stuck.as_ref().is_some_and(asks) {
            self.stuck = None;
            self.failures = 0;
        }
        self.profile = Arc::clone(profile);
        true
    }

    /// The next one who wants a connection need not wait, unless a person has to do something first.
    pub(crate) fn try_now(&mut self, now: Instant) {
        let until = self.stuck.as_mut().and_then(|stuck| stuck.until.as_mut());
        let Some(until) = until else {
            return;
        };
        *until = now;
        self.failures = 0;
        if let Link::Lost { again_at } = &mut self.link {
            *again_at = now;
        }
    }

    /// Somebody has typed a password, which is right or wrong like any other.
    pub(crate) fn may_sign_in_again(&mut self) {
        use RemoteProblem::{BadKeyFile, LoginNeeded, LoginRefused};

        let is_login =
            |stuck: &mut Stuck| matches!(stuck.problem, LoginNeeded | LoginRefused | BadKeyFile);
        self.stuck.take_if(is_login);
        self.is_most_kept = false;
    }

    /// Whether a job need not wait for it: it is there, or a person has to do something. `None` when
    /// nobody knows now.
    pub(crate) fn is_ready(
        &self,
        now: Instant,
        is_fresh: impl Fn(Instant) -> bool,
    ) -> Option<bool> {
        if self.living() > 0 {
            return self.moved_at.filter(|moved| is_fresh(*moved)).map(|_| true);
        }
        let stuck = self.stuck.as_ref().filter(|stuck| stuck.holds(now))?;
        Some(!stuck.passes)
    }
}

/// Why a connection was not made.
#[derive(Debug)]
pub(crate) struct Refusal {
    pub(crate) fault: Fault,
    /// Whether it may be otherwise after a while.
    passes: bool,
}

impl Refusal {
    pub(crate) fn of(error: &io::Error, why: Option<Why>) -> Refusal {
        use RemoteProblem as Problem;

        // Somebody is there, but not at that port.
        let is_closed = why.is_none()
            && Problem::of(error).is_none()
            && error.kind() == io::ErrorKind::ConnectionRefused;
        let fault = match Fault::of(error, why) {
            _ if is_closed => Problem::NotThatService.into(),
            // Nothing was asked for yet that could be missing or refused.
            Fault::Item(_) | Fault::Unclear(_) | Fault::Name => Problem::Odd.into(),
            fault => fault,
        };
        let passes = matches!(
            fault,
            Fault::Server(Problem::Lost | Problem::Slow | Problem::NoHost)
        );
        Refusal {
            fault,
            passes: passes || is_closed,
        }
    }
}

impl From<RemoteProblem> for Refusal {
    fn from(problem: RemoteProblem) -> Self {
        Refusal {
            fault: problem.into(),
            passes: false,
        }
    }
}

/// What was found out on the way in.
#[derive(Default)]
pub(crate) struct Learned {
    pub(crate) address: Cell<Option<IpAddr>>,
    pub(crate) question: Cell<Option<Question>>,
    pub(crate) trusted: Cell<Option<Print>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::profile_of;

    #[test]
    fn a_file_comes_to_its_turn_on_the_only_connection() {
        let mut server = Server::new(Arc::new(profile_of("nas")));
        server.most = 1;
        let queue = Arc::clone(&server.queue);
        let now = Instant::now();
        let mut get = |what_for| {
            server.idle.push(Idle {
                session: None,
                stop: Stop::default(),
                since: now,
                has_worked: true,
            });
            let asked = Asked {
                number: 1,
                what_for,
                now,
                may_open: true,
            };
            let given = server.give(asked, &mut Vec::new());
            (server.out, server.idle) = (Vec::new(), Vec::new());
            matches!(given, Give::This(_))
        };
        let _command = Queued::new(Arc::clone(&queue), Use::Command);
        for _ in 0..100 {
            assert!(get(Use::Command), "no file waits");
        }
        assert!(!get(Use::File), "a command waits");
        for _ in 0..3 {
            let _file = Queued::new(Arc::clone(&queue), Use::File);
            for _ in 0..GO_FIRST {
                assert!(get(Use::Command));
            }
            assert!(!get(Use::Command), "it is the turn of the file");
            assert!(get(Use::File));
        }
    }
}
