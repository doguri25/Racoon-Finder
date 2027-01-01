//! Core types shared by every crate: app identity, errors, `VPath`, `Entry`, `Facts`, app data
//! paths, `Secret`.

pub mod app_paths;
pub mod bundles;
pub mod entry;
pub mod error;
pub mod facts;
pub mod identity;
pub mod os;
pub mod secret;
pub mod vpath;
pub mod winpath;

pub use app_paths::{AppPaths, BaseDirs, EarlierMove, EarlierPlace, InstallMode};
pub use bundles::BUNDLES;
pub use entry::{Attributes, Cloud, Entry, EntryKind, FileId, Missing, VolumeId};
pub use error::{ArchiveProblem, Error, ErrorKind, PathError, RemoteProblem, Result};
pub use facts::{Facts, Moment, Tag, TagColor};
pub use os::Os;
pub use secret::Secret;
pub use vpath::{Scheme, VPath};
