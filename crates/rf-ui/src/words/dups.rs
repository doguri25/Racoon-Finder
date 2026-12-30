//! The words of the window that finds duplicate files (DUP): how far the search is, what it found, and
//! what is asked before something happens to the files.

use rf_core::{ErrorKind, Os};
use rf_jobs::JobState;
use rf_sync::MOST;
use rf_sync::dups::{By, Keep, Missed, Refused, Stage};

use super::{error_kind, text_cells};
use crate::dups::{Act, Duplicates, Head, Note, Now, Question, Sums};
use crate::format::{folder_label, format_size, location_text, short_path};
use crate::i18n::{OS_ARG, count, number, os_arg, t, t_static};

/// The notice when the window could not be made.
pub fn dups_window_failed() -> &'static str {
    t_static("dups-window-failed")
}

/// The title of the window.
pub fn dups_window_title() -> String {
    let app = rf_core::identity::DISPLAY_NAME.into();
    t("dups-window-title", &[("app", app)])
}

/// The notice when the pane shows no folder of a disk.
pub fn dups_only_disks() -> &'static str {
    t_static("dups-only-disks")
}

/// `place`, the folder of a file, in the room of `cells` cells: the middle is left out where it is longer
/// ([`short_path`]), as the end is what tells two of the same name apart. The last folder stays whole.
pub fn dups_place(place: &str, cells: usize) -> String {
    let shown = |room| short_path(place, room);
    let rooms = (cells / 2..=cells).rev();
    let fits = rooms.map(shown).find(|shown| text_cells(shown) <= cells);
    fits.unwrap_or_else(|| shown(0))
}

/// Which files are left out: those smaller than `least` bytes.
pub fn dups_least(least: u64) -> String {
    match least {
        0 => t_static("dups-least-none").to_owned(),
        1 => t_static("dups-least-empty").to_owned(),
        _ => t("dups-least-size", &[("size", format_size(least).into())]),
    }
}

/// How far the search is.
pub fn dups_stage(stage: Stage) -> String {
    match stage {
        Stage::Reading { items } => t("dups-reading", &[("count", number(items))]),
        Stage::Comparing { files, of, .. } => t(
            "dups-comparing",
            &[("done", number(files)), ("of", number(of))],
        ),
    }
}

/// What the window says in the place of the table; `None` while that has rows.
pub fn dups_message(dups: &Duplicates) -> Option<String> {
    let text = match (dups.now(), dups.table()) {
        (Now::Refused(why), _) => refused(why),
        (Now::Stopped, _) => t_static("dups-stopped").to_owned(),
        (_, Some(table)) if table.is_empty() => {
            let key = if table.dups().groups.is_empty() {
                "dups-none"
            } else {
                "dups-none-left"
            };
            t(key, &[])
        }
        (_, Some(_)) => return None,
        (_, None) if dups.terms().folders.is_empty() => t_static("dups-no-folder").to_owned(),
        (_, None) => t_static("dups-begin").to_owned(),
    };
    Some(text)
}

fn refused(why: &Refused) -> String {
    match why {
        Refused::NoFolder => t_static("dups-no-folder").to_owned(),
        Refused::NotADisk(folder) => t(
            "dups-refused-place",
            &[("folder", folder_label(folder).into())],
        ),
        Refused::Trash(folder) => t(
            "dups-refused-trash",
            &[
                ("folder", folder_label(folder).into()),
                (OS_ARG, os_arg(Os::CURRENT)),
            ],
        ),
        Refused::TooMany => t("dups-refused-many", &[("count", count(MOST))]),
        Refused::Io(folder, error) => t(
            "dups-refused-folder",
            &[
                ("folder", folder_label(folder).into()),
                ("reason", error_kind(error.kind()).into()),
            ],
        ),
        Refused::Cancelled => t_static("dups-stopped").to_owned(),
    }
}

/// What the line over the files of a group says of them, which were found by `by`.
pub fn dups_head(head: &Head<'_>, by: By) -> String {
    let files = ("count", count(head.files));
    let spare = ("spare", format_size(head.spare).into());
    let size = ("size", format_size(head.first.size).into());
    let name = head.first.path.file_name().unwrap_or_default();
    let name = ("name", name.to_string_lossy().into_owned().into());
    match by {
        By::Content => t("dups-head-content", &[files, size, spare]),
        By::NameAndSize => t("dups-head-name-and-size", &[files, name, size, spare]),
        By::Name => t("dups-head-name", &[files, name]),
    }
}

/// How many of the files of a group are chosen, for a screen reader; empty when none is.
pub fn dups_head_going(head: &Head<'_>) -> String {
    if head.going == 0 {
        return String::new();
    }
    let (going, files) = (count(head.going), count(head.files));
    t("dups-head-going", &[("count", going), ("of", files)])
}

/// That a file has `names` other names in the folders.
pub fn dups_other_names(names: usize) -> String {
    t("dups-other-names", &[("count", count(names))])
}

/// What is said at the foot: how far the job is, what is chosen, or what there is.
pub fn dups_foot(now: &Now, sums: Option<Sums>) -> String {
    match (now, sums) {
        (Now::Gathering(_), _) => t_static("dups-gathering").to_owned(),
        (
            Now::Working {
                act, done, state, ..
            },
            _,
        ) => working(act, *done, *state),
        (_, Some(sums)) if sums.going > 0 => t(
            "dups-sum-going",
            &[
                ("count", count(sums.going)),
                ("size", format_size(sums.going_bytes).into()),
            ],
        ),
        (_, Some(sums)) if sums.groups > 0 => t(
            "dups-sum",
            &[
                ("groups", count(sums.groups)),
                ("files", count(sums.files)),
                ("size", format_size(sums.spare).into()),
            ],
        ),
        _ => String::new(),
    }
}

fn working(act: &Act, done: f32, state: JobState) -> String {
    let waits = match state {
        JobState::Queued => "dups-queued",
        JobState::Paused => "dups-paused",
        JobState::Waiting => "dups-waiting",
        JobState::Away => "dups-away",
        _ => "",
    };
    if !waits.is_empty() {
        return t(waits, &[]);
    }
    let key = match act {
        Act::Trash => "dups-trashing",
        Act::Link => "dups-linking",
        Act::Move(_) => "dups-moving",
    };
    // A share of 1: the cast is of 0 to 100.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is between 0 and 100"
    )]
    let percent = (done.clamp(0.0, 1.0) * 100.0) as usize;
    t(
        key,
        &[("percent", count(percent)), (OS_ARG, os_arg(Os::CURRENT))],
    )
}

/// What was not looked at; empty when that is nothing.
pub fn dups_missed(missed: &Missed) -> String {
    let some =
        |key: &'static str, items: usize| (items > 0).then(|| t(key, &[("count", count(items))]));
    let parts = [
        some("dups-missed-folders", missed.folders),
        some("dups-missed-files", missed.files),
        some("dups-missed-changing", missed.changing),
        some("dups-missed-online", missed.online),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// Why the item at `place` was not looked at.
pub fn dups_missed_one(place: &str, kind: ErrorKind) -> String {
    let reason = error_kind(kind).into();
    t(
        "dups-missed-one",
        &[("place", place.into()), ("reason", reason)],
    )
}

pub fn dups_note(note: Note) -> String {
    match note {
        Note::OneStays => t_static("dups-one-stays").to_owned(),
        Note::Chosen(0) => t_static("dups-chosen-none").to_owned(),
        Note::Chosen(files) => t("dups-chosen", &[("count", count(files))]),
        Note::NothingToDo => t_static("dups-nothing-to-do").to_owned(),
        Note::NoTrash => t("dups-no-trash", &[(OS_ARG, os_arg(Os::CURRENT))]),
        Note::NoLinks => t("dups-no-links", &[(OS_ARG, os_arg(Os::CURRENT))]),
        Note::AllThere => t_static("dups-all-there").to_owned(),
        Note::Busy => t_static("dups-busy").to_owned(),
        Note::Asked => t_static("dups-asked").to_owned(),
        Note::Stopped => t_static("dups-stopped").to_owned(),
        Note::Done => t_static("dups-done").to_owned(),
        Note::Failed(files) => t("dups-failed", &[("count", count(files))]),
        Note::Cancelled => t_static("dups-cancelled").to_owned(),
    }
}

/// The letters of a folder's place there is room for in a question.
const PLACE: usize = 48;

/// What is asked before the job, what is said below that, and the button that begins it.
pub fn dups_question(question: &Question, os: Os) -> (String, Vec<String>, String) {
    let args = [
        ("count", count(question.files)),
        ("size", format_size(question.bytes).into()),
        (OS_ARG, os_arg(os)),
    ];
    let mut lines = Vec::new();
    let (title, says, button) = match &question.act {
        Act::Trash => (
            t("dups-ask-trash", &args),
            t("dups-ask-trash-says", &args),
            t("dups-ask-trash-go", &args),
        ),
        Act::Link => (
            t("dups-ask-link", &args),
            t("dups-ask-link-says", &args),
            t("dups-ask-link-go", &args),
        ),
        Act::Move(to) => {
            // The name alone may be that of another one too.
            let folder = short_path(&location_text(to), PLACE).into();
            let [files, size, _] = args;
            (
                t("dups-ask-move", &[files, size, ("folder", folder)]),
                t("dups-ask-move-says", &[]),
                t("dups-ask-move-go", &[]),
            )
        }
    };
    if question.by != By::Content {
        lines.push(t("dups-ask-not-compared", &[]));
    }
    lines.push(says);
    if question.left > 0 {
        let key = match &question.act {
            Act::Trash => "dups-ask-left",
            Act::Link => "dups-ask-left-link",
            Act::Move(_) => "dups-ask-left-move",
        };
        lines.push(t(
            key,
            &[("count", count(question.left)), (OS_ARG, os_arg(os))],
        ));
    }
    (title, lines, button)
}

/// The line of the menu that lets only what `keep` says stay.
pub fn dups_keep(keep: &Keep) -> String {
    let said = match keep {
        Keep::Oldest => t_static("dups-keep-oldest"),
        Keep::Newest => t_static("dups-keep-newest"),
        Keep::ShortestPath => t_static("dups-keep-shortest"),
        Keep::In(folder) => {
            return t("dups-keep-in", &[("folder", folder_label(folder).into())]);
        }
    };
    said.to_owned()
}

/// Another line of a menu of the window.
#[derive(Clone, Copy, Debug)]
pub enum DupsLine {
    /// Nothing goes after all.
    KeepAll,
    /// Of the group only this file stays.
    KeepAlone,
    /// The file shows in a pane.
    Show,
    /// It stays after all.
    Let,
    /// It goes.
    Choose,
}

pub fn dups_line(line: DupsLine) -> &'static str {
    t_static(match line {
        DupsLine::KeepAll => "dups-keep-all",
        DupsLine::KeepAlone => "dups-menu-alone",
        DupsLine::Show => "dups-menu-show",
        DupsLine::Let => "dups-menu-let",
        DupsLine::Choose => "dups-menu-choose",
    })
}
