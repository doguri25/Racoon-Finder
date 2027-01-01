//! SFTP, with `russh` and `russh-sftp`. Nothing of the two is named outside of here.
//!
//! - `brake`: their runtime, and what ends a wait in it.
//! - `login`: who the server is, and how somebody is let in.
//! - `key`: the key file.
//! - `files`: the commands.
//! - `flow`: the content of files, many pieces of which are under way at once.
//!
//! All connections to one server are channels of one connection of SSH: somebody signs in once. A channel
//! that is stopped is closed, and the others go on. The connection ends with its last channel, or a moment
//! later when that was stopped in the middle of something, and the runtime with the last connection.

mod brake;
mod files;
mod flow;
mod key;
mod login;

use std::collections::HashMap;
use std::future::{Future, poll_fn};
use std::net::IpAddr;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;
use std::time::Duration;
use std::{fmt, io};

use rf_core::{RemoteProblem, Secret};
use russh::client::{Handle, Msg};
use russh::{Channel, ChannelMsg, ChannelStream, Error};
use russh_sftp::client::{Config, RawSftpSession};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, oneshot};
use tokio::time::timeout;

use crate::profile::{Login, Print, Profile};
use crate::session::{Opens, Question, Session, Target};
use crate::stop::{Stop, Why};
use crate::wire;

use brake::{Brake, Cut, Engine, Pulls};
use files::{Files, Parts};
use login::{Door, Seen, With};

#[cfg(test)]
#[path = "../tests/common/ssh.rs"]
#[allow(dead_code, reason = "the tests of the whole crate use the rest of it")]
mod ssh;

/// How long a request waits for its answer, in seconds: longer than anybody does. Each call has a time of
/// its own, which its [`Stop`] tells.
const FOR_EVER: u64 = 24 * 60 * 60;

/// The version of SFTP that every server has. The later ones never came to be.
const VERSION: u32 = 3;

/// For how long a connection waits for somebody after its last channel was stopped: who leaves a folder
/// before it is listed is in the next one already, and who looks at a file does not read it to its end.
const RESTS: Duration = Duration::from_secs(10);

/// How often in a row a server may hang up on a secret, or say nothing to it, before that counts as an
/// answer. Once may be bad luck. But some do nothing else about a wrong password, and keep a list of those
/// who tried: nobody is told the same one for ever.
const IN_VAIN: usize = 2;

/// Makes the connections of SFTP.
#[derive(Default)]
pub(crate) struct Sftp(Mutex<Shared>);

/// What its connections share, for as long as there is one.
#[derive(Default)]
struct Shared {
    engine: Weak<Engine>,
    lines: Vec<Weak<Line>>,
    in_vain: Vec<InVain>,
}

/// What a server was told that it has never answered: one thing for each of them.
struct InVain {
    profile: Profile,
    secret: Option<Secret>,
    times: usize,
}

impl InVain {
    fn is_for(&self, to: &Target<'_>) -> bool {
        self.profile.connects_like(to.profile) && is_same(self.secret.as_ref(), to.secret)
    }
}

impl fmt::Debug for Sftp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sftp")
    }
}

/// A connection of SSH that somebody has signed in with. Its channels are the connections of the rest of
/// this crate.
struct Line {
    handle: Handle<Door>,
    seen: Arc<Seen>,
    /// Whom it was made for.
    profile: Profile,
    secret: Option<Secret>,
    print: Print,
    address: IpAddr,
    /// Whether the server took too long for something. Nobody else is to wait for it here.
    is_doubted: AtomicBool,
    /// Has no permit to give, and is closed once nobody is to come any more.
    over: Semaphore,
    _ends: Pulls,
    /// It goes after all that runs in it.
    engine: Arc<Engine>,
}

impl Line {
    /// Whether somebody who wants to connect to `to` can have a channel of this one: it must have been let
    /// in with the same secret, or a wrong one would be taken for the right one.
    fn serves(&self, to: &Target<'_>) -> bool {
        self.profile.connects_like(to.profile)
            && to.profile.trusted == Some(self.print)
            && is_same(self.secret.as_ref(), to.secret)
            && !self.is_doubted.load(Ordering::Relaxed)
            && !self.has_ended()
    }

    fn has_ended(&self) -> bool {
        self.handle.is_closed() || self.seen.has_ended()
    }

    fn doubt(&self) {
        self.is_doubted.store(true, Ordering::Relaxed);
    }

    /// Keeps it for a moment, with nobody who uses it.
    fn rest(self: &Arc<Self>) {
        if self.is_doubted.load(Ordering::Relaxed) || self.has_ended() {
            return;
        }
        let line = Arc::clone(self);
        self.engine.leave(async move {
            drop(timeout(RESTS, line.over.acquire()).await);
        });
    }
}

/// By what becomes of them: a secret is not compared letter by letter.
fn is_same(one: Option<&Secret>, other: Option<&Secret>) -> bool {
    let digest = |secret: &Secret| Sha256::digest(secret.expose().as_bytes());
    one.map(digest) == other.map(digest)
}

impl Opens for Sftp {
    fn open(&self, to: &Target<'_>, stop: &Stop) -> io::Result<Box<dyn Session>> {
        let brake = Brake::default();
        let pulled = brake.clone();
        let on_pull = stop.on_pull(move || pulled.pull());
        let ends = Pulls(brake.clone());
        let (line, parts) = match self.join(to, stop, &brake)? {
            Some(opened) => opened,
            None => self.connect(to, stop, &brake)?,
        };
        let held = (on_pull, ends);
        Ok(Box::new(Files::new(parts, line, brake, stop.clone(), held)))
    }

    fn hang_up(&self, profile: Option<&Profile>) {
        for line in self.shared().lines.iter().filter_map(Weak::upgrade) {
            if profile.is_none_or(|profile| profile.connects_like(&line.profile)) {
                line.over.close();
            }
        }
        let is_kept = |told: &InVain| profile.is_some_and(|one| !one.connects_like(&told.profile));
        self.shared().in_vain.retain(is_kept);
    }
}

impl Sftp {
    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens a channel of a connection that is there. `None` when there is none, or none any more.
    fn join(
        &self,
        to: &Target<'_>,
        stop: &Stop,
        brake: &Brake,
    ) -> io::Result<Option<(Arc<Line>, Parts)>> {
        let line = {
            let mut shared = self.shared();
            shared.lines.retain(|line| line.strong_count() > 0);
            let mut lines = shared.lines.iter().filter_map(Weak::upgrade);
            lines.find(|line| line.serves(to))
        };
        let Some(line) = line else {
            return Ok(None);
        };
        to.found.met(line.address);
        to.found.trusts(line.print);
        match line
            .engine
            .wait(brake, async { Ok(channel(&line, brake).await) })
        {
            Ok(Ok(parts)) => Ok(Some((line, parts))),
            Ok(Err(NoFiles::Gone)) => Ok(None),
            // It has files and has shown them: it has no room for one more.
            Ok(Err(NoFiles::NoRoom | NoFiles::None)) => Err(RemoteProblem::Lost.into()),
            Err(error) => {
                if stop.why() == Some(Why::Slow) {
                    line.doubt();
                }
                // Who did not want to wait comes back for something else.
                line.rest();
                Err(error)
            }
        }
    }

    fn connect(
        &self,
        to: &Target<'_>,
        stop: &Stop,
        brake: &Brake,
    ) -> io::Result<(Arc<Line>, Parts)> {
        let profile = to.profile;
        let socket = wire::dial(&profile.host, profile.port, stop)?;
        let address = socket.peer_addr()?.ip();
        to.found.met(address);

        let engine = self.engine()?;
        // From here on it ends when this fails.
        let (cut, seen) = (Brake::default(), Arc::<Seen>::default());
        let ends = Pulls(cut.clone());
        let trusted = profile.trusted;
        let shaken = engine.wait(brake, login::shake_hands(socket, trusted, &cut, &seen));
        let mut handle = shaken.map_err(|error| ask_about(&seen, error, to))?;
        let print = seen.print().ok_or(RemoteProblem::NotTrusted)?;
        to.found.trusts(print);

        if self.is_told_in_vain(to) {
            return Err(RemoteProblem::LoginRefused.into());
        }
        let with = means(to, stop)?;
        let signed = engine.wait(
            brake,
            login::sign_in(&mut handle, &seen, &profile.user, with),
        );
        self.judged(to, stop, &seen, signed)?;
        let line = Arc::new(Line {
            handle,
            seen,
            profile: profile.clone(),
            secret: to.secret.cloned(),
            print,
            address,
            is_doubted: AtomicBool::new(false),
            over: Semaphore::new(0),
            _ends: ends,
            engine,
        });
        let opened = line
            .engine
            .wait(brake, async { Ok(channel(&line, brake).await) });
        // Nobody else knows of it yet, nor will anybody: it is not to wait for its channel.
        let opened = opened.inspect_err(|_| line.over.close())?;
        let parts = opened.map_err(|no_files| match no_files {
            NoFiles::None => RemoteProblem::NotThatService,
            NoFiles::NoRoom | NoFiles::Gone => RemoteProblem::Lost,
        })?;
        self.shared().lines.push(Arc::downgrade(&line));
        Ok((line, parts))
    }

    /// Whether the server was told this often enough. It is said once: who comes with it again after that has
    /// a reason to.
    fn is_told_in_vain(&self, to: &Target<'_>) -> bool {
        let in_vain = &mut self.shared().in_vain;
        let known = in_vain.iter().position(|told| told.is_for(to));
        let known = known.filter(|at| in_vain[*at].times >= IN_VAIN);
        known.map(|at| in_vain.swap_remove(at)).is_some()
    }

    /// What is to be made of how somebody `signed` in with what is in `to`, of which this takes note.
    fn judged(
        &self,
        to: &Target<'_>,
        stop: &Stop,
        seen: &Seen,
        signed: io::Result<()>,
    ) -> io::Result<()> {
        let why = stop.why();
        let is_answered = match &signed {
            Ok(()) => true,
            Err(error) => RemoteProblem::of(error) == Some(RemoteProblem::LoginRefused),
        };
        // Who did not wait for the answer knows nothing of it.
        let has_waited = matches!(why, None | Some(Why::Slow));
        let tells_something = is_answered || seen.is_unanswered() && has_waited;
        if !tells_something {
            return signed;
        }
        {
            let in_vain = &mut self.shared().in_vain;
            let before = in_vain.iter().find(|told| told.is_for(to));
            let times = before.map_or(1, |told| told.times + 1);
            in_vain.retain(|told| !told.profile.connects_like(to.profile));
            if !is_answered {
                in_vain.push(InVain {
                    profile: to.profile.clone(),
                    secret: to.secret.cloned(),
                    times,
                });
            }
        }
        // To who has waited too long it was said already that the server is slow.
        if !is_answered && why.is_none() && self.is_told_in_vain(to) {
            return Err(RemoteProblem::LoginRefused.into());
        }
        signed
    }

    fn engine(&self) -> io::Result<Arc<Engine>> {
        let mut shared = self.shared();
        if let Some(engine) = shared.engine.upgrade() {
            return Ok(engine);
        }
        let engine = Arc::new(Engine::start()?);
        shared.engine = Arc::downgrade(&engine);
        Ok(engine)
    }
}

/// Leaves the question whether to trust a server that nobody has agreed to.
fn ask_about(seen: &Seen, error: io::Error, to: &Target<'_>) -> io::Error {
    if RemoteProblem::of(&error) == Some(RemoteProblem::NotTrusted)
        && let Some(now) = seen.print()
    {
        to.found.ask(match to.profile.trusted {
            Some(was) => Question::Changed { was, now },
            None => Question::Unknown(now),
        });
    }
    error
}

/// What somebody signs in with. A key is read only now, when it is known for whom.
fn means(to: &Target<'_>, stop: &Stop) -> io::Result<With> {
    match (&to.profile.login, to.secret) {
        (Login::Guest, _) => Ok(With::Nothing),
        (Login::Password, None) => Err(RemoteProblem::LoginNeeded.into()),
        (Login::Password, Some(secret)) => Ok(With::Password(secret.clone())),
        (Login::KeyFile(path), passphrase) => {
            let (path, passphrase) = (path.clone(), passphrase.cloned());
            let key = wire::aside(stop, move || key::read(&path, passphrase.as_ref()))?;
            Ok(With::Key(Arc::new(key)))
        }
    }
}

/// Why there is no channel with files.
enum NoFiles {
    /// The server lets nobody have one more.
    NoRoom,
    /// It has no files to show.
    None,
    /// The connection has ended.
    Gone,
}

/// A channel that is closed when it is dropped. One of `russh` is only once it is a stream, and the server
/// would hold on to it for as long as the connection lives.
struct Opened(Option<Channel<Msg>>);

impl Opened {
    fn into_stream(mut self) -> Option<ChannelStream<Msg>> {
        self.0.take().map(Channel::into_stream)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        drop(self.0.take().map(Channel::into_stream));
    }
}

/// Opens a channel of `line`. Who stops waiting leaves one that the server gives all the same, and nobody
/// would know of it: so this is waited for in any case, and what comes too late is closed.
async fn open_channel(line: &Arc<Line>) -> Result<Opened, Error> {
    let (mut tell, told) = oneshot::channel();
    let it = Arc::clone(line);
    line.engine.leave(async move {
        let opened = {
            let mut opening = pin!(it.handle.channel_open_session());
            let mut given_up = pin!(async {
                tell.closed().await;
                drop(timeout(RESTS, it.over.acquire()).await);
            });
            let either = poll_fn(|context| match opening.as_mut().poll(context) {
                Poll::Ready(opened) => Poll::Ready(Some(opened)),
                Poll::Pending => given_up.as_mut().poll(context).map(|()| None),
            });
            either.await
        };
        match opened {
            Some(opened) => drop(tell.send(opened.map(|channel| Opened(Some(channel))))),
            // Nobody knows whether it is there.
            None => it.doubt(),
        }
    });
    told.await.unwrap_or(Err(Error::RecvError))
}

/// Opens a channel of `line` and begins to speak SFTP on it. `brake` ends that one and no other.
async fn channel(line: &Arc<Line>, brake: &Brake) -> Result<Parts, NoFiles> {
    let channel = open_channel(line).await.map_err(|error| match error {
        Error::ChannelOpenFailure(_) => NoFiles::NoRoom,
        _ => NoFiles::Gone,
    })?;
    let begun = begin(channel, brake).await;
    begun.ok_or(if line.has_ended() {
        NoFiles::Gone
    } else {
        NoFiles::None
    })
}

async fn begin(mut opened: Opened, brake: &Brake) -> Option<Parts> {
    let channel = opened.0.as_mut()?;
    channel.request_subsystem(true, "sftp").await.ok()?;
    loop {
        match channel.wait().await? {
            ChannelMsg::Success => break,
            ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof => return None,
            _ => {}
        }
    }
    let config = Config {
        request_timeout_secs: FOR_EVER,
        ..Config::default()
    };
    let stream = Cut::new(opened.into_stream()?, brake);
    let raw = RawSftpSession::new_with_config(stream, config);
    let hello = raw.init().await.ok()?;
    if hello.version < VERSION {
        return None;
    }
    let knows = |name: &str, version: &str| has(&hello.extensions, name, version);
    let limits = if knows("limits@openssh.com", "1") {
        raw.limits().await.ok()
    } else {
        None
    };
    Some(Parts {
        replaces: knows("posix-rename@openssh.com", "1"),
        tells_room: knows("statvfs@openssh.com", "2"),
        most_read: limits.as_ref().map_or(0, |limits| limits.max_read_len),
        most_written: limits.as_ref().map_or(0, |limits| limits.max_write_len),
        raw: Arc::new(raw),
    })
}

/// Another version of an extension is another command.
fn has(extensions: &HashMap<String, String>, name: &str, version: &str) -> bool {
    extensions.get(name).is_some_and(|known| known == version)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::thread;

    use super::*;
    use crate::session::{At, Found, Put};
    use crate::sftp::ssh::{Habit, SshServer};
    use crate::stop::Why;
    use crate::testkit::{PASSWORD, profile_of};

    /// Nobody is asked anything.
    struct Nobody;

    impl Found for Nobody {
        fn met(&self, _: IpAddr) {}

        fn ask(&self, _: Question) {}

        fn trusts(&self, _: Print) {}
    }

    fn profile(server: &SshServer) -> Profile {
        Profile {
            port: server.port(),
            trusted: Some(Print(server.print().0)),
            ..profile_of(&server.host())
        }
    }

    fn open(
        sftp: &Sftp,
        profile: &Profile,
        password: &str,
        stop: &Stop,
    ) -> Result<Box<dyn Session>, Option<RemoteProblem>> {
        let secret = Secret::new(password.to_owned());
        let to = Target {
            profile,
            secret: Some(&secret),
            found: &Nobody,
        };
        sftp.open(&to, stop)
            .map_err(|error| RemoteProblem::of(&error))
    }

    /// Does `work`, and ends it for `why` once it `is_time`, if it has not ended by then.
    fn ended<T: Send>(
        why: Why,
        is_time: impl Fn() -> bool,
        stop: &Stop,
        work: impl FnOnce() -> T + Send,
    ) -> T {
        thread::scope(|scope| {
            let worker = scope.spawn(work);
            while !is_time() && !worker.is_finished() {
                thread::sleep(Duration::from_millis(5));
            }
            stop.pull(why);
            worker.join().unwrap()
        })
    }

    #[test]
    fn a_password_that_nobody_answers_is_not_told_for_ever() {
        let (server, sftp) = (SshServer::new(), Sftp::default());
        let profile = profile(&server);
        server.take_up(Habit::KeepsToItself);
        let told = || server.seen().passwords;
        let try_it = |password: &str, why| {
            let (stop, before) = (Stop::default(), told());
            let open = || open(&sftp, &profile, password, &stop).map(drop);
            let said = ended(why, || told() > before, &stop, open).unwrap_err();
            (said, told() - before)
        };
        // Who does not wait for the answer knows nothing of it.
        for _ in 0..3 {
            assert_eq!(try_it("letmein", Why::Cancelled).1, 1);
        }
        assert_eq!(try_it("letmein", Why::Slow).1, 1);
        // Another one is another one.
        for password in ["letmein2", "letmein", "letmein"] {
            assert_eq!(try_it(password, Why::Slow).1, 1);
        }
        let refused = Some(RemoteProblem::LoginRefused);
        assert_eq!(try_it("letmein", Why::Slow), (refused, 0));

        // That was said. Who comes with it again has a reason to.
        assert_eq!(try_it("letmein", Why::Slow).1, 1);
        server.leave_off();
        open(&sftp, &profile, PASSWORD, &Stop::default()).unwrap();
    }

    #[test]
    fn only_a_line_that_is_slow_is_left() {
        for (why, habit, command, connections) in [
            (Why::Cancelled, Habit::KeepsWaiting, "channel", 1),
            (Why::Cancelled, Habit::Silent, "init", 1),
            (Why::Slow, Habit::KeepsWaiting, "channel", 2),
            (Why::Slow, Habit::Silent, "init", 2),
        ] {
            let (server, sftp) = (SshServer::new(), Sftp::default());
            let profile = profile(&server);
            let first = open(&sftp, &profile, PASSWORD, &Stop::default()).unwrap();
            let (first, before) = (RefCell::new(Some(first)), server.count(command));
            server.take_up(habit);
            let stop = Stop::default();
            let open_it = || open(&sftp, &profile, PASSWORD, &stop).map(drop);
            // Whoever had it before goes meanwhile, and nobody else is there.
            let has_come = || {
                let has_come = server.count(command) > before;
                has_come && first.take().is_some()
            };
            ended(why, has_come, &stop, open_it).unwrap_err();
            server.leave_off();
            let _second = open(&sftp, &profile, PASSWORD, &Stop::default()).unwrap();
            let seen = server.seen();
            assert_eq!(seen.connections, connections, "{why:?} at {command}");
        }
    }

    #[test]
    fn what_was_written_is_answered_piece_by_piece() {
        let (server, sftp) = (SshServer::new(), Sftp::default());
        let profile = profile(&server);
        // The third piece never is.
        server.take_up(Habit::Forgets(65_536));
        for at_the_end in [false, true] {
            let stop = Stop::default();
            let session = open(&sftp, &profile, PASSWORD, &stop).unwrap();
            let way = [b"a".to_vec()];
            let begun = session.write(At(&way), Put::Empty, None);
            let mut upload = begun.map_err(|(error, _)| error).unwrap();
            let content = vec![7; 100_000];
            let mut left = &content[..];
            while !left.is_empty() {
                let sent = upload.write(left).unwrap();
                left = &left[sent..];
            }
            let mut settle = || {
                if at_the_end {
                    upload.push()
                } else {
                    upload.settle()
                }
            };
            // More than one may have been answered by now.
            let mut answered = 0;
            while answered < 65_536 {
                let more = settle().unwrap();
                assert!(more > 0);
                answered += more;
            }
            assert_eq!(answered, 65_536);
            let writes = || server.count("write") % 4 == 0;
            assert!(ended(Why::Slow, writes, &stop, settle).is_err());
        }

        server.leave_off();
        let session = open(&sftp, &profile, PASSWORD, &Stop::default()).unwrap();
        let begun = session.write(At(&[b"a".to_vec()]), Put::Empty, None);
        let mut upload = begun.map_err(|(error, _)| error).unwrap();
        assert_eq!(upload.settle().unwrap(), 0);
        upload.write_all(&[7; 100]).unwrap();
        assert_eq!(upload.settle().unwrap(), 100);
        assert_eq!(upload.push().unwrap(), 0);
        upload.finish().unwrap();
    }
}
