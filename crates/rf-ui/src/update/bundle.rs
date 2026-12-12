//! [`UpdateWay::MacBundle`](super::UpdateWay::MacBundle): the app bundle on macOS replaces
//! itself with the new version's, from the disk image the update downloaded (PRD 4.3).
//!
//! All of it runs on a worker, after the image's size and SHA-256 are the signed list's:
//!
//! 1. A copy of the old app that an earlier update left aside (`.<name>.app.old`) is removed:
//!    one that cannot be is said, and nothing is handed over (the helper would stop at it, after
//!    the app has ended, every time). Then the image is attached read-only, without a Finder
//!    window, at `mnt` in the download folder (`hdiutil attach`, [`attach_args`]).
//! 2. Its app, `<DISPLAY_NAME>.app`, must be this app (`CFBundleIdentifier` is `BUNDLE_ID`) at
//!    the version the update is for (`CFBundleShortVersionString`), read with `plutil`
//!    ([`plist_args`]).
//! 3. It is copied beside the running app as the hidden `.<name>.app.new`, after any copy an
//!    earlier try left there is removed (`ditto`).
//! 4. The image is detached, with `-force` on a second try ([`detach_args`]), whatever the
//!    steps after its attach did; and after an attach that failed, when something was mounted
//!    all the same (one cut short at its limit).
//! 5. The helper [`SCRIPT`] starts ([`helper_args`]), and the app ends the normal way.
//!
//! Any of these that fails leaves the running app as it was, says why, and the app goes on. The
//! helper waits for the app's process to end, moves the app aside as `.<name>.app.old`, moves the
//! new one into its place and opens it, then removes the old one. If the app cannot be moved
//! aside, it stays and opens. If the new one cannot be moved in, the old one goes back to its
//! place and opens; should even that fail, the old one opens from its hidden name and the new
//! one stays beside it, for the user to put back. Whatever fails, an app opens (Review Focus 5).
//! The update downloads with curl, which sets no quarantine on what it writes, so the new app
//! opens without Gatekeeper's question of a first start.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use rf_core::identity::{BUNDLE_ID, DISPLAY_NAME};
use rf_update::Version;

use super::helper;

/// The helper that swaps the apps once the app has ended, run by [`helper::command`] with
/// [`helper_args`]: `$1` the app's process, `$2` the app, `$3` the new app beside it, `$4` the
/// place the app is moved aside to, `$5` the program that opens an app (`/usr/bin/open`), `$6`
/// how many seconds it waits for the process to end.
pub const SCRIPT: &str = r#"pid=$1 app=$2 new=$3 aside=$4 open=$5 wait=$6
waited=0
while kill -0 "$pid" 2>/dev/null; do
	if [ "$waited" -ge "$wait" ]; then
		echo "the app (process $pid) still runs after $wait s: nothing was replaced"
		rm -rf "$new"
		exit 1
	fi
	sleep 1
	waited=$((waited + 1))
done
echo "the app (process $pid) has ended"
rm -rf "$aside"
if [ -e "$aside" ] || ! mv "$app" "$aside"; then
	echo "$app could not be moved aside: it stays as it was"
	rm -rf "$new"
	"$open" "$app"
	exit 1
fi
if ! mv "$new" "$app"; then
	echo "the new version could not be moved to $app: the old one goes back"
	if mv "$aside" "$app"; then
		rm -rf "$new"
		"$open" "$app"
	else
		echo "the old version could not go back either: it opens from $aside"
		echo "the new version stays at $new"
		"$open" "$aside"
	fi
	exit 1
fi
echo "the new version is at $app"
rm -rf "$aside"
"$open" "$app"
"#;

/// The folder in the download folder the disk image is attached at.
pub const MOUNT_NAME: &str = "mnt";

/// How long attaching the disk image may take at most (it is checked as it is attached).
const ATTACH_LIMIT: Duration = Duration::from_secs(120);

/// How long copying the new app may take at most.
const COPY_LIMIT: Duration = Duration::from_secs(300);

/// How long each try to detach the disk image may take at most.
const DETACH_LIMIT: Duration = Duration::from_secs(60);

/// The programs the install calls, each by its absolute path. The app's are the system's
/// ([`Tools::system`]); the tests give stand-ins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tools {
    /// Attaches and detaches the disk image.
    pub hdiutil: PathBuf,
    /// Reads a key of an `Info.plist`.
    pub plutil: PathBuf,
    /// Copies an app bundle whole (its signature, links and attributes).
    pub ditto: PathBuf,
    /// Opens an app; the helper's.
    pub open: PathBuf,
}

impl Tools {
    /// The system's, in `/usr/bin`.
    pub fn system() -> Tools {
        Tools {
            hdiutil: PathBuf::from("/usr/bin/hdiutil"),
            plutil: PathBuf::from("/usr/bin/plutil"),
            ditto: PathBuf::from("/usr/bin/ditto"),
            open: PathBuf::from("/usr/bin/open"),
        }
    }
}

/// Where the install of the app bundle `app` from a disk image works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    /// The downloaded disk image.
    pub image: PathBuf,
    /// The download folder, which holds the disk image and the log.
    pub folder: PathBuf,
    /// Where the disk image is attached: [`MOUNT_NAME`] in the download folder.
    pub mount: PathBuf,
    /// The new version's app in the attached image: `<DISPLAY_NAME>.app` at its top.
    pub in_image: PathBuf,
    /// Where the new app is copied, beside the running one: `.<name>.app.new`.
    pub new: PathBuf,
    /// Where the helper moves the running app aside: `.<name>.app.old`.
    pub aside: PathBuf,
}

/// Where the install of the app bundle `app` from the disk image `image`, in its download
/// folder, works ([`Places`]); `None` for paths without a folder. Pure.
pub fn places(app: &Path, image: &Path) -> Option<Places> {
    let folder = image.parent()?;
    let parent = app.parent()?;
    let name = app.file_name()?;
    let hidden = |end: &str| {
        let mut hidden = OsString::from(".");
        hidden.push(name);
        hidden.push(end);
        parent.join(hidden)
    };
    let mount = folder.join(MOUNT_NAME);
    Some(Places {
        image: image.to_owned(),
        folder: folder.to_owned(),
        in_image: mount.join(format!("{DISPLAY_NAME}.app")),
        mount,
        new: hidden(".new"),
        aside: hidden(".old"),
    })
}

/// `hdiutil`'s arguments that attach `image` read-only at `mount`, with no Finder window and
/// nothing opened from it.
pub fn attach_args(image: &Path, mount: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["attach", "-nobrowse", "-noautoopen", "-readonly"]
        .map(OsString::from)
        .into();
    args.extend([OsString::from("-mountpoint"), mount.into(), image.into()]);
    args
}

/// `hdiutil`'s arguments that detach the image at `mount`; `force` for the second try.
pub fn detach_args(mount: &Path, force: bool) -> Vec<OsString> {
    let mut args = vec![OsString::from("detach"), mount.into()];
    if force {
        args.push("-force".into());
    }
    args
}

/// `plutil`'s arguments that write the value of `key` in `plist` as it is.
pub fn plist_args(key: &str, plist: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-extract", key, "raw", "-o", "-"]
        .map(OsString::from)
        .into();
    args.push(plist.into());
    args
}

/// The arguments of [`SCRIPT`]: the app's process `pid`, the running `app`, the new app and the
/// place the app goes aside to ([`Places`]), the program that opens an app `open`, and how many
/// seconds the helper waits for the process to end, `wait`. Pure.
pub fn helper_args(pid: u32, app: &Path, places: &Places, open: &Path, wait: u32) -> Vec<OsString> {
    vec![
        pid.to_string().into(),
        app.into(),
        places.new.as_path().into(),
        places.aside.as_path().into(),
        open.into(),
        wait.to_string().into(),
    ]
}

/// Readies the new app of `version` beside the running one, from the disk image ([`Places`]):
/// removes an old app an earlier update left aside, attaches the image, checks its app, copies
/// it to [`Places::new`] and detaches the image again, whatever happened once it was attached.
/// An error says why, and leaves no new app. Blocks: a worker's.
pub fn prepare(tools: &Tools, places: &Places, version: Version) -> io::Result<()> {
    clear(&places.aside)?;
    fs::create_dir_all(&places.mount).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("{} could not be made: {error}", places.mount.display()),
        )
    })?;
    let mut attach = Command::new(&tools.hdiutil);
    attach.args(attach_args(&places.image, &places.mount));
    if let Err(error) = helper::run(attach, "hdiutil attach", &places.folder, ATTACH_LIMIT) {
        // An attach that failed may have mounted the image all the same (one cut short at its
        // limit): a mount point that is not an empty folder any more is detached.
        if fs::remove_dir(&places.mount).is_err_and(|error| error.kind() != io::ErrorKind::NotFound)
        {
            detach(tools, places);
        }
        return Err(error);
    }
    let copied = check(tools, &places.in_image, version).and_then(|()| copy(tools, places));
    detach(tools, places);
    copied
}

/// Whether the app `in_image` is this app at `version`.
fn check(tools: &Tools, in_image: &Path, version: Version) -> io::Result<()> {
    if !in_image.is_dir() {
        return Err(io::Error::other(format!(
            "the disk image has no {DISPLAY_NAME}.app at its top"
        )));
    }
    let plist = in_image.join("Contents").join("Info.plist");
    let id = plist_value(tools, "CFBundleIdentifier", &plist)?;
    if id != BUNDLE_ID {
        return Err(io::Error::other(format!(
            "the app in the disk image is {id:?}, not {BUNDLE_ID}"
        )));
    }
    let shown = plist_value(tools, "CFBundleShortVersionString", &plist)?;
    if shown != version.to_string() {
        return Err(io::Error::other(format!(
            "the app in the disk image is version {shown:?}, not {version}"
        )));
    }
    Ok(())
}

/// The value of `key` in `plist`, as `plutil` writes it.
fn plist_value(tools: &Tools, key: &str, plist: &Path) -> io::Result<String> {
    let output = Command::new(&tools.plutil)
        .args(plist_args(key, plist))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| io::Error::new(error.kind(), format!("plutil did not start: {error}")))?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "plutil could not read {key} ({})",
            output.status
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Removes what an earlier try left at `path`, or says why it could not.
fn clear(path: &Path) -> io::Result<()> {
    helper::remove(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("{} could not be removed: {error}", path.display()),
        )
    })
}

/// Copies the new app beside the running one, over what an earlier try left there; a copy cut
/// short is removed.
fn copy(tools: &Tools, places: &Places) -> io::Result<()> {
    clear(&places.new)?;
    let mut ditto = Command::new(&tools.ditto);
    ditto.arg(&places.in_image).arg(&places.new);
    helper::run(ditto, "ditto", &places.folder, COPY_LIMIT).inspect_err(|_| {
        let _ = helper::remove(&places.new);
    })
}

/// Detaches the disk image, by force on a second try, and removes the folder it was at. One
/// that stays attached is logged (it goes when the system restarts).
fn detach(tools: &Tools, places: &Places) {
    for force in [false, true] {
        let mut command = Command::new(&tools.hdiutil);
        command.args(detach_args(&places.mount, force));
        match helper::run(command, "hdiutil detach", &places.folder, DETACH_LIMIT) {
            Ok(()) => {
                let _ = fs::remove_dir(&places.mount);
                return;
            }
            Err(error) => super::log(&format!("the disk image stays attached: {error}")),
        }
    }
}

/// Installs the new version from the disk image `image` over the app bundle `app`, whose
/// process is `pid`: readies the new app beside it ([`prepare`]) and starts the helper
/// ([`SCRIPT`]) that swaps the two once the process has ended. The version is the one the
/// download folder is for (`downloaded_version`). Blocks: a worker's.
pub fn install(tools: &Tools, app: &Path, image: &Path, pid: u32) -> io::Result<()> {
    let version = super::downloaded_version(image).ok_or_else(|| {
        io::Error::other(format!(
            "{} is not in a download folder of a version",
            image.display()
        ))
    })?;
    let places = places(app, image)
        .ok_or_else(|| io::Error::other("the app or the disk image is in no folder"))?;
    prepare(tools, &places, version)?;
    let args = helper_args(pid, app, &places, &tools.open, helper::WAIT);
    helper::command(SCRIPT, &args, &places.folder)
        .spawn()
        .map(drop)
        .map_err(|error| io::Error::new(error.kind(), format!("the helper did not start: {error}")))
        .inspect_err(|_| {
            let _ = helper::remove(&places.new);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_app_and_the_old_go_beside_the_app_and_the_image_in_the_download_folder() {
        let app = Path::new("/Applications/Demo.app");
        let image = Path::new("/tmp/dl-0.7.1-x/pkg.dmg");
        let got = places(app, image).expect("places");
        assert_eq!(
            got,
            Places {
                image: image.to_owned(),
                folder: PathBuf::from("/tmp/dl-0.7.1-x"),
                mount: PathBuf::from("/tmp/dl-0.7.1-x/mnt"),
                in_image: PathBuf::from(format!("/tmp/dl-0.7.1-x/mnt/{DISPLAY_NAME}.app")),
                new: PathBuf::from("/Applications/.Demo.app.new"),
                aside: PathBuf::from("/Applications/.Demo.app.old"),
            }
        );
        // The running app's own name, whatever it was renamed to.
        let renamed = places(Path::new("/Users/a/Apps/Old Copy.app"), image).expect("places");
        assert_eq!(renamed.new, Path::new("/Users/a/Apps/.Old Copy.app.new"));
        assert_eq!(renamed.aside, Path::new("/Users/a/Apps/.Old Copy.app.old"));
        assert_eq!(places(Path::new("/"), image), None);
    }

    #[test]
    fn the_tools_take_every_path_as_an_argument_of_its_own() {
        let mount = Path::new("/tmp/a b/mnt");
        let image = Path::new("/tmp/a b/pkg.dmg");
        assert_eq!(
            attach_args(image, mount),
            [
                "attach",
                "-nobrowse",
                "-noautoopen",
                "-readonly",
                "-mountpoint",
                "/tmp/a b/mnt",
                "/tmp/a b/pkg.dmg"
            ]
        );
        assert_eq!(detach_args(mount, false), ["detach", "/tmp/a b/mnt"]);
        assert_eq!(
            detach_args(mount, true),
            ["detach", "/tmp/a b/mnt", "-force"]
        );
        assert_eq!(
            plist_args("CFBundleIdentifier", Path::new("/x/Info.plist")),
            [
                "-extract",
                "CFBundleIdentifier",
                "raw",
                "-o",
                "-",
                "/x/Info.plist"
            ]
        );
        let app = Path::new("/Applications/Demo.app");
        let places = places(app, image).expect("places");
        // The paths as `places` gives them (Windows joins with `\`).
        let expected: Vec<OsString> = vec![
            "4242".into(),
            app.into(),
            places.new.clone().into(),
            places.aside.clone().into(),
            "/usr/bin/open".into(),
            "120".into(),
        ];
        assert_eq!(
            helper_args(4242, app, &places, Path::new("/usr/bin/open"), 120),
            expected
        );
        assert_eq!(
            Tools::system(),
            Tools {
                hdiutil: PathBuf::from("/usr/bin/hdiutil"),
                plutil: PathBuf::from("/usr/bin/plutil"),
                ditto: PathBuf::from("/usr/bin/ditto"),
                open: PathBuf::from("/usr/bin/open"),
            }
        );
    }

    #[cfg(unix)]
    mod with_stand_ins {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Child, ExitStatus};
        use std::time::Instant;

        use super::*;

        const VERSION: Version = Version::new(0, 7, 1);

        /// Writes the executable shell script `body` to `path`.
        fn script(path: &Path, body: &str) {
            fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("written");
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable");
        }

        /// Stand-ins of the system's programs in `dir`: `hdiutil` notes each call in `calls`
        /// beside it, attaches a folder for an image by copying it to the mount point (and then
        /// fails when the image holds `attach-fails`), and detaches by emptying that; `plutil`
        /// reads a "plist" of `key=value` lines; `ditto` copies; `open` notes what it opens in
        /// `opened` beside it.
        fn stand_ins(dir: &Path) -> Tools {
            let tools = Tools {
                hdiutil: dir.join("hdiutil"),
                plutil: dir.join("plutil"),
                ditto: dir.join("ditto"),
                open: dir.join("open"),
            };
            script(
                &tools.hdiutil,
                r#"echo "$1" >> "${0%/*}/calls"
case $1 in
attach) cp -R "$7/." "$6" && ! [ -e "$7/attach-fails" ] ;;
detach) rm -rf "$2" && mkdir "$2" ;;
esac"#,
            );
            script(
                &tools.plutil,
                r#"value=$(sed -n "s/^$2=//p" "$6")
[ -n "$value" ] || exit 1
printf '%s\n' "$value""#,
            );
            script(&tools.ditto, r#"cp -R "$1" "$2""#);
            script(&tools.open, r#"printf '%s\n' "$1" >> "${0%/*}/opened""#);
            tools
        }

        /// A stand-in of `mv` in `dir`, for the helper's `PATH`: the system's, except that a
        /// move to `refused` fails.
        fn refusing_mv(dir: &Path, refused: &Path) -> PathBuf {
            let refused = refused.to_str().expect("a plain path");
            script(
                &dir.join("mv"),
                &format!(
                    r#"for last; do :; done
[ "$last" = '{refused}' ] && exit 1
exec /bin/mv "$@""#
                ),
            );
            dir.to_owned()
        }

        /// What the stand-in programs in `dir` were asked to do, one line each, in `file`.
        fn lines(dir: &Path, file: &str) -> Vec<String> {
            fs::read_to_string(dir.join(file))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// A "disk image" (a folder here) at `image` whose app has the identifier `id` and the
        /// version `version`.
        fn image_at(image: &Path, id: &str, version: &str) {
            let contents = image.join(format!("{DISPLAY_NAME}.app")).join("Contents");
            fs::create_dir_all(contents.join("MacOS")).expect("made");
            fs::write(contents.join("MacOS").join("new-version"), b"x").expect("written");
            fs::write(
                contents.join("Info.plist"),
                format!("CFBundleIdentifier={id}\nCFBundleShortVersionString={version}\n"),
            )
            .expect("written");
        }

        /// The running app, in `dir`.
        fn running_app(dir: &Path) -> PathBuf {
            let app = dir.join("Applications").join("Demo.app");
            fs::create_dir_all(app.join("Contents")).expect("made");
            fs::write(app.join("Contents").join("old-version"), b"x").expect("written");
            app
        }

        /// A download folder in `dir` with a disk image whose app has the identifier `id` and
        /// the version `version`; and the running app.
        fn setup(dir: &Path, id: &str, version: &str) -> (PathBuf, Places) {
            let image = dir.join("download").join("pkg.dmg");
            image_at(&image, id, version);
            let app = running_app(dir);
            let places = places(&app, &image).expect("places");
            (app, places)
        }

        /// Whether `done` holds within a few seconds (the helper runs on its own).
        fn soon(done: impl Fn() -> bool) -> bool {
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if done() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        /// Whether this user writes in `folder` even when it is read-only (root does).
        fn writes_anyway(folder: &Path) -> bool {
            let tried = folder.join("tried");
            let wrote = fs::write(&tried, b"x").is_ok();
            let _ = fs::remove_file(&tried);
            wrote
        }

        #[test]
        fn the_new_app_is_copied_beside_once_the_image_holds_this_app_at_its_version() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (_app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            // What an earlier try left goes first, and the old app an earlier swap left aside.
            fs::create_dir_all(places.new.join("stale")).expect("made");
            fs::create_dir_all(places.aside.join("Contents")).expect("made");

            prepare(&tools, &places, VERSION).expect("ready");
            let tools_dir = dir.path().join("tools");
            assert_eq!(lines(&tools_dir, "calls"), ["attach", "detach"]);
            assert!(places.new.join("Contents/MacOS/new-version").is_file());
            assert!(!places.new.join("stale").exists());
            assert!(!places.aside.exists(), "the old app left aside goes");
            assert!(!places.mount.exists(), "the mount point goes");
            assert_eq!(lines(&tools_dir, "opened"), Vec::<String>::new());
        }

        /// An old app left aside that cannot be removed (files of another user in it, made
        /// here with a read-only folder) stops the update before anything is attached: the
        /// helper would stop at it after the app has ended, every time.
        #[test]
        fn an_old_app_left_aside_that_cannot_go_stops_the_update_with_why() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (_app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            let locked = places.aside.join("Contents");
            fs::create_dir_all(&locked).expect("made");
            fs::write(locked.join("old-version"), b"x").expect("written");
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).expect("read-only");
            if writes_anyway(&locked) {
                fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("writable");
                println!("skipped: this user writes in a read-only folder (root)");
                return;
            }
            let result = prepare(&tools, &places, VERSION);
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("writable");
            let error = result.expect_err("refused");
            assert!(
                error.to_string().contains("could not be removed"),
                "{error}"
            );
            assert_eq!(
                lines(&dir.path().join("tools"), "calls"),
                Vec::<String>::new()
            );
            assert!(!places.new.exists());
        }

        #[test]
        fn an_image_of_another_app_or_version_is_detached_and_nothing_is_copied() {
            for (id, version, why) in [
                ("com.example.other", "0.7.1", "com.example.other"),
                (BUNDLE_ID, "0.7.0", "0.7.0"),
            ] {
                let dir = tempfile::tempdir().expect("a temp dir");
                let tools = stand_ins(&dir.path().join("tools"));
                let (app, places) = setup(dir.path(), id, version);
                let error = prepare(&tools, &places, VERSION).expect_err("refused");
                assert!(error.to_string().contains(why), "{error}");
                assert_eq!(
                    lines(&dir.path().join("tools"), "calls"),
                    ["attach", "detach"]
                );
                assert!(!places.new.exists() && !places.mount.exists());
                assert!(app.join("Contents").join("old-version").is_file());
            }
            // An image without the app is detached too; one that does not attach needs no
            // detach.
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (_app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            fs::remove_dir_all(&places.image).expect("removed");
            fs::create_dir_all(&places.image).expect("an empty image");
            let error = prepare(&tools, &places, VERSION).expect_err("refused");
            assert!(error.to_string().contains("no "), "{error}");
            fs::remove_dir_all(&places.image).expect("removed");
            assert!(prepare(&tools, &places, VERSION).is_err());
            assert_eq!(
                lines(&dir.path().join("tools"), "calls"),
                ["attach", "detach", "attach"]
            );
            assert!(!places.new.exists() && !places.mount.exists());
        }

        /// An attach that fails once the image is mounted all the same (as one cut short at its
        /// limit may be) is detached, and nothing is copied.
        #[test]
        fn an_attach_that_failed_but_mounted_is_detached() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (_app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            fs::write(places.image.join("attach-fails"), b"").expect("written");
            let error = prepare(&tools, &places, VERSION).expect_err("refused");
            assert!(
                error.to_string().contains("hdiutil attach failed"),
                "{error}"
            );
            assert_eq!(
                lines(&dir.path().join("tools"), "calls"),
                ["attach", "detach"]
            );
            assert!(!places.new.exists() && !places.mount.exists());
        }

        /// Runs the helper [`SCRIPT`] to its end for the process `pid` and the app of `places`,
        /// waiting `wait` seconds at most, with the programs in `first` ahead on its `PATH`;
        /// gives how it ended and its log.
        fn swap(
            tools: &Tools,
            pid: u32,
            app: &Path,
            places: &Places,
            wait: u32,
            first: Option<&Path>,
        ) -> (ExitStatus, String) {
            fs::create_dir_all(&places.folder).expect("made");
            let args = helper_args(pid, app, places, &tools.open, wait);
            let mut command = helper::command(SCRIPT, &args, &places.folder);
            if let Some(first) = first {
                let path = std::env::var("PATH").unwrap_or_default();
                command.env("PATH", format!("{}:{path}", first.display()));
            }
            let status = command.status().expect("the helper runs");
            let log = fs::read_to_string(places.folder.join(helper::LOG_NAME)).expect("its log");
            (status, log)
        }

        /// A process that has ended and was waited for: nothing runs under its number.
        fn ended() -> u32 {
            let mut child = Command::new("true").spawn().expect("started");
            child.wait().expect("ended");
            child.id()
        }

        /// A process that ends a moment from now, waited for on a thread of its own (else it
        /// would stay as a zombie, which `kill -0` still finds).
        fn ending() -> (u32, std::thread::JoinHandle<()>) {
            let mut child: Child = Command::new("sleep").arg("0.2").spawn().expect("started");
            let pid = child.id();
            let reaper = std::thread::spawn(move || {
                let _ = child.wait();
            });
            (pid, reaper)
        }

        /// A new app beside the running one, made in `places`.
        fn staged(places: &Places) {
            fs::create_dir_all(places.new.join("Contents")).expect("made");
            fs::write(places.new.join("Contents").join("new-version"), b"x").expect("written");
        }

        /// `path` as the stand-in `open` notes it.
        fn line(path: &Path) -> String {
            path.to_string_lossy().into_owned()
        }

        #[test]
        fn once_the_app_has_ended_the_new_app_takes_its_place_and_opens() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            staged(&places);
            // What an earlier swap left aside goes first.
            fs::create_dir_all(places.aside.join("stale")).expect("made");

            let (pid, reaper) = ending();
            let (status, log) = swap(&tools, pid, &app, &places, helper::WAIT, None);
            reaper.join().expect("reaped");
            assert!(status.success(), "{log}");
            assert!(app.join("Contents").join("new-version").is_file(), "{log}");
            assert!(!app.join("Contents").join("old-version").exists());
            assert!(!places.new.exists() && !places.aside.exists(), "{log}");
            assert_eq!(lines(&dir.path().join("tools"), "opened"), [line(&app)]);
            assert!(
                log.contains("has ended") && log.contains("new version is at"),
                "{log}"
            );
        }

        #[test]
        fn a_new_app_that_cannot_be_moved_in_puts_the_old_one_back_and_opens_it() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            // No new app beside it: the second move fails.
            let (status, log) = swap(&tools, ended(), &app, &places, helper::WAIT, None);
            assert!(!status.success(), "{log}");
            assert!(app.join("Contents").join("old-version").is_file(), "{log}");
            assert!(!places.aside.exists() && !places.new.exists(), "{log}");
            assert_eq!(lines(&dir.path().join("tools"), "opened"), [line(&app)]);
            assert!(log.contains("the old one goes back"), "{log}");
        }

        /// The app cannot be moved aside (as App Management may refuse): it stays as it was and
        /// opens, and the new one goes.
        #[test]
        fn an_app_that_cannot_be_moved_aside_stays_and_opens() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            staged(&places);
            let first = refusing_mv(&dir.path().join("first"), &places.aside);
            let (status, log) = swap(&tools, ended(), &app, &places, 0, Some(&first));
            assert!(!status.success(), "{log}");
            assert!(app.join("Contents").join("old-version").is_file(), "{log}");
            assert!(!places.aside.exists() && !places.new.exists(), "{log}");
            assert_eq!(lines(&dir.path().join("tools"), "opened"), [line(&app)]);
            assert!(log.contains("could not be moved aside"), "{log}");
        }

        /// Neither the new app nor the old one can be moved to the app's place: the old one opens
        /// from its hidden name, and both stay for the user to put back.
        #[test]
        fn when_neither_app_can_take_the_place_the_old_one_opens_from_aside() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            staged(&places);
            let first = refusing_mv(&dir.path().join("first"), &app);
            let (status, log) = swap(&tools, ended(), &app, &places, 0, Some(&first));
            assert!(!status.success(), "{log}");
            assert!(!app.exists(), "{log}");
            assert!(places.aside.join("Contents/old-version").is_file(), "{log}");
            assert!(places.new.join("Contents/new-version").is_file(), "{log}");
            assert_eq!(
                lines(&dir.path().join("tools"), "opened"),
                [line(&places.aside)]
            );
            assert!(log.contains("could not go back either"), "{log}");
        }

        #[test]
        fn an_app_that_does_not_end_is_left_as_it_was_and_the_new_one_goes() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let (app, places) = setup(dir.path(), BUNDLE_ID, "0.7.1");
            staged(&places);
            // This test's own process runs on, and the helper gives up at once.
            let (status, log) = swap(&tools, std::process::id(), &app, &places, 0, None);
            assert!(!status.success(), "{log}");
            assert!(app.join("Contents").join("old-version").is_file());
            assert!(!places.new.exists() && !places.aside.exists());
            assert_eq!(
                lines(&dir.path().join("tools"), "opened"),
                Vec::<String>::new()
            );
            assert!(log.contains("still runs"), "{log}");
        }

        /// The whole install, as the app runs it: the version from the download folder, the new
        /// app readied beside the old one, and the helper started, which swaps them once the
        /// app's process has ended and opens the new one.
        #[test]
        fn install_readies_the_new_app_and_its_helper_swaps_it_in() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let tools = stand_ins(&dir.path().join("tools"));
            let folder =
                crate::update::download_dir(&dir.path().join("tmp"), VERSION).expect("a folder");
            let image = folder.join("pkg.dmg");
            image_at(&image, BUNDLE_ID, "0.7.1");
            let app = running_app(dir.path());

            install(&tools, &app, &image, ended()).expect("handed over");
            let opened = || lines(&dir.path().join("tools"), "opened") == [line(&app)];
            let log = || fs::read_to_string(folder.join(helper::LOG_NAME)).unwrap_or_default();
            assert!(soon(opened), "the new app opens: {}", log());
            assert!(
                app.join("Contents/MacOS/new-version").is_file(),
                "{}",
                log()
            );
            assert!(!app.join("Contents/old-version").exists());
            let places = places(&app, &image).expect("places");
            assert!(!places.new.exists() && !places.aside.exists());
            assert!(log().contains("the new version is at"), "{}", log());

            // A disk image that is not in a download folder says no version: nothing is attached.
            let stray = dir.path().join("elsewhere").join("pkg.dmg");
            image_at(&stray, BUNDLE_ID, "0.7.1");
            let error = install(&tools, &app, &stray, ended()).expect_err("refused");
            assert!(error.to_string().contains("download folder"), "{error}");
            assert_eq!(
                lines(&dir.path().join("tools"), "calls"),
                ["attach", "detach"]
            );
        }
    }
}
