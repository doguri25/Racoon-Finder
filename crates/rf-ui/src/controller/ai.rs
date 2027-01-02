//! The settings of AI (보기 ▸ 설정 ▸ AI…, AI-01 to AI-04): the calls of its window, and what is done for it on
//! workers, which wait for the store of the system and for the services.
//!
//! **A key passes here once**: from its field to the worker that keeps it ([`Controller::ai_key_given`]). It
//! is in no effect, in no state and in no view.
//!
//! What became of a key is told to the settings whether its window is there still or not, and when the
//! main window closed meanwhile to another one.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rf_ai::{Page, Service, key_from, looks_like};
use rf_core::{Secret, VPath};
use rf_vfs::CancelToken;

use super::formats::{self, WrittenBy};
use super::newest::{Job, Newest, Outcome};
use super::{Controller, post, with};
use crate::MainWindow;
use crate::ai::desk::{Given, Kept, NoAnswer};
use crate::ai::never::Never;
use crate::settings::AiSettings;
use crate::state::{AiDraft, AiTask, AppState, Effect};
use crate::ui_bridge;
use crate::windows::{self, WindowId};
use crate::words;

/// What the controller keeps of the settings window.
pub(super) struct AiWindow {
    /// What its view was made of last: it is made only when that is otherwise, not at each redraw.
    shown: RefCell<Option<Shown>>,
    check: Check,
    looks: Looks,
}

impl AiWindow {
    /// That of the window `id`. Nothing is started for it.
    pub(super) fn new(id: WindowId) -> AiWindow {
        AiWindow {
            shown: RefCell::default(),
            check: Check::default(),
            looks: Looks::new(id),
        }
    }
}

#[derive(PartialEq)]
struct Shown {
    settings: AiSettings,
    draft: AiDraft,
    is_changing: bool,
    add: Option<VPath>,
    by: WrittenBy,
}

/// The check that runs for the window, which ends with the main window: nobody else waits for it.
#[derive(Default)]
struct Check(RefCell<Option<CancelToken>>);

impl Check {
    fn start(&self) -> CancelToken {
        let token = CancelToken::new();
        self.stop();
        *self.0.borrow_mut() = Some(token.clone());
        token
    }

    fn stop(&self) {
        if let Some(token) = self.0.borrow_mut().take() {
            token.cancel();
        }
    }
}

impl Drop for Check {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a look found, for the state of the window.
type Told = Box<dyn FnOnce(&mut AppState) + Send>;

/// A look at what only the store or the disks know.
struct Look(Box<dyn FnOnce() -> Told + Send>);

/// The workers of the looks of a window. Only the newest look counts: one that waits goes as the next comes,
/// and a disk that does not answer holds one thread, however often the window asks. The store has a worker of
/// its own, as what it says is not to wait for such a disk.
struct Looks {
    store: Newest<Look, Told>,
    disks: Newest<Look, Told>,
    /// What they found, until the controller takes it ([`Controller::take_looks`]).
    found: Arc<Mutex<Vec<Told>>>,
}

impl Job for Look {
    type Ticket = ();

    fn slot(&self) -> u64 {
        0
    }

    fn ticket(&self) {}
}

impl Look {
    fn new<T>(find: impl FnOnce() -> T + Send + 'static) -> Look
    where
        T: FnOnce(&mut AppState) + Send + 'static,
    {
        Look(Box::new(move || Box::new(find())))
    }
}

impl Looks {
    /// Those of the window `id`. A thread starts with the first look.
    fn new(id: WindowId) -> Looks {
        let found = Arc::<Mutex<Vec<Told>>>::default();
        let worker = |name| {
            let found = Arc::clone(&found);
            let deliver = move |outcome| {
                // Without an answer the window shows less.
                if let Outcome::Done(told) = outcome {
                    lock(&found).push(told);
                    post(id, Controller::take_looks);
                }
            };
            Newest::new(
                name,
                Duration::ZERO,
                |look: Look, _| Some((look.0)()),
                deliver,
            )
        };
        Looks {
            store: worker("rf-ui-ai-store"),
            disks: worker("rf-ui-ai-disks"),
            found: Arc::clone(&found),
        }
    }

    fn take(&self) -> Vec<Told> {
        std::mem::take(&mut *lock(&self.found))
    }
}

fn lock(found: &Mutex<Vec<Told>>) -> MutexGuard<'_, Vec<Told>> {
    found.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn connect(window: &MainWindow, id: WindowId) {
    window.on_ai_chosen(move |name, at| {
        with(id, |c| c.ai_chosen(&name, at));
    });
    window.on_ai_key_given(move |text| {
        with(id, |c| c.ai_key_given(&text));
    });
    window.on_ai_stop_after(|stops, stop, step| {
        use slint::Model;
        ui_bridge::ai_stop_after(&stops.iter().collect::<Vec<_>>(), stop, step)
    });
}

/// Does `work` on a thread of its own. `false`: none could start, and nothing was done.
#[cfg(not(test))]
fn on_worker(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    let thread = std::thread::Builder::new().name(name.to_owned());
    thread.spawn(work).is_ok()
}

/// The tests have it done at once, and hear of it when they let the event loop turn.
#[cfg(test)]
fn on_worker(_name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    work();
    true
}

/// What `work` gives, or `or` when it panics: the window waits for an answer, and would for good.
fn answer<T>(work: impl FnOnce() -> T, or: T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or(or)
}

impl Controller {
    /// Something in the settings window was pressed or chosen.
    fn ai_chosen(&self, name: &str, at: i32) {
        self.update(|state| match name {
            "switch" => state.ai_switched(),
            "company" => ui_bridge::ai_service(at)
                .map(|service| state.ai_service_chosen(service))
                .unwrap_or_default(),
            "grade" => ui_bridge::ai_grade(at)
                .map(|grade| state.ai_grade_chosen(grade))
                .unwrap_or_default(),
            "page" => {
                let pages = [Page::Join, Page::Billing, Page::Keys];
                let page = usize::try_from(at).ok().and_then(|at| pages.get(at));
                page.map(|page| state.ai_browse(*page)).unwrap_or_default()
            }
            "stays" => {
                state.ai_stays_flipped();
                Vec::new()
            }
            "again" => state.ai_enters(),
            "check" => state.ai_check(false),
            "stop" => state.ai_check_stopped(),
            "forget" => state.ai_forget(),
            "help" => usize::try_from(at)
                .map(|at| state.ai_note_pressed(at))
                .unwrap_or_default(),
            "paid" => state.ai_paid_flipped(),
            "add" => state.ai_folder_added(),
            "remove" => usize::try_from(at)
                .map(|at| state.ai_folder_removed(at))
                .unwrap_or_default(),
            _ => Vec::new(),
        });
    }

    /// 저장: `text` is what was in the field of the key, which is empty again by now.
    fn ai_key_given(&self, text: &str) {
        let key = match key_from(text) {
            Ok(key) => key,
            Err(why) => {
                return self.update(|state| {
                    state.ai_key_refused(why);
                    Vec::new()
                });
            }
        };
        let mut wanted = None;
        self.update(|state| {
            wanted = state.ai_key_given();
            Vec::new()
        });
        if let Some((service, stays)) = wanted {
            self.keep_key(service, key, stays);
        }
    }

    fn keep_key(&self, service: Service, key: Secret, stays: bool) {
        let other = looks_like(&key).filter(|other| *other != service);
        let had_one = self.settings.borrow().ai.keyed.contains(&service);
        // Nobody knows what became of the key from before.
        let lost = Given {
            kept: Kept::Nowhere,
            old_stays: had_one,
        };
        let (id, desk) = (self.id, self.ai.clone());
        let started = on_worker("rf-ui-ai-keep", move || {
            let given = answer(|| desk.keep(service, key, stays), lost);
            windows::post_or_active(id, move |c| {
                c.update(|state| state.ai_key_kept(service, given, other));
            });
        });
        if !started {
            self.update(|state| state.ai_key_kept(service, lost, None));
            self.notice(words::background_failed());
        }
    }

    /// Carries out a step of the settings of AI ([`Effect::Ai`](crate::state::Effect)).
    pub(super) fn ai_task(&self, task: AiTask) {
        match task {
            AiTask::Open => self.ai.open(),
            // Who only switches off does not wait for what stops.
            AiTask::Close => drop(self.ai.stop_all()),
            AiTask::Share => self.share_ai(AppState::set_ai_settings),
            AiTask::KeyIsOther(service) => {
                self.share_ai(|state, settings| state.ai_key_is_other(service, settings));
            }
            AiTask::Forget(service) => self.forget_key(service),
            AiTask::Bill(is_paid) => self.bill_key(is_paid),
            AiTask::Look {
                number,
                key,
                folders,
            } => self.look_for_ai(number, key, folders),
            AiTask::Check {
                number,
                service,
                may_ask,
            } => self.check_key(number, service, may_ask),
            AiTask::StopCheck => self.ai_window.check.stop(),
            AiTask::Browse(service, page) => self.browse(service.page(page)),
        }
    }

    /// Gives the settings of AI to every other window at once, which each one takes with `take`. The way of
    /// the other settings leaves out what the file does not say ([`AiSettings::this_run`]), and takes a redraw.
    fn share_ai(&self, take: impl Fn(&mut AppState, AiSettings) -> Vec<Effect>) {
        let ai = self
            .state
            .borrow()
            .as_ref()
            .map(|state| state.ai_settings().clone());
        let Some(ai) = ai else {
            return;
        };
        self.settings.borrow_mut().ai = ai.clone();
        for other in windows::others(self.id) {
            with(other, |c| {
                c.update(|state| take(state, ai.clone()));
            });
        }
    }

    fn forget_key(&self, service: Service) {
        let (id, desk) = (self.id, self.ai.clone());
        let started = on_worker("rf-ui-ai-forget", move || {
            let is_gone = answer(|| desk.forget(service).is_ok(), false);
            windows::post_or_active(id, move |c| {
                c.update(|state| state.ai_forgotten(service, is_gone));
            });
        });
        if !started {
            self.update(|state| state.ai_forgotten(service, false));
        }
    }

    fn bill_key(&self, is_paid: bool) {
        let (id, desk) = (self.id, self.ai.clone());
        let started = on_worker("rf-ui-ai-bill", move || {
            let is_noted = answer(|| desk.set_billed(is_paid).is_ok(), false);
            windows::post_or_active(id, move |c| {
                c.update(|state| state.ai_billed(is_noted));
                // It is no setting: another window that shows it looks for itself.
                for other in windows::others(c.id) {
                    with(other, |c| c.update(AppState::ai_look));
                }
            });
        });
        if !started {
            self.update(|state| state.ai_billed(false));
        }
    }

    /// Looks for what the window shows and only the store and the disks know. Without an answer it shows
    /// less, and the key counts as one that is not paid for.
    fn look_for_ai(&self, number: u64, key: bool, folders: Vec<String>) {
        let looks = &self.ai_window.looks;
        // (Where no thread can start, the looks come to nothing as those that fail.)
        if key {
            let desk = Arc::clone(&self.ai);
            let _ = looks.store.submit(Look::new(move || {
                let is_paid = desk.is_billed();
                move |state: &mut AppState| state.ai_paid_known(number, is_paid)
            }));
        }
        if !folders.is_empty() {
            let _ = looks.disks.submit(Look::new(move || {
                let missing = Never::new(&folders).missing();
                move |state: &mut AppState| state.ai_missing_known(number, missing)
            }));
        }
    }

    /// Tells the state what the looks found.
    fn take_looks(&self) {
        for told in self.ai_window.looks.take() {
            self.update(|state| {
                told(state);
                Vec::new()
            });
        }
    }

    fn check_key(&self, number: u64, service: Service, may_ask: bool) {
        let token = self.ai_window.check.start();
        let (id, desk) = (self.id, self.ai.clone());
        let started = on_worker("rf-ui-ai-check", move || {
            let found = answer(
                || {
                    if may_ask {
                        desk.unlock(service, true)?;
                    }
                    desk.check(service, &token)
                },
                Err(NoAnswer::Trouble(rf_ai::Trouble::Unusable)),
            );
            windows::post_or_active(id, move |c| {
                c.update(|state| state.ai_checked(number, service, found));
            });
        });
        if !started {
            self.update(AppState::ai_check_stopped);
            self.notice(words::background_failed());
        }
    }

    /// 설정 열기 of a window of its own: the settings open over the main window, which comes forward. What is
    /// given is what that window says when they cannot, as the main window asks something already.
    pub fn open_ai_settings_from_window(&self) -> Option<&'static str> {
        let mut is_open = false;
        self.update(|state| {
            is_open = state.ask_ai_settings();
            state.ai_look()
        });
        if !is_open {
            return Some(words::ai_settings_busy());
        }
        self.show_main_window();
        None
    }

    /// Sets the view of the settings window, while it shows, when it is another than the last one.
    pub(super) fn show_ai(&self, window: &MainWindow, state: &AppState) {
        let now = state.ai_draft().map(|draft| Shown {
            settings: state.ai_settings().clone(),
            draft: draft.clone(),
            is_changing: state.ai_changing(),
            add: state.ai_folder_to_add(),
            by: formats::written_by(),
        });
        if *self.ai_window.shown.borrow() == now {
            return;
        }
        if let Some(view) = ui_bridge::ai_view(state, self.ai.lasts()) {
            window.set_ai_view(view);
        }
        *self.ai_window.shown.borrow_mut() = now;
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    use i_slint_backend_testing::ElementHandle;
    use rf_ai::{Call, Head, Trouble, Wire};
    use rf_core::{Entry, EntryKind};
    use rf_platform::secrets::{InMemory, NoSecret, SecretStore};
    use slint::platform::{Key, WindowEvent};
    use slint::{ComponentHandle as _, Model as _};

    use super::*;
    use crate::ai::desk::Desk;
    use crate::controller::batch::BatchMenu;
    use crate::controller::testkit::Bench;
    use crate::settings::NeverList;
    use crate::{AiView, DialogKind, Tr};

    /// No key of anybody.
    const KEY: &str = "sk-ant-TEST-0123456789abcdef";

    /// The store of a system, in memory.
    #[derive(Debug, Default)]
    struct Lasting(InMemory);

    impl SecretStore for Lasting {
        fn save(&self, name: &str, secret: &Secret) -> Result<(), NoSecret> {
            self.0.save(name, secret)
        }

        fn read(&self, name: &str, may_ask: bool) -> Result<Secret, NoSecret> {
            self.0.read(name, may_ask)
        }

        fn is_there(&self, name: &str) -> bool {
            self.0.is_there(name)
        }

        fn forget(&self, name: &str) -> Result<(), NoSecret> {
            self.0.forget(name)
        }

        fn lasts(&self) -> bool {
            true
        }
    }

    /// A service that answers everything with this status and nothing else.
    struct Status(AtomicU16);

    impl Wire for Status {
        fn send(
            &self,
            _: &Call,
            _: &mut dyn FnMut(&[u8]),
            _: &CancelToken,
        ) -> Result<Head, Trouble> {
            Ok(Head {
                status: self.0.load(Ordering::SeqCst),
                retry_after: None,
            })
        }

        fn wait(&self, _: Duration, _: &CancelToken) -> Result<(), Trouble> {
            Ok(())
        }
    }

    /// A bench with its settings of AI open, and the store that its desk asks.
    fn bench(dir: &Path) -> (Bench, Arc<Lasting>) {
        i_slint_backend_testing::init_no_event_loop();
        let (left, right) = (dir.join("left"), dir.join("right"));
        std::fs::create_dir_all(&left).expect("made");
        std::fs::create_dir_all(&right).expect("made");
        let store = Arc::<Lasting>::default();
        let keys: Arc<dyn SecretStore> = Arc::<Lasting>::clone(&store);
        let desk = Desk::new(keys, Arc::new(Status(AtomicU16::new(401))));
        let bench = Bench::with_desk(
            &dir.join("bench"),
            &left,
            &right,
            &["a.txt", "b.txt"].map(|name| Entry::new(name, EntryKind::File)),
            (1000.0, 700.0),
            Arc::new(desk),
        );
        open(&bench.window);
        (bench, store)
    }

    fn open(window: &MainWindow) {
        window.invoke_command("ai-settings".into());
        slint::platform::update_timers_and_animations();
        assert_eq!(window.get_dialog(), DialogKind::Ai);
    }

    fn press(window: &MainWindow, key: impl Into<slint::SharedString>) {
        let text = key.into();
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    fn type_text(window: &MainWindow, text: &str) {
        for letter in text.chars() {
            press(window, letter);
        }
    }

    /// The workers' answers come, as with the next turn of the event loop.
    fn turn() {
        windows::run_posted();
        slint::platform::update_timers_and_animations();
    }

    /// Lets the workers of the looks go on until `done`, and takes what they found as the event loop of the
    /// app would have it taken.
    fn until(bench: &Bench, what: &str, done: impl Fn(&AiView) -> bool) {
        let since = Instant::now();
        while !done(&view(&bench.window)) {
            assert!(since.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
            bench.controller().take_looks();
        }
    }

    fn view(window: &MainWindow) -> AiView {
        window.get_ai_view()
    }

    /// What a screen reader says is in the field of the key: nothing, or that there is something.
    fn in_the_field(window: &MainWindow) -> Option<String> {
        let label = window.global::<Tr<'_>>().get_ai_key();
        let mut fields = ElementHandle::find_by_accessible_label(window, &label);
        let value = fields.find_map(|field| field.accessible_value());
        value.map(Into::into)
    }

    /// Switches AI on and goes to the field of the key, with the keys alone.
    fn to_the_field(window: &MainWindow) {
        if !view(window).on {
            press(window, ' ');
        }
        for _ in 0..5 {
            press(window, Key::Tab);
        }
    }

    #[test]
    fn a_typed_key_goes_from_its_field_to_the_store() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, store) = bench(dir.path());
        let window = &bench.window;
        assert!(!view(window).on, "AI is off at first");
        to_the_field(window);
        assert!(view(window).on);
        // With a blank at each end, as a copied one can have.
        type_text(window, &format!(" {KEY} "));
        assert_eq!(in_the_field(window).as_deref(), Some("●●●●●●"));
        // It is nowhere but in the field.
        let state = format!("{:?}", bench.controller().state.borrow());
        assert!(!state.contains("TEST") && !format!("{:?}", view(window)).contains("TEST"));
        assert!(!store.is_there("ai.claude"));

        press(window, Key::Return);
        assert!(view(window).changing);
        assert_eq!(
            in_the_field(window).as_deref(),
            Some(""),
            "it is empty at once"
        );
        turn();
        let kept = store.read("ai.claude", false).expect("it is stored");
        assert_eq!(kept.expose(), KEY);
        assert!(view(window).keyed && !view(window).changing);
        assert_eq!(bench.settings().ai.keyed, [Service::Claude]);
        // The keys are on 키 확인 now, where the second press of a double one asks nobody.
        press(window, Key::Return);
        assert!(!view(window).checking);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(2));
        press(window, Key::Return);
        assert!(view(window).checking);
        // The service does not know this key.
        turn();
        let bad_key = words::ai_trouble(Trouble::BadKey, Service::Claude, "");
        assert_eq!(view(window).note, bad_key);
        assert!(!view(window).checking && view(window).buttons.row_count() == 0);
        bench.finish();
    }

    /// Nobody is to find a key in the field, neither who opens the window next nor another company.
    #[test]
    fn a_typed_key_is_gone_when_the_window_closes() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, store) = bench(dir.path());
        let window = &bench.window;
        let leave: [fn(&MainWindow); 3] = [
            |window| {
                press(window, Key::Escape);
                assert_eq!(window.get_dialog(), DialogKind::None);
                open(window);
            },
            |window| {
                let company = view(window).company;
                window.invoke_ai_chosen("company".into(), 1);
                slint::platform::update_timers_and_animations();
                assert_ne!(view(window).company, company);
                window.invoke_ai_chosen("company".into(), company);
            },
            |window| {
                for on in [false, true] {
                    window.invoke_ai_chosen("switch".into(), 0);
                    slint::platform::update_timers_and_animations();
                    assert_eq!(view(window).on, on);
                }
            },
        ];
        window.invoke_ai_chosen("switch".into(), 0);
        for (at, leave) in leave.into_iter().enumerate() {
            slint::platform::update_timers_and_animations();
            // From the top: where the keys are after that is another matter.
            press(window, Key::Escape);
            open(window);
            to_the_field(window);
            type_text(window, KEY);
            assert_eq!(in_the_field(window).as_deref(), Some("●●●●●●"), "{at}");
            leave(window);
            slint::platform::update_timers_and_animations();
            assert_eq!(in_the_field(window).as_deref(), Some(""), "{at}");
        }
        turn();
        assert!(!store.is_there("ai.claude"));
        bench.finish();
    }

    /// What cannot be a key is said, and goes nowhere; neither does an empty field.
    #[test]
    fn what_is_no_key_goes_nowhere() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, store) = bench(dir.path());
        let window = &bench.window;
        window.invoke_ai_chosen("switch".into(), 0);
        for (text, says) in [
            ("", ""),
            ("sk-ant-admin01-0123456789", words::ai_key_admin()),
            ("sk-ant 0123456789", words::ai_key_odd()),
            ("키를 여기에", words::ai_key_odd()),
        ] {
            window.invoke_ai_key_given(text.into());
            turn();
            assert_eq!(view(window).note, says, "{text}");
            assert!(!view(window).keyed && !view(window).changing);
        }
        // A key that looks like one of another company is kept, and that is said.
        window.invoke_ai_key_given("sk-proj-0123456789".into());
        turn();
        assert_eq!(view(window).note, words::ai_key_other(Service::ChatGpt));
        assert!(view(window).keyed && store.is_there("ai.claude"));
        bench.finish();
    }

    /// A key for this run alone is in no file, and every window knows of it at once, one that opens later
    /// too.
    #[test]
    fn every_window_knows_it_at_once() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, store) = bench(dir.path());
        let other = bench.beside();
        let is_ready = |window: &MainWindow| {
            let mut ready = Vec::new();
            windows::for_each(|c| {
                let own = c.window.upgrade();
                if own.is_some_and(|own| std::ptr::eq(own.window(), window.window())) {
                    ready.push(c.state.borrow().as_ref().is_some_and(AppState::ai_ready));
                }
            });
            ready == [true]
        };
        let window = &bench.window;
        for name in ["switch", "stays"] {
            window.invoke_ai_chosen(name.into(), 0);
        }
        window.invoke_ai_key_given(KEY.into());
        assert!(!is_ready(&other.window));
        turn();
        assert!(!store.is_there("ai.claude"));
        assert!(is_ready(window) && is_ready(&other.window));
        assert!(is_ready(&bench.beside().window));

        // Switched off in the other one: nothing is left of it in the first.
        open(&other.window);
        other.window.invoke_ai_chosen("switch".into(), 0);
        slint::platform::update_timers_and_animations();
        assert!(!is_ready(window) && !view(window).on && !view(window).keyed);
        bench.finish();
    }

    /// The answer to a check that was stopped comes late, and says nothing. Closing the window stops it too.
    #[test]
    fn a_check_that_was_stopped_says_nothing() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, _) = bench(dir.path());
        let window = &bench.window;
        window.invoke_ai_chosen("switch".into(), 0);
        window.invoke_ai_key_given(KEY.into());
        turn();
        window.invoke_ai_chosen("check".into(), 0);
        let token = bench.controller().ai_window.check.0.borrow().clone();
        let token = token.expect("a check runs");
        assert!(view(window).checking && !token.is_cancelled());
        window.invoke_ai_chosen("stop".into(), 0);
        assert!(token.is_cancelled());
        turn();
        assert_eq!(view(window).note, "");

        window.invoke_ai_chosen("check".into(), 0);
        let token = bench.controller().ai_window.check.0.borrow().clone();
        press(window, Key::Escape);
        assert!(token.is_some_and(|token| token.is_cancelled()));
        turn();
        open(window);
        assert_eq!(view(window).note, "");
        bench.finish();
    }

    /// The answer to a check comes while the question before the end covers the settings, and is there when
    /// the person stays.
    #[test]
    fn a_check_ends_behind_the_question_before_the_end() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, _) = bench(dir.path());
        let window = &bench.window;
        window.invoke_ai_chosen("switch".into(), 0);
        window.invoke_ai_key_given(KEY.into());
        turn();
        window.invoke_ai_chosen("check".into(), 0);
        bench.copy_runs("a.txt");
        bench.ask_to_quit();
        assert_eq!(window.get_dialog(), DialogKind::Confirm);
        turn();
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::Ai);
        assert!(!view(window).checking);
        let bad_key = words::ai_trouble(Trouble::BadKey, Service::Claude, "");
        assert_eq!(view(window).note, bad_key);
        bench.finish();
    }

    /// Another key of the same company changes nothing in the settings, and the other windows hear of it all
    /// the same: what they say is of the key before.
    #[test]
    fn another_key_of_the_same_company_is_another_one_everywhere() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, _) = bench(dir.path());
        let other = bench.beside();
        let window = &bench.window;
        window.invoke_ai_chosen("switch".into(), 0);
        window.invoke_ai_key_given(KEY.into());
        turn();
        window.invoke_ai_chosen("check".into(), 0);
        turn();
        assert_ne!(view(window).note, "");

        open(&other.window);
        assert!(view(&other.window).keyed);
        other.window.invoke_ai_chosen("again".into(), 0);
        other.window.invoke_ai_key_given(format!("{KEY}0").into());
        turn();
        assert!(view(window).keyed && view(&other.window).keyed);
        assert_eq!(view(window).note, "");
        bench.finish();
    }

    /// A panic of a worker is an answer too, and the keys of the window are not off for good.
    #[test]
    fn a_worker_that_fails_gives_an_answer() {
        assert_eq!(answer(|| 1, 2), 1);
        assert_eq!(answer(|| panic!("on purpose"), 2), 2);
    }

    #[test]
    fn the_folders_that_are_not_there_are_said() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, _) = bench(dir.path());
        let window = &bench.window;
        let add = view(window).add;
        assert_eq!(add, "", "nothing is added while AI is off");
        window.invoke_ai_chosen("switch".into(), 0);
        assert_ne!(view(window).add, "");
        window.invoke_ai_chosen("add".into(), 0);
        turn();
        // Another computer's list has a folder that this one does not.
        let gone = VPath::local(dir.path().join("gone")).expect("a folder of this system");
        bench.controller().update(|state| {
            let mut settings = state.ai_settings().clone();
            if let NeverList::Known(folders) = &mut settings.never {
                folders.push(gone.to_string());
            }
            state.set_ai_settings(settings)
        });
        until(&bench, "the second one is not there", |view| {
            let missing: Vec<_> = view.folders.iter().map(|it| it.missing).collect();
            missing == ["", words::ai_never_missing()]
        });
        for at in [1, 0] {
            window.invoke_ai_chosen("remove".into(), at);
        }
        window.invoke_ai_chosen("remove".into(), 0);
        assert_eq!(bench.settings().ai.never, NeverList::default());
        bench.finish();
    }

    /// A disk of the network that does not answer holds one thread, however often the window asks, and what
    /// the store says does not wait for it.
    #[test]
    fn a_disk_that_does_not_answer_holds_one_look() {
        const WAIT: Duration = Duration::from_secs(20);
        let looks = Looks::new(windows::reserve());
        let (started, starts) = mpsc::channel();
        let (answer, disk) = mpsc::channel::<()>();
        // Says that it has started, and waits as `hold` does.
        let look = |number: u32, hold: Option<mpsc::Receiver<()>>| {
            let started = started.clone();
            Look::new(move || {
                let _ = started.send(number);
                let _ = hold.map(|hold| hold.recv_timeout(WAIT));
                |_: &mut AppState| {}
            })
        };
        looks.disks.submit(look(0, Some(disk))).expect("a thread");
        assert_eq!(starts.recv_timeout(WAIT), Ok(0));
        for number in 1..=3 {
            looks.disks.submit(look(number, None)).expect("a thread");
        }
        looks.store.submit(look(10, None)).expect("a thread");
        assert_eq!(starts.recv_timeout(WAIT), Ok(10), "the store is asked");
        answer.send(()).expect("the first look waits for it");
        assert_eq!(starts.recv_timeout(WAIT), Ok(3), "the newest one");
        // Nobody is left who could tell of another one.
        drop(started);
        assert!(starts.recv_timeout(WAIT).is_err());
        // What the first one found is of no use any more.
        let since = Instant::now();
        while lock(&looks.found).len() < 2 {
            assert!(since.elapsed() < WAIT, "both are told");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(looks.take().len(), 2);
    }

    /// What was typed into the window that was open comes back when they close: 찾기 and 이름 바꾸기.
    #[test]
    fn the_window_below_comes_back_as_it_was() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, _) = bench(dir.path());
        let window = &bench.window;
        press(window, Key::Escape);
        window.invoke_command("search".into());
        slint::platform::update_timers_and_animations();
        assert_eq!(window.get_dialog(), DialogKind::Search);
        type_text(window, "*.hwp");
        window.invoke_search_edited(1, "안녕".into());
        bench.controller().update(AppState::open_ai_settings);
        slint::platform::update_timers_and_animations();
        assert_eq!(window.get_dialog(), DialogKind::Ai);
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::Search);
        let texts: Vec<_> = window.get_search_view().texts.iter().collect();
        assert_eq!(texts[..2], ["*.hwp", "안녕"]);
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::None);

        for command in ["select-all", "rename"] {
            bench.controller().command(command);
        }
        assert_eq!(window.get_dialog(), DialogKind::Batch);
        bench
            .controller()
            .batch_menu_chosen(BatchMenu::Kinds, "kind:1");
        window.invoke_batch_edited(0, "여행 ".into());
        let becomes = || {
            let rows = window.get_batch_view().rows;
            let row = rows.row_data(0).expect("a row");
            format!("{}{}{}", row.before, row.part, row.after)
        };
        let before = becomes();
        bench.controller().update(AppState::open_ai_settings);
        slint::platform::update_timers_and_animations();
        assert_eq!(window.get_dialog(), DialogKind::Ai);
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::Batch);
        assert_eq!(becomes(), before);
        bench.finish();
    }

    /// 설정 열기 of a window of its own.
    #[test]
    fn a_window_of_its_own_opens_them_here_or_says_why_not() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bench, _) = bench(dir.path());
        let c = bench.controller();
        assert_eq!(
            c.open_ai_settings_from_window(),
            Some(words::ai_settings_busy())
        );
        press(&bench.window, Key::Escape);
        assert_eq!(c.open_ai_settings_from_window(), None);
        slint::platform::update_timers_and_animations();
        assert_eq!(bench.window.get_dialog(), DialogKind::Ai);
        bench.finish();
    }
}
