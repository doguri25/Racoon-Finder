//! What a worker does with a PDF file for its viewer (VIEW-05): the pictures of the pages, their
//! words, the places of a search, and the words that are copied ([`OpenPdf`]).
//!
//! It goes by steps, each of a page or so, so that what is wanted sooner never waits long for what
//! takes a while: the pages on the screen come first, then what is copied, the outline, and the
//! search.
//!
//! The file is read whole and let go: it can be moved and deleted while it shows. Its pages are
//! drawn on a thread of their own ([`Painter`]), whose stack is large enough for what a file may
//! nest. Nothing stops the library in the middle of a page: past [`LATEST`] nobody waits for it any
//! more, another thread goes on with the other pages, and that page is said to take too much. While
//! [`MOST_LOST`] such threads run on, no other is started. One is left behind by every file that
//! closes while a page of it is drawn, for as long as that takes: the next one waits for it
//! ([`PATIENCE`]).

use std::collections::{BTreeMap, VecDeque};
use std::io::Read as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Attributes, VPath};
use rf_preview::pdf::{self, Heading, LATEST, LONGEST, NoPage, NoPdf, PageWords, Password, STACK};
use rf_preview::text::Hit;
use rf_vfs::{CancelToken, Vfs};
use slint::SharedPixelBuffer;

use crate::file_reader::{OpenFile, Tell};
use crate::loader::{followed, is_locked};
use crate::state::pdf_pictures::{Drawing, Kind, Pixels};
use crate::state::pdf_viewer::{Ask, Document, FileHeld, NoDocument, Told};
use crate::state::text_search::{Ended, Hits, MOST_HITS, Point, Search};
use crate::text::LARGEST_IN_ARCHIVE;

pub mod print;

/// How much of a file is read before its token is looked at again.
const PART: u64 = 4 * 1024 * 1024;
/// How often a wait for a page looks whether that is still wanted.
const LOOK: Duration = Duration::from_millis(30);
/// How many threads may run on with a page nobody waits for, and how long another waits for one of
/// them to end.
const MOST_LOST: u32 = 2;
const PATIENCE: Duration = Duration::from_secs(5);
/// How long a step goes on with one page after the other, when nothing else is to do.
const STEP: Duration = Duration::from_millis(20);
/// How often a search tells what it found, after the first places, which it tells at once.
const TELLS: Duration = Duration::from_millis(50);
/// The most letters of the pages whose words are kept: each takes some twenty bytes.
const KEPT_LETTERS: usize = 4_000_000;
/// The most bytes that are copied.
pub const MOST_COPIED: usize = 64 * 1024 * 1024;

/// The threads that run on with a page nobody waits for.
static LOST: AtomicU32 = AtomicU32::new(0);

/// How long the file at a path is, and when it was changed.
type Stamp = (u64, Option<SystemTime>);

/// An open PDF file, and what is asked about it.
pub struct OpenPdf {
    path: VPath,
    vfs: Vfs,
    cancel: CancelToken,
    tell: Tell<Told>,
    /// What the path said of the file when it was opened.
    stamp: Stamp,
    /// It is being looked at.
    looks: Arc<AtomicBool>,
    bytes: Arc<Vec<u8>>,
    password: Option<Password>,
    /// None once it was given up, until the next page.
    painter: Option<Painter>,
    pages: usize,
    draw: VecDeque<Drawing>,
    words: VecDeque<usize>,
    /// Of pages and words, which come one after the other, the words are next.
    words_next: bool,
    outlined: bool,
    copy: Option<Copying>,
    search: Option<Looking>,
    known: BTreeMap<usize, Arc<PageWords>>,
    letters: usize,
}

/// The words that are being copied.
struct Copying {
    next: u64,
    from: Point,
    to: Point,
    text: String,
}

impl std::fmt::Debug for OpenPdf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenPdf").finish_non_exhaustive()
    }
}

/// The bytes of the file `path`, and what the path says of it. Blocks, until `cancel` stops it.
///
/// A file stored online only is not opened: that would download it.
fn read(path: &VPath, vfs: &Vfs, cancel: &CancelToken) -> Result<(Vec<u8>, Stamp), NoDocument> {
    let refusal = |error: rf_core::Error| {
        if is_locked(error.kind()) {
            NoDocument::LockedArchive
        } else {
            NoDocument::Unavailable
        }
    };
    let provider = vfs.provider(path).map_err(refusal)?;
    let entry = followed(provider.as_ref(), path).map_err(refusal)?;
    if entry.attributes.contains(Attributes::OFFLINE) {
        return Err(NoDocument::OnlineOnly);
    }
    let _reading = provider.reading(&[path], false, cancel);
    let mut stream = provider.open_read(path).map_err(refusal)?;
    let most = if path.holder().is_some() {
        u64::try_from(LARGEST_IN_ARCHIVE).unwrap_or(LONGEST)
    } else {
        LONGEST
    };
    let too_large = NoDocument::Pdf(NoPdf::TooLarge);
    if entry.size > most {
        return Err(too_large);
    }
    let mut bytes = Vec::new();
    // Made at once when it is known: growing copies the bytes, and holds them twice.
    let size = usize::try_from(entry.size).unwrap_or(0);
    if bytes.try_reserve_exact(size.saturating_add(1)).is_err() {
        return Err(too_large);
    }
    loop {
        if cancel.is_cancelled() {
            return Err(NoDocument::Unavailable);
        }
        match stream.by_ref().take(PART).read_to_end(&mut bytes) {
            Ok(0) => return Ok((bytes, (entry.size, entry.modified))),
            Ok(_) if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > most => {
                return Err(too_large);
            }
            Ok(_) => {}
            Err(_) => return Err(NoDocument::Unavailable),
        }
    }
}

impl OpenFile for OpenPdf {
    /// The password, when one was given.
    type How = Option<Password>;
    type Ask = Ask;
    type Told = Told;

    const THREAD: &'static str = "rf-ui-pdf";

    fn open(
        path: &VPath,
        password: Option<Password>,
        vfs: &Vfs,
        cancel: &CancelToken,
        tell: &Tell<Told>,
    ) -> Option<OpenPdf> {
        let opened = read(path, vfs, cancel).and_then(|(bytes, stamp)| {
            let bytes = Arc::new(bytes);
            let (painter, document) = Painter::start(&bytes, password.as_ref(), cancel, PATIENCE)
                .map_err(NoDocument::Pdf)?;
            Ok((bytes, stamp, painter, document))
        });
        let (bytes, stamp, painter, document) = match opened {
            Ok(opened) => opened,
            Err(why) => {
                tell(Told::Opened(Err(why)));
                return None;
            }
        };
        let pages = document.sizes.len();
        tell(Told::Opened(Ok(document)));
        Some(OpenPdf {
            path: path.clone(),
            vfs: vfs.clone(),
            cancel: cancel.clone(),
            tell: Arc::clone(tell),
            stamp,
            looks: Arc::default(),
            bytes,
            password,
            painter: Some(painter),
            pages,
            draw: VecDeque::new(),
            words: VecDeque::new(),
            words_next: false,
            outlined: false,
            copy: None,
            search: None,
            known: BTreeMap::new(),
            letters: 0,
        })
    }

    fn failed(_opened: bool) -> Told {
        Told::Opened(Err(NoDocument::Unavailable))
    }

    fn ask(&mut self, ask: Ask) {
        match ask {
            Ask::Draw(drawings) => self.draw = drawings.into(),
            Ask::Words(pages) => self.words = pages.into(),
            Ask::Search(search) => self.search = Some(Looking::new(search)),
            Ask::StopSearch => self.search = None,
            Ask::Copy(from, to) => {
                self.copy = Some(Copying {
                    next: from.row,
                    from,
                    to,
                    text: String::new(),
                });
            }
            Ask::Look => self.look(),
            Ask::Hold => (self.tell)(Told::Held(FileHeld {
                bytes: Arc::clone(&self.bytes),
                password: self.password.clone(),
            })),
        }
    }

    fn step(&mut self) -> Option<Vec<Told>> {
        let words_next = std::mem::take(&mut self.words_next);
        if (!words_next || self.words.is_empty())
            && let Some(drawing) = self.draw.pop_front()
        {
            self.words_next = true;
            let drawn = self.drawn(drawing);
            return Some(vec![Told::Drawn(drawing, drawn)]);
        }
        if let Some(page) = self.words.pop_front() {
            let words = self.words_of(page);
            return Some(vec![Told::Words(page, words)]);
        }
        if let Some(copying) = self.copy.take() {
            return Some(self.copy_on(copying).into_iter().collect());
        }
        if !std::mem::replace(&mut self.outlined, true) {
            return Some(match self.does(Job::Outline) {
                Some(Answer::Outline(headings)) => vec![Told::Outline(headings.into())],
                _ => Vec::new(),
            });
        }
        let looking = self.search.take()?;
        Some(self.search_on(looking).into_iter().collect())
    }
}

impl OpenPdf {
    /// Looks on a thread of its own whether the file is still the one that was read: a share that is
    /// gone holds that for minutes, and the pages do not need it.
    fn look(&self) {
        if self.looks.swap(true, Ordering::Relaxed) {
            return;
        }
        let (path, vfs, stamp) = (self.path.clone(), self.vfs.clone(), self.stamp);
        let (looks, tell) = (Arc::clone(&self.looks), Arc::clone(&self.tell));
        let look = move || {
            let entry = vfs.provider(&path);
            let entry = entry.and_then(|provider| followed(provider.as_ref(), &path));
            let now = entry.ok().map(|entry| (entry.size, entry.modified));
            looks.store(false, Ordering::Relaxed);
            if now != Some(stamp) {
                tell(Told::Stale);
            }
        };
        let thread = std::thread::Builder::new().name("rf-ui-pdf-look".to_owned());
        if thread.spawn(look).is_err() {
            self.looks.store(false, Ordering::Relaxed);
        }
    }

    /// What comes of `job`; `None` when nobody waits for that any more, or no thread does it.
    fn does(&mut self, job: Job) -> Option<Answer> {
        if self.painter.is_none() {
            let password = self.password.as_ref();
            let started = Painter::start(&self.bytes, password, &self.cancel, PATIENCE);
            self.painter = started.ok().map(|(painter, _)| painter);
        }
        let answer = self.painter.as_mut()?.does(job, &self.cancel);
        if answer.is_none() {
            // Dropping it tells it so.
            self.painter = None;
        }
        answer
    }

    /// Why `does` had no answer.
    fn no_page(&self) -> NoPage {
        if self.cancel.is_cancelled() {
            NoPage::Stopped
        } else {
            NoPage::TooMuch
        }
    }

    fn drawn(&mut self, drawing: Drawing) -> Result<Pixels, NoPage> {
        match self.does(Job::Draw(drawing)) {
            Some(Answer::Drawn(pixels)) => pixels,
            _ => Err(self.no_page()),
        }
    }

    fn words_of(&mut self, page: usize) -> Result<Arc<PageWords>, NoPage> {
        if let Some(words) = self.known.get(&page) {
            return Ok(Arc::clone(words));
        }
        let words = match self.does(Job::Words(page)) {
            Some(Answer::Words(words)) => Arc::new(words?),
            _ => return Err(self.no_page()),
        };
        self.letters += words.len();
        self.known.insert(page, Arc::clone(&words));
        // What is farthest goes first: a search comes by all pages.
        while self.letters > KEPT_LETTERS && self.known.len() > 1 {
            let ends = [self.known.keys().next(), self.known.keys().next_back()];
            let far = ends
                .into_iter()
                .flatten()
                .max_by_key(|other| other.abs_diff(page));
            let Some(gone) = far.copied().and_then(|far| self.known.remove(&far)) else {
                break;
            };
            self.letters -= gone.len();
        }
        Ok(words)
    }

    /// Goes on with what is copied; tells it at its end.
    fn copy_on(&mut self, mut copying: Copying) -> Option<Told> {
        let begun = Instant::now();
        let pages = row_of(self.pages);
        while copying.next < pages && copying.next <= copying.to.row {
            if begun.elapsed() > STEP {
                self.copy = Some(copying);
                return None;
            }
            let row = copying.next;
            copying.next += 1;
            if row == copying.to.row && copying.to.at == 0 {
                break;
            }
            // A page that cannot be read has no words.
            let Ok(words) = self.words_of(usize::try_from(row).unwrap_or(usize::MAX)) else {
                continue;
            };
            let begin = if row == copying.from.row {
                copying.from.at
            } else {
                0
            };
            let end = if row == copying.to.row {
                copying.to.at.min(words.len())
            } else {
                words.len()
            };
            if row > copying.from.row && !copying.text.is_empty() {
                copying.text.push('\n');
            }
            copying.text += &words.text(begin.min(end)..end);
            if copying.text.len() > MOST_COPIED {
                return Some(Told::TooMuch);
            }
        }
        Some(Told::Copied(copying.text))
    }

    /// Goes on with a search; what to tell of it, when there is something.
    fn search_on(&mut self, mut looking: Looking) -> Option<Told> {
        let begun = Instant::now();
        loop {
            let found = looking.step(self);
            let ended = found.as_ref().is_some_and(|hits| hits.ended.is_some());
            if found.is_some() || begun.elapsed() > STEP {
                if !ended {
                    self.search = Some(looking);
                }
                return found.map(Told::Found);
            }
        }
    }

    /// Where `search` matches on the page `row`.
    fn hits(&mut self, search: &Search, row: u64) -> Vec<Hit> {
        let page = usize::try_from(row).unwrap_or(usize::MAX);
        let Ok(words) = self.words_of(page) else {
            return Vec::new();
        };
        let found = words.find(&search.pattern).into_iter();
        let hit = |range: std::ops::Range<usize>| Hit {
            row,
            at: range.start,
            len: range.len(),
        };
        found.map(hit).collect()
    }
}

fn row_of(page: usize) -> u64 {
    u64::try_from(page).unwrap_or(u64::MAX)
}

/// Where a search is, by the pages it still has before it.
#[derive(Clone, Copy, Debug)]
enum Stage {
    /// Looking for the nearest place before its start, on the pages before this one.
    Back(u64),
    /// Nothing was before it: looking for the last place of the file, before this page.
    BackFromEnd(u64),
    /// From this page on to the end of the file.
    On(u64),
    /// From this page on, round from the start of the file to where the search began.
    Round(u64),
}

/// A search that is going on.
struct Looking {
    search: Search,
    stage: Option<Stage>,
    /// The places on the page where the search began that come before it: the last ones it tells.
    own: Vec<Hit>,
    /// What it found and has not told, and how much it told.
    held: Vec<Hit>,
    told: usize,
    last: Option<Instant>,
}

impl Looking {
    fn new(search: Search) -> Looking {
        Looking {
            search,
            stage: None,
            own: Vec::new(),
            held: Vec::new(),
            told: 0,
            last: None,
        }
    }

    /// The next page; gives what was found once there is something to tell.
    fn step(&mut self, file: &mut OpenPdf) -> Option<Hits> {
        let from = self.search.from;
        let pages = row_of(file.pages);
        match self.stage {
            None if self.search.back => {
                let hits = if from.at > 0 {
                    file.hits(&self.search, from.row)
                } else {
                    Vec::new()
                };
                match hits.iter().rev().find(|hit| hit.at < from.at) {
                    Some(hit) => self.begin_at(hit),
                    None => self.stage = Some(Stage::Back(from.row.min(pages))),
                }
                None
            }
            None => {
                self.stage = Some(Stage::On(from.row));
                None
            }
            Some(Stage::Back(0)) => {
                self.stage = Some(Stage::BackFromEnd(pages));
                None
            }
            Some(Stage::Back(until)) => {
                match file.hits(&self.search, until - 1).last() {
                    Some(hit) => self.begin_at(hit),
                    None => self.stage = Some(Stage::Back(until - 1)),
                }
                None
            }
            Some(Stage::BackFromEnd(until)) => {
                if until <= from.row {
                    return Some(self.tell(Some(Ended::All)));
                }
                match file.hits(&self.search, until - 1).last() {
                    Some(hit) => self.begin_at(hit),
                    None => self.stage = Some(Stage::BackFromEnd(until - 1)),
                }
                None
            }
            Some(Stage::On(at)) if at >= pages => {
                // What was found so far is told apart from what comes round.
                let found = (!self.held.is_empty()).then(|| self.tell(None));
                self.stage = Some(Stage::Round(0));
                found
            }
            Some(Stage::On(at)) => {
                let mut hits = file.hits(&self.search, at);
                self.stage = Some(Stage::On(at + 1));
                let before = hits.iter().take_while(|hit| !self.is_after(hit)).count();
                self.own.extend(hits.drain(..before));
                self.keep(hits).or_else(|| self.tell_some())
            }
            Some(Stage::Round(at)) if at >= from.row.min(pages) => {
                let own = std::mem::take(&mut self.own);
                Some(
                    self.keep(own)
                        .unwrap_or_else(|| self.tell(Some(Ended::All))),
                )
            }
            Some(Stage::Round(at)) => {
                let hits = file.hits(&self.search, at);
                self.stage = Some(Stage::Round(at + 1));
                self.keep(hits).or_else(|| self.tell_some())
            }
        }
    }

    /// Whether `hit` comes after the start of the search, not round the end of the file.
    fn is_after(&self, hit: &Hit) -> bool {
        let (hit, from) = (Point::of(hit), self.search.from);
        if self.search.past {
            hit > from
        } else {
            hit >= from
        }
    }

    /// The search goes on from `hit`, which is the first place it tells.
    fn begin_at(&mut self, hit: &Hit) {
        self.search.from = Point::of(hit);
        self.search.past = false;
        self.stage = Some(Stage::On(hit.row));
    }

    /// Keeps `hits`; what to tell, when that is enough.
    fn keep(&mut self, hits: Vec<Hit>) -> Option<Hits> {
        self.held.extend(hits);
        let room = MOST_HITS - self.told;
        if self.held.len() < room {
            return None;
        }
        self.held.truncate(room);
        Some(self.tell(Some(Ended::Enough)))
    }

    /// What was found since it told last, when that is long enough ago.
    fn tell_some(&mut self) -> Option<Hits> {
        let waits = self.last.is_some_and(|last| last.elapsed() < TELLS);
        (!waits && !self.held.is_empty()).then(|| self.tell(None))
    }

    fn tell(&mut self, ended: Option<Ended>) -> Hits {
        self.told += self.held.len();
        self.last = Some(Instant::now());
        Hits {
            number: self.search.number,
            hits: std::mem::take(&mut self.held),
            round: matches!(self.stage, Some(Stage::Round(_))),
            ended,
        }
    }
}

/// What the thread of the pages is asked.
#[derive(Clone, Copy, Debug)]
enum Job {
    Outline,
    Draw(Drawing),
    Words(usize),
}

/// What it answers.
enum Answer {
    Opened(Result<Document, NoPdf>),
    Outline(Vec<Heading>),
    Drawn(Result<Pixels, NoPage>),
    Words(Result<PageWords, NoPage>),
}

/// The thread that has the file open. It ends when this goes.
struct Painter {
    jobs: Sender<Job>,
    answers: Receiver<Answer>,
}

impl Painter {
    /// Opens the file in `bytes` on a thread of its own, once fewer than [`MOST_LOST`] run on with
    /// others; it waits `patience` for that at most.
    fn start(
        bytes: &Arc<Vec<u8>>,
        password: Option<&Password>,
        cancel: &CancelToken,
        patience: Duration,
    ) -> Result<(Painter, Document), NoPdf> {
        let begun = Instant::now();
        while LOST.load(Ordering::Relaxed) >= MOST_LOST {
            if cancel.is_cancelled() || begun.elapsed() > patience {
                return Err(NoPdf::TooLarge);
            }
            std::thread::sleep(LOOK);
        }
        let (jobs, asked) = mpsc::channel();
        // Without room: what is sent is taken, or the sender learns that nobody waits.
        let (tell, answers) = mpsc::sync_channel(0);
        let (bytes, password, stop) = (Arc::clone(bytes), password.cloned(), cancel.clone());
        std::thread::Builder::new()
            .name("rf-ui-pdf-page".to_owned())
            .stack_size(STACK)
            .spawn(move || paint(bytes, password.as_ref(), &stop, &asked, &tell))
            .map_err(|_| NoPdf::TooLarge)?;
        let painter = Painter { jobs, answers };
        match painter.answer(cancel) {
            Some(Answer::Opened(opened)) => opened.map(|document| (painter, document)),
            Some(_) => Err(NoPdf::Broken),
            None => Err(NoPdf::TooLarge),
        }
    }

    fn does(&self, job: Job, cancel: &CancelToken) -> Option<Answer> {
        self.jobs.send(job).ok()?;
        self.answer(cancel)
    }

    /// The next answer; `None` when it takes too long, or `cancel` stops the wait. The thread runs
    /// on with it then, and this is to be dropped.
    fn answer(&self, cancel: &CancelToken) -> Option<Answer> {
        let begun = Instant::now();
        loop {
            match self.answers.recv_timeout(LOOK) {
                Ok(answer) => return Some(answer),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if cancel.is_cancelled() || begun.elapsed() > LATEST {
                // Before the receiver goes, which is what the thread learns it from.
                LOST.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        }
    }
}

/// What the thread of the pages does: opens the file, and then what it is asked.
fn paint(
    bytes: Arc<Vec<u8>>,
    password: Option<&Password>,
    cancel: &CancelToken,
    asked: &Receiver<Job>,
    tell: &SyncSender<Answer>,
) {
    // Whether somebody took it: the one who waits counted this thread as lost, when not.
    let tells = |answer: Answer| {
        let taken = tell.send(answer).is_ok();
        if !taken {
            LOST.fetch_sub(1, Ordering::Relaxed);
        }
        taken
    };
    let file = match pdf::read(bytes, password) {
        Ok(file) => file,
        Err(why) => {
            tells(Answer::Opened(Err(why)));
            return;
        }
    };
    let document = Document {
        sizes: file.pages().into(),
        title: file.title(),
    };
    if !tells(Answer::Opened(Ok(document))) {
        return;
    }
    let mut painter = file.painter();
    while let Ok(job) = asked.recv() {
        let answer = match job {
            Job::Outline => Answer::Outline(file.outline()),
            Job::Draw(drawing) => {
                let part = match drawing.kind {
                    Kind::Part(part) => Some(part),
                    Kind::Whole | Kind::Small => None,
                };
                let drawn = painter.page(drawing.page, drawing.scale, part, cancel);
                Answer::Drawn(drawn.map(|pixels| {
                    SharedPixelBuffer::clone_from_slice(&pixels.rgba, pixels.width, pixels.height)
                }))
            }
            Job::Words(page) => Answer::Words(painter.words(page, cancel)),
        };
        if !tells(answer) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf_files::numbered;

    /// Files that are gone through quickly leave threads behind, each with a page of its own.
    #[test]
    fn a_file_waits_for_the_threads_of_those_before() {
        let bytes = Arc::new(numbered(1));
        LOST.fetch_add(MOST_LOST, Ordering::Relaxed);
        let ending = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            LOST.fetch_sub(MOST_LOST, Ordering::Relaxed);
        });
        let opened = Painter::start(&bytes, None, &CancelToken::new(), PATIENCE);
        assert_eq!(opened.map(|(_, document)| document.sizes.len()), Ok(1));
        ending.join().expect("a thread");
    }
}
