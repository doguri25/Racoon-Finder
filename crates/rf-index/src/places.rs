//! Where the files of this computer are that are searched ([`places_of_this_pc`]), and what of it is left
//! out ([`LeaveOut`]).
//!
//! What a person has made comes first, and what programs keep for themselves is left out unless it is asked
//! for. A drive counts when it proves to be a disk of this computer: what can be taken out, a server and a
//! drive that a program plays do not.
//!
//! The drives are listed without a look at any, and then each is asked on a thread of its own what it is
//! (`ask_each`). So one that hangs holds up none of the others.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, slice, thread};

use rf_core::{BUNDLES, Os, VPath};
use rf_platform::{
    DiskId, KnownFolder, Medium, Mount, RootKind, disk_of, fixed_disk_of, is_on_server,
    known_folder, listed_roots, medium_of, system_folders, trash_folders,
};
use rf_vfs::NameFolding;

use crate::left_out::below;

/// A folder that is searched with all that is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub root: PathBuf,
    /// What the user knows it by. Several places may be one to the user.
    pub shown: String,
    /// The id of the volume (`rf_platform::Mount::id`): another disk may come to be in the same place.
    pub volume: String,
    /// The disk that it is on. What is on one disk is read in turn. `None` is a disk of its own.
    pub disk: Option<DiskId>,
    /// Whether to walk all of it takes long: on a disk that turns, or that does not say what it is.
    pub slow: bool,
    /// The folders that are read before all others, in this order, each with what is in it.
    pub first: Vec<PathBuf>,
    pub leave_out: LeaveOut,
}

/// What of a place is not searched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeaveOut {
    /// These folders, and all that is in them.
    pub folders: Vec<PathBuf>,
    /// What is in the folders of these names, wherever they are. The folders themselves are found.
    pub names: Vec<OsString>,
    /// The same for the folders whose names end in one of these: `app`.
    pub packages: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub searched: Vec<Place>,
    /// The drives that are not searched, as they are shown.
    pub left_out: Vec<String>,
    /// The drives of which it is not known yet whether they are searched. They are to be asked again.
    pub silent: Vec<SilentDrive>,
}

/// A drive that was asked what it is, and has not answered yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SilentDrive {
    pub root: PathBuf,
    pub shown: String,
}

/// How long a drive has to say what it is. A disk that sleeps takes longer, and is asked again later: the
/// others are not to wait for it.
const PATIENCE: Duration = Duration::from_secs(2);

/// The drives that have not answered yet.
static OPEN: Mutex<Vec<Question>> = Mutex::new(Vec::new());

/// What is searched on this computer: with the folders of the system and the programs if `system_too`, and
/// the folders `recent`, where the user was last, among the first.
///
/// It asks each drive what it is, and waits some seconds at most. What one says after that is known when
/// this is called again.
pub fn places_of_this_pc(system_too: bool, recent: &[PathBuf]) -> Places {
    let ask = |all: &[Asked]| ask_each(&OPEN, all, PATIENCE, about);
    Pc::this_one().places(system_too, recent, &ask)
}

/// A drive or a folder that may be searched.
#[derive(Clone, Debug)]
struct Asked {
    root: PathBuf,
    shown: String,
    /// It has the files of the user, and is searched whatever it is.
    is_own: bool,
}

/// What is known of it then.
#[derive(Clone, Debug)]
enum Said {
    Volume(Volume),
    /// Nothing can be read there, as in a reader without a card.
    Nothing,
    Silence,
}

/// A drive that is being asked.
struct Question {
    root: PathBuf,
    is_own: bool,
    answer: Receiver<Option<Volume>>,
}

/// Asks each of `all` what it is (`about`), and waits for the answers no longer than `within`.
///
/// One that has not answered stays in `open`, and is not asked anew: so a drive that hangs holds one thread,
/// however often this is called.
fn ask_each(
    open: &Mutex<Vec<Question>>,
    all: &[Asked],
    within: Duration,
    about: impl Fn(&Path, bool) -> Option<Volume> + Clone + Send + 'static,
) -> Vec<Said> {
    // Somebody else who asks waits until this is through, and then has what is left.
    let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
    let place_in = |open: &[Question], asked: &Asked| {
        let mut open = open.iter();
        open.position(|one| one.root == asked.root && one.is_own == asked.is_own)
    };
    for asked in all {
        if place_in(&open, asked).is_some() {
            continue;
        }
        let (tell, answer) = mpsc::channel();
        let (root, is_own, about) = (asked.root.clone(), asked.is_own, about.clone());
        let started = thread::Builder::new()
            .name("index-drive".to_owned())
            .spawn(move || {
                // If nobody hears it, nobody wants to know.
                let _ = tell.send(about(&root, is_own));
            });
        // Without a thread it is silent, and asked the next time.
        if started.is_ok() {
            open.push(Question {
                root: asked.root.clone(),
                is_own,
                answer,
            });
        }
    }
    let until = Instant::now() + within;
    let said = all.iter().map(|asked| {
        let Some(at) = place_in(&open, asked) else {
            return Said::Silence;
        };
        let left = until.saturating_duration_since(Instant::now());
        let said = match open[at].answer.recv_timeout(left) {
            Ok(Some(volume)) => Said::Volume(volume),
            Err(RecvTimeoutError::Timeout) => return Said::Silence,
            Ok(None) | Err(RecvTimeoutError::Disconnected) => Said::Nothing,
        };
        open.swap_remove(at);
        said
    });
    said.collect()
}

/// A volume, as it says of itself.
#[derive(Clone, Debug)]
struct Volume {
    id: String,
    disk: Option<DiskId>,
    /// Whether it is a disk of this computer, and nothing to be taken out.
    is_fixed: bool,
    medium: Medium,
}

/// One that is not searched, of which nothing else counts.
const ELSEWHERE: Volume = Volume {
    id: String::new(),
    disk: None,
    is_fixed: false,
    medium: Medium::Unknown,
};

/// Asks the volume with the top folder `root` what it is, for as long as it takes. `None` if it cannot be
/// read.
///
/// What is not searched is asked no more than it takes to know that. This is for a server above all: one
/// that is switched off keeps everybody waiting who looks at it, on Windows and on a Mac for a minute and
/// more.
fn about(root: &Path, is_own: bool) -> Option<Volume> {
    if !is_own && is_on_server(root) {
        return Some(ELSEWHERE);
    }
    fs::metadata(root).ok()?;
    let fixed = fixed_disk_of(root);
    if !is_own && fixed.is_none() {
        return Some(ELSEWHERE);
    }
    Some(Volume {
        id: Mount::of(root)
            .map(|mount| mount.id().to_owned())
            .unwrap_or_default(),
        is_fixed: fixed.is_some(),
        disk: fixed.or_else(|| disk_of(root).ok()),
        medium: medium_of(root),
    })
}

/// A drive, or a volume that is mounted.
#[derive(Clone, Debug)]
struct Drive {
    root: PathBuf,
    shown: String,
}

/// The folders of a computer that decide what is searched.
#[derive(Clone, Debug)]
struct Pc {
    os: Os,
    home: Option<PathBuf>,
    /// The desktop, the documents and the downloads.
    near: Vec<PathBuf>,
    /// Those beside the home that are there: `/Applications` and the folder for all users.
    shared: Vec<PathBuf>,
    /// The folders in the home where the clouds keep theirs, in the midst of what the apps keep.
    clouds: Vec<PathBuf>,
    drives: Vec<Drive>,
    /// Where the system and the programs are, and where they keep what is theirs.
    system: Vec<PathBuf>,
    /// What other users of this computer have.
    others: Vec<PathBuf>,
    temporary: Vec<PathBuf>,
    bins: Vec<PathBuf>,
}

impl Pc {
    fn this_one() -> Pc {
        let os = Os::CURRENT;
        let known = |folder| known_folder(folder).and_then(|folder| native(&folder));
        let home = known(KnownFolder::Home);
        let in_home = |names: &[&str]| home.iter().map(|home| join(home, names)).collect();
        let drives = if os == Os::Other {
            Vec::new()
        } else {
            drives()
        };
        let near = [
            KnownFolder::Desktop,
            KnownFolder::Documents,
            KnownFolder::Downloads,
        ];
        let mut pc = Pc {
            os,
            near: near.into_iter().filter_map(known).collect(),
            shared: Vec::new(),
            clouds: Vec::new(),
            drives,
            system: system_folders().iter().filter_map(native).collect(),
            others: Vec::new(),
            temporary: vec![std::env::temp_dir()],
            bins: trash_folders().iter().filter_map(native).collect(),
            home: None,
        };
        match os {
            Os::Windows => {
                let apps: Vec<PathBuf> = in_home(&["AppData"]);
                let temporary = apps.iter().map(|apps| join(apps, &["Local", "Temp"]));
                pc.temporary.extend(temporary);
                let system = pc.system.iter().map(|folder| folder.join("Temp"));
                pc.temporary.extend(system);
                pc.system.extend(apps);
                pc.others = home.as_deref().map(other_profiles).unwrap_or_default();
            }
            Os::MacOs => {
                // Not `/System`: what is there is elsewhere a second time.
                pc.system = in_home(&["Library"]);
                pc.temporary.extend(in_home(&["Library", "Caches"]));
                pc.clouds = there(vec![
                    in_home(&["Library", "Mobile Documents"]),
                    in_home(&["Library", "CloudStorage"]),
                ]);
                pc.shared = there(vec![vec!["/Users/Shared".into(), "/Applications".into()]]);
            }
            Os::Other => {
                pc.system.clear();
                pc.temporary.extend(in_home(&[".cache"]));
            }
        }
        pc.home = home;
        pc
    }

    /// `ask` asks some volumes at once what they are.
    fn places(
        &self,
        system_too: bool,
        recent: &[PathBuf],
        ask: &dyn Fn(&[Asked]) -> Vec<Said>,
    ) -> Places {
        // The whole drive of the home on Windows, and elsewhere what is the user's of the one volume.
        let own: Vec<&PathBuf> = match self.os {
            Os::Windows => Vec::new(),
            _ => self.home.iter().chain(&self.shared).collect(),
        };
        // They are in a folder that is left out, so each is a place of its own.
        let clouds = self.clouds.iter().filter(|_| !system_too);
        let shown_home = || match (self.os, &self.home) {
            (Os::Other, Some(home)) => home.to_string_lossy().into_owned(),
            _ => "/".to_owned(),
        };
        let own = own.into_iter().chain(clouds).map(|root| Asked {
            root: root.clone(),
            shown: shown_home(),
            is_own: true,
        });
        let has_home = |root: &Path| {
            let home = self.home.as_deref().filter(|_| self.os == Os::Windows);
            home.is_some_and(|home| below(home, root, NameFolding::of(self.os)).is_some())
        };
        let drives = self.drives.iter().map(|drive| Asked {
            root: drive.root.clone(),
            shown: drive.shown.clone(),
            is_own: has_home(&drive.root),
        });
        let asked: Vec<Asked> = own.chain(drives).collect();
        let said = ask(&asked);
        let mut all: Vec<(Asked, Said)> = asked.into_iter().zip(said).collect();

        let has_own = all
            .iter()
            .any(|(asked, said)| asked.is_own && !matches!(said, Said::Nothing));
        if let Some(home) = self.home.as_ref().filter(|_| !has_own) {
            // On no drive that is known: a folder of a server.
            let home = Asked {
                root: home.clone(),
                shown: home.to_string_lossy().into_owned(),
                is_own: true,
            };
            let said = ask(slice::from_ref(&home));
            all.extend(said.into_iter().map(|said| (home.clone(), said)));
        }

        let mut places = Places::default();
        for (asked, said) in all {
            let Asked {
                root,
                shown,
                is_own,
            } = asked;
            match said {
                Said::Nothing => {}
                Said::Silence => places.silent.push(SilentDrive { root, shown }),
                // A computer that is played by a program may say of its disks what it likes: what the user
                // has is not to be missing for that.
                Said::Volume(volume) if is_own || volume.is_fixed => {
                    let place = self.place(&root, shown, volume, system_too, recent);
                    places.searched.push(place);
                }
                Said::Volume(_) => places.left_out.push(shown),
            }
        }
        places
    }

    fn place(
        &self,
        root: &Path,
        shown: String,
        volume: Volume,
        system_too: bool,
        recent: &[PathBuf],
    ) -> Place {
        let folding = NameFolding::of(self.os);
        let is_in_it = |folder: &&PathBuf| below(folder, root, folding).is_some();
        let mut first: Vec<PathBuf> = Vec::new();
        for folder in self.near.iter().chain(recent).chain(&self.home) {
            if is_in_it(&folder) && !first.contains(folder) {
                first.push(folder.clone());
            }
        }
        let bins = self.bins.iter().cloned().chain(self.bins_of_drive(root));
        let of_programs = self.system.iter().chain(&self.others);
        let of_programs = of_programs.cloned().chain(self.own_of_drive(root));
        let mut folders: Vec<PathBuf> = self.temporary.iter().cloned().chain(bins).collect();
        if !system_too {
            folders.extend(of_programs);
        }
        folders.retain(|folder| {
            let way = below(folder, root, folding);
            way.is_some_and(|way| way != Path::new(""))
        });
        folders.sort();
        // One that is in another says nothing more, nor does one that is there already, written otherwise.
        let all = std::mem::take(&mut folders);
        for folder in &all {
            let is_in = |other: &PathBuf| below(folder, other, folding);
            let is_deeper = |way: PathBuf| way != Path::new("");
            if !all.iter().any(|other| is_in(other).is_some_and(is_deeper))
                && !folders.iter().any(|other| is_in(other).is_some())
            {
                folders.push(folder.clone());
            }
        }
        let mut names = vec![OsString::from("node_modules")];
        if !system_too {
            names.push(".git".into());
        }
        let packages: &[&str] = match self.os {
            Os::MacOs => &BUNDLES,
            _ => &[],
        };
        Place {
            root: root.to_path_buf(),
            shown,
            volume: volume.id,
            disk: volume.disk,
            slow: volume.medium != Medium::Solid,
            first,
            leave_out: LeaveOut {
                folders,
                names,
                packages: packages.iter().map(|&it| it.to_owned()).collect(),
            },
        }
    }

    /// The bins that a drive has in its top folder.
    fn bins_of_drive(&self, root: &Path) -> Option<PathBuf> {
        match self.os {
            Os::Windows => Some(root.join("$RECYCLE.BIN")),
            Os::MacOs => Some(root.join(".Trashes")),
            Os::Other => None,
        }
    }

    /// What the system keeps for itself in the top folder of a drive, and lets nobody read.
    fn own_of_drive(&self, root: &Path) -> Vec<PathBuf> {
        let names: &[&str] = match self.os {
            Os::Windows => &["System Volume Information"],
            Os::MacOs => &[
                ".Spotlight-V100",
                ".fseventsd",
                ".DocumentRevisions-V100",
                ".TemporaryItems",
            ],
            Os::Other => &[],
        };
        names.iter().map(|name| root.join(name)).collect()
    }
}

/// The folder as the system calls it.
fn native(folder: &VPath) -> Option<PathBuf> {
    folder.as_local().map(Path::to_path_buf)
}

fn join(folder: &Path, names: &[&str]) -> PathBuf {
    names
        .iter()
        .fold(folder.to_path_buf(), |path, name| path.join(name))
}

/// Those that are folders, and no links.
fn there(folders: Vec<Vec<PathBuf>>) -> Vec<PathBuf> {
    let is_folder = |path: &PathBuf| {
        let kind = fs::symlink_metadata(path).map(|meta| meta.file_type());
        kind.is_ok_and(|kind| kind.is_dir())
    };
    folders.into_iter().flatten().filter(is_folder).collect()
}

/// All there are, with those that do not answer.
fn drives() -> Vec<Drive> {
    let roots = listed_roots().into_iter();
    roots
        .filter_map(|listed| {
            let shown = match listed.kind {
                // What is the user's there is taken one by one.
                RootKind::System => return None,
                RootKind::Letter(letter) => format!("{letter}:"),
                RootKind::Volume(name) => name.to_string_lossy().into_owned(),
            };
            let root = native(&listed.path)?;
            Some(Drive { root, shown })
        })
        .collect()
}

/// The folders of the other users, beside that of the user or where Windows has them: not the one that all
/// share.
fn other_profiles(home: &Path) -> Vec<PathBuf> {
    let Some(shared) = std::env::var_os("PUBLIC").map(PathBuf::from) else {
        return Vec::new();
    };
    shared
        .parent()
        .map(|profiles| profiles_in(profiles, &[home, &shared]))
        .unwrap_or_default()
}

/// The folders in `profiles`, by name, without `but`.
fn profiles_in(profiles: &Path, but: &[&Path]) -> Vec<PathBuf> {
    let is = |name: &OsStr, other: &Path| {
        let other = other.file_name();
        other.is_some_and(|other| name.eq_ignore_ascii_case(other))
    };
    let entries = fs::read_dir(profiles).into_iter().flatten().flatten();
    let mut found: Vec<PathBuf> = entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !but.iter().any(|other| is(&entry.file_name(), other)))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A top folder in the way of this system: `c` stands for a drive.
    fn drive(name: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("{name}:\\"))
        } else {
            Path::new("/").join(name)
        }
    }

    fn at(drive_name: &str, names: &[&str]) -> PathBuf {
        join(&drive(drive_name), names)
    }

    /// A computer with Windows: the home on `c`, the documents and more on `d`, a stick in `e`.
    fn windows() -> Pc {
        let drives = ["c", "d", "e"].map(|name| Drive {
            root: drive(name),
            shown: format!("{}:", name.to_uppercase()),
        });
        Pc {
            os: Os::Windows,
            home: Some(at("c", &["Users", "me"])),
            near: vec![
                at("c", &["Users", "me", "Desktop"]),
                at("d", &["Documents"]),
            ],
            shared: Vec::new(),
            clouds: Vec::new(),
            drives: drives.into(),
            system: vec![
                at("c", &["Windows"]),
                at("c", &["Program Files"]),
                at("c", &["Users", "me", "AppData"]),
            ],
            others: vec![at("c", &["Users", "you"])],
            temporary: vec![
                at("c", &["Windows", "Temp"]),
                at("c", &["Users", "me", "AppData", "Local", "Temp"]),
            ],
            bins: Vec::new(),
        }
    }

    fn mac() -> Pc {
        let home = at("Users", &["me"]);
        let library = home.join("Library");
        Pc {
            os: Os::MacOs,
            near: vec![home.join("Desktop"), home.join("Documents")],
            shared: vec![at("Users", &["Shared"]), drive("Applications")],
            clouds: vec![
                library.join("Mobile Documents"),
                library.join("CloudStorage"),
            ],
            drives: vec![Drive {
                root: at("Volumes", &["Data"]),
                shown: "Data".to_owned(),
            }],
            system: vec![library.clone()],
            others: Vec::new(),
            temporary: vec![library.join("Caches")],
            bins: vec![home.join(".Trash")],
            home: Some(home),
        }
    }

    /// `e` is to be taken out, and all others are disks of their own that turn not.
    fn volume(root: &Path) -> Volume {
        let name = root.to_string_lossy().into_owned();
        let is_fixed = root != drive("e");
        Volume {
            id: format!("id of {name}"),
            disk: Some(DiskId::new(name)),
            is_fixed,
            medium: Medium::Solid,
        }
    }

    impl Pc {
        /// What is searched if each answers as `about` says.
        fn told(
            &self,
            system_too: bool,
            recent: &[PathBuf],
            about: &dyn Fn(&Path) -> Volume,
        ) -> Places {
            self.places(system_too, recent, &|all| {
                let said = all.iter().map(|asked| Said::Volume(about(&asked.root)));
                said.collect()
            })
        }
    }

    fn roots(places: &Places) -> Vec<PathBuf> {
        let places = places.searched.iter();
        places.map(|place| place.root.clone()).collect()
    }

    #[test]
    fn a_drive_that_is_no_disk_is_named_as_left_out() {
        let places = windows().told(false, &[], &volume);
        assert_eq!(roots(&places), [drive("c"), drive("d")]);
        assert_eq!(places.searched[0].shown, "C:");
        assert_eq!(places.left_out, ["E:"]);
    }

    #[test]
    fn the_drive_of_the_home_is_always_searched() {
        // A computer that is played by a program, whose disks are all to be taken out.
        let played = |root: &Path| Volume {
            is_fixed: false,
            ..volume(root)
        };
        let places = windows().told(false, &[], &played);
        assert_eq!(roots(&places), [drive("c")]);
        assert_eq!(places.left_out, ["D:", "E:"]);

        // The home is on a server, and no drive has it.
        let home = at("server", &["me"]);
        let pc = Pc {
            home: Some(home.clone()),
            ..windows()
        };
        let places = pc.told(false, &[], &volume);
        assert_eq!(roots(&places), [drive("c"), drive("d"), home]);

        let linux = Pc {
            os: Os::Other,
            drives: Vec::new(),
            ..windows()
        };
        let places = linux.told(false, &[], &played);
        assert_eq!(roots(&places), [at("c", &["Users", "me"])]);
    }

    #[test]
    fn a_drive_that_does_not_answer_is_named_as_such() {
        let but = |silent: &[&str], empty: &[&str]| {
            let is_one_of = |names: &[&str], root: &Path| names.iter().any(|it| drive(it) == root);
            windows().places(false, &[], &|all| {
                let said = all.iter().map(|asked| {
                    if is_one_of(silent, &asked.root) {
                        Said::Silence
                    } else if is_one_of(empty, &asked.root) {
                        Said::Nothing
                    } else {
                        Said::Volume(volume(&asked.root))
                    }
                });
                said.collect()
            })
        };
        let silent = |name: &str| SilentDrive {
            root: drive(name),
            shown: format!("{}:", name.to_uppercase()),
        };
        let places = but(&["d"], &[]);
        assert_eq!(roots(&places), [drive("c")]);
        assert_eq!(places.left_out, ["E:"]);
        assert_eq!(places.silent, [silent("d")]);

        // The home is on a drive that is there, so it is no folder of a server.
        let places = but(&["c"], &["e"]);
        assert_eq!(roots(&places), [drive("d")]);
        assert_eq!(places.left_out, Vec::<String>::new());
        assert_eq!(places.silent, [silent("c")]);
        let places = but(&[], &["c"]);
        assert_eq!(roots(&places), [drive("d"), at("c", &["Users", "me"])]);
    }

    #[test]
    fn a_drive_that_hangs_holds_up_no_other_and_one_thread() {
        let all = ["c", "d"].map(|name| Asked {
            root: drive(name),
            shown: name.to_owned(),
            is_own: false,
        });
        let open = Mutex::new(Vec::new());
        // `d` does not answer until somebody lets it.
        let (let_it, is_let) = mpsc::channel::<()>();
        let (is_let, asked) = (Arc::new(Mutex::new(is_let)), Arc::new(AtomicUsize::new(0)));
        let count = Arc::clone(&asked);
        let about = move |root: &Path, _: bool| {
            if root == drive("d") {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = is_let.lock().unwrap().recv();
            }
            Some(volume(root))
        };
        // However little time there is, the other one has answered at last.
        let ask = || ask_each(&open, &all, Duration::from_millis(5), about.clone());
        for _ in 0..3 {
            loop {
                let said = ask();
                assert!(matches!(said[1], Said::Silence));
                if matches!(said[0], Said::Volume(_)) {
                    break;
                }
            }
        }
        // It is not asked again while it has not answered, and what it says at last is heard.
        let_it.send(()).unwrap();
        while !matches!(ask()[1], Said::Volume(_)) {}
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_unknown_medium_counts_as_slow() {
        for (medium, slow) in [
            (Medium::Solid, false),
            (Medium::Spinning, true),
            (Medium::Unknown, true),
            (Medium::Network, true),
        ] {
            let about = |root: &Path| Volume {
                medium,
                ..volume(root)
            };
            let places = windows().told(false, &[], &about);
            assert!(places.searched.iter().all(|place| place.slow == slow));
        }
    }

    #[test]
    fn other_profiles_are_left_out() {
        let places = windows().told(false, &[], &volume);
        let out = &places.searched[0].leave_out.folders;
        assert!(out.contains(&at("c", &["Users", "you"])));
        assert!(!out.contains(&at("c", &["Users", "me"])));

        let dir = tempfile::tempdir().unwrap();
        for name in ["me", "you", "Public", "Default"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        fs::write(dir.path().join("desktop.ini"), "").unwrap();
        let (home, shared) = (dir.path().join("ME"), dir.path().join("Public"));
        assert_eq!(
            profiles_in(dir.path(), &[&home, &shared]),
            [dir.path().join("Default"), dir.path().join("you")]
        );
    }

    #[test]
    fn with_system_folders_only_temporary_files_bins_and_node_modules_are_left_out() {
        let places = windows().told(true, &[], &volume);
        let out = &places.searched[0].leave_out;
        let mut expected = vec![
            at("c", &["$RECYCLE.BIN"]),
            at("c", &["Users", "me", "AppData", "Local", "Temp"]),
            at("c", &["Windows", "Temp"]),
        ];
        expected.sort();
        assert_eq!(out.folders, expected);
        assert_eq!(out.names, ["node_modules"]);

        // Without them, what is in a folder that is left out is not named by itself.
        let places = windows().told(false, &[], &volume);
        let out = &places.searched[0].leave_out;
        let mut expected = vec![
            at("c", &["$RECYCLE.BIN"]),
            at("c", &["System Volume Information"]),
            at("c", &["Program Files"]),
            at("c", &["Windows"]),
            at("c", &["Users", "me", "AppData"]),
            at("c", &["Users", "you"]),
        ];
        expected.sort();
        assert_eq!(out.folders, expected);
        assert_eq!(out.names, ["node_modules", ".git"]);
        // What is on another drive is no matter of this one.
        assert_eq!(places.searched[1].leave_out.folders.len(), 2);
    }

    #[test]
    fn a_folder_that_is_written_in_two_ways_is_left_out_all_the_same() {
        let mut pc = windows();
        // As in the variables of the system, and as the folder is called.
        let other = at("c", &["windows", "TEMP"]);
        pc.temporary.push(other.clone());
        let places = pc.told(true, &[], &volume);
        let mut out = places.searched[0].leave_out.folders.clone();
        let of_it = [at("c", &["Windows", "Temp"]), other];
        out.retain(|folder| of_it.contains(folder));
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn what_is_near_to_the_user_comes_first() {
        let recent = [
            at("d", &["school", "2026"]),
            at("c", &["Users", "me", "Desktop"]),
            at("e", &["stick"]),
        ];
        let places = windows().told(false, &recent, &volume);
        let home = at("c", &["Users", "me"]);
        assert_eq!(places.searched[0].first, [home.join("Desktop"), home]);
        assert_eq!(
            places.searched[1].first,
            [at("d", &["Documents"]), at("d", &["school", "2026"])]
        );
    }

    #[test]
    fn on_a_mac_the_folders_of_the_user_are_one_line_and_the_library_is_left_out() {
        let home = at("Users", &["me"]);
        let places = mac().told(false, &[], &volume);
        assert_eq!(
            roots(&places),
            [
                home.clone(),
                at("Users", &["Shared"]),
                drive("Applications"),
                home.join("Library").join("Mobile Documents"),
                home.join("Library").join("CloudStorage"),
                at("Volumes", &["Data"]),
            ]
        );
        let shown: Vec<&str> = places.searched.iter().map(|it| it.shown.as_str()).collect();
        assert_eq!(shown, ["/", "/", "/", "/", "/", "Data"]);
        let out = &places.searched[0].leave_out;
        assert!(out.folders.contains(&home.join("Library")));
        assert!(out.folders.contains(&home.join(".Trash")));
        assert!(out.packages.iter().any(|package| package == "app"));

        // With the library the clouds are in the home, and nothing is there twice.
        let places = mac().told(true, &[], &volume);
        assert_eq!(places.searched.len(), 4);
        let out = &places.searched[0].leave_out;
        assert!(out.folders.contains(&home.join("Library").join("Caches")));
        assert!(!out.folders.contains(&home.join("Library")));
    }

    /// It must only ask: what it says of the computer that the tests run on is not known.
    #[test]
    fn the_places_of_this_computer_are_told() {
        let places = places_of_this_pc(false, &[]);
        if known_folder(KnownFolder::Home).is_some() {
            assert_ne!(places.searched.len(), 0);
        }
        for place in &places.searched {
            assert!(place.root.is_absolute() && !place.shown.is_empty());
        }
    }
}
