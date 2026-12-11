//! What the two ways that replace the app themselves share ([`UpdateWay::MacBundle`],
//! [`UpdateWay::LinuxScript`]): the programs they call before the hand-over, run to their end
//! within a bound ([`run`]), and the helper that finishes the update once the app has ended
//! ([`command`]).
//!
//! The helper is a short shell script fixed in the code (`bundle::SCRIPT`, `script::SCRIPT`), run
//! by [`SHELL`] as `/bin/sh -c <script> sh <arguments>…`: every path goes to it as an argument,
//! never into its text, so no name of a folder can change what it does. It runs in the download
//! folder, reads nothing, and writes what it does to the log [`LOG_NAME`] there, which stays
//! after the app ends (the downloads are removed a day later). It first waits for the app's
//! process to end, [`WAIT`] at most: the app's end takes about 12.5 s at most.
//!
//! It runs in a process group of its own. The app may be the session leader of a terminal
//! (`xterm -e <program>`, a terminal profile whose command is the app): when it ends, the system
//! hangs up the terminal's foreground process group, which a helper in the app's group would be
//! in, and a Ctrl+C typed while the app ends would reach it too. It needs no terminal (it reads
//! nothing and writes to its log), so a group of its own is enough. An app run as a systemd user
//! service is another matter: the end of the service may end everything it started.
//!
//! [`UpdateWay::MacBundle`]: super::UpdateWay::MacBundle
//! [`UpdateWay::LinuxScript`]: super::UpdateWay::LinuxScript

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The shell that runs the helper, by its absolute path: no `PATH` is looked in.
pub const SHELL: &str = "/bin/sh";

/// How long the helper waits at most, in seconds, for the app's process to end before it gives
/// up and changes nothing.
pub const WAIT: u32 = 120;

/// The log in the download folder that the helper, and the programs run before it, write to.
pub const LOG_NAME: &str = "install.log";

/// How often [`run`] looks whether the program has ended.
const POLL: Duration = Duration::from_millis(50);

/// The command that runs the helper `script` with `args` (its `$1`, `$2`, …):
/// `/bin/sh -c <script> sh <args>…`, in the download folder `folder`, with nothing to read, and
/// writing what it says to the log there (to nothing when the log cannot be opened), in a
/// process group of its own. Started and not waited for, it outlives the app.
pub fn command(script: &str, args: &[OsString], folder: &Path) -> Command {
    let mut command = Command::new(SHELL);
    command
        .arg("-c")
        .arg(script)
        .arg("sh")
        .args(args)
        .current_dir(folder);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    logged(&mut command, folder);
    command
}

/// `command` reads nothing and writes what it says to the log in `folder`, after what is there.
fn logged(command: &mut Command, folder: &Path) {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(LOG_NAME));
    let (out, err) = match log.and_then(|log| Ok((log.try_clone()?, log))) {
        Ok((out, err)) => (Stdio::from(out), Stdio::from(err)),
        Err(_) => (Stdio::null(), Stdio::null()),
    };
    command.stdin(Stdio::null()).stdout(out).stderr(err);
}

/// Runs `command`, which `what` names, to its end, writing what it says to the log in `folder`;
/// `Ok` when it ended well. One that does not start, ends with a failure, or has not ended
/// `limit` after its start (it is then killed) is an error that says so. Blocks: a worker's.
pub fn run(mut command: Command, what: &str, folder: &Path, limit: Duration) -> io::Result<()> {
    logged(&mut command, folder);
    let mut child = command
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("{what} did not start: {error}")))?;
    let until = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("{what} failed ({status})")))
            };
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{what} had not ended after {} s", limit.as_secs()),
            ));
        }
        std::thread::sleep(POLL);
    }
}

/// Removes what is at `path` (a folder whole, a file or a link, never followed), if anything.
pub fn remove(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_helper_is_the_script_run_by_the_shell_with_the_paths_as_arguments_only() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let args = [OsString::from("12"), OsString::from("/a b/$(x)")];
        let command = command("echo \"$1\"", &args, dir.path());
        assert_eq!(command.get_program(), SHELL);
        let given: Vec<_> = command.get_args().collect();
        assert_eq!(given, ["-c", "echo \"$1\"", "sh", "12", "/a b/$(x)"]);
        assert_eq!(command.get_current_dir(), Some(dir.path()));
    }

    /// The helper leads a process group of its own (a group of its process's number exists), which
    /// a hang-up of the app's terminal does not reach; a shell started the plain way is in the
    /// group of the process that started it.
    #[cfg(unix)]
    #[test]
    fn the_helper_runs_in_a_process_group_of_its_own() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let leads = r#"if kill -s 0 -- "-$$" 2>/dev/null; then echo leads; else echo joins; fi"#;
        let status = command(leads, &[], dir.path()).status().expect("it runs");
        assert!(status.success());
        let mut plain = Command::new(SHELL);
        plain.arg("-c").arg(leads);
        run(
            plain,
            "the plain shell",
            dir.path(),
            Duration::from_secs(20),
        )
        .expect("it runs");
        let log = fs::read_to_string(dir.path().join(LOG_NAME)).expect("the log");
        assert_eq!(log, "leads\njoins\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_run_before_the_hand_over_logs_and_says_how_it_ended() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let shell = |line: &str| {
            let mut command = Command::new(SHELL);
            command.arg("-c").arg(line);
            command
        };
        let bound = Duration::from_secs(20);
        run(shell("echo said"), "the first", dir.path(), bound).expect("it ends well");
        let failed = run(
            shell("echo also >&2; exit 3"),
            "the second",
            dir.path(),
            bound,
        )
        .expect_err("it fails");
        assert!(failed.to_string().contains("the second failed"), "{failed}");
        let log = fs::read_to_string(dir.path().join(LOG_NAME)).expect("the log");
        assert_eq!(log, "said\nalso\n");
        // One that has not ended within the bound is killed.
        let late =
            run(shell("sleep 5"), "the third", dir.path(), Duration::ZERO).expect_err("too late");
        assert_eq!(late.kind(), io::ErrorKind::TimedOut);
        let missing = Command::new(dir.path().join("none"));
        let refused = run(missing, "the fourth", dir.path(), bound).expect_err("no program");
        assert!(refused.to_string().contains("the fourth did not start"));
    }

    #[test]
    fn remove_takes_a_folder_a_file_or_nothing() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let folder = dir.path().join("folder");
        fs::create_dir_all(folder.join("inner")).expect("made");
        fs::write(folder.join("inner").join("file"), b"x").expect("written");
        let file = dir.path().join("file");
        fs::write(&file, b"x").expect("written");
        for path in [&folder, &file, &dir.path().join("none")] {
            remove(path).expect("removed");
            assert!(fs::symlink_metadata(path).is_err());
        }
    }
}
