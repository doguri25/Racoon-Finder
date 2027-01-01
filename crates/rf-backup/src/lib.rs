//! The settings of the app as one file for another computer (BAK-01 to BAK-05): a zip with a manifest,
//! which [`write`] makes and [`read`] takes apart. The file may come from anybody, so it is read
//! strictly and to a limit everywhere, and nothing of it is unpacked to the disk.
//!
//! A path is in it by what it means ([`Place`]): the folder `known:documents/…` is another one on every
//! computer. That is worked out from the text alone, so that every system can be tested on every other.
//!
//! And [`swap`] puts files in the place of the app's own as it starts, and keeps those that were there.
//!
//! What is in the settings, the collections and the labels is the app's to know.

mod part;
mod place;
mod read;
pub mod swap;
mod wire;
mod write;

pub use part::{
    At, Backup, Collection, Item, Labelled, Labels, MOST_KINDS, MOST_LABELLED, MOST_LISTED,
    MOST_TAGS, Manifest, Part, System, Worn, is_disk_id,
};
pub use place::{Here, Known, NoPlace, Place, Spot, is_name};
pub use read::{BadBackup, MOST_BYTES, read, read_file};
pub use write::write;

/// The ending of a backup's name.
pub const EXTENSION: &str = "rfbackup";

/// The format this version writes, and the newest it reads. A later one that adds a file to the
/// container needs a new number, since this one takes no file it does not know; one that adds a part
/// to the settings alone, or a key to the lists, does not.
pub const FORMAT: u32 = 1;
