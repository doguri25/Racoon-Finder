//! What the window that finds duplicate files does (DUP-01 to DUP-03): where it looks and for what, the
//! search it waits for, which of the files are to go, and what is to be asked before a job takes them
//! away. The table is [`table::Table`]'s. Nothing here reads a disk: [`DupsEffect`] says what others are
//! to do.

use rf_core::{Attributes, Entry, EntryKind, VPath};
use rf_jobs::{DedupeAct, JobId, JobReport, JobSpec, JobState, Outcome};
use rf_preview::media::MediaKind;
use rf_sync::dups::{By, File, Keep, Refused, Stage};
use rf_vfs::VisibilityFilter;

use crate::keys::DupsKey;
use crate::preview::{
    Ask, DocumentPreview, Drawer, PreviewContent, PreviewRequest, Previewed, reads_well,
};
use crate::state::PreviewShown;

mod places;
pub mod table;

pub use table::{Asked, Chosen, Head, Line, Sums, Table, Way};

/// The sizes below which files are left out, to choose from: all files, all but the empty ones, and so on.
pub const LEAST: [u64; 6] = [0, 1, 100 << 10, 1 << 20, 10 << 20, 100 << 20];

/// Where to look for duplicates, and what is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    pub folders: Vec<VPath>,
    pub by: By,
    /// Files smaller than this are left out.
    pub least: u64,
    /// The folders of the system and the insides of programs are looked through too.
    pub everything: bool,
}

/// The search, and what is known of it.
#[derive(Debug)]
pub struct Duplicates {
    terms: Terms,
    now: Now,
    /// What the last search found, and by which terms.
    found: Option<(Terms, Table)>,
    /// Another number for each table, and for none.
    number: u64,
    question: Option<Question>,
    note: Option<Note>,
    /// The window has room for the preview.
    roomy: bool,
    preview: Option<Shown>,
    /// The number of the last preview asked for.
    asked_for: u64,
}

/// The file that the preview shows.
#[derive(Debug)]
struct Shown {
    path: VPath,
    entry: Entry,
    generation: u64,
    content: Option<PreviewContent>,
    /// What the first answer left out was asked for.
    is_rest: bool,
}

/// What the window waits for.
#[derive(Debug, Default)]
pub enum Now {
    /// Nothing.
    #[default]
    Still,
    Finding(Stage),
    /// The search was stopped, and there is no table of one before it.
    Stopped,
    Refused(Refused),
    /// What the job has to do is being put together.
    Gathering(Act),
    /// The job runs, `done` of 1 so far; its number, once it has one.
    Working {
        act: Act,
        job: Option<JobId>,
        done: f32,
        state: JobState,
    },
}

/// What is done to the chosen files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Trash,
    /// Each is a hard link to the one that stays from then on.
    Link,
    Move(VPath),
}

/// What the window says for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// The last file of a group cannot go.
    OneStays,
    /// So many files were chosen by the rule.
    Chosen(usize),
    /// Nothing is chosen, or nothing that this can be done to.
    NothingToDo,
    /// No chosen file is on a disk with a trash.
    NoTrash,
    /// No chosen file can be a hard link to one that stays.
    NoLinks,
    /// Every chosen file is in that folder already.
    AllThere,
    /// No folder is added while something is under way.
    Busy,
    /// Nor while something is asked.
    Asked,
    Stopped,
    Done,
    /// It could not do so many files.
    Failed(usize),
    Cancelled,
}

/// What is asked before a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub act: Act,
    pub files: usize,
    pub bytes: u64,
    /// So many chosen files stay, for it cannot be done to them.
    pub left: usize,
    /// What the files have in common: they may differ in what is in them.
    pub by: By,
}

/// What the window asks of others.
#[derive(Debug)]
pub enum DupsEffect {
    /// To look for duplicates, in the place of the search under way.
    Find(Terms),
    /// To stop that, or what is being put together.
    Stop,
    /// To put together what `act` does to what is chosen.
    Gather {
        chosen: Box<Chosen>,
        act: Act,
    },
    Submit(Asked),
    Cancel(JobId),
    Preview(PreviewRequest),
    StopPreview,
    /// To show the file in the active pane.
    Show(VPath),
    /// To open the menu of the line the keys are on.
    Menu,
    Close,
}

impl Duplicates {
    /// A search in `folders` that has not begun.
    pub fn new(folders: Vec<VPath>) -> Duplicates {
        let mut dups = Duplicates {
            terms: Terms {
                folders: Vec::new(),
                by: By::Content,
                least: 1,
                everything: false,
            },
            now: Now::Still,
            found: None,
            number: 1,
            question: None,
            note: None,
            roomy: false,
            preview: None,
            asked_for: 0,
        };
        dups.add(folders);
        dups
    }

    pub fn terms(&self) -> &Terms {
        &self.terms
    }

    pub fn now(&self) -> &Now {
        &self.now
    }

    pub fn table(&self) -> Option<&Table> {
        self.found.as_ref().map(|(_, table)| table)
    }

    /// The folders that were looked in for the table, each with where its files are: one that was chosen by
    /// a link may be in another one. None while there is no table.
    pub fn found_in(&self) -> Vec<(&VPath, &VPath)> {
        let found = self.found.as_ref();
        let folders = found.map(|(terms, table)| terms.folders.iter().zip(&table.dups().folders));
        folders.into_iter().flatten().collect()
    }

    fn table_mut(&mut self) -> Option<&mut Table> {
        self.found.as_mut().map(|(_, table)| table)
    }

    pub fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    pub fn note(&self) -> Option<Note> {
        self.note
    }

    pub fn note_seen(&mut self) {
        self.note = None;
    }

    /// How the table looks: which table it is, which lines it has, and what is in them. Any of the three
    /// is another number once that is otherwise.
    pub fn looks(&self) -> (u64, u64, u64) {
        let (shape, look) = self.table().map(Table::looks).unwrap_or_default();
        (self.number, shape, look)
    }

    /// Whether the table was found by other terms than those chosen now.
    pub fn is_outdated(&self) -> bool {
        let terms = self.found.as_ref().map(|(terms, _)| terms);
        terms.is_some_and(|terms| *terms != self.terms)
    }

    /// Whether nothing is under way or asked: the terms can be changed, and a search begun.
    pub fn can_change(&self) -> bool {
        self.question.is_none() && matches!(self.now, Now::Still | Now::Stopped | Now::Refused(_))
    }

    pub fn can_find(&self) -> bool {
        self.can_change() && !self.terms.folders.is_empty()
    }

    /// Whether a search is under way, or a job.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.now,
            Now::Finding(_) | Now::Gathering(_) | Now::Working { .. }
        )
    }

    /// Whether what is under way can be stopped.
    pub fn can_stop(&self) -> bool {
        matches!(
            self.now,
            Now::Finding(_) | Now::Gathering(_) | Now::Working { job: Some(_), .. }
        )
    }

    /// Whether something can be done to what is chosen.
    pub fn can_act(&self) -> bool {
        self.can_change() && self.table().is_some_and(|table| table.sums().going > 0)
    }

    /// Whether a file can be a hard link to another of its group: only when both are known to be alike.
    pub fn can_link(&self) -> bool {
        self.can_act() && self.table().is_some_and(|table| table.by() == By::Content)
    }

    /// `folders` are looked in too.
    pub fn add(&mut self, folders: Vec<VPath>) {
        let new = folders
            .into_iter()
            .filter(|folder| !self.terms.folders.contains(folder));
        let new: Vec<VPath> = new.collect();
        if new.is_empty() {
            return;
        }
        if !self.can_change() {
            let asks = self.question.is_some();
            self.note = Some(if asks { Note::Asked } else { Note::Busy });
            return;
        }
        for folder in new {
            // It may have come twice.
            if !self.terms.folders.contains(&folder) {
                self.terms.folders.push(folder);
            }
        }
        self.terms_changed();
    }

    /// The folder `at` is looked in no longer.
    pub fn remove(&mut self, at: usize) {
        if self.can_change() && at < self.terms.folders.len() {
            self.terms.folders.remove(at);
            self.terms_changed();
        }
    }

    pub fn find_by(&mut self, by: By) {
        if self.can_change() {
            self.terms.by = by;
            self.terms_changed();
        }
    }

    pub fn leave_out_below(&mut self, least: u64) {
        if self.can_change() {
            self.terms.least = least;
            self.terms_changed();
        }
    }

    pub fn look_everywhere(&mut self, everything: bool) {
        if self.can_change() {
            self.terms.everything = everything;
            self.terms_changed();
        }
    }

    /// Why there is no table is of the terms before.
    fn terms_changed(&mut self) {
        if matches!(self.now, Now::Stopped | Now::Refused(_)) {
            self.now = Now::Still;
        }
    }

    /// Looks for duplicates. What the last search found shows until this one has an end.
    pub fn find(&mut self) -> Vec<DupsEffect> {
        if !self.can_find() {
            return Vec::new();
        }
        self.note = None;
        self.now = Now::Finding(Stage::Reading { items: 0 });
        vec![DupsEffect::Find(self.terms.clone())]
    }

    /// How far the search is.
    pub fn stage(&mut self, stage: Stage) {
        if matches!(self.now, Now::Finding(_)) {
            self.now = Now::Finding(stage);
        }
    }

    /// The search ended.
    pub fn told(&mut self, table: Result<Table, Refused>) {
        if !matches!(self.now, Now::Finding(_)) {
            return;
        }
        match table {
            Ok(table) => {
                self.set_found(Some((self.terms.clone(), table)));
                self.now = Now::Still;
            }
            Err(Refused::Cancelled) => self.stopped(),
            Err(why) => {
                self.set_found(None);
                self.now = Now::Refused(why);
            }
        }
    }

    fn set_found(&mut self, found: Option<(Terms, Table)>) {
        self.found = found;
        self.number += 1;
    }

    /// The search was stopped. What the last one found stays: before anything happens to a file, the job
    /// looks whether it is what it was.
    fn stopped(&mut self) {
        if self.found.is_some() {
            self.now = Now::Still;
            self.note = Some(Note::Stopped);
        } else {
            self.now = Now::Stopped;
        }
    }

    /// Nothing came of what the window waited for.
    pub fn failed(&mut self) {
        match self.now {
            Now::Finding(_) => self.stopped(),
            Now::Gathering(_) => self.now = Now::Still,
            _ => {}
        }
    }

    /// The button that stops what is under way.
    pub fn stop(&mut self) -> Vec<DupsEffect> {
        match self.now {
            Now::Finding(_) => {
                self.stopped();
                vec![DupsEffect::Stop]
            }
            Now::Gathering(_) => {
                self.now = Now::Still;
                self.note = Some(Note::Cancelled);
                vec![DupsEffect::Stop]
            }
            Now::Working { job: Some(job), .. } => vec![DupsEffect::Cancel(job)],
            _ => Vec::new(),
        }
    }

    /// Asks whether to do `act` to what is chosen, or says why it cannot be done.
    pub fn ask(&mut self, act: Act) {
        let Some((_, table)) = self.found.as_ref().filter(|_| self.can_act()) else {
            if self.can_change() {
                self.note = Some(Note::NothingToDo);
            }
            return;
        };
        let sums = table.sums();
        let (files, bytes, left) = match &act {
            Act::Trash => table.reach(DedupeAct::Trash),
            Act::Link if table.by() == By::Content => table.reach(DedupeAct::Link),
            Act::Link => (0, 0, sums.going),
            Act::Move(to) => table.reach_to(to),
        };
        if files == 0 {
            self.note = Some(match act {
                Act::Trash => Note::NoTrash,
                Act::Link => Note::NoLinks,
                Act::Move(_) => Note::AllThere,
            });
            return;
        }
        self.question = Some(Question {
            act,
            files,
            bytes,
            left,
            by: table.by(),
        });
    }

    /// The question was answered.
    pub fn answered(&mut self, yes: bool) -> Vec<DupsEffect> {
        let Some(question) = self.question.take().filter(|_| yes) else {
            return Vec::new();
        };
        let Some(table) = self.table().filter(|_| self.can_act()) else {
            return Vec::new();
        };
        let chosen = Box::new(table.chosen().clone());
        let act = question.act;
        self.note = None;
        self.now = Now::Gathering(act.clone());
        vec![DupsEffect::Gather { chosen, act }]
    }

    /// What the job has to do is put together, or could not be.
    pub fn gathered(&mut self, asked: Option<Asked>) -> Vec<DupsEffect> {
        let Now::Gathering(act) = &self.now else {
            return Vec::new();
        };
        let act = act.clone();
        let Some(asked) = asked.filter(|asked| !asked.is_empty()) else {
            self.now = Now::Still;
            self.note = Some(Note::NothingToDo);
            return Vec::new();
        };
        self.now = Now::Working {
            act,
            job: None,
            done: 0.0,
            state: JobState::Running,
        };
        vec![DupsEffect::Submit(asked)]
    }

    /// The job asked for did not start: the notices of the main window say why.
    pub fn not_started(&mut self) {
        if matches!(self.now, Now::Working { job: None, .. }) {
            self.now = Now::Still;
        }
    }

    /// The job of `spec` started as `id`.
    pub fn job_started(&mut self, spec: &JobSpec, id: JobId) {
        if let Now::Working { act, job, .. } = &mut self.now
            && job.is_none()
            && match act {
                Act::Trash | Act::Link => matches!(spec, JobSpec::Dedupe(_)),
                Act::Move(_) => matches!(spec, JobSpec::Transfer(_)),
            }
        {
            *job = Some(id);
        }
    }

    pub fn job_goes_on(&mut self, id: JobId, part: f32) {
        if let Now::Working { job, done, .. } = &mut self.now
            && *job == Some(id)
        {
            *done = part;
        }
    }

    /// The job `id` waits, or goes on.
    pub fn job_is(&mut self, id: JobId, now: JobState) {
        if let Now::Working { job, state, .. } = &mut self.now
            && *job == Some(id)
        {
            *state = now;
        }
    }

    /// A job ended. What it took away is in the table no longer, whoever asked for it; what an undo brought
    /// back is again.
    pub fn job_ended(&mut self, report: &JobReport) {
        if matches!(self.now, Now::Working { job, .. } if job == Some(report.id)) {
            self.now = Now::Still;
            self.note = Some(match report.outcome {
                Outcome::Completed => Note::Done,
                Outcome::Cancelled => Note::Cancelled,
                _ => Note::Failed(report.failures.len()),
            });
        }
        if self.table_mut().is_some_and(|table| table.follow(report)) {
            // It was of what there was.
            self.question = None;
        }
    }

    /// The table, while it can be changed.
    fn table_to_change(&mut self) -> Option<&mut Table> {
        let can = self.can_change();
        self.table_mut().filter(|_| can)
    }

    /// Line `line` was pressed; `box_too` when it was the box in it.
    pub fn press(&mut self, line: usize, box_too: bool) {
        if self.question.is_some() {
            return;
        }
        if let Some(table) = self.table_mut() {
            table.go_to(line);
        }
        if box_too {
            self.toggle(line);
        }
    }

    fn toggle(&mut self, line: usize) {
        if let Some(table) = self.table_to_change()
            && !table.toggle(line)
        {
            self.note = Some(Note::OneStays);
        }
    }

    /// Of each group only what `keep` says stays.
    pub fn keep(&mut self, keep: &Keep) {
        if let Some(table) = self.table_to_change() {
            let going = table.keep(keep);
            self.note = Some(Note::Chosen(going));
        }
    }

    pub fn keep_all(&mut self) {
        if let Some(table) = self.table_to_change() {
            table.keep_all();
        }
    }

    /// Of its group the file the keys are on stays alone.
    pub fn keep_alone(&mut self) {
        if let Some(table) = self.table_to_change()
            && let Some(line) = table.current()
        {
            table.keep_alone(line);
        }
    }

    fn current_path(&self) -> Option<&VPath> {
        let file = self.table()?.current_file()?;
        Some(&file.path)
    }

    /// The file the keys are on shows in the active pane.
    pub fn show(&self) -> Vec<DupsEffect> {
        let path = self.current_path().filter(|_| self.question.is_none());
        let path = path.cloned();
        path.map(DupsEffect::Show).into_iter().collect()
    }

    /// A key of the window; `page` lines show at a time.
    pub fn key(&mut self, key: DupsKey, page: usize) -> Vec<DupsEffect> {
        if self.question.is_some() {
            return Vec::new();
        }
        match key {
            DupsKey::Find => return self.find(),
            DupsKey::Back if self.can_stop() && !matches!(self.now, Now::Working { .. }) => {
                return self.stop();
            }
            DupsKey::Back | DupsKey::Close => return vec![DupsEffect::Close],
            DupsKey::Trash => self.ask(Act::Trash),
            DupsKey::Show => return self.show(),
            DupsKey::Menu if self.current_path().is_some() => return vec![DupsEffect::Menu],
            DupsKey::Menu => {}
            DupsKey::Move(way) => {
                if let Some(table) = self.table_mut() {
                    table.go(way, page);
                }
            }
            DupsKey::Toggle => {
                if let Some(line) = self.table().and_then(Table::current) {
                    self.toggle(line);
                }
            }
        }
        Vec::new()
    }

    /// Whether the window has room for the preview.
    pub fn has_room(&mut self, roomy: bool) {
        self.roomy = roomy;
    }

    /// The preview follows the keys: what is to be made for it, once they are on another file, or a search
    /// found that this one changed.
    pub fn follow_preview(&mut self) -> Vec<DupsEffect> {
        let table = self.table().filter(|_| self.roomy);
        let Some(file) = table.and_then(Table::current_file) else {
            let waited = self.preview.take().is_some_and(|shown| shown.waits());
            return if waited {
                vec![DupsEffect::StopPreview]
            } else {
                Vec::new()
            };
        };
        let is_shown = |shown: &Shown| {
            let entry = &shown.entry;
            shown.path == file.path && (entry.size, entry.modified) == (file.size, file.modified)
        };
        if self.preview.as_ref().is_some_and(is_shown) {
            return Vec::new();
        }
        let (path, entry) = (file.path.clone(), entry_of(file));
        let is_online = entry.attributes.contains(Attributes::OFFLINE);
        let waited = self.preview.as_ref().is_some_and(Shown::waits);
        self.asked_for += 1;
        let shown = Shown {
            path,
            entry,
            generation: self.asked_for,
            // Nothing downloads it.
            content: is_online.then_some(PreviewContent::OnlineOnly),
            is_rest: false,
        };
        let effect = if is_online {
            waited.then_some(DupsEffect::StopPreview)
        } else {
            Some(DupsEffect::Preview(shown.request(Ask::First)))
        };
        self.preview = Some(shown);
        effect.into_iter().collect()
    }

    /// Takes what was made for the preview, if it is still of the file that shows. The picture of a video or
    /// a document comes after the rest; a document that a program of the system would have to draw shows its
    /// letters, or none.
    pub fn previewed(&mut self, previewed: Previewed) -> Vec<DupsEffect> {
        let shown = self.preview.as_mut();
        let Some(shown) = shown.filter(|shown| shown.generation == previewed.generation) else {
            return Vec::new();
        };
        if shown.is_rest {
            shown.take_rest(previewed.content);
            return Vec::new();
        }
        let ask = match &previewed.content {
            PreviewContent::Media(media)
                if media.kind == MediaKind::Video
                    && media.still.is_none()
                    && shown.path.as_local().is_some() =>
            {
                Some(Ask::Still)
            }
            PreviewContent::Document(DocumentPreview::Drawn {
                by: Drawer::System, ..
            }) => Some(Ask::Page),
            PreviewContent::Document(DocumentPreview::Drawn { .. }) => {
                if reads_well(shown.entry.shown_name()) {
                    shown.is_rest = true;
                    return vec![DupsEffect::Preview(shown.request(Ask::Letters))];
                }
                shown.content = Some(PreviewContent::Plain);
                return Vec::new();
            }
            _ => None,
        };
        shown.content = Some(previewed.content);
        shown.is_rest = ask.is_some();
        let request = ask.map(|ask| DupsEffect::Preview(shown.request(ask)));
        request.into_iter().collect()
    }

    /// What the preview shows, while there is room for it.
    pub fn preview(&self) -> Option<PreviewShown<'_>> {
        self.preview.as_ref().map(|shown| PreviewShown {
            entry: &shown.entry,
            content: shown.content.as_ref(),
            generation: shown.generation,
            frame: 0,
        })
    }
}

impl Shown {
    fn waits(&self) -> bool {
        self.content.is_none() || self.is_rest
    }

    fn request(&self, ask: Ask) -> PreviewRequest {
        PreviewRequest {
            generation: self.generation,
            path: self.path.clone(),
            kind: EntryKind::File,
            filter: VisibilityFilter::default(),
            ask,
        }
    }

    fn take_rest(&mut self, rest: PreviewContent) {
        self.is_rest = false;
        match (&mut self.content, rest) {
            (Some(PreviewContent::Media(media)), PreviewContent::Image(still)) => {
                media.still = Some(still);
            }
            (
                Some(PreviewContent::Document(DocumentPreview::Drawn { picture, .. })),
                PreviewContent::Image(page),
            ) => *picture = Some(page),
            // It has no more than what it says of itself.
            (Some(PreviewContent::Media(_)), _) => {}
            (content, PreviewContent::Plain) => *content = Some(PreviewContent::Unavailable),
            (content, rest) => *content = Some(rest),
        }
    }
}

/// `file` as a list would have it, for its icon and what the preview says of it.
fn entry_of(file: &File) -> Entry {
    let name = file.path.file_name().unwrap_or_default().to_os_string();
    let mut entry = Entry::new(name, EntryKind::File);
    entry.size = file.size;
    entry.modified = file.modified;
    if file.online {
        entry.attributes |= Attributes::OFFLINE;
    }
    entry
}

#[cfg(test)]
mod tests;
