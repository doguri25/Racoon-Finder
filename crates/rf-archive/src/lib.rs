//! Archives as folders (PRD ARC): what is in a zip, a 7z, a disc image or a tar is listed, looked
//! at, searched and unpacked through the same [`Provider`](rf_vfs::Provider) as a folder of a disk.
//!
//! - **The addresses** are `archive://<the file>/<names…>` ([`rf_core::VPath::archive`]). The file
//!   can be in another archive.
//! - **[`ArchiveProvider`]** opens an archive the first time something asks for it, reads its list
//!   once into an [`index`] and keeps that while the file stays the same. It keeps no file open, so
//!   an archive can be deleted, and its drive taken out, while a tab shows it. It writes nothing.
//! - **Unpacking is a copy**: a transfer of the items at the root of an archive into a folder, with
//!   the progress, the questions and the undo every copy has.
//! - **An archive is made** ([`write`]) by a job that walks what goes in and hands it over item by
//!   item ([`rf_vfs::Packing`]).
//! - **What comes from an archive is not trusted.** Its names are made into plain names of one
//!   folder tree ([`names`]), so no item can say it lies elsewhere; an item gives no more bytes than
//!   it says ([`stream`]); a list has limits ([`index`]). Every reader is safe Rust.

mod cab;
mod changes;
mod codec;
mod disc;
mod fields;
mod format;
mod index;
mod names;
mod packed;
mod parts;
mod pass;
mod provider;
mod rar;
mod relay;
mod sevenz;
mod source;
mod stream;
mod tar;
mod times;
mod write;
mod zip;

pub use format::{Format, unpacked_name, whole_name};
pub use names::NameEncoding;
pub use provider::{ArchiveProvider, Options};
