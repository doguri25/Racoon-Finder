//! Rules for names in words: the sentence becomes rules of the window that renames many.

use std::ops::RangeInclusive;

use rf_rename::{Act, Letters, MAX_RULES, Part, Place, Rule, Rules};
use serde::Deserialize;
use serde_json::Value;

use crate::answer::small_letters;
use crate::clean::is_line;
use crate::outgoing::{Back, Draft, Fields, Form, Kind, Pen, letters};
use crate::veil::{lifted, lifted_in_expression};
use crate::{Language, Shape, TooMuch, Trouble, Veil, limits};

// What the numbers of a rule can be in the window.
const DIGITS: RangeInclusive<u8> = 1..=20;
/// The most letters into a name.
const FARTHEST: u32 = 4_096;
/// The largest number that is counted from or by.
const LARGEST: u32 = 999_999_999;

const SHAPE: Shape = Shape {
    name: "rules",
    schema: include_str!("schemas/rules.json"),
};

/// What the service is told to do.
const WORDS: &str = include_str!("prompts/rules.txt");

#[derive(Clone, PartialEq, Eq)]
pub struct Wish {
    pub sentence: String,
    /// Names of files with their endings, which the person wants to go along.
    pub examples: Vec<String>,
    pub language: Language,
}

tells_nothing!(Wish);

impl Wish {
    pub(crate) fn fits(&self) -> Result<(), TooMuch> {
        let most = limits::RULES_SENTENCE;
        if letters(&self.sentence) > most {
            return Err(TooMuch::Sentence { most });
        }
        let most = limits::EXAMPLES;
        if self.examples.len() > most {
            return Err(TooMuch::Examples { most });
        }
        Ok(())
    }

    pub(crate) fn write(&self, pen: &mut Pen<'_>) -> Draft {
        let mut asked = Fields::default();
        asked.words("request", pen.sentence(&self.sentence));
        let examples = self.examples.iter().map(|name| {
            let at = pen.put_name(name);
            pen.block(pen.read(&at).to_owned(), at.start, &(at.end..at.end));
            at
        });
        asked.list("examples", examples.collect());
        Draft {
            kind: if self.examples.is_empty() {
                Kind::Sentence
            } else {
                Kind::Names
            },
            system: WORDS.replace("[[language]]", self.language.name()),
            form: Form {
                shape: Some(&SHAPE),
                most_out: limits::FORM_ANSWER,
                streams: false,
            },
            requests: vec![(asked, limits::FORM_GUESS)],
            back: Back::Rules,
        }
    }
}

/// An answer in the form that was asked for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Said {
    rules: Vec<Value>,
}

/// A rule of it. It has the fields of [`Act`], but for the place, which is two of them here.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "lowercase", deny_unknown_fields)]
enum Do {
    Name {
        text: String,
    },
    Replace {
        find: String,
        with: String,
        regex: bool,
        match_case: bool,
        first_only: bool,
        part: Part,
    },
    Number {
        start: u32,
        step: u32,
        digits: u8,
        between: String,
        place: Where,
        at: u32,
        per_folder: bool,
    },
    Insert {
        text: String,
        place: Where,
        at: u32,
    },
    Remove {
        from: u32,
        count: u32,
        back: bool,
    },
    Case {
        to: Letters,
        part: Part,
    },
    Extension {
        to: String,
    },
    Tidy {
        spaces: bool,
        signs: bool,
    },
    Compose {},
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Where {
    Front,
    Back,
    At,
}

/// The rules in `answer`. None at all: it cannot be done with rules.
///
/// One that is not right makes all of them [`Trouble::Unusable`], as the others alone would do something
/// else.
pub(crate) fn read(answer: &str, veil: &dyn Veil) -> Result<Vec<Rule>, Trouble> {
    let said: Said = serde_json::from_str(answer).map_err(|_| Trouble::Unusable)?;
    if said.rules.len() > MAX_RULES {
        return Err(Trouble::Unusable);
    }
    let rules: Option<Vec<Rule>> = said
        .rules
        .into_iter()
        .map(|rule| act(rule, veil).map(Rule::new))
        .collect();
    // Whether the patterns and the templates are any, and no text is too long.
    rules
        .filter(|rules| Rules::new(rules).is_ok())
        .ok_or(Trouble::Unusable)
}

/// What one rule does, when its numbers are those that the window takes.
fn act(mut rule: Value, veil: &dyn Veil) -> Option<Act> {
    small_letters(&mut rule, &["do", "part", "place"]);
    if rule["do"] == "case" {
        small_letters(&mut rule, &["to"]);
    }
    let text = |text: &str| lifted(veil, text).filter(|text| is_line(text));
    let expression = |text: &str| lifted_in_expression(veil, text).filter(|text| is_line(text));
    let far = |number: u32| (number <= FARTHEST).then_some(number);
    let count = |number: u32| (number <= LARGEST).then_some(number);
    let to = |place: Where, at: u32| {
        far(at).map(|at| match place {
            Where::Front => Place::Front,
            Where::Back => Place::Back,
            Where::At => Place::At(at),
        })
    };
    Some(match serde_json::from_value(rule).ok()? {
        Do::Name { text: name } => Act::Name { text: text(&name)? },
        Do::Replace {
            find,
            with,
            regex,
            match_case,
            first_only,
            part,
        } => Act::Replace {
            find: if regex {
                expression(&find)?
            } else {
                text(&find)?
            },
            with: text(&with)?,
            regex,
            match_case,
            first_only,
            part,
        },
        Do::Number {
            start,
            step,
            digits,
            between,
            place,
            at,
            per_folder,
        } => Act::Number {
            start: count(start)?,
            step: count(step)?,
            digits: DIGITS.contains(&digits).then_some(digits)?,
            between: text(&between)?,
            place: to(place, at)?,
            per_folder,
        },
        Do::Insert {
            text: put,
            place,
            at,
        } => Act::Insert {
            text: text(&put)?,
            place: to(place, at)?,
        },
        Do::Remove { from, count, back } => Act::Remove {
            from: far(from).filter(|from| *from > 0)?,
            count: far(count)?,
            back,
        },
        Do::Case { to, part } => Act::Case { to, part },
        // The dot is not a part of it, and is written along at times.
        Do::Extension { to } => Act::Extension {
            to: text(to.strip_prefix('.').unwrap_or(&to))?,
        },
        Do::Tidy { spaces, signs } => Act::Tidy { spaces, signs },
        Do::Compose {} => Act::Compose,
    })
}

#[cfg(test)]
mod tests;
