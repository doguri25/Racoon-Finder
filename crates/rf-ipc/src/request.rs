//! The format: one request on one line of JSON, and one reply on one line of text.
//!
//! - `{"v":1,"cmd":"open","target":<target>,"select":[<path>…],"source":<source>}`, where
//!   `<target>` is `{"path":"…"}`, `"home"`, `"this-pc"`, `"trash"` or `"last"`, and `<source>`
//!   is `"start"`, `"launcher"` or `"wine"`.
//! - `{"v":1,"cmd":"show"}`.
//! - The replies `OK`, `NO ending` and `NO <reason>`.
//!
//! Every line ends with `\n` and holds no other, and none is longer than [`MAX_LINE`] bytes,
//! the `\n` included. Paths travel as UTF-8 text: a path that is not Unicode is not sent
//! ([`EncodeError::NotUnicode`]). Paths go as they are given: the sender makes them absolute,
//! since the receiver runs in a folder of its own.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

/// The version of the format, the `v` of every request.
pub const FORMAT_VERSION: u64 = 1;

/// The longest line, request or reply, in bytes, its `\n` included: 64 KiB.
pub const MAX_LINE: usize = 64 * 1024;

/// The longest reason a [`Reply::Refused`] carries, in bytes; a longer one is cut.
const MAX_REASON: usize = 1024;

/// What one process of the app asks of another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Open a place in a window, as the app's setting for requests from outside says.
    Open(OpenRequest),
    /// Show the app's window, opening nothing.
    Show,
}

/// A request to open a place, and to select items there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub target: OpenTarget,
    /// Items to select once the place is open.
    pub select: Vec<PathBuf>,
    /// Who asks.
    pub source: Source,
}

/// The place an [`OpenRequest`] opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    /// A folder, or a file: the app then opens its folder and selects it.
    Path(PathBuf),
    /// The user's home folder.
    Home,
    /// The list of drives (Windows' "This PC").
    ThisPc,
    /// The trash.
    Trash,
    /// The folder the active pane opened last.
    Last,
}

/// Who sends an [`OpenRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A second start of the app, with a place on its command line.
    Start,
    /// The launcher the shell runs to open a folder.
    Launcher,
    /// The launcher, for the Win+E key.
    WinE,
}

/// What the app answers to a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The request was taken.
    Ok,
    /// The app is ending and takes no more requests.
    Ending,
    /// The request was not taken, for the reason given.
    Refused(String),
}

/// Why a request cannot be put on a line.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EncodeError {
    /// A path is not Unicode text, which the line cannot carry.
    #[error("the path {} is not Unicode", .0.display())]
    NotUnicode(PathBuf),
    /// The line would be longer than [`MAX_LINE`].
    #[error("the request is {0} bytes long, more than {MAX_LINE}")]
    TooLong(usize),
}

/// Why a line is not a request (or, for [`Reply::parse`], not a reply).
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    /// The line is longer than [`MAX_LINE`].
    #[error("the line is longer than {MAX_LINE} bytes")]
    TooLong,
    /// The line is not one JSON object of the format.
    #[error("the line is not a request: {0}")]
    Malformed(String),
    /// The format's version is not [`FORMAT_VERSION`]; `missing` when there is none.
    #[error("the format version {0} is not known")]
    Version(String),
    /// The command is neither `open` nor `show`.
    #[error("the command {0:?} is not known")]
    UnknownCommand(String),
    /// The line is not `OK`, `NO ending` or `NO <reason>`.
    #[error("the line is not a reply: {0:?}")]
    NotAReply(String),
}

/// The line of an open request, its fields in the order the format shows.
#[derive(Serialize)]
struct OpenLine<'a> {
    v: u64,
    cmd: &'static str,
    target: TargetLine<'a>,
    select: Vec<&'a str>,
    source: &'static str,
}

#[derive(Serialize)]
#[serde(untagged)]
enum TargetLine<'a> {
    Place(&'static str),
    Path { path: &'a str },
}

#[derive(Serialize)]
struct ShowLine {
    v: u64,
    cmd: &'static str,
}

const HOME: &str = "home";
const THIS_PC: &str = "this-pc";
const TRASH: &str = "trash";
const LAST: &str = "last";
const START: &str = "start";
const LAUNCHER: &str = "launcher";
const WINE: &str = "wine";
const OK: &str = "OK";
const NO: &str = "NO ";
const ENDING: &str = "ending";

/// `request` as one line of JSON, ending with `\n`.
pub fn encode(request: &Request) -> Result<String, EncodeError> {
    let json = match request {
        Request::Show => serde_json::to_string(&ShowLine {
            v: FORMAT_VERSION,
            cmd: "show",
        }),
        Request::Open(open) => {
            let target = match &open.target {
                OpenTarget::Path(path) => TargetLine::Path { path: text(path)? },
                OpenTarget::Home => TargetLine::Place(HOME),
                OpenTarget::ThisPc => TargetLine::Place(THIS_PC),
                OpenTarget::Trash => TargetLine::Place(TRASH),
                OpenTarget::Last => TargetLine::Place(LAST),
            };
            let select = open
                .select
                .iter()
                .map(|path| text(path))
                .collect::<Result<Vec<_>, _>>()?;
            serde_json::to_string(&OpenLine {
                v: FORMAT_VERSION,
                cmd: "open",
                target,
                select,
                source: match open.source {
                    Source::Start => START,
                    Source::Launcher => LAUNCHER,
                    Source::WinE => WINE,
                },
            })
        }
    };
    // The lines above hold only strings and numbers, which always serialize.
    let mut line = json.unwrap_or_default();
    line.push('\n');
    if line.len() > MAX_LINE {
        return Err(EncodeError::TooLong(line.len()));
    }
    Ok(line)
}

fn text(path: &Path) -> Result<&str, EncodeError> {
    path.to_str()
        .ok_or_else(|| EncodeError::NotUnicode(path.to_path_buf()))
}

/// The request on `line`, which may end with its `\n`.
pub fn decode(line: &str) -> Result<Request, DecodeError> {
    let body = line.strip_suffix('\n').unwrap_or(line);
    if body.len() >= MAX_LINE {
        return Err(DecodeError::TooLong);
    }
    if body.contains('\n') {
        return Err(malformed("more than one line"));
    }
    let value: Value = serde_json::from_str(body).map_err(|e| malformed(e.to_string()))?;
    let Value::Object(fields) = value else {
        return Err(malformed("not an object"));
    };
    match fields.get("v") {
        Some(v) if v.as_u64() == Some(FORMAT_VERSION) => {}
        Some(v) => return Err(DecodeError::Version(v.to_string())),
        None => return Err(DecodeError::Version("missing".to_owned())),
    }
    let cmd = fields
        .get("cmd")
        .ok_or_else(|| malformed("no cmd"))?
        .as_str()
        .ok_or_else(|| malformed("cmd is not a string"))?;
    match cmd {
        "show" => Ok(Request::Show),
        "open" => {
            let target = match fields.get("target") {
                Some(Value::String(place)) => match place.as_str() {
                    HOME => OpenTarget::Home,
                    THIS_PC => OpenTarget::ThisPc,
                    TRASH => OpenTarget::Trash,
                    LAST => OpenTarget::Last,
                    other => return Err(malformed(format!("unknown target {other:?}"))),
                },
                Some(Value::Object(target)) => match target.get("path") {
                    Some(Value::String(path)) => OpenTarget::Path(PathBuf::from(path)),
                    _ => return Err(malformed("the target has no path")),
                },
                Some(_) => return Err(malformed("the target is neither a place nor a path")),
                None => return Err(malformed("no target")),
            };
            let select = match fields.get("select") {
                None => Vec::new(),
                Some(Value::Array(paths)) => paths
                    .iter()
                    .map(|path| path.as_str().map(PathBuf::from))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| malformed("select holds something other than paths"))?,
                Some(_) => return Err(malformed("select is not a list")),
            };
            let source = match fields.get("source").and_then(Value::as_str) {
                Some(START) => Source::Start,
                Some(LAUNCHER) => Source::Launcher,
                Some(WINE) => Source::WinE,
                Some(other) => return Err(malformed(format!("unknown source {other:?}"))),
                None => return Err(malformed("no source")),
            };
            Ok(Request::Open(OpenRequest {
                target,
                select,
                source,
            }))
        }
        other => Err(DecodeError::UnknownCommand(other.to_owned())),
    }
}

fn malformed(why: impl Into<String>) -> DecodeError {
    DecodeError::Malformed(why.into())
}

impl Reply {
    /// The reply as its line, ending with `\n`. A reason's line breaks become spaces, and a
    /// reason longer than 1 KiB is cut.
    pub fn line(&self) -> String {
        match self {
            Reply::Ok => format!("{OK}\n"),
            Reply::Ending => format!("{NO}{ENDING}\n"),
            Reply::Refused(reason) => {
                let mut end = reason.len().min(MAX_REASON);
                while !reason.is_char_boundary(end) {
                    end -= 1;
                }
                let reason = reason[..end].replace(['\n', '\r'], " ");
                format!("{NO}{reason}\n")
            }
        }
    }

    /// The reply on `line`, which may end with its `\n`. `NO ending` is [`Reply::Ending`], so a
    /// [`Reply::Refused`] whose reason is `ending` comes back as that.
    pub fn parse(line: &str) -> Result<Reply, DecodeError> {
        let body = line.strip_suffix('\n').unwrap_or(line);
        if body.len() >= MAX_LINE {
            return Err(DecodeError::TooLong);
        }
        if body == OK {
            return Ok(Reply::Ok);
        }
        match body.strip_prefix(NO) {
            Some(ENDING) => Ok(Reply::Ending),
            Some(reason) if !reason.contains('\n') => Ok(Reply::Refused(reason.to_owned())),
            _ => Err(DecodeError::NotAReply(body.chars().take(80).collect())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(target: OpenTarget, select: &[&str], source: Source) -> Request {
        Request::Open(OpenRequest {
            target,
            select: select.iter().map(PathBuf::from).collect(),
            source,
        })
    }

    #[test]
    fn an_open_request_goes_over_one_line_and_back() {
        for request in every_request() {
            let line = encode(&request).unwrap();
            assert!(line.ends_with('\n'), "{line:?}");
            assert_eq!(line.matches('\n').count(), 1, "{line:?}");
            assert!(!line.contains('\r'), "{line:?}");
            assert_eq!(decode(&line).unwrap(), request, "{line}");
            assert_eq!(decode(line.trim_end_matches('\n')).unwrap(), request);
        }
        the_names_are_the_format_s();
        lines_that_are_not_requests_are_refused();
        the_longest_line_is_64_kib();
    }

    /// Every target and source, with paths in Korean and with spaces, quotes, backslashes and a
    /// line break, as targets and in `select`.
    fn every_request() -> Vec<Request> {
        let odd = [
            "/home/사용자/새 폴더",
            r"C:\Program Files\x",
            r#"D:\"quoted"\a b"#,
            "two\nlines\tand\u{7f}\u{2028}",
            r"\\server\share",
        ];
        let targets = [
            OpenTarget::Home,
            OpenTarget::ThisPc,
            OpenTarget::Trash,
            OpenTarget::Last,
        ]
        .into_iter()
        .chain(odd.iter().map(|p| OpenTarget::Path(PathBuf::from(p))));
        let mut requests = vec![Request::Show];
        for (i, target) in targets.enumerate() {
            for (j, source) in [Source::Start, Source::Launcher, Source::WinE]
                .into_iter()
                .enumerate()
            {
                let select = &odd[..(i + j) % (odd.len() + 1)];
                requests.push(open(target.clone(), select, source));
            }
        }
        requests
    }

    /// The field names and values are the format's.
    fn the_names_are_the_format_s() {
        assert_eq!(
            encode(&Request::Show).unwrap(),
            "{\"v\":1,\"cmd\":\"show\"}\n"
        );
        assert_eq!(
            encode(&open(OpenTarget::ThisPc, &[], Source::WinE)).unwrap(),
            "{\"v\":1,\"cmd\":\"open\",\"target\":\"this-pc\",\"select\":[],\"source\":\"wine\"}\n"
        );
        assert_eq!(
            encode(&open(
                OpenTarget::Path(PathBuf::from(r#"C:\a "b""#)),
                &["/x"],
                Source::Launcher
            ))
            .unwrap(),
            "{\"v\":1,\"cmd\":\"open\",\"target\":{\"path\":\"C:\\\\a \\\"b\\\"\"},\
             \"select\":[\"/x\"],\"source\":\"launcher\"}\n"
        );
        for (place, target) in [
            ("home", OpenTarget::Home),
            ("trash", OpenTarget::Trash),
            ("last", OpenTarget::Last),
        ] {
            let line = format!(r#"{{"v":1,"cmd":"open","target":"{place}","source":"start"}}"#);
            assert_eq!(decode(&line).unwrap(), open(target, &[], Source::Start));
        }
    }

    fn lines_that_are_not_requests_are_refused() {
        let malformed = |line: &str| matches!(decode(line), Err(DecodeError::Malformed(_)));
        assert_eq!(
            decode(r#"{"v":2,"cmd":"show"}"#),
            Err(DecodeError::Version("2".to_owned()))
        );
        assert_eq!(
            decode(r#"{"v":"1","cmd":"show"}"#),
            Err(DecodeError::Version("\"1\"".to_owned()))
        );
        assert_eq!(
            decode(r#"{"cmd":"show"}"#),
            Err(DecodeError::Version("missing".to_owned()))
        );
        assert_eq!(
            decode(r#"{"v":1,"cmd":"quit"}"#),
            Err(DecodeError::UnknownCommand("quit".to_owned()))
        );
        for line in [
            "",
            "{",
            "not json",
            "[1]",
            r#"{"v":1}"#,
            r#"{"v":1,"cmd":"show"} {"v":1,"cmd":"show"}"#,
            "{\"v\":1,\n\"cmd\":\"show\"}",
            r#"{"v":1,"cmd":"open","source":"start"}"#,
            r#"{"v":1,"cmd":"open","target":"desktop","source":"start"}"#,
            r#"{"v":1,"cmd":"open","target":{"dir":"/"},"source":"start"}"#,
            r#"{"v":1,"cmd":"open","target":7,"source":"start"}"#,
            r#"{"v":1,"cmd":"open","target":"home"}"#,
            r#"{"v":1,"cmd":"open","target":"home","source":"shell"}"#,
            r#"{"v":1,"cmd":"open","target":"home","select":"/a","source":"start"}"#,
            r#"{"v":1,"cmd":"open","target":"home","select":[1],"source":"start"}"#,
        ] {
            assert!(malformed(line), "{line:?}: {:?}", decode(line));
        }
    }

    /// 64 KiB, the `\n` included, and not a byte more.
    fn the_longest_line_is_64_kib() {
        let longest = |extra: usize| {
            let filler = MAX_LINE
                - encode(&open(OpenTarget::Home, &[""], Source::Start))
                    .unwrap()
                    .len();
            open(
                OpenTarget::Home,
                &["a".repeat(filler + extra).as_str()],
                Source::Start,
            )
        };
        let line = encode(&longest(0)).unwrap();
        assert_eq!(line.len(), MAX_LINE);
        assert_eq!(decode(&line).unwrap(), longest(0));
        assert_eq!(encode(&longest(1)), Err(EncodeError::TooLong(MAX_LINE + 1)));
        let over = line.replacen("[\"a", "[\"aa", 1);
        assert_eq!(over.len(), MAX_LINE + 1);
        assert_eq!(decode(&over), Err(DecodeError::TooLong));
        assert_eq!(decode(&over[..over.len() - 1]), Err(DecodeError::TooLong));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_unicode_is_not_sent() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let odd = PathBuf::from(OsStr::from_bytes(b"/tmp/\xff"));
        let error = Err(EncodeError::NotUnicode(odd.clone()));
        assert_eq!(
            encode(&open(OpenTarget::Path(odd.clone()), &[], Source::Start)),
            error
        );
        let mut request = OpenRequest {
            target: OpenTarget::Home,
            select: vec![PathBuf::from("/tmp/a"), odd],
            source: Source::Launcher,
        };
        assert_eq!(encode(&Request::Open(request.clone())), error);
        request.select.pop();
        assert!(encode(&Request::Open(request)).is_ok());
    }

    #[test]
    fn a_reply_goes_over_one_line_and_back() {
        assert_eq!(Reply::Ok.line(), "OK\n");
        assert_eq!(Reply::Ending.line(), "NO ending\n");
        assert_eq!(
            Reply::Refused("busy now".to_owned()).line(),
            "NO busy now\n"
        );
        for reply in [
            Reply::Ok,
            Reply::Ending,
            Reply::Refused("busy now".to_owned()),
            Reply::Refused(String::new()),
            Reply::Refused("열 수 없음".to_owned()),
        ] {
            assert_eq!(Reply::parse(&reply.line()), Ok(reply.clone()));
            assert_eq!(Reply::parse(reply.line().trim_end_matches('\n')), Ok(reply));
        }
        // A reason stays on its line and within its length.
        let line = Reply::Refused(format!("a\nb\r{}", "가".repeat(1000))).line();
        assert!(line.starts_with("NO a b "), "{line}");
        assert_eq!(line.matches('\n').count(), 1);
        assert!(line.len() <= MAX_REASON + 4, "{}", line.len());
        for line in ["", "OK!", "ok", "NO", "YES", "OK\nOK"] {
            assert!(
                matches!(Reply::parse(line), Err(DecodeError::NotAReply(_))),
                "{line:?}"
            );
        }
    }
}
