//! Where the app keeps its settings, data, caches, logs and temporary files (PRD INST-03,
//! INST-06). The app writes nowhere else.
//!
//! An install of 0.7.1 or before kept them under the app's earlier names (PRD Q1,
//! `identity::EARLIER_*`): the app moves them to the current ones as it starts
//! ([`AppPaths::move_earlier_data`]), unless an app runs on them. What could not be moved is used
//! where it is until a later start moves it ([`AppPaths::detect`]).

use std::fmt;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Error, PathError, Result};
use crate::identity::{
    BUNDLE_ID, DATA_DIR_NAME, EARLIER_BUNDLE_ID, EARLIER_DATA_DIR_NAME, PORTABLE_DATA_DIR,
    PORTABLE_MARKER,
};
use crate::os::Os;
use crate::vpath::VPath;

const CONFIG: &str = "config";
const STATE: &str = "state";
const CACHE: &str = "cache";
const LOGS: &str = "logs";
const TMP: &str = "tmp";

/// The name of the app's instance lock in its data folder ([`AppPaths::data_dir`]): a running app
/// holds the system's file lock on it (`File::try_lock`) for as long as it runs, as 0.7.1 and
/// before did under the earlier names ([`instance_lock_held`]).
pub const INSTANCE_LOCK_FILE: &str = "instance.lock";

/// The names an installed layout is made of: the current ones, or the earlier ones.
#[derive(Clone, Copy, Debug)]
struct Names {
    data_dir: &'static str,
    bundle_id: &'static str,
}

const CURRENT: Names = Names {
    data_dir: DATA_DIR_NAME,
    bundle_id: BUNDLE_ID,
};

/// The names up to 0.7.1, before PRD Q1 settled the spelling.
const EARLIER: Names = Names {
    data_dir: EARLIER_DATA_DIR_NAME,
    bundle_id: EARLIER_BUNDLE_ID,
};

/// How the app was installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InstallMode {
    /// Per-user folders chosen by the operating system.
    Installed,
    /// Everything lives in a `data` folder next to the executable (PRD INST-06).
    Portable,
}

/// The per-user base folders [`AppPaths::resolve`] builds on.
///
/// Fields a host does not provide (for example `app_data` on macOS) stay `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BaseDirs {
    /// The user's home folder (`HOME`).
    pub home: Option<PathBuf>,
    /// The roaming application data folder (`%APPDATA%`).
    pub app_data: Option<PathBuf>,
    /// The local application data folder (`%LOCALAPPDATA%`).
    pub local_app_data: Option<PathBuf>,
    /// The folder for temporary files in installed mode.
    pub temp: PathBuf,
}

impl BaseDirs {
    /// Reads `HOME`, `APPDATA` and `LOCALAPPDATA` (empty values count as unset) and the
    /// system temp folder.
    pub fn from_env() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            home: var("HOME"),
            app_data: var("APPDATA"),
            local_app_data: var("LOCALAPPDATA"),
            temp: std::env::temp_dir(),
        }
    }
}

/// The folders the app owns. Every file the app writes goes into one of them.
///
/// - Settings TOML: [`config_dir`](Self::config_dir).
/// - Ledger, job journal, metadata DB, index snapshots: [`data_dir`](Self::data_dir).
/// - Thumbnails and other rebuildable data: [`cache_dir`](Self::cache_dir).
/// - Logs: [`log_dir`](Self::log_dir).
/// - Temporary files, named with `identity::TEMP_PREFIX`: [`temp_dir`](Self::temp_dir).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPaths {
    mode: InstallMode,
    config: PathBuf,
    data: PathBuf,
    cache: PathBuf,
    log: PathBuf,
    temp: PathBuf,
    preferences: Option<PathBuf>,
    owned: Vec<PathBuf>,
    program: Option<PathBuf>,
    earlier: Vec<EarlierPlace>,
    /// The instance locks of [`Self::resolve`]'s layout under the earlier and the current names.
    instance_locks: Vec<PathBuf>,
}

/// A folder or file in which an install under the app's earlier names (0.7.1 and before, PRD Q1)
/// kept some of its data, and the one in which the app keeps the same data now
/// ([`AppPaths::earlier_places`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EarlierPlace {
    /// The folder or file under the earlier names.
    pub earlier: PathBuf,
    /// The same one under the current names: one of [`AppPaths::owned_paths`] of
    /// [`AppPaths::resolve`]'s layout.
    pub current: PathBuf,
}

impl EarlierPlace {
    /// Whether the data is still at the earlier path: something is there that is not a symbolic
    /// link, and nothing at all is at the current path, not even an empty folder or a link that
    /// leads nowhere. Such a place is what [`AppPaths::move_earlier_data`] renames, and what
    /// [`AppPaths::detect`] keeps the earlier path of. A path that cannot be looked at counts as
    /// not unmoved.
    pub fn is_unmoved(&self) -> bool {
        matches!(look(self), Look::Unmoved)
    }
}

/// What [`AppPaths::move_earlier_data`] did with an [`EarlierPlace`] that has something at its
/// earlier path.
#[derive(Debug)]
pub enum EarlierMove {
    /// Renamed: the earlier folder or file now has the current name.
    Moved(EarlierPlace),
    /// Left as it is: something is at the current path already, if only an empty folder.
    CurrentTaken(EarlierPlace),
    /// Left as it is: the earlier path is a symbolic link.
    Link(EarlierPlace),
    /// Left as it is, as every place is on this start: an app runs on the data, as the instance
    /// lock (the path) is held ([`AppPaths::instance_locks`]), whether the app under the earlier
    /// names or this one on what a move left. The app uses the earlier place where it is
    /// ([`AppPaths::detect`]), so a second start shows the app that runs, and the next start
    /// tries again.
    InUse(EarlierPlace, PathBuf),
    /// Left as it is: the rename failed, for example on Windows while the earlier app still has
    /// a file in the folder open. The app uses the earlier place where it is this run
    /// ([`AppPaths::detect`]), and the next start tries again.
    Failed(EarlierPlace, io::Error),
    /// Left as it is, as is the current path: one of them could not be looked at. The app uses
    /// the current path.
    Unreadable(EarlierPlace, io::Error),
}

impl EarlierMove {
    /// The place this is about.
    pub fn place(&self) -> &EarlierPlace {
        match self {
            Self::Moved(place)
            | Self::CurrentTaken(place)
            | Self::Link(place)
            | Self::InUse(place, _)
            | Self::Failed(place, _)
            | Self::Unreadable(place, _) => place,
        }
    }
}

impl fmt::Display for EarlierMove {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let EarlierPlace { earlier, current } = self.place();
        let (earlier, current) = (earlier.display(), current.display());
        match self {
            Self::Moved(_) => write!(f, "moved {earlier} to {current}"),
            Self::CurrentTaken(_) => {
                write!(f, "left {earlier} as it is: {current} is there already")
            }
            Self::Link(_) => write!(f, "left {earlier} as it is: it is a symbolic link"),
            Self::InUse(_, lock) => write!(
                f,
                "left {earlier} as it is: an app runs on the data ({} is held), the next start \
                 tries again",
                lock.display()
            ),
            Self::Failed(_, error) => write!(
                f,
                "could not move {earlier} to {current} ({error}): using it where it is, \
                 the next start tries again"
            ),
            Self::Unreadable(_, error) => write!(
                f,
                "left {earlier} as it is: it or {current} could not be looked at: {error}"
            ),
        }
    }
}

impl AppPaths {
    /// Locates the folders for the running executable on this machine: [`Self::resolve`]'s
    /// layout, with the earlier path kept for each earlier place whose data has not moved
    /// ([`Self::keep_unmoved_earlier_places`]). After a move that failed, the app so runs on the
    /// earlier folder or file until a later start moves it.
    ///
    /// An `Err` is fatal for anything that writes: callers must not fall back to the current
    /// directory (or any other folder) in its place.
    pub fn detect() -> Result<Self> {
        let exe =
            std::env::current_exe().map_err(|e| Error::Unsupported(format!("current_exe: {e}")))?;
        Ok(Self::resolve(Os::CURRENT, &exe, &BaseDirs::from_env())?.keep_unmoved_earlier_places())
    }

    /// This layout with the earlier path kept for each earlier place that
    /// [`EarlierPlace::is_unmoved`] ([`Self::keep_earlier_places_where`]). It looks at the two
    /// paths of each place and changes nothing on disk.
    #[must_use]
    pub fn keep_unmoved_earlier_places(self) -> Self {
        self.keep_earlier_places_where(EarlierPlace::is_unmoved)
    }

    /// This layout with the earlier path kept for each earlier place for which `unmoved` holds:
    /// every path of the layout at or under the place's current path (the config, data, cache,
    /// log and temp folders, the preferences file, the owned paths) is taken at or under its
    /// earlier path instead, so the app reads, makes and removes what is there. The earlier
    /// places themselves stay as they are, for the next move. A portable layout has none.
    #[must_use]
    pub fn keep_earlier_places_where(
        mut self,
        mut unmoved: impl FnMut(&EarlierPlace) -> bool,
    ) -> Self {
        let places = std::mem::take(&mut self.earlier);
        for place in places.iter().filter(|place| unmoved(place)) {
            for path in [
                &mut self.config,
                &mut self.data,
                &mut self.cache,
                &mut self.log,
                &mut self.temp,
            ]
            .into_iter()
            .chain(self.preferences.as_mut())
            .chain(self.owned.iter_mut())
            {
                keep_earlier(path, place);
            }
        }
        self.earlier = places;
        self
    }

    /// Computes the layout for `os` from the executable path and the base folders.
    /// Nothing is created or written; see [`ensure_dirs`](Self::ensure_dirs).
    ///
    /// Except on macOS, a file named `identity::PORTABLE_MARKER` next to `exe` selects
    /// portable mode, which ignores `base` entirely.
    pub fn resolve(os: Os, exe: &Path, base: &BaseDirs) -> Result<Self> {
        require_absolute(exe)?;
        if os != Os::MacOs
            && let Some(dir) = exe.parent()
            && dir.join(PORTABLE_MARKER).is_file()
        {
            return Ok(Self::portable(&dir.join(PORTABLE_DATA_DIR)));
        }
        require_absolute(&base.temp)?;
        let installed = |names: Names| -> Result<Self> {
            let temp = base.temp.clone();
            Ok(match os {
                Os::Windows => {
                    let app_data = required(base.app_data.as_deref(), "APPDATA")?;
                    let local_app_data = required(base.local_app_data.as_deref(), "LOCALAPPDATA")?;
                    Self::windows(app_data, local_app_data, temp, names)
                }
                Os::MacOs => Self::macos(required(base.home.as_deref(), "HOME")?, temp, names),
                Os::Other => Self::other(required(base.home.as_deref(), "HOME")?, temp, names),
            })
        };
        let mut paths = installed(CURRENT)?;
        // The same layout under the earlier names, owned path for owned path.
        let earlier = installed(EARLIER)?;
        paths.instance_locks = vec![
            earlier.data.join(INSTANCE_LOCK_FILE),
            paths.data.join(INSTANCE_LOCK_FILE),
        ];
        paths.earlier = earlier
            .owned
            .into_iter()
            .zip(paths.owned.iter().cloned())
            .map(|(earlier, current)| EarlierPlace { earlier, current })
            .collect();
        Ok(paths)
    }

    fn portable(root: &Path) -> Self {
        Self {
            mode: InstallMode::Portable,
            config: root.join(CONFIG),
            data: root.join(STATE),
            cache: root.join(CACHE),
            log: root.join(LOGS),
            temp: root.join(TMP),
            preferences: None,
            owned: vec![root.to_path_buf()],
            program: None,
            earlier: Vec::new(),
            instance_locks: Vec::new(),
        }
    }

    /// Settings roam with the user profile. The data folder holds per-machine state
    /// (ledger, file IDs, index), so it stays in the local profile.
    fn windows(app_data: &Path, local_app_data: &Path, temp: PathBuf, names: Names) -> Self {
        let roaming = app_data.join(names.data_dir);
        let local = local_app_data.join(names.data_dir);
        Self {
            mode: InstallMode::Installed,
            config: roaming.clone(),
            data: local.join(STATE),
            cache: local.join(CACHE),
            log: local.join(LOGS),
            temp,
            preferences: None,
            owned: vec![roaming, local],
            program: None,
            earlier: Vec::new(),
            instance_locks: Vec::new(),
        }
    }

    fn macos(home: &Path, temp: PathBuf, names: Names) -> Self {
        let library = home.join("Library");
        let support = library.join("Application Support").join(names.bundle_id);
        let caches = library.join("Caches").join(names.bundle_id);
        let logs = library.join("Logs").join(names.bundle_id);
        let plist = library
            .join("Preferences")
            .join(format!("{}.plist", names.bundle_id));
        Self {
            mode: InstallMode::Installed,
            config: support.clone(),
            data: support.join(STATE),
            cache: caches.clone(),
            log: logs.clone(),
            temp,
            preferences: Some(plist.clone()),
            owned: vec![support, caches, logs, plist],
            program: None,
            earlier: Vec::new(),
            instance_locks: Vec::new(),
        }
    }

    /// Development layout for targets the product does not ship on; on Linux, the layout of the
    /// tar.gz's `install.sh`, which puts the program in `~/.local/lib/<DATA_DIR_NAME>`.
    fn other(home: &Path, temp: PathBuf, names: Names) -> Self {
        let local = home.join(".local");
        let root = local.join("share").join(names.data_dir);
        Self {
            mode: InstallMode::Installed,
            config: root.join(CONFIG),
            data: root.join(STATE),
            cache: root.join(CACHE),
            log: root.join(LOGS),
            temp,
            preferences: None,
            owned: vec![root],
            program: Some(local.join("lib").join(names.data_dir)),
            earlier: Vec::new(),
            instance_locks: Vec::new(),
        }
    }

    pub fn mode(&self) -> InstallMode {
        self.mode
    }

    /// Settings files.
    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    /// Ledger, job journal, metadata DB and index snapshots.
    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    /// Thumbnails and other data that can be rebuilt.
    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }

    pub fn log_dir(&self) -> &Path {
        &self.log
    }

    /// Temporary files and folders, named with `identity::TEMP_PREFIX`.
    pub fn temp_dir(&self) -> &Path {
        &self.temp
    }

    /// The macOS preferences property list, if this layout has one.
    pub fn preferences_file(&self) -> Option<&Path> {
        self.preferences.as_deref()
    }

    /// The folder the system's own install script puts the program in, for this layout: on Linux
    /// (and other Unix systems), `~/.local/lib/<DATA_DIR_NAME>`, where the tar.gz's `install.sh`
    /// installs it. `None` on Windows and macOS (whose installer and app bundle are known by what
    /// is beside the executable) and for a portable copy.
    pub fn installed_program_dir(&self) -> Option<&Path> {
        self.program.as_deref()
    }

    /// Everything the app owns outside the shared temp folder: the paths an
    /// uninstaller or a "reset all data" command removes (PRD INST-03).
    pub fn owned_paths(&self) -> &[PathBuf] {
        &self.owned
    }

    /// Where an install under the app's earlier names (0.7.1 and before, PRD Q1) kept its data
    /// on this layout, each with where the app keeps the same data now ([`Self::owned_paths`],
    /// in their order): on Windows the roaming and the local folder (`%APPDATA%` and
    /// `%LOCALAPPDATA%` with `identity::EARLIER_DATA_DIR_NAME`); on macOS the Application
    /// Support, Caches and Logs folders and the preferences file named with
    /// `identity::EARLIER_BUNDLE_ID`; elsewhere `~/.local/share/<EARLIER_DATA_DIR_NAME>`. None for a
    /// portable copy, whose folder has no name of the app's.
    pub fn earlier_places(&self) -> &[EarlierPlace] {
        &self.earlier
    }

    /// The instance lock files ([`INSTANCE_LOCK_FILE`]) a running app holds, whose data
    /// [`Self::move_earlier_data`] must not move: the one in the data folder of this layout under
    /// the app's earlier names, which 0.7.1 and before held and which this app holds while it
    /// runs on an earlier data folder a move left, then the one under the current names, which
    /// this app holds while it runs on the current data folder, the rest maybe still on what a
    /// move left. None for a portable copy.
    pub fn instance_locks(&self) -> &[PathBuf] {
        &self.instance_locks
    }

    /// Moves the data of an install under the app's earlier names to the current ones
    /// ([`Self::earlier_places`]). It is meant for the very start of the app, before anything
    /// reads or makes the current folders, and before the app takes its own instance lock.
    ///
    /// A place is renamed with `std::fs::rename`, never copied, and only when
    /// [`EarlierPlace::is_unmoved`]. Otherwise it is left as it is, and the app uses what the
    /// current path has. Before the first rename, the instance locks ([`Self::instance_locks`])
    /// are looked at ([`instance_lock_held`]): while an app holds one, it runs on the data, and
    /// nothing is moved on this start ([`EarlierMove::InUse`]). When the rename fails, the place
    /// is left too. Either way [`Self::detect`] then keeps the earlier path for this run, and the
    /// next start tries again. Nothing is made. Returns what was done with each place that has
    /// something at its earlier path, in order; nothing for the others.
    pub fn move_earlier_data(&self) -> Vec<EarlierMove> {
        self.move_earlier_data_with(instance_lock_held, |from, to| std::fs::rename(from, to))
    }

    /// [`Self::move_earlier_data`] with `lock_held` in place of [`instance_lock_held`] and
    /// `rename` in place of `std::fs::rename` (a test's). `lock_held` is asked about the instance
    /// locks at most once each, and only when there is a place to move.
    pub fn move_earlier_data_with(
        &self,
        mut lock_held: impl FnMut(&Path) -> bool,
        mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> Vec<EarlierMove> {
        // Looked at as the first place to move is met, before its rename, and then kept.
        let (mut looked, mut held) = (false, None);
        let mut in_use = || {
            if !looked {
                looked = true;
                held = self
                    .instance_locks
                    .iter()
                    .find(|lock| lock_held(lock))
                    .cloned();
            }
            held.clone()
        };
        self.earlier
            .iter()
            .filter_map(|place| move_place(place, &mut in_use, &mut rename))
            .collect()
    }

    /// Creates the config, data, cache, log and temp folders (and their parents)
    /// if they are missing. Creates nothing else.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            self.config_dir(),
            self.data_dir(),
            self.cache_dir(),
            self.log_dir(),
            self.temp_dir(),
        ] {
            if let Err(e) = std::fs::create_dir_all(dir) {
                return Err(Error::io("create_dir_all", VPath::local(dir)?, e));
            }
        }
        Ok(())
    }
}

/// `path` at or under `place.current` taken at or under `place.earlier` instead; any other path
/// is left as it is.
fn keep_earlier(path: &mut PathBuf, place: &EarlierPlace) {
    if let Ok(rest) = path.strip_prefix(&place.current) {
        // Joining an empty rest would add a separator at the end.
        *path = if rest.as_os_str().is_empty() {
            place.earlier.clone()
        } else {
            place.earlier.join(rest)
        };
    }
}

/// What is at an [`EarlierPlace`]'s two paths.
enum Look {
    /// Nothing at the earlier path.
    Nothing,
    /// A symbolic link at the earlier path.
    Link,
    /// Something at the earlier path, and something at the current one, a link that leads
    /// nowhere too.
    CurrentTaken,
    /// Something at the earlier path that is not a link, and nothing at the current one.
    Unmoved,
    /// One of them could not be looked at.
    Unreadable(io::Error),
}

fn look(place: &EarlierPlace) -> Look {
    match std::fs::symlink_metadata(&place.earlier) {
        Ok(earlier) if earlier.file_type().is_symlink() => return Look::Link,
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Look::Nothing,
        Err(error) => return Look::Unreadable(error),
    }
    match std::fs::symlink_metadata(&place.current) {
        Ok(_) => Look::CurrentTaken,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Look::Unmoved,
        Err(error) => Look::Unreadable(error),
    }
}

/// [`AppPaths::move_earlier_data`] for one place: `None` when nothing is at its earlier path.
/// `in_use` is the instance lock an app holds, if any.
fn move_place(
    place: &EarlierPlace,
    in_use: &mut impl FnMut() -> Option<PathBuf>,
    rename: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> Option<EarlierMove> {
    let found = look(place);
    let place = place.clone();
    Some(match found {
        Look::Nothing => return None,
        Look::Link => EarlierMove::Link(place),
        Look::CurrentTaken => EarlierMove::CurrentTaken(place),
        Look::Unreadable(error) => EarlierMove::Unreadable(place, error),
        Look::Unmoved => {
            if let Some(lock) = in_use() {
                return Some(EarlierMove::InUse(place, lock));
            }
            match rename(&place.earlier, &place.current) {
                Ok(()) => EarlierMove::Moved(place),
                Err(error) => EarlierMove::Failed(place, error),
            }
        }
    })
}

/// Whether a running app holds the instance lock `lock` ([`INSTANCE_LOCK_FILE`]), looked at as
/// the app takes it: the system's file lock, `File::try_lock` (`flock(2)` on Unix, `LockFileEx`
/// on Windows), which another process, or another open of the file in this one, holds. The file
/// is opened to read and never made; the lock taken to look is let go at once. A file that is
/// not there, or cannot be opened, or a lock the system refuses for another reason, has no app
/// behind it.
pub fn instance_lock_held(lock: &Path) -> bool {
    File::open(lock).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

fn require_absolute(path: &Path) -> Result<(), PathError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(PathError::NotAbsolute(path.to_string_lossy().into_owned()))
    }
}

/// A base folder the chosen layout needs: it must be set and absolute.
fn required<'a>(dir: Option<&'a Path>, var: &'static str) -> Result<&'a Path> {
    let dir = dir.ok_or(Error::MissingEnv(var))?;
    require_absolute(dir)?;
    Ok(dir)
}
