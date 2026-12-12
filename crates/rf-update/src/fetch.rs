//! The network: [`Fetch`], and [`Curl`], which is the system's curl run without a shell.
//!
//! The app has no TLS stack of its own. Windows 10 1803 and later keep curl in
//! `%SystemRoot%\System32`, macOS in `/usr/bin`, and Linux in `/usr/bin` or `/bin`. Only https
//! is used, redirects included, and the only thing sent is the User-Agent
//! `<DATA_DIR_NAME>/<VERSION>` (PRIV-02). What comes back is trusted only once the signature
//! and the hashes say so.
//!
//! curl reads no `.curlrc` (`-q`): everything it does is on its command line. A proxy comes
//! from the environment only (`HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`).

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rf_core::identity::{DATA_DIR_NAME, TEMP_PREFIX, VERSION};

use crate::error::cut;
use crate::{UpdateError, is_plain_name};

/// GitHub's REST API, which gets the `Accept` header it asks for.
const API: &str = "https://api.github.com/";

/// How long a [`Fetch::get`] may take in all: the release list and the signed list are small.
const GET_TIME: Duration = Duration::from_secs(60);

/// How long a [`Fetch::save`] may take in all: a package is tens of megabytes.
const SAVE_TIME: Duration = Duration::from_mins(30);

/// The name of the file [`Fetch::get`] has curl write, in a folder of its own.
const ANSWER: &str = "answer";

/// How often a transfer that can be stopped looks at its flag.
const POLL: Duration = Duration::from_millis(100);

/// Gets things from the network. The app uses [`Curl`]; tests serve bytes from a map.
pub trait Fetch {
    /// The body at `url`, if it is no more than `max` bytes.
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError>;

    /// Writes the body at `url` to the file `to`, made or replaced, if it is no more than `max`
    /// bytes. After an error, whatever is left at `to` is not to be trusted.
    fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError>;
}

/// The system's curl, run by its absolute path with a list of arguments and no shell, without a
/// window on Windows. It runs in the folder it writes to, and is given the file's name only.
#[derive(Debug, Clone)]
pub struct Curl {
    program: PathBuf,
    stop: Option<Arc<AtomicBool>>,
}

impl Curl {
    /// The system's curl, or [`UpdateError::NoCurl`] when it is not there.
    pub fn find() -> Result<Curl, UpdateError> {
        candidates()
            .into_iter()
            .find(|program| program.is_file())
            .map(|program| Curl {
                program,
                stop: None,
            })
            .ok_or(UpdateError::NoCurl)
    }

    /// This curl, with transfers that end as soon as `stop` is set (the app sets it when it
    /// quits): curl is killed, what it wrote is removed, and the transfer is
    /// [`UpdateError::Stopped`]. A transfer asked for once `stop` is set does not start.
    #[must_use]
    pub fn with_stop(self, stop: Arc<AtomicBool>) -> Curl {
        Curl {
            stop: Some(stop),
            ..self
        }
    }

    /// The path of the program that runs.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Runs curl in `folder` to write `url`'s body to the file `name` there.
    fn run(
        &self,
        url: &str,
        folder: &Path,
        name: &str,
        max: u64,
        max_time: Duration,
    ) -> Result<(), UpdateError> {
        let mut command = Command::new(&self.program);
        command
            .args(curl_args(url, name, max, max_time)?)
            .current_dir(folder);
        finish(command, self.stop.as_deref(), &folder.join(name))
    }
}

impl Fetch for Curl {
    /// Downloads into a file in a folder of its own in the system's temporary folder, reads it
    /// back and removes the folder: a body never waits in a pipe.
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError> {
        https_only(url)?;
        let dir = tempfile::Builder::new()
            .prefix(&format!("{TEMP_PREFIX}update-"))
            .tempdir()
            .map_err(|e| UpdateError::Io(format!("a temporary folder: {e}")))?;
        self.run(url, dir.path(), ANSWER, max, GET_TIME)?;
        read_at_most(&dir.path().join(ANSWER), max)
    }

    /// `to` must be a plain file name in a folder. It is removed again when the download fails
    /// or is too large.
    fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError> {
        https_only(url)?;
        let (folder, name) = folder_and_name(to)?;
        let saved = self
            .run(url, folder, name, max, SAVE_TIME)
            .and_then(|()| saved_size(to))
            .and_then(|size| {
                if size > max {
                    Err(too_large(max))
                } else {
                    Ok(())
                }
            });
        if saved.is_err() {
            let _ = fs::remove_file(to);
        }
        saved
    }
}

/// curl's arguments to write `url`'s body to the file `name` in the folder it runs in:
/// - first `-q`: no `.curlrc`, so nothing but these arguments says what curl does;
/// - https only, redirects included, at most 5 of them;
/// - fail on an HTTP error, rather than save the error page;
/// - 15 seconds to connect, `max_time` (whole seconds) in all, at most `max` bytes;
/// - no globbing: `[]` and `{}` in an address are the address's own;
/// - the User-Agent `<DATA_DIR_NAME>/<VERSION>`, and GitHub's `Accept` header for its API;
/// - the file's name alone, never a path;
/// - the address last, after `--`.
///
/// An address that is not https is refused ([`UpdateError::Network`]), and a name that is not a
/// plain file name ([`UpdateError::Io`]), so nothing runs for them.
pub fn curl_args(
    url: &str,
    name: &str,
    max: u64,
    max_time: Duration,
) -> Result<Vec<OsString>, UpdateError> {
    https_only(url)?;
    if !is_plain_name(name) {
        return Err(UpdateError::Io(format!(
            "{:?} is not a plain file name",
            cut(name)
        )));
    }
    let mut args: Vec<OsString> = [
        "-q",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-redirs",
        "5",
        "--connect-timeout",
        "15",
        "--max-time",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(max_time.as_secs().max(1).to_string().into());
    args.push("--max-filesize".into());
    args.push(max.to_string().into());
    args.push("--globoff".into());
    args.push("-A".into());
    args.push(format!("{DATA_DIR_NAME}/{VERSION}").into());
    if url.starts_with(API) {
        args.push("-H".into());
        args.push("Accept: application/vnd.github+json".into());
    }
    args.push("-o".into());
    args.push(name.into());
    args.push("--".into());
    args.push(url.into());
    Ok(args)
}

fn https_only(url: &str) -> Result<(), UpdateError> {
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(UpdateError::Network(format!(
            "refused an address that is not https: {}",
            cut(url)
        )))
    }
}

/// The folder `to` is in and its plain file name, where curl runs and what it writes.
fn folder_and_name(to: &Path) -> Result<(&Path, &str), UpdateError> {
    let folder = to.parent().filter(|folder| !folder.as_os_str().is_empty());
    let name = to.file_name().and_then(OsStr::to_str);
    match (folder, name) {
        (Some(folder), Some(name)) if is_plain_name(name) => Ok((folder, name)),
        _ => Err(UpdateError::Io(format!(
            "{} is not a plain file in a folder",
            cut(&to.display().to_string())
        ))),
    }
}

fn too_large(max: u64) -> UpdateError {
    UpdateError::Network(format!("the answer is larger than {max} bytes"))
}

/// Runs `command` (curl, or a test's program) to its end, with no window on Windows. When
/// `stop` is given, it is looked at every [`POLL`]; once it is set, the program is killed and
/// `partial`, the file it writes, is removed.
///
/// A program that cannot be started is [`UpdateError::NoCurl`] only when it is not there; a
/// folder to run in that is not there is [`UpdateError::Io`].
fn finish(
    mut command: Command,
    stop: Option<&AtomicBool>,
    partial: &Path,
) -> Result<(), UpdateError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW`: no console window flashes up for curl.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let program = PathBuf::from(command.get_program());
    let folder = command
        .get_current_dir()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let not_run = |e: io::Error| {
        if e.kind() == io::ErrorKind::NotFound && !program.is_file() {
            UpdateError::NoCurl
        } else {
            UpdateError::Io(format!(
                "could not run {} in {}: {e}",
                program.display(),
                folder.display()
            ))
        }
    };
    let output = match stop {
        None => command.output().map_err(not_run)?,
        Some(stop) if stop.load(Ordering::Relaxed) => return Err(UpdateError::Stopped),
        Some(stop) => {
            let child = command.spawn().map_err(not_run)?;
            wait_or_stop(child, stop, partial)?
        }
    };
    if output.status.success() {
        Ok(())
    } else {
        Err(UpdateError::Network(failure(&output)))
    }
}

/// Waits for `child` to end, or kills it once `stop` is set and removes `partial`. Its error
/// words are read on a thread of their own, so a full pipe never holds it up; once the child is
/// killed, they are not needed, and the thread is left to end on its own.
fn wait_or_stop(
    mut child: Child,
    stop: &AtomicBool,
    partial: &Path,
) -> Result<Output, UpdateError> {
    let end = |child: &mut Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    let reader = child
        .stderr
        .take()
        .map(|mut pipe| {
            thread::Builder::new().spawn(move || {
                let mut words = Vec::new();
                let _ = pipe.read_to_end(&mut words);
                words
            })
        })
        .transpose();
    let words = match reader {
        Ok(words) => words,
        Err(e) => {
            end(&mut child);
            return Err(UpdateError::Io(format!(
                "a thread to read curl's words: {e}"
            )));
        }
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            end(&mut child);
            let _ = fs::remove_file(partial);
            return Err(UpdateError::Stopped);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr = words
                    .and_then(|reader| reader.join().ok())
                    .unwrap_or_default();
                return Ok(Output {
                    status,
                    stdout: Vec::new(),
                    stderr,
                });
            }
            Ok(None) => thread::sleep(POLL),
            Err(e) => {
                end(&mut child);
                return Err(UpdateError::Io(format!("waiting for curl: {e}")));
            }
        }
    }
}

/// curl's own words for a failure (`curl: (6) Could not resolve host: …`), or its exit code.
fn failure(output: &Output) -> String {
    let words = String::from_utf8_lossy(&output.stderr);
    let words = words.trim();
    match (output.status.code(), words.is_empty()) {
        (Some(code), true) => format!("curl ended with {code}"),
        (None, true) => "curl was stopped".to_owned(),
        (_, false) => cut(words),
    }
}

/// The body curl wrote to `file`, if it is no more than `max` bytes. curl writes no file for an
/// empty body.
fn read_at_most(file: &Path, max: u64) -> Result<Vec<u8>, UpdateError> {
    let opened = match File::open(file) {
        Ok(opened) => opened,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(UpdateError::Io(format!("reading the answer: {e}"))),
    };
    let mut body = Vec::new();
    opened
        .take(max.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|e| UpdateError::Io(format!("reading the answer: {e}")))?;
    if body.len() as u64 > max {
        return Err(too_large(max));
    }
    Ok(body)
}

/// The size of the file curl saved, made empty when curl wrote none (an empty body).
fn saved_size(file: &Path) -> Result<u64, UpdateError> {
    let io_error = |e: io::Error| UpdateError::Io(format!("{}: {e}", file.display()));
    match fs::metadata(file) {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            File::create(file).map_err(io_error)?;
            Ok(0)
        }
        Err(e) => Err(io_error(e)),
    }
}

/// Where the system keeps curl, in the order they are tried.
#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    vec![windows_curl(std::env::var_os("SystemRoot"))]
}

/// `<SystemRoot>\System32\curl.exe`, or under `C:\Windows` when `SystemRoot` is not set or not
/// an absolute path.
#[cfg(windows)]
fn windows_curl(system_root: Option<OsString>) -> PathBuf {
    system_root
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("curl.exe")
}

#[cfg(target_os = "macos")]
fn candidates() -> Vec<PathBuf> {
    vec![PathBuf::from("/usr/bin/curl")]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn candidates() -> Vec<PathBuf> {
    vec![PathBuf::from("/usr/bin/curl"), PathBuf::from("/bin/curl")]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_is_looked_for_by_absolute_path_only() {
        let candidates = candidates();
        assert_ne!(candidates.len(), 0);
        for program in candidates {
            assert!(program.is_absolute(), "{}", program.display());
            assert_eq!(
                program.file_stem().unwrap(),
                "curl",
                "{}",
                program.display()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_curl_is_in_system32_of_the_system_root() {
        assert_eq!(
            windows_curl(Some(r"D:\Win".into())),
            PathBuf::from(r"D:\Win\System32\curl.exe")
        );
        assert_eq!(
            windows_curl(None),
            PathBuf::from(r"C:\Windows\System32\curl.exe")
        );
        assert_eq!(
            windows_curl(Some(r"Win".into())),
            PathBuf::from(r"C:\Windows\System32\curl.exe")
        );
    }

    /// A program in a folder that is just made, so nothing is there to run.
    fn missing_curl() -> (tempfile::TempDir, Curl) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("no-such-program");
        (
            dir,
            Curl {
                program,
                stop: None,
            },
        )
    }

    #[test]
    fn an_address_that_is_not_https_is_refused_before_anything_runs() {
        // Were anything run, the missing program would make it `NoCurl`.
        let (dir, curl) = missing_curl();
        let to = dir.path().join("file");
        for url in [
            "http://example.com/a",
            "file:///etc/passwd",
            "HTTPS://x",
            " https://x",
        ] {
            assert!(
                matches!(curl.get(url, 10), Err(UpdateError::Network(_))),
                "{url}"
            );
            assert!(
                matches!(curl.save(url, &to, 10), Err(UpdateError::Network(_))),
                "{url}"
            );
        }
        assert!(!to.exists());
    }

    #[test]
    fn a_missing_curl_is_no_curl() {
        let (dir, curl) = missing_curl();
        assert_eq!(
            curl.get("https://example.com/", 10),
            Err(UpdateError::NoCurl)
        );
        let to = dir.path().join("file");
        assert_eq!(
            curl.save("https://example.com/", &to, 10),
            Err(UpdateError::NoCurl)
        );
        assert!(!to.exists());
    }

    #[test]
    fn a_place_to_save_must_be_a_plain_file_in_a_folder() {
        // Were anything run, the missing program would make it `NoCurl`.
        let (dir, curl) = missing_curl();
        for to in [
            PathBuf::from("package.tar.gz"),
            PathBuf::new(),
            dir.path().join(".."),
            dir.path().join("nul.txt"),
        ] {
            assert!(
                matches!(
                    curl.save("https://example.com/", &to, 10),
                    Err(UpdateError::Io(_))
                ),
                "{}",
                to.display()
            );
        }
    }

    #[test]
    fn a_transfer_asked_for_once_stopped_does_not_start() {
        // Were anything run, the missing program would make it `NoCurl`.
        let (dir, curl) = missing_curl();
        let curl = curl.with_stop(Arc::new(AtomicBool::new(true)));
        assert_eq!(
            curl.get("https://example.com/", 10),
            Err(UpdateError::Stopped)
        );
        let to = dir.path().join("file");
        assert_eq!(
            curl.save("https://example.com/", &to, 10),
            Err(UpdateError::Stopped)
        );
        assert!(!to.exists());
    }

    /// The system's `sleep`, which runs for as long as it is told.
    #[cfg(unix)]
    fn sleep_program() -> &'static Path {
        ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .map(Path::new)
            .find(|program| program.is_file())
            .expect("a sleep program")
    }

    /// A program that runs for 30 seconds, stopped after a fifth of a second: it is killed, and
    /// the file it was writing is removed. Without the kill, it would end on its own and be `Ok`.
    #[cfg(unix)]
    #[test]
    fn a_running_transfer_is_killed_when_stopped() {
        let sleep = sleep_program();
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("package.tar.gz");
        fs::write(&partial, b"the first bytes").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let setter = {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::Relaxed);
            })
        };
        let mut command = Command::new(sleep);
        command.arg("30");
        assert_eq!(
            finish(command, Some(&stop), &partial),
            Err(UpdateError::Stopped)
        );
        setter.join().unwrap();
        assert!(!partial.exists());
    }

    /// With a flag that is never set, a program runs to its end, and its error words are read.
    #[cfg(unix)]
    #[test]
    fn a_transfer_that_is_not_stopped_ends_as_usual() {
        let sleep = sleep_program();
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("answer");
        let stop = AtomicBool::new(false);
        let mut command = Command::new(sleep);
        command.arg("0");
        assert_eq!(finish(command, Some(&stop), &partial), Ok(()));
        // `sleep` refuses an option it does not know, in words of its own, and fails.
        let mut command = Command::new(sleep);
        command.arg("--no-such-option");
        let result = finish(command, Some(&stop), &partial);
        assert!(
            matches!(&result, Err(UpdateError::Network(words)) if words.contains("sleep")),
            "{result:?}"
        );
    }

    /// A program that is there, asked to run in a folder that is not: that is not a missing
    /// curl, with or without a stop flag.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_there_is_not_a_missing_curl() {
        let sleep = sleep_program();
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        let never = AtomicBool::new(false);
        for stop in [None, Some(&never)] {
            let mut command = Command::new(sleep);
            command.arg("0").current_dir(&gone);
            let result = finish(command, stop, &gone.join("answer"));
            assert!(
                matches!(&result, Err(UpdateError::Io(words)) if words.contains("gone")),
                "{result:?}"
            );
        }
        // The same through `save`, which runs in the folder it saves to.
        let curl = Curl {
            program: sleep.to_path_buf(),
            stop: None,
        };
        let to = gone.join("package.tar.gz");
        let result = curl.save("https://example.com/", &to, 10);
        assert!(matches!(&result, Err(UpdateError::Io(_))), "{result:?}");
        assert!(!gone.exists());
    }

    #[test]
    fn an_answer_over_its_limit_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("answer");
        fs::write(&file, b"12345").unwrap();
        assert_eq!(read_at_most(&file, 5).unwrap(), b"12345");
        assert!(matches!(
            read_at_most(&file, 4),
            Err(UpdateError::Network(_))
        ));
        assert_eq!(read_at_most(&dir.path().join("none"), 4).unwrap(), b"");
    }

    #[test]
    fn a_long_address_is_cut_in_the_error() {
        let url = format!("http://{}", "a".repeat(10_000));
        let error = https_only(&url).unwrap_err().to_string();
        assert!(
            error.chars().count() < 300,
            "{} characters",
            error.chars().count()
        );
    }
}
