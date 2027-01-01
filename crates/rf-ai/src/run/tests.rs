use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::question::Task;
use crate::testing::{
    Fake, Hides, PUPIL, Reply, asking, cut, error, every_text_of, file, key, making_rules, naming,
    nothing_asked, search, sent, source, streamed, to, whole, with,
};
use crate::{Errand, Grade, NoVeil, Seen, Service, To, agree, prepare};

type Came = Result<(Found, Spent), Trouble>;

/// Sends `errand` to `to` and gives what came, every step on the way and the wire.
fn done(
    errand: &Errand,
    to: To,
    mut veil: impl Veil,
    replies: Vec<Reply>,
) -> (Came, Vec<Step>, Arc<Fake>) {
    let fake = Fake::new(replies);
    let out = prepare(errand, to, &mut veil).expect("not too much");
    let mut steps = Vec::new();
    let answer = sent(out, &fake, &veil, &mut |step| steps.push(step));
    (answer, steps, fake)
}

fn claude() -> To {
    to(Service::Claude)
}

fn names_for(files: u32) -> Errand {
    naming("", (0..files).map(|id| file(100 + id, "a", "글")).collect())
}

/// Names for the files 1 to `files` of a request.
fn named(files: u32) -> String {
    let names: Vec<_> = (1..=files)
        .map(|id| json!({"id": id, "stem": format!("이름 {id}")}))
        .collect();
    json!({"names": names}).to_string()
}

fn proposals(names: &[Name]) -> Vec<(u32, bool)> {
    names
        .iter()
        .map(|name| (name.id, name.stem.is_some()))
        .collect()
}

/// What 1,000 tokens and 100 of an answer cost at `to`, `times` over.
fn cost(to: To, times: usize) -> Option<Cost> {
    let used = Used {
        input: 1_000,
        output: 100,
    };
    let model = to.model().expect("a model");
    std::iter::repeat_n(Cost::of(used, model), times).sum()
}

#[test]
fn a_sentence_becomes_conditions_and_rules_at_every_service() {
    for service in Service::ALL {
        let answer = with(nothing_asked(), "name", json!("*.hwpx")).to_string();
        let (found, steps, fake) = done(
            &search("x"),
            to(service),
            NoVeil,
            vec![whole(service, &answer)],
        );
        let (found, spent) = found.expect("an answer");
        assert!(matches!(found, Found::Find(found) if found.name.as_deref() == Some("*.hwpx")));
        assert_eq!(
            spent.used,
            Used {
                input: 1_000,
                output: 100
            }
        );
        assert_eq!(spent.cost, cost(to(service), 1));
        assert_eq!(steps.len(), 0);
        assert_eq!(fake.bodies().len(), 1);

        let answer = json!({"rules": [{"do": "compose"}]}).to_string();
        let errand = making_rules("x", &["a.pdf"]);
        let (found, ..) = done(&errand, to(service), NoVeil, vec![whole(service, &answer)]);
        assert!(matches!(found, Ok((Found::Rules(rules), _)) if rules.len() == 1));
    }
}

/// An answer that ends too early is no use when it has a form, and is good as far as it goes in words.
#[test]
fn an_answer_cut_off_is_of_use_only_in_words() {
    for errand in [search("x"), making_rules("x", &[]), names_for(1)] {
        let (found, ..) = done(
            &errand,
            claude(),
            NoVeil,
            vec![cut("{\"names\":[{\"id\":1")],
        );
        assert_eq!(found.err(), Some(Trouble::CutOff));
    }
    let mut reply = streamed(Service::Claude, &["첫 줄\n둘째"]);
    for piece in &mut reply.pieces {
        *piece = piece.replace("end_turn", "max_tokens");
    }
    let errand = asking(Task::Summary, vec![source("a.pdf", "b")]);
    let (found, ..) = done(&errand, claude(), NoVeil, vec![reply]);
    let Ok((Found::Text(answer), _)) = found else {
        panic!("an answer in words");
    };
    assert_eq!((answer.text.as_str(), answer.is_cut), ("첫 줄\n둘째", true));
}

#[test]
fn names_come_in_tens() {
    let replies = [10, 10, 5].map(|files| whole(Service::Claude, &named(files)));
    let (found, steps, fake) = done(&names_for(25), claude(), NoVeil, replies.into());
    let Ok((Found::Names(names), spent)) = found else {
        panic!("names");
    };
    assert_eq!(
        proposals(&names),
        (100..125).map(|id| (id, true)).collect::<Vec<_>>()
    );
    let so_far: Vec<(usize, usize)> = steps
        .iter()
        .map(|step| match step {
            Step::Names { done, so_far } => (*done, so_far.len()),
            Step::Text(_) => panic!("no words"),
        })
        .collect();
    assert_eq!(so_far, [(10, 10), (20, 20), (25, 25)]);
    assert_eq!(
        spent.used,
        Used {
            input: 3_000,
            output: 300
        }
    );
    assert_eq!(spent.cost, cost(claude(), 3));
    for body in fake.bodies() {
        assert!(
            every_text_of(&body).numbers.contains(&1),
            "each request counts from one"
        );
    }
}

/// Each request has its price: five short ones are not one that is long.
#[test]
fn the_cost_is_that_of_each_request() {
    let cheap = To {
        grade: Grade::Cheap,
        ..claude()
    };
    let good = claude().model().expect("a model");
    let model = cheap.model().expect("a model");
    let reply = |files| {
        let mut reply = whole(Service::Claude, &named(files));
        for piece in &mut reply.pieces {
            *piece = piece
                .replace("\"input_tokens\":1000", "\"input_tokens\":60000")
                .replace(good.id, model.id);
        }
        reply
    };
    let (found, ..) = done(&names_for(20), cheap, NoVeil, vec![reply(10), reply(10)]);
    let (_, spent) = found.expect("names");
    assert_eq!(
        spent.used,
        Used {
            input: 120_000,
            output: 200
        }
    );
    let one = Cost::of(
        Used {
            input: 60_000,
            output: 100,
        },
        model,
    );
    assert_eq!(spent.cost, [one, one].into_iter().sum());
    assert!(spent.cost < Cost::of(spent.used, model));
}

#[test]
fn a_cost_that_is_not_known_is_none() {
    let good = claude().model().expect("a model");
    let mut reply = whole(Service::Claude, &named(1));
    reply.pieces = vec![reply.pieces.concat().replace(good.id, "another")];
    let (found, ..) = done(&names_for(1), claude(), NoVeil, vec![reply]);
    assert_eq!(found.expect("names").1, Spent::default());
    // What was declined has used something too, and it does not say how much.
    let replies = vec![
        whole(Service::Claude, ""),
        whole(Service::Claude, &named(1)),
    ];
    let (found, ..) = done(&names_for(11), claude(), NoVeil, replies);
    let (_, spent) = found.expect("names");
    assert_eq!((spent.used.input, spent.cost), (1_000, None));
}

#[test]
fn what_came_before_a_stop_stays() {
    let fake = Fake::new(vec![whole(Service::Claude, &named(10))]);
    let out = prepare(&names_for(20), claude(), &mut NoVeil).expect("not too much");
    let agreed = agree(out, true, Seen::Pressed).expect("nothing was found");
    let cancel = CancelToken::new();
    let mut kept = Vec::new();
    let mut tell = |step| {
        if let Step::Names { so_far, .. } = step {
            kept = so_far;
        }
        cancel.cancel();
    };
    let answer = fake
        .client()
        .run(agreed, &key(), &NoVeil, &mut tell, &cancel);
    assert_eq!(answer.err(), Some(Trouble::Stopped));
    assert_eq!(
        proposals(&kept),
        (100..110).map(|id| (id, true)).collect::<Vec<_>>()
    );
    assert_eq!(fake.bodies().len(), 1);
}

#[test]
fn nothing_goes_once_it_is_stopped() {
    let fake = Fake::new(Vec::new());
    let out = prepare(&search("x"), claude(), &mut NoVeil).expect("not too much");
    let agreed = agree(out, true, Seen::Nothing).expect("nothing was found");
    let cancel = CancelToken::new();
    cancel.cancel();
    let answer = fake
        .client()
        .run(agreed, &key(), &NoVeil, &mut |_| {}, &cancel);
    assert_eq!(answer.err(), Some(Trouble::Stopped));
    assert_eq!(fake.bodies().len(), 0);
}

/// The next ten would end the same way, and may cost something.
#[test]
fn no_part_follows_a_key_or_money_trouble() {
    for trouble in [
        Trouble::BadKey,
        Trouble::NoCredit,
        Trouble::NoBilling,
        Trouble::SpendLimit,
        Trouble::DayQuota,
        // Nor does one when nobody answers, or the service wants no more for now.
        Trouble::Offline,
        Trouble::Slow,
        Trouble::Blocked,
        Trouble::Personal,
        Trouble::NoModel,
    ] {
        let failed = Reply {
            end: Err(trouble),
            pieces: Vec::new(),
        };
        let replies = vec![whole(Service::Claude, &named(10)), failed];
        let (found, steps, fake) = done(&names_for(30), claude(), NoVeil, replies);
        assert_eq!(found.err(), Some(trouble));
        assert_eq!(steps.len(), 1, "what came stays");
        assert_eq!(fake.bodies().len(), 2);
    }
}

/// What is wrong with one ten says nothing of the next: its files are without a proposal.
#[test]
fn a_part_that_is_no_use_does_not_end_the_rest() {
    for odd in [
        whole(Service::Claude, "sorry"),
        cut("{\"names\":["),
        whole(Service::Claude, ""),
    ] {
        let replies = vec![odd, whole(Service::Claude, &named(10))];
        let (found, steps, _) = done(&names_for(20), claude(), NoVeil, replies);
        let Ok((Found::Names(names), _)) = found else {
            panic!("names");
        };
        assert_eq!(
            proposals(&names),
            (100..120).map(|id| (id, id >= 110)).collect::<Vec<_>>()
        );
        assert_eq!(steps.len(), 2);
    }
    // When none of them is, that is told.
    let replies = vec![whole(Service::Claude, "sorry"), cut("{")];
    let (found, ..) = done(&names_for(20), claude(), NoVeil, replies);
    assert_eq!(found.err(), Some(Trouble::Unusable));
}

/// Twice in all, and not twice for each ten.
#[test]
fn an_errand_repeats_twice_in_all() {
    let replies = vec![
        error(529),
        whole(Service::Claude, &named(10)),
        error(529),
        whole(Service::Claude, &named(10)),
        error(529),
    ];
    let (found, _, fake) = done(&names_for(30), claude(), NoVeil, replies);
    assert_eq!(found.err(), Some(Trouble::Busy { again: true }));
    assert_eq!(fake.bodies().len(), 5);
}

fn texts(steps: &[Step]) -> Vec<&str> {
    steps
        .iter()
        .map(|step| match step {
            Step::Text(text) => text.as_str(),
            Step::Names { .. } => panic!("no names"),
        })
        .collect()
}

#[test]
fn words_come_bit_by_bit_and_clean_at_every_service() {
    let errand = asking(Task::Free("무엇?".to_owned()), vec![source("a.pdf", "b")]);
    for service in Service::ALL {
        let reply = streamed(
            service,
            &[
                "첫\u{202e} 줄\r\n",
                "둘째\u{200b}",
                " 줄\n\n",
                "끝\u{e0041}",
            ],
        );
        let (found, steps, _) = done(&errand, to(service), NoVeil, vec![reply]);
        assert_eq!(
            texts(&steps),
            [
                "첫 줄\n",
                "첫 줄\n둘째",
                "첫 줄\n둘째 줄\n\n",
                "첫 줄\n둘째 줄\n\n끝"
            ],
            "{service:?}"
        );
        let Ok((Found::Text(answer), spent)) = found else {
            panic!("an answer in words");
        };
        assert_eq!(answer.text, "첫 줄\n둘째 줄\n\n끝");
        assert!(!answer.is_cut && answer.used.is_some());
        assert_eq!(spent.cost, cost(to(service), 1));
    }
}

#[test]
fn a_streamed_answer_shows_no_half_token() {
    let mut veil = Hides::new(&["박이안"; 11]);
    veil.words[0] = PUPIL;
    let errand = asking(Task::Summary, vec![source("a.pdf", PUPIL)]);
    let reply = streamed(
        Service::Claude,
        &["학", "생", "1", "1은 학생", "1과 놀았다.\n학생", "1"],
    );
    let (found, steps, _) = done(&errand, claude(), veil, vec![reply]);
    assert_eq!(
        texts(&steps),
        [
            "",
            "",
            "",
            "박이안은 ",
            "박이안은 김하늘과 놀았다.\n",
            "박이안은 김하늘과 놀았다.\n",
        ]
    );
    let Ok((Found::Text(answer), _)) = found else {
        panic!("an answer in words");
    };
    assert_eq!(answer.text, "박이안은 김하늘과 놀았다.\n김하늘");
}

/// The screen takes the text away: what was declined is no answer.
#[test]
fn a_refusal_on_the_way_is_no_answer() {
    let mut reply = streamed(Service::Claude, &["나는"]);
    for piece in &mut reply.pieces {
        *piece = piece.replace("end_turn", "refusal");
    }
    let errand = asking(Task::Summary, vec![source("a.pdf", "b")]);
    let (found, steps, _) = done(&errand, claude(), NoVeil, vec![reply]);
    assert_eq!(found.err(), Some(Trouble::Refused));
    assert_eq!(texts(&steps), ["나는"]);
}

#[test]
fn nothing_that_came_is_told_in_a_log() {
    let name = Name {
        id: 1,
        stem: Some(PUPIL.to_owned()),
    };
    let step = Step::Names {
        done: 1,
        so_far: vec![name.clone()],
    };
    let found = Found::Names(vec![name.clone()]);
    assert_eq!(
        format!("{name:?} {step:?} {found:?}"),
        "Name { .. } Step { .. } Found { .. }"
    );
}
