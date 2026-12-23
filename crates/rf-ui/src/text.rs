//! What a worker reads of a text file for the text viewer (VIEW-06): the rows around the screen,
//! the places of a search, the text that is copied, and how many lines there are ([`OpenText`]).
//!
//! It goes by steps, each of some megabytes at most, so that what is wanted sooner never waits long
//! for what takes a while: rows come before a copy, a copy before a search, and the lines are
//! counted in the time that is left. The thread it runs on is
//! [`FileReader`](crate::file_reader::FileReader)'s.

use std::io::{Cursor, Read as _};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Attributes, VPath};
use rf_preview::shown::Language;
use rf_preview::text::{Hit, Spot, TextError, TextFile, Way};
use rf_vfs::{CancelToken, ReadStream, Vfs};

use crate::file_reader::{OpenFile, Tell};
use crate::loader::{followed, is_locked};
use crate::state::text_search::{Ended, Hits, MOST_HITS, Point, Search};
use crate::state::text_viewer::{Ask, FileFacts, NoText, Place, ReadRows, Told};

/// The largest file of an archive that is unpacked into the memory to be read.
pub const LARGEST_IN_ARCHIVE: usize = 64 * 1024 * 1024;
/// How often a search tells what it found, after the first places, which it tells at once.
const TELLS: Duration = Duration::from_millis(50);
/// How often the lines that were counted so far are told.
const COUNTS: Duration = Duration::from_millis(250);
/// How much of a file in an archive is unpacked before its token is looked at again.
const UNPACKED: u64 = 1024 * 1024;

/// How long the file at a path is, and when it was changed.
type Stamp = (u64, Option<SystemTime>);

/// An open text file, and what is asked about it.
pub struct OpenText {
    file: TextFile,
    path: VPath,
    vfs: Vfs,
    cancel: CancelToken,
    /// What the path said of the file when it was opened.
    stamp: Option<Stamp>,
    /// Another file is at the path now, or none.
    replaced: bool,
    rows: Option<ReadRows>,
    copy: Option<(Point, Point)>,
    looks: bool,
    search: Option<Looking>,
    /// The lines are counted, or cannot be.
    counted: bool,
    /// When it told last how many they are.
    count_told: Instant,
}

/// Opens the file `path`, to be read as `way` says. Blocks, until `cancel` stops it.
///
/// A file stored online only is not opened: that would download it.
pub fn open(path: &VPath, way: Way, vfs: &Vfs, cancel: &CancelToken) -> Result<OpenText, NoText> {
    let unavailable = NoText::Unavailable;
    let provider = vfs.provider(path).map_err(|_| unavailable)?;
    let entry = followed(provider.as_ref(), path).map_err(|error| refusal(&error))?;
    if entry.attributes.contains(Attributes::OFFLINE) {
        return Err(NoText::OnlineOnly);
    }
    let stream = {
        // In an archive the file may come after much that is unpacked first: that stops with
        // `cancel`.
        let _reading = provider.reading(&[path], false, cancel);
        let stream = provider.open_read(path).map_err(|error| refusal(&error))?;
        if path.holder().is_some() {
            unpacked(stream, cancel)?
        } else {
            stream
        }
    };
    let mut file = TextFile::open(stream, way).map_err(|_| unavailable)?;
    if let Some(language) = language_of(path, &mut file) {
        file.speaks(language);
    }
    Ok(OpenText {
        file,
        path: path.clone(),
        vfs: vfs.clone(),
        cancel: cancel.clone(),
        // What is written from here on is not in what was read.
        stamp: Some((entry.size, entry.modified)),
        replaced: false,
        rows: None,
        copy: None,
        looks: false,
        search: None,
        counted: false,
        count_told: Instant::now(),
    })
}

/// The language `file` is written in, by its name or by how it begins.
fn language_of(path: &VPath, file: &mut TextFile) -> Option<&'static Language> {
    if file.is_bytes() {
        return None;
    }
    let first = file.rows(Spot::Byte(0), 1).ok()?;
    let first = first.first().map_or("", |row| row.text.as_str());
    Language::of(&path.file_name()?.to_string_lossy(), first)
}

fn refusal(error: &rf_core::Error) -> NoText {
    if is_locked(error.kind()) {
        NoText::Locked
    } else {
        NoText::Unavailable
    }
}

fn stamp(path: &VPath, vfs: &Vfs) -> Option<Stamp> {
    let entry = followed(vfs.provider(path).ok()?.as_ref(), path).ok()?;
    Some((entry.size, entry.modified))
}

/// All of `stream`, a file of an archive, in the memory: going back in it would unpack it again.
fn unpacked(
    mut stream: Box<dyn ReadStream>,
    cancel: &CancelToken,
) -> Result<Box<dyn ReadStream>, NoText> {
    let mut bytes = Vec::new();
    loop {
        if cancel.is_cancelled() {
            return Err(NoText::Unavailable);
        }
        let part = stream.by_ref().take(UNPACKED).read_to_end(&mut bytes);
        match part {
            Ok(0) => return Ok(Box::new(Cursor::new(bytes))),
            Ok(_) if bytes.len() > LARGEST_IN_ARCHIVE => return Err(NoText::TooLarge),
            Ok(_) => {}
            Err(_) => return Err(NoText::Unavailable),
        }
    }
}

impl OpenFile for OpenText {
    type How = Way;
    type Ask = Ask;
    type Told = Told;

    const THREAD: &'static str = "rf-ui-text";

    fn open(
        path: &VPath,
        way: Way,
        vfs: &Vfs,
        cancel: &CancelToken,
        tell: &Tell<Told>,
    ) -> Option<OpenText> {
        let opened = open(path, way, vfs, cancel);
        let facts = opened.as_ref().map(OpenText::facts).map_err(|why| *why);
        tell(Told::Opened(facts));
        opened.ok()
    }

    fn failed(opened: bool) -> Told {
        if opened {
            Told::Failed(TextError::Gone, None)
        } else {
            Told::Opened(Err(NoText::Unavailable))
        }
    }

    fn ask(&mut self, ask: Ask) {
        match ask {
            Ask::Rows(rows) => self.rows = Some(rows),
            Ask::Search(search) => self.search = Some(Looking::new(search)),
            Ask::StopSearch => self.search = None,
            Ask::Copy(from, to) => self.copy = Some((from, to)),
            Ask::Look => self.looks = true,
        }
    }

    fn step(&mut self) -> Option<Vec<Told>> {
        if let Some(read) = self.rows.take() {
            match self.page(read) {
                Ok(Some(told)) => return Some(vec![told]),
                // A line that is not counted up to yet: that goes before the rest.
                Ok(None) => {
                    self.rows = Some(read);
                    return Some(self.count());
                }
                Err(error) => return Some(vec![Told::Failed(error, Some(read.number))]),
            }
        }
        if let Some((from, to)) = self.copy.take() {
            return Some(vec![match self.text(from, to) {
                Ok(text) => Told::Copied(text),
                Err(error) => Told::Failed(error, None),
            }]);
        }
        if std::mem::take(&mut self.looks) {
            self.replaced |= stamp(&self.path, &self.vfs) != self.stamp;
            return Some(vec![Told::Facts(self.facts())]);
        }
        if let Some(mut looking) = self.search.take() {
            return Some(match looking.step(&mut self.file, &self.cancel) {
                Ok(found) => {
                    if found.as_ref().is_none_or(|hits| hits.ended.is_none()) {
                        self.search = Some(looking);
                    }
                    found.into_iter().map(Told::Found).collect()
                }
                Err(error) => {
                    let ended = Told::Found(looking.tell(Some(Ended::Cut)));
                    vec![ended, Told::Failed(error, None)]
                }
            });
        }
        (!self.counted).then(|| self.count())
    }
}

impl OpenText {
    /// What is known of the file.
    pub fn facts(&self) -> FileFacts {
        FileFacts {
            bytes: self.file.is_bytes(),
            encoding: self.file.encoding(),
            start: self.file.start(),
            end: self.file.end(),
            lines: self.file.lines(),
            counted: self.file.is_counted(),
            stale: self.replaced || self.file.is_stale(),
        }
    }

    /// Counts the lines of the next part of the file.
    fn count(&mut self) -> Vec<Told> {
        match self.file.count_on(&self.cancel) {
            Ok(false) if self.count_told.elapsed() >= COUNTS => {
                self.count_told = Instant::now();
                vec![Told::Facts(self.facts())]
            }
            Ok(false) => Vec::new(),
            Ok(true) if self.counted => Vec::new(),
            Ok(true) => {
                self.counted = true;
                vec![Told::Facts(self.facts())]
            }
            Err(error) => {
                // A line that was to be gone to is not reached any more.
                self.counted = true;
                let read = self.rows.take();
                vec![Told::Failed(error, read.map(|read| read.number))]
            }
        }
    }

    /// The rows `read` asks for; `None` while the line it asks for is not counted up to.
    fn page(&mut self, read: ReadRows) -> Result<Option<Told>, TextError> {
        let from = match read.place {
            Place::Row(at) => Spot::Row(at),
            Place::Byte(at) => Spot::Byte(at),
            Place::End => Spot::Row(self.file.end()),
            Place::Line(line) => match self.file.line_start(line)? {
                Some(at) => Spot::Row(at),
                None if !self.file.is_counted() => return Ok(None),
                None => {
                    let last = self.file.line_start(self.file.lines())?;
                    Spot::Row(last.unwrap_or(self.file.start()))
                }
            },
        };
        let after = match from {
            Spot::Row(at) if at >= self.file.end() => Vec::new(),
            from => self.file.rows(from, read.around + 1)?,
        };
        let first = after.first().map_or(self.file.end(), |row| row.start);
        let mut rows = self.file.rows_before(first, read.around)?;
        // Past the end the last row is the one.
        let at = rows.len() - usize::from(after.is_empty() && !rows.is_empty());
        rows.extend(after);
        self.file.tell(&mut rows)?;
        Ok(Some(Told::Rows {
            number: read.number,
            rows,
            at,
            facts: self.facts(),
        }))
    }

    /// The text from `from` to `to`, as the file has it: with its tabs and the ends of its lines.
    fn text(&mut self, from: Point, to: Point) -> Result<String, TextError> {
        let end = self.file.end();
        let row_at = |file: &mut TextFile, at: u64| {
            let rows = if at < end {
                file.rows(Spot::Row(at), 1)?
            } else {
                Vec::new()
            };
            let text = rows.into_iter().next().map(|row| row.text);
            Ok::<String, TextError>(text.unwrap_or_default())
        };
        if from.row == to.row {
            let row = row_at(&mut self.file, from.row)?;
            return Ok(row.get(from.at..to.at).unwrap_or_default().to_owned());
        }
        let mut text = self.file.text(from.row, to.row, &self.cancel)?;
        if from.at > 0 {
            text = text.get(from.at..).unwrap_or_default().to_owned();
        }
        if to.at > 0 {
            let row = row_at(&mut self.file, to.row)?;
            text.push_str(row.get(..to.at).unwrap_or(&row));
        }
        Ok(text)
    }
}

impl std::fmt::Debug for OpenText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenText").finish_non_exhaustive()
    }
}

/// Where a search is.
#[derive(Clone, Copy, Debug)]
enum Stage {
    /// Looking for the nearest place before its start, in what comes before this row, which is
    /// the one it began in or one before that.
    Back(u64),
    /// Nothing was before it: looking for the last place of the file, before this row.
    BackFromEnd(u64),
    /// From this row on to the end of the file.
    On(u64),
    /// From this row on, round from the start of the file to where the search began.
    Round(u64),
}

/// A search that is going on.
#[derive(Debug)]
struct Looking {
    search: Search,
    stage: Option<Stage>,
    /// The places in the row where the search began that come before it: the last ones it tells.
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

    /// Whether `hit` comes after the start of the search, not round the end of the file.
    fn is_after(&self, hit: &Hit) -> bool {
        let (hit, from) = (Point::of(hit), self.search.from);
        if self.search.past {
            hit > from
        } else {
            hit >= from
        }
    }

    /// The next part of the file; gives what was found once there is something to tell.
    fn step(
        &mut self,
        file: &mut TextFile,
        cancel: &CancelToken,
    ) -> Result<Option<Hits>, TextError> {
        let from = self.search.from;
        let stage = match self.stage {
            Some(stage) => stage,
            None if self.search.back => {
                // The row the search begins in is looked at first, up to there. What comes before
                // it is cut into rows that end where it begins, also in a line that is not counted.
                let hits = if from.at > 0 && from.row < file.end() {
                    let next = file
                        .rows(Spot::Row(from.row), 1)?
                        .first()
                        .map(|row| row.next);
                    let next = next.unwrap_or(file.end());
                    file.hits_on(&self.search.pattern, from.row, next, cancel)?
                        .0
                } else {
                    Vec::new()
                };
                if let Some(hit) = hits.iter().rev().find(|hit| hit.at < from.at) {
                    self.begin_at(hit);
                    return Ok(None);
                }
                Stage::Back(from.row)
            }
            None => Stage::On(from.row),
        };
        match stage {
            Stage::Back(until) => {
                let (hits, start) = file.hits_back(&self.search.pattern, until, cancel)?;
                if let Some(hit) = hits.last() {
                    self.begin_at(hit);
                } else if start <= file.start() {
                    self.stage = Some(Stage::BackFromEnd(file.end()));
                } else {
                    self.stage = Some(Stage::Back(start));
                }
                Ok(None)
            }
            Stage::BackFromEnd(until) => {
                let (hits, start) = file.hits_back(&self.search.pattern, until, cancel)?;
                if let Some(hit) = hits.last() {
                    self.begin_at(hit);
                } else if start <= from.row {
                    return Ok(Some(self.tell(Some(Ended::All))));
                } else {
                    self.stage = Some(Stage::BackFromEnd(start));
                }
                Ok(None)
            }
            Stage::On(at) => {
                let at = at.max(file.start());
                let (mut hits, next) = file.hits_on(&self.search.pattern, at, u64::MAX, cancel)?;
                self.stage = Some(Stage::On(next));
                let before = hits.iter().take_while(|hit| !self.is_after(hit)).count();
                self.own.extend(hits.drain(..before));
                if let Some(enough) = self.keep(hits) {
                    return Ok(Some(enough));
                }
                if next < file.end() {
                    return Ok(self.tell_some());
                }
                // What was found so far is told apart from what comes round.
                let found = (!self.held.is_empty()).then(|| self.tell(None));
                self.stage = Some(Stage::Round(file.start()));
                Ok(found)
            }
            Stage::Round(at) => {
                let (mut hits, next) = if at < from.row {
                    file.hits_on(&self.search.pattern, at, from.row, cancel)?
                } else {
                    (Vec::new(), at)
                };
                self.stage = Some(Stage::Round(next));
                let is_round = next >= from.row || next >= file.end();
                if is_round {
                    hits.append(&mut self.own);
                }
                if let Some(enough) = self.keep(hits) {
                    return Ok(Some(enough));
                }
                if is_round {
                    return Ok(Some(self.tell(Some(Ended::All))));
                }
                Ok(self.tell_some())
            }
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
