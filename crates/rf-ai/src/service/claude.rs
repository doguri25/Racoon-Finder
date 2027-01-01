//! Claude: `/v1/messages` in the version of 2026-10-21 (docs/research/ai/facts-claude.md).

use std::time::Duration;

use rf_core::Secret;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use zeroize::Zeroizing;

use super::{Prompt, Speaks, bearer, schema, written};
use crate::answer::{END_MARK, Heard, Told, read, read_error};
use crate::trouble::{by_status, midway};
use crate::{Model, Trouble, Used};

pub(super) struct Claude;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    max_tokens: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    system: &'a str,
    messages: [Message<'a>; 1],
    output_config: Output<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: &'a str,
}

/// How much it thinks is said here. To ask for no thinking at all is an error at the good model.
#[derive(Serialize)]
struct Output<'a> {
    effort: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<Format>,
}

#[derive(Serialize)]
struct Format {
    r#type: &'static str,
    schema: &'static RawValue,
}

#[derive(Deserialize)]
struct Answered {
    #[serde(default)]
    content: Vec<Block>,
    model: Option<String>,
    stop_reason: Option<String>,
    usage: Option<Usage>,
}

/// A piece of an answer: text, thinking, or something new.
#[derive(Deserialize)]
struct Block {
    r#type: String,
    text: Option<String>,
}

#[derive(Deserialize)]
#[expect(clippy::struct_field_names, reason = "the names of the service")]
struct Usage {
    input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

impl Usage {
    /// This added to what was told before: in a stream the numbers come twice, and each time in all.
    fn with(&self, before: Option<Used>) -> Option<Used> {
        let input = [
            self.input_tokens,
            self.cache_creation_input_tokens,
            self.cache_read_input_tokens,
        ]
        .into_iter()
        .flatten()
        .fold(0, u64::saturating_add);
        let before = before.or((self.input_tokens.is_some()).then(Used::default))?;
        Some(Used {
            input: input.max(before.input),
            output: self.output_tokens.unwrap_or(0).max(before.output),
        })
    }
}

/// Ends the answer for the reason that the service gives.
fn end(told: &mut Told, reason: Option<&str>) -> Result<(), Trouble> {
    match reason {
        Some("end_turn") => {}
        Some("max_tokens" | "model_context_window_exceeded") => told.is_cut = true,
        Some("refusal") => return Err(Trouble::Refused),
        _ => return Err(Trouble::Unusable),
    }
    told.has_ended = true;
    Ok(())
}

/// Which event it is. Nothing else is looked at before that is known.
#[derive(Deserialize)]
struct Kind {
    r#type: Option<String>,
}

#[derive(Deserialize)]
struct Start {
    message: Started,
}

#[derive(Deserialize)]
struct Started {
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct BlockStart {
    content_block: Block,
}

#[derive(Deserialize)]
struct BlockDelta {
    delta: Block,
}

#[derive(Deserialize)]
struct MessageDelta {
    delta: Stop,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Stop {
    stop_reason: Option<String>,
}

#[derive(Deserialize)]
struct Failure {
    error: Said,
}

#[derive(Deserialize)]
struct Said {
    r#type: Option<String>,
    /// Compared with what is known, as some errors have no code of their own, and never kept.
    message: Option<String>,
    details: Option<Details>,
}

#[derive(Deserialize)]
struct Details {
    error_code: Option<String>,
}

impl Said {
    /// What it says, when it is something known.
    fn trouble(&self, after: Option<Duration>) -> Option<Trouble> {
        let code = self
            .details
            .as_ref()
            .and_then(|details| details.error_code.as_deref());
        match code {
            Some("enforced_spend_limit_reached" | "contract_spend_limit_reached") => {
                return Some(Trouble::SpendLimit);
            }
            Some("organization_on_hold") => return Some(Trouble::NoPermission),
            _ => {}
        }
        Some(match self.r#type.as_deref()? {
            "authentication_error" => Trouble::BadKey,
            "permission_error" => Trouble::NoPermission,
            "billing_error" => Trouble::NoCredit,
            "not_found_error" => Trouble::NoModel,
            "request_too_large" => Trouble::TooLarge,
            "rate_limit_error" => Trouble::TooFast { after },
            "overloaded_error" => Trouble::Busy { again: true },
            "timeout_error" => Trouble::Busy { again: false },
            "invalid_request_error" => return self.message.as_deref().and_then(by_words),
            _ => return None,
        })
    }
}

/// The errors that only their words tell apart.
fn by_words(message: &str) -> Option<Trouble> {
    if message.contains("credit balance is too low") {
        Some(Trouble::NoCredit)
    } else if message.starts_with("You have reached your specified API usage limits")
        || message.starts_with("You have reached your specified workspace API usage limits")
    {
        Some(Trouble::SpendLimit)
    } else if message.contains("anthropic-workspace-id") {
        Some(Trouble::KeyScope)
    } else if message.contains("data retention enabled") {
        Some(Trouble::Retention)
    } else {
        None
    }
}

#[derive(Deserialize)]
struct List {
    data: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    lifecycle: Option<String>,
}

impl Speaks for Claude {
    fn headers(&self, key: &Secret) -> Vec<(&'static str, Zeroizing<String>)> {
        let version = Zeroizing::new("2026-10-21".to_owned());
        vec![bearer(key), ("anthropic-version", version)]
    }

    fn path(&self) -> &'static str {
        "/v1/messages"
    }

    fn models_path(&self) -> &'static str {
        "/v1/models?limit=1000"
    }

    fn body(&self, model: &Model, prompt: &Prompt<'_>) -> Vec<u8> {
        written(&Body {
            model: model.id,
            max_tokens: prompt.most_out,
            system: prompt.system,
            messages: [Message {
                role: "user",
                content: prompt.text,
            }],
            output_config: Output {
                effort: model.effort,
                format: prompt.shape.map(|shape| Format {
                    r#type: "json_schema",
                    schema: schema(shape),
                }),
            },
            stream: prompt.streams.then_some(true),
        })
    }

    fn models(&self, body: &[u8]) -> Result<Vec<String>, Trouble> {
        let list: List = read(body)?;
        Ok(list
            .data
            .into_iter()
            .filter(|model| model.lifecycle.as_deref() != Some("retired"))
            .map(|model| model.id)
            .collect())
    }

    fn whole(&self, body: &[u8]) -> Result<Told, Trouble> {
        let answer: Answered = read(body)?;
        let mut told = Told {
            used: answer.usage.and_then(|usage| usage.with(None)),
            by: answer.model,
            ..Told::default()
        };
        for block in answer.content {
            if let ("text", Some(text)) = (block.r#type.as_str(), block.text) {
                told.begin(&text);
            }
        }
        end(&mut told, answer.stop_reason.as_deref())?;
        Ok(told)
    }

    fn event(&self, data: &str, so_far: &mut Told) -> Result<Heard, Trouble> {
        if data.trim() == END_MARK {
            return Ok(Heard::More);
        }
        let data = data.as_bytes();
        let kind: Kind = read(data)?;
        match kind.r#type.as_deref() {
            Some("message_start") => {
                let Start { message } = read(data)?;
                so_far.by = message.model;
                so_far.used = message.usage.and_then(|usage| usage.with(None));
            }
            Some("content_block_start") => {
                let BlockStart { content_block } = read(data)?;
                if let ("text", Some(text)) = (content_block.r#type.as_str(), content_block.text) {
                    so_far.begin(&text);
                }
            }
            Some("content_block_delta") => {
                let BlockDelta { delta } = read(data)?;
                if let ("text_delta", Some(text)) = (delta.r#type.as_str(), delta.text) {
                    so_far.text.push_str(&text);
                }
            }
            Some("message_delta") => {
                let MessageDelta { delta, usage } = read(data)?;
                if let Some(usage) = usage {
                    so_far.used = usage.with(so_far.used);
                }
                if delta.stop_reason.is_some() {
                    end(so_far, delta.stop_reason.as_deref())?;
                }
            }
            Some("message_stop") if so_far.has_ended => return Ok(Heard::Done),
            Some("message_stop") => return Err(Trouble::Broken),
            Some("error") => {
                let said =
                    read_error(data).and_then(|failure: Failure| failure.error.trouble(None));
                return Err(midway(said));
            }
            _ => {}
        }
        Ok(Heard::More)
    }

    fn refusal(&self, status: u16, retry_after: Option<Duration>, body: &[u8]) -> Trouble {
        read_error(body)
            .and_then(|failure: Failure| failure.error.trouble(retry_after))
            .unwrap_or_else(|| by_status(status, retry_after))
    }
}
