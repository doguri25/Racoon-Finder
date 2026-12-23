//! Copies for which nothing is read or written here (XFER-05): a file system can have the copy of a file
//! share the blocks of it, and it is there at once however large it is; and a server can copy its own files
//! without their going to this computer and back.

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};

use rf_core::{VPath, VolumeId};
use rf_vfs::{Provider, Shortcut};

use super::desk::Desk;
use super::file::Source;
use super::{At, COPY_CHUNK, Failed};
use crate::report::Stage;
use crate::spec::Verify;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Way {
    Clone,
    Server,
}

/// A way from a volume into a folder.
type Places = (Way, Option<VolumeId>, VPath);

/// What a job knows of where there are none. It asks once, for in most places the answer is no, and asking
/// takes about as long as reading a small file does.
#[derive(Clone, Debug, Default)]
pub(super) struct Shortcuts(Arc<Mutex<HashSet<Places>>>);

impl Shortcuts {
    /// Makes the temporary file `temp` of `dst` a clone of `from`, and gives its length. `None` when that
    /// cannot be, and nothing was made. After an error, what is at `temp` was made by this.
    pub(super) fn clone_file(
        &self,
        from: Source<'_>,
        dst: &dyn Provider,
        temp: &VPath,
    ) -> Option<Result<u64, Failed>> {
        self.take(Way::Clone, from, dst, temp, || {
            dst.clone_file(from.path, temp)
        })
    }

    fn take(
        &self,
        way: Way,
        from: Source<'_>,
        dst: &dyn Provider,
        temp: &VPath,
        go: impl FnOnce() -> rf_core::Result<Shortcut>,
    ) -> Option<Result<u64, Failed>> {
        if from.provider.scheme() != dst.scheme() {
            return None;
        }
        let places = (way, from.entry.volume_id, temp.parent()?);
        let known = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if known().contains(&places) {
            return None;
        }
        match go().at(Stage::Write) {
            Ok(Shortcut::Taken(length)) => Some(Ok(length)),
            Ok(Shortcut::NotThis) => None,
            Ok(Shortcut::NotHere) => {
                known().insert(places);
                None
            }
            Err(failed) => Some(Err(failed)),
        }
    }
}

/// What came of asking a server to copy a file.
pub(super) enum OnServer {
    /// The copy is there and counted, or it failed: what is at its path then was made by this.
    Tried(Result<(), Failed>),
    /// Nothing was made, and the file is to be copied here. The server may have been at it before it gave
    /// up: so many bytes of it were counted.
    No { counted: u64 },
}

/// Has the server that keeps `from` make the temporary file `temp` of `dst` a copy of it, and counts its
/// bytes with `desk`, unless the job checks its copies: this one would have to come here for it.
pub(super) fn copy_on_server(
    desk: &mut dyn Desk,
    verify: Verify,
    from: Source<'_>,
    dst: &dyn Provider,
    temp: &VPath,
) -> OnServer {
    // A smaller one is here and back again as soon as a server is asked to copy it.
    if verify != Verify::No || from.entry.size < COPY_CHUNK as u64 {
        return OnServer::No { counted: 0 };
    }
    let shortcuts = desk.shortcuts().clone();
    let mut seen = 0;
    let mut passed = |done: u64| {
        desk.count(done.saturating_sub(seen), from.path, seen == 0);
        seen = seen.max(done);
        match desk.check() {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        }
    };
    let copied = shortcuts.take(Way::Server, from, dst, temp, || {
        dst.copy_on_server(from.path, temp, &mut passed)
    });
    match copied {
        Some(copied) => OnServer::Tried(copied.map(|length| {
            desk.count(length.saturating_sub(seen), from.path, false);
        })),
        None => OnServer::No { counted: seen },
    }
}
