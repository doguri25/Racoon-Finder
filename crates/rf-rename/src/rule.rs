//! What a rule is, as it is edited and kept in the settings.

use serde::{Deserialize, Serialize};

/// The most rules there are in one list.
pub const MAX_RULES: usize = 30;
/// The most letters that a text of a rule has.
pub const MAX_TEXT: usize = 1_000;

/// One step of a list of rules: each takes the name that the one before it gave.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// It is left out while this is `false`.
    pub on: bool,
    #[serde(flatten)]
    pub act: Act,
}

impl Rule {
    pub fn new(act: Act) -> Rule {
        Rule { on: true, act }
    }
}

/// What a rule does to a name. Its texts called a template may have variables in them
/// ([`Variable`](crate::Variable)): `{taken:yyyy-MM-dd}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Act {
    /// The whole name but its extension becomes the template `text`. An empty one leaves it.
    Name { text: String },
    /// Every `find` becomes the template `with`, or only the first one of each name. With `regex`,
    /// `find` is a regular expression, and `$1` in `with` is what its first group found.
    Replace {
        find: String,
        with: String,
        regex: bool,
        match_case: bool,
        first_only: bool,
        part: Part,
    },
    /// Puts a number to the name: `start` for the first item, and `step` more for each one after it,
    /// with zeros before it until it has `digits`. `between` is put between it and the name.
    Number {
        start: u32,
        step: u32,
        digits: u8,
        between: String,
        place: Place,
        /// Starts again in each folder.
        per_folder: bool,
    },
    /// Puts the template `text` to the name.
    Insert { text: String, place: Place },
    /// Takes `count` letters out of the name, from letter number `from` on (the first is 1), counted
    /// from its end with `back`.
    Remove { from: u32, count: u32, back: bool },
    /// Writes the letters large or small.
    Case { to: Letters, part: Part },
    /// Gives a file the extension `to`, which has no dot before it, or none. Folders have none.
    Extension { to: String },
    /// `spaces`: several spaces become one, and those at the ends go. `signs`: what some system takes in
    /// no name (`\ / : * ? " < > |`) becomes `_`, and the dots at the end go.
    Tidy { spaces: bool, signs: bool },
    /// Joins split letters also of a name that the other rules leave as it is.
    Compose,
}

/// Which part of a file's name a rule looks at. The name of a folder is all [`Part::Stem`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Part {
    /// All before the dot of the extension.
    #[default]
    Stem,
    Extension,
    Whole,
}

/// Where something is put to a name, before its extension.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    Front,
    #[default]
    Back,
    /// After so many letters, or at the end of a shorter name.
    At(u32),
}

/// How [`Act::Case`] writes letters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Letters {
    #[default]
    Lower,
    Upper,
    /// The first letter of each word is large.
    Title,
    /// The first letter is large.
    Sentence,
}

/// Why a rule cannot be followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// It is no regular expression.
    BadPattern,
    /// It would take too much memory to match.
    TooComplex,
    /// A text has more than [`MAX_TEXT`] letters.
    TooLong,
    /// `$3` where the expression has fewer groups.
    NoGroup(u32),
    /// A `{` that nothing closes, or a `}` that nothing opens.
    OpenBrace,
    /// There is no variable of this name.
    UnknownVariable(String),
    /// What is after the `:` of this variable cannot be read.
    BadFormat(String),
}
