//! Updates (PRD 4.3): how this copy of the app replaces itself with a newer version, when it
//! looks for one, what the window offers for a version it found, and the downloads it leaves
//! behind.
//!
//! - **The way** ([`UpdateWay`]) is decided once at the start ([`detect`]), from the system, the
//!   install mode and what is beside the executable, as the removal's offer is
//!   (`crate::removal`): an installed copy on Windows runs the new version's installer; an app
//!   bundle on macOS is replaced by the new version's ([`bundle`]); a copy that the Linux
//!   `install.sh` installed runs the new version's `install.sh` ([`script`]); every other copy
//!   (portable, a build folder, an unpacked tar.gz) is told of the new version and opens its
//!   page. The two that write beside the app look first whether they can, once a check has
//!   found a version to install ([`way_now`]).
//! - **When:** the automatic check runs once a little after the start ([`FIRST_CHECK`]), and in a
//!   resident app every hour from then on ([`LOOK_AGAIN`]), but only when the last check that
//!   read the release list is a day old ([`due`], with the stamp [`STAMP_NAME`] in the data
//!   folder).
//! - **What is told** at the end of a check ([`told`]): the window of a newer version, whoever
//!   asked; for 지금 확인 also that there is none, or why the check failed; the automatic check
//!   only logs a failure.
//! - **What is offered** for a version found ([`NewVersion`]): its page always, and the install
//!   only when its signed list verified, this copy can replace itself and the list has this
//!   build's package; otherwise why not ([`NoInstall`]).
//! - **The download** ([`download`]) goes to a fresh private folder in the temp folder
//!   ([`download_dir`]), which stays after the app ends so that the installer can still read it,
//!   and the update is handed over from there ([`install`]: the installer starts,
//!   [`installer_command`], or a helper finishes it once the app has ended, [`helper`]). Folders
//!   a day old go at the next start ([`clean_downloads`]).
//!
//! - **The mark that the app runs** ([`mark_running`]): an installed copy on Windows holds the
//!   named mutex [`RUNNING_MUTEX`] for the whole life of its process, which an installer can wait
//!   for before it replaces the app's files.
//!
//! The network itself is `rf_update`'s; the window's part is in `state::update` and
//! `controller::update`. Everything here that touches the disk runs on a worker thread, or at
//! the start before the window shows ([`detect`]).

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rf_core::identity::{INSTALLED_MARKER, RUNNING_MUTEX, TEMP_PREFIX};
use rf_core::{AppPaths, InstallMode, Os};
use rf_update::{Entry, Fetch, Found, Release, Signed, Target, UpdateError, Version};

use crate::{removal, words};

pub mod bundle;
pub mod helper;
pub mod script;

/// How long after the start the automatic check runs: the window is up, and the folders it
/// shows are listed, before the network is asked anything.
pub const FIRST_CHECK: Duration = Duration::from_secs(30);

/// How often a resident app, which may run for weeks, looks whether the automatic check is due
/// again: [`due`] keeps the checks a day apart.
pub const LOOK_AGAIN: Duration = Duration::from_hours(1);

/// How old the last check must be before the automatic one runs again.
pub const CHECK_EVERY: Duration = Duration::from_hours(24);

/// The file in the data folder that holds the time of the last check that read the release
/// list, in seconds since the Unix epoch.
pub const STAMP_NAME: &str = "update-checked";

/// The file the stamp is written to before it is renamed over [`STAMP_NAME`].
pub const STAMP_TEMP_NAME: &str = "update-checked.tmp";

/// How old a download folder must be before the start removes it: a day, so that an installer
/// started from one has long finished.
pub const KEEP_DOWNLOADS: Duration = Duration::from_hours(24);

/// What the installer is started with: no question and no message box (`/SILENT
/// /SUPPRESSMSGBOXES`), no restart of the system (`/NORESTART`), no other program closed
/// (`/NOCLOSEAPPLICATIONS`), and the app started again once it is done (`/RFRESTART=1`, the
/// installer's own switch).
///
/// The app has ended by then, so what still has one of its files open is another program that only
/// reads it for a moment (a virus scanner, a backup, File Explorer after its icon): without the
/// switch a silent run closes that program without asking. The installer tries a file in use again
/// for some seconds.
pub const INSTALLER_ARGS: [&str; 5] = [
    "/SILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/NOCLOSEAPPLICATIONS",
    "/RFRESTART=1",
];

/// How this copy of the app replaces itself with a newer version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateWay {
    /// The new version's installer runs over this one (an installed copy on Windows).
    Installer,
    /// The new version's app bundle, copied out of its disk image beside this one, takes the
    /// place of the bundle `app` once the app has ended, and opens ([`bundle`], macOS).
    MacBundle {
        /// The app bundle that runs, `<X>.app`.
        app: PathBuf,
    },
    /// The new version's `install.sh`, unpacked from its tar.gz, installs it over this one once
    /// the app has ended, and the installed executable `program` starts again ([`script`],
    /// Linux).
    LinuxScript {
        /// The real path of the executable that runs, which an upgrade keeps.
        program: PathBuf,
    },
    /// This copy cannot replace itself: the window opens the new version's page.
    PageOnly,
}

impl UpdateWay {
    /// The folder this way writes in beside the app, which must be writable when the update is
    /// installed ([`way_now`]): the folder of the app bundle, or the program folder; `None` for
    /// the installer, which writes where it installed, and for the page.
    pub fn writes_in(&self) -> Option<&Path> {
        match self {
            UpdateWay::MacBundle { app } => app.parent(),
            UpdateWay::LinuxScript { program } => program.parent(),
            UpdateWay::Installer | UpdateWay::PageOnly => None,
        }
    }
}

/// What the start finds beside the program on the disk, which decides how it updates ([`way`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Beside {
    /// The uninstaller the Windows installer puts beside the executable
    /// ([`removal::uninstaller_beside`]).
    pub uninstaller: bool,
    /// The `Contents/Info.plist` of the app bundle the executable is in (macOS).
    pub info_plist: bool,
    /// The marker [`INSTALLED_MARKER`] that the Linux `install.sh` puts beside the executable,
    /// in the folder it installs the program in for this user ([`installed_by_script`]).
    pub installed: bool,
}

/// The way of a copy on `os`, installed as `mode`, whose executable is at `exe` (its real path;
/// `None` when the system does not say), with `beside` it:
///
/// - the installer for an installed copy on Windows that has its uninstaller (the installer put
///   it there, and runs over the same folder);
/// - on macOS, the bundle for an executable at `<X>.app/Contents/MacOS/<exe>` whose bundle has
///   its `Info.plist` (`rf_platform::app_bundle_of`);
/// - on Linux (`Os::Other`), the script for an installed copy with the marker `install.sh`
///   leaves beside the executable, in the folder it installs the program in (one unpacked from
///   the tar.gz has none; [`installed_by_script`]);
/// - the page for every other copy: a portable one, which nothing installed, and one whose
///   executable is not known.
///
/// Pure: what is on the disk is in `beside`.
pub fn way(os: Os, mode: InstallMode, exe: Option<&Path>, beside: Beside) -> UpdateWay {
    let (InstallMode::Installed, Some(exe)) = (mode, exe) else {
        return UpdateWay::PageOnly;
    };
    match os {
        Os::Windows if beside.uninstaller => UpdateWay::Installer,
        Os::MacOs if beside.info_plist => rf_platform::app_bundle_of(exe)
            .map_or(UpdateWay::PageOnly, |app| UpdateWay::MacBundle { app }),
        Os::Other if beside.installed => UpdateWay::LinuxScript {
            program: exe.to_owned(),
        },
        Os::Windows | Os::MacOs | Os::Other => UpdateWay::PageOnly,
    }
}

/// The way of the app that runs as `exe` with the layout `paths` ([`way`]), from the real path of
/// `exe` (links resolved, as `install.sh` puts a link to the program on the `PATH`). Looks at the
/// disk (what is beside the executable), so it runs at the start, before the window shows.
/// `exe` is `None` when the system does not say where the program is: then only the page is
/// offered.
pub fn detect(paths: &AppPaths, exe: Option<&Path>) -> UpdateWay {
    let real = exe.map(|exe| fs::canonicalize(exe).unwrap_or_else(|_| exe.to_owned()));
    let beside = real.as_deref().map_or_else(Beside::default, |exe| Beside {
        uninstaller: Os::CURRENT == Os::Windows && removal::uninstaller_beside(exe).is_file(),
        info_plist: Os::CURRENT == Os::MacOs
            && rf_platform::app_bundle_of(exe)
                .is_some_and(|app| app.join("Contents").join("Info.plist").is_file()),
        installed: Os::CURRENT == Os::Other && installed_by_script(exe, paths),
    });
    way(Os::CURRENT, paths.mode(), real.as_deref(), beside)
}

/// Whether the executable at the real path `exe` is the one that the Linux `install.sh`
/// installed for this user: it has the marker [`INSTALLED_MARKER`] beside it, in the folder
/// `install.sh` puts the program in (`AppPaths::installed_program_dir`,
/// `~/.local/lib/<DATA_DIR_NAME>`), the two compared by their real paths. A copy with the marker
/// anywhere else (its folder copied elsewhere, or run with another `HOME`) would have the new
/// `install.sh` install a second copy, which the restart does not start: it only opens the page.
/// Looks at the disk.
pub fn installed_by_script(exe: &Path, paths: &AppPaths) -> bool {
    let Some(place) = paths.installed_program_dir() else {
        return false;
    };
    let place = fs::canonicalize(place).unwrap_or_else(|_| place.to_owned());
    exe.parent() == Some(place.as_path()) && exe.with_file_name(INSTALLED_MARKER).is_file()
}

/// The way that can install the version a check found, `found`, in a copy that updates the `way`
/// it does: that way, unless it writes beside the app ([`UpdateWay::writes_in`]) and that folder
/// cannot be written now ([`can_write`]); then only the page. That is an app run from its disk
/// image, a copy macOS runs from a read-only place of its own (App Translocation), and a folder
/// this user may not change (`/Applications` of another account). Looks at the disk only for a
/// release whose signed list verified, the only one that can be installed, so it runs on the
/// check's worker, before the window offers the install.
pub fn way_now(way: UpdateWay, found: Option<&Found>) -> UpdateWay {
    let verified = found.is_some_and(|found| matches!(found.signed, Signed::Verified(_)));
    if !verified
        || matches!(way, UpdateWay::Installer | UpdateWay::PageOnly)
        || way.writes_in().is_some_and(can_write)
    {
        return way;
    }
    log(&format!(
        "the folder of this copy cannot be written, so only the page is offered: {way:?}"
    ));
    UpdateWay::PageOnly
}

/// Whether this user can make something in `folder` now: a hidden folder of a name of its own is
/// made there and removed again. Writes to the disk: a worker's.
pub fn can_write(folder: &Path) -> bool {
    tempfile::Builder::new()
        .prefix(&format!(".{TEMP_PREFIX}probe-"))
        .tempdir_in(folder)
        .and_then(tempfile::TempDir::close)
        .is_ok()
}

/// Whether a copy on `os`, installed as `mode`, marks that it runs with [`RUNNING_MUTEX`]: an
/// installed copy on Windows, whose files an installer replaces; not a portable one (the
/// `PORTABLE_MARKER` file beside its executable), which no installer knows.
pub fn marks_running(os: Os, mode: InstallMode) -> bool {
    matches!((os, mode), (Os::Windows, InstallMode::Installed))
}

/// Marks that the app with the layout `paths` runs, when it does ([`marks_running`]): it holds
/// [`RUNNING_MUTEX`] until its process ends. A mutex the system refuses is logged, and the app
/// runs all the same.
pub fn mark_running(paths: &AppPaths) {
    if !marks_running(Os::CURRENT, paths.mode()) {
        return;
    }
    if let Err(error) = rf_platform::hold_named_mutex(RUNNING_MUTEX) {
        log(&format!("the mark that the app runs was not made: {error}"));
    }
}

/// Tells what happened where a developer or a report of a user sees it.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log(line: &str) {
    eprintln!("update: {line}");
}

/// Whether the automatic check is due at `now`, after the last check that read the release list
/// at `last` (both in seconds since the Unix epoch): when there was none, when it is
/// [`CHECK_EVERY`] old, and when it is in the future (the clock went back, and a stamp ahead of
/// it would hold every check back until the clock caught up).
pub fn due(now: u64, last: Option<u64>) -> bool {
    match last {
        None => true,
        Some(last) if last > now => true,
        Some(last) => now - last >= CHECK_EVERY.as_secs(),
    }
}

/// The stamp file in the data folder `data_dir`.
pub fn stamp_file(data_dir: &Path) -> PathBuf {
    data_dir.join(STAMP_NAME)
}

/// The time the stamp in `data_dir` holds; `None` when there is none, or it is no whole number
/// of seconds (it counts as no check). Reads at most a few bytes of it.
pub fn read_stamp(data_dir: &Path) -> Option<u64> {
    let mut text = String::new();
    File::open(stamp_file(data_dir))
        .ok()?
        .take(64)
        .read_to_string(&mut text)
        .ok()?;
    text.trim().parse().ok()
}

/// Writes `now` as the time of the last check that read the release list: to [`STAMP_TEMP_NAME`]
/// first, then renamed over the stamp, so that a write cut off leaves the stamp as it was.
pub fn write_stamp(data_dir: &Path, now: u64) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let temp = data_dir.join(STAMP_TEMP_NAME);
    fs::write(&temp, format!("{now}\n"))?;
    fs::rename(&temp, stamp_file(data_dir)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// The time now, in seconds since the Unix epoch (0 for a clock before it).
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Why the window of a new version does not offer to install it, which it says in a line of
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoInstall {
    /// The release has no signed list, or its list has no package for this build.
    Unsigned,
    /// The release's signed list could not be verified (its signature or its version).
    Invalid,
    /// This copy cannot replace itself ([`UpdateWay::PageOnly`]).
    PageOnly,
}

/// A version found above the running one, as the window offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewVersion {
    /// The release, with its page and its files.
    pub release: Release,
    /// The running version.
    pub current: Version,
    /// The package to download and install, from the release's signed list; or why there is
    /// none.
    pub install: Result<Entry, NoInstall>,
}

impl NewVersion {
    /// What the window offers for `found`, above the running version `current`, to a copy that
    /// updates the `way` it does, built for `target` (`None`: a build no release has a package
    /// for). The install needs all of: a verified signed list, a copy that can replace itself,
    /// and the list's entry for this build's package (`rf_update::package_for`), which the
    /// release has. A copy that cannot replace itself says so whatever the list is; a list that
    /// did not verify says so next; anything else missing reads as a release without a list.
    pub fn of(
        found: Found,
        current: Version,
        way: UpdateWay,
        target: Option<Target>,
    ) -> NewVersion {
        let Found { release, signed } = found;
        let install = match (signed, way) {
            (_, UpdateWay::PageOnly) => Err(NoInstall::PageOnly),
            (Signed::Invalid(_), _) => Err(NoInstall::Invalid),
            (Signed::Unsigned, _) => Err(NoInstall::Unsigned),
            (Signed::Verified(manifest), _) => target
                .and_then(|target| rf_update::package_for(target, &release.version))
                .filter(|name| release.asset(name).is_some())
                .and_then(|name| manifest.file(&name).cloned())
                .ok_or(NoInstall::Unsigned),
        };
        NewVersion {
            release,
            current,
            install,
        }
    }
}

/// Who asked for a check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The check a little after the start ([`FIRST_CHECK`], and [`LOOK_AGAIN`]), once a day: it
    /// says nothing unless it finds a newer version.
    Auto,
    /// 지금 확인: it says what it found, or why it found nothing.
    Now,
}

/// What a check shows in the window that is active when it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// Nothing.
    Nothing,
    /// A notice of one line.
    Notice(String),
    /// The window of a newer version.
    Found(NewVersion),
}

/// What the window shows for the end of a check that `asked` for, with `result`
/// ([`rf_update::check`]), in a copy that updates the `way` it does, built for `target`, which
/// runs `current`; and the line for the log, if any.
///
/// - A newer version shows its window ([`NewVersion::of`]), whoever asked. A signed list that
///   was refused ([`Signed::Invalid`]) is logged with why.
/// - Nothing newer: 지금 확인 says the running version is the latest; the automatic check says
///   nothing.
/// - A failure: 지금 확인 says why in a notice; the automatic check only logs it.
/// - A check stopped as the app ends ([`UpdateError::Stopped`]) says nothing.
pub fn told(
    asked: Asked,
    result: Result<Option<Found>, UpdateError>,
    way: UpdateWay,
    target: Option<Target>,
    current: Version,
) -> (Told, Option<String>) {
    match (result, asked) {
        (Err(UpdateError::Stopped), _) | (Ok(None), Asked::Auto) => (Told::Nothing, None),
        (Err(error), Asked::Auto) => (
            Told::Nothing,
            Some(format!("the automatic check failed: {error}")),
        ),
        (Err(error), Asked::Now) => (
            Told::Notice(words::update_check_failed(&error)),
            Some(format!("the check failed: {error}")),
        ),
        (Ok(None), Asked::Now) => (Told::Notice(words::update_latest(&current)), None),
        (Ok(Some(found)), _) => {
            let log = match &found.signed {
                Signed::Invalid(error) => Some(format!(
                    "the signed list of {} was refused: {error}",
                    found.release.tag
                )),
                Signed::Verified(_) | Signed::Unsigned => None,
            };
            (
                Told::Found(NewVersion::of(found, current, way, target)),
                log,
            )
        }
    }
}

/// What every download folder's name starts with, in the temp folder.
pub fn download_prefix() -> String {
    format!("{TEMP_PREFIX}update-")
}

/// Makes a fresh folder for the download of `version` in `temp_dir`:
/// `<TEMP_PREFIX>update-<version>-<random>`, which only this user can write (made by `tempfile`,
/// so its name is new and nobody put a link in it beforehand). It is kept after the app ends,
/// so that the installer started from it can still read it; [`clean_downloads`] removes it a
/// day later.
pub fn download_dir(temp_dir: &Path, version: Version) -> io::Result<PathBuf> {
    fs::create_dir_all(temp_dir)?;
    let prefix = format!("{}{version}-", download_prefix());
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix);
    // The temp folder may be the system's, which every user can write (Linux): the folder is
    // this user's alone. Elsewhere it is in the user's own profile.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(temp_dir)?.keep())
}

/// Downloads `entry` of `release` through `fetch` into a fresh folder in `temp_dir`
/// ([`download_dir`]) and gives the file, once its size and SHA-256 are the signed list's
/// ([`rf_update::fetch_file`]). A download that fails leaves no file, and no folder. Runs on a
/// worker thread.
pub fn download(
    fetch: &dyn Fetch,
    temp_dir: &Path,
    release: &Release,
    entry: &Entry,
) -> Result<PathBuf, UpdateError> {
    let dir = download_dir(temp_dir, release.version)
        .map_err(|e| UpdateError::Io(format!("a folder in {}: {e}", temp_dir.display())))?;
    rf_update::fetch_file(fetch, release, entry, &dir).inspect_err(|_| {
        // Empty by now: `fetch_file` removes what it wrote.
        let _ = fs::remove_dir(&dir);
    })
}

/// The command that starts the installer `file` ([`INSTALLER_ARGS`]): the program itself, run
/// from the folder it was downloaded to (no shell, no copy that could be swapped for another
/// between its check and its start), with nothing to read or write on the console.
pub fn installer_command(file: &Path) -> Command {
    let mut command = Command::new(file);
    command
        .args(INSTALLER_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(folder) = file.parent() {
        command.current_dir(folder);
    }
    command
}

/// Starts the installer `file` and does not wait for it; the app then ends the normal way. An
/// installed copy marks that it runs with [`RUNNING_MUTEX`] for the whole life of its process
/// ([`mark_running`]), and the Windows installer, run with `/RFRESTART=1`, waits up to 30 s for
/// it to go before it looks for the app's files in use. A copy still running then is asked to
/// close through the system's Restart Manager (never forced), and a silent install that cannot
/// have it closed stops without installing.
pub fn start_installer(file: &Path) -> io::Result<()> {
    installer_command(file).spawn().map(drop)
}

/// Hands the update over, the `way` this copy updates, once its package `file` is downloaded and
/// its size and SHA-256 are the signed list's; the app then ends the normal way, and what took
/// it over replaces it and starts the new version:
///
/// - [`UpdateWay::Installer`]: the installer starts ([`start_installer`]);
/// - [`UpdateWay::MacBundle`]: the new app is copied out of its disk image beside this one, and
///   a helper swaps the two once this process has ended ([`bundle::install`]);
/// - [`UpdateWay::LinuxScript`]: the package is unpacked, and a helper runs its `install.sh` once
///   this process has ended ([`script::install`]).
///
/// An error says why in a line (in English, as the system's are), and leaves the app as it was.
/// Blocks for what comes before the hand-over (the disk image, the copy, the unpacking): it runs
/// on a worker.
pub fn install(way: &UpdateWay, file: &Path) -> io::Result<()> {
    let pid = std::process::id();
    match way {
        UpdateWay::Installer => start_installer(file),
        UpdateWay::MacBundle { app } => bundle::install(&bundle::Tools::system(), app, file, pid),
        UpdateWay::LinuxScript { program } => script::install(program, file, pid),
        UpdateWay::PageOnly => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this copy cannot replace itself",
        )),
    }
}

/// The version that the download `file` is of, from the name of the folder it was downloaded to
/// ([`download_dir`]: `<TEMP_PREFIX>update-<version>-<random>`); `None` for a file in any other
/// folder.
pub fn downloaded_version(file: &Path) -> Option<Version> {
    let folder = file.parent()?.file_name()?.to_str()?;
    let (version, _random) = folder.strip_prefix(&download_prefix())?.rsplit_once('-')?;
    Version::parse(version)
}

/// Removes the download folders in `temp_dir` ([`download_prefix`]) last changed more than
/// [`KEEP_DOWNLOADS`] before `now`, and gives how many it removed. Only real folders: a link of
/// that name is never followed, nor removed, and nothing inside a folder is followed out of it
/// (`remove_dir_all` removes the links inside without following them). A folder changed after
/// `now` (the clock went back) stays. Reads and deletes, so it runs on a worker thread.
pub fn clean_downloads(temp_dir: &Path, now: SystemTime) -> usize {
    let Ok(listing) = fs::read_dir(temp_dir) else {
        return 0;
    };
    let prefix = download_prefix();
    let mut removed = 0;
    for entry in listing.flatten() {
        if !entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(prefix.as_bytes())
        {
            continue;
        }
        let path = entry.path();
        // Not followed: a link (a Windows junction too) is no folder here.
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|changed| now.duration_since(changed).ok())
            .is_some_and(|age| age > KEEP_DOWNLOADS);
        if old && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use rf_core::identity::DATA_DIR_NAME;
    use rf_update::{Asset, Manifest, UpdateError};

    use super::*;

    /// The way from the facts: each system's own, for an installed copy with what its install
    /// put beside the executable; the page for everything else.
    #[test]
    fn each_system_replaces_only_a_copy_its_install_made() {
        let all = Beside {
            uninstaller: true,
            info_plist: true,
            installed: true,
        };
        let only = |uninstaller, info_plist, installed| Beside {
            uninstaller,
            info_plist,
            installed,
        };
        let exe = Path::new("/a/bin/app");
        let in_bundle = Path::new("/Applications/Demo.app/Contents/MacOS/demo");
        let bundle = UpdateWay::MacBundle {
            app: PathBuf::from("/Applications/Demo.app"),
        };
        let script = UpdateWay::LinuxScript {
            program: exe.to_owned(),
        };
        let cases = [
            // Each system's own fact: the uninstaller the Windows installer put beside it, an
            // executable in its place in an app bundle with its Info.plist, the marker
            // install.sh put beside the real executable.
            (
                Os::Windows,
                exe,
                only(true, false, false),
                UpdateWay::Installer,
            ),
            (
                Os::MacOs,
                in_bundle,
                only(false, true, false),
                bundle.clone(),
            ),
            (Os::Other, exe, only(false, false, true), script.clone()),
            (Os::Windows, exe, all, UpdateWay::Installer),
            (Os::MacOs, in_bundle, all, bundle),
            (Os::Other, exe, all, script),
            // Without it, the page: an uninstaller gone, an executable out of a bundle, a bundle
            // without its Info.plist, a tar.gz unpacked and run where it is.
            (
                Os::Windows,
                exe,
                only(false, true, true),
                UpdateWay::PageOnly,
            ),
            (Os::MacOs, exe, all, UpdateWay::PageOnly),
            (
                Os::MacOs,
                in_bundle,
                only(true, false, true),
                UpdateWay::PageOnly,
            ),
            (Os::Other, exe, only(true, true, false), UpdateWay::PageOnly),
            (
                Os::Other,
                in_bundle,
                only(true, true, false),
                UpdateWay::PageOnly,
            ),
        ];
        for (os, exe, beside, expected) in cases {
            let got = way(os, InstallMode::Installed, Some(exe), beside);
            assert_eq!(got, expected, "{os:?} {} {beside:?}", exe.display());
        }
        // A portable copy, which nothing installed, and a program the system does not name.
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for exe in [exe, in_bundle] {
                let got = way(os, InstallMode::Portable, Some(exe), all);
                assert_eq!(got, UpdateWay::PageOnly);
            }
            assert_eq!(
                way(os, InstallMode::Installed, None, all),
                UpdateWay::PageOnly
            );
        }
    }

    /// The layout of this system under `root`, with the executable at `exe` under it: installed
    /// unless the `portable` marker is beside it (not on macOS).
    fn layout_at(root: &Path, exe: &Path) -> AppPaths {
        layout_with(root, &root.join("home"), exe)
    }

    /// The same, with the home folder `home`.
    fn layout_with(root: &Path, home: &Path, exe: &Path) -> AppPaths {
        fs::create_dir_all(exe.parent().expect("a folder")).expect("made");
        fs::write(exe, b"").expect("the program");
        let base = rf_core::BaseDirs {
            app_data: Some(home.join("AppData").join("Roaming")),
            local_app_data: Some(home.join("AppData").join("Local")),
            home: Some(home.to_owned()),
            temp: root.join("tmp"),
        };
        AppPaths::resolve(Os::CURRENT, exe, &base).expect("the layout")
    }

    /// The layout of this system under `root`, with the executable in `root/bin`.
    fn layout(root: &Path) -> (AppPaths, PathBuf) {
        let exe = root.join("bin").join("app.exe");
        (layout_at(root, &exe), exe)
    }

    #[test]
    fn the_start_looks_for_the_uninstaller_beside_the_program_on_windows() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (paths, exe) = layout(dir.path());
        assert_eq!(detect(&paths, None), UpdateWay::PageOnly);
        assert_eq!(detect(&paths, Some(&exe)), UpdateWay::PageOnly);
        fs::write(removal::uninstaller_beside(&exe), b"").expect("an uninstaller");
        let installer = if Os::CURRENT == Os::Windows {
            UpdateWay::Installer
        } else {
            UpdateWay::PageOnly
        };
        assert_eq!(detect(&paths, Some(&exe)), installer);
        // Portable, uninstaller or not.
        let marker = exe.with_file_name(rf_core::identity::PORTABLE_MARKER);
        fs::write(marker, b"").expect("the marker");
        let (paths, exe) = layout(dir.path());
        assert_eq!(detect(&paths, Some(&exe)), UpdateWay::PageOnly);
    }

    /// macOS: an executable in its place in a bundle that has its Info.plist, found by its real
    /// path (a link to it counts as it).
    #[test]
    fn the_start_finds_the_app_bundle_on_macos() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = fs::canonicalize(dir.path()).expect("the real temp dir");
        let app = root.join("Applications").join("Demo.app");
        let exe = app.join("Contents").join("MacOS").join("demo");
        let paths = layout_at(&root, &exe);
        assert_eq!(
            detect(&paths, Some(&exe)),
            UpdateWay::PageOnly,
            "no Info.plist"
        );
        fs::write(app.join("Contents").join("Info.plist"), b"").expect("the plist");
        let bundle = if Os::CURRENT == Os::MacOs {
            UpdateWay::MacBundle { app: app.clone() }
        } else {
            UpdateWay::PageOnly
        };
        assert_eq!(detect(&paths, Some(&exe)), bundle);
        #[cfg(unix)]
        {
            let link = root.join("demo-link");
            std::os::unix::fs::symlink(&exe, &link).expect("a link");
            assert_eq!(detect(&paths, Some(&link)), bundle);
        }
    }

    /// Linux: the marker that install.sh leaves beside the real executable, in the folder it
    /// installs the program in for this user, which a link on the PATH leads to. A tar.gz
    /// unpacked and run where it is has no marker; a copy with the marker anywhere else (its
    /// folder copied, or run with another HOME) would have install.sh install a second copy, and
    /// only opens the page.
    #[test]
    fn the_start_finds_the_copy_install_sh_installed_on_linux() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = fs::canonicalize(dir.path()).expect("the real temp dir");
        let local_lib = |home: &Path| home.join(".local").join("lib").join(DATA_DIR_NAME);
        let exe = local_lib(&root.join("home")).join("app");
        let paths = layout_at(&root, &exe);
        assert_eq!(detect(&paths, Some(&exe)), UpdateWay::PageOnly, "unpacked");
        fs::write(exe.with_file_name(INSTALLED_MARKER), b"").expect("the marker");
        let script = if Os::CURRENT == Os::Other {
            UpdateWay::LinuxScript {
                program: exe.clone(),
            }
        } else {
            UpdateWay::PageOnly
        };
        assert_eq!(detect(&paths, Some(&exe)), script);
        // The program folder copied elsewhere, marker and all.
        let copied = root.join("elsewhere").join("app");
        let elsewhere = layout_at(&root, &copied);
        fs::write(copied.with_file_name(INSTALLED_MARKER), b"").expect("the marker");
        assert_eq!(detect(&elsewhere, Some(&copied)), UpdateWay::PageOnly);
        #[cfg(unix)]
        {
            // Started through the link on the PATH, or with HOME a link to the home folder:
            // compared by their real paths.
            let link = root.join("bin-app");
            std::os::unix::fs::symlink(&exe, &link).expect("a link");
            assert_eq!(detect(&paths, Some(&link)), script);
            let linked_home = root.join("home-link");
            std::os::unix::fs::symlink(root.join("home"), &linked_home).expect("a link");
            let through_link = layout_with(&root, &linked_home, &exe);
            assert_eq!(detect(&through_link, Some(&exe)), script);
            // Run with another HOME, whose install.sh would install elsewhere.
            let other_home = layout_with(&root, &root.join("other-home"), &exe);
            assert_eq!(detect(&other_home, Some(&exe)), UpdateWay::PageOnly);
        }
        // Portable, marker or not.
        fs::write(exe.with_file_name(rf_core::identity::PORTABLE_MARKER), b"").expect("made");
        let paths = layout_at(&root, &exe);
        assert_eq!(detect(&paths, Some(&exe)), UpdateWay::PageOnly);
    }

    #[test]
    fn the_check_is_due_a_day_after_the_last_and_when_the_clock_went_back() {
        let day = CHECK_EVERY.as_secs();
        let now = 1_800_000_000;
        assert!(due(now, None));
        assert!(!due(now, Some(now)));
        assert!(!due(now, Some(now - day + 1)));
        assert!(due(now, Some(now - day)));
        assert!(due(now, Some(now - 10 * day)));
        // A stamp in the future: the clock went back.
        assert!(due(now, Some(now + 1)));
        assert!(due(0, Some(1)));
    }

    #[test]
    fn the_stamp_round_trips_and_one_that_does_not_parse_is_none() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let data = dir.path().join("data");
        assert_eq!(read_stamp(&data), None);
        write_stamp(&data, 1_800_000_000).expect("written");
        assert_eq!(read_stamp(&data), Some(1_800_000_000));
        for odd in ["", "soon", "-5", "1.5", "18000000000000000000000"] {
            fs::write(stamp_file(&data), odd).expect("written");
            assert_eq!(read_stamp(&data), None, "{odd:?}");
        }
        fs::write(stamp_file(&data), " 42 \r\n").expect("written");
        assert_eq!(read_stamp(&data), Some(42));
        // Written through a file of its own, renamed over the stamp: none is left, and one left by
        // a write cut off is no stamp and does not stop the next.
        fs::write(data.join(STAMP_TEMP_NAME), "4").expect("written");
        assert_eq!(read_stamp(&data), Some(42));
        write_stamp(&data, 1_900_000_000).expect("written");
        assert_eq!(read_stamp(&data), Some(1_900_000_000));
        assert!(!data.join(STAMP_TEMP_NAME).exists());
    }

    #[test]
    fn only_an_installed_windows_copy_marks_that_it_runs() {
        assert!(marks_running(Os::Windows, InstallMode::Installed));
        for (os, mode) in [
            (Os::Windows, InstallMode::Portable),
            (Os::MacOs, InstallMode::Installed),
            (Os::Other, InstallMode::Installed),
            (Os::Other, InstallMode::Portable),
        ] {
            assert!(!marks_running(os, mode), "{os:?} {mode:?}");
        }
    }

    fn release(version: Version, names: &[&str]) -> Release {
        Release {
            version,
            tag: format!("v{version}"),
            page: format!("https://github.com/o/r/releases/tag/v{version}"),
            prerelease: true,
            assets: names
                .iter()
                .map(|name| Asset {
                    name: (*name).to_owned(),
                    url: format!("https://github.com/o/r/releases/download/v{version}/{name}"),
                    size: 3,
                })
                .collect(),
        }
    }

    fn entry(name: &str) -> Entry {
        Entry {
            name: name.to_owned(),
            sha256: [7; 32],
            size: 3,
        }
    }

    #[test]
    fn the_install_is_offered_only_for_a_verified_list_with_this_build_s_package() {
        let new = Version::new(0, 7, 1);
        let current = Version::new(0, 6, 0);
        let target = Target::WindowsX64;
        let package = rf_update::package_for(target, &new).expect("a package");
        let manifest = Manifest {
            version: new,
            files: vec![entry(&package)],
        };
        let with_package = release(new, &[&package]);
        let found = |signed: Signed, release: &Release| Found {
            release: release.clone(),
            signed,
        };
        let verified = || Signed::Verified(manifest.clone());
        let invalid = || Signed::Invalid(UpdateError::Signature("bad".to_owned()));
        let offer = |signed, way, target| {
            NewVersion::of(found(signed, &with_package), current, way, target).install
        };
        let bundle = || UpdateWay::MacBundle {
            app: PathBuf::from("/Applications/Demo.app"),
        };
        let script = || UpdateWay::LinuxScript {
            program: PathBuf::from("/home/u/.local/lib/demo/app"),
        };
        for way in [UpdateWay::Installer, bundle(), script()] {
            assert_eq!(
                offer(verified(), way.clone(), Some(target)),
                Ok(entry(&package)),
                "{way:?}"
            );
            assert_eq!(
                offer(invalid(), way.clone(), Some(target)),
                Err(NoInstall::Invalid)
            );
            assert_eq!(
                offer(Signed::Unsigned, way, Some(target)),
                Err(NoInstall::Unsigned)
            );
        }
        // Every Signed × way.
        let page_only = [verified(), invalid(), Signed::Unsigned];
        for signed in page_only {
            assert_eq!(
                offer(signed, UpdateWay::PageOnly, Some(target)),
                Err(NoInstall::PageOnly)
            );
        }
        assert_eq!(
            offer(invalid(), UpdateWay::Installer, Some(target)),
            Err(NoInstall::Invalid)
        );
        assert_eq!(
            offer(Signed::Unsigned, UpdateWay::Installer, Some(target)),
            Err(NoInstall::Unsigned)
        );
        // A list without this build's package, a build no release has one for, and a list
        // naming a file the release does not have: as if the release had no list.
        assert_eq!(
            offer(verified(), UpdateWay::Installer, Some(Target::WindowsArm64)),
            Err(NoInstall::Unsigned)
        );
        assert_eq!(
            offer(verified(), UpdateWay::Installer, None),
            Err(NoInstall::Unsigned)
        );
        let without_file = release(new, &[]);
        assert_eq!(
            NewVersion::of(
                found(verified(), &without_file),
                current,
                UpdateWay::Installer,
                Some(target)
            )
            .install,
            Err(NoInstall::Unsigned)
        );
        // The release and the running version go along.
        let offered = NewVersion::of(
            found(Signed::Unsigned, &with_package),
            current,
            UpdateWay::PageOnly,
            None,
        );
        assert_eq!((offered.release, offered.current), (with_package, current));
    }

    /// A release found with a list that verified, the only one the install is offered for.
    fn verified_found() -> Found {
        let version = Version::new(0, 7, 1);
        Found {
            release: release(version, &[]),
            signed: Signed::Verified(Manifest {
                version,
                files: Vec::new(),
            }),
        }
    }

    /// The way that can install a version found: the bundle and the script keep theirs only
    /// where the folder they write in can be written, and only a verified list makes them look;
    /// the installer and the page never do.
    #[test]
    fn a_way_that_writes_beside_the_app_needs_its_folder_writable() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let here = dir.path().join("Applications");
        fs::create_dir_all(&here).expect("a folder");
        let gone = dir.path().join("gone");
        let bundle_in = |folder: &Path| UpdateWay::MacBundle {
            app: folder.join("Demo.app"),
        };
        let script_in = |folder: &Path| UpdateWay::LinuxScript {
            program: folder.join("app"),
        };
        let found = verified_found();
        for way in [bundle_in(&here), script_in(&here)] {
            assert_eq!(way_now(way.clone(), Some(&found)), way);
        }
        // The probe leaves nothing behind.
        assert_eq!(fs::read_dir(&here).expect("listed").count(), 0);
        for way in [bundle_in(&gone), script_in(&gone)] {
            assert_eq!(way_now(way, Some(&found)), UpdateWay::PageOnly);
        }
        // Nothing to install: nothing is looked at, and the window tells why it cannot install
        // (`NewVersion::of`).
        let unsigned = Found {
            signed: Signed::Unsigned,
            ..verified_found()
        };
        let invalid = Found {
            signed: Signed::Invalid(UpdateError::Signature("bad".to_owned())),
            ..verified_found()
        };
        for found in [None, Some(&unsigned), Some(&invalid)] {
            assert_eq!(way_now(bundle_in(&gone), found), bundle_in(&gone));
            assert_eq!(way_now(script_in(&gone), found), script_in(&gone));
        }
        for way in [UpdateWay::Installer, UpdateWay::PageOnly] {
            assert_eq!(way_now(way.clone(), Some(&found)), way);
        }
        assert_eq!(bundle_in(&here).writes_in(), Some(here.as_path()));
        assert_eq!(script_in(&here).writes_in(), Some(here.as_path()));
    }

    /// A folder this user cannot write (a mounted disk image, a translocated app, another
    /// account's /Applications), made read-only for the test. Root writes everywhere: then the
    /// test cannot tell, and says so.
    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_cannot_take_the_new_version() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("a temp dir");
        let folder = dir.path().join("Applications");
        fs::create_dir_all(&folder).expect("a folder");
        assert!(can_write(&folder));
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("read-only");
        let writes_anyway = fs::create_dir(folder.join("tried")).is_ok();
        if writes_anyway {
            let _ = fs::remove_dir(folder.join("tried"));
        } else {
            assert!(!can_write(&folder));
            let way = UpdateWay::MacBundle {
                app: folder.join("Demo.app"),
            };
            assert_eq!(way_now(way, Some(&verified_found())), UpdateWay::PageOnly);
        }
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("writable");
        if writes_anyway {
            println!("skipped: this user writes in a read-only folder (root)");
        }
    }

    /// The version a download is of comes back from the name of its folder; a file anywhere else
    /// has none.
    #[test]
    fn a_download_says_its_version_by_its_folder() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let version = Version::new(0, 7, 12);
        let folder = download_dir(dir.path(), version).expect("a folder");
        assert_eq!(
            downloaded_version(&folder.join("package.dmg")),
            Some(version)
        );
        let prefix = download_prefix();
        for odd in [
            dir.path().join("package.dmg"),
            dir.path().join("other").join("package.dmg"),
            dir.path()
                .join(format!("{prefix}0.7-abc"))
                .join("package.dmg"),
            dir.path()
                .join(format!("{prefix}0.7.1"))
                .join("package.dmg"),
            PathBuf::from("package.dmg"),
        ] {
            assert_eq!(downloaded_version(&odd), None, "{}", odd.display());
        }
    }

    /// The page cannot install, and says why without starting anything.
    #[test]
    fn the_page_installs_nothing() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let error =
            install(&UpdateWay::PageOnly, &dir.path().join("package")).expect_err("nothing to do");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    /// The end of a check, for each who asked × what it found: the automatic check shows only
    /// a newer version, 지금 확인 says what it found or why not, and a stop says nothing.
    #[test]
    fn what_a_check_tells_depends_on_who_asked() {
        let current = Version::new(0, 6, 0);
        let found = || Found {
            release: release(Version::new(0, 7, 1), &[]),
            signed: Signed::Unsigned,
        };
        let tell = |asked, result| told(asked, result, UpdateWay::PageOnly, None, current);
        let network = || Err(UpdateError::Network("timed out".to_owned()));

        for asked in [Asked::Auto, Asked::Now] {
            let (shown, log) = tell(asked, Ok(Some(found())));
            assert_eq!(
                shown,
                Told::Found(NewVersion::of(found(), current, UpdateWay::PageOnly, None))
            );
            assert_eq!(log, None);
            // A stop as the app ends: nothing, not even in the log.
            assert_eq!(
                tell(asked, Err(UpdateError::Stopped)),
                (Told::Nothing, None)
            );
        }
        // Nothing newer.
        assert_eq!(tell(Asked::Auto, Ok(None)), (Told::Nothing, None));
        assert_eq!(
            tell(Asked::Now, Ok(None)),
            (Told::Notice(words::update_latest(&current)), None)
        );
        // A failure: the automatic check only logs it.
        let (shown, log) = tell(Asked::Auto, network());
        assert_eq!(shown, Told::Nothing);
        assert!(log.is_some_and(|line| line.contains("timed out")));
        let (shown, log) = tell(Asked::Now, network());
        assert_eq!(
            shown,
            Told::Notice(words::update_check_failed(&UpdateError::Network(
                "timed out".to_owned()
            )))
        );
        assert!(log.is_some());
        // A signed list that was refused shows the window all the same, and is logged.
        let refused = Found {
            signed: Signed::Invalid(UpdateError::Signature("wrong key".to_owned())),
            ..found()
        };
        let (shown, log) = told(
            Asked::Auto,
            Ok(Some(refused)),
            UpdateWay::Installer,
            None,
            current,
        );
        assert!(matches!(
            shown,
            Told::Found(NewVersion {
                install: Err(NoInstall::Invalid),
                ..
            })
        ));
        assert!(log.is_some_and(|line| line.contains("v0.7.1") && line.contains("wrong key")));
    }

    /// A network that serves `body` at every address.
    struct Serving(Vec<u8>);

    impl Fetch for Serving {
        fn get(&self, _url: &str, _max: u64) -> Result<Vec<u8>, UpdateError> {
            Ok(self.0.clone())
        }

        fn save(&self, _url: &str, to: &Path, _max: u64) -> Result<(), UpdateError> {
            fs::write(to, &self.0).map_err(|e| UpdateError::Io(e.to_string()))
        }
    }

    /// A network that answers nothing.
    struct Offline;

    impl Fetch for Offline {
        fn get(&self, url: &str, _max: u64) -> Result<Vec<u8>, UpdateError> {
            Err(UpdateError::Network(url.to_owned()))
        }

        fn save(&self, url: &str, _to: &Path, _max: u64) -> Result<(), UpdateError> {
            Err(UpdateError::Network(url.to_owned()))
        }
    }

    #[test]
    fn a_download_lands_in_a_fresh_folder_and_one_that_fails_leaves_nothing() {
        use sha2::{Digest, Sha256};

        let dir = tempfile::tempdir().expect("a temp dir");
        let temp = dir.path().join("tmp");
        let body = b"the installer".to_vec();
        let version = Version::new(0, 7, 1);
        let release = release(version, &["setup.exe"]);
        let good = Entry {
            name: "setup.exe".to_owned(),
            sha256: Sha256::digest(&body).into(),
            size: body.len() as u64,
        };
        let file = download(&Serving(body.clone()), &temp, &release, &good).expect("downloaded");
        assert_eq!(fs::read(&file).expect("the file"), body);
        let folder = file.parent().expect("its folder");
        assert_eq!(folder.parent(), Some(temp.as_path()));
        let name = folder
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a name");
        assert!(
            name.starts_with(&format!("{}0.7.1-", download_prefix())),
            "{name}"
        );

        // Another file than the signed list's, or no network: no file and no folder is left.
        let other = Entry {
            sha256: [7; 32],
            ..good.clone()
        };
        assert!(matches!(
            download(&Serving(body.clone()), &temp, &release, &other),
            Err(UpdateError::Mismatch(_))
        ));
        assert!(matches!(
            download(&Offline, &temp, &release, &good),
            Err(UpdateError::Network(_))
        ));
        assert_eq!(
            fs::read_dir(&temp).expect("listed").count(),
            1,
            "only the first"
        );
    }

    #[test]
    fn the_installer_runs_silently_from_its_folder_and_restarts_the_app() {
        assert_eq!(
            INSTALLER_ARGS,
            [
                "/SILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/NOCLOSEAPPLICATIONS",
                "/RFRESTART=1"
            ]
        );
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join("setup.exe");
        let command = installer_command(&file);
        assert_eq!(command.get_program(), file.as_os_str());
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, INSTALLER_ARGS.map(std::ffi::OsStr::new));
        assert_eq!(command.get_current_dir(), Some(dir.path()));
    }

    #[test]
    fn a_download_folder_is_fresh_kept_and_named_for_its_version() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let temp = dir.path().join("tmp");
        let version = Version::new(0, 7, 1);
        let first = download_dir(&temp, version).expect("a folder");
        let second = download_dir(&temp, version).expect("another folder");
        assert_ne!(first, second);
        for made in [&first, &second] {
            assert!(made.is_dir(), "kept: {}", made.display());
            assert_eq!(made.parent(), Some(temp.as_path()));
            let name = made
                .file_name()
                .and_then(|name| name.to_str())
                .expect("a name");
            let start = format!("{}0.7.1-", download_prefix());
            assert!(name.starts_with(&start), "{name}");
            assert!(name.len() > start.len(), "{name}");
            assert_eq!(fs::read_dir(made).expect("listed").count(), 0);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&first)
                .expect("its metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "only its user can use it: {mode:o}");
        }
    }

    #[test]
    fn cleaning_removes_only_download_folders_a_day_old() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let temp = dir.path().join("tmp");
        let prefix = download_prefix();
        let download = |name: &str| {
            let folder = temp.join(format!("{prefix}{name}"));
            fs::create_dir_all(folder.join("inner")).expect("a folder");
            fs::write(folder.join("setup.exe"), b"x").expect("a file");
            folder
        };
        let old = download("0.7.1-abc");
        let other = temp.join(format!("{TEMP_PREFIX}thumbs"));
        fs::create_dir_all(&other).expect("a folder");
        let plain = temp.join("someone-else");
        fs::create_dir_all(&plain).expect("a folder");
        let file = temp.join(format!("{prefix}note.txt"));
        fs::write(&file, b"x").expect("a file");

        // Nothing is a day old yet.
        assert_eq!(clean_downloads(&temp, SystemTime::now()), 0);
        assert!(old.is_dir());
        // A day and an hour later: the download goes, and nothing else.
        let later = SystemTime::now() + KEEP_DOWNLOADS + Duration::from_secs(3600);
        assert_eq!(clean_downloads(&temp, later), 1);
        assert!(!old.exists());
        assert!(other.is_dir() && plain.is_dir() && file.is_file());
        // A folder changed after `now` (the clock went back) stays.
        let new = download("0.7.2-def");
        let earlier = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(clean_downloads(&temp, earlier), 0);
        assert!(new.is_dir());
        // No temp folder: nothing to do.
        assert_eq!(clean_downloads(&dir.path().join("none"), later), 0);
    }

    /// A link with a download's name is not followed, nor removed, and a link inside a download
    /// is removed without what it points at.
    #[cfg(unix)]
    #[test]
    fn cleaning_never_follows_a_link_out_of_the_temp_folder() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let temp = dir.path().join("tmp");
        fs::create_dir_all(&temp).expect("a folder");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("a folder");
        fs::write(outside.join("keep.txt"), b"x").expect("a file");
        let prefix = download_prefix();
        let link = temp.join(format!("{prefix}0.7.1-link"));
        std::os::unix::fs::symlink(&outside, &link).expect("a link");
        let folder = temp.join(format!("{prefix}0.7.1-real"));
        fs::create_dir_all(&folder).expect("a folder");
        std::os::unix::fs::symlink(&outside, folder.join("inside")).expect("a link");

        let later = SystemTime::now() + KEEP_DOWNLOADS + Duration::from_secs(3600);
        assert_eq!(clean_downloads(&temp, later), 1);
        assert!(!folder.exists());
        assert!(fs::symlink_metadata(&link).is_ok(), "the link stays");
        assert!(outside.join("keep.txt").is_file());
    }

    /// The same with Windows junctions, which any user can make: a junction of a download
    /// folder's name is left alone, and one inside an old download folder is removed without
    /// what it points at.
    #[cfg(windows)]
    #[test]
    fn cleaning_never_follows_a_junction_out_of_the_temp_folder() {
        let junction = |at: &Path, to: &Path| {
            let made = Command::new("cmd")
                .arg("/c")
                .arg("mklink")
                .arg("/J")
                .arg(at)
                .arg(to)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("cmd runs");
            assert!(made.success(), "a junction at {}", at.display());
        };
        let dir = tempfile::tempdir().expect("a temp dir");
        let temp = dir.path().join("tmp");
        fs::create_dir_all(&temp).expect("a folder");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("a folder");
        fs::write(outside.join("keep.txt"), b"x").expect("a file");
        let prefix = download_prefix();
        let named = temp.join(format!("{prefix}0.7.1-junction"));
        junction(&named, &outside);
        let folder = temp.join(format!("{prefix}0.7.1-real"));
        fs::create_dir_all(&folder).expect("a folder");
        junction(&folder.join("inside"), &outside);

        let later = SystemTime::now() + KEEP_DOWNLOADS + Duration::from_secs(3600);
        assert_eq!(clean_downloads(&temp, later), 1);
        assert!(!folder.exists());
        assert!(fs::symlink_metadata(&named).is_ok(), "the junction stays");
        assert!(outside.join("keep.txt").is_file());
    }
}
