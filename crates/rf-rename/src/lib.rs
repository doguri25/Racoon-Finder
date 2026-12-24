//! Rules that give items new names (REN-01 to REN-03): what the text of a name becomes, given what is
//! known of its item. Nothing here looks at a disk or changes anything: [`Rules::apply`] takes names and
//! gives names, and whether one is free, or may be used where the item is, is for the caller to see.
//!
//! Rules work on the letters as they show. A name whose Hangul letters are split, as macOS writes them,
//! is read with them joined ([`rf_vfs::composed`]), and a new name always has them joined; a name that
//! the rules leave as it is stays split, unless [`Act::Compose`] is among them.

mod apply;
mod letters;
mod rule;
mod template;

pub use apply::{Item, LONGEST, Outcome, Rules};
pub use letters::changed;
pub use rule::{Act, Letters, MAX_RULES, MAX_TEXT, Part, Place, Problem, Rule};
pub use template::Variable;
