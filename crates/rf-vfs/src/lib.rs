//! Virtual file system layer: providers, the local provider, the shell's places, sorting and
//! filtering.

pub mod cancel;
pub mod convert;
pub mod filter;
pub mod local;
mod names;
pub mod pack;
pub mod provider;
pub mod registry;
pub mod shell;
pub mod sort;
pub mod testkit;
pub mod watch;

pub use cancel::{CancelToken, Working, working};
pub use filter::VisibilityFilter;
pub use local::LocalProvider;
pub use names::{NameFolding, composed, fold_name, is_within, loosest_name, name_text, spellings};
pub use pack::{
    Changes, Lock, MakeMode, MakeStream, PackError, PackFormat, PackHow, Packing, Strength,
};
pub use provider::{
    Capabilities, DeleteMode, Deleted, Extras, LIST_BATCH_SIZE, LinkTarget, MetadataPatch,
    Password, Presence, Provider, ReadStream, Reading, RenameMode, WriteMode, WriteStream,
};
pub use registry::Vfs;
pub use rf_platform::{
    Block, DataRanges, DiskId, DiskSpace, Medium, Mount, RootKind, Shortcut, TrashId, TrashItem,
    TrashStamp,
};
pub use shell::{
    Drive, DriveRow, DriveSource, ShellColumn, ShellPlace, ShellProvider, SystemDrives,
    SystemTrash, TrashRow, TrashSource, drive_name, trash_entry,
};
pub use sort::{
    Beside, SortBy, SortKey, SortOrder, SortSpec, compare_entries, folder_of_row, merge_entries,
    sort_by_name, sort_entries, sort_entries_with,
};
pub use watch::{Change, MAX_PENDING_CHANGES, WATCH_DEBOUNCE, WatchEvent, WatchHandle, WatchSink};
