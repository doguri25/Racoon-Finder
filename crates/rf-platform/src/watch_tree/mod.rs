//! Change notifications for a whole tree, for what keeps the names of a disk in mind.
//!
//! As with [`crate::watch`], the system tells where something changed and not what, and may lose some of
//! it: an event says "look here again". It is told in batches, and where the system keeps a history of the
//! changes (macOS) with the place in it, from which a later watch goes on.
//!
//! Windows uses `ReadDirectoryChangesW` on a thread of its own, macOS a stream of `FSEvents`. On Linux
//! each folder would need a watch of its own, of which the system gives too few for a disk: there is none.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
mod route;
mod teller;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

/// A place in the history of the changes: the number of the last one that was told, and which history it
/// is a number of. A volume that was made anew, or whose history was thrown away, has another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeMark {
    pub event: u64,
    pub journal: [u8; 16],
}

/// What is to be looked at again. The paths begin with the watched folder as it was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeEvent {
    /// The item appeared, changed or went. The event does not say which, nor whether it is a folder.
    Changed(PathBuf),
    /// The item has another name or is in another folder, with all that is in it. Only where the system
    /// pairs the two (Windows, for a name in the same folder); else each of them is a `Changed`.
    Renamed { from: PathBuf, to: PathBuf },
    /// Everything in the folder is to be looked at, at any depth, and the folder too: it came from
    /// elsewhere with all that is in it, or the system has lost what changed there.
    Below(PathBuf),
    /// Changes were lost: everything is to be looked at.
    Lost,
    /// The changes since the mark that the watch began with have been told (macOS).
    CaughtUp,
    /// No event follows: the folder was let go of for a disk to be ejected, or it is gone with its volume,
    /// or the system cannot watch it any more.
    Ended,
}

/// Whether there is a history that a later watch can go on from.
pub const HAS_HISTORY: bool = cfg!(target_os = "macos");

/// Takes what was told in one go, in order, and where the history is once all of it is taken in. That
/// mark may lag behind, and is never ahead: a watch from there tells some of it again, and leaves nothing
/// out. `None` where there is no history.
///
/// The first call comes at once, with the mark of now, or that of `since`. It holds no event, but for
/// [`TreeEvent::Lost`] when the history that `since` is of is not there any more.
///
/// It is called on a thread of the watch, the first time it can be on that of the caller. It is to be
/// quick, or changes get lost, and must not wait for the thread that drops the watch.
pub type Tell = Box<dyn FnMut(Vec<TreeEvent>, Option<TreeMark>) + Send>;

/// A watch over a tree, until it is dropped.
///
/// The drop waits for no disk and no thread; for a call that is being made just then it does, so that
/// nothing is told after it. It may be dropped in such a call too.
///
/// On Windows it keeps the folder open, but neither the eject of its disk nor a new name of a folder above
/// is refused for that: it lets go of it first, and has [`Ended`](TreeEvent::Ended) then.
pub struct TreeWatch {
    _watch: imp::Watch,
}

impl fmt::Debug for TreeWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeWatch").finish_non_exhaustive()
    }
}

/// Tells of changes below `root`, without those at and below the folders `leave_out`, which are written as
/// `root` is. With `since` it goes on from there, where there [is a history](HAS_HISTORY), and may tell some
/// of what was before that again.
///
/// A change that is made after it returns is told. It opens the folder, which takes as long as the disk
/// takes to answer. What is not there, or is no folder, is an error, and on Linux everything is:
/// `ErrorKind::Unsupported`.
pub fn watch_tree(
    root: &Path,
    leave_out: Vec<PathBuf>,
    since: Option<TreeMark>,
    tell: Tell,
) -> io::Result<TreeWatch> {
    let watch = imp::start(root, leave_out, since, tell)?;
    Ok(TreeWatch { _watch: watch })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who keeps it need not be who started it.
    #[test]
    fn a_watch_can_be_given_to_another_thread() {
        fn is_send<T: Send>() {}
        is_send::<TreeWatch>();
    }
}
