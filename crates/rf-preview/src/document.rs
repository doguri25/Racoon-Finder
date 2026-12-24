//! Documents that a program of this computer shows (VIEW-03, VIEW-08): Word files, spreadsheets,
//! 한글.
//!
//! On Windows whoever installs such a program installs a preview handler with it, which draws into a
//! window that it is given. A handler can hang or fall, and takes with it the program whose window that
//! is. So the app starts itself once more for each document ([`begin`]): that program has the window,
//! where nobody sees it, and tells the app pictures of what is drawn there. The app ends it when nobody
//! looks at the document any more, or when no picture comes ([`LATEST`]).

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rf_platform::bounded;
use rf_platform::document::{self, Document, Handler, Order, Orders, Size};
use rf_platform::thumbs::Thumb;
use serde::{Deserialize, Serialize};

use crate::Pixels;
use crate::apart::{NOT_ME, VERSION, command, hear, program, send};

/// What the program is started with to show a document, followed by its version.
const OPTION: &str = "--show-document";
/// How long the first picture may take: a large program may start for it.
pub const LATEST: Duration = Duration::from_secs(10);
/// How long the program has to end by itself once it is told to: its handler gives back what it has.
const LEAVES: Duration = Duration::from_secs(2);
/// How long it lives on by itself, with nobody there who could end it.
const ALONE: Duration = Duration::from_secs(5);
/// How often one that is to end is looked at.
const LOOK: Duration = Duration::from_millis(20);

/// What the program is told first; the bytes of the document come with it.
#[derive(Serialize, Deserialize)]
struct Hello {
    name: OsString,
    handler: Handler,
    size: Size,
    copies: PathBuf,
}

/// What it tells.
#[derive(Serialize, Deserialize)]
enum Said {
    /// A picture of this width and height; its pixels come with it.
    Picture(u32, u32),
    /// The handler does not show it.
    Refused,
    /// The program of the handler has ended.
    Fell,
}

/// What becomes of a document that is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// How it looks now.
    Picture(Pixels),
    /// The program that shows such documents does not show this one. Nothing comes after this.
    Refused,
    /// That program hangs, or has ended by itself. Nothing comes after this.
    Fell,
}

/// Shows a document when `args` say that this run of the program is for that, and gives what it ends
/// with then.
///
/// Call it first of all, on the first thread: the program touches nothing of the app's.
pub fn begin(args: &[OsString]) -> Option<ExitCode> {
    if args.first().is_none_or(|first| first != OPTION) {
        return None;
    }
    if args.get(1).is_none_or(|version| version != VERSION) {
        return Some(ExitCode::from(NOT_ME));
    }
    let ends = || {
        thread::sleep(ALONE);
        bounded::end(1);
    };
    let shown = serve(io::stdin(), io::stdout(), ends, document::show);
    Some(if shown.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Has `show` show the document that comes over `from`, and tells its pictures. `ends` runs once
/// nobody is there any more: a handler that hangs would keep the program for good.
fn serve(
    mut from: impl Read + Send + 'static,
    mut to: impl Write,
    ends: impl FnOnce() + Send + 'static,
    show: impl FnOnce(
        &Document,
        &Receiver<Order>,
        &mut dyn FnMut(&Thumb) -> io::Result<()>,
    ) -> io::Result<()>,
) -> io::Result<()> {
    let (hello, bytes): (Hello, Vec<u8>) = hear(&mut from)?;
    let document = Document {
        name: hello.name,
        bytes,
        handler: hello.handler,
        size: hello.size,
        copies: hello.copies,
    };
    let (orders, told) = Orders::new();
    thread::Builder::new().spawn(move || {
        while let Ok((order, _)) = hear::<Order>(&mut from) {
            orders.give(order);
        }
        orders.give(Order::End);
        ends();
    })?;
    let shown = show(&document, &told, &mut |picture| {
        let said = Said::Picture(picture.width, picture.height);
        send(&mut to, &said, &picture.rgba)
    });
    // The app removes it too, unless it has gone.
    let _ = std::fs::remove_dir_all(&document.copies);
    if let Err(error) = &shown {
        let said = match error.kind() {
            io::ErrorKind::BrokenPipe => Said::Fell,
            _ => Said::Refused,
        };
        send(&mut to, &said, &[])?;
    }
    shown
}

/// What the thread that talks to the program is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Order(Order),
    /// A picture came.
    Shown,
    /// Nobody looks at the document any more, or the program is gone.
    Over,
}

/// A document that is shown, until this is dropped.
#[derive(Debug)]
pub struct Show {
    events: Sender<Event>,
    is_left: Arc<AtomicBool>,
}

impl Show {
    /// Starts to show `document`. What becomes of it is told to `on_news`, on another thread, for as
    /// long as it is shown. It returns at once, and so does dropping it.
    ///
    /// A copy may be made in a new folder in `document.copies`, which is removed again, unless both
    /// programs are ended at once. It is an error
    /// when the program cannot be started, and in one that never called
    /// [`apart::begin`](crate::apart::begin).
    pub fn open(document: Document, on_news: impl Fn(News) + Send + 'static) -> io::Result<Show> {
        let program = program().ok_or(io::ErrorKind::NotFound)?;
        Show::start(&mut command(program, OPTION), document, LATEST, on_news)
    }

    fn start(
        command: &mut Command,
        mut document: Document,
        latest: Duration,
        on_news: impl Fn(News) + Send + 'static,
    ) -> io::Result<Show> {
        document.copies = copies_in(&document.copies);
        let mut run = Run {
            child: command.spawn()?,
            copies: document.copies.clone(),
        };
        let pipes = run.child.stdin.take().zip(run.child.stdout.take());
        let (mut to, mut from) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        let (tell, events) = mpsc::channel();
        let show = Show {
            events: tell.clone(),
            is_left: Arc::default(),
        };
        let is_left = Arc::clone(&show.is_left);
        let named = || thread::Builder::new().name("document".to_owned());
        named().spawn(move || {
            listen(&mut from, |news| {
                let event = match news {
                    News::Picture(_) => Event::Shown,
                    News::Refused | News::Fell => Event::Over,
                };
                let _ = tell.send(event);
                if !is_left.load(Ordering::Acquire) {
                    on_news(news);
                }
            });
        })?;
        named().spawn(move || {
            let hello = Hello {
                name: document.name,
                handler: document.handler,
                size: document.size,
                copies: document.copies,
            };
            let hangs = send(&mut to, &hello, &document.bytes).is_ok() && {
                drop(document.bytes);
                pass_on(&events, &mut to, latest) == Passed::Late
            };
            // It hears that nobody is there any more.
            drop(to);
            if !hangs {
                run.end();
            }
        })?;
        Ok(show)
    }

    /// Goes somewhere else in it, or gives it another size.
    pub fn order(&self, order: Order) {
        // When the program has ended, its last news said so.
        let _ = self.events.send(Event::Order(order));
    }
}

impl Drop for Show {
    fn drop(&mut self) {
        self.is_left.store(true, Ordering::Release);
        let _ = self.events.send(Event::Over);
    }
}

/// Tells `on_news` what comes over `from`, to the end of it.
fn listen(from: &mut impl Read, on_news: impl Fn(News)) {
    let end = loop {
        match hear(from) {
            Ok((Said::Picture(width, height), rgba)) => {
                match Pixels::sized((width, height), rgba) {
                    Some(picture) => on_news(News::Picture(picture)),
                    None => break News::Fell,
                }
            }
            Ok((Said::Refused, _)) => break News::Refused,
            Ok((Said::Fell, _)) | Err(_) => break News::Fell,
        }
    };
    on_news(end);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Passed {
    /// It is over.
    Done,
    /// `latest` went by without a picture.
    Late,
}

/// Passes on the orders until it is over, or until nobody hears them.
fn pass_on(events: &Receiver<Event>, to: &mut impl Write, latest: Duration) -> Passed {
    let begun = Instant::now();
    let mut is_shown = false;
    loop {
        let event = if is_shown {
            events.recv().map_err(RecvTimeoutError::from)
        } else {
            events.recv_timeout(latest.saturating_sub(begun.elapsed()))
        };
        match event {
            Ok(Event::Shown) => is_shown = true,
            Ok(Event::Order(order)) if send(to, &order, &[]).is_ok() => {}
            Err(RecvTimeoutError::Timeout) => return Passed::Late,
            _ => return Passed::Done,
        }
    }
}

/// A folder in `folder` that no other document has.
fn copies_in(folder: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    folder.join(format!("document-{}-{next}", std::process::id()))
}

/// The program that shows a document, and the folder of the copy it may make.
struct Run {
    child: Child,
    copies: PathBuf,
}

impl Run {
    /// Waits a while for it to end by itself.
    fn end(&mut self) {
        let begun = Instant::now();
        while begun.elapsed() < LEAVES {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(LOOK);
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Most handlers want no copy, and one that still has it open keeps it: whoever gave
        // the folder removes what is left there.
        let _ = std::fs::remove_dir_all(&self.copies);
    }
}

#[cfg(test)]
mod tests {
    use rf_platform::document::Turn;

    use super::*;

    fn document(copies: &Path) -> Document {
        Document {
            name: "보고서.docx".into(),
            bytes: b"a document".to_vec(),
            handler: Handler::of("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}").expect("a class"),
            size: Size::of(200, 100),
            copies: copies.to_path_buf(),
        }
    }

    fn hello(document: Document) -> Vec<u8> {
        let mut pipe = Vec::new();
        let hello = Hello {
            name: document.name,
            handler: document.handler,
            size: document.size,
            copies: document.copies,
        };
        send(&mut pipe, &hello, &document.bytes).expect("sent");
        pipe
    }

    fn picture(shade: u8) -> Thumb {
        Thumb {
            width: 2,
            height: 1,
            rgba: vec![shade; 8],
        }
    }

    #[test]
    fn a_document_is_shown_turned_and_left() {
        let (mut told, to) = io::pipe().expect("a pipe");
        let (from, mut tells) = io::pipe().expect("a pipe");
        tells
            .write_all(&hello(document(Path::new("copies"))))
            .expect("sent");
        let (tell_end, end) = mpsc::channel();
        let program = thread::spawn(move || {
            let ends = move || tell_end.send(()).expect("heard");
            serve(from, to, ends, |document, orders, on_picture| {
                assert_eq!(document.name, "보고서.docx");
                assert_eq!(document.bytes, b"a document");
                on_picture(&picture(1))?;
                assert_eq!(orders.recv(), Ok(Order::Turn(Turn::Pages(1))));
                on_picture(&picture(2))?;
                assert_eq!(orders.recv(), Ok(Order::End));
                Ok(())
            })
        });
        send(&mut tells, &Order::Turn(Turn::Pages(1)), &[]).expect("sent");
        let (tell, news) = mpsc::channel();
        let listens = thread::spawn(move || listen(&mut told, |news| tell.send(news).unwrap()));
        for shade in [1, 2] {
            let expected = Pixels::sized((2, 1), vec![shade; 8]).expect("a picture");
            assert_eq!(news.recv(), Ok(News::Picture(expected)));
        }
        assert!(end.try_recv().is_err());
        drop(tells);
        assert_eq!(end.recv(), Ok(()), "a program that hangs is ended");
        assert!(program.join().expect("no panic").is_ok());
        assert_eq!(news.recv(), Ok(News::Fell));
        listens.join().expect("no panic");
    }

    #[test]
    fn one_that_cannot_be_shown_says_why_and_leaves_no_copy() {
        let folder = tempfile::tempdir().expect("a folder");
        for (kind, expected) in [
            (io::ErrorKind::InvalidData, News::Refused),
            (io::ErrorKind::BrokenPipe, News::Fell),
        ] {
            let copies = folder.path().join("copies");
            let from = io::Cursor::new(hello(document(&copies)));
            let mut to = Vec::new();
            let shown = serve(
                from,
                &mut to,
                || (),
                |document, _, _| {
                    std::fs::create_dir(&document.copies)?;
                    std::fs::write(document.copies.join("copy"), &document.bytes)?;
                    Err(kind.into())
                },
            );
            assert_eq!(shown.map_err(|error| error.kind()), Err(kind));
            assert!(!copies.exists());
            let (tell, news) = mpsc::channel();
            listen(&mut &to[..], |news| tell.send(news).unwrap());
            drop(tell);
            assert_eq!(news.iter().collect::<Vec<_>>(), [expected]);
        }
    }

    #[test]
    fn a_picture_that_is_none_ends_it() {
        let mut pipe = Vec::new();
        send(&mut pipe, &Said::Picture(2, 2), &[0; 8]).expect("sent");
        send(&mut pipe, &Said::Picture(2, 1), &[0; 8]).expect("sent");
        let (tell, news) = mpsc::channel();
        listen(&mut &pipe[..], |news| tell.send(news).unwrap());
        drop(tell);
        assert_eq!(news.iter().collect::<Vec<_>>(), [News::Fell]);
    }

    #[test]
    fn only_the_option_and_the_version_make_it_show() {
        let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        let not_me = Some(ExitCode::from(NOT_ME));
        assert_eq!(begin(&args(&[OPTION])), not_me);
        assert_eq!(begin(&args(&[OPTION, "0.0.1"])), not_me);
        assert_eq!(begin(&args(&["--read-file", VERSION])), None);
        assert_eq!(begin(&[]), None);
    }

    /// Programs that do as handlers do at their worst.
    #[cfg(unix)]
    mod programs {
        use std::process::Stdio;

        use super::*;

        fn shell(script: &str) -> Command {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command.stdin(Stdio::piped()).stdout(Stdio::piped());
            command
        }

        /// Starts `script` for a document, and gives what it tells, and the file it wrote its number
        /// in.
        fn started(script: &str, folder: &Path) -> (Show, Receiver<News>, PathBuf) {
            let number = folder.join("number");
            let script = format!("echo $$ > '{}'; {script}", number.display());
            let (tell, news) = mpsc::channel();
            let on_news = move |news| {
                let _ = tell.send(news);
            };
            let latest = Duration::from_millis(600);
            let show = Show::start(&mut shell(&script), document(folder), latest, on_news);
            (show.expect("started"), news, number)
        }

        /// Waits until the program that wrote `number` is gone.
        fn is_gone(number: &Path) -> bool {
            let begun = Instant::now();
            while begun.elapsed() < Duration::from_secs(8) {
                let text = std::fs::read_to_string(number).unwrap_or_default();
                let there = Command::new("kill")
                    .args(["-0", text.trim()])
                    .stderr(Stdio::null())
                    .status();
                if !text.is_empty() && !there.expect("kill runs").success() {
                    return true;
                }
                thread::sleep(LOOK);
            }
            false
        }

        #[test]
        fn one_that_says_nothing_is_ended() {
            let folder = tempfile::tempdir().expect("a folder");
            let begun = Instant::now();
            let (_show, news, number) = started("exec sleep 60", folder.path());
            // Once, and with no more patience than it was given.
            assert_eq!(news.iter().collect::<Vec<_>>(), [News::Fell]);
            assert!(begun.elapsed() < LEAVES);
            assert!(is_gone(&number));
        }

        #[test]
        fn one_that_falls_is_told_of_at_once() {
            let folder = tempfile::tempdir().expect("a folder");
            let begun = Instant::now();
            let (_show, news, number) = started("exit 3", folder.path());
            assert_eq!(news.recv(), Ok(News::Fell));
            assert!(begun.elapsed() < Duration::from_millis(500));
            assert!(is_gone(&number));
        }

        #[test]
        fn one_that_nobody_looks_at_ends_with_its_copy() {
            let folder = tempfile::tempdir().expect("a folder");
            // It hears that it is left, and leaves; and one that does not is ended.
            for script in ["cat > /dev/null", "trap '' TERM; exec sleep 60"] {
                let (show, news, number) = started(script, folder.path());
                let copies = || {
                    let found = std::fs::read_dir(folder.path()).expect("a list");
                    let names = found.map(|entry| entry.expect("an entry").file_name());
                    names.filter(|name| name != "number").collect::<Vec<_>>()
                };
                let begun = Instant::now();
                drop(show);
                assert!(begun.elapsed() < Duration::from_millis(100));
                assert!(is_gone(&number), "{script}");
                assert_eq!(news.iter().count(), 0, "nobody hears of it");
                assert_eq!(copies(), Vec::<OsString>::new(), "{script}");
                std::fs::remove_file(&number).expect("removed");
            }
        }
    }
}
