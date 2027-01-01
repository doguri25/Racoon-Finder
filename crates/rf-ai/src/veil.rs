//! Who hides names before a text goes, and puts them back when it is answered.
//!
//! Every text of the person's passes a [`Veil`] on its way out, and every answer on its way back. The app's
//! own one, [`NoVeil`], finds nothing. The tools for teachers have one that knows the names of a class: it
//! writes a token such as `Pupil1` in the place of a name.

use std::fmt::Debug;
use std::ops::Range;

/// A token in a covered text. The bytes are those of that text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub at: Range<usize>,
    /// Which one it is: the same in all places where the same stood.
    pub what: u32,
    /// Whether it is certain that it hides a name or a number of somebody.
    pub sure: bool,
    /// Whether the person may let it go as it is. They may not for an ID number.
    pub may_spare: bool,
}

/// A text as it may go.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Covered {
    pub text: String,
    pub spots: Vec<Spot>,
}

/// A text with the names back in it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Lifted {
    pub text: String,
    /// The bytes at its end that may still grow into a token while an answer comes: `Pupil1` of `Pupil10`.
    pub held: usize,
    /// The tokens in it that stand for nothing: the service has made them up.
    pub unknown: usize,
}

tells_nothing!(Covered, Lifted);

/// What was found so far, in all that was covered.
///
/// The first three are of what is certain and covered, and [`sensitive`](Finds::sensitive) may count what
/// stands beside a word that nobody has settled yet. An unsure word that the person called no name counts
/// nowhere.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a finding of its own, and any of them can be there with any other"
)]
pub struct Finds {
    pub pupils: bool,
    pub ids: bool,
    /// Words about health, money or trouble near somebody's name.
    pub sensitive: bool,
    /// Something certain goes as it is, because the person wanted it.
    pub spared: bool,
    /// How many are covered of which the person has not said yet whether they are names.
    pub unclear: u32,
}

/// Hides names. One of them is for one errand: what it has covered it knows how to lift, and only that.
pub trait Veil: Send + Debug {
    fn cover(&mut self, text: &str) -> Covered;
    /// Lets `what` go as it is from now on. `false`: it must stay hidden.
    fn spare(&mut self, what: u32) -> bool;
    /// Takes the unsure `what` for a name.
    fn settle(&mut self, what: u32);
    /// Puts the names back. `is_whole`: nothing comes behind `text` any more, so nothing of it is held.
    fn lift(&self, text: &str, is_whole: bool) -> Lifted;
    fn found(&self) -> Finds;
}

/// Hides nothing and finds nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoVeil;

impl Veil for NoVeil {
    fn cover(&mut self, text: &str) -> Covered {
        Covered {
            text: text.to_owned(),
            spots: Vec::new(),
        }
    }

    fn spare(&mut self, _: u32) -> bool {
        false
    }

    fn settle(&mut self, _: u32) {}

    fn lift(&self, text: &str, _: bool) -> Lifted {
        Lifted {
            text: text.to_owned(),
            ..Lifted::default()
        }
    }

    fn found(&self) -> Finds {
        Finds::default()
    }
}

/// `text` of an answer with the names back in it, or `None` when it has a token that stands for nothing.
/// Half of it would be something else than what was meant.
pub(crate) fn lifted(veil: &dyn Veil, text: &str) -> Option<String> {
    let lifted = veil.lift(text, true);
    (lifted.unknown == 0).then_some(lifted.text)
}

/// The same for a regular expression, in which what comes back is the text that it is: the brackets of
/// `(02) 123` are no group, and the sign of `+82` repeats nothing.
///
/// A veil does not say what it has put where. So the expression is cut at every letter that has a meaning in
/// it. A piece has none then, and one that is in it afterwards has come back.
pub(crate) fn lifted_in_expression(veil: &dyn Veil, text: &str) -> Option<String> {
    let has_meaning = |letter: char| r"\.+*?()|[]{}^$".contains(letter);
    let whole = lifted(veil, text)?;
    let (mut plain, mut expression) = (String::new(), String::new());
    for piece in text.split_inclusive(has_meaning) {
        let words = piece.trim_end_matches(has_meaning);
        let sign = &piece[words.len()..];
        let back = lifted(veil, words)?;
        for letter in back.chars() {
            if has_meaning(letter) {
                expression.push('\\');
            }
            expression.push(letter);
        }
        expression.push_str(sign);
        plain.push_str(&back);
        plain.push_str(sign);
    }
    // A token that has such a letter in itself was cut apart, and stands for nothing then.
    (plain == whole).then_some(expression)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Hides;

    /// Its token has a letter in it that has a meaning in an expression.
    #[derive(Debug)]
    struct Dotted;

    impl Veil for Dotted {
        fn cover(&mut self, text: &str) -> Covered {
            NoVeil.cover(text)
        }

        fn spare(&mut self, _: u32) -> bool {
            false
        }

        fn settle(&mut self, _: u32) {}

        fn lift(&self, text: &str, _: bool) -> Lifted {
            Lifted {
                text: text.replace("P.1", "(02)"),
                ..Lifted::default()
            }
        }

        fn found(&self) -> Finds {
            Finds::default()
        }
    }

    #[test]
    fn a_token_that_is_cut_apart_refuses_the_expression() {
        assert_eq!(lifted(&Dotted, "P.1_").as_deref(), Some("(02)_"));
        assert_eq!(lifted_in_expression(&Dotted, "P.1_"), None);
        assert_eq!(
            lifted_in_expression(&Dotted, "P.2_").as_deref(),
            Some("P.2_")
        );
    }

    #[test]
    fn only_what_comes_back_is_escaped() {
        let veil = Hides::new(&[r"a\.+*?()|[]{}^$-b"]);
        let back = lifted_in_expression(&veil, r"[0-9]+(학생1|\d)$");
        assert_eq!(
            back.as_deref(),
            Some(r"[0-9]+(a\\\.\+\*\?\(\)\|\[\]\{\}\^\$-b|\d)$")
        );
        assert_eq!(
            lifted_in_expression(&NoVeil, r"^(a|b)\.{2}$").as_deref(),
            Some(r"^(a|b)\.{2}$")
        );
    }
}
