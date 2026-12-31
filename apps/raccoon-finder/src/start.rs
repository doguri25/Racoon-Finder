//! The app's command line (WINX-05): `[--select <path>]… [--place home|this-pc|trash|last]
//! [<path>]`, `--wine` or `--resident`, after the program's name, once `--cleanup` and `--cleanup-plan` are ruled out
//! ([`crate::cleanup`]).
//!
//! - `<path>` is a folder to open, or a file, whose folder opens with the file selected. With
//!   several (items dropped on the program, or sent to it with Send To), the first opens and
//!   the rest are left, as in 0.6.0.
//! - `--place` opens a place instead: home, 내 PC, 휴지통, or the folder the active pane shows.
//! - `--select` (any number of times) selects those items in the folder that opens; alone, it
//!   opens the folder of the first one.
//! - `--` ends the options: what follows is a path, even if it starts with `-`.
//! - `--wine`, alone: the Win+E key's request, which the launcher starts the app with when it
//!   does not run. It opens what 보기 ▸ 설정's `win_e_opens` says, as the same request handed
//!   to an app that runs does.
//! - `--resident`, alone: the start at sign-in (WINX-04), which the system's `Run` key asks for.
//!   The app waits behind its tray icon without a window while 보기 ▸ 설정 ▸ 로그인할 때 시작하고
//!   트레이에 남기 is on, starts as ever while it is off, and shows nothing of an app that runs.
//!
//! A relative path is made whole against the folder the app was started in, before it is
//! handed to an app that runs in another one. An argument the app does not know, a path beside
//! `--place`, or `--wine` or `--resident` beside anything else is a [`Usage`] error.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use rf_core::Os;
use rf_ui::{OpenTarget, StartRequest};

/// The start at sign-in.
const RESIDENT: &str = rf_ui::resident::ARGUMENT;

/// The arguments are not the app's command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage;

/// Reads the arguments after the program's name, `args`, on `os`: what the app is asked to open
/// ([`StartRequest`]). Relative paths are made whole against `current_dir` (left as they are
/// without one). On Windows a path that ends in `"` ends in `\`: the system reads `"C:\"` as
/// `C:"`, the `\"` being a quote. On macOS the `-psn_…` a start from the Finder may add is not
/// the user's, and is left out.
pub fn parse(args: &[OsString], current_dir: Option<&Path>, os: Os) -> Result<StartRequest, Usage> {
    if let [argument] = args
        && argument == RESIDENT
    {
        return Ok(StartRequest {
            resident: true,
            ..StartRequest::default()
        });
    }
    let mut target = None;
    let mut place = None;
    let mut select = Vec::new();
    let mut win_e = false;
    let mut options = true;
    let mut rest = args.iter();
    while let Some(argument) = rest.next() {
        if !options || !starts_with(argument, "-") || argument == "-" {
            // A path; an empty argument (a shortcut's) is none. Only the first opens: Windows
            // passes several for items dropped on the program or sent to it with Send To.
            if !argument.is_empty() && target.is_none() {
                target = Some(whole(argument, current_dir, os));
            }
            continue;
        }
        match argument.to_str() {
            Some("--") => options = false,
            Some("--select") => {
                let item = rest.next().filter(|item| !item.is_empty()).ok_or(Usage)?;
                select.push(whole(item, current_dir, os));
            }
            Some("--wine") => win_e = true,
            Some("--place") => {
                let name = rest.next().ok_or(Usage)?;
                if place.replace(place_named(name)?).is_some() {
                    return Err(Usage);
                }
            }
            // The Finder's, not the user's.
            Some(finder) if os == Os::MacOs && finder.starts_with("-psn_") => {}
            _ => return Err(Usage),
        }
    }
    if win_e {
        // Where it opens is the setting's to say, with nothing selected.
        if target.is_some() || place.is_some() || !select.is_empty() {
            return Err(Usage);
        }
        return Ok(StartRequest {
            target: Some(OpenTarget::Home),
            select,
            resident: false,
            win_e: true,
        });
    }
    let target = match (target, place) {
        (Some(_), Some(_)) => return Err(Usage),
        (Some(path), None) => Some(OpenTarget::Path(path)),
        (None, Some(place)) => Some(place),
        // The items to select alone: the folder of the first one opens (a drive itself).
        (None, None) => select.first().map(|item| {
            OpenTarget::Path(
                item.parent()
                    .map_or_else(|| item.clone(), Path::to_path_buf),
            )
        }),
    };
    Ok(StartRequest {
        target,
        select,
        resident: false,
        win_e: false,
    })
}

/// The place `--place` names.
fn place_named(name: &OsStr) -> Result<OpenTarget, Usage> {
    match name.to_str() {
        Some("home") => Ok(OpenTarget::Home),
        Some("this-pc") => Ok(OpenTarget::ThisPc),
        Some("trash") => Ok(OpenTarget::Trash),
        Some("last") => Ok(OpenTarget::Last),
        _ => Err(Usage),
    }
}

fn starts_with(argument: &OsStr, prefix: &str) -> bool {
    argument.as_encoded_bytes().starts_with(prefix.as_bytes())
}

/// `argument` as a whole path: against `current_dir` when it is relative, and, on Windows, with
/// a `"` at its end read as the `\` it was.
fn whole(argument: &OsStr, current_dir: Option<&Path>, os: Os) -> PathBuf {
    let path = match argument.to_str() {
        Some(text) if os == Os::Windows && text.ends_with('"') => {
            PathBuf::from(format!("{}\\", text.trim_end_matches('"')))
        }
        _ => PathBuf::from(argument),
    };
    match current_dir {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path,
    }
}

/// The app no longer runs in the folder it was started in: the folder that a program runs in keeps
/// its disk in use, and what the app starts runs there too, so that an app started in a folder of
/// a removable disk would itself keep the disk from being ejected. To be called once the paths of
/// the command line are whole. An error leaves the app where it is.
pub fn leave_the_folder() {
    if let Some(folder) = folder_to_run_in() {
        let _ = std::env::set_current_dir(folder);
    }
}

/// The folder the app runs in instead: one that is there for as long as the system runs, on the
/// system's own disk. Neither the app's own folder nor the home folder is it, as either can be on a
/// removable disk.
fn folder_to_run_in() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|folder| folder.is_absolute())
    } else {
        Some(PathBuf::from("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set for [`the_working_folder_is_left`], which this test process runs in a working folder of
    /// its own.
    const STARTED_IN: &str = "RF_TEST_STARTED_IN";

    /// An app started in a folder of a removable disk does not keep the disk in use. The working
    /// folder is the whole process's and the other tests run in parallel, so that a new process
    /// leaves it.
    #[test]
    fn the_app_does_not_stay_in_the_folder_it_was_started_in() {
        let folder = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["start::tests::the_working_folder_is_left", "--exact"])
            .args(["--include-ignored", "--test-threads=1"])
            .env(STARTED_IN, folder.path())
            .current_dir(folder.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}");
    }

    /// Run by [`the_app_does_not_stay_in_the_folder_it_was_started_in`] only, in a working folder of
    /// its own; anywhere else it does nothing.
    #[test]
    #[ignore = "run by the_app_does_not_stay_in_the_folder_it_was_started_in"]
    fn the_working_folder_is_left() {
        let Some(started_in) = std::env::var_os(STARTED_IN) else {
            return;
        };
        let here = || std::env::current_dir().unwrap().canonicalize().unwrap();
        let started_in = Path::new(&started_in).canonicalize().unwrap();
        assert_eq!(here(), started_in);
        leave_the_folder();
        assert_ne!(here(), started_in);
        let folder = folder_to_run_in().unwrap();
        assert!(folder.is_absolute());
        assert_eq!(here(), folder.canonicalize().unwrap());
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    /// The folder the app was started in: a whole path on the OS the tests run on.
    fn here() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"C:\work" } else { "/work" })
    }

    fn read(list: &[&str]) -> Result<StartRequest, Usage> {
        parse(&args(list), Some(&here()), Os::CURRENT)
    }

    #[test]
    fn a_path_a_place_and_the_items_to_select() {
        // Nothing: the app only starts, or shows the one that runs.
        assert_eq!(read(&[]), Ok(StartRequest::default()));
        // A path, made whole against the folder the app was started in.
        let start = read(&["docs"]).expect("a path");
        assert_eq!(start.target, Some(OpenTarget::Path(here().join("docs"))));
        assert_eq!(start.select, Vec::<PathBuf>::new());
        assert!(!start.resident);
        let whole = here().join("a b");
        let start = read(&[whole.to_str().expect("Unicode")]).expect("a path");
        assert_eq!(start.target, Some(OpenTarget::Path(whole)));
        // A place.
        for (name, place) in [
            ("home", OpenTarget::Home),
            ("this-pc", OpenTarget::ThisPc),
            ("trash", OpenTarget::Trash),
            ("last", OpenTarget::Last),
        ] {
            assert_eq!(
                read(&["--place", name]).expect("a place").target,
                Some(place)
            );
        }
        // Items to select, in the folder that opens, in their order.
        let start = read(&["--select", "docs/a.txt", "docs", "--select", "docs/b.txt"])
            .expect("a path and items");
        assert_eq!(start.target, Some(OpenTarget::Path(here().join("docs"))));
        assert_eq!(
            start.select,
            [here().join("docs/a.txt"), here().join("docs/b.txt")]
        );
        let start = read(&["--place", "last", "--select", "x.txt"]).expect("a place and an item");
        assert_eq!(start.target, Some(OpenTarget::Last));
        assert_eq!(start.select, [here().join("x.txt")]);
        // Alone, they open the folder of the first one.
        let start = read(&["--select", "docs/a.txt", "--select", "b.txt"]).expect("items");
        assert_eq!(start.target, Some(OpenTarget::Path(here().join("docs"))));
        assert_eq!(start.select.len(), 2);
    }

    #[test]
    fn of_several_paths_the_first_opens() {
        // Items dropped on the program, or sent to it with Send To: the first opens, with the
        // items to select, and the rest are left, as in 0.6.0.
        let start = read(&["docs", "--select", "docs/a.txt", "more", "", "last.txt"])
            .expect("several paths");
        assert_eq!(start.target, Some(OpenTarget::Path(here().join("docs"))));
        assert_eq!(start.select, [here().join("docs/a.txt")]);
        assert_eq!(read(&["docs", "more"]), read(&["docs"]));
        assert_eq!(read(&["--", "-a", "-b"]), read(&["--", "-a"]));
    }

    #[test]
    fn after_two_dashes_a_name_that_starts_with_a_dash_is_a_path() {
        let start = read(&["--", "-notes"]).expect("a path");
        assert_eq!(start.target, Some(OpenTarget::Path(here().join("-notes"))));
        assert_eq!(
            read(&["--", "--place"]).expect("a path").target,
            Some(OpenTarget::Path(here().join("--place")))
        );
        // A lone dash is a name, and an empty argument (a shortcut's) is none.
        assert_eq!(
            read(&["-"]).expect("a path").target,
            Some(OpenTarget::Path(here().join("-")))
        );
        assert_eq!(read(&[""]), Ok(StartRequest::default()));
    }

    #[test]
    fn an_argument_the_app_does_not_know_is_a_usage_error() {
        for list in [
            &["--verbose"][..],
            &["-x"],
            &["--select"],
            &["--select", ""],
            &["--place"],
            &["--place", "desktop"],
            &["--place", "home", "--place", "trash"],
            &["--place", "home", "docs"],
            // Options after a path that is left are still read.
            &["docs", "more", "--place", "home"],
            &["docs", "more", "--verbose"],
            &["docs", "more", "--wine"],
            &["docs", "--cleanup"],
            &["--wine", "docs"],
            &["docs", "--wine"],
            &["--wine", "--place", "home"],
            &["--wine", "--select", "docs/a.txt"],
            &["--wine=1"],
            &["--resident", "docs"],
            &["docs", "--resident"],
            &["--resident", "--resident"],
            &["--resident", "--wine"],
            &["--resident", "--place", "home"],
        ] {
            assert_eq!(read(list), Err(Usage), "{list:?}");
        }
    }

    #[test]
    fn the_win_e_key_s_request_opens_what_the_setting_says() {
        // The launcher's cold start for Win+E: home stands in for the place `win_e_opens` says,
        // which the app reads, and the request is the key's, as over IPC.
        let start = read(&["--wine"]).expect("the key's request");
        assert_eq!(
            start,
            StartRequest {
                target: Some(OpenTarget::Home),
                select: Vec::new(),
                resident: false,
                win_e: true,
            }
        );
        assert_eq!(
            start.into_request(),
            Some(rf_ui::OpenRequest {
                target: OpenTarget::Home,
                select: Vec::new(),
                source: rf_ui::Source::WinE,
            })
        );
        // Any other start is the command line's.
        let start = read(&["--place", "home"]).expect("a place");
        assert!(!start.win_e);
        assert_eq!(
            start.into_request().map(|request| request.source),
            Some(rf_ui::Source::Start)
        );
    }

    #[test]
    fn resident_stands_alone_on_the_command_line() {
        let start = read(&["--resident"]).expect("the start at sign-in");
        assert_eq!(
            start,
            StartRequest {
                resident: true,
                ..StartRequest::default()
            }
        );
        // It opens no place.
        assert_eq!(start.into_request(), None);
        // After `--` it is a name like any other.
        let start = read(&["--", "--resident"]).expect("a path");
        assert!(!start.resident);
        assert_eq!(
            start.target,
            Some(OpenTarget::Path(here().join("--resident")))
        );
    }

    #[test]
    fn on_windows_a_quote_at_the_end_of_a_path_is_the_backslash_it_was() {
        // The app started with `"C:\"` is given `C:"`.
        let start = parse(&args(&["C:\""]), None, Os::Windows).expect("a path");
        assert_eq!(start.target, Some(OpenTarget::Path(PathBuf::from(r"C:\"))));
        let start = parse(
            &args(&[r#"C:\My Files""#, "--select", r#"C:\My Files\a""#]),
            None,
            Os::Windows,
        )
        .expect("a path and an item");
        assert_eq!(
            start.target,
            Some(OpenTarget::Path(PathBuf::from(r"C:\My Files\")))
        );
        assert_eq!(start.select, [PathBuf::from(r"C:\My Files\a\")]);
        // Elsewhere a quote is a character of the name.
        let start = parse(&args(&["/srv/a\""]), None, Os::MacOs).expect("a path");
        assert_eq!(
            start.target,
            Some(OpenTarget::Path(PathBuf::from("/srv/a\"")))
        );
    }

    #[test]
    fn on_macos_the_finder_s_process_number_is_left_out() {
        let start = parse(&args(&["-psn_0_12345"]), None, Os::MacOs).expect("nothing");
        assert_eq!(start, StartRequest::default());
        assert_eq!(
            parse(&args(&["-psn_0_12345"]), None, Os::Windows),
            Err(Usage)
        );
    }
}
