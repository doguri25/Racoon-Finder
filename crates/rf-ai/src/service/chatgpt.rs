//! `ChatGPT`: `/v1/responses` (docs/research/ai/facts-openai.md).

use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use rf_core::Secret;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use zeroize::Zeroizing;

use super::{Prompt, Speaks, bearer, schema, written};
use crate::answer::{Code, END_MARK, Heard, Told, read, read_error};
use crate::trouble::{by_status, midway};
use crate::{Model, Trouble, Used};

pub(super) struct ChatGpt;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    instructions: &'a str,
    input: [Message<'a>; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<Text>,
    reasoning: Reasoning<'a>,
    max_output_tokens: u32,
    /// Left out, the service keeps the answer.
    store: bool,
    prompt_cache_options: CacheOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: [Input<'a>; 1],
}

#[derive(Serialize)]
struct Input<'a> {
    r#type: &'static str,
    text: &'a str,
}

#[derive(Serialize)]
struct Text {
    format: Format,
}

#[derive(Serialize)]
struct Format {
    r#type: &'static str,
    name: &'static str,
    strict: bool,
    schema: &'static RawValue,
}

#[derive(Serialize)]
struct Reasoning<'a> {
    effort: &'a str,
}

/// `explicit`, without a mark of what to keep: nothing is kept, and nothing is billed for keeping it.
#[derive(Serialize)]
struct CacheOptions {
    mode: &'static str,
}

#[derive(Deserialize)]
struct Answered {
    status: Option<String>,
    error: Option<Said>,
    incomplete_details: Option<Incomplete>,
    model: Option<String>,
    #[serde(default)]
    output: Vec<Item>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Incomplete {
    reason: Option<String>,
}

/// A part of an answer: a message, its thinking, or something new.
#[derive(Deserialize)]
struct Item {
    r#type: String,
    /// `commentary` is said on the way to the answer, `final_answer` is the answer. Often there is none.
    phase: Option<String>,
    content: Option<Vec<Piece>>,
}

#[derive(Deserialize)]
struct Piece {
    r#type: String,
    text: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
}

/// What an error says. Its message is not here on purpose: that of a wrong key repeats parts of the key.
#[derive(Deserialize)]
struct Said {
    code: Option<Code>,
    r#type: Option<String>,
}

#[derive(Deserialize)]
struct Failure {
    error: Said,
}

impl Said {
    /// What it says, when it is something known.
    fn trouble(&self, after: Option<Duration>) -> Option<Trouble> {
        let known = |word: &str| {
            Some(match word {
                "invalid_api_key" => Trouble::BadKey,
                "ip_not_authorized" => Trouble::NoPermission,
                "credit_balance_exhausted" | "billing_not_active" | "insufficient_quota" => {
                    Trouble::NoCredit
                }
                "api_key_spend_limit_exceeded"
                | "project_spend_limit_exceeded"
                | "organization_spend_limit_exceeded"
                | "organization_usage_limit_exceeded" => Trouble::SpendLimit,
                "rate_limit_exceeded" => Trouble::TooFast { after },
                "server_is_overloaded" => Trouble::Busy { again: true },
                "model_not_found" => Trouble::NoModel,
                "context_length_exceeded" => Trouble::TooLong,
                "invalid_prompt"
                | "cyber_policy"
                | "bio_policy"
                | "misalignment_policy_violation" => Trouble::Refused,
                _ => return None,
            })
        };
        let code = self.code.as_ref().and_then(Code::word);
        // `insufficient_quota` can be the type of an error whose code is new.
        code.and_then(known)
            .or_else(|| self.r#type.as_deref().and_then(known))
    }
}

/// What is told by a whole answer, or by the last event of one that streams, which holds all of it.
fn told_by(answer: Answered) -> Result<Told, Trouble> {
    if let Some(error) = answer.error {
        return Err(midway(error.trouble(None)));
    }
    let messages = || answer.output.iter().filter(|item| item.r#type == "message");
    let pieces = |item: &'_ Item| item.content.as_deref().unwrap_or_default().len();
    let has_final = messages().any(|item| item.phase.as_deref() == Some("final_answer"));
    let mut told = Told {
        used: answer.usage.map(|usage| Used {
            input: usage.input_tokens,
            output: usage.output_tokens,
        }),
        by: answer.model.clone(),
        has_ended: true,
        ..Told::default()
    };
    for item in messages().filter(|item| pieces(item) > 0) {
        let is_answer = !has_final || item.phase.as_deref() == Some("final_answer");
        told.begin("");
        for piece in item.content.as_deref().unwrap_or_default() {
            match (piece.r#type.as_str(), &piece.text) {
                ("refusal", _) => return Err(Trouble::Refused),
                ("output_text", Some(text)) if is_answer => told.text.push_str(text),
                _ => {}
            }
        }
    }
    let reason = answer
        .incomplete_details
        .and_then(|incomplete| incomplete.reason);
    match (answer.status.as_deref(), reason.as_deref()) {
        (Some("completed"), _) => {}
        (Some("incomplete"), Some("max_output_tokens")) => told.is_cut = true,
        (Some("incomplete"), Some("content_filter")) => return Err(Trouble::Refused),
        (Some("failed"), _) => return Err(Trouble::Busy { again: false }),
        _ => return Err(Trouble::Unusable),
    }
    Ok(told)
}

/// Which event it is. Nothing else is looked at before that is known.
#[derive(Deserialize)]
struct Kind {
    r#type: Option<String>,
}

#[derive(Deserialize)]
struct Added {
    item: Item,
}

#[derive(Deserialize)]
struct Delta {
    delta: String,
}

#[derive(Deserialize)]
struct Last {
    response: Answered,
}

#[derive(Deserialize)]
struct List {
    data: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    shutdown_date: Option<String>,
}

impl Listed {
    /// Whether it is still there on `today`. A day that cannot be read says nothing.
    fn is_there(&self, today: Date) -> bool {
        self.shutdown_date
            .as_deref()
            .and_then(|day| day.parse::<Date>().ok())
            .is_none_or(|day| day > today)
    }
}

impl Speaks for ChatGpt {
    fn headers(&self, key: &Secret) -> Vec<(&'static str, Zeroizing<String>)> {
        vec![bearer(key)]
    }

    fn path(&self) -> &'static str {
        "/v1/responses"
    }

    fn models_path(&self) -> &'static str {
        "/v1/models"
    }

    fn body(&self, model: &Model, prompt: &Prompt<'_>) -> Vec<u8> {
        written(&Body {
            model: model.id,
            instructions: prompt.system,
            input: [Message {
                role: "user",
                content: [Input {
                    r#type: "input_text",
                    text: prompt.text,
                }],
            }],
            text: prompt.shape.map(|shape| Text {
                format: Format {
                    r#type: "json_schema",
                    name: shape.name,
                    strict: true,
                    schema: schema(shape),
                },
            }),
            reasoning: Reasoning {
                effort: model.effort,
            },
            max_output_tokens: prompt.most_out,
            store: false,
            prompt_cache_options: CacheOptions { mode: "explicit" },
            stream: prompt.streams.then_some(true),
        })
    }

    fn models(&self, body: &[u8]) -> Result<Vec<String>, Trouble> {
        let list: List = read(body)?;
        let today = Timestamp::now().to_zoned(TimeZone::UTC).date();
        Ok(list
            .data
            .into_iter()
            .filter(|model| model.is_there(today))
            .map(|model| model.id)
            .collect())
    }

    fn whole(&self, body: &[u8]) -> Result<Told, Trouble> {
        told_by(read(body)?)
    }

    fn event(&self, data: &str, so_far: &mut Told) -> Result<Heard, Trouble> {
        if data.trim() == END_MARK {
            return Ok(Heard::More);
        }
        let data = data.as_bytes();
        let kind: Kind = read(data)?;
        match kind.r#type.as_deref() {
            Some("response.output_item.added") => {
                let Added { item } = read(data)?;
                so_far.in_words =
                    item.r#type == "message" && item.phase.as_deref() != Some("commentary");
            }
            Some("response.output_text.delta") if so_far.in_words => {
                let Delta { delta } = read(data)?;
                so_far.text.push_str(&delta);
            }
            Some("response.refusal.delta" | "response.refusal.done") => {
                return Err(Trouble::Refused);
            }
            Some("response.completed" | "response.incomplete" | "response.failed") => {
                let Last { response } = read(data)?;
                let mut told = told_by(response)?;
                if told.text.is_empty() {
                    told.text = std::mem::take(&mut so_far.text);
                }
                *so_far = told;
                return Ok(Heard::Done);
            }
            // The fields of the error itself are at the top of the event. They can also be in an `error` of
            // their own, as outside of a stream.
            Some("error") => {
                let inside = read_error(data).and_then(|Failure { error }| error.trouble(None));
                let at_top = || read_error(data).and_then(|said: Said| said.trouble(None));
                return Err(midway(inside.or_else(at_top)));
            }
            // An error in the form that it has outside of a stream.
            None => {
                if let Some(Failure { error }) = read_error(data) {
                    return Err(midway(error.trouble(None)));
                }
            }
            _ => {}
        }
        Ok(Heard::More)
    }

    fn refusal(&self, status: u16, retry_after: Option<Duration>, body: &[u8]) -> Trouble {
        let said = read_error(body).map(|failure: Failure| failure.error);
        let known = said.as_ref().and_then(|said| said.trouble(retry_after));
        match (known, said) {
            (Some(trouble), _) => trouble,
            // A wrong key has a code that is known. Any other error of the service with this status is that
            // of a key which may not do this.
            (None, Some(_)) if status == 401 => Trouble::NoPermission,
            _ => by_status(status, retry_after),
        }
    }
}
