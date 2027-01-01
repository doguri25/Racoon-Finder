//! The names of the files of this computer, kept in memory, so that a search answers as the user types.
//!
//! A [`Store`] holds the items below one top folder, an [`Index`] all stores together. An [`Ask`] is what is
//! looked for, and a [`Found`] what there is of it. [`read_ask`] makes the question of what was typed, and
//! [`snapshot`] keeps a store in a file until the app starts again. A [`Keeper`] fills the stores from the
//! disks of this computer ([`places_of_this_pc`]), and keeps them as the disks are.
//!
//! Only names, sizes and days are kept, and never what is in a file. None of it is written to a log. No disk
//! is touched but by [`snapshot`] and the threads of the keeper, yet a search takes some milliseconds: both
//! are for a worker.

mod above;
mod ask;
mod ask_text;
mod ground;
mod index;
mod keeper;
mod keys_ko;
mod left_out;
mod names;
mod places;
mod question;
mod search;
mod shared;
pub mod snapshot;
mod store;
mod words;

pub use ask::{AnyOf, Ask, NameTest, Part};
pub use ask_text::{Asked, Reads, read_ask};
pub use ground::{Clock, Disk, Ground, Sentry, SystemClock};
pub use index::{Index, StoreId};
pub use keeper::{Doing, Ending, Keeper, PlaceState, Rest, Setup};
pub use keys_ko::as_korean;
pub use names::folded;
pub use places::{LeaveOut, Place, Places, SilentDrive, places_of_this_pc};
pub use search::{Found, Hit, Order};
pub use store::{Item, ItemId, ItemKind, Store};
