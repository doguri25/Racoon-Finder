//! Clean uninstall (PRD INST-04): put every recorded system change back, then delete everything
//! the app owns.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rf_core::identity::{BUNDLE_ID, EARLIER_TEMP_PREFIX, TEMP_PREFIX};
use rf_core::{AppPaths, InstallMode};

use crate::backend::SystemBackend;
use crate::error::LedgerError;
use crate::ledger::{EntryId, Ledger, RevertReport};
use crate::store;

/// One step of a clean uninstall, as [`plan_cleanup`] lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CleanupAction {
    /// Put back the before-state of a recorded change.
    Revert {
        id: EntryId,
        /// The change's target, as displayed in logs.
        change: String,
    },
    /// Remove every key of the app's preferences domain (macOS), through the preferences
    /// daemon, which could otherwise write its cached values back to the file.
    ClearDomain(String),
    /// Remove a file, or a folder with everything in it. A link is removed itself; what it
    /// leads to is never touched.
    Delete(PathBuf),
    /// Remove a folder only if it is empty: the portable data folder, which may hold someone
    /// else's files too. A folder that still holds anything is left as it is, and that is no
    /// failure.
    RemoveIfEmpty(PathBuf),
    /// List the shared temp folder for the entries the app left there. Planned only when the
    /// folder is there but cannot be listed: the step then fails with why, so the entries the
    /// app may have left there are not reported deleted, and the other steps still run.
    ListTemp(PathBuf),
}

/// What [`run_cleanup`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CleanupReport {
    /// What the revert of the recorded changes settled.
    pub reverted: RevertReport,
    /// The steps after the revert that succeeded, in order.
    pub done: Vec<CleanupAction>,
    /// The steps after the revert that failed, with why. The steps after a failed one still ran.
    pub failed: Vec<(CleanupAction, String)>,
    /// Whether nothing was cleared or deleted because a change is still recorded: the ledger
    /// file and the data folder stay, so that a next run can revert what is left.
    pub deletes_skipped: bool,
}

impl CleanupReport {
    /// Whether the clean uninstall is finished: every change settled and every step done.
    pub fn is_complete(&self) -> bool {
        self.reverted.is_clean() && self.failed.is_empty() && !self.deletes_skipped
    }
}

/// Lists what [`run_cleanup`] would do, in this order, without changing anything: it reads the
/// ledger file and folder listings only, and calls no backend.
///
/// 1. `Revert` for every recorded change, newest first (`Pending` ones too). What the system
///    holds of the app without a record is not looked for here.
/// 2. `ClearDomain` for the app's preferences domain if the layout has a preferences file
///    (macOS), even when the file is gone: the preferences daemon may still hold the values.
/// 3. `Delete` for each of [`AppPaths::owned_paths`] that is there, link or not, in that order.
///    A path that cannot be looked at is listed too, so that deleting it reports why. In
///    portable mode the one owned path is a plain `data` folder next to the executable, which
///    may hold someone else's files, so it is not deleted whole: instead `Delete` for each of
///    the config, data, cache, log and temp folders the app makes in it that is there, then
///    `RemoveIfEmpty` for the folder itself. If a link is there instead, it is deleted like any
///    owned link, which removes only the link; anything else there (a file of the user's)
///    gets no step.
/// 4. `Delete` for every entry of the shared temp folder whose name starts with
///    `identity::TEMP_PREFIX`, or with `identity::EARLIER_TEMP_PREFIX` (an earlier copy's, PRD
///    Q1), by name; none if the folder is missing. A temp folder that is
///    there but cannot be listed gets `ListTemp` instead, a step that fails with why when it
///    runs. A temp folder inside an owned path (portable mode) is not listed: it is one of the
///    app's folders above and goes whole.
///
/// A ledger file that [`Ledger::open`] refuses (it does not parse, or a newer build wrote it)
/// is refused here with the same error.
///
/// In portable mode the ledger file is not read and no preferences domain is cleared: the list
/// is the app's folders in the data folder and the data folder alone.
pub fn plan_cleanup(paths: &AppPaths) -> Result<Vec<CleanupAction>, LedgerError> {
    Ok(plan(paths)?.into_iter().map(|(action, _)| action).collect())
}

/// The steps of [`plan_cleanup`], each with the error that already makes it fail when it is
/// planned: only `ListTemp` has one, why the temp folder could not be listed.
fn plan(paths: &AppPaths) -> Result<Vec<(CleanupAction, Option<String>)>, LedgerError> {
    let mut plan: Vec<CleanupAction> = Ledger::inspect(paths)?
        .into_iter()
        .rev()
        .map(|entry| CleanupAction::Revert {
            id: entry.id,
            change: entry.change.target.to_string(),
        })
        .collect();
    if paths.mode() != InstallMode::Portable && paths.preferences_file().is_some() {
        plan.push(CleanupAction::ClearDomain(BUNDLE_ID.to_owned()));
    }
    let owned = paths.owned_paths();
    if paths.mode() == InstallMode::Portable {
        for root in owned {
            plan.extend(portable_steps(paths, root));
        }
    } else {
        plan.extend(
            owned
                .iter()
                .filter(|path| is_there(path))
                .cloned()
                .map(CleanupAction::Delete),
        );
    }
    let mut plan: Vec<(CleanupAction, Option<String>)> =
        plan.into_iter().map(|action| (action, None)).collect();
    let temp = paths.temp_dir();
    if !owned.iter().any(|path| temp.starts_with(path)) {
        match temp_entries(temp) {
            Ok(entries) => plan.extend(
                entries
                    .into_iter()
                    .map(|entry| (CleanupAction::Delete(entry), None)),
            ),
            // The entries the app may have left there are unknown: a step that fails says so,
            // and the app's own folders still go.
            Err(e) => plan.push((
                CleanupAction::ListTemp(temp.to_path_buf()),
                Some(e.to_string()),
            )),
        }
    }
    Ok(plan)
}

/// Runs a clean uninstall: has `own` record what the app left in the system without a record
/// ([`Ledger::adopt`]), reverts every recorded system change, newest first, then runs the other
/// steps of [`plan_cleanup`] in order (PRD INST-04).
///
/// The order is the point. While a change is recorded, the ledger file is the only record that
/// something is still owed, so nothing is cleared or deleted unless the revert settled every
/// change: if one fails, the report says `deletes_skipped`, and the ledger file and the data
/// folder stay. The revert saves the ledger file after each change it settles, so a process
/// that dies part-way leaves every change it did not settle recorded; running this again
/// settles only those, then deletes. The ledger file itself is deleted only with the data
/// folder, once it records nothing.
///
/// A ledger file that [`Ledger::open`] refuses stops everything with that error, and so does an
/// error of `own`: nothing is reverted or deleted. A step after the revert that fails is reported in `failed`, and the
/// steps after it still run; running this again retries what is left. A shared temp folder
/// that cannot be listed is such a step (`ListTemp`): it does not keep the app's own folders.
///
/// The caller (the uninstaller, the macOS "delete completely" command) first ends the app's
/// other processes (INST-04 (1)) and closes its own log file: Windows cannot delete an open
/// file.
///
/// In portable mode no backend method is called and the ledger file is not read: only the
/// app's folders in the data folder are deleted, and the data folder itself if that leaves it
/// empty.
pub fn run_cleanup(
    paths: &AppPaths,
    backend: Box<dyn SystemBackend>,
    own: impl FnOnce(&mut Ledger) -> Result<(), LedgerError>,
) -> Result<CleanupReport, LedgerError> {
    let (mut ledger, _settled) = Ledger::open(paths, backend)?;
    own(&mut ledger)?;
    let mut report = CleanupReport {
        reverted: ledger.revert_all(),
        ..CleanupReport::default()
    };
    if !report.reverted.is_clean() {
        report.deletes_skipped = true;
        return Ok(report);
    }
    let plan = plan(paths)?;
    // The plan reads the ledger file again. After a clean revert it records nothing; should it
    // record a change after all, deleting the file would forget what is owed.
    if plan
        .iter()
        .any(|(action, _)| matches!(action, CleanupAction::Revert { .. }))
    {
        report.deletes_skipped = true;
        return Ok(report);
    }
    for (action, failure) in plan {
        let result = match (&action, failure) {
            (_, Some(error)) => Err(error),
            // There is none, as checked above.
            (CleanupAction::Revert { .. }, None) => continue,
            (CleanupAction::ClearDomain(domain), None) => ledger
                .backend_mut()
                .clear_domain(domain)
                .map_err(|e| e.to_string()),
            (CleanupAction::Delete(path), None) => delete(path).map_err(|e| e.to_string()),
            (CleanupAction::RemoveIfEmpty(path), None) => {
                remove_if_empty(path).map_err(|e| e.to_string())
            }
            // Planned only with why the folder could not be listed; never reported done.
            (CleanupAction::ListTemp(_), None) => Err("the temp folder was not listed".into()),
        };
        match result {
            Ok(()) => report.done.push(action),
            Err(error) => report.failed.push((action, error)),
        }
    }
    Ok(report)
}

/// Whether something is at `path`, a link included. Only a path that is known to be missing is
/// not there.
fn is_there(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// The portable steps for `root`, the one owned path in portable mode: `Delete` for each folder
/// of the layout that is there, then `RemoveIfEmpty` for `root`. A `root` that is a link (to
/// another drive, say; on Windows a junction too) is deleted as any owned link is, which
/// removes only the link: the app's folders behind it are not reached through it. A `root`
/// that is neither a folder nor a link, such as a file of the user's, gets no step at all.
fn portable_steps(paths: &AppPaths, root: &Path) -> Vec<CleanupAction> {
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Ok(meta) if meta.file_type().is_symlink() => {
            vec![CleanupAction::Delete(root.to_path_buf())]
        }
        // Not the app's, and the app's folders cannot be under it.
        Ok(meta) if !meta.file_type().is_dir() => Vec::new(),
        // A real folder, or one that cannot be looked at: the steps report why they fail.
        _ => {
            let layout = [
                paths.config_dir(),
                paths.data_dir(),
                paths.cache_dir(),
                paths.log_dir(),
                paths.temp_dir(),
            ];
            let mut steps: Vec<CleanupAction> = layout
                .into_iter()
                .filter(|dir| is_there(dir))
                .map(|dir| CleanupAction::Delete(dir.to_path_buf()))
                .collect();
            steps.push(CleanupAction::RemoveIfEmpty(root.to_path_buf()));
            steps
        }
    }
}

/// What follows the prefix in the names of the release files (the installer, the demo archives
/// and the disk image), which the browser or an extraction may leave in the temp folder: they
/// are not the app's temporary files.
const RELEASE_NAMES: [&str; 2] = ["setup-", "demo-"];

/// The prefixes of the app's temporary names: the current one, and the one up to 0.7.1 (PRD Q1),
/// whose release files were named with it too.
const TEMP_PREFIXES: [&str; 2] = [TEMP_PREFIX, EARLIER_TEMP_PREFIX];

/// Whether `name` is of a temporary file or folder of the app: it starts with one of
/// [`TEMP_PREFIXES`] and is, after it, no name of a release file.
fn is_temp_name(name: &[u8]) -> bool {
    TEMP_PREFIXES.iter().any(|prefix| {
        name.strip_prefix(prefix.as_bytes()).is_some_and(|rest| {
            !RELEASE_NAMES
                .iter()
                .any(|release| rest.starts_with(release.as_bytes()))
        })
    })
}

/// The entries of the shared temp folder `temp` whose names are [`is_temp_name`], by name;
/// none if the folder is missing.
fn temp_entries(temp: &Path) -> Result<Vec<PathBuf>, LedgerError> {
    let fail = |e| store::io_error("read_dir", temp, e);
    let listing = match fs::read_dir(temp) {
        Ok(listing) => listing,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(fail(e)),
    };
    let mut found = Vec::new();
    for entry in listing {
        let entry = entry.map_err(fail)?;
        if is_temp_name(entry.file_name().as_encoded_bytes()) {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// Removes `path` without following a link (PRD principle 1), judged by what is there now: a
/// real folder with everything in it (`remove_dir_all` removes the links inside without
/// following them), a Windows folder link or junction with `remove_dir`, and anything else with
/// `remove_file`, a Unix link to a folder included. A path that is gone already counts as
/// removed.
fn delete(path: &Path) -> io::Result<()> {
    let removed = fs::symlink_metadata(path).and_then(|meta| {
        let kind = meta.file_type();
        #[cfg(windows)]
        if std::os::windows::fs::FileTypeExt::is_symlink_dir(&kind) {
            return fs::remove_dir(path);
        }
        if kind.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    });
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Removes the folder `path` if it is empty. A folder that still holds anything is left as it
/// is, and so is a path that is gone; neither is a failure. It is planned for a real folder
/// only, and `remove_dir` never touches what a link leads to.
fn remove_if_empty(path: &Path) -> io::Result<()> {
    match fs::remove_dir(path) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        other => other,
    }
}

#[cfg(test)]
mod name_tests {
    use rf_core::identity::{EARLIER_TEMP_PREFIX, TEMP_PREFIX};

    use super::is_temp_name;

    #[test]
    fn the_sweep_takes_the_apps_temporary_names_and_not_the_release_files() {
        let name = |rest: &str| format!("{TEMP_PREFIX}{rest}");
        assert!(is_temp_name(name("1.tmp").as_bytes()));
        assert!(is_temp_name(name("dir").as_bytes()));
        assert!(!is_temp_name(
            name("setup-0.4.0-windows-x64.exe").as_bytes()
        ));
        assert!(!is_temp_name(name("demo-windows-x64.zip").as_bytes()));
        assert!(!is_temp_name(name("demo-macos.dmg").as_bytes()));
        assert!(!is_temp_name(b"Other-1.tmp"));
    }

    /// An earlier copy's (up to 0.7.1, PRD Q1) go too, by the same rules after its prefix.
    #[test]
    fn the_sweep_takes_an_earlier_copys_temporary_names_too() {
        let name = |rest: &str| format!("{EARLIER_TEMP_PREFIX}{rest}");
        assert!(is_temp_name(name("update-0.7.1-a1b2").as_bytes()));
        assert!(is_temp_name(name("dir").as_bytes()));
        assert!(!is_temp_name(
            name("setup-0.7.1-windows-x64.exe").as_bytes()
        ));
        assert!(!is_temp_name(name("demo-linux-x64.tar.gz").as_bytes()));
        // Only a whole prefix counts.
        let short = &EARLIER_TEMP_PREFIX[..EARLIER_TEMP_PREFIX.len() - 1];
        assert!(!is_temp_name(format!("{short}.tmp").as_bytes()));
    }
}
