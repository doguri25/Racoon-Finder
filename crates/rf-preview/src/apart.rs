//! What nobody vouches for is read by a program of its own.
//!
//! A PDF file, a drawing and a font are programs themselves, and a kilobyte of one can ask for any
//! amount of memory and time: no look beforehand finds every way to do so. So the app starts itself
//! once more ([`begin`]) for each such file, and the two talk over pipes. That program ends when it
//! takes more memory than it may, and the app ends it when it takes too long ([`Bounds`]) or is no
//! longer wanted; what was asked is refused then.
//!
//! In a program that never called [`begin`], as those of tests, a thread takes its place: nothing
//! bounds that one but the time that is waited for it.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rf_platform::bounded;
use rf_vfs::CancelToken;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::font::Wish;
use crate::{Limits, drawing, font, pdf};

/// What the program is started with to read a file, followed by its version.
const OPTION: &str = "--read-file";
/// What follows the option that a program is started with: it does nothing for another version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What it ends with when it is another version than the one that started it.
pub const NOT_ME: u8 = 72;
/// The stack of the thread that reads: what is inside something else, a thousand deep, goes one call
/// deeper each. Only what is used of it takes memory.
pub const STACK: usize = 256 * 1024 * 1024;
/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How much longer than it may take the program lets itself live: the app that would end it may be
/// gone.
const ALONE: Duration = Duration::from_secs(5);
/// The longest message, and the most bytes that come with one.
const LONGEST_MESSAGE: u32 = 512 * 1024 * 1024;
const MOST_BYTES: u64 = 1024 * 1024 * 1024;

/// The program that reads, once it is known.
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// What reading a file may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    /// How long opening it may take, and each thing that is asked.
    pub latest: Duration,
    /// How many bytes of memory, beside the file itself.
    pub memory: u64,
}

/// Does what the program was started for, when `args` say that it is to read a file: it ends with
/// what this gives. Otherwise files are read by another run of it from now on.
///
/// Call it first of all: the program that reads touches nothing of the app's.
pub fn begin(args: &[OsString]) -> Option<ExitCode> {
    if args.first().is_some_and(|first| first == OPTION) {
        if args.get(1).is_none_or(|version| version != VERSION) {
            return Some(ExitCode::from(NOT_ME));
        }
        let run = || serve(io::stdin().lock(), io::stdout().lock(), true);
        let reads = thread::Builder::new().stack_size(STACK).spawn(run);
        let read = reads.ok().and_then(|thread| thread.join().ok());
        return Some(match read {
            Some(Ok(())) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        });
    }
    // The one that runs, even when an update has put another in its place.
    let own = if cfg!(target_os = "linux") {
        Ok(PathBuf::from("/proc/self/exe"))
    } else {
        std::env::current_exe()
    };
    if let Ok(own) = own {
        read_with(own);
    }
    None
}

/// Has files read by `program`, which calls [`begin`].
pub fn read_with(program: PathBuf) {
    let _ = PROGRAM.set(program);
}

/// The program that reads files, shows documents ([`document`](crate::document)), and does whatever else
/// is not to be done in the app; `None` when none is known.
pub fn program() -> Option<&'static Path> {
    PROGRAM.get().map(PathBuf::as_path)
}

/// `program` started with `option`, talked to over pipes.
pub fn command(program: &Path, option: &str) -> Command {
    let mut command = Command::new(program);
    command
        .args([option, VERSION])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// `CREATE_NO_WINDOW`: a build with a console opens none for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// What the program is to do with the file it is given.
#[derive(Serialize, Deserialize)]
pub(crate) enum Work {
    /// To answer what is asked of a PDF file, which its password may open.
    Pdf(Option<String>),
    /// To draw one, with a long side between these two.
    Drawing(Limits, (u32, u32)),
    Font(Wish),
}

/// What the program is told first; the bytes of the file come with it.
#[derive(Serialize, Deserialize)]
struct Hello {
    work: Work,
    bounds: Bounds,
}

/// Writes `message`, with `bytes`.
///
/// # Errors
///
/// When nobody is at the other end.
pub fn send(to: &mut impl Write, message: &impl Serialize, bytes: &[u8]) -> io::Result<()> {
    let message = postcard::to_stdvec(message).map_err(io::Error::other)?;
    let length = u32::try_from(message.len()).map_err(io::Error::other)?;
    let more = u64::try_from(bytes.len()).map_err(io::Error::other)?;
    to.write_all(&length.to_le_bytes())?;
    to.write_all(&more.to_le_bytes())?;
    to.write_all(&message)?;
    to.write_all(bytes)?;
    to.flush()
}

/// Reads what [`send`] wrote.
///
/// # Errors
///
/// When nothing more comes, or something else.
pub fn hear<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<(T, Vec<u8>)> {
    hear_at_most(from, MOST_BYTES)
}

/// The same, with no more than `most` bytes: more are an error, and are not read.
pub(crate) fn hear_at_most<T: DeserializeOwned>(
    from: &mut impl Read,
    most: u64,
) -> io::Result<(T, Vec<u8>)> {
    let (mut length, mut more) = ([0; 4], [0; 8]);
    from.read_exact(&mut length)?;
    from.read_exact(&mut more)?;
    let (length, more) = (u32::from_le_bytes(length), u64::from_le_bytes(more));
    if length > LONGEST_MESSAGE || more > most {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut all = |length: u64| {
        let mut bytes = Vec::new();
        let size = usize::try_from(length).map_err(io::Error::other)?;
        bytes.try_reserve_exact(size)?;
        from.by_ref().take(length).read_to_end(&mut bytes)?;
        if bytes.len() < size {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(bytes)
    };
    let message = all(u64::from(length))?;
    let bytes = all(more)?;
    let message = postcard::from_bytes(&message).map_err(io::Error::other)?;
    Ok((message, bytes))
}

/// Reads one file for the one at the other end. `alone` says that this is all the program does: it
/// is bounded then.
fn serve(mut from: impl Read, to: impl Write, alone: bool) -> io::Result<()> {
    let (hello, bytes): (Hello, Vec<u8>) = hear(&mut from)?;
    if alone {
        bounded::bind(hello.bounds.memory);
    }
    let watch = Watch::new(alone.then_some(hello.bounds.latest + ALONE));
    let mut desk = Desk { from, to, watch };
    match hello.work {
        Work::Pdf(password) => pdf::serve(&mut desk, bytes, password),
        Work::Drawing(limits, sides) => desk.answer(|| drawing::serve(&bytes, limits, sides)),
        Work::Font(wish) => desk.answer(|| font::serve(&bytes, &wish)),
    }
}

/// Where the program that reads is asked, and answers.
pub(crate) struct Desk<R, W> {
    from: R,
    to: W,
    watch: Watch,
}

impl<R: Read, W: Write> Desk<R, W> {
    /// What `make` makes, within the time it may take.
    pub fn within<T>(&self, make: impl FnOnce() -> T) -> T {
        self.watch.over(make)
    }

    /// Answers with what `make` makes, and the bytes that come with it.
    pub fn answer<A: Serialize>(&mut self, make: impl FnOnce() -> (A, Vec<u8>)) -> io::Result<()> {
        let (answer, bytes) = self.watch.over(make);
        send(&mut self.to, &answer, &bytes)
    }

    /// What is asked next; `None` when nobody is there any more.
    pub fn asked<Q: DeserializeOwned>(&mut self) -> Option<Q> {
        hear(&mut self.from).ok().map(|(asked, _)| asked)
    }
}

/// Ends the program when one thing takes too long.
struct Watch(Option<Sender<()>>);

impl Watch {
    fn new(latest: Option<Duration>) -> Watch {
        Watch(latest.and_then(|latest| {
            let (tell, told) = mpsc::channel();
            // Told when something begins, and when it is done.
            let watch = move || {
                while told.recv().is_ok() {
                    if told.recv_timeout(latest) == Err(RecvTimeoutError::Timeout) {
                        bounded::end(1);
                    }
                }
            };
            thread::Builder::new().spawn(watch).ok()?;
            Some(tell)
        }))
    }

    fn over<T>(&self, make: impl FnOnce() -> T) -> T {
        let tell = || self.0.as_ref().map(|tell| tell.send(()));
        tell();
        let made = make();
        tell();
        made
    }
}

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gone {
    /// The [`CancelToken`] stopped it.
    Stopped,
    Late,
    /// The program ended: what it was asked takes too much.
    Ended,
    /// There is no program.
    Missing,
}

/// What the program makes of the file in `bytes`, where one answer is all of it, and the bytes that
/// come with that.
pub(crate) fn once<A: DeserializeOwned + Send + 'static>(
    work: Work,
    bytes: Vec<u8>,
    bounds: Bounds,
    cancel: &CancelToken,
) -> Result<(A, Vec<u8>), Gone> {
    let running = Running::<(), A>::start(work, Arc::new(bytes), bounds);
    let mut running = running.map_err(|_| Gone::Missing)?;
    running.answer(bounds.latest, cancel)
}

/// The program that has a file, or the thread that takes its place, and the thread that talks to it:
/// it is asked `Q` and answers `A`, with bytes. Both end when this goes.
pub(crate) struct Running<Q, A> {
    asked: Sender<Q>,
    answers: Receiver<(A, Vec<u8>)>,
    child: Option<Child>,
}

impl<Q, A> Running<Q, A>
where
    Q: Serialize + Send + 'static,
    A: DeserializeOwned + Send + 'static,
{
    pub fn start(work: Work, bytes: Arc<Vec<u8>>, bounds: Bounds) -> io::Result<Running<Q, A>> {
        let hello = Hello { work, bounds };
        let (asked, hears) = mpsc::channel();
        let (tell, answers) = mpsc::channel();
        let named = || thread::Builder::new().name("reading".to_owned());
        let Some(program) = program() else {
            let (from, mut told) = io::pipe()?;
            let (mut heard, to) = io::pipe()?;
            named()
                .stack_size(STACK)
                .spawn(move || serve(from, to, false))?;
            named().spawn(move || talk(&hello, bytes, &mut told, &mut heard, &hears, &tell))?;
            return Ok(Running {
                asked,
                answers,
                child: None,
            });
        };
        let mut child = command(program, OPTION).spawn()?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        // Ends the program when what follows fails.
        let running = Running {
            asked,
            answers,
            child: Some(child),
        };
        let (mut told, mut heard) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        named().spawn(move || talk(&hello, bytes, &mut told, &mut heard, &hears, &tell))?;
        Ok(running)
    }
}

impl<Q, A> Running<Q, A> {
    pub fn ask(
        &mut self,
        what: Q,
        latest: Duration,
        cancel: &CancelToken,
    ) -> Result<(A, Vec<u8>), Gone> {
        // When the thread is gone the wait says why.
        let _ = self.asked.send(what);
        self.answer(latest, cancel)
    }

    /// The next answer. When there is none, this is to be dropped.
    pub fn answer(&mut self, latest: Duration, cancel: &CancelToken) -> Result<(A, Vec<u8>), Gone> {
        let begun = Instant::now();
        loop {
            match self.answers.recv_timeout(LOOK) {
                Ok(answer) => return Ok(answer),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if cancel.is_cancelled() => {
                    return Err(Gone::Stopped);
                }
                Err(RecvTimeoutError::Timeout) if begun.elapsed() > latest => {
                    return Err(Gone::Late);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        let Some(child) = &mut self.child else {
            return Err(Gone::Ended);
        };
        // Its end of the pipe is closed: it has ended, or is about to.
        let _ = child.kill();
        let code = child.wait().ok().and_then(|status| status.code());
        Err(if code == Some(i32::from(NOT_ME)) {
            Gone::Missing
        } else {
            Gone::Ended
        })
    }
}

impl<Q, A> Drop for Running<Q, A> {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            // It may have ended already.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Has the one at the other end open the file, and passes on what it is asked and what it answers.
fn talk<Q: Serialize, A: DeserializeOwned>(
    hello: &Hello,
    bytes: Arc<Vec<u8>>,
    to: &mut impl Write,
    from: &mut impl Read,
    asked: &Receiver<Q>,
    tell: &Sender<(A, Vec<u8>)>,
) -> io::Result<()> {
    send(to, hello, &bytes)?;
    drop(bytes);
    loop {
        if tell.send(hear(from)?).is_err() {
            return Ok(());
        }
        let Ok(what) = asked.recv() else {
            return Ok(());
        };
        send(to, &what, &[])?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sent_is_heard() {
        type Answer = Result<(u32, u32), Gone2>;
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Gone2;
        let mut pipe = Vec::new();
        send(&mut pipe, &Answer::Ok((2, 1)), &[1, 2, 3, 4, 5, 6, 7, 8]).expect("sent");
        send(&mut pipe, &Answer::Err(Gone2), &[]).expect("sent");
        let mut from = &pipe[..];
        let (page, pixels): (Answer, Vec<u8>) = hear(&mut from).expect("heard");
        assert_eq!(page, Ok((2, 1)));
        assert_eq!(pixels, [1, 2, 3, 4, 5, 6, 7, 8]);
        let (words, _): (Answer, Vec<u8>) = hear(&mut from).expect("heard");
        assert_eq!(words, Err(Gone2));
        assert!(hear::<Answer>(&mut from).is_err());

        // Cut off, and with a length nobody sends.
        assert!(hear::<Answer>(&mut &pipe[..15]).is_err());
        assert!(hear::<Answer>(&mut &[u8::MAX; 64][..]).is_err());
    }

    #[test]
    fn only_the_option_and_the_version_make_it_read() {
        let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        let not_me = Some(ExitCode::from(NOT_ME));
        assert_eq!(begin(&args(&[OPTION])), not_me);
        assert_eq!(begin(&args(&[OPTION, "0.0.1"])), not_me);
    }
}
