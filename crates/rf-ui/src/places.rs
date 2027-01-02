//! The places of the sidebar: the user's well-known folders, the drives, and the places of the
//! shell, 내 PC and 휴지통 (NAV-16, [`shell_places`]).
//!
//! The first two lists ask the system (the shell's known folders on Windows, the file system
//! for the drives and their free space), which can block on a slow or sleeping drive, so the
//! functions here are called on a worker thread, never on the UI thread. The places of the
//! shell are known without a look.

use rf_core::VPath;
use rf_platform::{DiskId, DiskSpace, FoundRoot, KnownFolder, RootKind};
use rf_vfs::ShellPlace;

use crate::stickers::Label;
use crate::tree::TreeRowData;
use crate::words;

/// What kind of place a sidebar row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    /// One of the user's well-known folders, under "즐겨찾기", as long as the user has not
    /// edited the list.
    Favorite(KnownFolder),
    /// A folder the user keeps under "즐겨찾기" (NAV-05), once they have edited the list: added,
    /// dropped in, renamed or moved.
    Kept,
    /// A collection (FIND-07), under "모음", which shows while there is one. It is a list, as the
    /// places of the shell are.
    Collection,
    /// All that has one label, under "라벨과 태그", which shows while something has one. It is a list too.
    Label(Label),
    /// All that has one tag, after the labels.
    Tag,
    /// A drive or mounted volume, under "드라이브".
    Drive,
    /// A place of the shell (NAV-16): 내 PC, first under "드라이브", or 휴지통, after the drives.
    /// It is a list, not a folder of the tree: it has no folders below it.
    Shell(ShellPlace),
}

impl PlaceKind {
    /// Whether the place is listed under "즐겨찾기": a well-known folder or one the user keeps.
    pub fn is_favorite(self) -> bool {
        matches!(self, PlaceKind::Favorite(_) | PlaceKind::Kept)
    }

    /// Whether it lists what has one label or one tag.
    pub fn is_worn(self) -> bool {
        matches!(self, PlaceKind::Label(_) | PlaceKind::Tag)
    }

    /// Whether the system has it, not the user's own lists: 내 PC, a drive or 휴지통.
    pub fn is_found(self) -> bool {
        matches!(self, PlaceKind::Drive | PlaceKind::Shell(_))
    }
}

/// 내 PC and 휴지통 as places of the sidebar: the first goes before the drives, the second after
/// them ([`AppState::set_places`](crate::state::AppState::set_places)).
pub fn shell_places() -> [Place; 2] {
    [ShellPlace::Computer, ShellPlace::Trash].map(|place| Place {
        label: words::shell_place(place).to_owned(),
        path: place.path(),
        kind: PlaceKind::Shell(place),
        space: None,
        ejects: None,
    })
}

/// The position among the `rows` of the sidebar's folder tree, whose roots are `places`, where
/// the group "최근 폴더" shows: right before the first row of a place that is no favorite (the
/// first collection, or the drives, under "드라이브"), else after the last row. The group is made of rows that are no folders
/// of the tree, so the tree's own rows keep their numbers and the window's list has the group's
/// rows between them.
pub fn recent_slot(rows: &[TreeRowData], places: &[Place]) -> usize {
    rows.iter()
        .position(|row| {
            row.root
                .and_then(|root| places.get(root))
                .is_some_and(|place| !place.kind.is_favorite())
        })
        .unwrap_or(rows.len())
}

/// The position among the `rows` of the sidebar's folder tree, whose roots are `places`, where the head
/// "라벨과 태그" shows: right before the first label or tag, or where that would be while they are folded away,
/// before the first place that the system has. It comes after the group of recent folders where both are to
/// show at one place.
pub fn worn_slot(rows: &[TreeRowData], places: &[Place]) -> usize {
    rows.iter()
        .position(|row| {
            let place = row.root.and_then(|root| places.get(root));
            place.is_some_and(|place| place.kind.is_worn() || place.kind.is_found())
        })
        .unwrap_or(rows.len())
}

/// One row of the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The name the row shows.
    pub label: String,
    /// The folder the row opens.
    pub path: VPath,
    pub kind: PlaceKind,
    /// The size and free space of a drive, when the system tells; `None` for a favorite.
    pub space: Option<DiskSpace>,
    /// For a drive that the user takes away and 꺼내기 is for, the disk it is on, which goes with all its
    /// volumes ([`MountedRoot::ejects`](rf_platform::MountedRoot::ejects)).
    pub ejects: Option<DiskId>,
}

impl Place {
    /// The place's name in the language of the moment (I18N-01): the name the app gives a
    /// well-known folder, a place of the shell or a drive is given again. A name of the user's
    /// (a favorite they keep) or of the system's (a volume's own) stays.
    pub fn relabel(&mut self) {
        match self.kind {
            PlaceKind::Favorite(folder) => words::favorite(folder).clone_into(&mut self.label),
            PlaceKind::Shell(place) => words::shell_place(place).clone_into(&mut self.label),
            PlaceKind::Drive => {
                if let Some(kind) = named_root(&self.path) {
                    self.label = drive_label(&kind);
                }
            }
            // What a label is called is known where the names are that the user gave.
            PlaceKind::Kept | PlaceKind::Collection | PlaceKind::Label(_) | PlaceKind::Tag => {}
        }
    }

    /// Whether it is on a disk that the user plugs in and pulls out. 꺼내기 is for the share of a server too
    /// on macOS, which may go by itself, and whose size is that of what others have on the server.
    pub fn is_plugged_in(&self) -> bool {
        let share = self.path.as_local().map(DiskId::alone);
        self.ejects.is_some() && self.ejects != share
    }
}

/// What the app calls the drive at `path`, when it names it itself ([`drive_label`]): `/` on
/// macOS and Linux, a drive's letter on Windows, as [`rf_platform::mounted_roots`] finds them.
/// `None` for a volume, which shows the name of the folder it is mounted on.
fn named_root(path: &VPath) -> Option<RootKind> {
    let local = path.as_local()?;
    if cfg!(windows) {
        let text = local.to_str()?;
        let mut chars = text.chars();
        let letter = chars.next().filter(char::is_ascii_alphabetic)?;
        (chars.as_str() == ":\\").then(|| RootKind::Letter(letter.to_ascii_uppercase()))
    } else {
        (local == std::path::Path::new("/")).then_some(RootKind::System)
    }
}

/// The places of the sidebar as the last look at the drives found them, and what is new since the one
/// before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundPlaces {
    /// The well-known folders, 내 PC, the drives and 휴지통.
    pub all: Vec<Place>,
    /// The top folders of the disks that came: none that was only not there to be read for a while, or that
    /// was there under another path.
    pub came: Vec<VPath>,
    /// Those of the disks that went. One whose place another disk has taken is in both lists.
    pub pulled: Vec<VPath>,
}

/// The user's well-known folders that the system defines, in the order of
/// [`KnownFolder::ALL`], under their [`words::favorite`] names. Blocks; call it on a worker
/// thread.
pub fn favorites() -> Vec<Place> {
    KnownFolder::ALL
        .into_iter()
        .filter_map(|folder| {
            Some(Place {
                label: words::favorite(folder).to_owned(),
                path: rf_platform::known_folder(folder)?,
                kind: PlaceKind::Favorite(folder),
                space: None,
                ejects: None,
            })
        })
        .collect()
}

/// The drive `found` as a place, with its space: a Windows drive under [`words::drive_letter`], `/` under
/// [`words::system_disk`], another volume under the name of the folder it is mounted on.
pub fn drive(found: FoundRoot) -> Place {
    Place {
        label: drive_label(&found.root.kind),
        path: found.root.path,
        kind: PlaceKind::Drive,
        space: found.space,
        ejects: found.root.ejects,
    }
}

/// The name the window gives a drive of `kind`.
pub fn drive_label(kind: &RootKind) -> String {
    match kind {
        RootKind::System => words::system_disk().to_owned(),
        RootKind::Letter(letter) => words::drive_letter(*letter),
        RootKind::Volume(name) => name.to_string_lossy().into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_are_in_sidebar_order() {
        let labels = [
            (KnownFolder::Home, "홈"),
            (KnownFolder::Desktop, "바탕 화면"),
            (KnownFolder::Documents, "문서"),
            (KnownFolder::Downloads, "다운로드"),
            (KnownFolder::Pictures, "사진"),
            (KnownFolder::Music, "음악"),
            (KnownFolder::Videos, "동영상"),
        ];
        let expected: Vec<Place> = labels
            .iter()
            .filter_map(|&(folder, label)| {
                Some(Place {
                    label: label.to_owned(),
                    path: rf_platform::known_folder(folder)?,
                    kind: PlaceKind::Favorite(folder),
                    space: None,
                    ejects: None,
                })
            })
            .collect();
        assert_eq!(favorites(), expected);
        // Every test machine has a home folder, and it comes first.
        assert_eq!(expected[0].kind, PlaceKind::Favorite(KnownFolder::Home));
    }

    /// A place the app names itself takes its name in the language of the moment; a name of
    /// the user's or of a volume's stays.
    #[test]
    fn places_the_app_names_take_their_names_again() {
        use crate::i18n::{Lang, Localizer, speaking};

        let english = Localizer::new(Lang::En);
        let [mut computer, mut trash] = shell_places();
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let mut system = Place {
            label: drive_label(&RootKind::System),
            path: VPath::local(root).expect("a local path"),
            kind: PlaceKind::Drive,
            space: None,
            ejects: None,
        };
        let usb = std::env::temp_dir().join("USB");
        let mut volume = Place {
            label: "USB".to_owned(),
            path: VPath::local(&usb).expect("a local path"),
            kind: PlaceKind::Drive,
            space: None,
            ejects: None,
        };
        let mut kept = Place {
            label: "내 문서".to_owned(),
            kind: PlaceKind::Kept,
            ..volume.clone()
        };
        let mut documents = Place {
            label: words::favorite(KnownFolder::Documents).to_owned(),
            kind: PlaceKind::Favorite(KnownFolder::Documents),
            ..volume.clone()
        };
        speaking(Lang::En, || {
            for place in [
                &mut computer,
                &mut trash,
                &mut system,
                &mut volume,
                &mut kept,
                &mut documents,
            ] {
                place.relabel();
            }
        });
        assert_eq!(computer.label, english.text("place-computer", &[]));
        assert_eq!(trash.label, english.text("place-trash", &[]));
        let system_name = if cfg!(windows) {
            english.text("place-local-disk", &[("letter", "C".into())])
        } else {
            english.text("place-system-disk", &[])
        };
        assert_eq!(system.label, system_name);
        assert_eq!(volume.label, "USB");
        assert_eq!(kept.label, "내 문서");
        assert_eq!(documents.label, english.text("place-documents", &[]));
        trash.relabel();
        assert_eq!(trash.label, "휴지통");
    }

    #[test]
    fn drives_are_named_by_their_kind() {
        assert_eq!(drive_label(&RootKind::System), "시스템 디스크");
        assert_eq!(drive_label(&RootKind::Letter('C')), "로컬 디스크 (C:)");
        assert_eq!(drive_label(&RootKind::Letter('D')), "드라이브 (D:)");
        assert_eq!(drive_label(&RootKind::Volume("USB".into())), "USB");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_drives_include_root() {
        let found = loop {
            let look = rf_platform::Look::begin(|| {});
            assert!(look.wait(std::time::Duration::from_secs(60)));
            let found = look.found();
            // The test of an eject beside this one keeps every look from a disk for a moment.
            if found.silent.is_empty() {
                break found;
            }
            std::thread::yield_now();
        };
        let drives: Vec<Place> = found.roots.into_iter().map(drive).collect();
        let root = &drives[0];
        assert_eq!(
            root.path,
            VPath::local("/").expect("the root is a local path")
        );
        assert_eq!(root.label, "시스템 디스크");
        assert_eq!(root.kind, PlaceKind::Drive);
        let space = root.space.expect("the root's space is known");
        assert!(space.total > 0 && space.available <= space.total);
        assert!(drives.iter().all(|drive| drive.kind == PlaceKind::Drive));
        // Each volume is listed once.
        for (i, drive) in drives.iter().enumerate() {
            assert!(
                drives[..i].iter().all(|other| other.path != drive.path),
                "{drives:?}"
            );
        }
    }
}
