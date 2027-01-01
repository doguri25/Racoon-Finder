//! How much is sent and how long an answer may be. Text is counted in letters (`char`s).

/// The sentence that becomes the conditions of a search.
pub const FIND_SENTENCE: usize = 500;

/// The sentence that becomes rules for names, and the one that says what names by contents are to be like.
pub const RULES_SENTENCE: usize = 1_000;
/// The names that go along with it as examples.
pub const EXAMPLES: usize = 5;

/// The files that are named by their contents at a time.
pub const NAMES_FILES: usize = 50;
/// What goes of each of them.
pub const NAMES_LETTERS: usize = 3_000;
/// The files of one request.
pub const NAMES_AT_ONCE: usize = 10;

pub const QUESTION_FILES: usize = 5;
/// The question that the person writes.
pub const QUESTION_SENTENCE: usize = 2_000;
/// The text of all files of a question together.
pub const QUESTION_LETTERS: usize = 80_000;
/// The same for a translation, whose answer is as long as the text.
pub const TRANSLATION_LETTERS: usize = 20_000;

// The most tokens of an answer, with those of the thinking before it.
pub(crate) const FORM_ANSWER: u32 = 4_096;
pub(crate) const NAMES_ANSWER: u32 = 8_192;
pub(crate) const QUESTION_ANSWER: u32 = 8_192;
/// As long as this only because it streams: a service hangs up when it says nothing for so long.
pub(crate) const TRANSLATION_ANSWER: u32 = 32_000;

// How long an answer will be about, in tokens. Nobody can know it before.
pub(crate) const FORM_GUESS: u64 = 300;
/// For each name.
pub(crate) const NAME_GUESS: u64 = 60;
pub(crate) const QUESTION_GUESS: u64 = 1_000;

/// What a service adds to a request of its own, in tokens: the marks around its parts.
pub(crate) const FRAME: u64 = 200;
