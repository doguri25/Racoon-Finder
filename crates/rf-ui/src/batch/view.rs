//! What the window shows of a [`Batch`]: its rules and the fields of the chosen one, and the table of the
//! names, whose rows are made only as they come into sight.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use rf_core::Os;
use rf_rename::{Outcome, changed};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use super::{Batch, Chosen, Draft, Field, FieldKind, Preview, own_name};
use crate::keys::{BatchKey, batch_shortcut};
use crate::{BatchField, BatchFieldKind, BatchRow, BatchRowKind, BatchRule, BatchView, words};

/// The models that the window shows through, which stay from one view of it to the next.
#[derive(Default)]
pub struct BatchModels {
    rules: Rc<VecModel<BatchRule>>,
    fields: Rc<VecModel<BatchField>>,
    rows: Rc<NameRows>,
    /// The window whose fields the models hold, and its `serial` then.
    shown: Cell<Option<(u64, i32)>>,
}

impl fmt::Debug for BatchModels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BatchModels")
            .field("rules", &self.rules.row_count())
            .field("rows", &self.rows.row_count())
            .finish_non_exhaustive()
    }
}

impl BatchModels {
    /// What the rows were made of, now that no window shows them: with very many names it takes a while
    /// to free.
    pub fn let_go(&self) -> impl Send + use<> {
        self.rows.let_go()
    }

    /// The window as `batch` is now.
    pub fn view(&self, batch: &Batch) -> BatchView {
        let wrong = |at: usize| batch.problems.iter().any(|(rule, _)| *rule == at);
        let rules = batch
            .drafts
            .iter()
            .enumerate()
            .map(|(at, draft)| BatchRule {
                title: words::rule_kind(draft.kind()).into(),
                summary: words::rule_summary(&draft.rule.act).into(),
                on: draft.rule.on,
                wrong: draft.rule.on && (draft.odd().is_some() || wrong(at)),
            });
        sync(&self.rules, rules.collect());
        let given = batch.given().is_some();
        // While the rules rest none of their fields shows.
        let draft = batch.draft().filter(|_| !given);
        let of = draft.map(Draft::fields).unwrap_or_default();
        let fields: Vec<BatchField> = draft.map_or_else(Vec::new, |draft| {
            of.iter().map(|field| field_view(draft, *field)).collect()
        });
        // Other fields, or texts that were not typed: they are made anew, and take their texts.
        let now = Some((batch.id, batch.serial));
        if self.shown.replace(now) == now {
            sync(&self.fields, fields);
        } else {
            self.fields.set_vec(fields);
        }
        self.rows.show(&batch.chosen, batch.preview.as_ref());
        let keyed = batch.cursor.and_then(|(field, at)| {
            let index = of.iter().position(|one| *one == field)?;
            Some((number(index), i32::try_from(at).unwrap_or(i32::MAX)))
        });
        let (keyed, cursor) = keyed.unwrap_or((-1, 0));
        let problem = words::batch_problem(batch);
        let counts = batch.preview.as_ref().map(|preview| preview.counts);
        let troubles = problem.is_none() && counts.is_some_and(|counts| counts.troubles > 0);
        BatchView {
            items: words::batch_items(batch.chosen.rows.len()).into(),
            rules: ModelRc::from(self.rules.clone()),
            at: number(batch.at),
            can_add: !given && batch.drafts.len() < rf_rename::MAX_RULES,
            serial: batch.serial,
            fields: ModelRc::from(self.fields.clone()),
            keyed,
            cursor,
            rows: ModelRc::from(self.rows.clone()),
            row: number(batch.row),
            warns: troubles || (problem.is_some() && (given || !batch.drafts.is_empty())),
            has_trouble: troubles,
            says: problem
                .or_else(|| counts.map(|counts| words::batch_summary(&counts)))
                .unwrap_or_default()
                .into(),
            ok_enabled: batch.takes_apply(),
            given,
            note: if given {
                words::batch_given(&batch_shortcut(BatchKey::Edit, Os::CURRENT)).into()
            } else {
                SharedString::new()
            },
            editing: batch.editing.as_ref().map_or(-1, |field| number(field.row)),
            opened: batch.opened,
            edit_text: batch
                .editing
                .as_ref()
                .map_or("", |field| &field.text)
                .into(),
            edit_end: batch.editing.as_ref().map_or(0, |field| number(field.end)),
        }
    }
}

fn number(at: usize) -> i32 {
    i32::try_from(at).unwrap_or(i32::MAX)
}

/// `field` of `draft` as the window shows it.
fn field_view(draft: &Draft, field: Field) -> BatchField {
    let (kind, choices) = match field.kind() {
        FieldKind::Text => (BatchFieldKind::Text, 0),
        FieldKind::Number => (BatchFieldKind::Number, 0),
        FieldKind::Variables => (BatchFieldKind::Variables, 0),
        FieldKind::Choice(count) => (BatchFieldKind::Choice, count),
        FieldKind::Flag => (BatchFieldKind::Flag, 0),
    };
    let choices: Vec<SharedString> = (0..choices)
        .map(|at| words::rule_choice(field, at).into())
        .collect();
    BatchField {
        kind,
        label: words::rule_field(field, draft.kind()).into(),
        hint: words::rule_hint(field).into(),
        text: draft.text(field).into(),
        choices: ModelRc::from(choices.as_slice()),
        wide: field == Field::Letters,
        chosen: number(draft.choice(field)),
        on: draft.is_on(field),
        wrong: draft.is_odd(field),
    }
}

/// `model` has `rows` now; its elements stay where a row only changes.
fn sync<T: Clone + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (at, row) in rows.into_iter().enumerate() {
        model.set_row_data(at, row);
    }
}

/// The names as they are, and as they will be: a row is made as it comes into sight, however many
/// there are.
#[derive(Default)]
struct NameRows {
    chosen: RefCell<Option<Arc<Chosen>>>,
    preview: RefCell<Option<Arc<Preview>>>,
    notify: ModelNotify,
}

impl NameRows {
    fn let_go(&self) -> (Option<Arc<Chosen>>, Option<Arc<Preview>>) {
        let held = (self.chosen.take(), self.preview.take());
        self.notify.reset();
        held
    }

    fn show(&self, chosen: &Arc<Chosen>, preview: Option<&Arc<Preview>>) {
        let same = |held: &Option<Arc<Preview>>| match (held, preview) {
            (Some(held), Some(now)) => Arc::ptr_eq(held, now),
            (None, None) => true,
            _ => false,
        };
        let items = self.chosen.borrow().as_ref() == Some(chosen);
        if items && same(&self.preview.borrow()) {
            return;
        }
        *self.chosen.borrow_mut() = Some(Arc::clone(chosen));
        *self.preview.borrow_mut() = preview.cloned();
        if !items {
            self.notify.reset();
            return;
        }
        // The rows in sight stay and take what is new: an answer between the two clicks of a double
        // click would else put another row below the second. The others are not looked at.
        for at in 0..chosen.rows.len() {
            self.notify.row_changed(at);
        }
    }
}

impl Model for NameRows {
    type Data = BatchRow;

    fn row_count(&self) -> usize {
        let chosen = self.chosen.borrow();
        chosen.as_ref().map_or(0, |chosen| chosen.rows.len())
    }

    fn row_data(&self, at: usize) -> Option<BatchRow> {
        let chosen = self.chosen.borrow();
        let name = own_name(chosen.as_ref()?.rows.get(at)?).to_string_lossy();
        let preview = self.preview.borrow();
        let Some(row) = preview.as_ref().and_then(|preview| preview.rows.get(at)) else {
            // The worker has not answered yet.
            return Some(BatchRow {
                from: name.as_ref().into(),
                ..BatchRow::default()
            });
        };
        let (before, part, after) = match &row.outcome {
            Outcome::New(new) | Outcome::Bare(new) => {
                let (_, other) = changed(&name, new);
                (&new[..other.start], &new[other.clone()], &new[other.end..])
            }
            Outcome::TooLong | Outcome::Reading => ("", "", ""),
            Outcome::Same | Outcome::Lacks(_) | Outcome::NotText => (&*name, "", ""),
        };
        Some(BatchRow {
            from: name.as_ref().into(),
            before: before.into(),
            part: part.into(),
            after: after.into(),
            note: words::batch_row_note(row).into(),
            kind: match (&row.trouble, &row.outcome) {
                (Some(_), _) => BatchRowKind::Trouble,
                (None, Outcome::New(_) | Outcome::Bare(_) | Outcome::TooLong) => {
                    BatchRowKind::Changed
                }
                (None, Outcome::Same) => BatchRowKind::Same,
                (None, Outcome::Lacks(_) | Outcome::NotText) => BatchRowKind::Lacks,
                (None, Outcome::Reading) => BatchRowKind::Reading,
            },
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
