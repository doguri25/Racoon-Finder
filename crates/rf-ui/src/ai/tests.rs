//! The desk with a store and a way to the services that are made up: no test reaches the store of this
//! system or a service.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rf_ai::find::Wish;
use rf_ai::{
    Agreed, Call, Errand, Found, Grade, Head, Language, NoVeil, Seen, Service, Step, To, Trouble,
    Wire, agree, model, prepare,
};
use rf_core::Secret;
use rf_platform::secrets::{InMemory, NoSecret, SecretStore};
use rf_vfs::CancelToken;
use serde_json::json;

use super::desk::{Desk, Given, Kept, NoAnswer};
use crate::settings::AiSettings;
use crate::stopping::Stopping;

/// Longer than anything here takes. Only a test that fails waits for it.
const LONG: Duration = Duration::from_secs(60);

/// What is under the lock of `of`.
fn held<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().expect("no test panics with it")
}

/// The system's question of a store: who waits for it is told, and it stays open until an answer comes.
#[derive(Debug)]
struct Question {
    is_open: Sender<()>,
    answer: Receiver<()>,
}

impl Question {
    /// Waits for the answer.
    fn show(self) {
        self.is_open.send(()).expect("somebody waits for it");
        self.answer.recv_timeout(LONG).expect("an answer");
    }
}

/// A store that stays, and notes what it is asked for.
#[derive(Debug, Default)]
struct Store {
    has: InMemory,
    asked: Mutex<Vec<String>>,
    /// The next answers to `read`, in the place of what it has.
    troubles: Mutex<VecDeque<NoSecret>>,
    /// It lets nothing be written.
    is_shut: Mutex<Option<NoSecret>>,
    /// It shows this, once, when it is read and may ask, or written to.
    question: Mutex<Option<Question>>,
}

impl Store {
    fn with(keys: &[(&str, &str)]) -> Arc<Store> {
        let store = Store::default();
        for (name, key) in keys {
            store.put(name, key);
        }
        Arc::new(store)
    }

    fn put(&self, name: &str, key: &str) {
        self.has.save(name, &secret(key)).expect("memory");
    }

    /// Opens a question at the next read that may ask, or the next write. Gives what tells that it is open,
    /// and its answer.
    fn ask_next(&self) -> (Receiver<()>, Sender<()>) {
        let (is_open, opened) = mpsc::channel();
        let (answered, answer) = mpsc::channel();
        *held(&self.question) = Some(Question { is_open, answer });
        (opened, answered)
    }

    fn note(&self, what: &str, name: &str) {
        held(&self.asked).push(format!("{what} {name}"));
    }

    /// How often the key of `name` was read.
    fn reads(&self, name: &str) -> usize {
        let read = format!("read {name}");
        held(&self.asked)
            .iter()
            .filter(|asked| **asked == read)
            .count()
    }

    fn text(&self, name: &str) -> Option<String> {
        let secret = self.has.read(name, false).ok()?;
        Some(secret.expose().to_owned())
    }

    fn writes(&self) -> Result<(), NoSecret> {
        let question = held(&self.question).take();
        question.into_iter().for_each(Question::show);
        held(&self.is_shut).map_or(Ok(()), Err)
    }
}

impl SecretStore for Store {
    fn save(&self, name: &str, secret: &Secret) -> Result<(), NoSecret> {
        self.note("save", name);
        self.writes()?;
        self.has.save(name, secret)
    }

    fn read(&self, name: &str, may_ask: bool) -> Result<Secret, NoSecret> {
        self.note("read", name);
        if let Some(trouble) = held(&self.troubles).pop_front() {
            return Err(trouble);
        }
        let question = if may_ask {
            held(&self.question).take()
        } else if held(&self.question).is_some() {
            return Err(NoSecret::MustAsk);
        } else {
            None
        };
        question.into_iter().for_each(Question::show);
        self.has.read(name, may_ask)
    }

    fn is_there(&self, name: &str) -> bool {
        self.note("look", name);
        self.has.is_there(name)
    }

    fn forget(&self, name: &str) -> Result<(), NoSecret> {
        self.note("forget", name);
        self.writes()?;
        self.has.forget(name)
    }

    fn lasts(&self) -> bool {
        true
    }
}

/// What a service answers to a call: its status and its body.
type Reply = Result<(u16, String), Trouble>;

/// A way that reaches nobody: what it is given is asked in the place of a service, and every call counts.
struct Way<F> {
    calls: AtomicUsize,
    answer: F,
}

impl<F> Way<F>
where
    F: Fn(&Call, &CancelToken) -> Reply + Send + Sync,
{
    fn new(answer: F) -> Arc<Way<F>> {
        Arc::new(Way {
            calls: AtomicUsize::new(0),
            answer,
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl<F> Wire for Way<F>
where
    F: Fn(&Call, &CancelToken) -> Reply + Send + Sync,
{
    fn send(
        &self,
        call: &Call,
        hear: &mut dyn FnMut(&[u8]),
        cancel: &CancelToken,
    ) -> Result<Head, Trouble> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (status, body) = (self.answer)(call, cancel)?;
        hear(body.as_bytes());
        Ok(Head {
            status,
            retry_after: None,
        })
    }

    fn wait(&self, _: Duration, _: &CancelToken) -> Result<(), Trouble> {
        Ok(())
    }
}

/// A service that answers everything with conditions for a search.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it is one of the answers of a `Way`, which can be a trouble"
)]
fn answers(call: &Call, _: &CancelToken) -> Reply {
    let conditions = json!({
        "name": "*.hwp", "name_by": "wildcards", "content": null, "content_regex": false,
        "match_case": false, "kind": "all", "size_min_bytes": null, "size_max_bytes": null,
        "date_by": "modified", "from": null, "until": null, "readonly": false, "hidden": false,
        "system": false, "depth": null, "excluded": [], "cannot": [],
    });
    let id = model(call.service(), Grade::Good, false)
        .expect("a model")
        .id;
    let body = json!({
        "content": [{"type": "text", "text": conditions.to_string()}],
        "model": id,
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 1_000, "output_tokens": 100},
    });
    Ok((200, body.to_string()))
}

fn secret(key: &str) -> Secret {
    Secret::new(key.to_owned())
}

/// What became of a key, with no other one left in the store.
fn gone(kept: Kept) -> Given {
    let old_stays = false;
    Given { kept, old_stays }
}

/// What a person agreed to send to `service`, with a key that is a free one or not.
fn agreed(service: Service, is_free: bool) -> Agreed {
    let errand = Errand::Find(Wish {
        sentence: "hwp files".to_owned(),
        today: jiff::civil::date(2027, 1, 1),
        is_windows: true,
        language: Language::English,
    });
    let to = To {
        service,
        grade: Grade::Good,
        spare: false,
        is_free,
    };
    let draft = prepare(&errand, to, &mut NoVeil).expect("a draft");
    agree(draft, true, Seen::Nothing).expect("it was agreed to")
}

/// An open desk.
fn desk(store: &Arc<Store>, wire: Arc<dyn Wire>) -> Desk {
    let store = Arc::<Store>::clone(store);
    let desk = Desk::new(store, wire);
    desk.open();
    desk
}

/// Sends `agreed` while the service `now` is chosen.
fn run(desk: &Desk, agreed: Agreed, now: Service) -> Result<Found, NoAnswer> {
    send(desk, agreed, now, &CancelToken::new())
}

fn send(
    desk: &Desk,
    agreed: Agreed,
    now: Service,
    cancel: &CancelToken,
) -> Result<Found, NoAnswer> {
    let mut tell = |_: Step| {};
    desk.run(agreed, now, &NoVeil, &mut tell, cancel)
        .map(|(found, _)| found)
}

/// Whether `answer` says that everything was stopped.
fn is_stopped<T>(answer: &Result<T, NoAnswer>) -> bool {
    matches!(answer, Err(NoAnswer::Trouble(Trouble::Stopped)))
}

#[test]
fn the_store_is_read_once_and_not_before_it_is_needed() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let way = Way::new(answers);
    let desk = desk(&store, way.clone());
    assert!(held(&store.asked).is_empty(), "nobody asked anything yet");
    assert!(!desk.unlock(Service::Claude, false).expect("a key"));
    for _ in 0..2 {
        desk.unlock(Service::Claude, true).expect("the same key");
        let found = run(&desk, agreed(Service::Claude, false), Service::Claude);
        let Ok(Found::Find(found)) = found else {
            panic!("no conditions");
        };
        assert_eq!(found.name.as_deref(), Some("*.hwp"));
    }
    assert_eq!(*held(&store.asked), ["read ai.claude"]);
    assert_eq!(way.calls(), 2);
}

/// Two windows that want the key at once show one question of the system.
#[test]
fn two_windows_that_ask_at_once_read_the_store_once() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let (opened, answered) = store.ask_next();
    let desk = desk(&store, Way::new(answers));
    thread::scope(|scope| {
        let first = scope.spawn(|| desk.unlock(Service::Claude, true));
        opened.recv_timeout(LONG).expect("the question is open");
        let second = scope.spawn(|| desk.unlock(Service::Claude, true));
        answered.send(()).expect("it waits");
        for window in [first, second] {
            assert!(!window.join().expect("no panic").expect("a key"));
        }
    });
    assert_eq!(store.reads("ai.claude"), 1);
}

#[test]
fn a_desk_that_is_closed_reads_nothing_and_sends_nothing() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let way = Way::new(answers);
    let desk = Desk::new(store.clone(), way.clone());
    assert!(is_stopped(&desk.unlock(Service::Claude, true)));
    let cancel = CancelToken::new();
    assert!(is_stopped(&desk.check(Service::Claude, &cancel)));
    let sent = run(&desk, agreed(Service::Claude, false), Service::Claude);
    assert!(is_stopped(&sent));
    assert!(held(&store.asked).is_empty());
    assert_eq!(way.calls(), 0);
}

#[test]
fn a_wrong_key_is_read_anew() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let way = Way::new(|_: &Call, _: &CancelToken| Ok((401, "{}".to_owned())));
    let desk = desk(&store, way);
    for reads in 1..=2 {
        desk.unlock(Service::Claude, false).expect("a key");
        let sent = run(&desk, agreed(Service::Claude, false), Service::Claude);
        assert!(matches!(sent, Err(NoAnswer::Trouble(Trouble::BadKey))));
        assert_eq!(store.reads("ai.claude"), reads);
    }
    let checked = desk.check(Service::Claude, &CancelToken::new());
    assert!(matches!(checked, Err(NoAnswer::Trouble(Trouble::BadKey))));
    assert_eq!(store.reads("ai.claude"), 3);
    desk.unlock(Service::Claude, false).expect("a key");
    assert_eq!(
        store.reads("ai.claude"),
        4,
        "a look at the key tells it too"
    );
}

/// The answer to the old key says nothing about the one that was given while it was under way.
#[test]
fn a_key_given_while_the_old_one_is_refused_stays() {
    let store = Store::with(&[("ai.claude", "sk-old")]);
    let (begun, begins) = mpsc::channel();
    let (go_on, goes_on) = mpsc::channel();
    let goes_on = Mutex::new(goes_on);
    let way = Way::new(move |_: &Call, _: &CancelToken| {
        begun.send(()).expect("the test waits");
        held(&goes_on).recv_timeout(LONG).expect("it goes on");
        Ok((401, "{}".to_owned()))
    });
    let desk = desk(&store, way);
    desk.unlock(Service::Claude, false).expect("a key");
    thread::scope(|scope| {
        let sent = scope.spawn(|| run(&desk, agreed(Service::Claude, false), Service::Claude));
        begins.recv_timeout(LONG).expect("it is under way");
        let given = desk.keep(Service::Claude, secret("sk-new"), true);
        assert_eq!(given.kept, Kept::Stored);
        go_on.send(()).expect("it waits");
        let sent = sent.join().expect("no panic");
        assert!(matches!(sent, Err(NoAnswer::Trouble(Trouble::BadKey))));
    });
    desk.unlock(Service::Claude, false).expect("the new key");
    assert_eq!(store.reads("ai.claude"), 1, "it was in memory all along");
}

#[test]
fn a_key_is_stored_or_kept_for_this_run() {
    let store = Store::with(&[]);
    let desk = desk(&store, Way::new(answers));
    assert!(matches!(
        desk.unlock(Service::Claude, false),
        Err(NoAnswer::NoKey)
    ));
    let given = desk.keep(Service::Claude, secret("sk-1"), true);
    assert_eq!(given, gone(Kept::Stored));
    assert_eq!(store.text("ai.claude").as_deref(), Some("sk-1"));
    desk.unlock(Service::Claude, false).expect("a key");
    assert_eq!(store.reads("ai.claude"), 1, "only when there was none");
}

#[test]
fn a_key_for_this_run_is_not_stored() {
    let store = Store::with(&[("ai.claude", "sk-old")]);
    let way = Way::new(answers);
    let desk = desk(&store, way.clone());
    let given = desk.keep(Service::Claude, secret("sk-1"), false);
    assert_eq!(given, gone(Kept::ThisRun));
    assert_eq!(store.text("ai.claude"), None, "nor does the old one stay");
    desk.unlock(Service::Claude, false).expect("a key");
    run(&desk, agreed(Service::Claude, false), Service::Claude).expect("an answer");
    assert_eq!(store.reads("ai.claude"), 0);

    // It was to be stored, and the store does not want it.
    *held(&store.is_shut) = Some(NoSecret::Refused);
    let given = desk.keep(Service::ChatGpt, secret("sk-2"), true);
    assert_eq!(given, gone(Kept::NotStored), "there was none before it");
    assert_eq!(store.text("ai.chatgpt"), None);
    desk.unlock(Service::ChatGpt, false).expect("a key");
    assert_eq!(store.reads("ai.chatgpt"), 0);
}

/// The person wants nothing left on a shared computer, or gives another key, and the system does not let
/// the old one go: the windows have to say so, and offer to forget it, when the app runs again too.
#[test]
fn an_old_key_that_does_not_go_is_told() {
    let store = Store::with(&[("ai.claude", "sk-old")]);
    let desk = desk(&store, Way::new(answers));
    *held(&store.is_shut) = Some(NoSecret::Refused);
    for (stays, kept) in [(false, Kept::ThisRun), (true, Kept::NotStored)] {
        let given = desk.keep(Service::Claude, secret("sk-1"), stays);
        let old_stays = true;
        assert_eq!(given, Given { kept, old_stays });
        assert_eq!(store.text("ai.claude").as_deref(), Some("sk-old"));
        // Until then the new one is asked with.
        desk.unlock(Service::Claude, false).expect("a key");
        assert_eq!(store.reads("ai.claude"), 0);
    }
    *held(&store.is_shut) = None;
    desk.forget(Service::Claude).expect("forgotten");
    assert_eq!(store.text("ai.claude"), None);
}

/// Linux and the portable copy.
#[test]
fn where_nothing_lasts_a_key_is_for_this_run() {
    let way = Way::new(answers);
    let desk = Desk::new(Arc::new(InMemory::default()), way);
    desk.open();
    assert!(!desk.lasts());
    let given = desk.keep(Service::Gemini, secret("AIza-1"), true);
    assert_eq!(given, gone(Kept::ThisRun));
    assert!(desk.unlock(Service::Gemini, false).expect("a key"));
    desk.set_billed(true).expect("noted");
    assert!(!desk.unlock(Service::Gemini, false).expect("a key"));
    drop(desk.stop_all());
    desk.open();
    let unlocked = desk.unlock(Service::Gemini, true);
    assert!(matches!(unlocked, Err(NoAnswer::NoKey)));
}

#[test]
fn a_new_gemini_key_is_free_until_said_otherwise() {
    let store = Store::with(&[]);
    let desk = desk(&store, Way::new(answers));
    let is_free = || desk.unlock(Service::Gemini, false).expect("a key");
    assert_eq!(desk.set_billed(true), Err(NoSecret::Missing), "no key yet");
    for stays in [true, false, true] {
        desk.keep(Service::Gemini, secret("AIza-1"), stays);
        assert!(is_free(), "the key before it was paid for");
        desk.set_billed(true).expect("noted");
        assert!(!is_free());
    }
    assert!(store.text("ai.gemini-billed").is_some());
    // The store says it again after the key was forgotten in memory.
    drop(desk.stop_all());
    desk.open();
    assert!(!is_free());
    desk.set_billed(false).expect("noted");
    assert!(is_free());
    assert_eq!(store.text("ai.gemini-billed"), None);
    // Without the store's word it counts as free at once, and as paid for only after it.
    *held(&store.is_shut) = Some(NoSecret::Failed(5));
    assert_eq!(desk.set_billed(true), Err(NoSecret::Failed(5)));
    assert!(is_free());
    *held(&store.is_shut) = None;
    desk.set_billed(true).expect("noted");
    *held(&store.is_shut) = Some(NoSecret::Failed(5));
    assert_eq!(desk.set_billed(false), Err(NoSecret::Failed(5)));
    assert!(is_free());
    // The others have no such key.
    *held(&store.is_shut) = None;
    desk.keep(Service::Claude, secret("sk-1"), true);
    assert!(!desk.unlock(Service::Claude, false).expect("a key"));
}

/// The settings window says what the key counts as, and the key is not read for it.
#[test]
fn what_is_noted_of_a_gemini_key_is_said_without_reading_it() {
    let store = Store::with(&[("ai.gemini", "AIza-1"), ("ai.gemini-billed", "1")]);
    let desk = desk(&store, Way::new(answers));
    assert!(desk.is_billed());
    assert_eq!(store.reads("ai.gemini"), 0);
    // The store could not take it back, but until the app ends the key counts as a free one.
    desk.unlock(Service::Gemini, false).expect("a key");
    *held(&store.is_shut) = Some(NoSecret::Failed(5));
    assert!(desk.set_billed(false).is_err());
    assert!(!desk.is_billed());
    *held(&store.is_shut) = None;
    desk.keep(Service::Gemini, secret("AIza-2"), false);
    assert!(!desk.is_billed(), "nobody said it of the new one");
    desk.set_billed(true).expect("noted");
    assert!(desk.is_billed());
}

/// A mark that cannot be taken away would be said of the new key too, so that one is not stored.
#[test]
fn what_was_said_of_the_old_key_is_not_said_of_the_new_one() {
    let store = Store::with(&[("ai.gemini", "AIza-old"), ("ai.gemini-billed", "1")]);
    let desk = desk(&store, Way::new(answers));
    *held(&store.is_shut) = Some(NoSecret::Refused);
    let given = desk.keep(Service::Gemini, secret("AIza-new"), true);
    assert_eq!(given.kept, Kept::NotStored);
    assert!(desk.unlock(Service::Gemini, false).expect("a key"));
    assert!(!held(&store.asked).contains(&"save ai.gemini".to_owned()));
}

#[test]
fn settings_from_another_computer_do_not_make_a_key_paid() {
    let store = Store::with(&[("ai.gemini", "AIza-1")]);
    let desk = desk(&store, Way::new(answers));
    let text = "on = true\nservice = \"gemini\"\nkeyed = [\"gemini\", \"claude\"]\n\
                told = [\"gemini:sentence\"]\nbilled = true\ngemini-billed = true\n";
    let ai: AiSettings = toml::from_str(text).expect("settings");
    assert!(ai.is_ready());
    let is_free = desk.unlock(ai.service, false).expect("a key");
    assert!(is_free);
    let to = agreed(ai.service, is_free).to();
    assert!(!ai.is_told(to), "what was read there was of another key");
    // A key that is only in the settings is none.
    let unlocked = desk.unlock(Service::Claude, false);
    assert!(matches!(unlocked, Err(NoAnswer::NoKey)));
}

#[test]
fn the_first_read_does_not_ask() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let (opened, answered) = store.ask_next();
    let way = Way::new(answers);
    let desk = desk(&store, way.clone());
    let unlocked = desk.unlock(Service::Claude, false);
    assert!(matches!(unlocked, Err(NoAnswer::MustAsk)));
    let checked = desk.check(Service::Claude, &CancelToken::new());
    assert!(matches!(checked, Err(NoAnswer::MustAsk)));
    assert!(opened.try_recv().is_err(), "no window of the system opened");
    answered.send(()).expect("the question is there");
    desk.unlock(Service::Claude, true).expect("a key");
    opened.try_recv().expect("now it did");
    assert_eq!(way.calls(), 0);
}

#[test]
fn a_key_that_cannot_be_had_is_told_apart_from_none() {
    let store = Store::with(&[("ai.claude", "sk-1"), ("ai.chatgpt", "two words")]);
    let desk = desk(&store, Way::new(answers));
    for trouble in [NoSecret::Refused, NoSecret::Failed(-25_293)] {
        held(&store.troubles).push_back(trouble);
        let unlocked = desk.unlock(Service::Claude, true);
        assert!(matches!(unlocked, Err(NoAnswer::KeyKept)));
    }
    desk.unlock(Service::Claude, true)
        .expect("the person said yes");
    // What somebody wrote into the store by hand.
    let unlocked = desk.unlock(Service::ChatGpt, false);
    assert!(matches!(unlocked, Err(NoAnswer::KeyKept)));
}

/// The person closes the app, or switches AI off, while the system asks for the password.
#[test]
fn a_stop_during_the_question_sends_nothing() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let (opened, answered) = store.ask_next();
    let way = Way::new(answers);
    let desk = desk(&store, way.clone());
    thread::scope(|scope| {
        let window = scope.spawn(|| {
            desk.unlock(Service::Claude, true)?;
            run(&desk, agreed(Service::Claude, false), Service::Claude)
        });
        opened.recv_timeout(LONG).expect("the question is open");
        drop(desk.stop_all());
        // Switched on again at once: what was asked before that is not for now.
        desk.open();
        answered.send(()).expect("it waits");
        assert!(is_stopped(&window.join().expect("no panic")));
    });
    assert_eq!(way.calls(), 0);
    desk.unlock(Service::Claude, false).expect("a key");
    assert_eq!(
        store.reads("ai.claude"),
        2,
        "the key did not stay in memory"
    );
}

#[test]
fn the_end_does_not_wait_for_the_question() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let (opened, answered) = store.ask_next();
    let desk = desk(&store, Way::new(answers));
    thread::scope(|scope| {
        let window = scope.spawn(|| desk.unlock(Service::Claude, true));
        opened.recv_timeout(LONG).expect("the question is open");
        // The question is open all the while.
        assert!(desk.stop_all().wait(Duration::ZERO));
        assert!(!window.is_finished());
        answered.send(()).expect("it waits");
        assert!(is_stopped(&window.join().expect("no panic")));
    });
}

/// A stop that comes between the key and the start: the errand's own, and that of everything.
#[test]
fn a_stop_before_the_start_sends_nothing() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let way = Way::new(answers);
    let desk = desk(&store, way.clone());
    desk.unlock(Service::Claude, false).expect("a key");
    let cancel = CancelToken::new();
    cancel.cancel();
    let sent = send(
        &desk,
        agreed(Service::Claude, false),
        Service::Claude,
        &cancel,
    );
    assert!(is_stopped(&sent));
    assert!(is_stopped(&desk.check(Service::Claude, &cancel)));
    drop(desk.stop_all());
    let sent = run(&desk, agreed(Service::Claude, false), Service::Claude);
    assert!(is_stopped(&sent));
    assert_eq!(way.calls(), 0);
}

#[test]
fn another_service_or_key_gives_the_draft_back() {
    let store = Store::with(&[("ai.claude", "sk-1"), ("ai.gemini", "AIza-1")]);
    let way = Way::new(answers);
    let desk = desk(&store, way.clone());
    let comes_back = |agreed: Agreed, now: Service| {
        let to = agreed.to();
        match run(&desk, agreed, now) {
            Err(NoAnswer::Changed(draft)) => assert_eq!(draft.to(), to),
            other => panic!("it went, or ended otherwise: {}", other.is_ok()),
        }
    };
    // The key was never read, or is gone.
    comes_back(agreed(Service::Claude, false), Service::Claude);
    assert_eq!(store.reads("ai.claude"), 0);
    desk.unlock(Service::Claude, false).expect("a key");
    desk.unlock(Service::Gemini, false).expect("a key");
    comes_back(agreed(Service::Claude, false), Service::Gemini);
    // It is a free one, and was shown as one that is paid for; then the other way round.
    comes_back(agreed(Service::Gemini, false), Service::Gemini);
    desk.set_billed(true).expect("noted");
    comes_back(agreed(Service::Gemini, true), Service::Gemini);
    desk.forget(Service::Claude).expect("forgotten");
    comes_back(agreed(Service::Claude, false), Service::Claude);
    assert_eq!(way.calls(), 0);
    // Another key on the same terms.
    desk.keep(Service::Claude, secret("sk-2"), true);
    run(&desk, agreed(Service::Claude, false), Service::Claude).expect("an answer");
    assert_eq!(way.calls(), 1);
}

#[test]
fn switching_off_forgets_what_is_in_memory() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let desk = desk(&store, Way::new(answers));
    desk.unlock(Service::Claude, false).expect("a key");
    desk.keep(Service::ChatGpt, secret("sk-2"), false);
    desk.keep(Service::Gemini, secret("AIza-1"), false);
    desk.set_billed(true).expect("noted");
    assert!(desk.stop_all().wait(Duration::ZERO));
    assert!(is_stopped(&desk.unlock(Service::Claude, false)));
    desk.open();
    desk.unlock(Service::Claude, false)
        .expect("the store has it");
    assert_eq!(store.reads("ai.claude"), 2);
    for service in [Service::ChatGpt, Service::Gemini] {
        let unlocked = desk.unlock(service, false);
        assert!(matches!(unlocked, Err(NoAnswer::NoKey)));
    }
    // Nor does a word about the key that is gone stay.
    desk.keep(Service::Gemini, secret("AIza-2"), false);
    assert!(desk.unlock(Service::Gemini, false).expect("a key"));
    // A key that is given after the end is kept nowhere, and the store has what it had.
    drop(desk.stop_all());
    for stays in [false, true] {
        let given = desk.keep(Service::ChatGpt, secret("sk-3"), stays);
        assert_eq!(given, gone(Kept::Nowhere));
        let given = desk.keep(Service::Claude, secret("sk-4"), stays);
        let (kept, old_stays) = (Kept::Nowhere, true);
        assert_eq!(given, Given { kept, old_stays });
    }
    assert_eq!(store.text("ai.claude").as_deref(), Some("sk-1"));
    desk.open();
    let unlocked = desk.unlock(Service::ChatGpt, false);
    assert!(matches!(unlocked, Err(NoAnswer::NoKey)));
    desk.unlock(Service::Claude, false)
        .expect("the store has it");
    assert_eq!(store.reads("ai.claude"), 3);
}

/// The app is removed from the computer while the system asks about a key that is being stored, and while
/// another window wants to store one: once the keys are said to be gone, there is none.
#[test]
fn a_removal_leaves_no_key_that_was_just_given() {
    let store = Store::with(&[("ai.claude", "sk-old")]);
    let (opened, answered) = store.ask_next();
    let desk = desk(&store, Way::new(answers));
    let names = ["ai.claude", "ai.chatgpt"];
    let (begun, begins) = mpsc::channel();
    let empty = || {
        begun.send(()).expect("the test listens");
        names.iter().try_for_each(|name| store.has.forget(name))
    };
    thread::scope(|scope| {
        let first = scope.spawn(|| desk.keep(Service::Claude, secret("sk-1"), true));
        opened.recv_timeout(LONG).expect("the question is open");
        let removal = scope.spawn(|| desk.forget_all(empty));
        // Nothing is forgotten before the first one is through: it would come after that.
        let begins = begins.recv_timeout(Duration::from_millis(100));
        let second = scope.spawn(|| desk.keep(Service::ChatGpt, secret("sk-2"), true));
        answered.send(()).expect("it waits");
        assert_eq!(removal.join().expect("no panic"), Ok(()));
        assert_eq!(first.join().expect("no panic").kept, Kept::Stored);
        second.join().expect("no panic");
        for name in names {
            assert_eq!(store.text(name), None, "{name}");
        }
        assert!(begins.is_err(), "the store was emptied under the question");
    });
    let given = desk.keep(Service::Claude, secret("sk-3"), true);
    assert_eq!(given, gone(Kept::Nowhere));
    assert_eq!(store.text("ai.claude"), None);
}

/// A key that the store does not let go is told to who removes the app, and nothing goes with it.
#[test]
fn a_removal_tells_of_a_key_that_stays_and_stops_everything() {
    let store = Store::with(&[("ai.claude", "sk-1")]);
    let desk = desk(&store, Way::new(answers));
    desk.unlock(Service::Claude, false).expect("a key");
    let refused = Err(NoSecret::Refused);
    assert_eq!(desk.forget_all(|| refused), refused);
    assert!(is_stopped(&desk.unlock(Service::Claude, false)));
}

/// A service that does not answer until it is stopped. The other end hears of each call as it begins.
fn hangs() -> (Arc<dyn Wire>, Receiver<()>) {
    let (begun, begins) = mpsc::channel();
    let way = Way::new(move |_: &Call, cancel: &CancelToken| {
        begun.send(()).expect("the test waits");
        let given_up = Instant::now() + LONG;
        while !cancel.is_cancelled() && Instant::now() < given_up {
            thread::sleep(Duration::from_millis(1));
        }
        Err(Trouble::Stopped)
    });
    (way, begins)
}

#[test]
fn stop_all_ends_what_goes() {
    let store = Store::with(&[("ai.claude", "sk-1"), ("ai.chatgpt", "sk-2")]);
    let (way, begins) = hangs();
    let desk = desk(&store, way);
    desk.unlock(Service::Claude, false).expect("a key");
    thread::scope(|scope| {
        let sent = scope.spawn(|| run(&desk, agreed(Service::Claude, false), Service::Claude));
        let checked = scope.spawn(|| desk.check(Service::ChatGpt, &CancelToken::new()));
        for _ in 0..2 {
            begins.recv_timeout(LONG).expect("it is under way");
        }
        let stopping: Stopping = desk.stop_all();
        assert!(stopping.wait(LONG));
        assert!(is_stopped(&sent.join().expect("no panic")));
        assert!(is_stopped(&checked.join().expect("no panic")));
    });
    // The second time there is nothing left to wait for.
    assert!(desk.stop_all().wait(Duration::ZERO));
}

#[test]
fn a_key_that_is_forgotten_stops_what_goes_with_it() {
    let store = Store::with(&[("ai.claude", "sk-1"), ("ai.gemini", "AIza-1")]);
    store.put("ai.gemini-billed", "1");
    let (way, begins) = hangs();
    let desk = desk(&store, way);
    desk.unlock(Service::Claude, false).expect("a key");
    desk.unlock(Service::Gemini, false).expect("a key");
    thread::scope(|scope| {
        let (claude, gemini) = (
            scope.spawn(|| run(&desk, agreed(Service::Claude, false), Service::Claude)),
            scope.spawn(|| run(&desk, agreed(Service::Gemini, false), Service::Gemini)),
        );
        for _ in 0..2 {
            begins.recv_timeout(LONG).expect("it is under way");
        }
        desk.forget(Service::Claude).expect("forgotten");
        assert!(is_stopped(&claude.join().expect("no panic")));
        assert!(!gemini.is_finished(), "the other one goes on");
        desk.forget(Service::Gemini).expect("forgotten");
        assert!(is_stopped(&gemini.join().expect("no panic")));
    });
    for name in ["ai.claude", "ai.gemini", "ai.gemini-billed"] {
        assert_eq!(store.text(name), None, "{name}");
    }
    // The store that keeps it says so, and the memory has it no more.
    desk.keep(Service::Claude, secret("sk-2"), true);
    *held(&store.is_shut) = Some(NoSecret::Refused);
    assert_eq!(desk.forget(Service::Claude), Err(NoSecret::Refused));
    let reads = store.reads("ai.claude");
    desk.unlock(Service::Claude, false)
        .expect("the store has it");
    assert_eq!(store.reads("ai.claude"), reads + 1);
}

/// The settings of a computer that stores keys, read on one that does not.
#[test]
fn a_start_opens_the_desk_only_when_ai_is_on_and_reads_nothing() {
    let settings = |text: &str| -> AiSettings { toml::from_str(text).expect("settings") };
    let keyed = "keyed = [\"claude\"]\n";
    for (text, is_open) in [
        (keyed.to_owned(), false),
        (format!("on = true\nnever = 7\n{keyed}"), false),
        (format!("on = true\n{keyed}"), true),
    ] {
        let store = Store::with(&[("ai.claude", "sk-1")]);
        let desk = Desk::new(store.clone(), Way::new(answers));
        let mut ai = settings(&text);
        super::start(&desk, &mut ai);
        assert!(held(&store.asked).is_empty(), "{text}");
        assert!(ai.has_key(Service::Claude), "{text}");
        let unlocked = desk.unlock(Service::Claude, false);
        assert_eq!(unlocked.is_ok(), is_open, "{text}");
    }
    let mut ai = settings(&format!("on = true\n{keyed}"));
    super::start(&Desk::apart(), &mut ai);
    assert!(ai.on && !ai.is_ready());
}

#[test]
fn a_desk_apart_reaches_nobody_and_shows_nothing() {
    let desk = Desk::apart();
    desk.open();
    assert!(!desk.lasts());
    desk.keep(Service::Claude, secret("sk-1"), true);
    let sent = run(&desk, agreed(Service::Claude, false), Service::Claude);
    assert!(matches!(sent, Err(NoAnswer::Trouble(Trouble::NoCurl))));
    assert_eq!(format!("{desk:?}"), "Desk { .. }");
}
