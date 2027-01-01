//! A program of its own that reads one document after another.
//!
//! The app starts itself once more with the first document, as it does to convert files, and hands the
//! bytes of each over a pipe; the words come back over another one. The same run reads the next document:
//! a folder has thousands of them, and to start a program takes longer than to read most. It ends when it
//! takes more memory than it may, and the app ends it when one takes too long or is no longer wanted; the
//! next document has a new one.
//!
//! In a program that never called [`begin`](crate::begin), as those of tests, a thread takes its place.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rf_platform::bounded;
use rf_preview::{apart, guarded};
use rf_vfs::CancelToken;
use serde::{Deserialize, Serialize};

use super::{DocumentText, LARGEST, MOST_LETTERS, NoText, TextKind, of_document, plain};

/// What the program is started with to read documents, followed by its version.
pub(crate) const OPTION: &str = "--document-text";
/// The memory it may take: a document, what it unpacks to, and how its pages are laid out.
pub(crate) const MEMORY: u64 = 1536 * 1024 * 1024;
/// How long one document may take.
const LATEST: Duration = Duration::from_secs(30);
/// How often the app looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(30);

/// What is asked of a document; its bytes come with it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Asked {
    pages: bool,
    most: usize,
}

type Answer = Result<DocumentText, NoText>;

/// Reads the documents that come over the pipe, and tells what is written in each, until nobody is at
/// the other end.
pub(crate) fn serve() -> io::Result<()> {
    let (tells, told) = mpsc::channel::<(Asked, Vec<u8>)>();
    thread::Builder::new().spawn(move || {
        let mut from = io::stdin().lock();
        while let Ok(asked) = apart::hear(&mut from) {
            if tells.send(asked).is_err() {
                break;
            }
        }
        // The app is gone, or does not want it any more, whatever is at work.
        bounded::end(0);
    })?;
    let mut to = io::stdout().lock();
    for (asked, bytes) in told {
        let answer = of_document(bytes, asked.pages, asked.most, &CancelToken::new());
        apart::send(&mut to, &answer, &[])?;
    }
    Ok(())
}

/// Reads one file after another in one program, which starts with the first and again after it ended.
///
/// It waits for what it reads: it belongs on a thread that may.
#[derive(Debug)]
pub struct TextReader {
    /// `None` where none is known: a thread reads then.
    program: Option<PathBuf>,
    latest: Duration,
    running: Option<Running>,
}

impl Default for TextReader {
    fn default() -> TextReader {
        TextReader::new()
    }
}

impl TextReader {
    pub fn new() -> TextReader {
        TextReader::with(apart::program(), LATEST)
    }

    fn with(program: Option<&Path>, latest: Duration) -> TextReader {
        TextReader {
            program: program.map(Path::to_owned),
            latest,
            running: None,
        }
    }

    /// What is written in the file that `bytes` are all of, which is a `kind` by its name; what the bytes
    /// are goes before that. No more than `most_letters` are kept of what is seen in it, and as many of
    /// what is not.
    ///
    /// Without `pages` a 한글 document is not laid out, which takes long, and its text comes as
    /// [`Place::Body`](super::Place::Body).
    ///
    /// # Errors
    ///
    /// Why there is no text. A document without any is no error: it has no pieces.
    pub fn read(
        &mut self,
        bytes: Vec<u8>,
        kind: TextKind,
        pages: bool,
        most_letters: usize,
        cancel: &CancelToken,
    ) -> Result<DocumentText, NoText> {
        if cancel.is_cancelled() {
            return Err(NoText::Stopped);
        }
        if bytes.len() > LARGEST {
            return Err(NoText::TooLarge);
        }
        let most = most_letters.min(MOST_LETTERS);
        if kind == TextKind::Plain {
            return guarded(|| plain(bytes, most, cancel)).unwrap_or(Err(NoText::Damaged));
        }
        let asked = Asked { pages, most };
        let Some(program) = self.program.clone() else {
            return by_a_thread(bytes, asked, cancel);
        };
        let bytes = Arc::new(bytes);
        loop {
            let (mut running, is_new) = match self.running.take_if(Running::is_alive) {
                Some(running) => (running, false),
                None => (Running::start(&program).map_err(|_| NoText::Failed)?, true),
            };
            let answer = running.ask(asked, &bytes, self.latest, cancel);
            match answer {
                Ok(answer) => {
                    self.running = Some(running);
                    return answer;
                }
                // What it read before may be what was too much for it.
                Err(NoText::TooLarge | NoText::Failed) if !is_new => {}
                Err(why) => return Err(why),
            }
        }
    }
}

/// The document in a thread, which has the stack that the program would have.
fn by_a_thread(bytes: Vec<u8>, asked: Asked, cancel: &CancelToken) -> Answer {
    thread::scope(|scope| {
        let read = move || of_document(bytes, asked.pages, asked.most, cancel);
        let thread = thread::Builder::new().stack_size(apart::STACK);
        let thread = thread.spawn_scoped(scope, read);
        let read = thread.ok().and_then(|thread| thread.join().ok());
        read.unwrap_or(Err(NoText::Failed))
    })
}

/// The program at work, and the thread that talks to it. Both end when this goes.
#[derive(Debug)]
struct Running {
    child: Child,
    asks: Sender<(Asked, Arc<Vec<u8>>)>,
    answers: Receiver<Answer>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // It may have ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    fn start(program: &Path) -> io::Result<Running> {
        let mut child = apart::command(program, OPTION).spawn()?;
        let pipes = child.stdin.take().zip(child.stdout.take());
        let (asks, asked) = mpsc::channel::<(Asked, Arc<Vec<u8>>)>();
        let (tells, answers) = mpsc::channel();
        // Ends the program when what follows fails.
        let running = Running {
            child,
            asks,
            answers,
        };
        let (mut to, mut from) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        let talk = move || -> io::Result<()> {
            for (asked, bytes) in asked {
                apart::send(&mut to, &asked, &bytes)?;
                drop(bytes);
                let (answer, _) = apart::hear(&mut from)?;
                if tells.send(answer).is_err() {
                    break;
                }
            }
            Ok(())
        };
        let thread = thread::Builder::new().name("reading".to_owned());
        thread.spawn(talk)?;
        Ok(running)
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// What it answers; an error when it does not, and then this is to be dropped.
    fn ask(
        &mut self,
        asked: Asked,
        bytes: &Arc<Vec<u8>>,
        latest: Duration,
        cancel: &CancelToken,
    ) -> Result<Answer, NoText> {
        let begun = Instant::now();
        // When the thread is gone the wait tells.
        let _ = self.asks.send((asked, Arc::clone(bytes)));
        loop {
            match self.answers.recv_timeout(LOOK) {
                Ok(answer) => return Ok(answer),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if cancel.is_cancelled() => {
                    return Err(NoText::Stopped);
                }
                Err(RecvTimeoutError::Timeout) if begun.elapsed() > latest => {
                    return Err(NoText::Slow);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // Its end of the pipe is closed: it has ended, or is about to.
        let _ = self.child.kill();
        let code = self.child.wait().ok().and_then(|status| status.code());
        Err(if code == Some(bounded::SPENT) {
            NoText::TooLarge
        } else {
            NoText::Failed
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;

    use super::super::{Piece, Place};
    use super::*;

    /// A folder with a program that is a script. In its first run it says what is in the file `0` beside
    /// it, in the next what is in `1`, and so on, and then does what the script says.
    struct Desk {
        folder: tempfile::TempDir,
    }

    const LONG: Duration = Duration::from_mins(1);
    /// Hears all there is, as long as somebody is there.
    const WAIT: &str = "exec cat > /dev/null";

    impl Desk {
        fn new(script: &str, says: &[&[&str]]) -> Desk {
            let folder = tempfile::tempdir().expect("a folder");
            for (at, says) in says.iter().enumerate() {
                let mut bytes = Vec::new();
                for said in *says {
                    apart::send(&mut bytes, &Answer::Ok(body(said)), &[]).expect("written");
                }
                fs::write(folder.path().join(at.to_string()), bytes).expect("a file");
            }
            let whole = format!(
                "#!/bin/sh\n[ \"$1\" = try ] && exit 0\ncd '{}'\necho >> runs\n\
                 run=$(($(wc -l < runs) - 1))\ncat $run\n{script}\n",
                folder.path().display()
            );
            let program = folder.path().join("program");
            fs::write(&program, whole).expect("a file");
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("set");
            // While another test starts a program, that one may still hold this file as we wrote it.
            while Command::new(&program).arg("try").status().is_err() {
                thread::sleep(Duration::from_millis(5));
            }
            Desk { folder }
        }

        fn reader(&self, latest: Duration) -> TextReader {
            TextReader::with(Some(&self.folder.path().join("program")), latest)
        }

        fn runs(&self) -> usize {
            let runs = fs::read(self.folder.path().join("runs"));
            runs.expect("it ran").len()
        }
    }

    fn body(text: &str) -> DocumentText {
        DocumentText {
            pieces: vec![Piece {
                place: Place::Body,
                is_hidden: false,
                text: text.to_owned(),
            }],
            ..DocumentText::default()
        }
    }

    fn read(reader: &mut TextReader) -> Answer {
        read_until(reader, &CancelToken::new())
    }

    fn read_until(reader: &mut TextReader, cancel: &CancelToken) -> Answer {
        reader.read(b"a".to_vec(), TextKind::Word, true, 1000, cancel)
    }

    #[test]
    fn one_program_reads_one_file_after_another() {
        let desk = Desk::new(WAIT, &[&["a", "b", "c"]]);
        let mut reader = desk.reader(LONG);
        for text in ["a", "b", "c"] {
            assert_eq!(read(&mut reader), Ok(body(text)));
        }
        assert_eq!(desk.runs(), 1);
    }

    #[test]
    fn a_child_that_hangs_is_ended_and_the_next_file_is_read() {
        let desk = Desk::new(
            "[ $run = 0 ] && exec sleep 100\nexec cat > /dev/null",
            &[&[], &["b"]],
        );
        let mut reader = desk.reader(Duration::from_secs(1));
        let begun = Instant::now();
        assert_eq!(read(&mut reader), Err(NoText::Slow));
        assert!(begun.elapsed() < LONG);
        reader.latest = LONG;
        assert_eq!(read(&mut reader), Ok(body("b")));
        assert_eq!(desk.runs(), 2);
    }

    #[test]
    fn one_that_ends_by_itself_tells_why() {
        for (code, why) in [(71, NoText::TooLarge), (1, NoText::Failed)] {
            let desk = Desk::new(
                &format!("[ $run = 0 ] && exit {code}\n{WAIT}"),
                &[&[], &["b"]],
            );
            let mut reader = desk.reader(LONG);
            assert_eq!(read(&mut reader), Err(why));
            assert_eq!(read(&mut reader), Ok(body("b")));
            assert_eq!(desk.runs(), 2);
        }
    }

    #[test]
    fn what_was_read_before_is_no_reason_to_give_up() {
        // The first run has read one file, and ends at the second.
        let desk = Desk::new(
            &format!("[ $run = 0 ] && exit 71\n{WAIT}"),
            &[&["a"], &["b"]],
        );
        let mut reader = desk.reader(LONG);
        assert_eq!(read(&mut reader), Ok(body("a")));
        assert_eq!(read(&mut reader), Ok(body("b")));
        assert_eq!(desk.runs(), 2);
    }

    #[test]
    fn one_that_is_not_wanted_any_more_is_ended() {
        let desk = Desk::new("exec sleep 100", &[&[]]);
        let mut reader = desk.reader(LONG);
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let begun = Instant::now();
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(100));
                stop.cancel();
            });
            assert_eq!(read_until(&mut reader, &cancel), Err(NoText::Stopped));
        });
        assert!(begun.elapsed() < LONG);
        assert!(reader.running.is_none());
    }

    #[test]
    fn a_program_that_is_not_there_reads_nothing() {
        let folder = tempfile::tempdir().expect("a folder");
        let program = folder.path().join("program");
        let mut reader = TextReader::with(Some(&program), LONG);
        assert_eq!(read(&mut reader), Err(NoText::Failed));
    }
}
