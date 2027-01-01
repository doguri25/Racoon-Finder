//! What the tests of several modules share: a veil that knows one class, a way to a service that reaches
//! nobody, and a reader of what was sent.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rf_core::Secret;
use rf_vfs::CancelToken;
use serde_json::{Value, json};

use crate::find::{self, Conditions};
use crate::question::{self, Source, Task};
use crate::{
    Call, Client, Covered, Errand, Finds, Found, Gate, Grade, Head, Language, Lifted, NoVeil,
    Outgoing, Seen, Service, Spent, Spot, Step, To, Trouble, Veil, Wire, agree, gate, model, names,
    prepare, rules,
};

/// A pupil of the tests, and the same as a Mac writes the name of a file.
pub(crate) const PUPIL: &str = "김하늘";
pub(crate) const PUPIL_SPLIT: &str =
    "\u{1100}\u{1175}\u{11B7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11AF}";

/// A veil that hides what it is given, by the word `학생` and a number.
#[derive(Clone, Debug, Default)]
pub(crate) struct Hides {
    pub words: Vec<&'static str>,
    pub finds: Finds,
    /// How many texts it has covered.
    pub covered: usize,
}

const TOKEN: &str = "학생";

impl Hides {
    pub fn new(words: &[&'static str]) -> Hides {
        Hides {
            words: words.to_vec(),
            ..Hides::default()
        }
    }

    pub fn finding(finds: Finds) -> Hides {
        Hides {
            finds,
            ..Hides::default()
        }
    }
}

impl Veil for Hides {
    fn cover(&mut self, text: &str) -> Covered {
        self.covered += 1;
        let mut out = Covered::default();
        let mut rest = text;
        while let Some(letter) = rest.chars().next() {
            let known = self
                .words
                .iter()
                .position(|word| rest.starts_with(word))
                .map(|at| (at, self.words[at].len()));
            if let Some((at, length)) = known {
                let from = out.text.len();
                out.text.push_str(TOKEN);
                out.text.push_str(&(at + 1).to_string());
                out.spots.push(Spot {
                    at: from..out.text.len(),
                    what: u32::try_from(at).expect("few words"),
                    sure: true,
                    may_spare: true,
                });
                rest = &rest[length..];
            } else {
                out.text.push(letter);
                rest = &rest[letter.len_utf8()..];
            }
        }
        out
    }

    fn spare(&mut self, _: u32) -> bool {
        false
    }

    fn settle(&mut self, _: u32) {}

    fn lift(&self, text: &str, is_whole: bool) -> Lifted {
        let mut out = Lifted::default();
        let mut rest = text;
        while let Some(at) = rest.find(TOKEN) {
            out.text.push_str(&rest[..at]);
            let behind = &rest[at + TOKEN.len()..];
            let digits = behind.len()
                - behind
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .len();
            let word = behind[..digits]
                .parse::<usize>()
                .ok()
                .and_then(|number| self.words.get(number.checked_sub(1)?));
            let may_grow = !is_whole && digits == behind.len();
            match word {
                Some(word) if !may_grow => out.text.push_str(word),
                _ => {
                    let token = &rest[at..at + TOKEN.len() + digits];
                    out.text.push_str(token);
                    if may_grow {
                        out.held = token.len();
                    } else if digits > 0 {
                        out.unknown += 1;
                    }
                }
            }
            rest = &behind[digits..];
        }
        out.text.push_str(rest);
        if !is_whole && rest.ends_with('학') {
            out.held = '학'.len_utf8();
        }
        out
    }

    fn found(&self) -> Finds {
        self.finds
    }
}

/// What a service answers to one call.
pub(crate) struct Reply {
    pub end: Result<u16, Trouble>,
    pub pieces: Vec<String>,
}

/// A way that reaches nobody. What was sent is kept.
pub(crate) struct Fake {
    replies: Mutex<VecDeque<Reply>>,
    bodies: Mutex<Vec<Vec<u8>>>,
}

impl Fake {
    pub fn new(replies: Vec<Reply>) -> Arc<Fake> {
        Arc::new(Fake {
            replies: Mutex::new(replies.into()),
            bodies: Mutex::default(),
        })
    }

    pub fn bodies(&self) -> Vec<Vec<u8>> {
        self.bodies.lock().expect("the bodies").clone()
    }

    pub fn client(self: &Arc<Self>) -> Client {
        Client::new(Arc::<Fake>::clone(self))
    }
}

impl Wire for Fake {
    fn send(
        &self,
        call: &Call,
        hear: &mut dyn FnMut(&[u8]),
        cancel: &CancelToken,
    ) -> Result<Head, Trouble> {
        if cancel.is_cancelled() {
            return Err(Trouble::Stopped);
        }
        let body = call.body().expect("a question").to_vec();
        self.bodies.lock().expect("the bodies").push(body);
        let reply = self.replies.lock().expect("the replies").pop_front();
        let reply = reply.expect("no more calls than were meant");
        for piece in &reply.pieces {
            hear(piece.as_bytes());
        }
        reply.end.map(|status| Head {
            status,
            retry_after: None,
        })
    }

    fn wait(&self, _: Duration, _: &CancelToken) -> Result<(), Trouble> {
        Ok(())
    }
}

/// An answer of Claude with a status that is an error.
pub(crate) fn error(status: u16) -> Reply {
    Reply {
        end: Ok(status),
        pieces: vec!["{}".to_owned()],
    }
}

/// An answer with `text`, as `service` gives it at once. It used 1,000 tokens and 100 for the answer.
pub(crate) fn whole(service: Service, text: &str) -> Reply {
    answered(service, text, false)
}

/// An answer that had no room to end.
pub(crate) fn cut(text: &str) -> Reply {
    answered(Service::Claude, text, true)
}

fn answered(service: Service, text: &str, is_cut: bool) -> Reply {
    let id = model(service, Grade::Good, false).expect("a model").id;
    let body = match service {
        Service::Claude => json!({
            "content": [{"type": "text", "text": text}],
            "model": id,
            "stop_reason": if is_cut { "max_tokens" } else { "end_turn" },
            "usage": {"input_tokens": 1_000, "output_tokens": 100},
        }),
        Service::ChatGpt => json!({
            "status": "completed",
            "model": id,
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": text}],
            }],
            "usage": {"input_tokens": 1_000, "output_tokens": 100},
        }),
        Service::Gemini => json!({
            "status": "completed",
            "model": id,
            "steps": [{"type": "model_output", "content": [{"type": "text", "text": text}]}],
            "usage": {"total_input_tokens": 1_000, "total_output_tokens": 100},
        }),
    };
    Reply {
        end: Ok(200),
        pieces: vec![body.to_string()],
    }
}

/// The events of an answer in `pieces`, each of which comes alone.
pub(crate) fn streamed(service: Service, pieces: &[&str]) -> Reply {
    let id = model(service, Grade::Good, false).expect("a model").id;
    let mut events: Vec<Value> = Vec::new();
    match service {
        Service::Claude => {
            events.push(json!({"type": "message_start", "message": {
                "model": id, "usage": {"input_tokens": 1_000, "output_tokens": 1},
            }}));
            events.push(
                json!({"type": "content_block_start", "content_block": {"type": "text", "text": ""}}),
            );
            events.extend(pieces.iter().map(|piece| {
                json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": piece}})
            }));
            events.push(json!({
                "type": "message_delta",
                "delta": {"stop_reason": "end_turn"},
                "usage": {"output_tokens": 100},
            }));
            events.push(json!({"type": "message_stop"}));
        }
        Service::ChatGpt => {
            events.push(json!({"type": "response.output_item.added", "item": {"type": "message"}}));
            events.extend(
                pieces
                    .iter()
                    .map(|piece| json!({"type": "response.output_text.delta", "delta": piece})),
            );
            events.push(json!({"type": "response.completed", "response": {
                "status": "completed",
                "model": id,
                "output": [{
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": pieces.concat()}],
                }],
                "usage": {"input_tokens": 1_000, "output_tokens": 100},
            }}));
        }
        Service::Gemini => {
            events.push(json!({
                "event_type": "interaction.created",
                "interaction": {"status": "in_progress", "model": id},
            }));
            events.push(json!({"event_type": "step.start", "step": {"type": "model_output"}}));
            events.extend(pieces.iter().map(|piece| {
                json!({"event_type": "step.delta", "delta": {"type": "text", "text": piece}})
            }));
            events.push(
                json!({"event_type": "interaction.completed", "interaction": {
                    "status": "completed",
                    "usage": {"total_input_tokens": 1_000, "total_output_tokens": 100},
                }}),
            );
        }
    }
    Reply {
        end: Ok(200),
        pieces: events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect(),
    }
}

/// All that a body says, at every depth, and inside of texts that are JSON themselves. A body is ASCII
/// with `\u` for the rest, so a name that is looked for in its bytes is never there.
#[derive(Debug, Default)]
pub(crate) struct Said {
    pub texts: Vec<String>,
    pub keys: BTreeSet<String>,
    pub numbers: Vec<u64>,
}

pub(crate) fn every_text_of(body: &[u8]) -> Said {
    fn gather(value: &Value, said: &mut Said) {
        match value {
            Value::String(text) => match serde_json::from_str(text) {
                Ok(inner @ (Value::Object(_) | Value::Array(_))) => gather(&inner, said),
                _ => said.texts.push(text.clone()),
            },
            Value::Array(list) => list.iter().for_each(|value| gather(value, said)),
            Value::Object(object) => {
                for (key, value) in object {
                    said.keys.insert(key.clone());
                    gather(value, said);
                }
            }
            Value::Number(number) => said.numbers.extend(number.as_u64()),
            Value::Bool(_) | Value::Null => {}
        }
    }
    let mut said = Said::default();
    gather(
        &serde_json::from_slice(body).expect("a body is JSON"),
        &mut said,
    );
    said
}

pub(crate) fn key() -> Secret {
    Secret::new("TEST-0123456789abcdef".to_owned())
}

pub(crate) fn to(service: Service) -> To {
    To {
        service,
        grade: Grade::Good,
        spare: false,
        is_free: false,
    }
}

/// `out`, agreed to with as much as its gate wants.
pub(crate) fn sent(
    out: Outgoing,
    fake: &Arc<Fake>,
    veil: &dyn Veil,
    tell: &mut dyn FnMut(Step),
) -> Result<(Found, Spent), Trouble> {
    assert!(!matches!(gate(&out, true), Gate::Settle | Gate::Refuse));
    let agreed = agree(out, true, Seen::PressedAfterWarning).expect("nothing is in the way");
    fake.client()
        .run(agreed, &key(), veil, tell, &CancelToken::new())
}

/// The bodies that go out for `errand`, as the wire gets them.
pub(crate) fn bodies_of(errand: &Errand, to: To, veil: &mut dyn Veil) -> (Outgoing, Vec<Vec<u8>>) {
    let out = prepare(errand, to, veil).expect("not too much");
    let same = prepare(errand, to, veil).expect("not too much");
    let parts = same.prompts().count();
    let text = "{}";
    let reply = || match errand {
        Errand::Question(_) => streamed(to.service, &[text]),
        _ => whole(to.service, text),
    };
    let fake = Fake::new((0..parts).map(|_| reply()).collect());
    let _ = sent(same, &fake, veil, &mut |_| {});
    (out, fake.bodies())
}

pub(crate) fn file(id: u32, stem: &str, text: &str) -> names::File {
    names::File {
        id,
        stem: stem.to_owned(),
        extension: "hwpx".to_owned(),
        changed: Some(jiff::civil::date(2026, 12, 24)),
        text: text.to_owned(),
        is_cut: false,
    }
}

pub(crate) fn source(name: &str, text: &str) -> Source {
    Source {
        name: name.to_owned(),
        about: "한글 문서, 12.3 KB, 2026-12-24".to_owned(),
        text: text.to_owned(),
        is_cut: false,
    }
}

pub(crate) fn search(sentence: &str) -> Errand {
    Errand::Find(find::Wish {
        sentence: sentence.to_owned(),
        today: jiff::civil::date(2027, 1, 1),
        is_windows: true,
        language: Language::Korean,
    })
}

pub(crate) fn making_rules(sentence: &str, examples: &[&str]) -> Errand {
    Errand::Rules(rules::Wish {
        sentence: sentence.to_owned(),
        examples: examples.iter().map(|&name| name.to_owned()).collect(),
        language: Language::Korean,
    })
}

pub(crate) fn naming(how: &str, files: Vec<names::File>) -> Errand {
    Errand::Names(names::Wish {
        how: how.to_owned(),
        files,
        language: Language::Korean,
    })
}

pub(crate) fn asking(task: Task, files: Vec<Source>) -> Errand {
    Errand::Question(question::Wish {
        task,
        files,
        language: Language::Korean,
    })
}

/// One of each errand, with `name` wherever there is room for words, and `split` in the name of a file.
pub(crate) fn errands(name: &str, split: &str) -> Vec<Errand> {
    let text = format!("받는 사람: {name}\n{name}이가 \"상\"을 받았다.");
    let all = [
        Task::Summary,
        Task::Easy,
        Task::Translate(Language::Vietnamese),
        Task::Difference,
        Task::What,
        Task::Free(format!("{name}은 무엇을 했나?")),
    ];
    let mut errands = vec![
        search(&format!("{name}이 낸 한글 파일")),
        making_rules(&format!("{name}을 맨 앞에"), &[]),
        making_rules(
            &format!("{name}을 맨 앞에"),
            &[&format!("{split}_독후감.hwpx"), "b.pdf"],
        ),
        naming(
            &format!("{name}의 것은 날짜를 앞에"),
            (1..=11)
                .map(|id| file(id, &format!("{split} {id}"), &text))
                .collect(),
        ),
    ];
    errands.extend(all.into_iter().map(|task| {
        asking(
            task,
            vec![
                source(&format!("{split}.hwpx"), &text),
                source("둘째.pdf", &text),
            ],
        )
    }));
    errands
}

/// The conditions that ask nothing.
pub(crate) fn nothing_asked() -> Value {
    json!({
        "name": null, "name_by": "wildcards", "content": null, "content_regex": false, "match_case": false,
        "kind": "all", "size_min_bytes": null, "size_max_bytes": null, "date_by": "modified", "from": null,
        "until": null, "readonly": false, "hidden": false, "system": false, "depth": null, "excluded": [],
        "cannot": [],
    })
}

/// `value` with `key` set to `to`.
pub(crate) fn with(mut value: Value, key: &str, to: Value) -> Value {
    value[key] = to;
    value
}

pub(crate) fn conditions(answer: &Value) -> Result<Conditions, Trouble> {
    find::read(&answer.to_string(), true, &NoVeil)
}

/// Runs `read` over `answer` cut and changed in `times` ways, always the same ones. It may refuse, and may
/// not panic.
pub(crate) fn spoil(answer: &str, times: u32, mut read: impl FnMut(&str)) {
    const BITS: [&str; 16] = [
        "\"",
        "}",
        "]",
        "{",
        "[",
        ",",
        ":",
        "\\u202e",
        "-1",
        "1e999",
        "null",
        "99999999999999999999",
        "학생9",
        "\u{0}",
        "..",
        "/",
    ];
    let mut seed = 0x2027_0101_u64;
    let mut next = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % u64::try_from(below.max(1)).expect("a size")).expect("a size")
    };
    for _ in 0..times {
        let mut letters: Vec<char> = answer.chars().collect();
        for _ in 0..=next(3) {
            let at = next(letters.len() + 1);
            match next(4) {
                0 => letters.truncate(at),
                1 if at < letters.len() => {
                    letters.remove(at);
                }
                2 => {
                    let to = (at + next(20)).min(letters.len());
                    let twice: Vec<char> = letters[at..to].to_vec();
                    letters.splice(at..at, twice);
                }
                _ => {
                    letters.splice(at..at, BITS[next(BITS.len())].chars());
                }
            }
        }
        read(&letters.into_iter().collect::<String>());
    }
}
