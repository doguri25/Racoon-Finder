//! The words of the lists of all that wears a label or a tag (META), of their rows in the sidebar, and of what
//! is done to a label or a tag everywhere.

use fluent_bundle::FluentValue;

use super::{Blocked, blocked, label_name};
use crate::i18n::{count, t, t_static};
use crate::state::{Column, Told};
use crate::stickers::past::Said;
use crate::stickers::{Stickers, Wears};

/// The labels and tags together: what is over them in the sidebar.
pub fn stickers_place() -> &'static str {
    t_static("place-stickers")
}

/// What `what` is called: a label by the name that the user gave it in `all`, or by its color.
pub fn worn_name(what: &Wears, all: &Stickers) -> String {
    match what {
        Wears::Label(label) => label_name(*label, all.label_name(*label)),
        Wears::Tag(tag) => tag.text().to_owned(),
    }
}

/// What the path field calls the place that the lists of all labels, or of all tags, are in, as the head of
/// their column does.
pub fn worn_place(what: Said) -> &'static str {
    super::column_title(match what {
        Said::Label => Column::Label,
        Said::Tags => Column::Tags,
    })
}

/// Which of the two it is, as the messages' `$kind` selects it.
fn kind(what: Said) -> (&'static str, FluentValue<'static>) {
    let kind = match what {
        Said::Label => "label",
        Said::Tags => "tag",
    };
    ("kind", kind.into())
}

/// What is told of `items` items that got the label or the tag called `name`, or lost it.
pub fn worn_told(told: &Told, name: &str, items: usize) -> String {
    let what = Said::of(&told.what);
    let key = match (told.off, items) {
        (true, 0) => return worn_by_none(what, name),
        (true, _) if told.gone => "worn-taken-off-gone",
        (true, _) => "worn-taken-off",
        (false, _) if told.left_out > 0 => "worn-left-out",
        (false, 0) => "worn-has-them",
        (false, _) => "worn-given",
    };
    let args = [
        kind(what),
        ("name", name.into()),
        ("count", count(items)),
        ("left", count(told.left_out)),
    ];
    t(key, &args)
}

/// The notice when something is to be done to all that has the label or the tag called `name`, and nothing has
/// it.
pub fn worn_by_none(what: Said, name: &str) -> String {
    t("worn-by-none", &[kind(what), ("name", name.into())])
}

/// The notice of 없는 항목 모두 빼기 when nothing in the list is missing.
pub fn worn_nothing_gone() -> &'static str {
    t_static("worn-nothing-gone")
}

/// The notice of 원본을 휴지통으로 보내기 when `n` of the items chosen stay where they are, as their disks are
/// not there.
pub fn originals_left(n: usize) -> String {
    t("originals-left", &[("count", count(n))])
}

/// `text`, the notice of a trash job that ended, and that `n` items stayed ([`originals_left`]). `text` as it
/// is for none.
pub fn and_left(text: String, n: usize) -> String {
    if n == 0 {
        text
    } else {
        format!("{text} · {}", originals_left(n))
    }
}

/// What such a list says when nothing is in it.
pub fn worn_empty(what: Said) -> String {
    t("worn-empty", &[kind(what)])
}

/// The notice when `what` cannot be done in the list of a label or a tag, which is no folder.
pub fn worn_blocked(list: Said, what: Blocked) -> String {
    let place = match list {
        Said::Label => "label",
        Said::Tags => "tag",
    };
    blocked(place, what)
}

/// The notice of a delete for good in such a list.
pub fn worn_deletes_nothing(what: Said) -> String {
    t("worn-deletes-nothing", &[kind(what)])
}

/// The notice of a paste that would move items into such a list.
pub fn worn_moves_nothing(what: Said) -> String {
    t("worn-moves-nothing", &[kind(what)])
}

/// What a drop on the label or the tag called `name` does, beside the pointer.
pub fn drop_gives(what: Said, name: &str) -> String {
    let key = match what {
        Said::Label => "drop-badge-label",
        Said::Tags => "drop-badge-tag",
    };
    t(key, &[("folder", name.into())])
}

/// The title of the window that asks for a tag's new name.
pub fn tag_rename_title() -> &'static str {
    t_static("tag-rename-title")
}

/// The title of the question before the tag `from` becomes one with `to`, which `items` have, what it asks,
/// and its button.
pub fn tags_merge_title() -> &'static str {
    t_static("tags-merge-title")
}

pub fn tags_merge(from: &str, to: &str, items: usize) -> String {
    let args = [
        ("from", from.into()),
        ("to", to.into()),
        ("count", count(items)),
    ];
    t("tags-merge", &args)
}

pub fn tags_merge_button() -> &'static str {
    t_static("tags-merge-button")
}

/// The title of the question before a label or a tag comes off all `items` that have it, what it asks, and its
/// button.
pub fn worn_take_off_title(what: Said) -> String {
    t("worn-take-off-title", &[kind(what)])
}

pub fn worn_take_off(what: Said, name: &str, items: usize) -> String {
    let args = [kind(what), ("name", name.into()), ("count", count(items))];
    t("worn-take-off", &args)
}

pub fn worn_take_off_button() -> &'static str {
    t_static("worn-take-off-button")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stickers::Label;
    use crate::stickers::tests::tag;

    fn told(off: bool, gone: bool, left_out: usize) -> Told {
        Told {
            what: Wears::Label(Label::Red),
            off,
            gone,
            left_out,
        }
    }

    #[test]
    fn what_came_of_it_is_told() {
        let says = |told: Told, items| worn_told(&told, "빨강", items);
        assert_eq!(
            says(told(false, false, 0), 3),
            "‘빨강’ 라벨을 항목 3개에 붙였습니다"
        );
        assert_eq!(
            says(told(false, false, 0), 0),
            "모두 이미 ‘빨강’ 라벨이 있습니다"
        );
        assert_eq!(
            says(told(false, false, 2), 0),
            "‘빨강’ 라벨을 새로 붙인 항목이 없습니다. 2개는 없거나 붙일 수 없는 항목입니다"
        );
        assert_eq!(
            says(told(false, false, 2), 1_200),
            "‘빨강’ 라벨을 항목 1,200개에 붙였습니다. 2개는 없거나 붙일 수 없는 항목이라 건너뛰었습니다"
        );
        assert_eq!(
            says(told(true, false, 0), 2),
            "항목 2개에서 ‘빨강’ 라벨을 뗐습니다. 원본은 그대로입니다"
        );
        assert_eq!(
            says(told(true, true, 0), 2),
            "항목 2개에서 ‘빨강’ 라벨을 뗐습니다"
        );
        assert_eq!(
            says(told(true, false, 0), 0),
            "‘빨강’ 라벨이 있는 항목이 없습니다"
        );
    }

    #[test]
    fn a_tag_is_told_from_a_label() {
        assert_eq!(
            worn_take_off(Said::Tags, "여행", 12),
            "항목 12개에서 ‘여행’ 태그를 뗄까요? 원본은 그대로 있습니다"
        );
        assert_eq!(
            worn_blocked(Said::Tags, Blocked::NewFolder),
            "태그의 목록에서는 새 폴더를 만들 수 없습니다. 여러 곳에 있는 항목을 모아 보여 줄 뿐 폴더가 아닙니다."
        );
        assert_eq!(
            worn_moves_nothing(Said::Label),
            "라벨의 목록으로는 옮길 수 없습니다. 원본을 그대로 두고 라벨을 붙이려면 붙여넣으세요"
        );
        let all = Stickers::default();
        assert_eq!(worn_name(&Wears::Tag(tag("여행")), &all), "여행");
        assert_eq!(worn_name(&Wears::Label(Label::Red), &all), "빨강");
    }
}
