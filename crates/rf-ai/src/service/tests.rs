//! What the three have in common, looked at in each of them with the answers of `fixtures`.

use serde_json::{Value, json};

use super::*;
use crate::{Answer, Grade, Trouble, Used, model};

/// A key of no service.
const KEY: &str = "TEST-0123456789abcdef";

const SHAPE: Shape = Shape {
    name: "names",
    schema: include_str!("../fixtures/schema.json"),
};

/// What the tests know of a service.
struct Known {
    service: Service,
    /// An answer, its words and what it used.
    whole: &'static str,
    words: &'static str,
    used: (u64, u64),
    cut: &'static str,
    cut_words: &'static str,
    /// Answers with the status 200 that decline.
    declined: &'static [&'static str],
    stream: &'static str,
    stream_words: &'static str,
    stream_used: (u64, u64),
    /// The name of the event that ends a stream.
    end: &'static str,
    /// Events of a stream that end it otherwise.
    ends: &'static [(&'static str, Result<bool, Trouble>)],
    errors: &'static str,
    models: &'static str,
    listed: &'static [&'static str],
}

fn known() -> [Known; 3] {
    [claude_known(), chatgpt_known(), gemini_known()]
}

fn claude_known() -> Known {
    Known {
        service: Service::Claude,
        whole: include_str!("../fixtures/claude-ok.json"),
        words: r#"{"names":[{"id":1,"name":"03-02 report.pdf"}]}"#,
        used: (2_095, 503),
        cut: include_str!("../fixtures/claude-cut.json"),
        cut_words: r#"{"names":[{"id":1,"na"#,
        declined: &[include_str!("../fixtures/claude-refused.json")],
        stream: include_str!("../fixtures/claude-stream.txt"),
        stream_words: "Hello",
        stream_used: (25, 15),
        end: "message_stop",
        ends: &[
            (
                r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_sequence":null,"stop_details":{"type":"refusal","category":"cyber","explanation":"LEAK"}},"usage":{"output_tokens":18}}"#,
                Err(Trouble::Refused),
            ),
            (
                r#"{"type":"error","error":{"type":"overloaded_error","message":"LEAK"}}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"type":"error","error":{"type":"of_a_new_kind","message":"LEAK"}}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
                Err(Trouble::Unusable),
            ),
            // The end without the reason for it.
            (r#"{"type":"message_stop"}"#, Err(Trouble::Broken)),
        ],
        errors: include_str!("../fixtures/claude-errors.json"),
        models: include_str!("../fixtures/claude-models.json"),
        listed: &["claude-opus-5-6"],
    }
}

fn chatgpt_known() -> Known {
    Known {
        service: Service::ChatGpt,
        whole: include_str!("../fixtures/chatgpt-ok.json"),
        words: r#"{"items":[{"id":1,"new_name":"2027-01-01 report.docx"}]}"#,
        used: (120, 64),
        cut: include_str!("../fixtures/chatgpt-cut.json"),
        cut_words: r#"{"items":[{"id":1,"new_na"#,
        declined: &[
            include_str!("../fixtures/chatgpt-refused.json"),
            include_str!("../fixtures/chatgpt-filtered.json"),
        ],
        stream: include_str!("../fixtures/chatgpt-stream.txt"),
        stream_words: "Hi there",
        stream_used: (37, 11),
        end: "response.completed",
        ends: &[
            (
                r#"{"type":"response.incomplete","sequence_number":9,"response":{"id":"resp_test_s","object":"response","status":"incomplete","error":null,"incomplete_details":{"reason":"max_output_tokens"},"output":[],"usage":null}}"#,
                Ok(true),
            ),
            (
                r#"{"type":"response.failed","sequence_number":9,"response":{"id":"resp_test_s","object":"response","status":"failed","error":{"code":"server_error","message":"LEAK"},"incomplete_details":null,"output":[],"usage":null}}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"type":"error","sequence_number":9,"code":"server_error","message":"LEAK","param":null}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"type":"error","code":"credit_balance_exhausted","message":"LEAK"}"#,
                Err(Trouble::NoCredit),
            ),
            (
                r#"{"error":{"code":"rate_limit_exceeded","message":"LEAK"}}"#,
                Err(Trouble::TooFast { after: None }),
            ),
            // Both at once: what it is, and the error in the form that it has outside of a stream.
            (
                r#"{"type":"error","error":{"type":"invalid_request_error","code":"context_length_exceeded","message":"LEAK"}}"#,
                Err(Trouble::TooLong),
            ),
            (
                r#"{"type":"error","code":"credit_balance_exhausted","message":"LEAK","error":{"message":"LEAK"}}"#,
                Err(Trouble::NoCredit),
            ),
            (
                r#"{"type":"error","error":{"code":"of_a_new_kind","message":"LEAK"}}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"type":"response.failed","response":{"status":"failed","error":{"code":"bio_policy","message":"LEAK"},"output":[]}}"#,
                Err(Trouble::Refused),
            ),
            (
                r#"{"type":"response.refusal.delta","sequence_number":4,"item_id":"msg_test_s","output_index":0,"content_index":0,"delta":"I'm sorry"}"#,
                Err(Trouble::Refused),
            ),
            (
                r#"{"type":"response.refusal.done","sequence_number":5,"item_id":"msg_test_s","output_index":0,"content_index":0,"refusal":"LEAK"}"#,
                Err(Trouble::Refused),
            ),
        ],
        errors: include_str!("../fixtures/chatgpt-errors.json"),
        models: include_str!("../fixtures/chatgpt-models.json"),
        listed: &["gpt-6.2-sol", "gpt-6-luna", "gpt-4o-mini"],
    }
}

fn gemini_known() -> Known {
    Known {
        service: Service::Gemini,
        whole: include_str!("../fixtures/gemini-names.json"),
        words: r#"{"items":[{"id":1,"new_name":"가정통신문"}]}"#,
        used: (120, 18),
        cut: include_str!("../fixtures/gemini-cut.json"),
        cut_words: r#"{"items":[{"id":1,"new_na"#,
        // Here to decline is an error with the status 400.
        declined: &[],
        stream: include_str!("../fixtures/gemini-stream.txt"),
        stream_words: "AI ",
        stream_used: (10, 5),
        end: "interaction.completed",
        ends: &[
            (
                r#"{"interaction":{"id":"v1_TEST","status":"incomplete"},"event_type":"interaction.completed"}"#,
                Ok(true),
            ),
            (
                r#"{"interaction":{"id":"v1_TEST","status":"failed"},"event_type":"interaction.completed"}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"interaction":{"id":"v1_TEST","status":"of_a_new_kind"},"event_type":"interaction.completed"}"#,
                Err(Trouble::Unusable),
            ),
            (
                r#"{"error":{"message":"LEAK","code":"gateway_timeout"},"event_type":"error"}"#,
                Err(Trouble::Busy { again: false }),
            ),
            (
                r#"{"error":{"message":"LEAK","code":"spii"},"event_type":"error"}"#,
                Err(Trouble::Personal),
            ),
        ],
        errors: include_str!("../fixtures/gemini-errors.json"),
        models: include_str!("../fixtures/gemini-models.json"),
        listed: &["gemini-3.5-flash-lite"],
    }
}

fn key() -> Secret {
    Secret::new(KEY.to_owned())
}

fn good(service: Service) -> &'static Model {
    model(service, Grade::Good, false).expect("a model")
}

fn prompt(shape: Option<&'static Shape>) -> Prompt<'static> {
    Prompt {
        system: "You name files.",
        text: "보고서 \u{2028} 😀 \"a\\b\"\nq",
        shape,
        most_out: 8_192,
        streams: shape.is_none(),
    }
}

/// The whole answer `body` to a question without a form.
fn read(service: Service, body: &str) -> Result<Answer, Trouble> {
    read_by(service, body, None)
}

/// `body`, asked of the model that it says it is of.
fn read_by(service: Service, body: &str, shape: Option<&Shape>) -> Result<Answer, Trouble> {
    let asked = model(service, Grade::Cheap, false)
        .filter(|cheap| body.contains(cheap.id))
        .unwrap_or_else(|| good(service));
    service
        .speaks()
        .whole(body.as_bytes())?
        .into_answer(asked, shape)
}

/// What each event of `stream` says.
fn datas(stream: &str) -> Vec<&str> {
    stream
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect()
}

/// Reads events one after the other, and gives what was told and whether it came to its end.
fn hear<'a>(
    service: Service,
    datas: impl IntoIterator<Item = &'a str>,
) -> Result<(Told, Heard), Trouble> {
    let mut told = Told::default();
    let mut heard = Heard::More;
    for data in datas {
        assert_eq!(heard, Heard::More, "an event after the last: {data}");
        heard = service.speaks().event(data, &mut told)?;
    }
    Ok((told, heard))
}

fn body_of(service: Service, grade: Grade, prompt: &Prompt<'_>) -> Vec<u8> {
    let model = model(service, grade, false).expect("a model");
    service.speaks().body(model, prompt)
}

#[test]
fn a_service_is_known_by_its_id() {
    for (service, id, name) in [
        (Service::Claude, "claude", "Claude"),
        (Service::ChatGpt, "chatgpt", "ChatGPT"),
        (Service::Gemini, "gemini", "Gemini"),
    ] {
        assert_eq!((service.id(), service.name()), (id, name));
        assert_eq!(
            serde_json::to_string(&service).expect("json"),
            format!("\"{id}\"")
        );
        assert_eq!(
            serde_json::from_str::<Service>(&format!("\"{id}\"")).expect("a service"),
            service
        );
    }
}

/// The whole of each body, so that nothing goes along that nobody meant to send.
#[test]
fn a_request_is_what_was_agreed() {
    let schema: Value = serde_json::from_str(SHAPE.schema).expect("a schema");
    let text = prompt(None).text;
    for (service, shaped, plain) in [
        (
            Service::Claude,
            json!({
                "model": "claude-opus-5-6",
                "max_tokens": 8192,
                "system": "You name files.",
                "messages": [{"role": "user", "content": text}],
                "output_config": {
                    "effort": "low",
                    "format": {"type": "json_schema", "schema": schema},
                },
            }),
            json!({
                "model": "claude-haiku-5-5",
                "max_tokens": 8192,
                "system": "You name files.",
                "messages": [{"role": "user", "content": text}],
                "output_config": {"effort": "low"},
                "stream": true,
            }),
        ),
        (
            Service::ChatGpt,
            json!({
                "model": "gpt-6.2-sol",
                "instructions": "You name files.",
                "input": [{
                    "role": "user",
                    "content": [{"type": "input_text", "text": text}],
                }],
                "text": {"format": {
                    "type": "json_schema",
                    "name": "names",
                    "strict": true,
                    "schema": schema,
                }},
                "reasoning": {"effort": "low"},
                "max_output_tokens": 8192,
                "store": false,
                "prompt_cache_options": {"mode": "explicit"},
            }),
            json!({
                "model": "gpt-6-luna",
                "instructions": "You name files.",
                "input": [{
                    "role": "user",
                    "content": [{"type": "input_text", "text": text}],
                }],
                "reasoning": {"effort": "none"},
                "max_output_tokens": 8192,
                "store": false,
                "prompt_cache_options": {"mode": "explicit"},
                "stream": true,
            }),
        ),
        (
            Service::Gemini,
            json!({
                "model": "gemini-helium",
                "store": false,
                "system_instruction": "You name files.",
                "input": text,
                "generation_config": {"thinking_level": "low", "max_output_tokens": 8192},
                "response_format": {
                    "type": "text",
                    "mime_type": "application/json",
                    "schema": schema,
                },
            }),
            json!({
                "model": "gemini-3.5-flash-lite",
                "store": false,
                "system_instruction": "You name files.",
                "input": text,
                "generation_config": {"thinking_level": "minimal", "max_output_tokens": 8192},
                "stream": true,
            }),
        ),
    ] {
        for (grade, shape, agreed) in [
            (Grade::Good, Some(&SHAPE), shaped),
            (Grade::Cheap, None, plain),
        ] {
            let body = body_of(service, grade, &prompt(shape));
            let sent: Value = serde_json::from_slice(&body).expect("json");
            assert_eq!(sent, agreed, "{}", service.id());
        }
    }
}

#[test]
fn a_request_goes_where_it_belongs() {
    for (service, path, models, headers) in [
        (
            Service::Claude,
            "/v1/messages",
            "/v1/models?limit=1000",
            vec![
                ("authorization", format!("Bearer {KEY}")),
                ("anthropic-version", "2026-10-21".to_owned()),
            ],
        ),
        (
            Service::ChatGpt,
            "/v1/responses",
            "/v1/models",
            vec![("authorization", format!("Bearer {KEY}"))],
        ),
        (
            Service::Gemini,
            "/v1/interactions",
            "/v1/models?pageSize=1000",
            vec![("x-goog-api-key", KEY.to_owned())],
        ),
    ] {
        let speaks = service.speaks();
        assert_eq!((speaks.path(), speaks.models_path()), (path, models));
        let sent: Vec<(&str, String)> = speaks
            .headers(&key())
            .into_iter()
            .map(|(name, value)| (name, value.to_string()))
            .collect();
        assert_eq!(sent, headers);
    }
}

/// A question without words for the service to follow has no empty field for them.
#[test]
fn nothing_empty_is_sent() {
    let bare = Prompt {
        system: "",
        ..prompt(None)
    };
    for service in Service::ALL {
        let sent: Value =
            serde_json::from_slice(&body_of(service, Grade::Good, &bare)).expect("json");
        for field in ["system", "instructions", "system_instruction"] {
            assert_eq!(sent.get(field), None, "{}", service.id());
        }
    }
}

#[test]
fn a_body_is_ascii_alone() {
    for service in Service::ALL {
        for shape in [None, Some(&SHAPE)] {
            let body = body_of(service, Grade::Good, &prompt(shape));
            assert_ne!(body, b"null");
            let odd = body.iter().find(|byte| !(0x20..0x7f).contains(*byte));
            assert_eq!(odd, None, "{}", service.id());
        }
    }
}

/// A model writes the fields of an answer in the order of the schema.
#[test]
fn a_schema_keeps_the_order_of_its_fields() {
    for service in Service::ALL {
        let body = body_of(service, Grade::Good, &prompt(Some(&SHAPE)));
        let body = String::from_utf8(body).expect("text");
        let at = |word: &str| {
            body.find(word)
                .unwrap_or_else(|| panic!("no {word} at {}", service.id()))
        };
        assert!(at("\"stem\"") < at("\"id\""), "{}", service.id());
    }
}

#[test]
fn a_body_never_holds_the_key() {
    for service in Service::ALL {
        let headers = service.speaks().headers(&key());
        assert!(headers.iter().any(|(_, value)| value.contains(KEY)));
        for shape in [None, Some(&SHAPE)] {
            let body = body_of(service, Grade::Good, &prompt(shape));
            let body = String::from_utf8(body).expect("text");
            assert!(body.contains("8192"), "{}", service.id());
            assert!(!body.contains("TEST-"), "{}", service.id());
        }
    }
}

#[test]
fn an_answer_is_read() {
    for it in known() {
        let (input, output) = it.used;
        assert_eq!(
            read(it.service, it.whole),
            Ok(Answer {
                text: it.words.to_owned(),
                used: Some(Used { input, output }),
                is_cut: false,
            }),
            "{}",
            it.service.id()
        );
    }
}

/// The words of its thinking are no part of an answer.
#[test]
fn thinking_is_passed_over() {
    let claude = read(
        Service::Claude,
        include_str!("../fixtures/claude-thought.json"),
    )
    .expect("an answer");
    assert_eq!(claude.text, r#"{"names":[]}"#);
    let gemini = Service::Gemini
        .speaks()
        .whole(include_bytes!("../fixtures/gemini-ok.json"))
        .expect("an answer");
    assert_eq!(gemini.text, "Hello!");
    assert_eq!(
        gemini.used,
        Some(Used {
            input: 2,
            output: 9
        })
    );
    // What ChatGPT says before its answer is marked as such.
    let chatgpt = read(
        Service::ChatGpt,
        r#"{"status":"completed","output":[
            {"type":"message","phase":"commentary","content":[{"type":"output_text","text":"Let me see."}]},
            {"type":"message","phase":"final_answer","content":[{"type":"output_text","text":"Yes."}]}]}"#,
    );
    assert_eq!(chatgpt.expect("an answer").text, "Yes.");
}

/// Of several pieces all are the answer to a question, and the last one is the JSON of a proposal.
#[test]
fn the_last_piece_is_the_one_with_a_form() {
    let body = r#"{"content":[{"type":"text","text":"Here: "},{"type":"new","x":{}},
        {"type":"text","text":"{}"}],"stop_reason":"end_turn"}"#;
    let text = |shape| {
        read_by(Service::Claude, body, shape)
            .expect("an answer")
            .text
    };
    assert_eq!(text(None), "Here: {}");
    assert_eq!(text(Some(&SHAPE)), "{}");
}

#[test]
fn a_cut_answer_says_so() {
    for it in known() {
        let answer = read(it.service, it.cut).expect("the part that came");
        assert!(answer.is_cut, "{}", it.service.id());
        assert_eq!(answer.text, it.cut_words);
    }
    // All of the room went into the thinking: still cut, and not empty.
    let all_thought = read(
        Service::Gemini,
        r#"{"status":"incomplete","steps":[{"type":"thought"}]}"#,
    );
    assert!(all_thought.expect("nothing, but cut").is_cut);
}

#[test]
fn a_refusal_is_no_answer() {
    for it in known() {
        for body in it.declined {
            assert_eq!(read(it.service, body), Err(Trouble::Refused));
        }
    }
}

#[test]
fn an_answer_that_is_none_has_its_kind() {
    for (service, body, kind) in [
        (
            Service::ChatGpt,
            include_str!("../fixtures/chatgpt-failed.json"),
            Trouble::Busy { again: false },
        ),
        (
            Service::ChatGpt,
            r#"{"status":"failed","error":{"code":"bio_policy","message":"x"},"output":[]}"#,
            Trouble::Refused,
        ),
        (
            Service::ChatGpt,
            r#"{"status":"failed","error":{"code":"misalignment_policy_violation","message":"x"},"output":[]}"#,
            Trouble::Refused,
        ),
        (
            Service::ChatGpt,
            r#"{"status":"in_progress","output":[]}"#,
            Trouble::Unusable,
        ),
        (
            Service::Claude,
            r#"{"content":[],"stop_reason":"schema_enforcement_failed"}"#,
            Trouble::Unusable,
        ),
        (
            Service::Claude,
            r#"{"content":[{"type":"text","text":"a"}]}"#,
            Trouble::Unusable,
        ),
        (
            Service::Claude,
            r#"{"content":[{"type":"text","text":" \n"}],"stop_reason":"end_turn"}"#,
            Trouble::Empty,
        ),
        (
            Service::Gemini,
            r#"{"status":"completed","steps":[]}"#,
            Trouble::Empty,
        ),
        (
            Service::Gemini,
            r#"{"status":"cancelled","steps":[]}"#,
            Trouble::Unusable,
        ),
    ] {
        assert_eq!(read(service, body), Err(kind), "{body}");
    }
}

/// What a stranger can send in the place of an answer.
#[test]
fn what_is_no_answer_is_broken() {
    let deep = "[".repeat(1_000_000);
    let deep_field = format!("{{\"status\":\"completed\",\"steps\":{deep}");
    let deep_unknown = format!("{{\"new\":{deep}");
    for service in Service::ALL {
        for body in [
            b"".as_slice(),
            b"null",
            b"<html>LEAK</html>",
            b"{\"content\":[{\"type\":\"text\",\"text\":\"a",
            b"{\"model\":\"\xff\xfe\",\"status\":\"completed\",\"stop_reason\":\"end_turn\"}",
            deep.as_bytes(),
            deep_field.as_bytes(),
            deep_unknown.as_bytes(),
        ] {
            let broken = service.speaks().whole(body).err();
            assert_eq!(broken, Some(Trouble::Broken), "{}", service.id());
            let refusal = service.speaks().refusal(500, None, body);
            assert_eq!(refusal, Trouble::Busy { again: false });
            assert_eq!(
                service.speaks().models(body).err(),
                Some(Trouble::Broken),
                "{}",
                service.id()
            );
            if let Ok(data) = std::str::from_utf8(body) {
                let heard = service.speaks().event(data, &mut Told::default());
                assert_eq!(heard, Err(Trouble::Broken), "{}", service.id());
            }
        }
    }
}

/// A service can pass a request on to another model once the one that was asked for is gone.
#[test]
fn what_another_model_used_is_not_told_at_this_ones_price() {
    for it in known() {
        let id = good(it.service).id;
        let whole = it.whole.replace("gemini-3.5-flash-lite", id);
        let other = whole.replace(id, "another-model");
        assert_ne!(whole, other);
        assert!(read(it.service, &whole).expect("an answer").used.is_some());
        let answer = read(it.service, &other).expect("an answer");
        assert_eq!((answer.text.as_str(), answer.used), (it.words, None));
    }
}

#[test]
fn a_stream_is_read_to_its_end() {
    for it in known() {
        let (told, heard) = hear(it.service, datas(it.stream)).expect("a stream");
        assert_eq!(heard, Heard::Done, "{}", it.service.id());
        let (input, output) = it.stream_used;
        assert_eq!(
            told.into_answer(good(it.service), None),
            Ok(Answer {
                text: it.stream_words.to_owned(),
                used: Some(Used { input, output }),
                is_cut: false,
            })
        );
    }
}

#[test]
fn a_stream_without_its_end_is_broken() {
    for it in known() {
        let mut datas = datas(it.stream);
        let last = datas.pop().expect("an event");
        assert!(last.contains(it.end));
        let (told, heard) = hear(it.service, datas).expect("a stream");
        assert_eq!(heard, Heard::More, "{}", it.service.id());
        assert_eq!(told.text, it.stream_words);
    }
}

#[test]
fn a_stream_can_end_otherwise() {
    for it in known() {
        // All but how it ends, which Claude says in two events.
        let begun: Vec<&str> = datas(it.stream)
            .into_iter()
            .filter(|data| !data.contains("stop_reason\": \"end_turn") && !data.contains(it.end))
            .collect();
        for (end, kind) in it.ends {
            let told = hear(it.service, begun.iter().copied().chain([*end]));
            match (told, kind) {
                (Ok((told, heard)), Ok(is_cut)) => {
                    assert_eq!((heard, told.is_cut), (Heard::Done, *is_cut), "{end}");
                    // What was heard before is not lost with it.
                    assert_eq!(told.text, it.stream_words, "{end}");
                }
                (Err(trouble), Err(kind)) => assert_eq!(trouble, *kind, "{end}"),
                (Ok(_), Err(kind)) => panic!("{end}: no {kind:?}"),
                (Err(trouble), Ok(_)) => panic!("{end}: {trouble:?}"),
            }
        }
    }
}

/// The services say that new ones come. Whatever is in them is not looked at.
#[test]
fn an_unknown_event_is_passed_over() {
    for it in known() {
        let mut datas = datas(it.stream);
        for new in [
            r#"{"type":"keepalive","event_type":"keepalive"}"#,
            r#"{"type":"new","event_type":"new","delta":7,"message":[],"error":null,"response":1,"step":"x"}"#,
            r#"{"type":"response.output_text.annotation.added","event_type":"new","delta":{"text":"no"}}"#,
            "{}",
            "[DONE]",
        ] {
            datas.insert(datas.len() - 1, new);
        }
        let (told, heard) = hear(it.service, datas).expect("a stream");
        assert_eq!(heard, Heard::Done, "{}", it.service.id());
        assert_eq!(told.text, it.stream_words);
    }
}

/// The last event of `ChatGPT` holds all of the answer, and that is the one that counts.
#[test]
fn the_last_word_of_chatgpt_is_the_truth() {
    let stream = include_str!("../fixtures/chatgpt-stream.txt");
    let other = stream.replace(r#""delta":" there""#, r#""delta":" where""#);
    let (told, _) = hear(Service::ChatGpt, datas(&other)).expect("a stream");
    assert_eq!(told.text, "Hi there");
}

#[test]
fn what_thinks_aloud_in_a_stream_is_not_told() {
    let (told, _) = hear(
        Service::Gemini,
        [
            r#"{"step":{"type":"thought"},"event_type":"step.start"}"#,
            r#"{"delta":{"text":"Hm","type":"text"},"event_type":"step.delta"}"#,
            r#"{"step":{"type":"model_output","content":[{"type":"text","text":"A"}]},"event_type":"step.start"}"#,
            r#"{"delta":{"text":"B","type":"text"},"event_type":"step.delta"}"#,
            r#"{"delta":{"text":"C","type":"new"},"event_type":"step.delta"}"#,
        ],
    )
    .expect("a stream");
    assert_eq!(told.text, "AB");
    let (told, _) = hear(
        Service::ChatGpt,
        [
            r#"{"type":"response.output_item.added","item":{"type":"message","phase":"commentary"}}"#,
            r#"{"type":"response.output_text.delta","delta":"Hm"}"#,
            r#"{"type":"response.output_item.added","item":{"type":"message","phase":"final_answer"}}"#,
            r#"{"type":"response.output_text.delta","delta":"A"}"#,
        ],
    )
    .expect("a stream");
    assert_eq!(told.text, "A");
    let (told, _) = hear(
        Service::Claude,
        [
            r#"{"type":"content_block_start","content_block":{"type":"thinking","thinking":"Hm"}}"#,
            r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"Hm"}}"#,
            r#"{"type":"content_block_start","content_block":{"type":"text","text":"A"}}"#,
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"B"}}"#,
        ],
    )
    .expect("a stream");
    assert_eq!(told.text, "AB");
}

#[derive(serde::Deserialize)]
struct Case {
    status: u16,
    after: Option<u64>,
    kind: String,
    body: Value,
}

#[test]
fn each_error_has_its_kind() {
    for it in known() {
        let cases: Vec<Case> = serde_json::from_str(it.errors).expect("the cases");
        assert!(cases.len() > 10, "{}", it.service.id());
        for case in cases {
            let body = case.body.to_string();
            let trouble = it.service.speaks().refusal(
                case.status,
                case.after.map(Duration::from_secs),
                body.as_bytes(),
            );
            assert_eq!(format!("{trouble:?}"), case.kind, "{} {body}", case.status);
        }
        // A page of something on the way, and not the service's.
        let page = b"<html><body>LEAK</body></html>".as_slice();
        for (status, kind) in [
            (413, Trouble::TooLarge),
            (502, Trouble::Busy { again: false }),
            (403, Trouble::NoPermission),
            (401, Trouble::BadKey),
        ] {
            for body in [page, b"", b"{\"error\":\"LEAK\"}", b"{\"error\":null}"] {
                assert_eq!(it.service.speaks().refusal(status, None, body), kind);
            }
        }
    }
}

/// A service repeats a part of a wrong key in what it says of it.
#[test]
fn no_trouble_holds_the_words_of_a_service() {
    for it in known() {
        let cases: Vec<Case> = serde_json::from_str(it.errors).expect("the cases");
        for mut case in cases {
            case.body["error"]["message"] = json!("LEAK");
            case.body["error"]["param"] = json!("LEAK");
            let body = case.body.to_string();
            let trouble = it
                .service
                .speaks()
                .refusal(case.status, None, body.as_bytes());
            assert!(!format!("{trouble:?}").contains("LEAK"));
        }
    }
    let answer = Answer {
        text: "LEAK".to_owned(),
        used: None,
        is_cut: false,
    };
    assert!(!format!("{answer:?}").contains("LEAK"));
}

#[test]
fn the_models_of_a_key_are_read() {
    for it in known() {
        assert_eq!(
            it.service
                .speaks()
                .models(it.models.as_bytes())
                .expect("a list"),
            it.listed
        );
    }
}

/// A list can still name a model that is not there any more.
#[test]
fn a_model_that_was_shut_down_is_not_listed() {
    let list = br#"{"data":[
        {"id":"gone","shutdown_date":"2020-01-01"},
        {"id":"going","shutdown_date":"9999-01-01"},
        {"id":"odd","shutdown_date":"soon"},
        {"id":"here"}]}"#;
    assert_eq!(
        Service::ChatGpt.speaks().models(list),
        Ok(["going", "odd", "here"].map(str::to_owned).to_vec())
    );
    let list = br#"{"data":[{"id":"gone","lifecycle":"retired"},{"id":"old","lifecycle":"deprecated"},{"id":"here"}]}"#;
    assert_eq!(
        Service::Claude.speaks().models(list),
        Ok(["old", "here"].map(str::to_owned).to_vec())
    );
}

#[test]
fn there_are_three_hosts() {
    assert_eq!(
        Service::ALL.map(Service::host),
        [
            "https://api.anthropic.com",
            "https://api.openai.com",
            "https://generativelanguage.googleapis.com",
        ]
    );
    let mut addresses = Vec::new();
    for name in files_of(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")) {
        let source = std::fs::read_to_string(&name).expect("a source");
        let code = source.split("#[cfg(test)]\nmod tests {").next();
        for (at, _) in code.expect("its code").match_indices("://") {
            let begins = source[..at].rfind(['"', ' ']).map_or(0, |quote| quote + 1);
            let length = source[at..].find(['"', ' ', '\n']).expect("its end");
            addresses.push(source[begins..at + length].to_owned());
        }
    }
    addresses.sort();
    addresses.dedup();
    let mut meant: Vec<String> = Service::ALL
        .iter()
        .flat_map(|service| {
            [Page::Join, Page::Keys, Page::Billing, Page::Limits]
                .map(|page| service.page(page).to_owned())
                .into_iter()
                .chain([service.host().to_owned()])
        })
        // The server of the trial build, which is on this computer.
        .chain(["http://127.0.0.1:{port}/{}".to_owned()])
        .collect();
    meant.sort();
    meant.dedup();
    assert_eq!(addresses, meant);
}

/// The sources below `folder` that are not of the tests.
fn files_of(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            files.extend(files_of(&path));
        } else if path.extension().is_some_and(|it| it == "rs") && !path.ends_with("tests.rs") {
            files.push(path);
        }
    }
    files
}

#[test]
fn every_page_is_the_companys_own() {
    for (service, hosts) in [
        (Service::Claude, ["platform.claude.com"].as_slice()),
        (Service::ChatGpt, &["platform.openai.com"]),
        (Service::Gemini, &["aistudio.google.com", "ai.google.dev"]),
    ] {
        for page in [Page::Join, Page::Keys, Page::Billing, Page::Limits] {
            let address = service.page(page);
            let host = address
                .strip_prefix("https://")
                .and_then(|rest| rest.split('/').next())
                .expect("an address");
            assert!(hosts.contains(&host), "{address}");
        }
    }
}
