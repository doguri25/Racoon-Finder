//! Updates (PRD 4.3): how this copy of the app replaces itself with a newer version, when it
//! looks for one, and what the window offers for a version it found.
//!
//! - **The way** ([`UpdateWay`]) is decided once at the start ([`detect`]), from the system, the
//!   install mode and the uninstaller beside the executable, as the removal's offer is
//!   (`crate::removal`): an installed copy on Windows runs the new version's installer; every
//!   other copy (portable, macOS, Linux) is told of the new version and opens its page.
//! - **When:** the automatic check runs once a little after the start ([`FIRST_CHECK`]), and
//!   only when the last check that read the release list is a day old ([`due`], with the stamp
//!   [`STAMP_NAME`] in the data folder).
//! - **What is told** at the end of a check ([`told`]): the window of a newer version, whoever
//!   asked; for 지금 확인 also that there is none, or why the check failed; the automatic check
//!   only logs a failure.
//! - **What is offered** for a version found ([`NewVersion`]): its page always, and the install
//!   only when its signed list verified, this copy can replace itself and the list has this
//!   build's package; otherwise why not ([`NoInstall`]).
//!
//! The network itself is `rf_update`'s; the window's part is in `state::update` and
//! `controller::update`. Everything here that touches the disk runs on a worker thread, or at
//! the start before the window shows ([`detect`]).

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rf_core::{AppPaths, InstallMode, Os};
use rf_update::{Entry, Found, Release, Signed, Target, UpdateError, Version};

use crate::{removal, words};

/// How long after the start the automatic check runs: the window is up, and the folders it
/// shows are listed, before the network is asked anything.
pub const FIRST_CHECK: Duration = Duration::from_secs(30);

/// How old the last check must be before the automatic one runs again.
pub const CHECK_EVERY: Duration = Duration::from_hours(24);

/// The file in the data folder that holds the time of the last check that read the release
/// list, in seconds since the Unix epoch.
pub const STAMP_NAME: &str = "update-checked";

/// How this copy of the app replaces itself with a newer version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateWay {
    /// The new version's installer runs over this one (an installed copy on Windows).
    Installer,
    /// This copy cannot replace itself: the window opens the new version's page.
    PageOnly,
}

/// The way of a copy on `os`, installed as `mode`, with or without the uninstaller beside its
/// executable (`uninstaller`): the installer for an installed copy on Windows that has its
/// uninstaller (the installer put it there, and runs over the same folder); the page for every
/// other copy (a portable one, which no installer knows, and macOS and Linux for now).
pub fn way(os: Os, mode: InstallMode, uninstaller: bool) -> UpdateWay {
    match (os, mode, uninstaller) {
        (Os::Windows, InstallMode::Installed, true) => UpdateWay::Installer,
        _ => UpdateWay::PageOnly,
    }
}

/// The way of the app that runs as `exe` with the layout `paths` ([`way`]). Looks at the disk
/// (the uninstaller on Windows), so it runs at the start, before the window shows. `exe` is
/// `None` when the system does not say where the program is: then only the page is offered.
pub fn detect(paths: &AppPaths, exe: Option<&Path>) -> UpdateWay {
    let uninstaller = matches!(Os::CURRENT, Os::Windows)
        && exe.is_some_and(|exe| removal::uninstaller_beside(exe).is_file());
    way(Os::CURRENT, paths.mode(), uninstaller)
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

/// Writes `now` as the time of the last check that read the release list.
pub fn write_stamp(data_dir: &Path, now: u64) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    fs::write(stamp_file(data_dir), format!("{now}\n"))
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
    /// The release's signed list could not be verified (its signature, its version, or its
    /// download).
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
            (Signed::Invalid(_), UpdateWay::Installer) => Err(NoInstall::Invalid),
            (Signed::Unsigned, UpdateWay::Installer) => Err(NoInstall::Unsigned),
            (Signed::Verified(manifest), UpdateWay::Installer) => target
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
    /// The check a little after the start ([`FIRST_CHECK`]), once a day: it says nothing unless
    /// it finds a newer version.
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

#[cfg(test)]
mod tests {
    use rf_update::{Asset, Manifest, UpdateError};

    use super::*;

    #[test]
    fn only_an_installed_windows_copy_with_its_uninstaller_runs_the_installer() {
        assert_eq!(
            way(Os::Windows, InstallMode::Installed, true),
            UpdateWay::Installer
        );
        // A portable copy has no uninstaller and no installer knows it; an installed copy whose
        // uninstaller is gone is no longer what the installer made.
        assert_eq!(
            way(Os::Windows, InstallMode::Portable, true),
            UpdateWay::PageOnly
        );
        assert_eq!(
            way(Os::Windows, InstallMode::Installed, false),
            UpdateWay::PageOnly
        );
        // macOS and Linux open the page, for now.
        for os in [Os::MacOs, Os::Other] {
            for mode in [InstallMode::Installed, InstallMode::Portable] {
                for uninstaller in [false, true] {
                    assert_eq!(way(os, mode, uninstaller), UpdateWay::PageOnly);
                }
            }
        }
    }

    /// The layout of this system under `root`, with the executable in `root/bin`: installed
    /// unless the `portable` marker is beside it (not on macOS).
    fn layout(root: &Path) -> (AppPaths, PathBuf) {
        let exe = root.join("bin").join("app.exe");
        fs::create_dir_all(exe.parent().expect("a folder")).expect("made");
        let home = root.join("home");
        let base = rf_core::BaseDirs {
            app_data: Some(home.join("AppData").join("Roaming")),
            local_app_data: Some(home.join("AppData").join("Local")),
            home: Some(home),
            temp: root.join("tmp"),
        };
        let paths = AppPaths::resolve(Os::CURRENT, &exe, &base).expect("the layout");
        (paths, exe)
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
        assert_eq!(
            offer(verified(), UpdateWay::Installer, Some(target)),
            Ok(entry(&package))
        );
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
}
