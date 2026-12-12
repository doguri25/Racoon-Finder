//! [`UpdateWay::LinuxScript`](super::UpdateWay::LinuxScript): a copy that the Linux `install.sh`
//! installed runs the new version's `install.sh` over itself (PRD 4.3).
//!
//! On a worker, once the tar.gz's size and SHA-256 are the signed list's:
//!
//! 1. The tar.gz is unpacked into `unpacked` in the download folder, with the files owned by
//!    this user (`tar -xzf … --no-same-owner`, [`unpack_args`]; the first of [`TARS`] there is).
//! 2. Its folder, named as the tar.gz without `.tar.gz` (demo.yml packs it so), must hold
//!    `install.sh` and the executable.
//! 3. The helper [`SCRIPT`] starts ([`helper_args`]), and the app ends the normal way.
//!
//! Any of these that fails leaves the app as it was, says why, and the app goes on. The helper
//! waits for the app's process to end, runs the new `install.sh` (which replaces each file over
//! the old one, so that running it again is an upgrade), logs how it ended, and, however it
//! ended, starts the installed program again from `/` (not from the download folder, which goes
//! a day later), on its own (`setsid`, or `nohup`, where there is one), and logs whether it
//! could. `install.sh` ends with 3 when the app's lock is held: the app has ended by then, so
//! that is another copy, and it changes nothing.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::helper;

/// The helper that runs the new version's `install.sh` once the app has ended, run by
/// [`helper::command`] with [`helper_args`]: `$1` the app's process, `$2` the new `install.sh`,
/// `$3` the program it starts again, `$4` how many seconds it waits for the process to end.
pub const SCRIPT: &str = r#"pid=$1 script=$2 program=$3 wait=$4
waited=0
while kill -0 "$pid" 2>/dev/null; do
	if [ "$waited" -ge "$wait" ]; then
		echo "the app (process $pid) still runs after $wait s: nothing was installed"
		exit 1
	fi
	sleep 1
	waited=$((waited + 1))
done
echo "the app (process $pid) has ended: running $script"
/bin/sh "$script"
echo "install.sh ended with $?"
cd /
if ! [ -f "$program" ] || ! [ -x "$program" ]; then
	echo "$program could not be started again: it is not a program"
	exit 1
fi
if command -v setsid >/dev/null 2>&1; then
	setsid "$program" </dev/null >/dev/null 2>&1 &
elif command -v nohup >/dev/null 2>&1; then
	nohup "$program" </dev/null >/dev/null 2>&1 &
else
	"$program" </dev/null >/dev/null 2>&1 &
fi
echo "started $program again (process $!)"
"#;

/// Where tar may be, by absolute path, in the order they are tried.
pub const TARS: [&str; 2] = ["/usr/bin/tar", "/bin/tar"];

/// The folder in the download folder that the package is unpacked into.
pub const UNPACKED_NAME: &str = "unpacked";

/// The end of the package's name, which its folder's name does not have.
const PACKAGE_END: &str = ".tar.gz";

/// How long unpacking the package may take at most.
const UNPACK_LIMIT: Duration = Duration::from_secs(300);

/// The system's tar: the first of [`TARS`] that is there.
pub fn tar() -> Option<PathBuf> {
    TARS.iter().map(PathBuf::from).find(|tar| tar.is_file())
}

/// tar's arguments that unpack the tar.gz `package` into `into`, with the files owned by this
/// user, not by whoever packed them.
pub fn unpack_args(package: &Path, into: &Path) -> Vec<OsString> {
    vec![
        "-xzf".into(),
        package.into(),
        "-C".into(),
        into.into(),
        "--no-same-owner".into(),
    ]
}

/// The folder that the package `package` holds its files in: its name without `.tar.gz`, in
/// `into`. `None` for a package of another name. Pure.
pub fn package_folder(package: &Path, into: &Path) -> Option<PathBuf> {
    let name = package.file_name()?.to_str()?.strip_suffix(PACKAGE_END)?;
    (!name.is_empty()).then(|| into.join(name))
}

/// The arguments of [`SCRIPT`]: the app's process `pid`, the new version's `install.sh`, the
/// `program` it starts again, and how many seconds the helper waits for the process to end,
/// `wait`. Pure.
pub fn helper_args(pid: u32, install_sh: &Path, program: &Path, wait: u32) -> Vec<OsString> {
    vec![
        pid.to_string().into(),
        install_sh.into(),
        program.into(),
        wait.to_string().into(),
    ]
}

/// Unpacks the tar.gz `package` with `tar` into its download folder and gives the new version's
/// `install.sh`, once it and the executable of the `program`'s name are there. An error says
/// why. Blocks: a worker's.
pub fn prepare(tar: &Path, program: &Path, package: &Path) -> io::Result<PathBuf> {
    let folder = package
        .parent()
        .ok_or_else(|| io::Error::other("the package is in no folder"))?;
    let into = folder.join(UNPACKED_NAME);
    let root = package_folder(package, &into).ok_or_else(|| {
        io::Error::other(format!("{} is no {PACKAGE_END} package", package.display()))
    })?;
    helper::remove(&into)
        .and_then(|()| fs::create_dir(&into))
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("{} could not be made: {error}", into.display()),
            )
        })?;
    let mut unpack = Command::new(tar);
    unpack.args(unpack_args(package, &into));
    helper::run(unpack, "tar", folder, UNPACK_LIMIT)?;
    let install_sh = root.join("install.sh");
    let exe = program
        .file_name()
        .map(|name| root.join(name))
        .ok_or_else(|| io::Error::other("the program has no name"))?;
    for needed in [&install_sh, &exe] {
        if !needed.is_file() {
            return Err(io::Error::other(format!(
                "the package has no {}",
                needed.strip_prefix(&into).unwrap_or(needed).display()
            )));
        }
    }
    Ok(install_sh)
}

/// Installs the new version from the tar.gz `package` over the installed `program`, whose
/// process is `pid`: unpacks it ([`prepare`]) and starts the helper ([`SCRIPT`]) that runs its
/// `install.sh` once the process has ended, and starts `program` again. Blocks: a worker's.
pub fn install(program: &Path, package: &Path, pid: u32) -> io::Result<()> {
    let tar = tar().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("tar is not at {}", TARS.join(" or ")),
        )
    })?;
    let install_sh = prepare(&tar, program, package)?;
    let folder = package
        .parent()
        .ok_or_else(|| io::Error::other("the package is in no folder"))?;
    let args = helper_args(pid, &install_sh, program, helper::WAIT);
    helper::command(SCRIPT, &args, folder)
        .spawn()
        .map(drop)
        .map_err(|error| io::Error::new(error.kind(), format!("the helper did not start: {error}")))
}

#[cfg(test)]
mod tests {
    use rf_update::{Target, Version};

    use super::*;

    #[test]
    fn the_package_is_unpacked_beside_it_and_its_folder_is_its_name() {
        let package = Path::new("/tmp/a b/pkg-linux-x64.tar.gz");
        let into = Path::new("/tmp/a b/unpacked");
        assert_eq!(
            unpack_args(package, into),
            [
                "-xzf",
                "/tmp/a b/pkg-linux-x64.tar.gz",
                "-C",
                "/tmp/a b/unpacked",
                "--no-same-owner"
            ]
        );
        assert_eq!(
            package_folder(package, into),
            Some(PathBuf::from("/tmp/a b/unpacked/pkg-linux-x64"))
        );
        // The Linux package the update downloads (`rf_update::package_for`).
        let name =
            rf_update::package_for(Target::LinuxX64, &Version::new(0, 7, 1)).expect("a package");
        let folder = package_folder(&into.join(&name), into).expect("its folder");
        assert_eq!(
            folder.file_name().and_then(|name| name.to_str()),
            name.strip_suffix(".tar.gz")
        );
        for odd in ["pkg.zip", ".tar.gz", "pkg.tar"] {
            assert_eq!(package_folder(&into.join(odd), into), None, "{odd}");
        }
        assert_eq!(TARS, ["/usr/bin/tar", "/bin/tar"]);
    }

    #[test]
    fn the_helper_gets_the_paths_as_arguments_of_their_own() {
        assert_eq!(
            helper_args(
                4242,
                Path::new("/tmp/a b/unpacked/pkg/install.sh"),
                Path::new("/home/u/.local/lib/app/app"),
                120
            ),
            [
                "4242",
                "/tmp/a b/unpacked/pkg/install.sh",
                "/home/u/.local/lib/app/app",
                "120"
            ]
        );
    }

    #[cfg(unix)]
    mod with_stand_ins {
        use std::os::unix::fs::PermissionsExt;
        use std::process::ExitStatus;
        use std::time::Instant;

        use super::*;

        /// Writes the executable shell script `body` to `path`.
        fn script(path: &Path, body: &str) {
            fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("written");
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("executable");
        }

        /// A tiny package in a download folder in `dir`, packed with the system's `tar`: its
        /// folder holds `install.sh` and the program `app`, unless `without` names one.
        fn packed(dir: &Path, tar: &Path, without: Option<&str>) -> PathBuf {
            let name = "pkg-linux-x64";
            let source = dir.join("source").join(name);
            script(&source.join("install.sh"), "echo installing");
            script(&source.join("app"), "exit 0");
            if let Some(without) = without {
                fs::remove_file(source.join(without)).expect("removed");
            }
            let download = dir.join("download");
            fs::create_dir_all(&download).expect("made");
            let package = download.join(format!("{name}.tar.gz"));
            let packed = Command::new(tar)
                .arg("-czf")
                .arg(&package)
                .arg("-C")
                .arg(dir.join("source"))
                .arg(name)
                .status()
                .expect("tar runs");
            assert!(packed.success());
            package
        }

        #[test]
        fn the_package_is_unpacked_and_needs_install_sh_and_the_program() {
            let Some(tar) = tar() else {
                eprintln!("no tar at {TARS:?}: skipped");
                return;
            };
            let dir = tempfile::tempdir().expect("a temp dir");
            let program = dir.path().join("lib").join("app");
            let package = packed(dir.path(), &tar, None);
            let unpacked = package.with_file_name(UNPACKED_NAME);
            // What an earlier try left goes first.
            fs::create_dir_all(unpacked.join("stale")).expect("made");
            let install_sh = prepare(&tar, &program, &package).expect("unpacked");
            assert_eq!(
                install_sh,
                unpacked.join("pkg-linux-x64").join("install.sh")
            );
            assert!(install_sh.is_file());
            assert!(!unpacked.join("stale").exists());

            for without in ["install.sh", "app"] {
                let dir = tempfile::tempdir().expect("a temp dir");
                let package = packed(dir.path(), &tar, Some(without));
                let error = prepare(&tar, &program, &package).expect_err("refused");
                assert!(error.to_string().contains(without), "{error}");
            }
            // Not a tar.gz at all.
            let broken = dir.path().join("download").join("broken.tar.gz");
            fs::write(&broken, b"not a package").expect("written");
            let error = prepare(&tar, &program, &broken).expect_err("refused");
            assert!(error.to_string().contains("tar failed"), "{error}");
        }

        /// Runs the helper [`SCRIPT`] to its end in `folder` for the process `pid`, with the
        /// `install.sh` and the `program`, waiting `wait` seconds at most; gives how it ended
        /// and its log.
        fn run_helper(
            folder: &Path,
            pid: u32,
            install_sh: &Path,
            program: &Path,
            wait: u32,
        ) -> (ExitStatus, String) {
            let args = helper_args(pid, install_sh, program, wait);
            let status = helper::command(SCRIPT, &args, folder)
                .status()
                .expect("the helper runs");
            let log = fs::read_to_string(folder.join(helper::LOG_NAME)).expect("its log");
            (status, log)
        }

        /// A process that ends a moment from now, waited for on a thread of its own (else it
        /// would stay as a zombie, which `kill -0` still finds).
        fn ending() -> (u32, std::thread::JoinHandle<()>) {
            let mut child = Command::new("sleep").arg("0.2").spawn().expect("started");
            let pid = child.id();
            let reaper = std::thread::spawn(move || {
                let _ = child.wait();
            });
            (pid, reaper)
        }

        /// A process that has ended and was waited for: nothing runs under its number.
        fn ended() -> u32 {
            let mut child = Command::new("true").spawn().expect("started");
            child.wait().expect("ended");
            child.id()
        }

        /// Whether `path` holds `text` within a few seconds (the program starts on its own).
        fn holds_soon(path: &Path, text: &str) -> bool {
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if fs::read_to_string(path).is_ok_and(|held| held == text) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        /// A stand-in of the installed program at `program`, which writes the folder it was
        /// started in to `started` beside it.
        fn program_at(program: &Path) {
            script(
                program,
                r#"pwd > "${0%/*}/started.tmp" && mv "${0%/*}/started.tmp" "${0%/*}/started""#,
            );
        }

        #[test]
        fn once_the_app_has_ended_install_sh_runs_and_the_program_starts_again_however_it_ended() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let folder = dir.path().join("download");
            let install_sh = folder.join("install.sh");
            // install.sh says that the app runs (3): the program starts all the same.
            script(&install_sh, r#"touch "${0%/*}/installed"; exit 3"#);
            let program = dir.path().join("lib").join("app");
            program_at(&program);

            let (pid, reaper) = ending();
            let (status, log) = run_helper(&folder, pid, &install_sh, &program, helper::WAIT);
            reaper.join().expect("reaped");
            assert!(status.success(), "{log}");
            assert!(folder.join("installed").is_file(), "{log}");
            assert!(log.contains("install.sh ended with 3"), "{log}");
            assert!(log.contains("again (process "), "{log}");
            // From `/`, not from the download folder, which goes a day later.
            let started = program.with_file_name("started");
            assert!(holds_soon(&started, "/\n"), "{log}");
        }

        /// A program that is not there (any more) is not started, and the log says so.
        #[test]
        fn a_program_that_is_gone_is_not_said_to_have_started() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let folder = dir.path().join("download");
            let install_sh = folder.join("install.sh");
            script(&install_sh, "exit 0");
            let program = dir.path().join("lib").join("app");
            let (status, log) = run_helper(&folder, ended(), &install_sh, &program, 0);
            assert!(!status.success(), "{log}");
            assert!(log.contains("install.sh ended with 0"), "{log}");
            assert!(log.contains("could not be started again"), "{log}");
            assert!(!log.contains("again (process"), "{log}");
        }

        #[test]
        fn an_app_that_does_not_end_gets_nothing_installed_nor_started() {
            let dir = tempfile::tempdir().expect("a temp dir");
            let folder = dir.path().join("download");
            let install_sh = folder.join("install.sh");
            script(&install_sh, r#"touch "${0%/*}/installed""#);
            let program = dir.path().join("lib").join("app");
            program_at(&program);
            // This test's own process runs on, and the helper gives up at once.
            let (status, log) = run_helper(&folder, std::process::id(), &install_sh, &program, 0);
            assert!(!status.success(), "{log}");
            assert!(log.contains("still runs"), "{log}");
            assert!(!folder.join("installed").exists());
            assert!(!program.with_file_name("started").exists());
        }

        /// The whole install, as the app runs it: the package unpacked in its download folder,
        /// and the helper started, which runs its install.sh once the app's process has ended
        /// and starts the program again.
        #[test]
        fn install_unpacks_the_package_and_its_helper_runs_install_sh() {
            let Some(tar) = tar() else {
                eprintln!("no tar at {TARS:?}: skipped");
                return;
            };
            let dir = tempfile::tempdir().expect("a temp dir");
            let package = packed(dir.path(), &tar, None);
            let program = dir.path().join("lib").join("app");
            program_at(&program);

            install(&program, &package, ended()).expect("handed over");
            let started = program.with_file_name("started");
            assert!(holds_soon(&started, "/\n"), "the program starts again");
            let log_file = package.with_file_name(helper::LOG_NAME);
            let ended_well =
                || fs::read_to_string(&log_file).is_ok_and(|log| log.contains("again (process "));
            let until = Instant::now() + Duration::from_secs(10);
            while !ended_well() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            let log = fs::read_to_string(&log_file).expect("its log");
            assert!(
                log.contains("installing") && log.contains("install.sh ended with 0"),
                "{log}"
            );

            // A package without the program's name: nothing is handed over.
            let other = dir.path().join("lib").join("other");
            let error = install(&other, &package, ended()).expect_err("refused");
            assert!(error.to_string().contains("has no"), "{error}");
        }
    }
}
