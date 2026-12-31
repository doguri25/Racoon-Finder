//! What the app registers with the system through the ledger (`rf_ledger`), a table of changes
//! in a group of its own: the File Explorer replacement ([`crate::winx`]), the file viewer of
//! macOS ([`crate::viewer`]) and the start at sign-in ([`crate::resident`]). This is what they have
//! in common: a table made the one in place, whole or not at all, and put back whole; and one
//! change of the ledger at a time in the process, whichever the group ([`settle`]).
//!
//! The ledger may lose what it knew: the user deletes the app's data folder and starts anew. What
//! the app had registered is still there then, and nothing recorded says so: it could not be turned
//! off. Each table therefore knows the app's own values when it sees them, and has the ledger take
//! them in first ([`Ledger::adopt`]); the clean removal does so for all of them ([`adopt_all`]).

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use rf_core::AppPaths;
use rf_ledger::{Change, EntryId, EntryState, Ledger, LedgerError, SystemBackend};
use rf_platform::TrashBlock;

use crate::{resident, viewer, winx};

/// Has the ledger know of everything the app has registered with this system and the ledger has
/// lost, for the clean removal ([`rf_ledger::run_cleanup`]).
pub fn adopt_all(ledger: &mut Ledger) -> Result<(), LedgerError> {
    if winx::OFFERED {
        winx::adopt(ledger)?;
    }
    if viewer::OFFERED {
        viewer::adopt(ledger)?;
    }
    if resident::OFFERED {
        resident::adopt(ledger)?;
    }
    Ok(())
}

/// Why a table was not left in place, or not put back.
#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    /// A portable copy never changes the system (INST-06).
    #[error("a portable copy never changes the system")]
    Portable,
    /// The ledger refused a change or the system failed. What the call had changed was put back
    /// first.
    #[error("{0}")]
    Ledger(LedgerError),
    /// The table in place could not all be put back.
    #[error("the earlier registration could not all be put back: {0}")]
    Revert(String),
}

impl From<LedgerError> for RegistrationError {
    fn from(error: LedgerError) -> RegistrationError {
        match error {
            LedgerError::PortableMode => RegistrationError::Portable,
            other => RegistrationError::Ledger(other),
        }
    }
}

/// Whether the system would find the app that runs as `exe` where it is now (macOS): not one that
/// is in no app bundle (a build folder), on a disk image, or in the copy that Gatekeeper makes of
/// a download. One in a folder that only an administrator can change stays there as any other.
/// Looks at the disk that holds it.
pub fn stays(exe: &Path) -> bool {
    matches!(
        rf_platform::can_trash_app_bundle(exe),
        Ok(_) | Err(TrashBlock::FolderNotWritable)
    )
}

/// What a worker's [`settle`] came to.
#[derive(Debug)]
pub struct Settled<E = RegistrationError> {
    /// How the change went.
    pub result: Result<(), E>,
    /// The ledger's group changed, even when the result is an error.
    pub changed: bool,
    /// The group still has entries afterwards: some of a registration is in place. True, too,
    /// when the ledger could not be opened to tell.
    pub held: bool,
}

/// Runs `work` on the ledger of `paths` with `backend`, for a worker thread of the app, and tells
/// what became of `group`: one at a time in the process, whatever the group, so that two never
/// write the ledger file at once.
pub fn settle<E: From<RegistrationError>>(
    paths: &AppPaths,
    backend: Box<dyn SystemBackend>,
    group: &str,
    work: impl FnOnce(&mut Ledger) -> Result<(), E>,
) -> Settled<E> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let mut ledger = match Ledger::open(paths, backend) {
        Ok((ledger, _)) => ledger,
        Err(error) => {
            return Settled {
                result: Err(RegistrationError::from(error).into()),
                changed: false,
                held: true,
            };
        }
    };
    let (result, changed) = watch(&mut ledger, group, work);
    Settled {
        result,
        changed,
        held: !ids(&ledger, group).is_empty(),
    }
}

/// Runs `work` on `ledger`, and says whether `group` changed: also when it is as empty as before,
/// after a registration that the ledger had lost was taken in and put back ([`Ledger::adopt`]). What
/// failed and was taken back changed nothing.
pub fn watch<E>(
    ledger: &mut Ledger,
    group: &str,
    work: impl FnOnce(&mut Ledger) -> Result<(), E>,
) -> (Result<(), E>, bool) {
    let (before, next) = (ids(ledger, group), ledger.next_id());
    let result = work(ledger);
    let changed = ids(ledger, group) != before || (result.is_ok() && ledger.next_id() != next);
    (result, changed)
}

/// Makes `table` what `group` holds, through the ledger.
///
/// - The very table already in place changes nothing: the ledger gains no entry.
/// - Another one is put back first, whole, and then the new one is made: what both have ends up
///   as the new one says, and only what the new one leaves out is back as it was before the
///   first.
/// - A change that fails part-way puts back what this call made, and the error says why.
/// - A portable copy is refused ([`RegistrationError::Portable`]) and nothing is touched.
pub fn make(ledger: &mut Ledger, group: &str, table: Vec<Change>) -> Result<(), RegistrationError> {
    if holds(ledger, group, &table) {
        return Ok(());
    }
    if ledger.entries().iter().any(|entry| entry.group == group) {
        put_back(ledger, group)?;
    }
    // The group holds nothing now: every entry it gains is this call's.
    for change in table {
        if let Err(error) = ledger.apply(group, change) {
            // What could not be put back stays recorded, for the next try or `--cleanup`.
            let _ = ledger.revert_group(group);
            return Err(error.into());
        }
    }
    Ok(())
}

/// Has the next [`make`] make the whole table of `group` again when the system does not hold all
/// of it any more: what is left of it is put back, and the ledger drops it. Of a value another
/// program wrote over the app's, `make` then takes the place. For a switch the user throws
/// (`--winx on`, `--resident-setting on`): the app's own start leaves alone what was changed
/// outside it, a registration removed by hand above all.
pub fn drop_lost(ledger: &mut Ledger, group: &str) -> Result<(), RegistrationError> {
    if ledger.in_place(group)? {
        return Ok(());
    }
    put_back(ledger, group)
}

/// Puts back what `group` replaced and drops it from the ledger; an entry that could not be put
/// back is [`RegistrationError::Revert`]. A portable copy has nothing to put back.
pub fn put_back(ledger: &mut Ledger, group: &str) -> Result<(), RegistrationError> {
    ledger
        .revert_group(group)
        .failed
        .first()
        .map_or(Ok(()), |failure| {
            Err(RegistrationError::Revert(format!(
                "{}: {}",
                failure.change, failure.error
            )))
        })
}

/// Whether the entries of `group` are `table` exactly, each one made.
pub fn holds(ledger: &Ledger, group: &str, table: &[Change]) -> bool {
    let ours: Vec<_> = ledger
        .entries()
        .iter()
        .filter(|entry| entry.group == group)
        .collect();
    ours.iter()
        .all(|entry| entry.state == EntryState::Applied && table.contains(&entry.change))
        && table
            .iter()
            .all(|change| ours.iter().any(|entry| entry.change == *change))
}

/// The ids of the entries of `group`: a change of the group makes or drops one.
fn ids(ledger: &Ledger, group: &str) -> Vec<EntryId> {
    ledger
        .entries()
        .iter()
        .filter(|entry| entry.group == group)
        .map(|entry| entry.id)
        .collect()
}
