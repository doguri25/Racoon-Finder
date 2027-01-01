//! The three services: their names and addresses, and how each of them is spoken to.

mod chatgpt;
mod claude;
mod gemini;
#[cfg(test)]
mod tests;

use std::io::{self, Write};
use std::time::Duration;

use rf_core::Secret;
use serde::{Deserialize, Serialize};
use serde_json::ser::Formatter;
use serde_json::value::RawValue;
use zeroize::Zeroizing;

use crate::answer::{Heard, Told};
use crate::{Model, Trouble};

/// Who is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Claude,
    ChatGpt,
    Gemini,
}

/// A page of a service for the browser. No key goes along.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    /// Where somebody who is new begins. It is the page of the keys, which asks to sign in first.
    Join,
    Keys,
    Billing,
    /// Where a limit is set on what may be spent.
    Limits,
}

impl Service {
    pub const ALL: [Service; 3] = [Service::Claude, Service::ChatGpt, Service::Gemini];

    /// How it is called in the settings and in the store of the keys.
    pub fn id(self) -> &'static str {
        match self {
            Service::Claude => "claude",
            Service::ChatGpt => "chatgpt",
            Service::Gemini => "gemini",
        }
    }

    /// Its name for a person, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Service::Claude => "Claude",
            Service::ChatGpt => "ChatGPT",
            Service::Gemini => "Gemini",
        }
    }

    pub fn page(self, page: Page) -> &'static str {
        match (self, page) {
            (Service::Claude, Page::Join | Page::Keys) => {
                "https://platform.claude.com/keys/api-keys"
            }
            (Service::Claude, Page::Billing) => "https://platform.claude.com/spending/billing",
            (Service::Claude, Page::Limits) => "https://platform.claude.com/spending/spend-limits",
            (Service::ChatGpt, Page::Join | Page::Keys) => "https://platform.openai.com/api-keys",
            (Service::ChatGpt, Page::Billing) => {
                "https://platform.openai.com/settings/organization/billing/overview"
            }
            (Service::ChatGpt, Page::Limits) => {
                "https://platform.openai.com/settings/organization/limits"
            }
            (Service::Gemini, Page::Join | Page::Keys) => "https://aistudio.google.com/api-keys",
            (Service::Gemini, Page::Billing | Page::Limits) => {
                "https://ai.google.dev/gemini-api/docs/billing"
            }
        }
    }

    /// The one address that a key of it is sent to. There is no other way to name one.
    #[cfg(any(test, not(feature = "trial")))]
    pub(crate) fn host(self) -> &'static str {
        match self {
            Service::Claude => "https://api.anthropic.com",
            Service::ChatGpt => "https://api.openai.com",
            Service::Gemini => "https://generativelanguage.googleapis.com",
        }
    }

    pub(crate) fn speaks(self) -> &'static dyn Speaks {
        match self {
            Service::Claude => &claude::Claude,
            Service::ChatGpt => &chatgpt::ChatGpt,
            Service::Gemini => &gemini::Gemini,
        }
    }
}

/// The form that an answer must have: a JSON schema under a name. Nothing of the person's may be in it, as
/// the services keep schemas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub name: &'static str,
    pub schema: &'static str,
}

/// What is asked, the same for the three.
#[derive(Clone, Copy)]
pub(crate) struct Prompt<'a> {
    /// What the service is to do, in the app's words.
    pub system: &'a str,
    /// What is of the person.
    pub text: &'a str,
    /// `None`: an answer in words.
    pub shape: Option<&'static Shape>,
    /// The most tokens of the answer, with those of the thinking before it.
    pub most_out: u32,
    /// The answer comes bit by bit.
    pub streams: bool,
}

/// How one service is spoken to: what goes out as bytes, and what comes back, read.
pub(crate) trait Speaks: Sync {
    /// The headers that are its own, the key among them.
    fn headers(&self, key: &Secret) -> Vec<(&'static str, Zeroizing<String>)>;
    fn path(&self) -> &'static str;
    fn models_path(&self) -> &'static str;
    /// The JSON of a question, in ASCII alone and on one line.
    fn body(&self, model: &Model, prompt: &Prompt<'_>) -> Vec<u8>;
    /// The names of the models in the answer to the list of them.
    fn models(&self, body: &[u8]) -> Result<Vec<String>, Trouble>;
    /// A whole answer with the status 200, which says little: it can still be a refusal.
    fn whole(&self, body: &[u8]) -> Result<Told, Trouble>;
    /// The data of one event of an answer that streams.
    fn event(&self, data: &str, so_far: &mut Told) -> Result<Heard, Trouble>;
    /// Why there is no answer, when the status is another than 200.
    fn refusal(&self, status: u16, retry_after: Option<Duration>, body: &[u8]) -> Trouble;
}

/// Writes JSON in ASCII on one line, so that it goes through curl's configuration as it is whatever
/// language the system speaks.
struct Ascii;

impl Formatter for Ascii {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        write_ascii(writer, fragment)
    }

    /// A schema, which is written as it stands in its file. Its line breaks are between its words: those
    /// inside of a text are written as `\n` already.
    fn write_raw_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        for line in fragment.lines() {
            write_ascii(writer, line.trim_start())?;
        }
        Ok(())
    }
}

fn write_ascii<W>(writer: &mut W, text: &str) -> io::Result<()>
where
    W: ?Sized + Write,
{
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| !matches!(c, ' '..='~')) {
        let (plain, odd) = rest.split_at(at);
        writer.write_all(plain.as_bytes())?;
        let mut letters = odd.chars();
        if let Some(letter) = letters.next() {
            for unit in letter.encode_utf16(&mut [0; 2]) {
                write!(writer, "\\u{unit:04x}")?;
            }
        }
        rest = letters.as_str();
    }
    writer.write_all(rest.as_bytes())
}

/// `body` as the bytes that are sent.
fn written(body: &impl Serialize) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut writer = serde_json::Serializer::with_formatter(&mut bytes, Ascii);
    // Nothing in it can fail to be written: it has text and numbers, and goes into memory.
    let _ = body.serialize(&mut writer);
    bytes
}

/// The schema of `shape` as it stands in its file, with its fields in their order: a model writes those of
/// its answer in the same one.
fn schema(shape: &Shape) -> &'static RawValue {
    serde_json::from_str(shape.schema).unwrap_or(RawValue::NULL)
}

/// The header that most of them want the key in.
fn bearer(key: &Secret) -> (&'static str, Zeroizing<String>) {
    let key = key.expose();
    // In one piece at once, as a text that grows leaves what it had behind.
    let mut value = Zeroizing::new(String::with_capacity("Bearer ".len() + key.len()));
    value.push_str("Bearer ");
    value.push_str(key);
    ("authorization", value)
}
