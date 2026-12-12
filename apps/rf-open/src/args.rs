//! What the shell passes the launcher, and what the launcher makes of it ([`plan`], [`options`]).
//!
//! The command line is `rf-open [--wine] [--place this-pc|trash] [--escape shift|ctrl|alt|none]
//! [--wait-ms N] [<path>]`, as the registration writes it: `"<launcher>" --escape <k> --wait-ms
//! <n> "%1"` for folders and drives, `… --place this-pc` and `… --place trash` for the desktop's
//! This PC and Recycle Bin, `"<launcher>" --escape <k> --wine` for Win+E. An argument that starts
//! with `-` is an option; any other is a path.
//!
//! Three more options are for tests only, and nothing registers them:
//! - `--pipe <name>` sends to [`rf_ipc::Endpoint::named`]`(name)`, never to the app's endpoint;
//! - `--app <path>` is the app to start, in place of the one beside the launcher;
//! - `--fallback-to <file>` writes the fallback's decision to `file` (one line: `explorer`, or
//!   `explorer <path>`) instead of opening the system's file manager, so that no test opens one.
//!
//! With `--pipe` and no `--fallback-to`, the launcher refuses a real fallback: it opens nothing
//! and ends with an error, so that a test that forgets `--fallback-to` still opens no file manager.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rf_ipc::{OpenRequest, OpenTarget, Source};

/// The shell's name for This PC, which it may pass for a path.
pub(crate) const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

/// The shell's name for the Recycle Bin, which it may pass for a path.
pub(crate) const TRASH: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

/// The start of every other virtual folder's name (Control Panel, Network, …).
const VIRTUAL: &str = "::{";

/// The start of the shell's folder names (`shell:Downloads`, `shell:RecycleBinFolder`, …).
const SHELL: &str = "shell:";

/// How long the launcher waits for the app when the command line does not say: 3 s (PRD WINX-03).
pub(crate) const DEFAULT_WAIT: Duration = Duration::from_millis(3000);

/// What the launcher does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Hand the request to the app, or start the app with it.
    Send(OpenRequest),
    /// Open the system's file manager, at this place when there is one.
    Explorer(Option<OsString>),
}

/// The key that, held down while a folder opens, opens it in File Explorer this once (PRD
/// WINX-08).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EscapeKey {
    Shift,
    Ctrl,
    Alt,
    /// No key: the launcher never escapes.
    None,
}

/// How the launcher goes about its work: the parts of the command line that are not the place.
/// Read from every command line, one that [`plan`] sends to File Explorer too.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) escape: EscapeKey,
    /// How long the launcher waits for the app in all.
    pub(crate) wait: Duration,
    /// `--pipe`: the test endpoint's name.
    pub(crate) pipe: Option<String>,
    /// `--app`: the app to start.
    pub(crate) app: Option<PathBuf>,
    /// `--fallback-to`: the file the fallback's decision goes to.
    pub(crate) fallback_to: Option<PathBuf>,
}

/// The command line, read once.
#[derive(Debug, Default)]
struct Line {
    wine: bool,
    place: Option<OpenTarget>,
    escape: Option<EscapeKey>,
    wait: Option<Duration>,
    pipe: Option<String>,
    app: Option<PathBuf>,
    fallback_to: Option<PathBuf>,
    paths: Vec<OsString>,
    /// An option the launcher does not know, or one whose value is missing or not one of its.
    bad: bool,
}

/// What the command line asks for, before the escape key has its say.
enum Asked {
    /// A place the app opens.
    Open(OpenRequest),
    /// Something only the system's file manager opens, or nothing the launcher can read.
    Shell(Option<OsString>),
}

/// What the launcher does with the command line `raw` (without the program's own name).
///
/// - A folder is sent as it is. A file (`is_file`, the one look at the disk: it is never asked
///   of a virtual place) is sent as its folder, with the file to select.
/// - This PC's and the Recycle Bin's names, and `--place this-pc|trash`, send those places.
///   `--wine` sends the home folder for Win+E, which the app opens where its setting says.
/// - Any other virtual folder (`::{…}`, `shell:…`), an empty path, no place at all, an option the
///   launcher does not know, a bad value or more than one place go to File Explorer, at the last
///   path given.
/// - So does everything when the escape key is down (`escape_down`), or when the launcher runs
///   as the fallback of another launcher (`fallback_env`, `RF_OPEN_FALLBACK` is set): File
///   Explorer then opens what the app would have.
pub(crate) fn plan(
    raw: &[OsString],
    escape_down: bool,
    fallback_env: bool,
    is_file: impl Fn(&Path) -> bool,
) -> Plan {
    let line = read(raw);
    let asked = match (line.bad, line.wine, line.place, line.paths.as_slice()) {
        (false, true, None, []) => Asked::Open(request(OpenTarget::Home, Source::WinE)),
        (false, false, Some(place), []) => Asked::Open(request(place, Source::Launcher)),
        (false, false, None, [path]) => asked_for(shell_path(path), is_file),
        (.., paths) => Asked::Shell(
            paths
                .last()
                .map(|path| shell_path(path))
                .filter(|path| !path.is_empty()),
        ),
    };
    match asked {
        Asked::Shell(place) => Plan::Explorer(place),
        Asked::Open(request) if escape_down || fallback_env => {
            Plan::Explorer(explorer_place(&request))
        }
        Asked::Open(request) => Plan::Send(request),
    }
}

/// The options of the command line `raw`: the escape key (Shift unless it says), the wait (3 s
/// unless it says) and the test options. An option whose value is bad is as if it were not given.
pub(crate) fn options(raw: &[OsString]) -> Options {
    let line = read(raw);
    Options {
        escape: line.escape.unwrap_or(EscapeKey::Shift),
        wait: line.wait.unwrap_or(DEFAULT_WAIT),
        pipe: line.pipe,
        app: line.app,
        fallback_to: line.fallback_to,
    }
}

/// Where File Explorer goes in place of the app: the folder, or This PC or the Recycle Bin by
/// their shell names; its own start for the home folder (Win+E).
pub(crate) fn explorer_place(request: &OpenRequest) -> Option<OsString> {
    match &request.target {
        OpenTarget::Path(path) => Some(path.clone().into_os_string()),
        OpenTarget::ThisPc => Some(THIS_PC.into()),
        OpenTarget::Trash => Some(TRASH.into()),
        OpenTarget::Home | OpenTarget::Last => None,
    }
}

fn request(target: OpenTarget, source: Source) -> OpenRequest {
    OpenRequest {
        target,
        select: Vec::new(),
        source,
    }
}

fn read(raw: &[OsString]) -> Line {
    let mut line = Line::default();
    let mut rest = raw.iter();
    while let Some(arg) = rest.next() {
        if !arg.as_encoded_bytes().starts_with(b"-") {
            line.paths.push(arg.clone());
            continue;
        }
        let mut value = || rest.next().and_then(|value| value.to_str());
        let known = match arg.to_str().unwrap_or_default() {
            "--wine" => {
                line.wine = true;
                true
            }
            "--place" => {
                let place = value().and_then(|place| match place {
                    "this-pc" => Some(OpenTarget::ThisPc),
                    "trash" => Some(OpenTarget::Trash),
                    _ => None,
                });
                // A second place is one too many.
                line.place.is_none() && set(&mut line.place, place)
            }
            "--escape" => set(
                &mut line.escape,
                value().and_then(|key| match key {
                    "shift" => Some(EscapeKey::Shift),
                    "ctrl" => Some(EscapeKey::Ctrl),
                    "alt" => Some(EscapeKey::Alt),
                    "none" => Some(EscapeKey::None),
                    _ => None,
                }),
            ),
            "--wait-ms" => set(
                &mut line.wait,
                value()
                    .and_then(|ms| ms.parse::<u32>().ok())
                    .map(|ms| Duration::from_millis(ms.into())),
            ),
            "--pipe" => set(&mut line.pipe, value().map(str::to_owned)),
            "--app" => set(&mut line.app, value().map(PathBuf::from)),
            "--fallback-to" => set(&mut line.fallback_to, value().map(PathBuf::from)),
            _ => false,
        };
        line.bad |= !known;
    }
    line
}

/// Puts `value` in `slot`; false when there is none.
fn set<T>(slot: &mut Option<T>, value: Option<T>) -> bool {
    let known = value.is_some();
    if known {
        *slot = value;
    }
    known
}

/// Whether `place` is a name of the shell's (`::{…}`, `shell:…` in any case), not a path: This
/// PC, the Recycle Bin and every other virtual folder.
pub(crate) fn is_virtual(place: &OsStr) -> bool {
    place.to_str().is_some_and(|text| {
        text.starts_with(VIRTUAL)
            || text
                .get(..SHELL.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(SHELL))
    })
}

/// What the path `path` asks for. `is_file` is asked only of a path the app opens, and of one
/// with a folder above it.
fn asked_for(path: OsString, is_file: impl Fn(&Path) -> bool) -> Asked {
    if path.is_empty() {
        return Asked::Shell(None);
    }
    if let Some(text) = path.to_str() {
        if text.eq_ignore_ascii_case(THIS_PC) {
            return Asked::Open(request(OpenTarget::ThisPc, Source::Launcher));
        }
        if text.eq_ignore_ascii_case(TRASH) {
            return Asked::Open(request(OpenTarget::Trash, Source::Launcher));
        }
    }
    if is_virtual(&path) {
        return Asked::Shell(Some(path));
    }
    let path = PathBuf::from(path);
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .map(Path::to_path_buf);
    match folder {
        Some(folder) if is_file(&path) => Asked::Open(OpenRequest {
            target: OpenTarget::Path(folder),
            select: vec![path],
            source: Source::Launcher,
        }),
        _ => Asked::Open(request(OpenTarget::Path(path), Source::Launcher)),
    }
}

/// The path the shell meant by `arg` (RF1). Windows reads a command line by rules in which a
/// backslash before a quote escapes it: the registered `"%1"` of the drive `C:\` comes as
/// `"C:\"`, which reads as `C:"`, and that of `C:\Program Files\` reads as `C:\Program Files"`.
/// A Windows path holds no `"`, so a last `"` in a path that starts with a drive (`C:`) or a
/// server (`\\`) was its last `\`. Elsewhere a `"` is a name's own, and stays.
fn shell_path(arg: &OsStr) -> OsString {
    let Some(text) = arg.to_str() else {
        return arg.to_owned();
    };
    let bytes = text.as_bytes();
    let windows = matches!(bytes, [drive, b':', ..] if drive.is_ascii_alphabetic())
        || bytes.starts_with(br"\\");
    match text.strip_suffix('"') {
        Some(rest) if windows => format!("{rest}\\").into(),
        _ => arg.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn line(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn folder(path: impl Into<PathBuf>) -> Plan {
        Plan::Send(OpenRequest {
            target: OpenTarget::Path(path.into()),
            select: Vec::new(),
            source: Source::Launcher,
        })
    }

    fn place(target: OpenTarget, source: Source) -> Plan {
        Plan::Send(OpenRequest {
            target,
            select: Vec::new(),
            source,
        })
    }

    fn explorer(place: Option<&str>) -> Plan {
        Plan::Explorer(place.map(OsString::from))
    }

    /// The plan for `args` with the keys up and no fallback before, where nothing is a file.
    fn read(args: &[&str]) -> Plan {
        plan(&line(args), false, false, |_| false)
    }

    /// The registered command line around the path the shell passes, as Windows reads it.
    fn registered(path: &str) -> Vec<&str> {
        vec!["--escape", "shift", "--wait-ms", "3000", path]
    }

    #[test]
    fn the_launcher_reads_what_the_shell_passes() {
        folders_come_as_the_shell_meant_them();
        a_file_opens_its_folder_and_is_selected();
        this_pc_the_trash_and_win_e_are_places_of_the_app();
        what_only_file_explorer_opens_goes_there();
        the_escape_key_and_an_earlier_fallback_go_to_file_explorer();
        the_disk_is_looked_at_once_and_only_for_a_path();
        the_options_are_read_from_any_line();
    }

    /// RF1: a quote escaped by the path's last backslash, UNC paths, Korean and spaces.
    fn folders_come_as_the_shell_meant_them() {
        // `"C:\"` is read as `C:"`, and `"C:\Program Files\"` as `C:\Program Files"`.
        assert_eq!(read(&registered(r#"C:""#)), folder(r"C:\"));
        assert_eq!(read(&registered(r#"d:""#)), folder(r"d:\"));
        assert_eq!(
            read(&registered(r#"C:\Program Files""#)),
            folder(r"C:\Program Files\")
        );
        assert_eq!(read(&registered(r"C:\Windows")), folder(r"C:\Windows"));
        assert_eq!(
            read(&registered(r"\\server\share")),
            folder(r"\\server\share")
        );
        assert_eq!(
            read(&registered(r#"\\server\share""#)),
            folder(r"\\server\share\")
        );
        assert_eq!(
            read(&registered(r"\\server\share\새 폴더")),
            folder(r"\\server\share\새 폴더")
        );
        assert_eq!(
            read(&registered(r"D:\사진 모음\2024 여름 휴가")),
            folder(r"D:\사진 모음\2024 여름 휴가")
        );
        assert_eq!(
            read(&["/home/사용자/새 폴더"]),
            folder("/home/사용자/새 폴더")
        );
        // A quote is the shell's slip only at the end of a Windows path: elsewhere it is a name's.
        assert_eq!(read(&[r#"/tmp/a""#]), folder(r#"/tmp/a""#));
        // The options may come in any order around the path.
        assert_eq!(
            read(&[r"D:\a b", "--wait-ms", "10", "--escape", "none"]),
            folder(r"D:\a b")
        );
    }

    fn a_file_opens_its_folder_and_is_selected() {
        let dir = PathBuf::from("drive").join("새 폴더 a");
        let file = dir.join("보고서 한글.txt");
        let raw = [file.clone().into_os_string()];
        assert_eq!(
            plan(&raw, false, false, |path| path == file),
            Plan::Send(OpenRequest {
                target: OpenTarget::Path(dir.clone()),
                select: vec![file.clone()],
                source: Source::Launcher,
            })
        );
        // A file with no folder in its path is sent as it is.
        assert_eq!(
            plan(&line(&["loose.txt"]), false, false, |_| true),
            folder("loose.txt")
        );
        // Escaped, File Explorer opens the file's folder.
        assert_eq!(
            plan(&raw, true, false, |path| path == file),
            Plan::Explorer(Some(dir.into_os_string()))
        );
    }

    fn this_pc_the_trash_and_win_e_are_places_of_the_app() {
        assert_eq!(
            read(&registered(THIS_PC)),
            place(OpenTarget::ThisPc, Source::Launcher)
        );
        assert_eq!(
            read(&["::{20d04fe0-3aea-1069-a2d8-08002b30309d}"]),
            place(OpenTarget::ThisPc, Source::Launcher)
        );
        assert_eq!(
            read(&registered(TRASH)),
            place(OpenTarget::Trash, Source::Launcher)
        );
        assert_eq!(
            read(&["--escape", "shift", "--place", "this-pc"]),
            place(OpenTarget::ThisPc, Source::Launcher)
        );
        assert_eq!(
            read(&["--escape", "ctrl", "--place", "trash"]),
            place(OpenTarget::Trash, Source::Launcher)
        );
        assert_eq!(read(&["--wine"]), place(OpenTarget::Home, Source::WinE));
        // The registered Win+E line, and its options in either order.
        for args in [
            ["--escape", "none", "--wine"],
            ["--wine", "--escape", "none"],
        ] {
            assert_eq!(read(&args), place(OpenTarget::Home, Source::WinE));
            assert_eq!(options(&line(&args)).escape, EscapeKey::None);
        }
        assert_eq!(
            read(&["--escape", "alt", "--wait-ms", "500", "--wine"]),
            place(OpenTarget::Home, Source::WinE)
        );
    }

    fn what_only_file_explorer_opens_goes_there() {
        // Control Panel and the other virtual folders, and the shell's folder names.
        for virtual_place in [
            "::{26EE0668-A00A-44D7-9371-BEB064C98683}",
            "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}",
            "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\::{21EC2020-3AEA-1069-A2DD-08002B30309D}",
            "shell:Downloads",
            "Shell:RecycleBinFolder",
            "SHELL:::{26EE0668-A00A-44D7-9371-BEB064C98683}",
        ] {
            assert_eq!(
                read(&registered(virtual_place)),
                explorer(Some(virtual_place)),
                "{virtual_place}"
            );
        }
        // Nothing to open.
        assert_eq!(read(&[]), explorer(None));
        assert_eq!(read(&[""]), explorer(None));
        assert_eq!(read(&registered("")), explorer(None));
        assert_eq!(read(&["--escape", "none"]), explorer(None));
        // An option the launcher does not know, a bad or missing value, more than one place:
        // File Explorer, at the last path given (the shell's `"%1"` comes last).
        for (args, at) in [
            (&["--bogus", r"C:\a"][..], Some(r"C:\a")),
            (&["-x", r"C:\a"], Some(r"C:\a")),
            (&["--bogus", "value", r#"C:""#], Some(r"C:\")),
            (&["--place", "desktop"], None),
            (&["--place"], None),
            (&["--escape", "win", r"C:\a"], Some(r"C:\a")),
            (&["--wait-ms", "soon", r"C:\a"], Some(r"C:\a")),
            (&["--wait-ms", "-1", r"C:\a"], Some(r"C:\a")),
            (&[r"C:\a", "--wait-ms"], Some(r"C:\a")),
            (&[r"C:\a", r"D:\b"], Some(r"D:\b")),
            (&["--wine", r"C:\a"], Some(r"C:\a")),
            (&["--wine", "--place", "trash"], None),
            (&["--place", "trash", r"C:\a"], Some(r"C:\a")),
            (&["--place", "trash", "--place", "this-pc"], None),
            (&["--wine", "--escape"], None),
        ] {
            assert_eq!(read(args), explorer(at), "{args:?}");
        }
    }

    fn the_escape_key_and_an_earlier_fallback_go_to_file_explorer() {
        for (escape_down, fallback_env) in [(true, false), (false, true), (true, true)] {
            let escaped = |args: &[&str]| plan(&line(args), escape_down, fallback_env, |_| false);
            assert_eq!(escaped(&registered(r#"C:""#)), explorer(Some(r"C:\")));
            assert_eq!(
                escaped(&registered(r"D:\새 폴더")),
                explorer(Some(r"D:\새 폴더"))
            );
            assert_eq!(escaped(&registered(THIS_PC)), explorer(Some(THIS_PC)));
            assert_eq!(escaped(&["--place", "this-pc"]), explorer(Some(THIS_PC)));
            assert_eq!(escaped(&["--place", "trash"]), explorer(Some(TRASH)));
            assert_eq!(escaped(&["--wine"]), explorer(None));
            assert_eq!(
                escaped(&["shell:Downloads"]),
                explorer(Some("shell:Downloads"))
            );
            assert_eq!(escaped(&[]), explorer(None));
        }
    }

    /// One look at the disk for a path, none for a virtual place or a line File Explorer takes.
    fn the_disk_is_looked_at_once_and_only_for_a_path() {
        let looks = Cell::new(0);
        let count = |args: &[&str]| {
            looks.set(0);
            plan(&line(args), false, false, |_| {
                looks.set(looks.get() + 1);
                false
            });
            looks.get()
        };
        let native = PathBuf::from("d").join("a").into_os_string();
        assert_eq!(count(&registered(native.to_str().unwrap())), 1);
        assert_eq!(count(&["/home/a/b"]), 1);
        // A drive's root has no folder above it: nothing to select it in.
        for args in [
            &registered(THIS_PC)[..],
            &registered(TRASH),
            &registered("shell:Downloads"),
            &registered("::{26EE0668-A00A-44D7-9371-BEB064C98683}"),
            &registered(""),
            &registered(r#"C:""#),
            &["--wine"],
            &["--place", "trash"],
            &["--bogus", r"D:\a"],
            &[],
        ] {
            assert_eq!(count(args), 0, "{args:?}");
        }
    }

    fn the_options_are_read_from_any_line() {
        assert_eq!(
            options(&line(&registered(r"C:\a"))),
            Options {
                escape: EscapeKey::Shift,
                wait: Duration::from_millis(3000),
                pipe: None,
                app: None,
                fallback_to: None,
            }
        );
        assert_eq!(
            options(&[]),
            Options {
                escape: EscapeKey::Shift,
                wait: DEFAULT_WAIT,
                pipe: None,
                app: None,
                fallback_to: None,
            }
        );
        for (name, key) in [
            ("shift", EscapeKey::Shift),
            ("ctrl", EscapeKey::Ctrl),
            ("alt", EscapeKey::Alt),
            ("none", EscapeKey::None),
        ] {
            assert_eq!(options(&line(&["--escape", name])).escape, key);
        }
        let all = options(&line(&[
            "--wait-ms",
            "250",
            "--escape",
            "none",
            "--pipe",
            "rfo-1-2",
            "--app",
            "/nowhere/app",
            "--fallback-to",
            "/tmp/decision.txt",
            "--bogus",
            r"C:\a",
        ]));
        assert_eq!(
            all,
            Options {
                escape: EscapeKey::None,
                wait: Duration::from_millis(250),
                pipe: Some("rfo-1-2".to_owned()),
                app: Some(PathBuf::from("/nowhere/app")),
                fallback_to: Some(PathBuf::from("/tmp/decision.txt")),
            }
        );
        // A bad value leaves the option as it would be without it.
        assert_eq!(options(&line(&["--wait-ms", "soon"])).wait, DEFAULT_WAIT);
        assert_eq!(options(&line(&["--wait-ms", "0"])).wait, Duration::ZERO);
        assert_eq!(
            options(&line(&["--escape", "win"])).escape,
            EscapeKey::Shift
        );
    }

    /// A path that is not Unicode is the app's to refuse (the launcher then falls back): the plan
    /// sends it as it is.
    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_unicode_is_sent_as_it_is() {
        use std::os::unix::ffi::OsStrExt;

        let odd = OsStr::from_bytes(b"/tmp/\xff\"").to_owned();
        let raw = std::slice::from_ref(&odd);
        assert_eq!(plan(raw, false, false, |_| false), folder(odd.clone()));
        assert_eq!(
            plan(raw, true, false, |_| false),
            Plan::Explorer(Some(odd.clone()))
        );
    }
}
