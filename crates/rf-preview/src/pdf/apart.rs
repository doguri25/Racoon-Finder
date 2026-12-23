//! PDF files are read by a program of their own.
//!
//! Such a file is a program itself, and a kilobyte of it can ask for any amount of memory and time:
//! no look beforehand finds every way to do so. So the app starts itself once more ([`begin`]) for
//! each file it reads, and the two talk over pipes. That program ends when it takes more memory
//! than it may, and the app ends it when it takes too long ([`Bounds`]) or is no longer wanted; what
//! was asked is refused then, and another one goes on with the rest ([`Reader`]).
//!
//! In a program that never called [`begin`], as those of tests, a thread takes its place: nothing
//! bounds that one but the time that is waited for it.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use rf_platform::bounded;
use rf_vfs::CancelToken;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{Heading, LONGEST, NoPage, NoPdf, PageSize, PageWords, Part, Password, STACK, read};
use crate::Pixels;

/// What the program is started with to read a file, followed by its version.
const OPTION: &str = "--read-pdf";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What it ends with when it is another version than the one that started it.
const NOT_ME: u8 = 72;
/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How much longer than it may take the program lets itself live: the app that would end it may be
/// gone.
const ALONE: Duration = Duration::from_secs(5);
/// The longest message, beside the bytes that come with it.
const LONGEST_MESSAGE: u32 = 512 * 1024 * 1024;

/// The program that reads, once it is known.
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// What reading a file may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// How long opening it may take, and each thing that is asked.
    pub latest: Duration,
    /// How many bytes of memory, beside the file itself.
    pub memory: u64,
}

impl Bounds {
    /// For a file that is read page by page.
    pub const PAGES: Bounds = Bounds {
        latest: Duration::from_secs(15),
        memory: 1536 * 1024 * 1024,
    };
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

/// What the program is told first; the bytes of the file come with it.
#[derive(Serialize, Deserialize)]
struct Hello {
    password: Option<String>,
    latest: Duration,
    memory: u64,
}

/// What it is asked.
#[derive(Clone, Copy, Serialize, Deserialize)]
enum Job {
    Page {
        index: usize,
        scale: f32,
        part: Option<Part>,
    },
    Words(usize),
    Outline,
}

/// What it answers.
#[derive(Serialize, Deserialize)]
enum Answer {
    Opened(Result<Opened, NoPdf>),
    /// How wide and high the picture is; its pixels come with it.
    Page(Result<(u32, u32), NoPage>),
    Words(Result<PageWords, NoPage>),
    Outline(Vec<Heading>),
}

/// What a file tells when it is opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    /// The size of each page: there is one at least.
    pub sizes: Vec<PageSize>,
    /// The title the file gives itself, when it gives one.
    pub title: Option<String>,
}

/// Writes `message`, with `bytes`.
fn send(to: &mut impl Write, message: &impl Serialize, bytes: &[u8]) -> io::Result<()> {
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
fn hear<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<(T, Vec<u8>)> {
    let (mut length, mut more) = ([0; 4], [0; 8]);
    from.read_exact(&mut length)?;
    from.read_exact(&mut more)?;
    let (length, more) = (u32::from_le_bytes(length), u64::from_le_bytes(more));
    if length > LONGEST_MESSAGE || more > LONGEST {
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

/// Reads one file for the one at the other end: until that one goes, or asks no more. `alone` says
/// that this is all the program does: it is bounded then.
fn serve(mut from: impl Read, mut to: impl Write, alone: bool) -> io::Result<()> {
    let (hello, bytes): (Hello, Vec<u8>) = hear(&mut from)?;
    if alone {
        bounded::bind(hello.memory);
    }
    let watch = Watch::new(alone.then_some(hello.latest + ALONE));
    let password = hello.password.map(Password::new);
    let opened = watch.over(|| read(Arc::new(bytes), password.as_ref()));
    let document = match opened {
        Ok(document) => document,
        Err(why) => return send(&mut to, &Answer::Opened(Err(why)), &[]),
    };
    let opened = Opened {
        sizes: document.pages().to_vec(),
        title: document.title(),
    };
    send(&mut to, &Answer::Opened(Ok(opened)), &[])?;
    let mut painter = document.painter();
    // It fails when nobody is there any more.
    while let Ok((job, _)) = hear(&mut from) {
        let mut pixels = Vec::new();
        let answer = watch.over(|| match job {
            Job::Page { index, scale, part } => {
                Answer::Page(painter.page(index, scale, part).map(|page| {
                    pixels = page.rgba;
                    (page.width, page.height)
                }))
            }
            Job::Words(index) => Answer::Words(painter.words(index)),
            Job::Outline => Answer::Outline(document.outline()),
        });
        send(&mut to, &answer, &pixels)?;
    }
    Ok(())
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
enum Gone {
    /// The [`CancelToken`] stopped it.
    Stopped,
    Late,
    /// The program ended: what it was asked takes too much.
    Ended,
    /// There is no program.
    Missing,
}

/// An open PDF file, which another program reads. It ends when this goes.
pub struct Reader {
    bytes: Arc<Vec<u8>>,
    password: Option<Password>,
    bounds: Bounds,
    /// None once it was given up, until something is asked again.
    running: Option<Running>,
    /// The pages that took too much, and from which scale on they do.
    heavy: BTreeMap<usize, f32>,
    /// The pages whose words did.
    unread: BTreeSet<usize>,
}

/// Tells nothing of what is written in the file.
impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

impl Reader {
    /// Opens the file in `bytes`. One that is locked for changes only opens without a password.
    pub fn open(
        bytes: Arc<Vec<u8>>,
        password: Option<Password>,
        bounds: Bounds,
        cancel: &CancelToken,
    ) -> Result<(Reader, Opened), NoPdf> {
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > LONGEST {
            return Err(NoPdf::TooLarge);
        }
        let mut reader = Reader {
            bytes,
            password,
            bounds,
            running: None,
            heavy: BTreeMap::new(),
            unread: BTreeSet::new(),
        };
        let opened = reader.start(cancel)?;
        Ok((reader, opened))
    }

    /// How long what is asked from now on may take.
    pub(super) fn set_latest(&mut self, latest: Duration) {
        self.bounds.latest = latest;
    }

    /// Starts the program, and has it open the file.
    fn start(&mut self, cancel: &CancelToken) -> Result<Opened, NoPdf> {
        let hello = Hello {
            password: self
                .password
                .as_ref()
                .map(|password| password.text().to_owned()),
            latest: self.bounds.latest,
            memory: self.bounds.memory,
        };
        let running = Running::start(hello, Arc::clone(&self.bytes));
        let mut running = running.map_err(|_| NoPdf::NoReader)?;
        match running.answer(self.bounds.latest, cancel) {
            Ok((Answer::Opened(opened), _)) => {
                self.running = Some(running);
                opened
            }
            Ok(_) => Err(NoPdf::Broken),
            Err(Gone::Late | Gone::Ended) => Err(NoPdf::TooLarge),
            Err(Gone::Stopped | Gone::Missing) => Err(NoPdf::NoReader),
        }
    }

    fn does(&mut self, job: Job, cancel: &CancelToken) -> Result<(Answer, Vec<u8>), Gone> {
        if self.running.is_none() && self.start(cancel).is_err() {
            self.running = None;
            return Err(if cancel.is_cancelled() {
                Gone::Stopped
            } else {
                Gone::Missing
            });
        }
        let latest = self.bounds.latest;
        let running = self.running.as_mut().ok_or(Gone::Missing)?;
        let answer = running.ask(job, latest, cancel);
        if answer.is_err() {
            self.running = None;
        }
        answer
    }

    /// The page `index` at `scale` pixels to a point, or the `part` of it, on white. One that took
    /// too much is not tried again as large.
    pub fn page(
        &mut self,
        index: usize,
        scale: f32,
        part: Option<Part>,
        cancel: &CancelToken,
    ) -> Result<Pixels, NoPage> {
        if self.heavy.get(&index).is_some_and(|least| scale >= *least) {
            return Err(NoPage::TooMuch);
        }
        match self.does(Job::Page { index, scale, part }, cancel) {
            Ok((Answer::Page(Ok((width, height))), rgba)) => {
                let all = u64::from(width) * u64::from(height) * 4;
                let whole = u64::try_from(rgba.len()) == Ok(all);
                whole
                    .then_some(Pixels {
                        width,
                        height,
                        rgba,
                    })
                    .ok_or(NoPage::Failed)
            }
            Ok((Answer::Page(Err(why)), _)) => Err(why),
            Ok(_) | Err(Gone::Missing) => Err(NoPage::Failed),
            Err(Gone::Stopped) => Err(NoPage::Stopped),
            Err(gone) => {
                // What takes too long takes about as long when it is small.
                let least = if gone == Gone::Late { 0.0 } else { scale };
                self.heavy.insert(index, least);
                Err(NoPage::TooMuch)
            }
        }
    }

    /// The words of the page `index`, and its links.
    pub fn words(&mut self, index: usize, cancel: &CancelToken) -> Result<PageWords, NoPage> {
        if self.unread.contains(&index) {
            return Err(NoPage::TooMuch);
        }
        match self.does(Job::Words(index), cancel) {
            Ok((Answer::Words(words), _)) => words,
            Ok(_) | Err(Gone::Missing) => Err(NoPage::Failed),
            Err(Gone::Stopped) => Err(NoPage::Stopped),
            Err(Gone::Late | Gone::Ended) => {
                self.unread.insert(index);
                Err(NoPage::TooMuch)
            }
        }
    }

    /// The headings of the file, in their order; none when they take too much.
    pub fn outline(&mut self, cancel: &CancelToken) -> Vec<Heading> {
        match self.does(Job::Outline, cancel) {
            Ok((Answer::Outline(headings), _)) => headings,
            _ => Vec::new(),
        }
    }
}

/// The program that has the file open, or the thread that takes its place, and the thread that
/// talks to it. Both end when this goes.
struct Running {
    jobs: Sender<Job>,
    answers: Receiver<(Answer, Vec<u8>)>,
    child: Option<Child>,
}

impl Running {
    fn start(hello: Hello, bytes: Arc<Vec<u8>>) -> io::Result<Running> {
        let (jobs, asked) = mpsc::channel();
        let (tell, answers) = mpsc::channel();
        let named = || thread::Builder::new().name("pdf".to_owned());
        let Some(program) = PROGRAM.get() else {
            let (from, mut told) = io::pipe()?;
            let (mut heard, to) = io::pipe()?;
            named()
                .stack_size(STACK)
                .spawn(move || serve(from, to, false))?;
            named().spawn(move || talk(&hello, bytes, &mut told, &mut heard, &asked, &tell))?;
            return Ok(Running {
                jobs,
                answers,
                child: None,
            });
        };
        let mut command = Command::new(program);
        command
            .args([OPTION, VERSION])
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
        let mut child = command.spawn()?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        // Ends the program when what follows fails.
        let running = Running {
            jobs,
            answers,
            child: Some(child),
        };
        let (mut told, mut heard) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        named().spawn(move || talk(&hello, bytes, &mut told, &mut heard, &asked, &tell))?;
        Ok(running)
    }

    fn ask(
        &mut self,
        job: Job,
        latest: Duration,
        cancel: &CancelToken,
    ) -> Result<(Answer, Vec<u8>), Gone> {
        // When the thread is gone the wait says why.
        let _ = self.jobs.send(job);
        self.answer(latest, cancel)
    }

    /// The next answer. When there is none, this is to be dropped.
    fn answer(
        &mut self,
        latest: Duration,
        cancel: &CancelToken,
    ) -> Result<(Answer, Vec<u8>), Gone> {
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

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            // It may have ended already.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Has the one at the other end open the file, and passes on what it is asked and what it answers.
fn talk(
    hello: &Hello,
    bytes: Arc<Vec<u8>>,
    to: &mut impl Write,
    from: &mut impl Read,
    asked: &Receiver<Job>,
    tell: &Sender<(Answer, Vec<u8>)>,
) -> io::Result<()> {
    send(to, hello, &bytes)?;
    drop(bytes);
    loop {
        if tell.send(hear(from)?).is_err() {
            return Ok(());
        }
        let Ok(job) = asked.recv() else {
            return Ok(());
        };
        send(to, &job, &[])?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sent_is_heard() {
        let mut pipe = Vec::new();
        let answer = Answer::Page(Ok((2, 1)));
        send(&mut pipe, &answer, &[1, 2, 3, 4, 5, 6, 7, 8]).expect("sent");
        send(&mut pipe, &Answer::Words(Err(NoPage::Failed)), &[]).expect("sent");
        let mut from = &pipe[..];
        let (page, pixels): (Answer, Vec<u8>) = hear(&mut from).expect("heard");
        assert!(matches!(page, Answer::Page(Ok((2, 1)))));
        assert_eq!(pixels, [1, 2, 3, 4, 5, 6, 7, 8]);
        let (words, _): (Answer, Vec<u8>) = hear(&mut from).expect("heard");
        assert!(matches!(words, Answer::Words(Err(NoPage::Failed))));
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
