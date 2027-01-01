//! The words of labels and tags (META): what a label is called, and what the filter by them says.

use fluent_bundle::FluentValue;

use super::{LastSound, last_sound};
use crate::i18n::{count, t};
use crate::stickers::Label;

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
