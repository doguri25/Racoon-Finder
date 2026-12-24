//! A rule as the window edits it: the fields that it has, in the order they show, and what is in them.

use rf_rename::{Act, Letters, Part, Place, Rule};

/// The most digits a number is given.
const MOST_DIGITS: u8 = 20;
/// The most letters into a name that a place or a removal is told.
const FARTHEST: u32 = 4_096;

/// The kinds of rules there are, in the order the window offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    Name,
    Replace,
    Number,
    Insert,
    Remove,
    Case,
    Extension,
    Tidy,
    Compose,
}

impl RuleKind {
    pub const ALL: [RuleKind; 9] = [
        RuleKind::Replace,
        RuleKind::Name,
        RuleKind::Number,
        RuleKind::Insert,
        RuleKind::Remove,
        RuleKind::Case,
        RuleKind::Extension,
        RuleKind::Tidy,
        RuleKind::Compose,
    ];

    pub fn of(act: &Act) -> RuleKind {
        match act {
            Act::Name { .. } => RuleKind::Name,
            Act::Replace { .. } => RuleKind::Replace,
            Act::Number { .. } => RuleKind::Number,
            Act::Insert { .. } => RuleKind::Insert,
            Act::Remove { .. } => RuleKind::Remove,
            Act::Case { .. } => RuleKind::Case,
            Act::Extension { .. } => RuleKind::Extension,
            Act::Tidy { .. } => RuleKind::Tidy,
            Act::Compose => RuleKind::Compose,
        }
    }

    /// A rule of this kind as it starts. One that puts or finds a text changes no name until there is
    /// one; an extension that is empty is none.
    pub fn fresh(self) -> Act {
        match self {
            RuleKind::Name => Act::Name {
                text: String::new(),
            },
            RuleKind::Replace => Act::Replace {
                find: String::new(),
                with: String::new(),
                regex: false,
                match_case: false,
                first_only: false,
                part: Part::Stem,
            },
            RuleKind::Number => Act::Number {
                start: 1,
                step: 1,
                digits: 3,
                between: "_".to_owned(),
                place: Place::Back,
                per_folder: false,
            },
            RuleKind::Insert => Act::Insert {
                text: String::new(),
                place: Place::Front,
            },
            RuleKind::Remove => Act::Remove {
                from: 1,
                count: 0,
                back: false,
            },
            RuleKind::Case => Act::Case {
                to: Letters::Lower,
                part: Part::Whole,
            },
            RuleKind::Extension => Act::Extension { to: String::new() },
            RuleKind::Tidy => Act::Tidy {
                spaces: true,
                signs: true,
            },
            RuleKind::Compose => Act::Compose,
        }
    }
}

/// A field of a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The template of a new name, or of what is put to one.
    Text,
    Find,
    With,
    /// Puts a variable into the template in the field above it.
    Variables,
    /// Which part of the name.
    Part,
    Regex,
    MatchCase,
    FirstOnly,
    Start,
    Step,
    Digits,
    Between,
    /// Where it is put.
    Place,
    /// After how many letters.
    At,
    PerFolder,
    /// Which end is counted from.
    Back,
    From,
    Count,
    /// How the letters are written.
    Letters,
    Extension,
    Spaces,
    Signs,
}

/// What a field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Number,
    Variables,
    /// One of so many.
    Choice(usize),
    Flag,
}

impl Field {
    pub fn kind(self) -> FieldKind {
        match self {
            Field::Text | Field::Find | Field::With | Field::Between | Field::Extension => {
                FieldKind::Text
            }
            Field::Start | Field::Step | Field::Digits | Field::At | Field::From | Field::Count => {
                FieldKind::Number
            }
            Field::Variables => FieldKind::Variables,
            Field::Part | Field::Place => FieldKind::Choice(3),
            Field::Back => FieldKind::Choice(2),
            Field::Letters => FieldKind::Choice(4),
            Field::Regex
            | Field::MatchCase
            | Field::FirstOnly
            | Field::PerFolder
            | Field::Spaces
            | Field::Signs => FieldKind::Flag,
        }
    }

    /// The least and the most that a number field takes.
    fn range(self) -> (u32, u32) {
        match self {
            Field::Digits => (1, MOST_DIGITS.into()),
            Field::From => (1, FARTHEST),
            Field::At | Field::Count => (0, FARTHEST),
            _ => (0, 999_999_999),
        }
    }
}

/// A rule of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub rule: Rule,
    /// The number fields that hold none of their numbers, with their texts. The rule has the last
    /// number that each of them held.
    odd: Vec<(Field, String)>,
}

impl Draft {
    pub fn new(rule: Rule) -> Draft {
        Draft {
            rule,
            odd: Vec::new(),
        }
    }

    pub fn kind(&self) -> RuleKind {
        RuleKind::of(&self.rule.act)
    }

    /// The fields it has now.
    pub fn fields(&self) -> Vec<Field> {
        let mut fields = match &self.rule.act {
            Act::Name { .. } => vec![Field::Text, Field::Variables],
            Act::Replace { .. } => vec![
                Field::Find,
                Field::With,
                Field::Variables,
                Field::Part,
                Field::Regex,
                Field::MatchCase,
                Field::FirstOnly,
            ],
            Act::Number { .. } => vec![
                Field::Start,
                Field::Step,
                Field::Digits,
                Field::Between,
                Field::Place,
                Field::PerFolder,
            ],
            Act::Insert { .. } => vec![Field::Text, Field::Variables, Field::Place],
            Act::Remove { .. } => vec![Field::Back, Field::From, Field::Count],
            Act::Case { .. } => vec![Field::Letters, Field::Part],
            Act::Extension { .. } => vec![Field::Extension],
            Act::Tidy { .. } => vec![Field::Spaces, Field::Signs],
            Act::Compose => Vec::new(),
        };
        if let Act::Number { place, .. } | Act::Insert { place, .. } = &self.rule.act
            && matches!(place, Place::At(_))
            && let Some(at) = fields.iter().position(|field| *field == Field::Place)
        {
            fields.insert(at + 1, Field::At);
        }
        fields
    }

    /// What the text or number field `field` holds.
    pub fn text(&self, field: Field) -> String {
        if let Some((_, text)) = self.odd.iter().find(|(odd, _)| *odd == field) {
            return text.clone();
        }
        match (field, &self.rule.act) {
            (Field::Text, Act::Name { text } | Act::Insert { text, .. })
            | (Field::Find, Act::Replace { find: text, .. })
            | (Field::With, Act::Replace { with: text, .. })
            | (Field::Between, Act::Number { between: text, .. })
            | (Field::Extension, Act::Extension { to: text }) => text.clone(),
            (Field::Digits, Act::Number { digits, .. }) => digits.to_string(),
            (Field::Start, Act::Number { start: number, .. })
            | (Field::Step, Act::Number { step: number, .. })
            | (Field::From, Act::Remove { from: number, .. })
            | (Field::Count, Act::Remove { count: number, .. })
            | (
                Field::At,
                Act::Number {
                    place: Place::At(number),
                    ..
                }
                | Act::Insert {
                    place: Place::At(number),
                    ..
                },
            ) => number.to_string(),
            _ => String::new(),
        }
    }

    /// The text of `field` changed to `text`.
    pub fn set_text(&mut self, field: Field, text: &str) {
        self.odd.retain(|(odd, _)| *odd != field);
        if field.kind() == FieldKind::Number {
            let (least, most) = field.range();
            match text.trim().parse::<u32>() {
                Ok(number) if (least..=most).contains(&number) => self.set_number(field, number),
                _ => self.odd.push((field, text.to_owned())),
            }
            return;
        }
        match (field, &mut self.rule.act) {
            (Field::Text, Act::Name { text: held } | Act::Insert { text: held, .. })
            | (Field::Find, Act::Replace { find: held, .. })
            | (Field::With, Act::Replace { with: held, .. })
            | (Field::Between, Act::Number { between: held, .. })
            | (Field::Extension, Act::Extension { to: held }) => text.clone_into(held),
            _ => {}
        }
    }

    fn set_number(&mut self, field: Field, number: u32) {
        match (field, &mut self.rule.act) {
            (Field::Digits, Act::Number { digits, .. }) => {
                *digits = u8::try_from(number).unwrap_or(MOST_DIGITS);
            }
            (Field::Start, Act::Number { start: held, .. })
            | (Field::Step, Act::Number { step: held, .. })
            | (Field::From, Act::Remove { from: held, .. })
            | (Field::Count, Act::Remove { count: held, .. })
            | (
                Field::At,
                Act::Number {
                    place: Place::At(held),
                    ..
                }
                | Act::Insert {
                    place: Place::At(held),
                    ..
                },
            ) => *held = number,
            _ => {}
        }
    }

    /// Whether the number field `field` holds none of its numbers.
    pub fn is_odd(&self, field: Field) -> bool {
        self.odd.iter().any(|(odd, _)| *odd == field)
    }

    /// The first number field that holds none of its numbers, with the least and the most it takes.
    pub fn odd(&self) -> Option<(Field, u32, u32)> {
        let shown = self.fields();
        let odd = shown.into_iter().find(|field| self.is_odd(*field))?;
        let (least, most) = odd.range();
        Some((odd, least, most))
    }

    /// Which of the choices of `field` is taken.
    pub fn choice(&self, field: Field) -> usize {
        match (field, &self.rule.act) {
            (Field::Part, Act::Replace { part, .. } | Act::Case { part, .. }) => match part {
                Part::Stem => 0,
                Part::Extension => 1,
                Part::Whole => 2,
            },
            (Field::Place, Act::Number { place, .. } | Act::Insert { place, .. }) => match place {
                Place::Front => 0,
                Place::Back => 1,
                Place::At(_) => 2,
            },
            (Field::Back, Act::Remove { back, .. }) => usize::from(*back),
            (Field::Letters, Act::Case { to, .. }) => match to {
                Letters::Lower => 0,
                Letters::Upper => 1,
                Letters::Title => 2,
                Letters::Sentence => 3,
            },
            _ => 0,
        }
    }

    /// Takes choice `at` of `field`, or the last there is.
    pub fn choose(&mut self, field: Field, at: usize) {
        match (field, &mut self.rule.act) {
            (Field::Part, Act::Replace { part, .. } | Act::Case { part, .. }) => {
                *part = match at {
                    0 => Part::Stem,
                    1 => Part::Extension,
                    _ => Part::Whole,
                };
            }
            (Field::Place, Act::Number { place, .. } | Act::Insert { place, .. }) => {
                *place = match (at, *place) {
                    (0, _) => Place::Front,
                    (1, _) => Place::Back,
                    (_, Place::At(at)) => Place::At(at),
                    _ => Place::At(1),
                };
                self.odd.retain(|(odd, _)| *odd != Field::At);
            }
            (Field::Back, Act::Remove { back, .. }) => *back = at != 0,
            (Field::Letters, Act::Case { to, .. }) => {
                *to = match at {
                    0 => Letters::Lower,
                    1 => Letters::Upper,
                    2 => Letters::Title,
                    _ => Letters::Sentence,
                };
            }
            _ => {}
        }
    }

    /// Whether the box `field` is on.
    pub fn is_on(&self, field: Field) -> bool {
        match (field, &self.rule.act) {
            (Field::Regex, Act::Replace { regex: on, .. })
            | (Field::MatchCase, Act::Replace { match_case: on, .. })
            | (Field::FirstOnly, Act::Replace { first_only: on, .. })
            | (Field::PerFolder, Act::Number { per_folder: on, .. })
            | (Field::Spaces, Act::Tidy { spaces: on, .. })
            | (Field::Signs, Act::Tidy { signs: on, .. }) => *on,
            _ => false,
        }
    }

    /// Turns the box `field` on or off.
    pub fn flip(&mut self, field: Field) {
        match (field, &mut self.rule.act) {
            (Field::Regex, Act::Replace { regex: on, .. })
            | (Field::MatchCase, Act::Replace { match_case: on, .. })
            | (Field::FirstOnly, Act::Replace { first_only: on, .. })
            | (Field::PerFolder, Act::Number { per_folder: on, .. })
            | (Field::Spaces, Act::Tidy { spaces: on, .. })
            | (Field::Signs, Act::Tidy { signs: on, .. }) => *on = !*on,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(kind: RuleKind) -> Draft {
        Draft::new(Rule::new(kind.fresh()))
    }

    #[test]
    fn every_field_of_every_kind_holds_what_it_is_given() {
        for kind in RuleKind::ALL {
            let mut draft = draft(kind);
            assert_eq!(draft.kind(), kind);
            if draft.fields().contains(&Field::Place) {
                draft.choose(Field::Place, 2);
                assert!(draft.fields().contains(&Field::At));
            }
            for field in draft.fields() {
                match field.kind() {
                    FieldKind::Text => {
                        draft.set_text(field, "한글 $1");
                        assert_eq!(draft.text(field), "한글 $1", "{field:?}");
                    }
                    FieldKind::Number => {
                        draft.set_text(field, " 7 ");
                        assert_eq!(draft.text(field), "7", "{field:?}");
                    }
                    FieldKind::Choice(count) => {
                        // The last place is the one with a number of its own, whose field follows.
                        for at in 0..count {
                            draft.choose(field, at);
                            assert_eq!(draft.choice(field), at, "{field:?}");
                        }
                    }
                    FieldKind::Flag => {
                        let before = draft.is_on(field);
                        draft.flip(field);
                        assert_ne!(draft.is_on(field), before, "{field:?}");
                    }
                    FieldKind::Variables => assert_eq!(draft.text(field), ""),
                }
            }
        }
    }

    #[test]
    fn a_number_field_keeps_what_is_no_number_and_says_so() {
        let mut draft = draft(RuleKind::Number);
        for text in ["", "a", "-1", "0", "21", "1.5", "99999999999999999999"] {
            draft.set_text(Field::Digits, text);
            assert_eq!(draft.text(Field::Digits), text);
            assert!(draft.is_odd(Field::Digits), "{text}");
            assert_eq!(draft.odd(), Some((Field::Digits, 1, 20)));
            assert!(matches!(draft.rule.act, Act::Number { digits: 3, .. }));
        }
        draft.set_text(Field::Digits, "2");
        assert!(draft.odd().is_none());
        assert!(matches!(draft.rule.act, Act::Number { digits: 2, .. }));
    }

    #[test]
    fn a_place_that_is_left_takes_its_odd_number_along() {
        let mut draft = draft(RuleKind::Insert);
        draft.choose(Field::Place, 2);
        draft.set_text(Field::At, "x");
        assert!(draft.odd().is_some());
        draft.choose(Field::Place, 0);
        assert!(draft.odd().is_none());
        assert!(!draft.fields().contains(&Field::At));
    }

    /// What a new rule does before anything is written in it.
    #[test]
    fn a_new_rule_that_asks_for_a_text_changes_nothing_yet() {
        use rf_rename::{Item, Outcome, Rules};
        for kind in [
            RuleKind::Name,
            RuleKind::Replace,
            RuleKind::Insert,
            RuleKind::Remove,
        ] {
            let rules = Rules::new(&[draft(kind).rule]).unwrap();
            let item = Item {
                name: "a.txt".as_ref(),
                is_dir: false,
                folder: 0,
                parent: "",
                modified: None,
                created: None,
                facts: None,
            };
            assert_eq!(rules.apply([item], || false), [Outcome::Same], "{kind:?}");
        }
    }
}
