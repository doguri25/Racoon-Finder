//! The words of the window that shows what takes the room of a disk or of a folder.

use super::{error_kind, percent};
use crate::counting::Sum;
use crate::format::{Rounding, folder_label, format_size, format_size_rounded};
use crate::i18n::{number, t, t_static};
use crate::light::hue::Hue;
use crate::usage::{Found, Row, Stage, Unlisted, Usage};

/// The notice when the window could not be made.
pub fn usage_window_failed() -> &'static str {
    t_static("usage-window-failed")
}

/// The title of the window, which is for the folder or the drive called `folder`.
pub fn usage_window_title(folder: &str) -> String {
    let app = rf_core::identity::DISPLAY_NAME.into();
    t(
        "usage-window-title",
        &[("folder", folder.into()), ("app", app)],
    )
}

/// The notice when it is asked for what is on no disk.
pub fn usage_only_disks() -> &'static str {
    t_static("usage-only-disks")
}

/// What goes on; empty when nothing does.
pub fn usage_stage(stage: &Stage) -> String {
    let args = |found: &Found| {
        let size = format_size(found.bytes).into();
        [("files", number(found.files)), ("size", size)]
    };
    match stage {
        Stage::Still => String::new(),
        Stage::Counting(found) => t("usage-counting", &args(found)),
        Stage::Entering { name, found } => {
            let name = ("name", name.to_string_lossy().into_owned().into());
            match found {
                None => t("usage-entering", &[name]),
                Some(found) => {
                    let [files, size] = args(found);
                    t("usage-counting-first", &[name, files, size])
                }
            }
        }
        Stage::Stopped => t_static("usage-stopped").to_owned(),
        Stage::Failed => t_static("usage-failed").to_owned(),
    }
}

/// What is said in the place of the picture; `None` while there is one.
pub fn usage_message(usage: &Usage) -> Option<String> {
    let has_picture =
        usage.rows().iter().any(|row| row.sum.bytes > 0) || usage.rest_of_rows().bytes > 0;
    if has_picture {
        return None;
    }
    let text = match (usage.note().unlisted, usage.stage()) {
        (Some(why), _) => why_unlisted(why),
        (None, Stage::Stopped) => t_static("usage-stopped-at-once").to_owned(),
        (None, Stage::Failed) => t_static("usage-failed").to_owned(),
        // Nothing is known to be empty before it is counted.
        (None, Stage::Counting(_)) => t_static("usage-begun").to_owned(),
        (None, _) if !is_all_known(usage) => t_static("usage-unknown").to_owned(),
        (None, _) if usage.rows().is_empty() => t_static("usage-empty").to_owned(),
        (None, _) => t_static("usage-no-bytes").to_owned(),
    };
    Some(text)
}

/// Whether all that the folder that shows holds was counted.
fn is_all_known(usage: &Usage) -> bool {
    let is_whole = usage.node().is_some_and(|node| node.sum.whole);
    is_whole && usage.rows().iter().all(|row| row.sum.whole)
}

fn why_unlisted(why: Unlisted) -> String {
    match why {
        Unlisted::Online => t_static("usage-folder-online").to_owned(),
        Unlisted::Failed(kind) => t(
            "usage-folder-unreadable",
            &[("reason", error_kind(kind).into())],
        ),
    }
}

/// What the folder that shows holds; empty before anything was found.
pub fn usage_sum(usage: &Usage) -> String {
    let Some(node) = usage.node().filter(|_| !usage.is_busy()) else {
        return String::new();
    };
    t(
        "usage-sum",
        &[
            ("size", usage_size(&node.sum).into()),
            ("files", number(node.sum.files)),
            ("folders", number(node.sum.folders)),
        ],
    )
}

/// What there is to say of the count: what was found of a drive, what was left out, and that something has
/// changed. Empty when that is nothing.
pub fn usage_note(usage: &Usage) -> String {
    let note = usage.note();
    let some = |key: &'static str, folders: u64| {
        (folders > 0).then(|| t(key, &[("count", number(folders))]))
    };
    // Without a picture it is said in the place of that.
    let unlisted = note.unlisted.filter(|_| usage_message(usage).is_none());
    let parts = [
        note.changed.then(|| t_static("usage-changed").to_owned()),
        note.of_drive.map(|(found, used)| of_drive(found, used)),
        unlisted.map(why_unlisted),
        some("usage-unreadable", note.unreadable),
        some("usage-online", note.online),
        some("usage-elsewhere", note.elsewhere),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    parts.join(" · ")
}

/// How much of what is `used` of a drive was `found`. More is found where a file has several names, or is
/// online only: both count with all they are large.
fn of_drive(found: u64, used: u64) -> String {
    let (mut found_text, mut used_text) = (format_size(found), format_size(used));
    // The size stands above this too, and reads the same. But the larger of the two never reads as the
    // smaller, and nothing that is missing as if it were not.
    if found_text == used_text && found > used {
        found_text = format_size_rounded(found, Rounding::Up);
        used_text = format_size_rounded(used, Rounding::Down);
    } else if found_text == used_text && found < used {
        found_text = format_size_rounded(found, Rounding::Down);
    }
    let key = if found > used {
        "usage-found-more"
    } else {
        "usage-found"
    };
    t(
        key,
        &[("found", found_text.into()), ("used", used_text.into())],
    )
}

/// How large it is: `1.2 GB`, or `1.2 GB+` when not all of it was counted.
pub fn usage_size(sum: &Sum) -> String {
    size(sum, "usage-size-more")
}

/// The same for a screen reader.
pub fn usage_size_spoken(sum: &Sum) -> String {
    size(sum, "usage-size-at-least")
}

fn size(sum: &Sum, unfinished: &'static str) -> String {
    let size = format_size(sum.bytes);
    match sum {
        Sum { whole: true, .. } => size,
        // It may be anything.
        Sum { bytes: 0, .. } => t_static("usage-size-unknown").to_owned(),
        _ => t(unfinished, &[("size", size.into())]),
    }
}

/// How much of the folder an item is, in percent.
pub fn usage_share(share: f32) -> String {
    if share > 0.0 && share < 0.01 {
        t_static("usage-share-small").to_owned()
    } else {
        percent(share)
    }
}

/// The kind that a color stands for.
pub fn usage_kind(hue: Hue) -> &'static str {
    t_static(match hue {
        Hue::Folder => "usage-kind-folder",
        Hue::Picture => "usage-kind-picture",
        Hue::Video => "usage-kind-video",
        Hue::Sound => "usage-kind-sound",
        Hue::Document => "usage-kind-document",
        Hue::Code => "usage-kind-code",
        Hue::Archive => "usage-kind-archive",
        Hue::Other => "usage-kind-other",
    })
}

/// A row as a screen reader says it.
pub fn usage_row(row: &Row) -> String {
    let key = match (row.dir, row.online) {
        (false, _) => "usage-row-file",
        (true, false) if row.hue == Hue::Folder => "usage-row-bare",
        (true, false) => "usage-row-folder",
        (true, true) => "usage-row-online",
    };
    t(
        key,
        &[
            ("name", row.name.to_string_lossy().into_owned().into()),
            ("size", usage_size_spoken(&row.sum).into()),
            ("share", usage_share(row.share).into()),
            ("kind", usage_kind(row.hue).into()),
        ],
    )
}

/// The items that have no tile, or no row, of their own.
pub fn usage_rest(items: u64) -> String {
    t("usage-rest", &[("count", number(items))])
}

/// The line of the menu of an item that shows it in a pane.
pub fn usage_show_in_pane() -> &'static str {
    t_static("usage-menu-show")
}

/// The names of the folders that lead to the one that shows, for the line above the picture.
pub fn usage_way(usage: &Usage) -> Vec<String> {
    if usage.way().len() == 0 {
        return vec![folder_label(usage.folder())];
    }
    usage.way().map(folder_label).collect()
}
