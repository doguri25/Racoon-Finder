//! The icons that the operating system shows for files and folders (THEME-08): those of a kind, which
//! its name alone tells ([`kind_icon`]), and those of one item, where the items of a kind have their
//! own ([`item_icon`]): a program, a shortcut, a folder that somebody gave another icon.
//!
//! Both are called on a worker thread (never the window's): they may take a while, and a part of the
//! system's is other people's code. The pool that calls them guards them and gives up on one that takes
//! too long.
//!
//! - **Windows:** the shell's `IShellItemImageFactory`, asked for the icon only (`SIIGBF_ICONONLY`). The
//!   shell item of a kind is made of a name that nothing has to be at (`IFileSystemBindData`), so no disk
//!   is looked at.
//! - **macOS:** `NSWorkspace`: `iconForContentType` for a kind, `iconForFile` for an item.
//! - **Elsewhere** (Ubuntu with GNOME): the file of the desktop's icon theme that the freedesktop
//!   specifications lead to; the app reads it ([`Icon::File`]).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::thumbs::{Thumb, ThumbOutcome};

#[cfg(not(any(windows, target_os = "macos")))]
use self::linux as imp;
#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(not(any(windows, target_os = "macos")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// The largest icon that is worth asking for, in pixels a side: Windows has none larger. The others
/// have such for screens of twice the pixels, on which no list shows a larger one.
pub const LARGEST_ICON: u32 = if cfg!(windows) { 256 } else { 512 };

/// The longest extension that tells a kind. A longer one is a part of a name.
const LONGEST: usize = 32;

/// What the name of an item tells of its icon.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconKind {
    Folder,
    /// A file by its extension, in lower case and without the dot; `None` for one that has none.
    File(Option<String>),
}

impl IconKind {
    /// The kind of an item called `name`, a folder or not.
    pub fn of(name: &OsStr, is_folder: bool) -> IconKind {
        if is_folder {
            return IconKind::Folder;
        }
        let extension = Path::new(name).extension().and_then(OsStr::to_str);
        let tells = |text: &&str| {
            let odd = |c: char| c.is_whitespace() || c.is_control() || "\\/:*?\"<>|".contains(c);
            !text.is_empty() && text.len() <= LONGEST && !text.contains(odd)
        };
        IconKind::File(extension.filter(tells).map(str::to_lowercase))
    }
}

/// What the system answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Icon {
    /// The icon.
    Made(Thumb),
    /// The icon is what this file of the system's holds, a PNG or an SVG picture.
    File(PathBuf),
    /// There is none: an item has that of its kind, and a kind the one the app draws.
    None,
    /// Something went wrong this time, in the system's words; asking again later may work.
    Failed(String),
}

impl From<ThumbOutcome> for Icon {
    fn from(outcome: ThumbOutcome) -> Icon {
        match outcome {
            ThumbOutcome::Made(thumb) => Icon::Made(thumb),
            ThumbOutcome::None => Icon::None,
            ThumbOutcome::Failed(why) => Icon::Failed(why),
        }
    }
}

/// Keeps what the system sets up for an icon on this thread until it is dropped, there: a thread that
/// asks for many has them sooner.
#[must_use = "it is given back when it is dropped"]
pub struct Stay {
    #[cfg(windows)]
    _com: Option<crate::shell::ComScope>,
    /// It belongs to the thread that made it.
    _here: std::marker::PhantomData<*const ()>,
}

impl std::fmt::Debug for Stay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stay").finish_non_exhaustive()
    }
}

/// See [`Stay`].
pub fn stay() -> Stay {
    Stay {
        #[cfg(windows)]
        _com: crate::shell::enter_apartment().ok(),
        _here: std::marker::PhantomData,
    }
}

/// The icon of every item of `kind`, `size` pixels a side ([`LARGEST_ICON`] at most). No item is looked
/// at. Call it on a worker thread.
pub fn kind_icon(kind: &IconKind, size: u32) -> Icon {
    if size == 0 {
        return Icon::None;
    }
    imp::kind_icon(kind, size.min(LARGEST_ICON))
}

/// The icon of the item at `path` itself, `size` pixels a side ([`LARGEST_ICON`] at most);
/// [`Icon::None`] when it is that of its kind. Call it on a worker thread.
pub fn item_icon(path: &Path, size: u32) -> Icon {
    if size == 0 {
        return Icon::None;
    }
    imp::item_icon(path, size.min(LARGEST_ICON))
}

/// Whether the items of `kind` may each have an icon of their own, which [`item_icon`] tells. It may
/// look into the system's settings: call it on a worker thread.
pub fn own_icons(kind: &IconKind) -> bool {
    imp::own_icons(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(extension: &str) -> IconKind {
        IconKind::File(Some(extension.to_owned()))
    }

    #[test]
    fn a_name_tells_the_kind_by_its_last_extension_in_lower_case() {
        let of = |name: &str| IconKind::of(OsStr::new(name), false);
        assert_eq!(of("사진.JPG"), file("jpg"));
        assert_eq!(of("a.tar.gz"), file("gz"));
        for none in ["README", ".bashrc", "끝.", "a.b c", ""] {
            assert_eq!(of(none), IconKind::File(None), "{none}");
        }
        assert_eq!(of(&format!("a.{}", "x".repeat(33))), IconKind::File(None));
        assert_eq!(IconKind::of(OsStr::new("a.txt"), true), IconKind::Folder);
    }

    #[test]
    fn an_icon_of_no_size_is_none() {
        assert_eq!(kind_icon(&IconKind::Folder, 0), Icon::None);
        assert_eq!(item_icon(Path::new("a"), 0), Icon::None);
    }
}
