//! An open PDF file, which another program reads ([`apart`](crate::apart)).
//!
//! What takes too much ends that program: it is refused, and another one goes on with the rest.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::Duration;

use rf_vfs::CancelToken;
use serde::{Deserialize, Serialize};

use super::{Heading, LONGEST, NoPage, NoPdf, PageSize, PageWords, Part, Password, read};
use crate::Pixels;
use crate::apart::{Bounds, Desk, Gone, Running, Work};

impl Bounds {
    /// For a PDF file that is read page by page.
    pub const PAGES: Bounds = Bounds {
        latest: Duration::from_secs(15),
        memory: 1536 * 1024 * 1024,
    };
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

/// Answers what is asked of the file in `bytes`, in the program that reads: until nobody is there
/// any more.
pub(crate) fn serve(
    desk: &mut Desk<impl Read, impl Write>,
    bytes: Vec<u8>,
    password: Option<String>,
) -> io::Result<()> {
    let password = password.map(Password::new);
    let document = match desk.within(|| read(Arc::new(bytes), password.as_ref())) {
        Ok(document) => document,
        Err(why) => return desk.answer(|| (Answer::Opened(Err(why)), Vec::new())),
    };
    let opened = Opened {
        sizes: document.pages().to_vec(),
        title: document.title(),
    };
    desk.answer(|| (Answer::Opened(Ok(opened)), Vec::new()))?;
    let mut painter = document.painter();
    while let Some(job) = desk.asked() {
        desk.answer(|| match job {
            Job::Page { index, scale, part } => match painter.page(index, scale, part) {
                Ok(page) => (Answer::Page(Ok((page.width, page.height))), page.rgba),
                Err(why) => (Answer::Page(Err(why)), Vec::new()),
            },
            Job::Words(index) => (Answer::Words(painter.words(index)), Vec::new()),
            Job::Outline => (Answer::Outline(document.outline()), Vec::new()),
        })?;
    }
    Ok(())
}

/// An open PDF file, which another program reads. It ends when this goes.
pub struct Reader {
    bytes: Arc<Vec<u8>>,
    password: Option<Password>,
    bounds: Bounds,
    /// None once it was given up, until something is asked again.
    running: Option<Running<Job, Answer>>,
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
        let password = self.password.as_ref().map(|it| it.text().to_owned());
        let running = Running::start(Work::Pdf(password), Arc::clone(&self.bytes), self.bounds);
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
                Pixels::sized((width, height), rgba).ok_or(NoPage::Failed)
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
