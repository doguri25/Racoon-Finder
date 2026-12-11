//! How the [`Controller`] looks for a newer version (PRD 4.3): the group 업데이트 of 보기 ▸ 설정,
//! the automatic check, and the worker of [`UpdateWork`].
//!
//! The check is the app's, not a window's, as the File Explorer replacement is
//! (`controller::winx`): what the start found ([`start`]: the running version, the way this copy
//! updates, the folders) and whether a check is under way live on the UI thread,
//! for every window. Every look at the network runs on a worker thread through `rf_update`'s
//! [`Fetch`], which only the app makes real ([`System::real`]: the system's curl); the tests give
//! their own, so that none of them reaches the network, opens a page or starts a program.
//!
//! - The automatic check runs once, [`FIRST_CHECK`](update::FIRST_CHECK) after the start, when
//!   자동으로 확인 is on and the last check is a day old (the stamp, read on the worker).
//! - 지금 확인 checks at once, whatever the stamp says; it waits while a check is under way.
//! - What a check found goes to the window that is active when it ends ([`update::told`]): the
//!   window of a newer version, or for 지금 확인 a notice; a check that read the release list
//!   writes the stamp, one that failed does not.
//! - As the app ends ([`stop`]), a check under way is stopped: curl is killed and what it wrote
//!   is removed, and nothing is told.

use std::cell::RefCell;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rf_core::AppPaths;
use rf_core::identity::VERSION;
use rf_update::{Curl, Fetch, Found, Target, UpdateError, Version};

use super::Controller;
use crate::state::UpdateWork;
use crate::state::view_menu::UpdateFacts;
use crate::update::{self, Asked, Told, UpdateWay};
use crate::windows;
use crate::words;

thread_local! {
    /// The check as the windows of this (the UI) thread see it.
    static RUN: RefCell<Run> = RefCell::new(Run::default());
}

/// What the start found, and what is under way.
#[derive(Debug, Default)]
struct Run {
    /// `None` until the start ([`start`]), and in a window of the tests without it: then the
    /// menu has no group 업데이트.
    app: Option<App>,
    checking: bool,
}

impl Run {
    fn busy(&self) -> bool {
        self.checking
    }
}

/// What a check needs, for every window.
#[derive(Clone, Debug)]
struct App {
    /// How this copy replaces itself ([`update::detect`]).
    way: UpdateWay,
    /// The running version.
    current: Version,
    /// The build that runs, whose package a release's signed list names; `None` for a build no
    /// release has a package for.
    target: Option<Target>,
    /// The app's data folder, which holds the stamp of the last check.
    data_dir: PathBuf,
    /// Set as the app ends: a transfer under way stops.
    stop: Arc<AtomicBool>,
    system: System,
}

/// A fetcher for a check, which stops once its flag is set; or why there is none.
type Network = dyn Fn(&Arc<AtomicBool>) -> Result<Box<dyn Fetch>, UpdateError> + Send + Sync;

/// Opens a page in the browser, or says why not.
type Browse = dyn Fn(&str) -> Result<(), String> + Send + Sync;

/// What the update asks of the system: the network and the browser. The app's
/// are the system's own ([`System::real`]); the tests give stand-ins.
#[derive(Clone)]
struct System {
    network: Arc<Network>,
    browse: Arc<Browse>,
}

impl fmt::Debug for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("System").finish_non_exhaustive()
    }
}

impl System {
    /// The system's: curl for the network ([`Curl::find`], stopped by the app's flag), and the
    /// system's way of opening a web page.
    fn real() -> System {
        System {
            network: Arc::new(|stop| {
                Curl::find()
                    .map(|curl| Box::new(curl.with_stop(Arc::clone(stop))) as Box<dyn Fetch>)
            }),
            browse: Arc::new(|page| opener::open(page).map_err(|error| error.to_string())),
        }
    }
}

/// The start of the app, with its folders `paths` and the `way` this copy updates
/// ([`update::detect`]): the automatic check is set for [`FIRST_CHECK`](update::FIRST_CHECK)
/// from now.
pub(super) fn start(paths: &AppPaths, way: UpdateWay) {
    let Some(current) = Version::parse(VERSION) else {
        log(&format!(
            "the running version {VERSION} is no x.y.z: no checks"
        ));
        return;
    };
    let app = App {
        way,
        current,
        target: Target::current(),
        data_dir: paths.data_dir().to_owned(),
        stop: Arc::new(AtomicBool::new(false)),
        system: System::real(),
    };
    set_app(Some(app));
    slint::Timer::single_shot(update::FIRST_CHECK, auto_check);
}

/// The app ends: a check under way stops, and none starts any more.
pub(super) fn stop() {
    RUN.with(|run| {
        if let Some(app) = &run.borrow().app {
            app.stop.store(true, Ordering::SeqCst);
        }
    });
}

fn set_app(app: Option<App>) {
    RUN.with(|run| run.borrow_mut().app = app);
}

fn app() -> Option<App> {
    RUN.with(|run| run.borrow().app.clone())
}

/// The automatic check, when 자동으로 확인 is on (the windows' shared settings, read through the
/// active window): a check that says nothing unless it finds a newer version, if the last one
/// is a day old.
fn auto_check() {
    if windows::with_active(|c| c.settings.borrow().check_updates) == Some(true) {
        check(Asked::Auto);
    }
}

/// Starts a check that `asked` for on a worker, unless a check is under way or the app ends.
fn check(asked: Asked) {
    let app = RUN.with(|run| {
        let mut run = run.borrow_mut();
        if run.busy() {
            return None;
        }
        let app = run
            .app
            .clone()
            .filter(|app| !app.stop.load(Ordering::SeqCst))?;
        run.checking = true;
        Some(app)
    });
    let Some(app) = app else {
        return;
    };
    let started = on_worker("rf-ui-update-check", move || {
        let result = look(&app, asked, update::unix_now());
        windows::post_app(move || checked(asked, result));
    });
    if !started {
        RUN.with(|run| run.borrow_mut().checking = false);
        if asked == Asked::Now {
            windows::with_active(|c| c.notice(words::background_failed()));
        }
    }
}

/// The check that `asked` for, at `now` (seconds since the Unix epoch), on the worker: `None`
/// for an automatic check that is not due ([`update::due`]), which asks the network nothing.
/// A check that read the release list writes the stamp; one that failed, or was stopped, does
/// not.
fn look(app: &App, asked: Asked, now: u64) -> Option<Result<Option<Found>, UpdateError>> {
    if asked == Asked::Auto && !update::due(now, update::read_stamp(&app.data_dir)) {
        return None;
    }
    let result = (app.system.network)(&app.stop)
        .and_then(|fetch| rf_update::check(fetch.as_ref(), app.current));
    if result.is_ok()
        && let Err(error) = update::write_stamp(&app.data_dir, now)
    {
        log(&format!("the time of the check was not written: {error}"));
    }
    Some(result)
}

/// The check that `asked` has ended with `result` (`None`: it was not due), on the UI thread:
/// the check is no longer under way, and the window active now shows what [`update::told`] says.
fn checked(asked: Asked, result: Option<Result<Option<Found>, UpdateError>>) {
    let app = RUN.with(|run| {
        let mut run = run.borrow_mut();
        run.checking = false;
        run.app.clone()
    });
    let (Some(result), Some(app)) = (result, app) else {
        return;
    };
    let (told, line) = update::told(asked, result, app.way, app.target, app.current);
    if let Some(line) = line {
        log(&line);
    }
    match told {
        Told::Nothing => {}
        Told::Notice(text) => {
            windows::with_active(|c| c.notice(&text));
        }
        Told::Found(new) => {
            windows::with_active(|c| c.update(|state| state.new_version_found(new)));
        }
    }
}

/// Runs `work` on a worker thread named `name`; `false` when none could start (the system is out
/// of threads), and then `work` did not run.
#[cfg(not(test))]
fn on_worker(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .is_ok()
}

/// The tests have no event loop, and what a worker posts waits on the thread that posted it
/// ([`windows::run_posted`]): the work runs here, at once.
#[cfg(test)]
fn on_worker(_name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    work();
    true
}

/// Tells what happened to a check or a page where a developer or a report of a user sees it.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log(line: &str) {
    eprintln!("update: {line}");
}

/// Whether `page` is a release's page on GitHub, the only kind of page the window opens.
fn is_release_page(page: &str) -> bool {
    page.starts_with("https://github.com/") && page.contains("/releases/tag/")
}

impl Controller {
    /// What the group 업데이트 shows now; `None` before the start has set the check up.
    pub(super) fn update_facts(&self) -> Option<UpdateFacts> {
        let busy = RUN.with(|run| {
            let run = run.borrow();
            run.app.as_ref().map(|_| run.busy())
        })?;
        Some(UpdateFacts {
            auto: self.settings.borrow().check_updates,
            busy,
        })
    }

    /// An item of the group was chosen: `auto` (자동으로 확인) or `now` (지금 확인).
    pub(super) fn update_chosen(&self, what: &str) {
        match what {
            "auto" => {
                {
                    let mut settings = self.settings.borrow_mut();
                    settings.check_updates = !settings.check_updates;
                }
                self.plan_save();
            }
            "now" => check(Asked::Now),
            _ => {}
        }
    }

    /// Carries out what the window asks of the update ([`Effect::Update`](crate::state::Effect)).
    pub(super) fn update_work(&self, work: UpdateWork) {
        let Some(app) = app() else {
            return;
        };
        let UpdateWork::OpenPage(page) = work;
        self.open_page(&app, page);
    }

    /// Opens `page` in the browser on a worker; a failure shows as a notice.
    fn open_page(&self, app: &App, page: String) {
        if !is_release_page(&page) {
            log(&format!("not a release page, not opened: {page}"));
            return;
        }
        let id = self.id;
        let browse = Arc::clone(&app.system.browse);
        let started = on_worker("rf-ui-update-page", move || {
            if let Err(reason) = browse(&page) {
                log(&format!("the page did not open: {reason}"));
                windows::post_or_active(id, move |c| {
                    c.notice(&words::update_page_failed(&reason));
                });
            }
        });
        if !started {
            self.notice(words::background_failed());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};

    use super::*;
    use crate::controller::testkit::Bench;
    use crate::dialogs::{ConfirmPurpose, Modal};
    use crate::state::AppState;
    use crate::update::NoInstall;

    const CURRENT: Version = Version::new(0, 6, 0);
    const NEWER: Version = Version::new(0, 7, 1);
    const PAGE: &str = "https://github.com/owner/app/releases/tag/v0.7.1";

    /// The network of the tests: bodies served from a map by address, every address asked for
    /// recorded; an address it does not serve is a network error.
    #[derive(Clone, Default)]
    struct Served {
        bodies: Arc<HashMap<String, Vec<u8>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Served {
        fn new(bodies: &[(&str, &[u8])]) -> Served {
            Served {
                bodies: Arc::new(
                    bodies
                        .iter()
                        .map(|(url, body)| ((*url).to_owned(), body.to_vec()))
                        .collect(),
                ),
                asked: Arc::default(),
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().expect("the record").clone()
        }

        fn body(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
            self.asked.lock().expect("the record").push(url.to_owned());
            self.bodies
                .get(url)
                .cloned()
                .ok_or_else(|| UpdateError::Network(format!("{url}: no answer")))
        }
    }

    impl Fetch for Served {
        fn get(&self, url: &str, _max: u64) -> Result<Vec<u8>, UpdateError> {
            self.body(url)
        }

        fn save(&self, url: &str, to: &Path, _max: u64) -> Result<(), UpdateError> {
            let body = self.body(url)?;
            fs::write(to, body).map_err(|e| UpdateError::Io(e.to_string()))
        }
    }

    /// What the stand-in of the browser was asked, and how often the network was.
    #[derive(Clone, Default)]
    struct Record {
        pages: Arc<Mutex<Vec<String>>>,
        networks: Arc<AtomicUsize>,
    }

    /// The app as the start sets it up, in `dir`, over the network `served` (none: no curl).
    fn test_app(dir: &Path, way: UpdateWay, served: Option<Served>) -> (App, Record) {
        let asked = Record::default();
        let (pages, networks) = (Arc::clone(&asked.pages), Arc::clone(&asked.networks));
        let system = System {
            network: Arc::new(move |_stop| {
                networks.fetch_add(1, Ordering::SeqCst);
                served
                    .clone()
                    .map(|served| Box::new(served) as Box<dyn Fetch>)
                    .ok_or(UpdateError::NoCurl)
            }),
            browse: Arc::new(move |page| {
                pages.lock().expect("the record").push(page.to_owned());
                Ok(())
            }),
        };
        let app = App {
            way,
            current: CURRENT,
            target: Target::current(),
            data_dir: dir.join("data"),
            stop: Arc::new(AtomicBool::new(false)),
            system,
        };
        (app, asked)
    }

    /// GitHub's list of releases, with one release above [`CURRENT`] and its files `assets`
    /// (name, address).
    fn releases(assets: &[(&str, &str)]) -> Vec<u8> {
        let assets: Vec<String> = assets
            .iter()
            .map(|(name, url)| {
                format!(r#"{{"name":"{name}","browser_download_url":"{url}","size":10}}"#)
            })
            .collect();
        format!(
            r#"[{{"tag_name":"v{NEWER}","html_url":"{PAGE}","prerelease":false,"draft":false,"assets":[{}]}}]"#,
            assets.join(",")
        )
        .into_bytes()
    }

    fn is_busy() -> bool {
        RUN.with(|run| run.borrow().busy())
    }

    #[test]
    fn an_automatic_check_asks_nothing_until_it_is_due_and_stamps_only_a_check_that_read() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let served = Served::new(&[(&rf_update::releases_url(), b"[]")]);
        let (app, _) = test_app(dir.path(), UpdateWay::PageOnly, Some(served.clone()));
        let day = update::CHECK_EVERY.as_secs();
        let now = 10 * day;

        // No stamp: due. Nothing newer, and the stamp is written.
        assert_eq!(look(&app, Asked::Auto, now), Some(Ok(None)));
        assert_eq!(update::read_stamp(&app.data_dir), Some(now));
        assert_eq!(served.asked().len(), 1);
        // An hour later: not due, and the network is asked nothing.
        assert_eq!(look(&app, Asked::Auto, now + 3600), None);
        assert_eq!(served.asked().len(), 1);
        // 지금 확인 asks whatever the stamp says.
        assert_eq!(look(&app, Asked::Now, now + 3600), Some(Ok(None)));
        assert_eq!(served.asked().len(), 2);
        assert_eq!(update::read_stamp(&app.data_dir), Some(now + 3600));

        // A check that fails writes no stamp.
        let (failing, _) = test_app(dir.path(), UpdateWay::PageOnly, None);
        let later = now + 2 * day;
        assert_eq!(
            look(&failing, Asked::Auto, later),
            Some(Err(UpdateError::NoCurl))
        );
        assert_eq!(update::read_stamp(&app.data_dir), Some(now + 3600));
        let broken = Served::new(&[(&rf_update::releases_url(), b"not json")]);
        let (broken, _) = test_app(dir.path(), UpdateWay::PageOnly, Some(broken));
        assert!(matches!(
            look(&broken, Asked::Now, later),
            Some(Err(UpdateError::Format(_)))
        ));
        assert_eq!(update::read_stamp(&app.data_dir), Some(now + 3600));
    }

    /// The check's answer runs when no window is open (the app ends): the check is no longer
    /// under way all the same, and nothing is shown.
    #[test]
    fn an_answer_with_no_window_still_ends_the_check() {
        windows::clear();
        let dir = tempfile::tempdir().expect("a temp dir");
        let (app, _) = test_app(dir.path(), UpdateWay::PageOnly, None);
        set_app(Some(app));
        check(Asked::Now);
        assert!(is_busy(), "the answer has not run yet");
        windows::run_posted();
        assert!(!is_busy());
        set_app(None);
    }

    /// The app ends: no check starts any more.
    #[test]
    fn no_check_starts_once_the_app_ends() {
        windows::clear();
        let dir = tempfile::tempdir().expect("a temp dir");
        let (app, asked) = test_app(dir.path(), UpdateWay::PageOnly, None);
        set_app(Some(app));
        stop();
        check(Asked::Now);
        assert!(!is_busy());
        assert_eq!(asked.networks.load(Ordering::SeqCst), 0);
        set_app(None);
    }

    #[test]
    fn only_a_release_page_on_github_is_opened() {
        assert!(is_release_page(PAGE));
        assert!(!is_release_page("https://example.com/releases/tag/v1"));
        assert!(!is_release_page(
            "http://github.com/owner/app/releases/tag/v1"
        ));
        assert!(!is_release_page("https://github.com/owner/app"));
        assert!(!is_release_page("file:///etc/passwd"));
    }

    /// The labels with `text` that show in `window` as text.
    fn shown(window: &impl ElementRoot, text: &str) -> usize {
        ElementHandle::find_by_accessible_label(window, text)
            .filter(|found| found.accessible_role() == Some(AccessibleRole::Text))
            .count()
    }

    /// A bench over two empty folders in `dir`.
    fn bench(dir: &Path) -> Bench {
        i_slint_backend_testing::init_no_event_loop();
        let (left, right) = (dir.join("left"), dir.join("right"));
        fs::create_dir_all(&left).expect("made");
        fs::create_dir_all(&right).expect("made");
        Bench::new(&dir.join("bench"), &left, &right, &[], (900.0, 600.0))
    }

    /// The question that shows over the active window, if any.
    fn shows() -> Option<ConfirmPurpose> {
        windows::with_active(|c| {
            c.state
                .borrow()
                .as_ref()
                .and_then(|state| match state.modal() {
                    Some(Modal::Confirm(confirm)) => Some(confirm.purpose.clone()),
                    _ => None,
                })
        })
        .flatten()
    }

    fn answer(f: impl FnOnce(&mut AppState) -> Vec<crate::state::Effect>) {
        windows::with_active(|c| c.update(f));
    }

    /// 지금 확인 from the menu, through the worker and the answer, to the window of the new
    /// version: a release without a signed list offers its page only, and says why; the menu's
    /// 지금 확인 waits while the check runs.
    #[test]
    fn check_now_finds_a_newer_version_and_shows_its_window() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = bench(dir.path());
        let url = rf_update::releases_url();
        let served = Served::new(&[(&url, &releases(&[]))]);
        let (app, asked) = test_app(dir.path(), UpdateWay::Installer, Some(served));
        set_app(Some(app));
        let facts = || windows::with_active(Controller::update_facts).flatten();
        assert_eq!(
            facts(),
            Some(UpdateFacts {
                auto: true,
                busy: false
            })
        );

        windows::with_active(|c| c.update_chosen("now"));
        assert_eq!(facts().map(|facts| facts.busy), Some(true));
        assert!(!bench.asks(), "nothing shows before the answer");
        windows::run_posted();
        assert_eq!(facts().map(|facts| facts.busy), Some(false));
        let Some(ConfirmPurpose::NewVersion(new)) = shows() else {
            panic!("the window of the new version shows");
        };
        assert_eq!(new.release.version, NEWER);
        assert_eq!(new.release.page, PAGE);
        assert_eq!(new.install, Err(NoInstall::Unsigned));
        let confirm = windows::with_active(|c| match c.state.borrow().as_ref()?.modal()? {
            Modal::Confirm(confirm) => Some((confirm.alt.clone(), confirm.detail.clone())),
            _ => None,
        })
        .flatten()
        .expect("the confirm");
        assert_eq!(
            confirm,
            (
                String::new(),
                words::update_why(NoInstall::Unsigned).to_owned()
            )
        );
        // The stamp of a check that read the list.
        assert!(update::read_stamp(&dir.path().join("data")).is_some());

        // 내려받기 페이지 opens the page, on the worker.
        answer(AppState::confirm_accepted);
        assert!(!bench.asks());
        assert_eq!(
            *asked.pages.lock().expect("the record"),
            vec![PAGE.to_owned()]
        );
        set_app(None);
        bench.finish();
    }

    /// A release whose signed list does not verify (its signature is not the update key's)
    /// shows its window with the page only, and says why.
    #[test]
    fn a_list_that_does_not_verify_offers_the_page_only() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = bench(dir.path());
        let list = "https://example.invalid/update.json";
        let sig = "https://example.invalid/update.json.sig";
        let served = Served::new(&[
            (
                &rf_update::releases_url(),
                &releases(&[
                    (rf_update::MANIFEST_NAME, list),
                    (rf_update::SIGNATURE_NAME, sig),
                ]),
            ),
            (list, br#"{"version":"0.7.1","files":[]}"#),
            (sig, &[0u8; 64]),
        ]);
        let (app, _) = test_app(dir.path(), UpdateWay::Installer, Some(served));
        set_app(Some(app));
        windows::with_active(|c| c.update_chosen("now"));
        windows::run_posted();
        let Some(ConfirmPurpose::NewVersion(new)) = shows() else {
            panic!("the window of the new version shows");
        };
        assert_eq!(new.install, Err(NoInstall::Invalid));
        set_app(None);
        bench.finish();
    }

    /// 지금 확인 tells that there is nothing newer, and why a check failed, in a notice; the
    /// automatic check tells neither.
    #[test]
    fn check_now_tells_the_latest_and_a_failure_and_the_automatic_check_does_not() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = bench(dir.path());
        let served = Served::new(&[(&rf_update::releases_url(), b"[]")]);
        let (app, _) = test_app(dir.path(), UpdateWay::PageOnly, Some(served));
        set_app(Some(app));

        windows::with_active(|c| c.update_chosen("now"));
        windows::run_posted();
        slint::platform::update_timers_and_animations();
        let latest = words::update_latest(&CURRENT);
        assert!(shown(&bench.window, &latest) > 0, "{latest}");
        assert!(!bench.asks());

        let (app, asked) = test_app(dir.path(), UpdateWay::PageOnly, None);
        set_app(Some(app));
        // The stamp of the check before: the automatic one is not due, and asks nothing.
        auto_check();
        windows::run_posted();
        assert_eq!(asked.networks.load(Ordering::SeqCst), 0);
        fs::remove_file(update::stamp_file(&dir.path().join("data"))).expect("removed");
        auto_check();
        windows::run_posted();
        slint::platform::update_timers_and_animations();
        assert_eq!(asked.networks.load(Ordering::SeqCst), 1);
        let failed = words::update_check_failed(&UpdateError::NoCurl);
        assert_eq!(
            shown(&bench.window, &failed),
            0,
            "the automatic check says nothing"
        );
        // Turned off, the automatic check does not run.
        windows::with_active(|c| c.update_chosen("auto"));
        assert!(!bench.settings().check_updates);
        auto_check();
        assert_eq!(asked.networks.load(Ordering::SeqCst), 1);

        windows::with_active(|c| c.update_chosen("now"));
        windows::run_posted();
        slint::platform::update_timers_and_animations();
        assert!(shown(&bench.window, &failed) > 0, "{failed}");
        assert!(update::read_stamp(&dir.path().join("data")).is_none());
        set_app(None);
        bench.finish();
    }
}
