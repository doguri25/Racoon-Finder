//! The task in a program of its own.
//!
//! What is converted nobody vouches for, and the libraries that read it are large: one of them may take
//! all the memory there is, never come back, or end the program it is in. So the app starts itself once
//! more ([`begin`]) for each task, and tells it over a pipe what to do: neither the names of the files
//! nor a password stand among the arguments, which other programs see. It tells back how far it is and
//! what came of each source, and ends when the pipe closes, whatever became of the app.
//!
//! The app ends it when the task is cancelled, and when nothing was heard of it for a long time. When it
//! ended by itself the file at work took too much ([`NotMade::TooMuch`]), and another run of it goes on
//! with the next one.
//!
//! In a program that never called `begin`, as those of tests, a thread takes its place.

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitCode};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rf_platform::bounded;
use rf_preview::apart;
use rf_vfs::CancelToken;
use serde::{Deserialize, Serialize};

use crate::work::{self, Came, Task};
use crate::{Kind, NotMade, Order, Password, Progress, Results, What, text};

/// What the program is started with to convert files, followed by its version.
const OPTION: &str = "--convert-files";
/// The memory it may take: a large photo and what is made of it, or a long document.
const MEMORY: u64 = 2560 * 1024 * 1024;
/// How long it may be silent: longer than the slowest step takes.
pub(crate) const LATEST: Duration = Duration::from_secs(180);
/// The same while it draws a document, which is one step however many pages there are.
const LATEST_OF_DOCUMENTS: Duration = Duration::from_mins(20);
/// How often the app looks whether the task is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How often it tells how far it is.
const OFTEN: Duration = Duration::from_millis(50);
/// How long the program has to end what it began, as an `FFmpeg`, once the pipe is closed, and how long the
/// app waits for that.
const GRACE: Duration = Duration::from_secs(1);
const PATIENCE: Duration = Duration::from_secs(2);

/// What the program is told. Passwords are in it, so nothing shows it.
#[derive(Serialize, Deserialize)]
struct Told {
    what: What,
    /// The names as the system has them, which may be no text.
    sources: Vec<OsString>,
    together: bool,
    passwords: Vec<String>,
    into: OsString,
    /// The first of the works that is still to be done.
    first: usize,
}

/// What it tells.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Said {
    At(Progress),
    /// What came of the sources of this work.
    Came(usize, Came),
}

/// Does what the program was started for, when `args` say that it is to convert files, or to read what is
/// written in documents ([`TextReader`](crate::TextReader)): it ends with what this gives.
///
/// Call it right after [`rf_preview::apart::begin`], which has the drawings among the files read by yet
/// another program.
pub fn begin(args: &[OsString]) -> Option<ExitCode> {
    let first = args.first()?;
    let (memory, serve): (u64, fn() -> io::Result<()>) = if first == OPTION {
        (MEMORY, serve)
    } else if first == text::OPTION {
        (text::MEMORY, text::serve)
    } else {
        return None;
    };
    if args.get(1).is_none_or(|version| version != apart::VERSION) {
        return Some(ExitCode::from(apart::NOT_ME));
    }
    bounded::bind(memory);
    let works = thread::Builder::new().stack_size(apart::STACK).spawn(serve);
    let worked = works.ok().and_then(|thread| thread.join().ok());
    Some(match worked {
        Some(Ok(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}

/// Does what is told over the pipe, and tells what comes of it.
fn serve() -> io::Result<()> {
    let (told, _): (Told, _) = apart::hear(&mut io::stdin().lock())?;
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    thread::Builder::new().spawn(move || {
        // Nothing more is said to it: the pipe only closes, when this is not wanted any more or nobody
        // is there.
        let _ = io::stdin().lock().read_to_end(&mut Vec::new());
        stop.cancel();
        thread::sleep(GRACE);
        bounded::end(1);
    })?;
    let sources: Vec<PathBuf> = told.sources.into_iter().map(PathBuf::from).collect();
    let passwords: Vec<Password> = told.passwords.into_iter().map(Password::new).collect();
    let order = Order {
        what: &told.what,
        sources: &sources,
        together: told.together,
        passwords: &passwords,
    };
    let task = Task::new(&order, Path::new(&told.into));
    let mut to = io::stdout().lock();
    say_all(task, told.first, &cancel, &mut |said| {
        apart::send(&mut to, said, &[])
    })
}

/// Does the works of `task` from the `first` on, and says how far it is and what came of them. The first
/// time that nobody hears it stops.
fn say_all(
    task: Task<'_>,
    first: usize,
    cancel: &CancelToken,
    say: &mut dyn FnMut(&Said) -> io::Result<()>,
) -> io::Result<()> {
    let say = RefCell::new(say);
    let heard = RefCell::new(Ok(()));
    let say = |said: &Said| {
        let mut heard = heard.borrow_mut();
        if heard.is_ok() {
            *heard = (*say.borrow_mut())(said);
            if heard.is_err() {
                cancel.cancel();
            }
        }
    };
    let mut last: Option<(usize, Instant)> = None;
    let mut tell = |progress: Progress| {
        let is_new =
            last.is_none_or(|(source, when)| source != progress.source || when.elapsed() >= OFTEN);
        if is_new {
            last = Some((progress.source, Instant::now()));
            say(&Said::At(progress));
        }
    };
    let mut done = |work: usize, came: Came| say(&Said::Came(work, came));
    work::each(task, first, &mut tell, &mut done, cancel);
    heard.into_inner()
}

/// See [`convert`](crate::convert).
pub(crate) fn all(task: Task<'_>, tell: &mut dyn FnMut(Progress), cancel: &CancelToken) -> Results {
    match apart::program() {
        Some(program) => by_a_program(program, task, silence(&task.order), tell, cancel),
        None => by_a_thread(task, tell, cancel),
    }
}

/// How long the program may be silent that does `order`.
fn silence(order: &Order<'_>) -> Duration {
    let is_document = |source: &PathBuf| {
        let kind = work::kind_of(source);
        kind.is_some_and(|kind| {
            matches!(kind, Kind::Hwp | Kind::Hwpx | Kind::Office | Kind::Workbook)
        })
    };
    if order.sources.iter().any(is_document) {
        LATEST_OF_DOCUMENTS
    } else {
        LATEST
    }
}

/// The task in a thread, which has the stack that the program would have.
fn by_a_thread(task: Task<'_>, tell: &mut dyn FnMut(Progress), cancel: &CancelToken) -> Results {
    let (tells, told) = mpsc::channel();
    let nothing = |why: NotMade| vec![Err(why); task.order.sources.len()];
    thread::scope(|scope| {
        let work = move || {
            let mut tell = |progress: Progress| {
                let _ = tells.send(progress);
            };
            work::all(task, &mut tell, cancel)
        };
        let thread = thread::Builder::new().stack_size(apart::STACK);
        match thread.spawn_scoped(scope, work) {
            Ok(thread) => {
                told.into_iter().for_each(tell);
                thread.join().unwrap_or_else(|_| nothing(NotMade::Broken))
            }
            Err(error) => nothing(error.into()),
        }
    })
}

/// How a run of the program ended.
#[derive(Debug, PartialEq)]
enum Ended {
    /// It did all it was told.
    Done,
    Cancelled,
    /// By itself, or since it was silent for too long.
    Spent,
    /// It never began, for this reason.
    Never(NotMade),
}

/// The task in runs of `program`, which is silent for `latest` at most.
fn by_a_program(
    program: &Path,
    task: Task<'_>,
    latest: Duration,
    tell: &mut dyn FnMut(Progress),
    cancel: &CancelToken,
) -> Results {
    let count = task.order.sources.len();
    let mut results: Results = vec![Err(NotMade::Cancelled); count];
    let works = task.works();
    let mut first = 0;
    while first < works.len() && !cancel.is_cancelled() {
        // The source at work.
        let mut now = works[first][0];
        let ended = run(
            program,
            task,
            first,
            latest,
            cancel,
            &mut |said| match said {
                Said::At(progress) if progress.source < count => {
                    now = progress.source;
                    tell(progress);
                }
                Said::Came(work, came) if work == first && first < works.len() => {
                    let is_sound = came.len() == works[work].len() && task.is_sound(work, &came);
                    let came = if is_sound {
                        came
                    } else {
                        task.clear(work);
                        work::failed(works[work].len(), 0, NotMade::Broken)
                    };
                    work::put(&mut results, &works[work], came);
                    first += 1;
                }
                // Nothing that this version says.
                _ => {}
            },
        );
        let Some(work) = works.get(first) else {
            break;
        };
        task.clear(first);
        match ended {
            Ended::Cancelled => break,
            Ended::Never(why) => {
                for work in &works[first..] {
                    let came = vec![Err(why.clone()); work.len()];
                    work::put(&mut results, work, came);
                }
                break;
            }
            Ended::Done | Ended::Spent => {
                let at = work.iter().position(|source| *source == now);
                let came = work::failed(work.len(), at.unwrap_or(0), NotMade::TooMuch);
                work::put(&mut results, work, came);
                first += 1;
            }
        }
    }
    results
}

/// A folder for what the program only needs for a while, as the fonts of a document: the one of the
/// system would keep it when the program is ended. It goes when this does.
struct Aside(PathBuf);

impl Aside {
    fn new(into: &Path) -> io::Result<Aside> {
        let aside = into.join("aside");
        match fs::create_dir(&aside) {
            // Of a run before, which could not be taken away.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => made?,
        }
        Ok(Aside(aside))
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The program at work. It ends when this goes.
struct Running {
    child: Child,
    /// Goes after the program has ended.
    _aside: Aside,
    /// While this is there the pipe to the program stays open.
    held: Option<Sender<()>>,
    said: Receiver<Said>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    fn start(program: &Path, told: Told) -> io::Result<Running> {
        let aside = Aside::new(Path::new(&told.into))?;
        let mut command = apart::command(program, OPTION);
        for name in ["TMPDIR", "TMP", "TEMP"] {
            command.env(name, &aside.0);
        }
        let mut child = command.spawn()?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        let (held, holds) = mpsc::channel::<()>();
        let (says, said) = mpsc::channel();
        // Ends the program when what follows fails.
        let running = Running {
            child,
            _aside: aside,
            held: Some(held),
            said,
        };
        let (mut to, mut from) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        let named = || thread::Builder::new().name("converting".to_owned());
        named().spawn(move || {
            // When it does not get there the program ends, or is ended.
            let _ = apart::send(&mut to, &told, &[]);
            drop(told);
            let _ = holds.recv();
        })?;
        named().spawn(move || {
            while let Ok((said, _)) = apart::hear(&mut from) {
                if says.send(said).is_err() {
                    break;
                }
            }
        })?;
        Ok(running)
    }

    /// Lets the program end what it began, and ends it when that takes too long.
    fn stop(&mut self) {
        self.held = None;
        let begun = Instant::now();
        while begun.elapsed() < PATIENCE && matches!(self.child.try_wait(), Ok(None)) {
            thread::sleep(LOOK);
        }
        let _ = self.child.kill();
    }
}

/// Runs `program` for the works of `task` from the `first` on, and gives what it says to `hear`.
fn run(
    program: &Path,
    task: Task<'_>,
    first: usize,
    latest: Duration,
    cancel: &CancelToken,
    hear: &mut dyn FnMut(Said),
) -> Ended {
    let order = task.order;
    let text = |password: &Password| password.text().to_owned();
    let told = Told {
        what: order.what.clone(),
        sources: order.sources.iter().map(OsString::from).collect(),
        together: order.together,
        passwords: order.passwords.iter().map(text).collect(),
        into: task.into.into(),
        first,
    };
    let mut running = match Running::start(program, told) {
        Ok(running) => running,
        Err(error) => return Ended::Never(error.into()),
    };
    let mut heard: Option<Instant> = None;
    let begun = Instant::now();
    loop {
        if cancel.is_cancelled() {
            running.stop();
            // What was whole before it ended is.
            while let Ok(said) = running.said.recv_timeout(GRACE) {
                hear(said);
            }
            return Ended::Cancelled;
        }
        match running.said.recv_timeout(LOOK) {
            Ok(said) => {
                heard = Some(Instant::now());
                hear(said);
            }
            Err(RecvTimeoutError::Timeout) if heard.unwrap_or(begun).elapsed() > latest => {
                return Ended::Spent;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // Its end of the pipe is closed: it has ended, or is about to.
    let begun = Instant::now();
    let status = loop {
        match running.child.try_wait() {
            Ok(None) if begun.elapsed() < PATIENCE => thread::sleep(LOOK),
            Ok(status) => break status,
            Err(_) => break None,
        }
    };
    match status {
        // Another version, or no program at all: the next run of it would do no better.
        Some(status) if heard.is_none() => {
            let is_another = status.code() == Some(i32::from(apart::NOT_ME));
            let why = if is_another {
                io::ErrorKind::NotFound.into()
            } else {
                io::Error::other(status.to_string())
            };
            Ended::Never(why.into())
        }
        Some(status) if status.success() => Ended::Done,
        _ => Ended::Spent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_option_and_the_version_make_it_convert() {
        let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        let not_me = Some(ExitCode::from(apart::NOT_ME));
        assert_eq!(begin(&args(&[])), None);
        assert_eq!(begin(&args(&["--read-file", apart::VERSION])), None);
        assert_eq!(begin(&args(&[OPTION])), not_me);
        assert_eq!(begin(&args(&[OPTION, "0.0.1"])), not_me);
    }

    #[test]
    fn a_document_has_longer_to_say_something() {
        let silence = |what: &What, source: &str| {
            silence(&Order {
                what,
                sources: &["a.png".into(), source.into()],
                together: false,
                passwords: &[],
            })
        };
        for source in ["a.hwp", "a.docx", "a.xlsx"] {
            assert!(silence(&What::Pdf, source) > LATEST, "{source}");
        }
        assert_eq!(silence(&What::Pdf, "a.pdf"), LATEST);
    }

    #[cfg(unix)]
    mod with_programs {
        use std::os::unix::ffi::OsStringExt as _;
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::Command;

        use super::*;
        use crate::Made;

        /// A folder with a program that is `script`, and what it finds there.
        struct Desk {
            folder: tempfile::TempDir,
            sources: Vec<PathBuf>,
        }

        impl Desk {
            /// The program has the files `0`, `1` … beside it, each with what `says` says from that work
            /// on, and is started with the number of the run in `$run`.
            fn new(script: &str, says: &[&[Said]]) -> Desk {
                let folder = tempfile::tempdir().expect("a folder");
                let place = folder.path().display();
                for (at, says) in says.iter().enumerate() {
                    let mut bytes = Vec::new();
                    for said in *says {
                        apart::send(&mut bytes, said, &[]).expect("written");
                    }
                    fs::write(folder.path().join(at.to_string()), bytes).expect("a file");
                }
                let whole = format!(
                    "#!/bin/sh\n[ \"$1\" = try ] && exit 0\ncd '{place}'\n\
                     echo >> runs\nrun=$(($(wc -l < runs) - 1))\n{script}\n"
                );
                fs::create_dir(folder.path().join("made")).expect("a folder");
                let program = folder.path().join("program");
                fs::write(&program, whole).expect("a file");
                fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("set");
                // While another test starts a program, that one may still hold this file as we wrote it.
                while Command::new(&program).arg("try").status().is_err() {
                    thread::sleep(Duration::from_millis(5));
                }
                Desk {
                    folder,
                    sources: Vec::new(),
                }
            }

            fn made_in(&self) -> PathBuf {
                self.folder.path().join("made")
            }

            fn run(&mut self, what: &What, count: usize, latest: Duration) -> Results {
                self.sources = (0..count).map(|at| format!("{at}.png").into()).collect();
                let order = Order {
                    what,
                    sources: &self.sources,
                    together: *what == What::Pdf,
                    passwords: &[],
                };
                let into = self.made_in();
                let task = Task::new(&order, &into);
                let program = self.folder.path().join("program");
                let cancel = CancelToken::new();
                by_a_program(&program, task, latest, &mut |_| {}, &cancel)
            }

            fn made(&self, source: usize) -> Made {
                let path = self.made_in().join(format!("{source}/a.png"));
                Made {
                    source,
                    ..Made::new(path, "a.png".into())
                }
            }

            fn runs(&self) -> usize {
                let runs = fs::read(self.folder.path().join("runs"));
                runs.expect("it ran").len()
            }
        }

        const LONG: Duration = Duration::from_secs(60);

        fn at(source: usize) -> Said {
            Said::At(Progress { source, done: 0.0 })
        }

        #[test]
        fn one_that_ends_by_itself_goes_on_with_the_next() {
            let what = What::Text;
            let broken = |work| Said::Came(work, vec![Err(NotMade::Broken)]);
            let says: [&[Said]; 2] = [&[at(0), broken(0), at(1)], &[at(2), broken(2)]];
            let mut desk = Desk::new("cat $run; [ $run = 1 ] || exit 71", &says);
            assert_eq!(
                desk.run(&what, 3, LONG),
                [
                    Err(NotMade::Broken),
                    Err(NotMade::TooMuch),
                    Err(NotMade::Broken)
                ]
            );
            assert_eq!(desk.runs(), 2);
        }

        #[test]
        fn what_it_leaves_about_is_gone_with_it() {
            let mut desk = Desk::new(
                "echo \"$TMPDIR\" > where; echo x > \"$TMPDIR/x\"; cat $run; exit 71",
                &[&[at(0)]],
            );
            assert_eq!(desk.run(&What::Text, 1, LONG), [Err(NotMade::TooMuch)]);
            let place = fs::read_to_string(desk.folder.path().join("where")).expect("it ran");
            assert!(Path::new(place.trim()).starts_with(desk.made_in()));
            let left = fs::read_dir(desk.made_in()).expect("a folder").count();
            assert_eq!(left, 0);
        }

        #[test]
        fn the_one_at_work_is_to_blame_among_several() {
            let mut desk = Desk::new("cat $run; exit 71", &[&[at(0), at(1)]]);
            assert_eq!(
                desk.run(&What::Pdf, 3, LONG),
                [Ok(Vec::new()), Err(NotMade::TooMuch), Ok(Vec::new())]
            );
            assert_eq!(desk.runs(), 1);
        }

        #[test]
        fn one_that_is_silent_is_ended() {
            let mut desk = Desk::new("cat $run; exec sleep 100", &[&[at(0)]]);
            let begun = Instant::now();
            let results = desk.run(&What::Text, 1, Duration::from_millis(300));
            assert_eq!(results, [Err(NotMade::TooMuch)]);
            assert!(begun.elapsed() < Duration::from_secs(20));
        }

        #[test]
        fn one_that_never_begins_is_started_once() {
            for script in ["exit 1", "exit 72", "kill -9 $$"] {
                let mut desk = Desk::new(script, &[]);
                let results = desk.run(&What::Text, 5, LONG);
                assert!(
                    results
                        .iter()
                        .all(|result| matches!(result, Err(NotMade::Io { .. }))),
                    "{results:?}"
                );
                assert_eq!(desk.runs(), 1);
            }
            let folder = tempfile::tempdir().expect("a folder");
            let nowhere = folder.path().join("nowhere");
            for into in [folder.path(), &nowhere] {
                let order = Order {
                    what: &What::Text,
                    sources: &["a.pdf".into()],
                    together: false,
                    passwords: &[],
                };
                let task = Task::new(&order, into);
                let program = nowhere.join("program");
                let cancel = CancelToken::new();
                let results = by_a_program(&program, task, LONG, &mut |_| {}, &cancel);
                assert!(matches!(results[..], [Err(NotMade::Io { .. })]));
            }
            assert_eq!(fs::read_dir(folder.path()).expect("a folder").count(), 0);
        }

        #[test]
        fn what_it_could_not_have_made_is_not_taken() {
            let elsewhere = Made::new("/etc/passwd".into(), "a".into());
            let says: [&[Said]; 1] = [&[at(0), at(9), Said::Came(0, vec![Ok(vec![elsewhere])])]];
            let mut desk = Desk::new("cat $run", &says);
            let results = desk.run(&What::Text, 1, LONG);
            assert_eq!(results, [Err(NotMade::Broken)]);

            let mut desk = Desk::new("cat $run", &[&[at(0)]]);
            let sound = desk.made(0);
            let mut bytes = Vec::new();
            let said = Said::Came(0, vec![Ok(vec![sound.clone()])]);
            apart::send(&mut bytes, &said, &[]).expect("written");
            fs::write(desk.folder.path().join("0"), bytes).expect("a file");
            assert_eq!(desk.run(&What::Text, 1, LONG), [Ok(vec![sound])]);
        }

        #[test]
        fn a_cancel_closes_the_pipe_and_then_ends_it() {
            for script in [
                // Ends when its pipe closes, after it said what it had.
                "cat $run; cat > told; cat 1",
                "cat $run; exec sleep 100",
            ] {
                let desk = Desk::new(script, &[&[at(0)], &[]]);
                let sources = [PathBuf::from("a.pdf"), PathBuf::from("b.pdf")];
                let order = Order {
                    what: &What::Text,
                    sources: &sources,
                    together: false,
                    passwords: &[],
                };
                let into = desk.made_in();
                let task = Task::new(&order, &into);
                let cancel = CancelToken::new();
                let stop = cancel.clone();
                let tell = &mut |_: Progress| stop.cancel();
                let program = desk.folder.path().join("program");
                let begun = Instant::now();
                let results = by_a_program(&program, task, LONG, tell, &cancel);
                assert_eq!(results, vec![Err(NotMade::Cancelled); 2]);
                assert!(begun.elapsed() < Duration::from_secs(30));
                assert_eq!(desk.runs(), 1);
            }
        }

        #[test]
        fn a_name_that_is_no_text_goes_over_the_pipe() {
            let odd = OsString::from_vec(vec![b'a', 0xff, b'b']);
            let made = Made::new(PathBuf::from("/").join(&odd), odd);
            let mut pipe = Vec::new();
            let said = Said::Came(1, vec![Ok(vec![made])]);
            apart::send(&mut pipe, &said, &[]).expect("written");
            let (heard, _): (Said, _) = apart::hear(&mut &pipe[..]).expect("read");
            assert_eq!(heard, said);
        }
    }
}
