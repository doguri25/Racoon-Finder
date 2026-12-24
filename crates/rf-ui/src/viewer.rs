//! The app as the file viewer of macOS (MACX-01): "Reveal in Finder" of the other programs shows
//! the file here. Off unless the user turns it on (보기 ▸ 설정). Finder goes on as it is (MACX-03).
//!
//! It is one value of the user's global preferences, `NSFileViewer`, which names the app's bundle.
//! It is made and put back through the ledger, in the group [`GROUP`], so the clean removal
//! (`--cleanup`) puts it back too. The value names the bundle, not where it is: an app that has
//! moved needs no other. The requests come as Apple events ([`rf_platform::asked`]).
//!
//! Another file manager may take the value for itself. The app's start does not take it back: it
//! has the setting follow what is there ([`settle`]), and only the user's click makes it.

use std::path::Path;

use rf_core::{AppPaths, InstallMode};
use rf_ledger::{Change, Ledger, SystemBackend};
use rf_platform::TrashBlock;

use crate::registration::{self, RegistrationError, Settled};

/// The ledger's change group of the file viewer.
pub const GROUP: &str = "file-viewer";

/// Whether this system has a file viewer to choose: macOS. Elsewhere the settings do not show it.
pub const OFFERED: bool = rf_platform::desktop::FILE_VIEWER;

/// What the settings can offer of the file viewer, as the start finds it ([`detect`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// It can be turned on.
    Ready,
    /// The system would not find the app by its bundle later: it runs in none (a build folder),
    /// from a disk image, or from the copy that Gatekeeper makes of a download.
    NotInstalled,
}

/// Who asks for a change ([`settle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// The user, with the item of the menu.
    User,
    /// The app's start, which sets right what the setting says and never makes the change.
    Start,
}

/// What the settings can offer of the file viewer to the app that runs as `exe` with the layout
/// `paths`; `None` where the system has none ([`OFFERED`]), or does not say what runs. Looks at
/// the disk that holds the app.
pub fn detect(paths: &AppPaths, exe: Option<&Path>) -> Option<Offer> {
    let exe = exe.filter(|_| OFFERED)?;
    Some(offer(
        paths.mode(),
        rf_platform::can_trash_app_bundle(exe).err(),
    ))
}

/// The offer for an app that could not be moved out of where it is for the reason `block`: one in
/// a folder that only an administrator can change is as good as any.
fn offer(mode: InstallMode, block: Option<TrashBlock>) -> Offer {
    match (mode, block) {
        (InstallMode::Installed, None | Some(TrashBlock::FolderNotWritable)) => Offer::Ready,
        _ => Offer::NotInstalled,
    }
}

/// Has the app be the file viewer (`want`), or puts back what was there before, on the ledger of
/// `paths` with `backend`, for a worker thread of the app ([`registration::settle`]).
/// [`Settled::held`] says whether it is the file viewer afterwards.
///
/// The user's click takes the value even when another program took it from the app. The start
/// leaves it to that program and forgets the app's own change; one that a setting which is off
/// does not ask for goes back.
pub fn settle(
    paths: &AppPaths,
    backend: Box<dyn SystemBackend>,
    want: bool,
    by: By,
) -> Settled<RegistrationError> {
    registration::settle(paths, backend, GROUP, |ledger| turn(ledger, want, by))
}

fn turn(ledger: &mut Ledger, want: bool, by: By) -> Result<(), RegistrationError> {
    if !want {
        return registration::put_back(ledger, GROUP);
    }
    registration::drop_lost(ledger, GROUP)?;
    match by {
        By::User => registration::make(ledger, GROUP, vec![Change::macos_file_viewer()]),
        By::Start => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use rf_core::{BaseDirs, Os, identity};
    use rf_ledger::{FakeBackend, Value};

    use super::*;

    /// The macOS layout of an app under `root`: pure path logic on every host.
    fn layout(root: &Path) -> AppPaths {
        let base = BaseDirs {
            home: Some(root.join("home")),
            app_data: None,
            local_app_data: None,
            temp: root.join("tmp"),
        };
        let exe = root.join("The.app/Contents/MacOS/the");
        let paths = AppPaths::resolve(Os::MacOs, &exe, &base).expect("the layout");
        paths.ensure_dirs().expect("folders");
        paths
    }

    fn text(value: &str) -> Value {
        Value::Str(value.to_owned())
    }

    #[test]
    fn the_viewer_before_the_app_comes_back() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path());
        let slot = Change::macos_file_viewer().target;
        let ours = Some(text(identity::BUNDLE_ID));
        for before in [None, Some(text("com.example.other"))] {
            let fake = FakeBackend::new();
            fake.set(&slot, before.clone());
            let turn = |want, by| {
                let settled = settle(&paths, Box::new(fake.clone()), want, by);
                assert!(settled.result.is_ok(), "{:?}", settled.result);
                (settled.held, fake.get(&slot))
            };
            // The start makes nothing: not even what the setting says.
            assert_eq!(turn(true, By::Start), (false, before.clone()));
            assert_eq!(turn(true, By::User), (true, ours.clone()));
            assert_eq!(turn(true, By::User), (true, ours.clone()));
            assert_eq!(turn(true, By::Start), (true, ours.clone()));
            assert_eq!(turn(false, By::User), (false, before.clone()));
            assert_eq!(turn(false, By::Start), (false, before.clone()));
            // A change the setting does not ask for (the settings were not saved) goes back.
            assert_eq!(turn(true, By::User), (true, ours.clone()));
            assert_eq!(turn(false, By::Start), (false, before));
        }
    }

    #[test]
    fn a_viewer_that_took_the_place_keeps_it_until_the_user_says_otherwise() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path());
        let slot = Change::macos_file_viewer().target;
        let ours = Some(text(identity::BUNDLE_ID));
        for theirs in [Some(text("com.example.other")), None] {
            let fake = FakeBackend::new();
            let turn = |want, by| {
                let settled = settle(&paths, Box::new(fake.clone()), want, by);
                assert!(settled.result.is_ok(), "{:?}", settled.result);
                (settled.held, fake.get(&slot))
            };
            assert_eq!(turn(true, By::User), (true, ours.clone()));
            fake.set(&slot, theirs.clone());
            assert_eq!(turn(true, By::Start), (false, theirs.clone()));
            assert_eq!(turn(true, By::User), (true, ours.clone()));
            fake.set(&slot, theirs.clone());
            assert_eq!(turn(false, By::User), (false, theirs));
        }
    }

    #[test]
    fn an_app_the_system_would_not_find_again_is_not_offered() {
        for (block, expected) in [
            (None, Offer::Ready),
            // An app that an administrator put in place.
            (Some(TrashBlock::FolderNotWritable), Offer::Ready),
            (Some(TrashBlock::NotInBundle), Offer::NotInstalled),
            (Some(TrashBlock::Translocated), Offer::NotInstalled),
            (Some(TrashBlock::ReadOnlyVolume), Offer::NotInstalled),
        ] {
            assert_eq!(offer(InstallMode::Installed, block), expected, "{block:?}");
            assert_eq!(offer(InstallMode::Portable, block), Offer::NotInstalled);
        }
        let root = tempfile::tempdir().expect("a temp dir");
        assert_eq!(detect(&layout(root.path()), None), None);
    }
}
