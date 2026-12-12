//! Where the app keeps its settings, data, caches, logs and temporary files (PRD INST-03,
//! INST-06). The app writes nowhere else.
//!
//! An install of 0.7.1 or before kept them under the app's earlier names (PRD Q1,
//! `identity::EARLIER_*`): the app moves them to the current ones as it starts
//! ([`AppPaths::move_earlier_data`]).

use std::fmt;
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
}

/// A folder or file in which an install under the app's earlier names (0.7.1 and before, PRD Q1)
/// kept some of its data, and the one in which the app keeps the same data now
/// ([`AppPaths::earlier_places`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EarlierPlace {
    /// The folder or file under the earlier names.
    pub earlier: PathBuf,
    /// The same one under the current names: one of [`AppPaths::owned_paths`].
    pub current: PathBuf,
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
    /// Left as it is: the system refused, for example Windows while the earlier app still has a
    /// file in the folder open. The app goes on without that data.
    Failed(EarlierPlace, io::Error),
}

impl EarlierMove {
    /// The place this is about.
    pub fn place(&self) -> &EarlierPlace {
        match self {
            Self::Moved(place)
            | Self::CurrentTaken(place)
            | Self::Link(place)
            | Self::Failed(place, _) => place,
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
            Self::Failed(_, error) => {
                write!(f, "could not move {earlier} to {current}, left it: {error}")
            }
        }
    }
}

impl AppPaths {
    /// Locates the folders for the running executable on this machine.
    ///
    /// An `Err` is fatal for anything that writes: callers must not fall back to the current
    /// directory (or any other folder) in its place.
    pub fn detect() -> Result<Self> {
        let exe =
            std::env::current_exe().map_err(|e| Error::Unsupported(format!("current_exe: {e}")))?;
        Self::resolve(Os::CURRENT, &exe, &BaseDirs::from_env())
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
        paths.earlier = installed(EARLIER)?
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

    /// Moves the data of an install under the app's earlier names to the current ones
    /// ([`Self::earlier_places`]). It is meant for the very start of the app, before anything
    /// reads or makes the current folders.
    ///
    /// A place is renamed with `std::fs::rename`, never copied, and only when something is at
    /// its earlier path, that is not a symbolic link, and nothing is at its current path, not
    /// even an empty folder. Otherwise, and when the rename fails, it is left as it is and the
    /// app goes on with what the current path has (nothing: the defaults). Nothing is made.
    /// Returns what was done with each place that has something at its earlier path, in order;
    /// nothing for the others.
    pub fn move_earlier_data(&self) -> Vec<EarlierMove> {
        self.move_earlier_data_with(|from, to| std::fs::rename(from, to))
    }

    /// [`Self::move_earlier_data`] with `rename` in place of `std::fs::rename` (a test's).
    pub fn move_earlier_data_with(
        &self,
        mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> Vec<EarlierMove> {
        self.earlier
            .iter()
            .filter_map(|place| move_place(place, &mut rename))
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

/// [`AppPaths::move_earlier_data`] for one place: `None` when nothing is at its earlier path.
fn move_place(
    place: &EarlierPlace,
    rename: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> Option<EarlierMove> {
    let left = |why: fn(EarlierPlace) -> EarlierMove| Some(why(place.clone()));
    match std::fs::symlink_metadata(&place.earlier) {
        Ok(earlier) if earlier.file_type().is_symlink() => return left(EarlierMove::Link),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => return Some(EarlierMove::Failed(place.clone(), error)),
    }
    // Anything at all, a link that leads nowhere too.
    match std::fs::symlink_metadata(&place.current) {
        Ok(_) => return left(EarlierMove::CurrentTaken),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Some(EarlierMove::Failed(place.clone(), error)),
    }
    Some(match rename(&place.earlier, &place.current) {
        Ok(()) => EarlierMove::Moved(place.clone()),
        Err(error) => EarlierMove::Failed(place.clone(), error),
    })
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
