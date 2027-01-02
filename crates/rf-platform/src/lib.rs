//! OS integration used by the VFS layer and the app; every FFI call in the workspace lives here.

pub mod asked;
pub mod asks;
pub mod attrs;
pub mod bounded;
pub mod bundle;
#[cfg(target_os = "linux")]
mod bus;
pub mod calm;
pub mod clipboard;
pub mod clones;
pub mod cloud;
pub mod comings;
pub mod composing;
pub mod desktop;
#[cfg(target_os = "macos")]
mod devices;
pub mod direct;
pub mod disk;
pub mod dnd;
pub mod document;
pub mod drives;
pub mod eject;
pub mod ffmpeg;
pub mod fileid;
pub mod fixed;
pub mod front;
pub mod fsops;
pub mod hotkey;
pub mod icons;
pub mod known;
pub mod links;
pub mod look;
pub mod medium;
pub mod meta;
pub mod mount;
pub mod natural;
pub mod pictures;
pub mod player;
pub mod presence;
pub mod print;
pub mod region;
pub mod running;
pub mod secrets;
pub mod server_copy;
pub mod shell;
pub mod sockets;
pub mod sparse;
pub mod system_folders;
pub mod tags;
pub mod thumbs;
pub mod touched;
pub mod trash;
pub mod uncached;
pub mod volume;
pub mod watch;
pub mod watch_tree;
mod win_util;
pub mod window;

pub use asks::{asked_about, asks_before_reading, has_full_disk_access, may_be_searched};
pub use attrs::{
    attributes_from_bsd_flags, attributes_from_windows, entry_attributes, is_dot_file,
};
pub use bundle::{
    TrashBlock, app_bundle_of, can_trash_app_bundle, move_app_bundle_to_trash, trash_block_by_path,
};
pub use calm::{Calm, calm_this_thread};
pub use clones::{Shortcut, clone_file};
pub use cloud::{CloudFolder, CloudSight, cloud_state};
pub use direct::{Block, Direct};
pub use disk::{DiskId, disk_of};
pub use drives::{ListedRoot, is_on_server, listed_roots, unread};
pub use fileid::{file_identity, metadata_identity, resolved_file_identity};
pub use fixed::fixed_disk_of;
pub use front::Front;
pub use fsops::{
    flush_drive, is_not_a_regular_file, lets_names_go, not_a_regular_file, open_regular_file,
    outlives_close, rename_no_replace, sync_dir, sync_file, write_out,
};
pub use hotkey::{HotKey, HotKeyClaim, HotKeyError, HotKeyKey};
pub use known::{KnownFolder, known_folder};
pub use links::{
    LinkKind, drop_kind, kinds_for, link_name, link_points_to, make_link, mount_point_buffer,
    remove_link, symlink_needs_privilege, symlink_needs_privilege_cached,
};
pub use look::{Found, FoundRoot, Look, Spared};
pub use medium::{Medium, is_local, medium_of};
pub use meta::{
    copy_extras, internet_mark, mode_of, origin_mark, put_mode, put_origin_mark, set_attributes,
    set_times,
};
pub use mount::{Mount, Mounts};
pub use natural::{NaturalKey, natural_cmp, portable_natural_cmp};
pub use region::{Region, region};
pub use running::hold_named_mutex;
pub use server_copy::copy_on_server;
pub use sparse::{DataRanges, data_ranges, file_data_ranges, mark_sparse};
pub use system_folders::{system_folders, trash_folders};
pub use thumbs::{
    Thumb, ThumbOutcome, bgra_to_rgba_rows, fit_within, os_thumbnail, supports_os_thumbnails,
};
pub use touched::changed_at;
#[cfg(unix)]
pub use trash::FreedesktopTrash;
pub use trash::{
    TrashId, TrashItem, TrashStamp, changed_since_listed, is_changed_since_listed, move_to_trash,
    parse_recycle_index, parse_trashinfo, restore_from_trash, stamp_at, trash_supported,
};
pub use uncached::{Uncached, open_uncached};
pub use volume::{
    DiskSpace, MountedRoot, RootKind, VolumeInfo, disk_space, mounted_roots, volume_info,
};
pub use watch::{DirEvent, DirEventHandler, DirWatch, watch_dir};
pub use watch_tree::{HAS_HISTORY, Tell, TreeEvent, TreeMark, TreeWatch, watch_tree};
pub use win_util::ask_for_no_disk;
