//! Two folders beside one another (SYNC-01 to SYNC-04): what is in one and not in the other, or in
//! both and not alike ([`compare`]), and what is to be done to make them alike ([`Plan`]). Nothing
//! here changes anything: [`Plan::work`] tells what a job has to do.
//!
//! What could not be read is not taken for missing. A folder that did not open says so
//! ([`Trouble::Unread`]), and nothing is planned for it nor for what the other side has in its place.
//!
//! And files that are alike, wherever they are in some folders ([`dups`]).

mod content;
pub mod dups;
mod plan;
mod read;
mod tree;

pub use plan::{Act, Choice, Copy, Delete, Folder, Mode, Offers, Plan, Seen, Sum, Sums, Work};
pub use read::{MOST, leaves_out};
pub use tree::{
    Ask, Compared, Found, Refused, Row, Side, Stage, State, TOLERANCE, Trouble, compare,
};
