//! Gemini: `/v1/interactions` (docs/research/ai/facts-gemini.md).

use std::time::Duration;

use rf_core::Secret;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use zeroize::Zeroizing;

use super::{Prompt, Speaks, schema, written};
use crate::answer::{Code, END_MARK, Heard, Told, read, read_error};
use crate::trouble::{by_status, midway};
use crate::{Model, Trouble, Used};

pub(super) struct Gemini;

#[derive(Serialize)]
struct Body<'a> {
    model: &'a str,
    /// Left out, the service keeps the answer.
    store: bool,
    #[serde(skip_serializing_if = "str::is_empty")]
    system_instruction: &'a str,
    input: &'a str,
    generation_config: Config<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<Format>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Serialize)]
struct Config<'a> {
    /// Left out, the good model thinks much, and that is billed.
    thinking_level: &'a str,
    max_output_tokens: u32,
}

#[derive(Serialize)]
struct Format {
    r#type: &'static str,
    mime_type: &'static str,
    schema: &'static RawValue,
}

#[derive(Deserialize)]
struct Answered {
    status: Option<String>,
    model: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
    usage: Option<Usage>,
}

/// A step of an answer: what it says, its thinking, or something new.
#[derive(Deserialize)]
struct Step {
    r#type: Option<String>,
    content: Option<Vec<Piece>>,
}

#[derive(Deserialize)]
struct Piece {
    r#type: Option<String>,
    text: Option<String>,
}

impl Piece {
    fn words(&self) -> Option<&str> {
        self.text
            .as_deref()
            .filter(|_| self.r#type.as_deref() == Some("text"))
    }
}

impl Step {
    fn is_answer(&self) -> bool {
        self.r#type.as_deref() == Some("model_output")
    }

    /// Its words, when they are of the answer.
    fn tell(&self, told: &mut Told) {
        if self.is_answer() {
            for piece in self.content.iter().flatten() {
                told.text.push_str(piece.words().unwrap_or_default());
            }
        }
    }
}

#[derive(Deserialize)]
#[expect(clippy::struct_field_names, reason = "the names of the service")]
struct Usage {
    total_input_tokens: Option<u64>,
    total_output_tokens: Option<u64>,
    total_tokens: Option<u64>,
}

impl Usage {
    /// The service does not say whether its thinking is in the output. All but the input is: that is right
    /// either way.
    fn used(&self) -> Option<Used> {
        let input = self.total_input_tokens?;
        let rest = self.total_tokens.map(|all| all.saturating_sub(input));
        Some(Used {
            input,
            output: rest.max(self.total_output_tokens)?,
        })
    }
}

/// Ends the answer by the status that the service gives.
fn end(told: &mut Told, answer: &Answered) -> Result<(), Trouble> {
    match answer.status.as_deref() {
        Some("completed") => {}
        Some("incomplete" | "requires_continuation") => told.is_cut = true,
        Some("failed") => return Err(Trouble::Busy { again: false }),
        _ => return Err(Trouble::Unusable),
    }
    told.has_ended = true;
    told.used = answer.usage.as_ref().and_then(Usage::used);
    told.by = answer.model.clone().or_else(|| told.by.take());
    Ok(())
}

/// Which event it is. Nothing else is looked at before that is known.
#[derive(Deserialize)]
struct Kind {
    event_type: Option<String>,
}

#[derive(Deserialize)]
struct StepStart {
    step: Step,
}

#[derive(Deserialize)]
struct StepDelta {
    delta: Piece,
}

#[derive(Deserialize)]
struct Whole {
    interaction: Answered,
}

#[derive(Deserialize)]
struct Failure {
    error: Said,
}

/// What an error says: in a word at the address for questions, and at that of the list in a number, with
/// the reason beside it. Its message can quote the question and is not read.
#[derive(Deserialize)]
struct Said {
    code: Option<Code>,
    details: Option<Vec<Detail>>,
}

#[derive(Deserialize)]
struct Detail {
    reason: Option<String>,
}

impl Said {
    /// What it says, when it is something known.
    fn trouble(&self, after: Option<Duration>) -> Option<Trouble> {
        let is_bad_key = self
            .details
            .iter()
            .flatten()
            .any(|detail| detail.reason.as_deref() == Some("API_KEY_INVALID"));
        if is_bad_key {
            return Some(Trouble::BadKey);
        }
        Some(match self.code.as_ref().and_then(Code::word)? {
            "authentication" => Trouble::BadKey,
            "permission_denied" => Trouble::NoPermission,
            "failed_precondition" => Trouble::NoBilling,
            "payment_required" => Trouble::NoCredit,
            "quota_exceeded" => Trouble::DayQuota,
            "rate_limit_exceeded" | "too_many_requests" => Trouble::TooFast { after },
            "model_not_found" => Trouble::NoModel,
            "service_unavailable" => Trouble::Busy { again: true },
            "spii" => Trouble::Personal,
            "safety" | "recitation" | "language" | "prohibited_content" | "blocklist"
            | "jailbreak" | "content_blocked" => Trouble::Refused,
            word if word.starts_with("image_") => Trouble::Refused,
            _ => return None,
        })
    }
}

#[derive(Deserialize)]
struct List {
    models: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    name: String,
}

impl Speaks for Gemini {
    fn headers(&self, key: &Secret) -> Vec<(&'static str, Zeroizing<String>)> {
        let key = Zeroizing::new(key.expose().to_owned());
        vec![("x-goog-api-key", key)]
    }

    fn path(&self) -> &'static str {
        "/v1/interactions"
    }

    fn models_path(&self) -> &'static str {
        "/v1/models?pageSize=1000"
    }

    fn body(&self, model: &Model, prompt: &Prompt<'_>) -> Vec<u8> {
        written(&Body {
            model: model.id,
            store: false,
            system_instruction: prompt.system,
            input: prompt.text,
            generation_config: Config {
                thinking_level: model.effort,
                max_output_tokens: prompt.most_out,
            },
            response_format: prompt.shape.map(|shape| Format {
                r#type: "text",
                mime_type: "application/json",
                schema: schema(shape),
            }),
            stream: prompt.streams.then_some(true),
        })
    }

    fn models(&self, body: &[u8]) -> Result<Vec<String>, Trouble> {
        let list: List = read(body)?;
        Ok(list
            .models
            .into_iter()
            .map(|model| match model.name.strip_prefix("models/") {
                Some(id) => id.to_owned(),
                None => model.name,
            })
            .collect())
    }

    fn whole(&self, body: &[u8]) -> Result<Told, Trouble> {
        let answer: Answered = read(body)?;
        let mut told = Told::default();
        for step in &answer.steps {
            step.tell(&mut told);
        }
        end(&mut told, &answer)?;
        Ok(told)
    }

    fn event(&self, data: &str, so_far: &mut Told) -> Result<Heard, Trouble> {
        if data.trim() == END_MARK {
            return Ok(Heard::More);
        }
        let data = data.as_bytes();
        let kind: Kind = read(data)?;
        match kind.event_type.as_deref() {
            Some("interaction.created") => {
                let Whole { interaction } = read(data)?;
                so_far.by = interaction.model;
            }
            Some("step.start") => {
                let StepStart { step } = read(data)?;
                so_far.in_words = step.is_answer();
                // The first words can be in it.
                step.tell(so_far);
            }
            Some("step.delta") if so_far.in_words => {
                let StepDelta { delta } = read(data)?;
                so_far.text.push_str(delta.words().unwrap_or_default());
            }
            // The name of the last event, and no promise: its status says how it ended.
            Some("interaction.completed") => {
                let Whole { interaction } = read(data)?;
                end(so_far, &interaction)?;
                return Ok(Heard::Done);
            }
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
