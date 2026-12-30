//! What the window that compares two folders does (SYNC-01 to SYNC-04): the comparison it waits for,
//! the way chosen, what the user changed of it, and what is to be told or asked before a job makes the
//! folders alike. The table is [`table::Table`]'s. Nothing here reads a disk: [`CompareEffect`] says
//! what others are to do.

use std::sync::Arc;

use rf_core::VPath;
use rf_jobs::{JobId, JobReport, JobSpec, JobState, Outcome, SyncedBy, UndoRecord};
use rf_sync::{Choice, Compared, Mode, Offers, Plan, Refused, Side, Stage, Sums, Work};

use crate::keys::CompareKey;

pub mod table;

pub use table::{Kind, Line, Shows, Table, Way};

/// Two folders, and what is known of them.
#[derive(Debug)]
pub struct Comparing {
    left: VPath,
    right: VPath,
    /// Files of one size are read and compared byte by byte.
    content: bool,
    mode: Mode,
    shows: Shows,
    /// What gives way and what is deleted goes to the trash, where there is one.
    keeps: bool,
    now: Now,
    table: Option<Table>,
    /// The last table, once it shows no more: the next one takes what the user chose from it.
    last: Option<Table>,
    /// Another number for each table, and for none.
    number: u64,
    question: Option<Question>,
    note: Option<Note>,
}

/// What the window waits for.
#[derive(Debug, Default)]
pub enum Now {
    /// Nothing: the table is what the last comparison found.
    #[default]
    Still,
    Comparing(Stage),
    /// The comparison was stopped before its end.
    Stopped,
    Refused(Refused),
    /// What the job has to do is being put together.
    Planning,
    /// The job makes the folders alike, `done` of 1 so far; its number, once it has one.
    Syncing {
        job: Option<JobId>,
        done: f32,
        state: JobState,
    },
}

/// What the window says for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// So many rows for which the user had chosen go by the way chosen again.
    ChoicesGone(usize),
    /// So many of them do since they are not what they were.
    ChoicesLost(usize),
    /// The job did everything.
    Done,
    /// It could not do so many items.
    Failed(usize),
    Cancelled,
    /// Of what is picked nothing can be done that way.
    NotPossible,
}

/// What is asked before a job that takes something away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Question {
    /// So many items are deleted on the left side and on the right one.
    pub deletes: [u64; 2],
    /// Of each side whether it loses more than half of what it has.
    pub most: [bool; 2],
    /// So many items are gone for good: deleted, or replaced by others, with no trash that keeps them.
    pub for_good: u64,
    /// There is no trash, though the user wants one: that is why.
    pub no_trash: bool,
    /// So many items that something happens to are of a kind the table does not show.
    pub hidden: u64,
}

impl Question {
    /// Whether more is at stake than what is chosen every day.
    pub fn is_grave(&self) -> bool {
        self.for_good > 0 || self.most != [false; 2]
    }

    fn is_needed(&self) -> bool {
        self.deletes != [0; 2] || self.for_good > 0 || self.hidden > 0
    }
}

/// What the window asks of others.
#[derive(Debug)]
pub enum CompareEffect {
    /// To compare the folders, in place of the comparison under way.
    Compare(Request),
    /// To stop that.
    Stop,
    /// To put together what `plan` does.
    Work {
        compared: Arc<Compared>,
        plan: Plan,
    },
    Submit(Asked),
    Cancel(JobId),
    /// To show the item in the panes: where it is on each side.
    Show([Option<VPath>; 2]),
    /// To open the menu of what is picked.
    Menu,
    Close,
}

/// What to compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub left: VPath,
    pub right: VPath,
    pub content: bool,
    pub mode: Mode,
}

/// What a job is to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub left: VPath,
    pub right: VPath,
    pub work: Work,
    pub trash: [bool; 2],
}

impl Comparing {
    /// The comparison of `left` and `right`, which has to be made first.
    pub fn new(left: VPath, right: VPath) -> (Comparing, Vec<CompareEffect>) {
        let mut comparing = Comparing {
            left,
            right,
            content: false,
            mode: Mode::default(),
            shows: Shows::default(),
            keeps: true,
            now: Now::Still,
            table: None,
            last: None,
            number: 1,
            question: None,
            note: None,
        };
        let effects = comparing.again();
        (comparing, effects)
    }

    /// `left` and `right` are the folders from now on, and all else is as in a new window. The window
    /// stays as it is when it has them already, and while a job is put together.
    pub fn go_to(&mut self, left: VPath, right: VPath) -> Vec<CompareEffect> {
        let turned = self.is_of(&right, &left) && matches!(self.now, Now::Syncing { .. });
        if self.is_of(&left, &right) || turned || matches!(self.now, Now::Planning) {
            return match self.now {
                Now::Stopped | Now::Refused(_) => self.again(),
                _ => Vec::new(),
            };
        }
        let (other, effects) = Comparing::new(left, right);
        let number = self.number + 1;
        *self = Comparing { number, ..other };
        effects
    }

    /// The table is another one, or there is none.
    fn set_table(&mut self, table: Option<Table>) {
        self.table = table;
        self.number += 1;
    }

    /// How the table looks: which table it is, which lines it has, and what is in them. Any of the three
    /// is another number once that is otherwise.
    pub fn look(&self) -> (u64, u64, u64) {
        let (shape, look) = self.table.as_ref().map(Table::look).unwrap_or_default();
        (self.number, shape, look)
    }

    pub fn folder(&self, side: Side) -> &VPath {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn by_content(&self) -> bool {
        self.content
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn shows(&self) -> Shows {
        self.shows
    }

    pub fn now(&self) -> &Now {
        &self.now
    }

    pub fn table(&self) -> Option<&Table> {
        self.table.as_ref()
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

    /// Whether what gives way and what is deleted goes to the trash, and whether that can be chosen:
    /// where neither side has one it cannot.
    pub fn keeps(&self) -> (bool, bool) {
        let can = self
            .table
            .as_ref()
            .is_none_or(|table| table.trash != [false; 2]);
        (self.keeps && can, can)
    }

    pub fn sums(&self) -> Sums {
        self.table.as_ref().map(Table::sums).unwrap_or_default()
    }

    /// Whether the table can be changed: not while something is under way.
    pub fn is_still(&self) -> bool {
        matches!(self.now, Now::Still) && self.table.is_some()
    }

    /// Whether the user can change what is compared and how: not while a job is put together or runs, nor
    /// while a question is open, for that is about what there is now.
    fn can_change(&self) -> bool {
        self.question.is_none() && !matches!(self.now, Now::Planning | Now::Syncing { .. })
    }

    /// Whether a job can be started.
    pub fn can_sync(&self) -> bool {
        self.is_still() && !self.sums().is_empty()
    }

    /// Whether a comparison is under way, or a job.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.now,
            Now::Comparing(_) | Now::Planning | Now::Syncing { .. }
        )
    }

    /// Compares the folders anew. What the user chose stays, where it can.
    pub fn again(&mut self) -> Vec<CompareEffect> {
        if !self.can_change() {
            return Vec::new();
        }
        self.now = Now::Comparing(Stage::Reading { items: 0 });
        vec![CompareEffect::Compare(Request {
            left: self.left.clone(),
            right: self.right.clone(),
            content: self.content,
            mode: self.mode,
        })]
    }

    /// The left folder is the right one from now on.
    pub fn swap(&mut self) -> Vec<CompareEffect> {
        if !self.can_change() {
            return Vec::new();
        }
        std::mem::swap(&mut self.left, &mut self.right);
        let before = self.table.take().or(self.last.take());
        let chosen = before.map_or(0, |table| table.chosen_by_hand());
        self.note = (chosen > 0).then_some(Note::ChoicesGone(chosen));
        self.set_table(None);
        self.again()
    }

    pub fn compare_by(&mut self, content: bool) -> Vec<CompareEffect> {
        if !self.can_change() || self.content == content {
            return Vec::new();
        }
        self.content = content;
        self.again()
    }

    /// Another way to make the folders alike: every row goes by it.
    pub fn go_by(&mut self, mode: Mode) {
        if !self.can_change() || self.mode == mode {
            return;
        }
        self.mode = mode;
        if let Some(table) = self.table.as_mut().or(self.last.as_mut()) {
            let chosen = table.chosen_by_hand();
            table.go_by(mode);
            self.note = (chosen > 0).then_some(Note::ChoicesGone(chosen));
        }
    }

    /// Shows the rows of `kind`, or leaves them out.
    pub fn show(&mut self, kind: Kind, shown: bool) {
        if self.question.is_some() {
            return;
        }
        self.shows.set(kind, shown);
        if let Some(table) = &mut self.table {
            table.show(self.shows);
        }
    }

    pub fn keep(&mut self, keeps: bool) {
        if self.can_change() {
            self.keeps = keeps;
        }
    }

    /// How far the comparison is.
    pub fn stage(&mut self, stage: Stage) {
        if matches!(self.now, Now::Comparing(_)) {
            self.now = Now::Comparing(stage);
        }
    }

    /// The comparison ended.
    pub fn told(&mut self, table: Result<Table, Refused>) {
        if !matches!(self.now, Now::Comparing(_)) {
            return;
        }
        match table {
            Ok(mut table) => {
                // It was made for what was chosen when it began.
                if table.mode() != self.mode {
                    table.go_by(self.mode);
                }
                let before = self.table.take().or(self.last.take());
                let lost = before.map_or(0, |before| table.choose_as(&before));
                if lost > 0 {
                    self.note = Some(Note::ChoicesLost(lost));
                }
                table.show(self.shows);
                self.set_table(Some(table));
                self.now = Now::Still;
            }
            Err(Refused::Cancelled) => self.stopped(),
            Err(why) => {
                self.put_away();
                self.now = Now::Refused(why);
            }
        }
    }

    /// The comparison was stopped: what the last one found may be another thing by now.
    fn stopped(&mut self) {
        self.put_away();
        self.now = Now::Stopped;
    }

    fn put_away(&mut self) {
        self.last = self.table.take().or(self.last.take());
        self.set_table(None);
    }

    /// Nothing came of what the window waited for.
    pub fn failed(&mut self) {
        match self.now {
            Now::Comparing(_) => self.stopped(),
            Now::Planning => self.now = Now::Still,
            _ => {}
        }
    }

    /// Whether what is under way can be stopped.
    pub fn can_stop(&self) -> bool {
        matches!(
            self.now,
            Now::Comparing(_) | Now::Planning | Now::Syncing { job: Some(_), .. }
        )
    }

    /// The button that stops what is under way.
    pub fn stop(&mut self) -> Vec<CompareEffect> {
        match self.now {
            Now::Comparing(_) => {
                self.stopped();
                vec![CompareEffect::Stop]
            }
            Now::Planning => {
                self.now = Now::Still;
                self.note = Some(Note::Cancelled);
                vec![CompareEffect::Stop]
            }
            Now::Syncing { job: Some(job), .. } => vec![CompareEffect::Cancel(job)],
            _ => Vec::new(),
        }
    }

    /// The button that makes the folders alike: asks first where something is taken away.
    pub fn sync(&mut self) -> Vec<CompareEffect> {
        if !self.can_sync() || !self.can_change() {
            return Vec::new();
        }
        let question = self.what_to_ask();
        if question.is_needed() {
            self.question = Some(question);
            return Vec::new();
        }
        self.go()
    }

    /// The question was answered.
    pub fn answered(&mut self, yes: bool) -> Vec<CompareEffect> {
        if self.question.take().is_none() || !yes {
            return Vec::new();
        }
        self.go()
    }

    fn go(&mut self) -> Vec<CompareEffect> {
        let Some(table) = self.table.as_ref().filter(|_| self.can_sync()) else {
            return Vec::new();
        };
        let (compared, plan) = (table.compared().clone(), table.plan().clone());
        self.note = None;
        self.now = Now::Planning;
        vec![CompareEffect::Work { compared, plan }]
    }

    fn what_to_ask(&self) -> Question {
        let Some(table) = &self.table else {
            return Question::default();
        };
        let sums = table.sums();
        let deletes = [sums.deleted_left.items(), sums.deleted_right.items()];
        let replaced = [sums.replaced_left, sums.replaced_right];
        let trash = self.trash();
        let mut question = Question {
            deletes,
            most: [0, 1].map(|at| deletes[at] * 2 > table.items()[at]),
            hidden: table.hidden_acts(),
            ..Question::default()
        };
        for at in 0..2 {
            if !trash[at] {
                question.for_good += deletes[at] + replaced[at];
                question.no_trash |= self.keeps && deletes[at] + replaced[at] > 0;
            }
        }
        question
    }

    fn trash(&self) -> [bool; 2] {
        let there = self.table.as_ref().map_or([false; 2], |table| table.trash);
        there.map(|there| there && self.keeps)
    }

    /// What the job has to do is put together, or could not be.
    pub fn planned(&mut self, work: Option<Work>) -> Vec<CompareEffect> {
        if !matches!(self.now, Now::Planning) {
            return Vec::new();
        }
        let Some(work) = work.filter(|work| !work.is_empty()) else {
            self.now = Now::Still;
            return Vec::new();
        };
        self.now = Now::Syncing {
            job: None,
            done: 0.0,
            state: JobState::Running,
        };
        vec![CompareEffect::Submit(Asked {
            left: self.left.clone(),
            right: self.right.clone(),
            work,
            trash: self.trash(),
        })]
    }

    /// The job asked for did not start: the notices of the main window say why.
    pub fn not_started(&mut self) {
        if matches!(self.now, Now::Syncing { job: None, .. }) {
            self.now = Now::Still;
        }
    }

    /// The job of `spec` started as `id`.
    pub fn job_started(&mut self, spec: &JobSpec, id: JobId) {
        let own = matches!(spec, JobSpec::Sync(sync) if self.is_of(&sync.left, &sync.right));
        if let Now::Syncing { job, .. } = &mut self.now
            && own
            && job.is_none()
        {
            *job = Some(id);
        }
    }

    pub fn job_goes_on(&mut self, id: JobId, part: f32) {
        if let Now::Syncing { job, done, .. } = &mut self.now
            && *job == Some(id)
        {
            *done = part;
        }
    }

    /// The job `id` waits, or goes on.
    pub fn job_is(&mut self, id: JobId, now: JobState) {
        if let Now::Syncing { job, state, .. } = &mut self.now
            && *job == Some(id)
        {
            *state = now;
        }
    }

    /// A job ended. The folders are compared anew once it was a sync of them, or its undo: what is asked
    /// or being compared then is of what they were.
    pub fn job_ended(&mut self, report: &JobReport) -> Vec<CompareEffect> {
        let own = matches!(self.now, Now::Syncing { job, .. } if job == Some(report.id));
        let touched = match &report.spec {
            JobSpec::Sync(sync) => {
                self.is_of(&sync.left, &sync.right) || self.is_of(&sync.right, &sync.left)
            }
            JobSpec::Undo(UndoRecord::Synced {
                steps,
                by: SyncedBy::Sync,
                ..
            }) => {
                let first = steps.iter().find_map(|step| step.paths()?.first().copied());
                first.is_some_and(|path| {
                    path.starts_with(&self.left) || path.starts_with(&self.right)
                })
            }
            _ => false,
        };
        if own {
            self.now = Now::Still;
            self.note = Some(match report.outcome {
                Outcome::Completed => Note::Done,
                Outcome::Cancelled => Note::Cancelled,
                _ => Note::Failed(report.failures.len()),
            });
        }
        let compares = matches!(self.now, Now::Comparing(_)) || self.is_still();
        if own || (touched && compares) {
            self.question = None;
            self.again()
        } else {
            Vec::new()
        }
    }

    fn is_of(&self, left: &VPath, right: &VPath) -> bool {
        (&self.left, &self.right) == (left, right)
    }

    /// What can be chosen for what is picked.
    pub fn offers(&self) -> Offers {
        if !self.is_still() || !self.can_change() {
            return Offers::default();
        }
        self.table.as_ref().map(Table::offers).unwrap_or_default()
    }

    /// Does `choice` with what is picked.
    pub fn choose(&mut self, choice: Choice) {
        if !self.is_still() || !self.can_change() {
            return;
        }
        if let Some(table) = &mut self.table
            && !table.choose(choice)
        {
            self.note = Some(Note::NotPossible);
        }
    }

    /// The table, while no question is open over it.
    fn table_to_go_in(&mut self) -> Option<&mut Table> {
        self.table.as_mut().filter(|_| self.question.is_none())
    }

    /// The row on line `line` was clicked: with `more` it is picked besides the others, with `through`
    /// all of them up to it.
    pub fn click(&mut self, line: usize, more: bool, through: bool) {
        if let Some(table) = self.table_to_go_in() {
            table.click(line, more, through);
        }
    }

    /// The right button was pressed on line `line`: what is picked stays when it is of it.
    pub fn press_for_menu(&mut self, line: usize) {
        if let Some(table) = self.table_to_go_in() {
            table.press_for_menu(line);
        }
    }

    pub fn fold(&mut self, line: usize) {
        if let Some(table) = self.table_to_go_in() {
            table.toggle_fold(line);
        }
    }

    /// Line `line` was pressed twice: a folder folds or unfolds, anything else shows in the panes.
    pub fn open(&mut self, line: usize) -> Vec<CompareEffect> {
        let Some(table) = self.table_to_go_in() else {
            return Vec::new();
        };
        if table.line(line).is_some_and(|line| line.can_fold) {
            table.toggle_fold(line);
            return Vec::new();
        }
        let places = table.places().map(CompareEffect::Show);
        places.into_iter().collect()
    }

    /// A key of the window; `page` lines show at a time.
    pub fn key(&mut self, key: CompareKey, page: usize) -> Vec<CompareEffect> {
        if self.question.is_some() {
            return Vec::new();
        }
        match key {
            CompareKey::Again => return self.again(),
            CompareKey::Sync => return self.sync(),
            CompareKey::Back if matches!(self.now, Now::Comparing(_) | Now::Planning) => {
                return self.stop();
            }
            CompareKey::Back | CompareKey::Close => return vec![CompareEffect::Close],
            CompareKey::ToRight => self.choose(Choice::ToRight),
            CompareKey::ToLeft => self.choose(Choice::ToLeft),
            CompareKey::Delete => self.choose(Choice::Delete),
            CompareKey::Skip => {
                let table = self.table.as_ref();
                let skips = table.is_some_and(Table::does_something);
                self.choose(if skips {
                    Choice::Leave
                } else {
                    Choice::Planned
                });
            }
            _ => {}
        }
        let Some(table) = &mut self.table else {
            return Vec::new();
        };
        match key {
            CompareKey::Move(way, extend) => table.go(way, extend, page),
            CompareKey::Fold => table.fold_or_leave(),
            CompareKey::Unfold => table.unfold_or_enter(),
            CompareKey::PickAll => table.pick_all(),
            CompareKey::Menu if table.has_picked() => return vec![CompareEffect::Menu],
            CompareKey::Show => {
                if let Some(places) = table.places() {
                    return vec![CompareEffect::Show(places)];
                }
            }
            _ => {}
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
