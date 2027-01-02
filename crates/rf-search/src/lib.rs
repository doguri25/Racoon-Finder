//! Finding items below a folder (PRD section FIND): what is looked for ([`Query`]) and where
//! ([`Scope`]), the patterns names and texts are matched against ([`NamePattern`],
//! [`ContentPattern`]), and the walk that reports what it finds as it goes ([`walk()`]). A search for
//! places that are known already ([`Places`]) looks at them alone and walks no folder.
//!
//! The crate reads through a [`rf_vfs::Provider`] and changes nothing. It knows nothing of the
//! screens and no words of theirs: it says why a text is no pattern by an error's kind, and the
//! caller puts it in words. Everything but making a pattern blocks, so none of it is called on
//! the UI thread but [`NamePattern::matches`] on the rows of a list.

mod content;
mod pattern;
mod query;
mod walk;

pub use content::{ContentPattern, Found, text_encoding, unmarked_encoding};
pub use pattern::{
    MAX_PATTERN_CHARS, NamePattern, PATTERN_SIZE_LIMIT, PatternError, PatternSyntax,
};
pub use query::{Kinds, KnownPlaces, Places, Query, Scope, SizeRange, TimeBy, TimeRange};
pub use walk::{LookedAgain, MAX_FOUND, Step, Walked, item_path, look_again, walk};
