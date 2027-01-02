//! Names that were worked out elsewhere and come to the window whole, one for each of its items: they
//! take the place of the rules, which rest meanwhile, and the user changes them by hand, a row at a time.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::sync::Arc;

use rf_core::EntryKind;
use rf_vfs::composed;

use super::{Batch, own_name};
use crate::dialogs::stem_end;

/// Where the new names of a window come from.
#[derive(Clone, Debug, Default)]
pub enum Source {
    /// Its rules make them.
    #[default]
    Rules,
    /// They came whole.
    Given(Arc<Given>),
}

/// One proposal is the same as itself alone, so that a window is soon compared with what it was: a name
/// that is changed in it has another number of the window beside it.
impl PartialEq for Source {
    fn eq(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::Rules, Source::Rules) => true,
            (Source::Given(one), Source::Given(other)) => Arc::ptr_eq(one, other),
            _ => false,
        }
    }
}

impl Eq for Source {}

/// The names that are proposed for the items of a window, by their places in
/// [`Chosen::rows`](super::Chosen::rows): whole names, with their endings. `None` where nothing is
/// proposed: that item keeps its name.
#[derive(Clone, Default)]
pub struct Given {
    pub names: Vec<Option<String>>,
}

/// The names of the user's files stay out of what is written for a developer.
impl fmt::Debug for Given {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Given")
            .field("names", &self.names.len())
            .finish()
    }
}

/// The row whose name the user writes, and what the field in it holds.
#[derive(Clone, PartialEq, Eq)]
pub struct Editing {
    pub row: usize,
    pub text: String,
    /// Where the part before the extension ends, in bytes: it is selected as the field opens.
    pub end: usize,
}

impl fmt::Debug for Editing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Editing")
            .field("row", &self.row)
            .finish_non_exhaustive()
    }
}

impl Batch {
    /// The names that came whole, while the window has them in the place of its rules.
    pub fn given(&self) -> Option<&Arc<Given>> {
        match &self.source {
            Source::Rules => None,
            Source::Given(given) => Some(given),
        }
    }

    /// `given` takes the place of the rules, which stay as they are for [`Batch::take_back`], or of the
    /// names before it. Whether it did: a proposal with more or fewer names than the window has items was
    /// made for others. One for as many others cannot be told here: whoever had to wait for the names
    /// gives them to the window they were asked for (`AppState::batch_given`).
    pub fn give(&mut self, given: Given) -> bool {
        if given.names.len() != self.chosen.rows.len() {
            return false;
        }
        self.source = Source::Given(Arc::new(given));
        self.names_come_anew();
        true
    }

    /// The names go, with all that was changed in them by hand, and the rules are followed again.
    pub fn take_back(&mut self) {
        if self.given().is_some() {
            self.source = Source::Rules;
            self.names_come_anew();
        }
    }

    fn names_come_anew(&mut self) {
        self.editing = None;
        // What is wrong with the rules is said again once they are followed.
        self.problems.clear();
        self.refill(None);
        self.asks_again();
    }

    /// The item of row `row` is to be called `name`, as the user wrote it. The worker looks at the names
    /// again, unless that is its name already.
    pub fn name_edited(&mut self, row: usize, name: &str) {
        if self.name_at(row).is_none_or(|now| now == joined(name)) {
            return;
        }
        // Another has the names only while the worker looks at them.
        if let Source::Given(given) = &mut self.source
            && let Some(written) = Arc::make_mut(given).names.get_mut(row)
        {
            *written = Some(name.to_owned());
            self.asks_again();
        }
    }

    /// What the item of row `row` is to be called, which is its own name where nothing is proposed: with
    /// its letters joined, as they are written. `None` for a name that is no text, which stays, and
    /// while the rules make the names.
    fn name_at(&self, row: usize) -> Option<String> {
        let proposed = self.given()?.names.get(row)?;
        let own = own_name(self.chosen.rows.get(row)?).to_str()?;
        Some(joined(proposed.as_deref().unwrap_or(own)).into_owned())
    }

    /// Opens the field for the name of row `row`, where the names came whole. What another field held is
    /// taken.
    pub fn edit(&mut self, row: usize) {
        if self.given().is_none() {
            return;
        }
        self.go_to_row(row);
        let Some(text) = self.name_at(row) else {
            return;
        };
        let is_dir = self.chosen.rows[row].kind == EntryKind::Dir;
        // 적용 that waits would take half a name.
        self.confirming = false;
        self.opened = self.opened.wrapping_add(1);
        self.editing = Some(Editing {
            row,
            end: stem_end(&text, is_dir),
            text,
        });
    }

    /// The field that is open holds `text` now, as the user typed it.
    pub fn type_name(&mut self, text: &str) {
        if let Some(field) = &mut self.editing {
            text.clone_into(&mut field.text);
        }
    }

    /// The field closes, and the item is to be called what it holds.
    pub fn finish_edit(&mut self) {
        if let Some(field) = self.editing.take() {
            self.name_edited(field.row, &field.text);
        }
    }

    /// The field closes, and the name stays what it was before.
    pub fn drop_edit(&mut self) {
        self.editing = None;
    }

    /// Whether the field that is open holds another name than its item is to get so far.
    pub(super) fn is_written(&self) -> bool {
        let field = self.editing.as_ref();
        field.is_some_and(|field| {
            let now = self.name_at(field.row);
            now.is_some_and(|now| now != joined(&field.text))
        })
    }
}

/// `name` with its split letters joined.
pub(super) fn joined(name: &str) -> Cow<'_, str> {
    match composed(OsStr::new(name)).map(OsString::into_string) {
        Some(Ok(joined)) => Cow::Owned(joined),
        _ => Cow::Borrowed(name),
    }
}
