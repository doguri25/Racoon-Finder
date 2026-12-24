//! The words of the window that compares two folders (SYNC): the kinds of its rows, what is to be done
//! with them, how far it is, and what it asks.

use rf_core::{ErrorKind, Os};
use rf_jobs::JobState;
use rf_sync::{Act, Choice, MOST, Mode, Refused, Side, Stage, Sum, Sums, Trouble};

use super::error_kind;
use crate::compare::{Kind, Note, Now, Question, Table};
use crate::format::format_size;
use crate::i18n::{OS_ARG, count, number, os_arg, t, t_static};

/// The notice when the window could not be made.
pub fn compare_window_failed() -> &'static str {
    t_static("compare-window-failed")
}

/// The title of the window that compares the folders called `left` and `right`.
pub fn compare_window_title(left: &str, right: &str) -> String {
    t(
        "compare-window-title",
        &[
            ("left", left.into()),
            ("right", right.into()),
            ("app", rf_core::identity::DISPLAY_NAME.into()),
        ],
    )
}

/// The notice when there is one folder alone to compare.
pub fn compare_needs_two() -> &'static str {
    t_static("compare-needs-two")
}

/// The notice when one of the two is no folder of a disk.
pub fn compare_only_disks() -> &'static str {
    t_static("compare-only-disks")
}

/// The notice when both panes show one folder.
pub fn compare_same_folder() -> &'static str {
    t_static("compare-same-folder")
}

/// What the way `mode` does.
pub fn compare_mode_says(mode: Mode) -> &'static str {
    t_static(match mode {
        Mode::Update => "compare-says-update",
        Mode::Mirror => "compare-says-mirror",
        Mode::Both => "compare-says-both",
    })
}

pub fn compare_kind(kind: Kind) -> &'static str {
    t_static(match kind {
        Kind::OnlyLeft => "compare-kind-only-left",
        Kind::LeftNewer => "compare-kind-left-newer",
        Kind::Differs => "compare-kind-differs",
        Kind::RightNewer => "compare-kind-right-newer",
        Kind::OnlyRight => "compare-kind-only-right",
        Kind::Trouble => "compare-kind-trouble",
        Kind::Same => "compare-kind-same",
    })
}

pub fn compare_act(act: Act) -> &'static str {
    t_static(match act {
        Act::ToRight => "compare-act-to-right",
        Act::ToLeft => "compare-act-to-left",
        Act::DeleteLeft | Act::DeleteRight => "compare-act-delete",
        Act::Leave => "compare-act-leave",
        Act::Choose => "compare-act-choose",
    })
}

/// The line of the menu that does `choice` with what is picked.
pub fn compare_menu(choice: Choice) -> &'static str {
    t_static(match choice {
        Choice::ToRight => "compare-menu-to-right",
        Choice::ToLeft => "compare-menu-to-left",
        Choice::Delete => "compare-menu-delete",
        Choice::Leave => "compare-menu-leave",
        Choice::Planned => "compare-menu-planned",
    })
}

/// The line of the menu that shows the item in the panes.
pub fn compare_menu_show() -> &'static str {
    t_static("compare-menu-show")
}

/// The button that starts the job.
pub fn compare_sync() -> &'static str {
    t_static("compare-sync")
}

/// Why nothing can be done with a row.
pub fn compare_trouble(trouble: Trouble) -> String {
    match trouble {
        Trouble::Unread(Side::Left, kind) => reason("compare-trouble-unread-left", kind),
        Trouble::Unread(Side::Right, kind) => reason("compare-trouble-unread-right", kind),
        Trouble::Changing => t_static("compare-trouble-changing").to_owned(),
        Trouble::OtherDisk => t_static("compare-trouble-other-disk").to_owned(),
        Trouble::NameTwice => t_static("compare-trouble-name-twice").to_owned(),
        Trouble::KindDiffers => t_static("compare-trouble-kind-differs").to_owned(),
        Trouble::Special => t_static("compare-trouble-special").to_owned(),
    }
}

/// How far the comparison is.
pub fn compare_stage(stage: Stage) -> String {
    match stage {
        Stage::Reading { items } => t("compare-reading", &[("count", number(items))]),
        Stage::Comparing { files, of, .. } => t(
            "compare-contents",
            &[("done", number(files)), ("of", number(of))],
        ),
    }
}

/// What the window says in the place of the table, which is what `table` is; `None` while that has rows
/// to show, and before there is one.
pub fn compare_message(now: &Now, table: Option<&Table>) -> Option<String> {
    let text = match (now, table) {
        (Now::Stopped, _) => t_static("compare-stopped").to_owned(),
        (Now::Refused(why), _) => compare_refused(why),
        (_, Some(table)) if table.is_empty() => {
            let key = if table.items() == [0; 2] {
                "compare-empty"
            } else if table.is_alike() {
                "compare-alike"
            } else {
                "compare-none-shown"
            };
            t(key, &[])
        }
        _ => return None,
    };
    Some(text)
}

fn compare_refused(why: &Refused) -> String {
    match why {
        Refused::SameFolder => t_static("compare-refused-same").to_owned(),
        Refused::OneInTheOther => t_static("compare-refused-inside").to_owned(),
        Refused::NotADisk(_) => t_static("compare-refused-place").to_owned(),
        Refused::TooMany => t("compare-refused-many", &[("count", count(MOST))]),
        Refused::Io(Side::Left, error) => reason("compare-refused-left", error.kind()),
        Refused::Io(Side::Right, error) => reason("compare-refused-right", error.kind()),
        Refused::Cancelled => t_static("compare-stopped").to_owned(),
    }
}

/// What is said at the foot: how far the job is, or what it would do.
pub fn compare_foot(now: &Now, sums: Sums) -> String {
    match now {
        Now::Planning => t_static("compare-planning").to_owned(),
        Now::Syncing { state, done, .. } => {
            let waits = match state {
                JobState::Queued => "compare-queued",
                JobState::Paused => "compare-paused",
                JobState::Waiting => "compare-waiting",
                JobState::Away => "compare-away",
                _ => "",
            };
            if !waits.is_empty() {
                return t(waits, &[]);
            }
            // A share of 1: the cast is of 0 to 100.
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "it is between 0 and 100"
            )]
            let percent = (done.clamp(0.0, 1.0) * 100.0) as usize;
            t("compare-syncing", &[("percent", count(percent))])
        }
        Now::Still => compare_sums(sums),
        Now::Comparing(_) | Now::Stopped | Now::Refused(_) => String::new(),
    }
}

fn compare_sums(sums: Sums) -> String {
    let copies = |key: &'static str, sum: Sum| {
        let size = format_size(sum.bytes).into();
        let args = [("count", number(sum.items())), ("size", size)];
        (sum.items() > 0).then(|| t(key, &args))
    };
    let some =
        |key: &'static str, items: u64| (items > 0).then(|| t(key, &[("count", number(items))]));
    // Where there is no room for all of it, the end is left out.
    let parts = [
        some("compare-sum-delete", sums.deletes()),
        some("compare-sum-choose", sums.to_choose),
        copies("compare-sum-to-right", sums.to_right),
        copies("compare-sum-to-left", sums.to_left),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    if parts.is_empty() {
        return t_static("compare-sum-none").to_owned();
    }
    parts.join(" · ")
}

pub fn compare_note(note: Note) -> String {
    match note {
        Note::ChoicesGone(rows) => t("compare-choices-gone", &[("count", count(rows))]),
        Note::ChoicesLost(rows) => t("compare-choices-lost", &[("count", count(rows))]),
        Note::Done => t_static("compare-done").to_owned(),
        Note::Failed(items) => t("compare-failed", &[("count", count(items))]),
        Note::Cancelled => t_static("compare-cancelled").to_owned(),
        Note::NotPossible => t_static("compare-not-possible").to_owned(),
    }
}

/// What is asked before the job, and what is said below that.
pub fn compare_question(question: &Question, os: Os) -> (String, Vec<String>) {
    let [left, right] = question.deletes;
    let deletes = left + right;
    let title = if deletes == 0 {
        t_static("compare-ask").to_owned()
    } else {
        t("compare-ask-delete", &[("count", number(deletes))])
    };
    let mut lines = Vec::new();
    let sides = [
        (left, "compare-ask-delete-left", "compare-ask-most-left"),
        (right, "compare-ask-delete-right", "compare-ask-most-right"),
    ];
    for ((items, deleted, most), is_most) in sides.into_iter().zip(question.most) {
        if items > 0 {
            lines.push(t(deleted, &[("count", number(items))]));
        }
        if is_most {
            lines.push(t(most, &[]));
        }
    }
    if question.for_good > 0 {
        let key = if question.no_trash {
            "compare-ask-no-trash"
        } else {
            "compare-ask-for-good"
        };
        let items = ("count", number(question.for_good));
        lines.push(t(key, &[items, (OS_ARG, os_arg(os))]));
    } else if deletes > 0 {
        lines.push(t("compare-ask-kept", &[(OS_ARG, os_arg(os))]));
    }
    if question.hidden > 0 {
        lines.push(t(
            "compare-ask-hidden",
            &[("count", number(question.hidden))],
        ));
    }
    (title, lines)
}

fn reason(key: &str, kind: ErrorKind) -> String {
    t(key, &[("reason", error_kind(kind).into())])
}
