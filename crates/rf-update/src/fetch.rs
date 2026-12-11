//! The network: [`Fetch`], and [`Curl`], which is the system's curl run without a shell.
//!
//! The app has no TLS stack of its own. Windows 10 1803 and later keep curl in
//! `%SystemRoot%\System32`, macOS in `/usr/bin`, and Linux in `/usr/bin` or `/bin`. Only https
//! is used, redirects included, and the only thing sent is the User-Agent
//! `<DATA_DIR_NAME>/<VERSION>` (PRIV-02). What comes back is trusted only once the signature
//! and the hashes say so.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use rf_core::identity::{DATA_DIR_NAME, TEMP_PREFIX, VERSION};

use crate::UpdateError;

/// GitHub's REST API, which gets the `Accept` header it asks for.
const API: &str = "https://api.github.com/";

/// How long a [`Fetch::get`] may take in all: the release list and the signed list are small.
const GET_TIME: Duration = Duration::from_secs(60);

/// How long a [`Fetch::save`] may take in all: a package is tens of megabytes.
const SAVE_TIME: Duration = Duration::from_mins(30);

/// Gets things from the network. The app uses [`Curl`]; tests serve bytes from a map.
pub trait Fetch {
    /// The body at `url`, if it is no more than `max` bytes.
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError>;

    /// Writes the body at `url` to the file `to`, made or replaced, if it is no more than `max`
    /// bytes. After an error, whatever is left at `to` is not to be trusted.
    fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError>;
}

/// The system's curl, run by its absolute path with a list of arguments and no shell, without a
/// window on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Curl {
    program: PathBuf,
}

impl Curl {
    /// The system's curl, or [`UpdateError::NoCurl`] when it is not there.
    pub fn find() -> Result<Curl, UpdateError> {
        candidates()
            .into_iter()
            .find(|program| program.is_file())
            .map(|program| Curl { program })
            .ok_or(UpdateError::NoCurl)
    }

    /// The path of the program that runs.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Runs curl to write `url`'s body to `out`.
    fn run(&self, url: &str, out: &Path, max: u64, max_time: Duration) -> Result<(), UpdateError> {
        let mut command = Command::new(&self.program);
        command
            .args(curl_args(url, out, max, max_time)?)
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
        let output = command.output().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => UpdateError::NoCurl,
            _ => UpdateError::Io(format!("could not run {}: {e}", self.program.display())),
        })?;
        if output.status.success() {
            Ok(())
        } else {
            Err(UpdateError::Network(failure(&output)))
        }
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
        let file = dir.path().join("answer");
        self.run(url, &file, max, GET_TIME)?;
        read_at_most(&file, max)
    }

    /// Removes `to` again when the download fails or is too large.
    fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError> {
        https_only(url)?;
        let saved = self
            .run(url, to, max, SAVE_TIME)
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

/// curl's arguments to write `url`'s body to the file `out`:
/// - https only, redirects included, at most 5 of them;
/// - fail on an HTTP error, rather than save the error page;
/// - 15 seconds to connect, `max_time` (whole seconds) in all, at most `max` bytes;
/// - no globbing: `[]` and `{}` in an address are the address's own;
/// - the User-Agent `<DATA_DIR_NAME>/<VERSION>`, and GitHub's `Accept` header for its API;
/// - the address last, after `--`.
///
/// An address that is not https is refused here, so nothing runs for it.
pub fn curl_args(
    url: &str,
    out: &Path,
    max: u64,
    max_time: Duration,
) -> Result<Vec<OsString>, UpdateError> {
    https_only(url)?;
    let mut args: Vec<OsString> = [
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
    args.push(out.into());
    args.push("--".into());
    args.push(url.into());
    Ok(args)
}

fn https_only(url: &str) -> Result<(), UpdateError> {
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(UpdateError::Network(format!(
            "refused an address that is not https: {url}"
        )))
    }
}

fn too_large(max: u64) -> UpdateError {
    UpdateError::Network(format!("the answer is larger than {max} bytes"))
}

/// curl's own words for a failure (`curl: (6) Could not resolve host: …`), or its exit code.
fn failure(output: &Output) -> String {
    let words = String::from_utf8_lossy(&output.stderr);
    let words: String = words.trim().chars().take(400).collect();
    match (output.status.code(), words.is_empty()) {
        (Some(code), true) => format!("curl ended with {code}"),
        (None, true) => "curl was stopped".to_owned(),
        (_, false) => words,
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
        (dir, Curl { program })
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
}
