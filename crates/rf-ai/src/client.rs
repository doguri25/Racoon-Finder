//! [`Client`]: asks a question, once more when the service was too busy for it, and looks at a key.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rf_core::Secret;
use rf_vfs::CancelToken;

use crate::answer::{Heard, LONGEST_ERROR, Told};
use crate::service::Prompt;
use crate::sse::Events;
use crate::wire::{Call, Head, Wire};
use crate::{Answer, Grade, Model, Service, Trouble, model};

/// How often one errand of the person's sends something again by itself, in all of its requests together.
pub(crate) const REPEATS: u8 = 2;

/// The longest that is waited before something is sent again. What a service wants longer than this is told
/// to the person in place of waiting.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What is asked to look at a key. It is always this, and has nothing of the person's in it.
const QUESTION: Prompt<'static> = Prompt {
    system: "",
    text: "Reply with OK.",
    shape: None,
    // The least that all of them take.
    most_out: 16,
    streams: false,
};

/// Asks the services. Everything here waits for an answer, so it is a worker's.
#[derive(Clone)]
pub struct Client {
    wire: Arc<dyn Wire>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

/// What a look at a key has shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The grades that the key can use. `None`: the list was not given, which is no error: a key can be one
    /// that may ask and may not see it.
    pub has: Option<Vec<Grade>>,
    /// Whether a question is answered. The key is right in any case: with [`Trouble::NoCredit`] there is
    /// only no money for it.
    pub answers: Result<(), Trouble>,
}

/// Who is asked, and with whose key.
#[derive(Clone, Copy)]
pub(crate) struct Whom<'a> {
    pub service: Service,
    pub model: &'static Model,
    pub key: &'a Secret,
}

/// Why a request had no answer.
struct Failure {
    trouble: Trouble,
    /// The service has not begun with it, and would take it later.
    may_repeat: bool,
    /// How long it asks to wait.
    after: Option<Duration>,
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Failure {
        Failure {
            trouble,
            may_repeat: false,
            after: None,
        }
    }
}

/// What an answer says whose status is not 200.
///
/// Only what the service turned away before it began may go again by itself: too many requests, or too much
/// to do. After a time-out, a lost connection or a fault inside of it, it may have done the work, and would
/// bill it twice.
fn refused(service: Service, head: &Head, body: &[u8]) -> Failure {
    let trouble = service
        .speaks()
        .refusal(head.status, head.retry_after, body);
    Failure {
        trouble,
        may_repeat: matches!(
            trouble,
            Trouble::TooFast { .. } | Trouble::Busy { again: true }
        ),
        after: head.retry_after,
    }
}

impl Client {
    pub fn new(wire: Arc<dyn Wire>) -> Client {
        Client { wire }
    }

    /// Looks at `key`: asks for the list of models, and then one short question that is always the same of
    /// the cheap model, or of the good one when only that is there. An error is told when it says that the
    /// key is not right, or nothing about it.
    pub fn check(
        &self,
        service: Service,
        key: &Secret,
        cancel: &CancelToken,
    ) -> Result<Checked, Trouble> {
        let mut tries = REPEATS;
        let has = match self.grades(service, key, &mut tries, cancel) {
            Ok(has) => Some(has),
            Err(Trouble::NoPermission) => None,
            // It knows the key, and wants to be paid for the list too. A question would end the same way.
            Err(
                trouble @ (Trouble::NoCredit
                | Trouble::NoBilling
                | Trouble::SpendLimit
                | Trouble::DayQuota),
            ) => {
                return Ok(Checked {
                    has: None,
                    answers: Err(trouble),
                });
            }
            Err(trouble) => return Err(trouble),
        };
        let asked = [Grade::Cheap, Grade::Good]
            .into_iter()
            .find(|grade| has.as_ref().is_none_or(|has| has.contains(grade)))
            .and_then(|grade| model(service, grade, false));
        let Some(model) = asked else {
            return Ok(Checked {
                has,
                answers: Err(Trouble::NoModel),
            });
        };
        let whom = Whom {
            service,
            model,
            key,
        };
        let answers = match self.ask(&whom, &QUESTION, &mut tries, &mut |_| {}, cancel) {
            // All of the 16 tokens can go into the thinking, and then there is no word of an answer.
            Ok(_) | Err(Trouble::Empty) => Ok(()),
            Err(trouble @ (Trouble::Stopped | Trouble::BadKey)) => return Err(trouble),
            Err(trouble) => Err(trouble),
        };
        Ok(Checked { has, answers })
    }

    /// The grades whose models are in the list of `key`.
    fn grades(
        &self,
        service: Service,
        key: &Secret,
        tries: &mut u8,
        cancel: &CancelToken,
    ) -> Result<Vec<Grade>, Trouble> {
        let call = Call::models(service, key);
        let list = self.repeated(tries, cancel, || self.fetch(&call, cancel))?;
        let names = service.speaks().models(&list)?;
        let is_there = |grade: &Grade| {
            model(service, *grade, false)
                .is_some_and(|model| names.iter().any(|name| model.is_named(name)))
        };
        Ok([Grade::Good, Grade::Cheap]
            .into_iter()
            .filter(is_there)
            .collect())
    }

    /// Asks `prompt`, and waits for the whole answer. `tell` gets all of its text so far, when it streams.
    /// Nothing in either is cleaned yet. `tries` is what the errand has left of its [`REPEATS`].
    ///
    /// An answer that has no room to end is given too, as what it is good for is the asker's to say.
    pub(crate) fn ask(
        &self,
        whom: &Whom<'_>,
        prompt: &Prompt<'_>,
        tries: &mut u8,
        tell: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<Answer, Trouble> {
        let speaks = whom.service.speaks();
        let body = speaks.body(whom.model, prompt);
        let call = Call::question(whom.service, whom.key, body, prompt.streams);
        let told = if prompt.streams {
            self.repeated(tries, cancel, || self.follow(&call, tell, cancel))?
        } else {
            let body = self.repeated(tries, cancel, || self.fetch(&call, cancel))?;
            speaks.whole(&body)?
        };
        told.into_answer(whom.model, prompt.shape)
    }

    /// Does `once`, and again as long as the service asks for it and there are `tries`.
    fn repeated<T>(
        &self,
        tries: &mut u8,
        cancel: &CancelToken,
        mut once: impl FnMut() -> Result<T, Failure>,
    ) -> Result<T, Trouble> {
        loop {
            let failure = match once() {
                Ok(answer) => return Ok(answer),
                Err(failure) => failure,
            };
            // A second at first, and then two.
            let unasked = Duration::from_secs(if *tries == REPEATS { 1 } else { 2 });
            let time = failure.after.unwrap_or(unasked);
            if !failure.may_repeat || *tries == 0 || time > LONGEST_WAIT {
                return Err(failure.trouble);
            }
            *tries -= 1;
            self.wire.wait(time, cancel)?;
        }
    }

    /// The body of a whole answer.
    fn fetch(&self, call: &Call, cancel: &CancelToken) -> Result<Vec<u8>, Failure> {
        let mut body = Vec::new();
        let mut hear = |bytes: &[u8]| body.extend_from_slice(bytes);
        let head = self.wire.send(call, &mut hear, cancel)?;
        if head.status == 200 {
            Ok(body)
        } else {
            Err(refused(call.service(), &head, &body))
        }
    }

    /// What the events of an answer tell.
    fn follow(
        &self,
        call: &Call,
        tell: &mut dyn FnMut(&str),
        cancel: &CancelToken,
    ) -> Result<Told, Failure> {
        let speaks = call.service().speaks();
        let (mut told, mut events) = (Told::default(), Events::default());
        // The status is known only at the end. An error is no stream: it has no events, and is kept here.
        let mut kept = Vec::new();
        let mut heard = Ok(Heard::More);
        let mut hear = |bytes: &[u8]| {
            let room = (LONGEST_ERROR + 1).saturating_sub(kept.len());
            kept.extend_from_slice(&bytes[..bytes.len().min(room)]);
            let before = told.text.len();
            let taken = events.take(bytes, &mut |data| {
                if heard == Ok(Heard::More) {
                    heard = speaks.event(data, &mut told);
                }
            });
            if heard == Ok(Heard::More) {
                heard = taken.map(|()| Heard::More);
            }
            if heard.is_ok() && told.text.len() != before {
                tell(&told.text);
            }
        };
        let sent = self.wire.send(call, &mut hear, cancel);
        match (sent, heard) {
            (Ok(head), _) if head.status != 200 => Err(refused(call.service(), &head, &kept)),
            (Err(Trouble::Stopped), _) => Err(Trouble::Stopped.into()),
            // All was said, however the connection ended behind it.
            (_, Ok(Heard::Done)) => Ok(told),
            (_, Err(trouble)) | (Err(trouble), _) => Err(trouble.into()),
            (Ok(_), Ok(Heard::More)) => Err(Trouble::Broken.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;
    use crate::{Shape, Used};

    /// What the made-up way answers to one call.
    #[derive(Clone)]
    struct Reply {
        end: Result<Head, Trouble>,
        pieces: Vec<Vec<u8>>,
    }

    fn reply(status: u16, body: &str) -> Reply {
        Reply {
            end: Ok(Head {
                status,
                retry_after: None,
            }),
            pieces: vec![body.as_bytes().to_vec()],
        }
    }

    fn after(mut reply: Reply, seconds: u64) -> Reply {
        if let Ok(head) = &mut reply.end {
            head.retry_after = Some(Duration::from_secs(seconds));
        }
        reply
    }

    fn lost(trouble: Trouble, body: &str) -> Reply {
        Reply {
            end: Err(trouble),
            ..reply(200, body)
        }
    }

    /// A way that reaches nobody, and a clock that only writes down what is waited for.
    #[derive(Default)]
    struct Fake {
        replies: Mutex<VecDeque<Reply>>,
        /// The path of each call, and what it sent.
        calls: Mutex<Vec<(&'static str, String)>>,
        waits: Mutex<Vec<u64>>,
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
            let body = String::from_utf8_lossy(call.body().unwrap_or_default()).into_owned();
            self.calls
                .lock()
                .expect("the calls")
                .push((call.path(), body));
            let reply = self.replies.lock().expect("the replies").pop_front();
            let reply = reply.expect("no more calls than were meant");
            for piece in &reply.pieces {
                hear(piece);
            }
            reply.end
        }

        fn wait(&self, time: Duration, _: &CancelToken) -> Result<(), Trouble> {
            self.waits.lock().expect("the waits").push(time.as_secs());
            Ok(())
        }
    }

    fn client(replies: &[Reply]) -> (Client, Arc<Fake>) {
        let fake = Arc::new(Fake {
            replies: Mutex::new(replies.iter().cloned().collect()),
            ..Fake::default()
        });
        (Client::new(Arc::<Fake>::clone(&fake)), fake)
    }

    impl Fake {
        fn waited(&self) -> Vec<u64> {
            self.waits.lock().expect("the waits").clone()
        }

        fn paths(&self) -> Vec<&'static str> {
            let calls = self.calls.lock().expect("the calls");
            calls.iter().map(|(path, _)| *path).collect()
        }

        fn has_all_been_used(&self) -> bool {
            self.replies.lock().expect("the replies").is_empty()
        }
    }

    fn key() -> Secret {
        Secret::new("TEST-0123".to_owned())
    }

    const SHAPE: Shape = Shape {
        name: "names",
        schema: "{}",
    };

    fn prompt(streams: bool) -> Prompt<'static> {
        Prompt {
            system: "Answer.",
            text: "What?",
            shape: (!streams).then_some(&SHAPE),
            most_out: 100,
            streams,
        }
    }

    const OK: &str = include_str!("fixtures/claude-ok.json");
    const STREAM: &str = include_str!("fixtures/claude-stream.txt");
    const BUSY: &str = r#"{"type":"error","error":{"type":"overloaded_error","message":"x"}}"#;
    const FAST: &str = r#"{"type":"error","error":{"type":"rate_limit_error","message":"x"}}"#;

    /// Asks Claude with `tries` left, and gives what is left of them too.
    fn ask(client: &Client, streams: bool, tries: u8) -> (Result<Answer, Trouble>, u8) {
        let mut left = tries;
        let key = key();
        let whom = Whom {
            service: Service::Claude,
            model: model(Service::Claude, Grade::Good, false).expect("a model"),
            key: &key,
        };
        let cancel = CancelToken::new();
        let answer = client.ask(&whom, &prompt(streams), &mut left, &mut |_| {}, &cancel);
        (answer, left)
    }

    #[test]
    fn a_question_is_answered() {
        for (streams, body, text) in [
            (
                false,
                OK,
                r#"{"names":[{"id":1,"name":"03-02 report.pdf"}]}"#,
            ),
            (true, STREAM, "Hello"),
        ] {
            let (client, fake) = client(&[reply(200, body)]);
            let (answer, left) = ask(&client, streams, 2);
            assert_eq!(answer.expect("an answer").text, text);
            assert_eq!((left, fake.waited()), (2, Vec::new()));
            assert_eq!(fake.paths(), ["/v1/messages"]);
        }
    }

    #[test]
    fn what_is_too_fast_waits_as_told() {
        for (streams, body) in [(false, OK), (true, STREAM)] {
            let (client, fake) = client(&[after(reply(429, FAST), 7), reply(200, body)]);
            let (answer, left) = ask(&client, streams, 2);
            assert!(answer.is_ok());
            assert_eq!((left, fake.waited()), (1, vec![7]));
        }
        // Nobody waits for more than a minute without knowing why.
        let (client, fake) = client(&[after(reply(429, FAST), 61)]);
        let (answer, left) = ask(&client, false, 2);
        let asked = Some(Duration::from_secs(61));
        assert_eq!(answer, Err(Trouble::TooFast { after: asked }));
        assert_eq!((left, fake.waited()), (2, Vec::new()));
    }

    #[test]
    fn what_is_busy_is_asked_again() {
        let (client, fake) = client(&[
            reply(529, BUSY),
            after(reply(503, "<html>"), 3),
            reply(200, OK),
        ]);
        let (answer, left) = ask(&client, false, 2);
        assert!(answer.is_ok());
        assert_eq!((left, fake.waited()), (0, vec![1, 3]));
    }

    #[test]
    fn what_has_begun_is_not_sent_again() {
        let begun = &STREAM[..STREAM
            .find("event: content_block_stop")
            .expect("the middle")];
        let busy = format!("{begun}event: error\ndata: {BUSY}\n\n");
        let fast = format!("{begun}event: error\ndata: {FAST}\n\n");
        for (body, trouble) in [
            (busy.as_str(), Trouble::Busy { again: false }),
            (&fast, Trouble::TooFast { after: None }),
            (begun, Trouble::Broken),
            ("", Trouble::Broken),
        ] {
            let (client, fake) = client(&[reply(200, body)]);
            assert_eq!(ask(&client, true, 2), (Err(trouble), 2));
            assert!(fake.has_all_been_used());
        }
    }

    /// The service may have done the work, and would bill it twice.
    #[test]
    fn a_time_out_is_not_sent_again() {
        for streams in [false, true] {
            for status in [408, 500, 502, 504] {
                let (client, fake) = client(&[after(reply(status, ""), 1)]);
                let busy = Trouble::Busy { again: false };
                assert_eq!(ask(&client, streams, 2), (Err(busy), 2), "{status}");
                assert_eq!(fake.waited(), [0; 0]);
            }
            for trouble in [Trouble::Slow, Trouble::Offline, Trouble::Broken] {
                let (client, _) = client(&[lost(trouble, "")]);
                assert_eq!(ask(&client, streams, 2), (Err(trouble), 2));
            }
        }
    }

    #[test]
    fn a_spend_limit_is_not_sent_again() {
        let limit = r#"{"error":{"type":"rate_limit_error","message":"x",
            "details":{"error_code":"enforced_spend_limit_reached"}}}"#;
        let (client, fake) = client(&[after(reply(429, limit), 1)]);
        assert_eq!(ask(&client, false, 2), (Err(Trouble::SpendLimit), 2));
        assert_eq!(fake.waited(), [0; 0]);
    }

    #[test]
    fn an_errand_has_two_repeats_in_all() {
        let fast = after(reply(429, FAST), 1);
        let told = Err(Trouble::TooFast {
            after: Some(Duration::from_secs(1)),
        });
        let (client, fake) = client(&[
            fast.clone(),
            fast.clone(),
            fast.clone(),
            // The next part of the same errand.
            fast.clone(),
        ]);
        let (answer, left) = ask(&client, false, REPEATS);
        assert_eq!((answer, left), (told, 0));
        assert_eq!(fake.waited(), [1, 1]);
        let (_, left) = ask(&client, false, left);
        assert_eq!((left, fake.waited().len()), (0, 2));
        assert!(fake.has_all_been_used());
    }

    #[test]
    fn a_stream_is_told_as_it_comes() {
        let stream = STREAM.replace(
            "event: content_block_stop",
            "event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"index\": 0, \
             \"delta\": {\"type\": \"text_delta\", \"text\": \" 가정\"}}\n\nevent: content_block_stop",
        );
        let pieces = stream.as_bytes().chunks(7).map(<[u8]>::to_vec).collect();
        let (client, _) = client(&[
            reply(529, BUSY),
            Reply {
                pieces,
                // The answer is whole, and what becomes of the connection behind it does not matter.
                end: Err(Trouble::Broken),
            },
        ]);
        let mut told = Vec::new();
        let key = key();
        let whom = Whom {
            service: Service::Claude,
            model: model(Service::Claude, Grade::Good, false).expect("a model"),
            key: &key,
        };
        let answer = client.ask(
            &whom,
            &prompt(true),
            &mut 2,
            &mut |text| told.push(text.to_owned()),
            &CancelToken::new(),
        );
        assert_eq!(told, ["Hello", "Hello 가정"]);
        assert_eq!(
            answer,
            Ok(Answer {
                text: "Hello 가정".to_owned(),
                used: Some(Used {
                    input: 25,
                    output: 15
                }),
                is_cut: false
            })
        );
    }

    #[test]
    fn what_was_stopped_says_so() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let (client, fake) = client(&[]);
        for service in Service::ALL {
            assert_eq!(
                client.check(service, &key(), &cancel),
                Err(Trouble::Stopped)
            );
        }
        assert_eq!(fake.paths(), [""; 0]);
    }

    const LIST: &str = r#"{"data":[{"id":"claude-haiku-5-5"},{"id":"claude-opus-5-6"}]}"#;

    /// Looks at a key of Claude.
    fn check(replies: &[Reply]) -> (Result<Checked, Trouble>, Arc<Fake>) {
        let (client, fake) = client(replies);
        let checked = client.check(Service::Claude, &key(), &CancelToken::new());
        assert!(fake.has_all_been_used());
        (checked, fake)
    }

    #[test]
    fn a_key_is_looked_at_with_one_question() {
        let cut = include_str!("fixtures/claude-cut.json");
        let empty = r#"{"content":[],"stop_reason":"end_turn"}"#;
        for answer in [OK, cut, empty] {
            let (checked, fake) = check(&[reply(200, LIST), reply(200, answer)]);
            assert_eq!(
                checked,
                Ok(Checked {
                    has: Some(vec![Grade::Good, Grade::Cheap]),
                    answers: Ok(())
                })
            );
            let calls = fake.calls.lock().expect("the calls");
            assert_eq!(calls[0], ("/v1/models?limit=1000", String::new()));
            assert_eq!(
                calls[1],
                (
                    "/v1/messages",
                    r#"{"model":"claude-haiku-5-5","max_tokens":16,"messages":[{"role":"user","content":"Reply with OK."}],"output_config":{"effort":"low"}}"#
                        .to_owned()
                )
            );
        }
    }

    #[test]
    fn a_wrong_key_is_told_at_once() {
        let wrong = r#"{"error":{"type":"authentication_error","message":"x"}}"#;
        let (checked, fake) = check(&[reply(401, wrong)]);
        assert_eq!(checked, Err(Trouble::BadKey));
        assert_eq!(fake.paths().len(), 1);
    }

    #[test]
    fn a_key_without_credit_is_right() {
        let empty = r#"{"error":{"type":"invalid_request_error",
            "message":"Your credit balance is too low to access the API."}}"#;
        let (checked, _) = check(&[reply(200, LIST), reply(400, empty)]);
        assert_eq!(
            checked,
            Ok(Checked {
                has: Some(vec![Grade::Good, Grade::Cheap]),
                answers: Err(Trouble::NoCredit)
            })
        );
    }

    /// A service that wants money for the list too knows the key all the same.
    #[test]
    fn a_list_that_costs_says_nothing_against_the_key() {
        let empty = r#"{"error":{"type":"billing_error","message":"x"}}"#;
        let (checked, _) = check(&[reply(402, empty)]);
        assert_eq!(
            checked,
            Ok(Checked {
                has: None,
                answers: Err(Trouble::NoCredit)
            })
        );
    }

    #[test]
    fn a_list_that_is_refused_is_no_error() {
        let (checked, fake) = check(&[reply(403, ""), reply(200, OK)]);
        assert_eq!(
            checked,
            Ok(Checked {
                has: None,
                answers: Ok(())
            })
        );
        assert!(fake.calls.lock().expect("the calls")[1].1.contains("haiku"));
    }

    /// A key of `ChatGPT` can be one that may ask and may not see the list. The service then says 401, as of
    /// a wrong key, and only the code is another.
    #[test]
    fn a_key_that_may_only_ask_is_right() {
        let scope =
            r#"{"error":{"type":"invalid_request_error","code":"missing_scope","message":"x"}}"#;
        let answer = include_str!("fixtures/chatgpt-ok.json");
        for (question, answers) in [
            (reply(200, answer), Ok(())),
            (reply(401, scope), Err(Trouble::NoPermission)),
        ] {
            let (client, fake) = client(&[reply(401, scope), question]);
            let checked = client.check(Service::ChatGpt, &key(), &CancelToken::new());
            assert_eq!(checked, Ok(Checked { has: None, answers }));
            assert_eq!(fake.paths(), ["/v1/models", "/v1/responses"]);
        }
    }

    #[test]
    fn a_missing_cheap_model_is_told() {
        let good_alone = r#"{"data":[{"id":"claude-opus-5-6"}]}"#;
        let (checked, fake) = check(&[reply(200, good_alone), reply(200, OK)]);
        assert_eq!(
            checked,
            Ok(Checked {
                has: Some(vec![Grade::Good]),
                answers: Ok(())
            })
        );
        assert!(fake.calls.lock().expect("the calls")[1].1.contains("opus"));
        // With none of the two nobody is asked.
        let (checked, _) = check(&[reply(200, r#"{"data":[{"id":"claude-opus-4-8"}]}"#)]);
        assert_eq!(
            checked,
            Ok(Checked {
                has: Some(Vec::new()),
                answers: Err(Trouble::NoModel)
            })
        );
    }
}
