//! [`Curl`]: the system's curl, run without a shell, as for the updates of the app.
//!
//! Everybody on the computer can read the command line of a program, so nothing is on curl's but how to
//! send ([`ARGUMENTS`]). The address, the key and the question go through its standard input, as the
//! configuration that `-K -` reads there. They are in no file and in no variable of the environment, and
//! what curl says of an error is thrown away: only its exit code is looked at.
//!
//! A proxy comes from the environment only (`HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`).

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use rf_core::identity::{DATA_DIR_NAME, VERSION};
use rf_vfs::CancelToken;
use zeroize::Zeroizing;

use super::head::Heads;
use super::{Call, Head, POLL, Verb, Wire};
use crate::Trouble;

/// The one scheme that curl may speak.
#[cfg(not(feature = "trial"))]
const SCHEME: &str = "=https";
#[cfg(feature = "trial")]
const SCHEME: &str = "=http";

/// curl's arguments, the same for every call:
/// - first `-q`: no `.curlrc` of the person's, which could send what it likes along;
/// - no meter of the progress; the body as it comes (`-N`), behind its head (`-i`);
/// - https alone, and no redirect is followed, as the key would go along;
/// - 15 seconds to connect, 10 minutes in all;
/// - no globbing: an address is taken as it is;
/// - all else from the standard input.
///
/// An error of the service is not to fail (`--fail` would throw its body away), and nothing here turns off
/// the looking at certificates.
const ARGUMENTS: [&str; 13] = [
    "-q",
    "-sS",
    "-N",
    "-i",
    "--proto",
    SCHEME,
    "--connect-timeout",
    "15",
    "--max-time",
    "600",
    "--globoff",
    "-K",
    "-",
];

/// The most bytes of a question as it is written for curl. Its configuration is read line by line, and a
/// line of 10 MiB is too much for it.
const MOST_SENT: usize = 4 * 1024 * 1024;

/// The same for a curl before 8.2, which takes lines of less than 100 KiB only.
///
/// This is from memory: no curl as old as that was there to try it with. A Windows that was not updated for
/// long can have one. It would go on without the line, and nothing that comes back then tells why.
const MOST_SENT_BY_OLD: usize = 99 * 1024;

/// How much is waited for and taken from a program.
struct Limits {
    /// The longest time without a byte.
    silence: Duration,
    /// The most bytes, heads and all.
    most: usize,
}

/// Those of a call. In a stream the services say at least every 30 seconds that they are still there.
const LIMITS: Limits = Limits {
    silence: Duration::from_secs(120),
    most: 8 * 1024 * 1024,
};

/// The longest silence before an answer that comes in one piece. Nothing is heard of it until its last word is
/// written, and it is billed for even when nobody waits that long.
const WHOLE_SILENCE: Duration = Duration::from_mins(5);

/// What is waited for when `call` is sent.
fn limits(call: &Call) -> Limits {
    let is_whole_answer = call.body().is_some() && !call.streams();
    Limits {
        silence: if is_whole_answer {
            WHOLE_SILENCE
        } else {
            LIMITS.silence
        },
        ..LIMITS
    }
}

/// How long a program may take to end once it has closed its output.
const TO_END: Duration = Duration::from_secs(10);

/// The system's curl. It is looked for at the first call, and not before: who never asks has none of it.
#[derive(Default)]
pub struct Curl {
    found: OnceLock<Found>,
    /// The port of the server on this computer that stands in for the services. Without one nothing is
    /// sent: this build never reaches a service.
    #[cfg(feature = "trial")]
    port: Option<u16>,
}

struct Found {
    program: PathBuf,
    /// It knows [`BEST_EFFORT`].
    can_best_effort: bool,
    /// The most bytes of a question that it takes.
    most_sent: usize,
}

/// Without the path of the program.
impl fmt::Debug for Curl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Curl").finish_non_exhaustive()
    }
}

impl Curl {
    #[cfg(not(feature = "trial"))]
    pub fn new() -> Curl {
        Curl::default()
    }

    /// Takes the port from the environment.
    #[cfg(feature = "trial")]
    pub fn new() -> Curl {
        let port = std::env::var("AI_TRIAL_PORT")
            .ok()
            .and_then(|port| port.parse().ok());
        Curl {
            found: OnceLock::new(),
            port,
        }
    }

    fn found(&self, cancel: &CancelToken) -> Result<&Found, Trouble> {
        if let Some(found) = self.found.get() {
            return Ok(found);
        }
        let program = rf_update::Curl::find()
            .map_err(|_| Trouble::NoCurl)?
            .program()
            .to_path_buf();
        // Only on Windows, as only there the switch is of use, and only there an old curl can be: the other
        // systems that the app is for came with a newer one.
        let version = if cfg!(windows) {
            version(&program, cancel)?
        } else {
            None
        };
        Ok(self.found.get_or_init(|| Found {
            program,
            can_best_effort: knows_best_effort(version),
            most_sent: most_sent(version),
        }))
    }

    /// Where `call` goes.
    #[cfg(not(feature = "trial"))]
    #[expect(
        clippy::unused_self,
        clippy::unnecessary_wraps,
        reason = "the trial build looks at the port"
    )]
    fn base(&self, call: &Call) -> Result<String, Trouble> {
        Ok(call.service.host().to_owned())
    }

    /// The server of the trial, and only with a key that is none.
    #[cfg(feature = "trial")]
    fn base(&self, call: &Call) -> Result<String, Trouble> {
        let port = self.port.ok_or(Trouble::Offline)?;
        let mut keys = call
            .headers
            .iter()
            .filter(|(name, _)| matches!(*name, "authorization" | "x-goog-api-key"))
            .map(|(_, value)| value.strip_prefix("Bearer ").unwrap_or(value.as_str()))
            .peekable();
        if keys.peek().is_none() || !keys.all(|key| key.starts_with("TEST-")) {
            return Err(Trouble::BadKey);
        }
        Ok(format!("http://127.0.0.1:{port}/{}", call.service.id()))
    }
}

impl Wire for Curl {
    fn send(
        &self,
        call: &Call,
        hear: &mut dyn FnMut(&[u8]),
        cancel: &CancelToken,
    ) -> Result<Head, Trouble> {
        let found = self.found(cancel)?;
        let mut more = Vec::new();
        if found.can_best_effort {
            more.push(BEST_EFFORT);
        }
        if cfg!(feature = "trial") {
            more.push("noproxy = \"*\"");
        }
        let settings = settings(call, &self.base(call)?, &more, found.most_sent)?;
        let mut heads = Heads::new(Timestamp::now());
        let mut has_body = false;
        let code = run(
            command(&found.program),
            settings,
            &limits(call),
            &mut |bytes| {
                heads.take(bytes, &mut |body| {
                    has_body = true;
                    hear(body);
                })
            },
            cancel,
        )?;
        if code == Some(0) {
            heads.finish(hear)
        } else {
            Err(by_exit(code, has_body))
        }
    }
}

/// curl as it is run. It writes the secrets of its connections to the file that `SSLKEYLOGFILE` names, with
/// which all that is sent could be read by who listens in: that variable does not reach it.
fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.args(ARGUMENTS).env_remove("SSLKEYLOGFILE");
    command
}

/// What curl reads from its standard input, a line for each of its options. `more` are lines as they are,
/// and `most_sent` the most bytes of that with the question.
///
/// It is in one piece from the start, and wiped when it goes: the key is in it.
fn settings(
    call: &Call,
    base: &str,
    more: &[&str],
    most_sent: usize,
) -> Result<Zeroizing<Vec<u8>>, Trouble> {
    let body = call.body().unwrap_or_default();
    let headers: usize = call
        .headers
        .iter()
        .map(|(name, value)| name.len() + 2 * value.len() + 16)
        .sum();
    let more_bytes: usize = more.iter().map(|line| line.len() + 1).sum();
    let room = 2 * body.len() + headers + more_bytes + base.len() + call.path.len() + 256;
    let mut out = Zeroizing::new(Vec::with_capacity(room));
    let mut line = |option: &str, text: [&[u8]; 3]| {
        out.extend_from_slice(option.as_bytes());
        out.extend_from_slice(b" = \"");
        let is_whole = text.into_iter().all(|text| quote(text, &mut out));
        out.extend_from_slice(b"\"\n");
        is_whole
    };
    line("url", [base.as_bytes(), call.path.as_bytes(), b""]);
    for (name, value) in &call.headers {
        // The key was looked at when it was typed. The store it comes from now could be another's.
        if !line("header", [name.as_bytes(), b": ", value.as_bytes()]) {
            return Err(Trouble::BadKey);
        }
    }
    // Else curl asks first whether it may send much, and waits for the answer.
    line("header", [b"expect:", b"", b""]);
    let agent = [DATA_DIR_NAME.as_bytes(), b"/", VERSION.as_bytes()];
    line("user-agent", agent);
    for option in more {
        out.extend_from_slice(option.as_bytes());
        out.push(b'\n');
    }
    if let Verb::Post(body) = &call.verb {
        let before = out.len();
        let mut line = |text: &[u8]| {
            out.extend_from_slice(b"data-raw = \"");
            let is_whole = quote(text, &mut out);
            out.extend_from_slice(b"\"\n");
            is_whole
        };
        if !line(body) {
            return Err(Trouble::BadRequest);
        }
        if out.len() - before > most_sent {
            return Err(Trouble::TooLarge);
        }
    }
    Ok(out)
}

/// Writes `text` for the inside of a quoted text of the configuration. `false`: there is something in it
/// that could end the line, or that curl would not read as it is.
fn quote(text: &[u8], out: &mut Vec<u8>) -> bool {
    for byte in text {
        match byte {
            b'"' | b'\\' => out.extend_from_slice(&[b'\\', *byte]),
            b' '..=b'~' => out.push(*byte),
            _ => return false,
        }
    }
    true
}

/// Where a network blocks the way to the lists of certificates that were taken back, Windows would refuse
/// every connection. With this the lists are looked at when they are there. The certificate itself is
/// looked at all the same.
const BEST_EFFORT: &str = "ssl-revoke-best-effort";

/// Whether a curl of this version has [`BEST_EFFORT`], which came with 7.70.
fn knows_best_effort(version: Option<(u32, u32)>) -> bool {
    version.is_some_and(|version| version > (7, 70))
}

/// The most bytes of a question that a curl of this version takes. One that does not say its version is taken
/// for a new one, as most are: what it could send is not to be refused.
fn most_sent(version: Option<(u32, u32)>) -> usize {
    if version.is_some_and(|version| version < (8, 2)) {
        MOST_SENT_BY_OLD
    } else {
        MOST_SENT
    }
}

/// The version of `program`, or `None` when it does not say.
fn version(program: &Path, cancel: &CancelToken) -> Result<Option<(u32, u32)>, Trouble> {
    let mut command = Command::new(program);
    command.args(["-q", "--version"]);
    let limits = Limits {
        silence: Duration::from_secs(10),
        most: 64 * 1024,
    };
    let mut told = Vec::new();
    let mut hear = |bytes: &[u8]| {
        told.extend_from_slice(bytes);
        Ok(())
    };
    match run(command, Zeroizing::default(), &limits, &mut hear, cancel) {
        Ok(_) => Ok(version_in(&told)),
        Err(trouble @ (Trouble::NoCurl | Trouble::Stopped)) => Err(trouble),
        Err(_) => Ok(None),
    }
}

/// The version in `curl 8.7.1 (x86_64-apple-darwin24.0) libcurl/8.7.1 …`.
fn version_in(told: &[u8]) -> Option<(u32, u32)> {
    let told = String::from_utf8_lossy(told);
    let mut numbers = told
        .strip_prefix("curl ")?
        .split_whitespace()
        .next()?
        .split('.');
    let mut next = || numbers.next()?.parse().ok();
    Some((next()?, next()?))
}

/// A program that is ended when this goes, in whatever way that is.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs `command` with `input`, and gives `hear` what it writes. Gives back its exit code, or `None` when
/// something else ended it.
///
/// The input is written and the output read by a thread each, so that neither holds up the other, and this
/// one looks at `cancel` all the while. Both end by themselves once the program is gone.
fn run(
    mut command: Command,
    input: Zeroizing<Vec<u8>>,
    limits: &Limits,
    hear: &mut dyn FnMut(&[u8]) -> Result<(), Trouble>,
    cancel: &CancelToken,
) -> Result<Option<i32>, Trouble> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // What it says of an error names addresses, and nobody is to read it.
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW`: no console window flashes up for curl.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    if cancel.is_cancelled() {
        return Err(Trouble::Stopped);
    }
    let mut running = Running(command.spawn().map_err(|_| Trouble::NoCurl)?);
    let (Some(mut stdin), Some(stdout)) = (running.0.stdin.take(), running.0.stdout.take()) else {
        return Err(Trouble::NoCurl);
    };
    // Only a few pieces wait: what goes on without end does not fill the memory.
    let (sender, pieces) = mpsc::sync_channel(4);
    let has_threads = thread::Builder::new()
        .spawn(move || read_all(stdout, &sender))
        .is_ok()
        && thread::Builder::new()
            .spawn(move || {
                // A program that has ended reads no more, and its exit code says why.
                let _ = stdin.write_all(&input);
            })
            .is_ok();
    if !has_threads {
        return Err(Trouble::NoCurl);
    }
    listen(&pieces, limits, hear, cancel)?;
    let closed = Instant::now();
    loop {
        match running.0.try_wait() {
            Ok(Some(status)) => return Ok(status.code()),
            Ok(None) if cancel.is_cancelled() => return Err(Trouble::Stopped),
            Ok(None) if closed.elapsed() < TO_END => thread::sleep(Duration::from_millis(5)),
            Ok(None) | Err(_) => return Err(Trouble::Broken),
        }
    }
}

/// Gives on what comes from `output`, until it ends or nobody listens any more.
fn read_all(mut output: impl Read, sender: &SyncSender<Vec<u8>>) {
    let mut buffer = vec![0; 16 * 1024];
    while let Ok(length @ 1..) = output.read(&mut buffer) {
        if sender.send(buffer[..length].to_vec()).is_err() {
            break;
        }
    }
}

/// Gives `hear` the `pieces` until there are no more.
fn listen(
    pieces: &Receiver<Vec<u8>>,
    limits: &Limits,
    hear: &mut dyn FnMut(&[u8]) -> Result<(), Trouble>,
    cancel: &CancelToken,
) -> Result<(), Trouble> {
    let (mut last, mut heard) = (Instant::now(), 0);
    loop {
        let piece = pieces.recv_timeout(POLL);
        if cancel.is_cancelled() {
            return Err(Trouble::Stopped);
        }
        match piece {
            Ok(piece) => {
                last = Instant::now();
                heard += piece.len();
                if heard > limits.most {
                    return Err(Trouble::Broken);
                }
                hear(&piece)?;
            }
            Err(RecvTimeoutError::Timeout) if last.elapsed() > limits.silence => {
                return Err(Trouble::Slow);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Why curl ended with `code`. `has_body`: a part of an answer had come.
fn by_exit(code: Option<i32>, has_body: bool) -> Trouble {
    match code {
        // No proxy, no such host, no connection.
        Some(5..=7) => Trouble::Offline,
        Some(28) => Trouble::Slow,
        // No TLS with it, or a certificate that is not trusted: most likely that of a device in the
        // network that looks into everything, as schools have them.
        Some(35 | 51 | 58 | 60 | 77) => Trouble::Blocked,
        // The connection was lost.
        Some(52 | 56) if !has_body => Trouble::Offline,
        _ => Trouble::Broken,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use rf_core::Secret;

    use super::*;
    use crate::Service;

    const KEY: &str = "TEST-0123456789abcdef";

    fn key() -> Secret {
        Secret::new(KEY.to_owned())
    }

    fn question(body: &str) -> Call {
        Call::question(Service::Claude, &key(), body.as_bytes().to_vec(), true)
    }

    fn text(settings: &[u8]) -> &str {
        std::str::from_utf8(settings).expect("text")
    }

    /// Everybody on the computer can read them.
    #[test]
    fn the_arguments_hold_neither_key_nor_text() {
        let command = command(Path::new("curl"));
        let arguments: Vec<&OsStr> = command.get_args().collect();
        let scheme = if cfg!(feature = "trial") {
            "=http"
        } else {
            "=https"
        };
        assert_eq!(
            arguments,
            [
                "-q",
                "-sS",
                "-N",
                "-i",
                "--proto",
                scheme,
                "--connect-timeout",
                "15",
                "--max-time",
                "600",
                "--globoff",
                "-K",
                "-",
            ]
        );
    }

    /// Nor is anything in the environment but what the app itself was started with.
    #[test]
    fn the_key_log_of_tls_is_taken_out() {
        let command = command(Path::new("curl"));
        let changed: Vec<_> = command.get_envs().collect();
        assert_eq!(changed, [(OsStr::new("SSLKEYLOGFILE"), None)]);
    }

    #[test]
    fn the_settings_come_first_to_last() {
        let call = question(r#"{"text":"\uac00 \"a\" \\"}"#);
        let settings =
            settings(&call, Service::Claude.host(), &["more"], MOST_SENT).expect("settings");
        assert_eq!(
            text(&settings),
            format!(
                r#"url = "https://api.anthropic.com/v1/messages"
header = "authorization: Bearer {KEY}"
header = "anthropic-version: 2026-10-21"
header = "content-type: application/json"
header = "accept: text/event-stream"
header = "expect:"
user-agent = "{DATA_DIR_NAME}/{VERSION}"
more
data-raw = "{{\"text\":\"\\uac00 \\\"a\\\" \\\\\"}}"
"#
            )
        );
        let list = Call::models(Service::Gemini, &key());
        let settings =
            super::settings(&list, Service::Gemini.host(), &[], MOST_SENT).expect("settings");
        assert_eq!(
            text(&settings),
            format!(
                r#"url = "https://generativelanguage.googleapis.com/v1/models?pageSize=1000"
header = "x-goog-api-key: {KEY}"
header = "expect:"
user-agent = "{DATA_DIR_NAME}/{VERSION}"
"#
            )
        );
    }

    /// As curl reads a quoted text: a `\` takes the letter behind it, and a `"` ends it.
    fn unquoted(line: &str) -> (String, &str) {
        let (mut text, mut letters) = (String::new(), line.chars());
        while let Some(letter) = letters.next() {
            match letter {
                '\\' => text.extend(letters.next()),
                '"' => break,
                _ => text.push(letter),
            }
        }
        (text, letters.as_str())
    }

    #[test]
    fn a_quote_stays_inside_its_line() {
        let body = r#"{"a":"\" \\\" \\","b":"\\\\\"url = \"http://127.0.0.1/"}"#;
        let call = question(body);
        let settings = settings(&call, "base", &[], MOST_SENT).expect("settings");
        let line = text(&settings)
            .lines()
            .find_map(|line| line.strip_prefix("data-raw = \""))
            .expect("the body");
        assert_eq!(unquoted(line), (body.to_owned(), ""));
    }

    /// A key that was never looked at: the store of the system can hold anything.
    #[test]
    fn nothing_begins_a_line_of_its_own() {
        for odd in [
            "TEST-1\nurl = \"http://127.0.0.1/\"",
            "TEST-1\r",
            "TEST-\0",
            "TEST-가",
        ] {
            let call = Call::models(Service::ChatGpt, &Secret::new(odd.to_owned()));
            assert_eq!(
                settings(&call, "base", &[], MOST_SENT),
                Err(Trouble::BadKey)
            );
        }
        let quoted = Secret::new("TEST-\"\\".to_owned());
        let call = Call::models(Service::Gemini, &quoted);
        let settings = settings(&call, "base", &[], MOST_SENT).expect("settings");
        assert!(text(&settings).contains("header = \"x-goog-api-key: TEST-\\\"\\\\\"\n"));
        let broken = question("{\n}");
        assert_eq!(
            super::settings(&broken, "base", &[], MOST_SENT),
            Err(Trouble::BadRequest)
        );
    }

    #[test]
    fn the_settings_never_move() {
        let call = question(&"\"\\".repeat(100_000));
        let settings =
            settings(&call, Service::Claude.host(), &[BEST_EFFORT], MOST_SENT).expect("settings");
        let room = settings.capacity();
        // What was asked for at the start, and not a doubling of it, which would leave a copy behind.
        assert!(room < 2 * 200_000 + 2_000, "{room}");
    }

    #[test]
    fn too_much_is_not_sent() {
        let of = |length: usize| settings(&question(&"a".repeat(length)), "base", &[], MOST_SENT);
        assert!(of(MOST_SENT - 100).is_ok());
        assert_eq!(of(MOST_SENT), Err(Trouble::TooLarge));
        // It is the length as it is written that counts.
        let quotes = question(&"\"".repeat(MOST_SENT / 2 + 100));
        assert_eq!(
            settings(&quotes, "base", &[], MOST_SENT),
            Err(Trouble::TooLarge)
        );
    }

    /// What is too long for it is told before it runs. What it does with half of its configuration says
    /// nothing of the length.
    #[test]
    fn an_old_curl_takes_less() {
        let old = most_sent(Some((8, 1)));
        assert!(old < 100 * 1024);
        for (version, most) in [
            (Some((7, 55)), old),
            (Some((7, 83)), old),
            (Some((8, 0)), old),
            (Some((8, 2)), MOST_SENT),
            (Some((8, 5)), MOST_SENT),
            (Some((10, 0)), MOST_SENT),
            // It did not say. Most are new, and what can be sent is not to be refused.
            (None, MOST_SENT),
        ] {
            assert_eq!(most_sent(version), most, "{version:?}");
        }
        let of = |length: usize| settings(&question(&"a".repeat(length)), "base", &[], old);
        let frame = "data-raw = \"\"\n".len();
        assert!(of(old - frame).is_ok());
        assert_eq!(of(old - frame + 1), Err(Trouble::TooLarge));
    }

    /// While it is thought about, a stream says that it is still there. A whole answer says nothing until its
    /// last word is written, and is billed for all the same when nobody waits for it.
    #[test]
    fn a_whole_answer_may_take_longer_than_a_stream_is_silent() {
        let whole = Call::question(Service::Claude, &key(), b"{}".to_vec(), false);
        let list = Call::models(Service::Claude, &key());
        for (call, seconds) in [(question("{}"), 120), (list, 120), (whole, 300)] {
            let limits = limits(&call);
            assert_eq!(limits.silence, Duration::from_secs(seconds), "{call:?}");
            assert_eq!(limits.most, LIMITS.most);
        }
    }

    #[test]
    fn the_version_line_is_read() {
        for (told, version) in [
            (
                "curl 8.7.1 (x86_64-apple-darwin24.0) libcurl/8.7.1\nRelease-Date: 2024-03-27\n",
                Some((8, 7)),
            ),
            (
                "curl 7.70.0 (Windows) libcurl/7.70.0 Schannel\r\n",
                Some((7, 70)),
            ),
            ("curl 7.71.1", Some((7, 71))),
            ("curl 10.0-DEV", None),
            ("curl 10.1.0-DEV (x)", Some((10, 1))),
            ("curl", None),
            ("wget 1.2.3", None),
            ("", None),
        ] {
            assert_eq!(version_in(told.as_bytes()), version, "{told}");
        }
        assert!(!knows_best_effort(None));
        assert!(!knows_best_effort(Some((7, 55))));
        assert!(!knows_best_effort(Some((7, 70))));
        assert!(knows_best_effort(Some((7, 71))));
        assert!(knows_best_effort(Some((8, 0))));
    }

    #[test]
    fn an_exit_code_says_what_went_wrong() {
        for (code, has_body, trouble) in [
            (5, false, Trouble::Offline),
            (6, false, Trouble::Offline),
            (7, false, Trouble::Offline),
            (28, false, Trouble::Slow),
            (28, true, Trouble::Slow),
            (35, false, Trouble::Blocked),
            (51, false, Trouble::Blocked),
            (58, false, Trouble::Blocked),
            (60, false, Trouble::Blocked),
            (77, false, Trouble::Blocked),
            (52, false, Trouble::Offline),
            (56, false, Trouble::Offline),
            (56, true, Trouble::Broken),
            (18, true, Trouble::Broken),
            (26, false, Trouble::Broken),
            (2, false, Trouble::Broken),
        ] {
            assert_eq!(by_exit(Some(code), has_body), trouble, "{code}");
        }
        assert_eq!(by_exit(None, false), Trouble::Broken);
    }

    /// Runs `command` and gives what it wrote.
    fn heard(
        command: Command,
        input: &[u8],
        limits: &Limits,
        cancel: &CancelToken,
    ) -> Result<(Option<i32>, Vec<u8>), Trouble> {
        let mut heard = Vec::new();
        let mut hear = |bytes: &[u8]| {
            heard.extend_from_slice(bytes);
            Ok(())
        };
        let input = Zeroizing::new(input.to_vec());
        let code = run(command, input, limits, &mut hear, cancel)?;
        Ok((code, heard))
    }

    #[test]
    fn a_curl_that_is_not_there_is_told() {
        let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("no such program");
        let cancel = CancelToken::new();
        assert_eq!(
            heard(command(&missing), b"", &LIMITS, &cancel),
            Err(Trouble::NoCurl)
        );
        // What is stopped before it begins does not begin.
        cancel.cancel();
        assert_eq!(
            heard(command(&missing), b"", &LIMITS, &cancel),
            Err(Trouble::Stopped)
        );
    }

    /// Programs of the system in the place of curl, which every Unix has.
    #[cfg(unix)]
    mod stand_ins {
        use super::*;

        #[test]
        fn a_program_is_given_all_and_heard_to_its_end() {
            let input: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 251) as u8).collect();
            let (code, heard) = heard(
                Command::new("/bin/cat"),
                &input,
                &LIMITS,
                &CancelToken::new(),
            )
            .expect("an end");
            assert_eq!(code, Some(0));
            assert!(heard == input);
        }

        #[test]
        fn a_program_that_waits_is_stopped() {
            let sleep = || {
                let mut sleep = Command::new("/bin/sleep");
                sleep.arg("600");
                sleep
            };
            let cancel = CancelToken::new();
            let stop = cancel.clone();
            let stopper = thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                stop.cancel();
            });
            assert_eq!(heard(sleep(), b"", &LIMITS, &cancel), Err(Trouble::Stopped));
            stopper.join().expect("the thread");
            let impatient = Limits {
                silence: Duration::ZERO,
                ..LIMITS
            };
            assert_eq!(
                heard(sleep(), b"", &impatient, &CancelToken::new()),
                Err(Trouble::Slow)
            );
        }

        #[test]
        fn a_program_without_end_is_ended() {
            let endless = || {
                let mut endless = Command::new("/bin/cat");
                endless.arg("/dev/zero");
                endless
            };
            let cancel = CancelToken::new();
            assert_eq!(
                heard(endless(), b"", &LIMITS, &cancel),
                Err(Trouble::Broken)
            );
            let mut refuse = |_: &[u8]| Err(Trouble::BadKey);
            assert_eq!(
                run(
                    endless(),
                    Zeroizing::default(),
                    &LIMITS,
                    &mut refuse,
                    &cancel
                ),
                Err(Trouble::BadKey)
            );
        }
    }

    /// The build for trying the app by hand.
    #[cfg(feature = "trial")]
    mod trial {
        use std::net::{TcpListener, TcpStream};
        use std::sync::mpsc::Sender;

        use super::*;

        fn of(port: Option<u16>) -> Curl {
            Curl {
                found: OnceLock::new(),
                port,
            }
        }

        #[test]
        fn a_trial_goes_to_this_computer_alone() {
            for service in Service::ALL {
                let call = Call::models(service, &key());
                assert_eq!(
                    of(Some(81)).base(&call),
                    Ok(format!("http://127.0.0.1:81/{}", service.id()))
                );
                assert_eq!(of(None).base(&call), Err(Trouble::Offline));
                for real in ["sk-ant-0123", "AQ.0123", "test-1", ""] {
                    let call = Call::models(service, &Secret::new(real.to_owned()));
                    assert_eq!(of(Some(81)).base(&call), Err(Trouble::BadKey));
                }
            }
        }

        /// A long time, which only a fault uses up.
        const PATIENCE: Duration = Duration::from_secs(60);

        /// A server on this computer that gives each of its callers to the next of `scenes`. Gives back
        /// its port.
        fn serve(
            scenes: Vec<Box<dyn FnOnce(Request) + Send>>,
        ) -> (u16, thread::JoinHandle<TcpListener>) {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a socket");
            let port = listener.local_addr().expect("its address").port();
            let server = thread::spawn(move || {
                for scene in scenes {
                    let (stream, _) = listener.accept().expect("a caller");
                    stream
                        .set_read_timeout(Some(PATIENCE))
                        .expect("a time to wait");
                    scene(Request::read(stream));
                }
                listener
            });
            (port, server)
        }

        struct Request {
            stream: TcpStream,
            /// The first line and the headers, in small letters.
            head: String,
            body: Vec<u8>,
        }

        impl Request {
            fn read(mut stream: TcpStream) -> Request {
                let (mut head, mut byte) = (Vec::new(), [0]);
                while !head.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).expect("a head");
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).expect("text").to_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |length| length.parse().expect("a number"));
                let mut body = vec![0; length];
                stream.read_exact(&mut body).expect("a body");
                Request { stream, head, body }
            }

            fn say(&mut self, text: &str) {
                self.stream.write_all(text.as_bytes()).expect("a reader");
            }
        }

        const STREAM: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";

        /// What is sent, as it is: 2 MiB with all that has to be written in another way for curl.
        fn two_mebibytes() -> Vec<u8> {
            let part = r#"{"a \"b\" \\ \uac00 {[*?]} $HOME %PATH%":1},"#;
            format!("[{}0]", part.repeat(2 * 1024 * 1024 / part.len())).into_bytes()
        }

        /// Sends `call` and gives what was heard with the head.
        fn send(curl: &Curl, call: &Call) -> (Result<Head, Trouble>, String) {
            let mut heard = Vec::new();
            let mut hear = |bytes: &[u8]| heard.extend_from_slice(bytes);
            let head = curl.send(call, &mut hear, &CancelToken::new());
            (head, String::from_utf8(heard).expect("text"))
        }

        /// Every key and text goes the way that it goes to a service, but to a socket of this test. CI
        /// runs it by its name with the curl of each of the three systems.
        #[test]
        #[ignore = "runs the system's curl"]
        fn the_systems_curl_speaks_to_this_computer() {
            let found = of(None);
            let found = found.found(&CancelToken::new()).expect("curl");
            assert!(
                version(&found.program, &CancelToken::new())
                    .expect("curl")
                    .is_some()
            );
            much_is_sent_and_a_stream_comes_bit_by_bit();
            what_is_no_answer_is_told();
            what_waits_is_stopped();
        }

        fn much_is_sent_and_a_stream_comes_bit_by_bit() {
            let (heard_first, first_was_heard) = mpsc::channel();
            let scene = move |mut request: Request| {
                assert!(
                    request
                        .head
                        .starts_with("post /claude/v1/messages http/1.1")
                );
                for line in [
                    "authorization: bearer test-0123456789abcdef",
                    "content-type: application/json",
                    "accept: text/event-stream",
                ] {
                    let count = request.head.lines().filter(|has| *has == line).count();
                    assert_eq!(count, 1, "{line}");
                }
                assert!(!request.head.contains("expect:"));
                assert!(request.body == two_mebibytes());
                request.say(STREAM);
                request.say("data: one\n\n");
                // The second part comes only once the first was heard.
                first_was_heard
                    .recv_timeout(PATIENCE)
                    .expect("the first part, before the second");
                request.say("data: two\n\n");
            };
            let (port, server) = serve(vec![Box::new(scene)]);
            let call = Call::question(Service::Claude, &key(), two_mebibytes(), true);
            let mut heard = Vec::new();
            let mut hear = |bytes: &[u8]| {
                heard.extend_from_slice(bytes);
                if heard == b"data: one\n\n" {
                    heard_first.send(()).expect("the server");
                }
            };
            let head = of(Some(port)).send(&call, &mut hear, &CancelToken::new());
            server.join().expect("the server");
            let ok = Head {
                status: 200,
                retry_after: None,
            };
            assert_eq!(head, Ok(ok));
            assert_eq!(heard, b"data: one\n\ndata: two\n\n");
        }

        fn what_is_no_answer_is_told() {
            let (port, server) = serve(vec![
                Box::new(|mut request| {
                    assert!(request.head.starts_with("get /gemini/v1/models?"));
                    request.say(
                        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7\r\n\
                         Content-Length: 11\r\n\r\n{\"error\":1}",
                    );
                }),
                // Somewhere else: nobody follows, and the key stays here.
                Box::new(|mut request| {
                    request.say(
                        "HTTP/1.1 307 Temporary Redirect\r\nLocation: /elsewhere\r\n\
                         Content-Length: 0\r\n\r\n",
                    );
                }),
                // Hung up at once.
                Box::new(drop),
            ]);
            let curl = of(Some(port));
            let call = Call::models(Service::Gemini, &key());
            let asked = Head {
                status: 429,
                retry_after: Some(Duration::from_secs(7)),
            };
            assert_eq!(send(&curl, &call), (Ok(asked), "{\"error\":1}".to_owned()));
            let moved = Head {
                status: 307,
                retry_after: None,
            };
            assert_eq!(send(&curl, &call), (Ok(moved), String::new()));
            assert_eq!(send(&curl, &call), (Err(Trouble::Offline), String::new()));
            let listener = server.join().expect("the server");
            listener.set_nonblocking(true).expect("a socket");
            assert!(listener.accept().is_err(), "nobody followed");
            // Nobody listens any more.
            drop(listener);
            assert_eq!(send(&curl, &call), (Err(Trouble::Offline), String::new()));
        }

        fn what_waits_is_stopped() {
            let (gone, went): (Sender<Instant>, _) = mpsc::channel();
            let cancel = CancelToken::new();
            let stop = cancel.clone();
            let (port, server) = serve(vec![Box::new(move |mut request| {
                request.say(STREAM);
                let stopped = Instant::now();
                stop.cancel();
                // The connection ends with the program. What it says of that is another thing.
                let _ = request.stream.read(&mut [0]);
                gone.send(stopped).expect("the test");
            })]);
            let call = Call::question(Service::ChatGpt, &key(), b"{}".to_vec(), true);
            let sent = of(Some(port)).send(&call, &mut |_| {}, &cancel);
            assert_eq!(sent, Err(Trouble::Stopped));
            let stopped = went.recv_timeout(PATIENCE).expect("the end of curl");
            assert!(stopped.elapsed() < Duration::from_secs(1));
            server.join().expect("the server");
        }
    }
}
