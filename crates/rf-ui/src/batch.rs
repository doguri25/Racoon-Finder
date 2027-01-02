//! The window that gives many items new names (REN-01 to REN-06): the rules it holds and how they are
//! changed, and what is known of what they make of the names. A worker works that out
//! ([`plan`], `controller::batch`) each time the rules change; what it finds shows only while it is of
//! the rules as they are, and one job gives the names (`JobSpec::RenameMany`). Names that were worked out
//! elsewhere ([`Given`]) can take the place of the rules, and are changed by hand.

mod form;
mod given;
mod plan;
mod view;

use std::sync::Arc;

use rf_rename::{MAX_RULES, Problem, Rule, Variable};

pub use form::{Draft, Field, FieldKind, RuleKind};
pub use given::{Editing, Given, Source};
pub use plan::{
    Chosen, Counts, Look, Planned, Preview, RowPlan, Trouble, own_name, plan, plan_given,
};
pub use view::BatchModels;

/// The most lists of rules that are kept by name.
pub const MAX_PRESETS: usize = 50;

/// The window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    /// Another number for each window.
    pub id: u64,
    /// The pane it was opened in, which selects the items once they have their names.
    pub side: usize,
    pub chosen: Arc<Chosen>,
    /// The rules, or names that came whole: then nothing changes the rules.
    pub source: Source,
    /// The rules, in the order they are followed.
    pub drafts: Vec<Draft>,
    /// The rule whose fields show.
    pub at: usize,
    /// Another number for each time the fields are to take their texts from here: for another rule, or
    /// what the user did not type.
    pub serial: i32,
    /// The field that takes the keys then, and where in its text the cursor goes.
    pub cursor: Option<(Field, usize)>,
    /// The rules that cannot be followed, by their places.
    pub problems: Vec<(usize, Problem)>,
    /// The number of the rules (or of the names that came whole) as they are, and of those that the
    /// worker answered for last.
    pub number: u64,
    pub answered: u64,
    /// What it found last, of these rules or of earlier ones.
    pub preview: Option<Arc<Preview>>,
    /// 적용 was chosen before the worker's answer.
    pub confirming: bool,
    /// No worker could answer for the rules as they are.
    pub failed: bool,
    /// The name of the list of rules that these were taken from.
    pub preset: Option<String>,
    /// The row of the table that the keys are on.
    pub row: usize,
    /// The row whose name is written by hand now.
    pub editing: Option<Editing>,
    /// Another number for each time the field of a row opens.
    pub opened: i32,
}

impl Batch {
    /// The window number `id` for the items `chosen` in pane `side`, with one rule that finds a text.
    pub fn new(id: u64, side: usize, chosen: Chosen) -> Batch {
        Batch {
            id,
            side,
            chosen: Arc::new(chosen),
            source: Source::Rules,
            drafts: vec![Draft::new(Rule::new(RuleKind::Replace.fresh()))],
            at: 0,
            serial: 1,
            cursor: Some((Field::Find, 0)),
            problems: Vec::new(),
            number: 1,
            answered: 0,
            preview: None,
            confirming: false,
            failed: false,
            preset: None,
            row: 0,
            editing: None,
            opened: 0,
        }
    }

    pub fn rules(&self) -> Vec<Rule> {
        self.drafts.iter().map(|draft| draft.rule.clone()).collect()
    }

    /// The rule whose fields show.
    pub fn draft(&self) -> Option<&Draft> {
        self.drafts.get(self.at)
    }

    /// The field at `at` of those that show.
    pub fn field(&self, at: usize) -> Option<Field> {
        self.draft()?.fields().get(at).copied()
    }

    /// Whether what shows is of the rules as they are.
    pub fn is_current(&self) -> bool {
        self.answered == self.number
    }

    /// The first number field of a rule that is on whose text is no number of its own, with the least
    /// and the most it takes, and the place of the rule.
    pub fn odd(&self) -> Option<(usize, Field, u32, u32)> {
        if self.given().is_some() {
            return None;
        }
        self.drafts.iter().enumerate().find_map(|(at, draft)| {
            let (field, least, most) = draft.odd().filter(|_| draft.rule.on)?;
            Some((at, field, least, most))
        })
    }

    /// Whether 적용 gives every item that is to have a new name that name.
    pub fn can_apply(&self) -> bool {
        self.is_ready(false)
    }

    /// Whether nothing is in the way of 적용 but that the folders are not looked at yet.
    fn only_looks(&self) -> bool {
        self.is_ready(true)
    }

    fn is_ready(&self, looking: bool) -> bool {
        self.is_current()
            && self.problems.is_empty()
            && self.odd().is_none()
            && self.preview.as_ref().is_some_and(|preview| {
                let counts = &preview.counts;
                let clear = counts.troubles == 0 && counts.reading == 0;
                counts.changes > 0 && clear && counts.looking == looking
            })
    }

    /// Whether 적용 can be chosen: it can be applied, or may be once the worker has answered, also for the
    /// name that is being written.
    pub fn takes_apply(&self) -> bool {
        let waits = !self.is_current() || self.is_written() || self.only_looks();
        self.can_apply() || (waits && !self.confirming && self.odd().is_none())
    }

    /// The rules changed, or the names: the worker is to answer again.
    pub fn asks_again(&mut self) {
        self.number += 1;
        self.confirming = false;
        self.failed = false;
    }

    /// The fields take their texts from here, and `cursor` the keys.
    fn refill(&mut self, cursor: Option<(Field, usize)>) {
        self.serial = self.serial.wrapping_add(1);
        self.cursor = cursor;
    }

    /// Shows the fields of rule `at`.
    pub fn choose(&mut self, at: usize) {
        if self.given().is_some() {
            return;
        }
        let at = at.min(self.drafts.len().saturating_sub(1));
        if at != self.at {
            self.at = at;
            self.refill(None);
        }
    }

    /// A new rule of the kind `kind` after the one whose fields show; in the place of the one the window
    /// opens with, while nothing was done with that.
    pub fn add(&mut self, kind: RuleKind) {
        if self.given().is_some() || self.drafts.len() >= MAX_RULES {
            return;
        }
        let first = Draft::new(Rule::new(RuleKind::Replace.fresh()));
        if self.drafts == [first] {
            self.drafts.clear();
        }
        let at = (self.at + 1).min(self.drafts.len());
        self.drafts.insert(at, Draft::new(Rule::new(kind.fresh())));
        self.at = at;
        let first = self.drafts[at].fields().first().copied();
        self.refill(first.map(|field| (field, usize::MAX)));
        self.asks_again();
    }

    /// Takes out the rule whose fields show; those of the one after it show then.
    pub fn remove(&mut self) {
        if self.given().is_none() && self.at < self.drafts.len() {
            self.drafts.remove(self.at);
            self.at = self.at.min(self.drafts.len().saturating_sub(1));
            self.refill(None);
            self.asks_again();
        }
    }

    /// Moves the rule whose fields show before the one above it (`up`), or after the one below.
    pub fn shift(&mut self, up: bool) {
        if self.given().is_some() {
            return;
        }
        let to = if up {
            self.at.checked_sub(1)
        } else {
            Some(self.at + 1).filter(|to| *to < self.drafts.len())
        };
        if let Some(to) = to {
            self.drafts.swap(self.at, to);
            self.at = to;
            self.asks_again();
        }
    }

    /// Turns rule `at` on or off.
    pub fn flip(&mut self, at: usize) {
        if self.given().is_some() {
            return;
        }
        if let Some(draft) = self.drafts.get_mut(at) {
            draft.rule.on = !draft.rule.on;
            self.asks_again();
        }
    }

    /// Changes the rule whose fields show; whether it has the fields it had.
    fn change(&mut self, change: impl FnOnce(&mut Draft)) {
        if self.given().is_some() {
            return;
        }
        let Some(draft) = self.drafts.get_mut(self.at) else {
            return;
        };
        let before = draft.clone();
        change(draft);
        if *draft == before {
            return;
        }
        if draft.fields() != before.fields() {
            self.refill(None);
        }
        self.asks_again();
    }

    /// The text of `field` is `text` now, as the user typed it.
    pub fn type_text(&mut self, field: Field, text: &str) {
        self.change(|draft| draft.set_text(field, text));
    }

    pub fn choose_of(&mut self, field: Field, at: usize) {
        self.change(|draft| draft.choose(field, at));
    }

    pub fn flip_box(&mut self, field: Field) {
        self.change(|draft| draft.flip(field));
    }

    /// Puts `variable` into the text field above the one that offers them, at byte `offset` of its
    /// text, and the cursor after it.
    pub fn insert(&mut self, variable: Variable, offset: usize) {
        if self.given().is_some() {
            return;
        }
        let Some(draft) = self.drafts.get(self.at) else {
            return;
        };
        let fields = draft.fields();
        let above = fields.iter().position(|field| *field == Field::Variables);
        let Some(field) = above.and_then(|at| at.checked_sub(1)).map(|at| fields[at]) else {
            return;
        };
        let mut text = draft.text(field);
        let offset = (0..=offset.min(text.len()))
            .rev()
            .find(|at| text.is_char_boundary(*at))
            .unwrap_or(0);
        let written = as_offered(variable);
        text.insert_str(offset, &written);
        self.change(|draft| draft.set_text(field, &text));
        self.refill(Some((field, offset + written.len())));
    }

    /// The rules are those of the list `preset` now, or of the last window (`None`).
    pub fn take(&mut self, rules: &[Rule], preset: Option<&str>) {
        if self.given().is_some() {
            return;
        }
        self.drafts = rules.iter().cloned().map(Draft::new).collect();
        self.at = 0;
        self.preset = preset.map(str::to_owned);
        self.refill(None);
        self.asks_again();
    }

    /// The worker's answer; whether 적용 waited for it and can be done now. One of earlier rules
    /// changes nothing.
    pub fn answer(&mut self, planned: Planned) -> bool {
        if planned.id != self.id || planned.number != self.number {
            return false;
        }
        self.answered = planned.number;
        self.failed = false;
        match planned.found {
            Ok(preview) => {
                self.problems.clear();
                self.row = self.row.min(preview.rows.len().saturating_sub(1));
                self.preview = Some(Arc::new(preview));
            }
            Err(problems) => self.problems = problems,
        }
        // The next answer knows the folders.
        if self.only_looks() {
            return false;
        }
        std::mem::take(&mut self.confirming) && self.can_apply()
    }

    /// The keys go to row `at` of the table. What was written in a row is taken.
    pub fn go_to_row(&mut self, at: usize) {
        self.finish_edit();
        self.row = at.min(self.chosen.rows.len().saturating_sub(1));
    }

    /// The keys go to the next row of the table that has something in its way.
    pub fn go_to_trouble(&mut self) {
        self.finish_edit();
        let Some(preview) = &self.preview else {
            return;
        };
        let at = preview.rows.get(self.row);
        let here = at.is_some_and(|row| row.trouble.is_some());
        let from = (here || self.row > 0).then_some(self.row);
        if let Some(row) = preview.next_trouble(from) {
            self.row = row;
        }
    }
}

/// `variable` as it is put into a field: a number and a date with the way they are written, which the
/// user can change there.
pub fn as_offered(variable: Variable) -> String {
    let word = variable.word();
    match variable {
        Variable::Number => format!("{{{word}:001}}"),
        Variable::Modified | Variable::Created | Variable::Taken => {
            format!("{{{word}:yyyy-MM-dd}}")
        }
        _ => format!("{{{word}}}"),
    }
}
