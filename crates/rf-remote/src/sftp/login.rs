//! How somebody is let in by a server of SSH. Who it is comes first: a key that nobody has agreed to ends
//! the connection before a name is sent.

use std::borrow::Cow;
use std::future::{Future, ready};
use std::io;
use std::net::TcpStream;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use rf_core::{RemoteProblem, Secret};
use russh::client::{self, AuthResult, DisconnectReason, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Error, MethodKind, Preferred};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::brake::{Brake, Cut};
use crate::profile::Print;

/// A server that says nothing for so long is asked whether it is still there, and given up after
/// [`UNANSWERED`] times. So those who have nothing to ask just then hear of its end as well.
const QUIET: Duration = Duration::from_secs(15);
const UNANSWERED: usize = 3;

/// After so many rounds of questions no more of them is answered.
const ROUNDS: usize = 8;

/// A server says who it is within its first words. What comes before that is for people.
const FIRST_WORDS: usize = 1_024;

/// What `OpenSSH` says instead when it has no time for one more.
const BUSY: [&[u8]; 2] = [b"Exceeded MaxStartups", b"Not allowed at this time"];

/// What is found out about a server while somebody connects to it. None of it is a word of the server's.
#[derive(Default)]
pub(super) struct Seen(Mutex<Facts>);

#[derive(Default)]
struct Facts {
    print: Option<Print>,
    end: Option<End>,
    /// Whether the server was told a secret, or was shown a key, and has said nothing to that yet.
    is_unanswered: bool,
    /// Until it says that it speaks SSH.
    first_words: Vec<u8>,
    speaks_ssh: bool,
}

/// How a connection ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The server lets nobody in that way, or in any way that this crate knows.
    NoWayIn,
    /// The server said goodbye.
    Goodbye,
    Broken,
}

impl Seen {
    pub(super) fn print(&self) -> Option<Print> {
        self.facts().print
    }

    pub(super) fn has_ended(&self) -> bool {
        self.facts().end.is_some()
    }

    /// Whether the server knows what somebody signs in with, and never said whether that is right.
    pub(super) fn is_unanswered(&self) -> bool {
        self.facts().is_unanswered
    }

    fn is_told(&self, is_told: bool) {
        self.facts().is_unanswered = is_told;
    }

    fn facts(&self) -> MutexGuard<'_, Facts> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in what the server says first, and fails once that is a reply as those of FTP and of mail are:
    /// that server would wait for us as we do for it.
    fn hears(&self, words: &[u8]) -> io::Result<()> {
        let mut facts = self.facts();
        let room = FIRST_WORDS.saturating_sub(facts.first_words.len());
        facts.first_words.extend(words.iter().take(room));
        let first = &facts.first_words;
        if matches!(first[..], [a, b, c, b' ' | b'-', ..] if [a, b, c].iter().all(u8::is_ascii_digit))
        {
            return Err(RemoteProblem::NotThatService.into());
        }
        // The first version is another language.
        let is_it = |line: &[u8]| line.starts_with(b"SSH-2.0-") || line.starts_with(b"SSH-1.99-");
        facts.speaks_ssh = first.split(|byte| *byte == b'\n').any(is_it);
        Ok(())
    }

    /// Whether somebody is there who speaks another language.
    fn is_a_stranger(&self) -> bool {
        let facts = self.facts();
        let first = &facts.first_words;
        let is_busy = BUSY.iter().any(|words| first.starts_with(words));
        !facts.speaks_ssh && !first.is_empty() && !is_busy
    }

    /// Why nobody was let in where the connection is over. Some servers say goodbye to who gave a wrong
    /// password.
    fn refusal(&self) -> io::Error {
        let mut facts = self.facts();
        let is_refused = match facts.end {
            Some(End::NoWayIn) => true,
            Some(End::Goodbye) => facts.is_unanswered,
            None | Some(End::Broken) => false,
        };
        if is_refused {
            facts.is_unanswered = false;
            return RemoteProblem::LoginRefused.into();
        }
        RemoteProblem::Lost.into()
    }
}

/// Looks at who the server is.
pub(super) struct Door {
    trusted: Option<Print>,
    seen: Arc<Seen>,
}

impl client::Handler for Door {
    type Error = Error;

    fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        let print = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => {
                key.fingerprint(HashAlg::Sha256).sha256().map(Print)
            }
            // None was asked for.
            PublicKeyOrCertificate::Certificate(_) => None,
        };
        self.seen.facts().print = print;
        ready(Ok(print.is_some() && print == self.trusted))
    }

    fn disconnected(
        &mut self,
        reason: DisconnectReason<Error>,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        let end = match &reason {
            DisconnectReason::ReceivedDisconnect(_) => End::Goodbye,
            DisconnectReason::Error(Error::NoAuthMethod) => End::NoWayIn,
            DisconnectReason::Error(_) => End::Broken,
        };
        self.seen.facts().end = Some(end);
        ready(match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(error) => Err(error),
        })
    }
}

/// The socket, with somebody who listens to the first words.
struct Ear<S> {
    socket: S,
    /// Gone once they are known.
    listens: Option<Arc<Seen>>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Ear<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let read = Pin::new(&mut self.socket).poll_read(context, buffer);
        if let Some(seen) = &self.listens
            && matches!(read, Poll::Ready(Ok(())))
        {
            seen.hears(&buffer.filled()[before..])?;
            if seen.facts().speaks_ssh {
                self.listens = None;
            }
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Ear<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Windows does not shut down what the other side has reset. `russh` would leave it at that error and
        // never tell the `Door` how the connection has ended. The socket is closed in any case.
        let shut = Pin::new(&mut self.socket).poll_shutdown(context);
        shut.map(|_| Ok(()))
    }
}

/// Makes a connection of SSH out of `socket`, which `brake` ends. It fails with `NotTrusted` when the server
/// has another print than `trusted`; then `seen` has that.
pub(super) async fn shake_hands(
    socket: TcpStream,
    trusted: Option<Print>,
    brake: &Brake,
    seen: &Arc<Seen>,
) -> io::Result<Handle<Door>> {
    socket.set_nonblocking(true)?;
    let socket = tokio::net::TcpStream::from_std(socket)?;
    greet(Cut::new(socket, brake), trusted, seen).await
}

async fn greet<S>(socket: S, trusted: Option<Print>, seen: &Arc<Seen>) -> io::Result<Handle<Door>>
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let ear = Ear {
        socket,
        listens: Some(Arc::clone(seen)),
    };
    let door = Door {
        trusted,
        seen: Arc::clone(seen),
    };
    let shaken = client::connect_stream(Arc::new(config()), ear, door).await;
    shaken.map_err(|error| match problem(&error) {
        RemoteProblem::Lost | RemoteProblem::Odd if seen.is_a_stranger() => {
            RemoteProblem::NotThatService.into()
        }
        problem => problem.into(),
    })
}

fn config() -> client::Config {
    let mut preferred = Preferred::DEFAULT;
    // A signature that is made with SHA-1 proves nothing. The others stay in their order: the print that
    // somebody has agreed to is that of the first one that the server has.
    let keys = preferred.key.iter().cloned();
    let keys = keys.filter(|key| *key != Algorithm::Rsa { hash: None });
    preferred.key = Cow::Owned(keys.collect());
    let mut config = client::Config::default();
    config.preferred = preferred;
    config.keepalive_interval = Some(QUIET);
    config.keepalive_max = UNANSWERED;
    config
}

/// What an error of `russh` is. The text in it can be the server's.
pub(super) fn problem(error: &Error) -> RemoteProblem {
    match error {
        Error::UnknownKey => RemoteProblem::NotTrusted,
        Error::NoCommonAlgo { .. } => RemoteProblem::TooOld,
        Error::Version => RemoteProblem::NotThatService,
        Error::NoAuthMethod => RemoteProblem::LoginRefused,
        Error::IO(error) => RemoteProblem::of(error).unwrap_or(RemoteProblem::Lost),
        Error::Disconnect
        | Error::HUP
        | Error::ConnectionTimeout
        | Error::KeepaliveTimeout
        | Error::InactivityTimeout
        | Error::SendError
        | Error::RecvError
        | Error::ChannelOpenFailure(_) => RemoteProblem::Lost,
        _ => RemoteProblem::Odd,
    }
}

/// What somebody signs in with.
pub(super) enum With {
    Nothing,
    Password(Secret),
    Key(Arc<PrivateKey>),
}

/// Signs in as `user`. What he has is sent once, in one way: a second time would be one more on the
/// server's list of those who tried.
pub(super) async fn sign_in(
    line: &mut Handle<Door>,
    seen: &Seen,
    user: &str,
    with: With,
) -> io::Result<()> {
    let ways = match line.authenticate_none(user).await {
        Ok(AuthResult::Success) => return Ok(()),
        Ok(AuthResult::Failure {
            remaining_methods, ..
        }) if !remaining_methods.is_empty() => remaining_methods,
        Ok(AuthResult::Failure { .. }) | Err(_) => return Err(ended(line, seen).await),
    };
    let tried = match with {
        With::Password(secret) if ways.contains(&MethodKind::Password) => {
            seen.is_told(true);
            line.authenticate_password(user, secret.expose()).await
        }
        With::Password(secret) if ways.contains(&MethodKind::KeyboardInteractive) => {
            return answer(line, seen, user, &secret).await;
        }
        With::Key(key) if ways.contains(&MethodKind::PublicKey) => {
            let hash = hash(line, seen, &key).await?;
            let key = PrivateKeyWithHashAlg::new(key, hash);
            seen.is_told(true);
            line.authenticate_publickey(user, key).await
        }
        With::Nothing | With::Password(_) | With::Key(_) => {
            return Err(RemoteProblem::LoginRefused.into());
        }
    };
    match tried {
        Ok(AuthResult::Success) => Ok(()),
        // Nor is it enough that this was right when the server wants something else as well.
        Ok(AuthResult::Failure {
            remaining_methods, ..
        }) if !remaining_methods.is_empty() => {
            seen.is_told(false);
            Err(RemoteProblem::LoginRefused.into())
        }
        Ok(AuthResult::Failure { .. }) => Err(ended(line, seen).await),
        Err(error) => Err(not_sent(line, seen, &error).await),
    }
}

/// Why nobody was let in by a server that lets nobody try any more, or whose connection broke: `russh` says
/// the same of both, and knows more only when `line` is over, which it is in a moment.
async fn ended(line: &mut Handle<Door>, seen: &Seen) -> io::Error {
    // The `Door` has heard what there was to hear.
    drop(line.await);
    seen.refusal()
}

/// As [`ended`], after `error`: what the connection did not take any more was told to nobody.
async fn not_sent(line: &mut Handle<Door>, seen: &Seen, error: &Error) -> io::Error {
    if matches!(error, Error::SendError) {
        seen.is_told(false);
    }
    ended(line, seen).await
}

/// What a signature with `key` is made with, for a key of RSA.
async fn hash(
    line: &mut Handle<Door>,
    seen: &Seen,
    key: &PrivateKey,
) -> io::Result<Option<HashAlg>> {
    if !key.algorithm().is_rsa() {
        return Ok(None);
    }
    match line.best_supported_rsa_hash().await {
        Ok(Some(None)) => Err(RemoteProblem::TooOld.into()),
        Ok(Some(hash)) => Ok(hash),
        // It does not tell.
        Ok(None) => Ok(Some(HashAlg::Sha256)),
        // Only a connection that is over does not say what it knows.
        Err(_) => Err(ended(line, seen).await),
    }
}

/// Gives the password to a server that asks for it as for anything else. One question whose answer is hidden
/// is that for the password. Nobody here can answer another one, as that for a code.
async fn answer(
    line: &mut Handle<Door>,
    seen: &Seen,
    user: &str,
    password: &Secret,
) -> io::Result<()> {
    let mut has_told = false;
    let started = line.authenticate_keyboard_interactive_start(user, None::<String>);
    let mut said = started.await;
    for _ in 0..ROUNDS {
        let prompts = match said {
            Ok(KeyboardInteractiveAuthResponse::Success) => return Ok(()),
            Ok(KeyboardInteractiveAuthResponse::Failure { .. }) => break,
            Ok(KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. }) => prompts,
            Err(error) => return Err(not_sent(line, seen, &error).await),
        };
        let answers = match prompts.as_slice() {
            // Something to read, and nothing to say to it.
            [] => Vec::new(),
            [one] if !one.echo && !has_told => {
                has_told = true;
                seen.is_told(true);
                vec![password.expose().to_owned()]
            }
            _ => break,
        };
        let answered = line.authenticate_keyboard_interactive_respond(answers);
        said = answered.await;
    }
    seen.is_told(false);
    Err(RemoteProblem::LoginRefused.into())
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::pin::pin;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::sftp::brake::Engine;
    use crate::sftp::ssh::{Habit, SshServer};

    /// A socket that cannot be shut down in the right way: as one of Windows that the other side has reset,
    /// or for as long as somebody `holds` it.
    struct Stubborn {
        socket: tokio::net::TcpStream,
        holds: Option<Arc<AtomicBool>>,
    }

    impl AsyncRead for Stubborn {
        fn poll_read(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.socket).poll_read(context, buffer)
        }
    }

    impl AsyncWrite for Stubborn {
        fn poll_write(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.socket).poll_write(context, bytes)
        }

        fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.socket).poll_flush(context)
        }

        fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
            match &self.holds {
                Some(holds) if holds.load(Ordering::Relaxed) => {
                    context.waker().wake_by_ref();
                    Poll::Pending
                }
                Some(_) => Poll::Ready(Ok(())),
                None => Poll::Ready(Err(io::ErrorKind::ConnectionReset.into())),
            }
        }
    }

    /// Connects to `server`, which is trusted.
    async fn meet(
        server: &SshServer,
        holds: Option<Arc<AtomicBool>>,
    ) -> io::Result<(Handle<Door>, Arc<Seen>)> {
        let socket = tokio::net::TcpStream::connect((server.host(), server.port())).await?;
        let seen = Arc::<Seen>::default();
        let socket = Stubborn { socket, holds };
        let line = greet(socket, Some(Print(server.print().0)), &seen).await?;
        Ok((line, seen))
    }

    fn a_password() -> With {
        With::Password(Secret::new("letmein".to_owned()))
    }

    #[test]
    fn a_connection_that_was_reset_is_no_refusal() {
        let engine = Engine::start().unwrap();
        for (habit, said) in [
            (Habit::HangsUpAt("none"), RemoteProblem::Lost),
            (Habit::HangsUpAt("password"), RemoteProblem::Lost),
            // It says so before it hangs up, and that counts.
            (Habit::SaysGoodbye, RemoteProblem::LoginRefused),
        ] {
            let server = SshServer::new();
            server.take_up(habit);
            let signed = engine.wait(&Brake::default(), async {
                let (mut line, seen) = meet(&server, None).await?;
                sign_in(&mut line, &seen, "teacher", a_password()).await
            });
            let problem = RemoteProblem::of(&signed.unwrap_err());
            assert_eq!(problem, Some(said), "{habit:?}");
        }
    }

    #[test]
    fn a_connection_that_is_just_ending_refuses_nobody() {
        let (engine, server) = (Engine::start().unwrap(), SshServer::new());
        let signed = engine.wait(&Brake::default(), async {
            let holds = Arc::new(AtomicBool::new(true));
            let (mut line, seen) = meet(&server, Some(Arc::clone(&holds))).await?;
            server.cut();
            while !line.is_closed() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // Nobody has said yet how it has ended.
            assert!(!seen.has_ended());
            let mut signing = pin!(sign_in(&mut line, &seen, "teacher", a_password()));
            let at_once = poll_fn(|context| match signing.as_mut().poll(context) {
                Poll::Ready(signed) => Poll::Ready(Some(signed)),
                Poll::Pending => Poll::Ready(None),
            });
            let at_once = at_once.await;
            holds.store(false, Ordering::Relaxed);
            match at_once {
                Some(signed) => signed,
                None => signing.await,
            }
        });
        let problem = RemoteProblem::of(&signed.unwrap_err());
        assert_eq!(problem, Some(RemoteProblem::Lost));
    }

    #[test]
    fn a_refusal_that_leaves_no_way_in_is_one() {
        // To `russh` it is the same as a connection that broke, until that has come to its end.
        let (engine, server) = (Engine::start().unwrap(), SshServer::new());
        let holds = Arc::new(AtomicBool::new(true));
        let held = Arc::clone(&holds);
        engine.leave(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            held.store(false, Ordering::Relaxed);
        });
        let signed = engine.wait(&Brake::default(), async {
            let (mut line, seen) = meet(&server, Some(holds)).await?;
            sign_in(&mut line, &seen, "teacher", a_password()).await
        });
        let problem = RemoteProblem::of(&signed.unwrap_err());
        assert_eq!(problem, Some(RemoteProblem::LoginRefused));
        assert_eq!(server.seen().passwords, 1);
    }

    #[test]
    fn nothing_that_rests_on_sha_1_is_offered() {
        let preferred = config().preferred;
        let keys = preferred.key.iter().map(ToString::to_string);
        let kex = preferred.kex.iter().map(|name| name.as_ref().to_owned());
        let mac = preferred.mac.iter().map(|name| name.as_ref().to_owned());
        let cipher = preferred.cipher.iter().map(|name| name.as_ref().to_owned());
        let all: Vec<String> = keys.chain(kex).chain(mac).chain(cipher).collect();
        assert!(all.len() > 10);
        for name in all {
            let is_old = name.contains("sha1")
                || name.contains("cbc")
                || ["ssh-rsa", "ssh-dss", "none", "clear"].contains(&name.as_str());
            assert!(!is_old, "{name}");
        }
    }

    #[test]
    fn the_first_words_tell_who_speaks_ssh() {
        for (words, is_a_stranger) in [
            (&b""[..], false),
            (b"SSH-2.0-dropbear\r\n", false),
            (
                b"This is the NAS of a school.\r\nSSH-2.0-OpenSSH_9.9\r\n",
                false,
            ),
            (b"Exceeded MaxStartups\r\n", false),
            (b"SSH-1.99-Old\r\n", false),
            (b"SSH-1.5-Older\r\n", true),
            (b"HTTP/1.1 400 Bad Request\r\n", true),
            (b"\x15\x03\x01", true),
            (b"My SSH-2.0 server", true),
        ] {
            let seen = Seen::default();
            // In whatever pieces they come.
            for word in words.chunks(3) {
                seen.hears(word).unwrap();
            }
            assert_eq!(seen.is_a_stranger(), is_a_stranger);
        }
        let seen = Seen::default();
        seen.hears(b"22").unwrap();
        let error = seen.hears(b"0-Welcome").unwrap_err();
        let problem = RemoteProblem::of(&error);
        assert_eq!(problem, Some(RemoteProblem::NotThatService));
    }
}
