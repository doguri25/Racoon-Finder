//! An answer, and how the JSON of a service is read: as the data of a stranger.

use std::fmt;

use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::Value;

use crate::{Model, Shape, Trouble, Used};

/// The longest answer about an error that is read, in bytes. What is longer is a page of something
/// between here and the service.
pub(crate) const LONGEST_ERROR: usize = 64 * 1024;

/// What a service answered, as it came: the letters that nobody sees are still in it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    /// `None`: the service did not say it, or another model answered, whose price is not known.
    pub used: Option<Used>,
    /// The answer had no room to end.
    pub is_cut: bool,
}

/// Without the text: it is about the person's files.
impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Answer")
            .field("used", &self.used)
            .field("is_cut", &self.is_cut)
            .finish_non_exhaustive()
    }
}

/// An answer while it is read.
#[derive(Default)]
pub(crate) struct Told {
    /// All the words so far.
    pub text: String,
    /// Where the last piece of them begins. It alone is the answer when a form was asked for.
    pub last: usize,
    pub used: Option<Used>,
    /// The model that says it answers.
    pub by: Option<String>,
    /// What comes now belongs to the answer, and not to the thinking before it.
    pub in_words: bool,
    /// The service said how the answer ended.
    pub has_ended: bool,
    pub is_cut: bool,
}

impl Told {
    /// Begins a piece of the answer with `text`.
    pub fn begin(&mut self, text: &str) {
        self.last = self.text.len();
        self.text.push_str(text);
    }

    /// The answer to what was asked of `model`.
    pub fn into_answer(mut self, model: &Model, shape: Option<&Shape>) -> Result<Answer, Trouble> {
        if shape.is_some() {
            self.text.drain(..self.last);
        }
        if self.text.trim().is_empty() && !self.is_cut {
            return Err(Trouble::Empty);
        }
        // A service can send a request on to another model when this one is gone. What was used is
        // then not to be told at this model's price.
        let is_by_it = self.by.is_none_or(|by| model.is_named(&by));
        Ok(Answer {
            text: self.text,
            used: self.used.filter(|_| is_by_it),
            is_cut: self.is_cut,
        })
    }
}

/// Whether more of a stream is to come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    More,
    Done,
}

/// What ends the streams of some services. It is no JSON, and nothing waits for it.
pub(crate) const END_MARK: &str = "[DONE]";

/// What stands for a kind of error: a word, or at some addresses the number of the status.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Code {
    Word(String),
    Other(IgnoredAny),
}

impl Code {
    pub fn word(&self) -> Option<&str> {
        match self {
            Self::Word(word) => Some(word),
            Self::Other(_) => None,
        }
    }
}

/// The JSON of an answer. What has another form, is no UTF-8 or is nested too deep is no answer of the
/// service.
pub(crate) fn read<T: DeserializeOwned>(json: &[u8]) -> Result<T, Trouble> {
    serde_json::from_slice(json).map_err(|_| Trouble::Broken)
}

/// Writes in small letters what stands under `keys` of `object`. They are words that the app gave to choose
/// from, and some models write them with a large one at times.
pub(crate) fn small_letters(object: &mut Value, keys: &[&str]) {
    for key in keys {
        if let Some(Value::String(word)) = object.get_mut(*key) {
            word.make_ascii_lowercase();
        }
    }
}

/// The JSON of an error, when it is one.
pub(crate) fn read_error<T: DeserializeOwned>(json: &[u8]) -> Option<T> {
    (json.len() <= LONGEST_ERROR)
        .then(|| read(json).ok())
        .flatten()
}
