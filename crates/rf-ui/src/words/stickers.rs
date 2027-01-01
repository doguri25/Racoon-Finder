//! The words of labels and tags (META): what a label is called, what the filter by them says, and what the
//! windows that give them do.

use std::ffi::OsStr;

use fluent_bundle::FluentValue;

use super::{LastSound, item_count, last_sound};
use crate::i18n::{count, t, t_static};
use crate::state::{Spread, TagProblem};
use crate::stickers::past::Said;
use crate::stickers::{LONGEST_LABEL_NAME, LONGEST_TAG, Label, MOST_ITEMS, MOST_KINDS, MOST_TAGS};

/// What `label` is called: the name `given` by the user, or that of its color.
pub fn label_name(label: Label, given: Option<&str>) -> String {
    if let Some(given) = given {
        return given.to_owned();
    }
    let key = match label {
        Label::Red => "label-red",
        Label::Orange => "label-orange",
        Label::Yellow => "label-yellow",
        Label::Green => "label-green",
        Label::Blue => "label-blue",
        Label::Purple => "label-purple",
        Label::Gray => "label-gray",
    };
    t(key, &[])
}

/// What rows are filtered by, with its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilteredBy<'a> {
    /// Whatever has a label or a tag.
    Any,
    Label(&'a str),
    Tag(&'a str),
}

impl FilteredBy<'_> {
    /// What its chip and the status line say.
    pub fn chip(&self) -> String {
        self.say(["filter-chip-any", "filter-chip-label", "filter-chip-tag"])
    }

    /// What a screen reader says for its chip.
    pub fn says(&self) -> String {
        self.say(["filter-says-any", "filter-says-label", "filter-says-tag"])
    }

    /// What the button of its chip does.
    pub fn drops(&self) -> String {
        self.say(["filter-drop-any", "filter-drop-label", "filter-drop-tag"])
    }

    fn say(self, [any, label, tag]: [&'static str; 3]) -> String {
        let (key, name) = match self {
            FilteredBy::Any => return t(any, &[]),
            FilteredBy::Label(name) => (label, name),
            FilteredBy::Tag(name) => (tag, name),
        };
        t(key, &[("name", name.into()), ("ko-to", ko_to(name))])
    }
}

/// What a screen reader says for a row with the label called `label` and the tags `tags`, either of which may
/// be empty: `라벨 중요, 태그 여행`.
pub fn worn_says(label: &str, tags: &str) -> String {
    let say = |key, name: &str| (!name.is_empty()).then(|| t(key, &[("name", name.into())]));
    let parts = [
        say("filter-chip-label", label),
        say("filter-chip-tag", tags),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// The notice when `items` stay as they were, since there can be no more labels (`what`), or tags.
pub fn stickers_over(what: Said, items: usize) -> String {
    let (items, most) = (("count", count(items)), ("items", count(MOST_ITEMS)));
    match what {
        Said::Label => t("labels-over", &[items, most]),
        Said::Tags => {
            let (tags, kinds) = (("tags", count(MOST_TAGS)), ("kinds", count(MOST_KINDS)));
            t("tags-over", &[items, most, tags, kinds])
        }
    }
}

/// The notice when an undo or a redo is asked for while a change of labels or tags waits or is being made.
pub fn stickers_busy() -> &'static str {
    t_static("stickers-busy")
}

/// What 태그 달기 is about: the item `name`, or so many `items`.
pub fn tagged_items(name: Option<&OsStr>, items: usize) -> String {
    name.map_or_else(
        || item_count(items),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// What a screen reader says for the chip of the tag `name`.
pub fn tag_says(name: &str, spread: Spread) -> String {
    let key = match spread {
        Spread::All => "filter-chip-tag",
        Spread::Some => "tag-says-some",
        Spread::Taken => "tag-says-taken",
    };
    t(key, &[("name", name.into())])
}

/// Why what is typed gives no tag.
pub fn tag_problem(problem: TagProblem) -> String {
    match problem {
        TagProblem::TooLong => t("tag-too-long", &[("most", count(LONGEST_TAG))]),
        TagProblem::TooMany => t("tag-too-many", &[("most", count(MOST_TAGS))]),
    }
}

/// What a screen reader says for the field with the name of `label`.
pub fn label_field(label: Label) -> String {
    t("label-field", &[("name", label_name(label, None).into())])
}

/// Why the names of the labels cannot be taken.
pub fn label_name_too_long() -> String {
    t(
        "label-name-too-long",
        &[("most", count(LONGEST_LABEL_NAME))],
    )
}

/// The line of the filter's menu for the label or the tag `name`, which `items` of the folder have.
pub fn filter_menu_item(name: &str, items: usize) -> String {
    t(
        "filter-menu-item",
        &[("name", name.into()), ("count", count(items))],
    )
}

/// Which of the two forms of the Korean particle for a means follows `word`, as the messages' `$ko-to` selects
/// it: `yes` after a final consonant, but not after that of `L`, where it is as after none.
fn ko_to(word: &str) -> FluentValue<'static> {
    FluentValue::from(if last_sound(word) == LastSound::Consonant {
        "yes"
    } else {
        "no"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_called_by_its_color_until_it_has_a_name() {
        let names = Label::ALL.map(|label| label_name(label, None));
        assert_eq!(
            names,
            ["빨강", "주황", "노랑", "초록", "파랑", "보라", "회색"]
        );
        assert_eq!(label_name(Label::Red, Some("중요")), "중요");
    }

    #[test]
    fn a_row_says_its_label_and_its_tags() {
        assert_eq!(
            worn_says("중요", "여행, 독서"),
            "라벨 중요, 태그 여행, 독서"
        );
        assert_eq!(worn_says("중요", ""), "라벨 중요");
        assert_eq!(worn_says("", "여행"), "태그 여행");
        assert_eq!(worn_says("", ""), "");
    }

    #[test]
    fn the_windows_say_what_they_are_about() {
        assert_eq!(tagged_items(Some(OsStr::new("a.txt")), 1), "a.txt");
        assert_eq!(tagged_items(None, 1_200), "항목 1,200개");
        assert_eq!(
            tag_says("여행", Spread::Some),
            "태그 여행, 일부 항목에만 있음"
        );
        assert_eq!(
            stickers_over(Said::Label, 3),
            "라벨이나 태그는 항목 100,000개까지 붙일 수 있어 항목 3개는 그대로 두었습니다"
        );
        assert_eq!(label_field(Label::Red), "빨강 라벨의 이름");
    }

    #[test]
    fn a_filter_is_read_as_it_is_spoken() {
        let says = |name| FilteredBy::Label(name).says();
        assert_eq!(says("중요"), "라벨 중요로 거르는 중");
        assert_eq!(says("빨강"), "라벨 빨강으로 거르는 중");
        // After that consonant as after none.
        assert_eq!(says("서울"), "라벨 서울로 거르는 중");
        assert_eq!(says("2027"), "라벨 2027로 거르는 중");
        assert_eq!(says("B6"), "라벨 B6으로 거르는 중");
        assert_eq!(says("URL"), "라벨 URL로 거르는 중");
        assert_eq!(says("PM"), "라벨 PM으로 거르는 중");
        assert_eq!(FilteredBy::Tag("여행").says(), "태그 여행으로 거르는 중");
        assert_eq!(FilteredBy::Tag("여행").chip(), "태그 여행");
        assert_eq!(FilteredBy::Any.chip(), "라벨·태그 있음");
        assert_eq!(filter_menu_item("중요", 1_200), "중요 (1,200)");
    }
}
