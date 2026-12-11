//! How the [`Controller`] looks for a newer version, and downloads and starts its installer
//! (PRD 4.3): the group 업데이트 of 보기 ▸ 설정, the automatic check, and the workers of
//! [`UpdateWork`].
//!
//! The check is the app's, not a window's, as the File Explorer replacement is
//! (`controller::winx`): what the start found ([`start`]: the running version, the way this copy
//! updates, the folders) and whether a check or a download is under way live on the UI thread,
//! for every window. Every look at the network runs on a worker thread through `rf_update`'s
//! [`Fetch`], which only the app makes real ([`System::real`]: the system's curl); the tests give
//! their own, so that none of them reaches the network, opens a page or starts a program.
//!
//! - The automatic check runs once, [`FIRST_CHECK`](update::FIRST_CHECK) after the start, when
//!   자동으로 확인 is on and the last check is a day old (the stamp, read on the worker).
//! - 지금 확인 checks at once, whatever the stamp says; it waits while a check or a download is
//!   under way.
//! - What a check found goes to the window that is active when it ends ([`update::told`]): the
//!   window of a newer version, or for 지금 확인 a notice; a check that read the release list
//!   writes the stamp, one that failed does not.
//! - The download and the start of the installer run on workers; their answers go to the window
//!   that asked when it is still open, else to the active one.
//! - As the app ends ([`stop`]), a check or a download under way is stopped: curl is killed and
//!   what it wrote is removed, and nothing is told.

use std::cell::RefCell;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use rf_core::AppPaths;
use rf_core::identity::VERSION;
use rf_update::{Curl, Fetch, Found, Target, UpdateError, Version};

use super::Controller;
use crate::state::view_menu::UpdateFacts;
use crate::state::{AppState, UpdateWork};
use crate::update::{self, Asked, Told, UpdateWay};
use crate::windows::{self, WindowId};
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
    downloading: bool,
}

impl Run {
    fn busy(&self) -> bool {
        self.checking || self.downloading
    }
}

/// What a check and a download need, for every window.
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
    /// The app's temp folder, which the downloads go to.
    temp_dir: PathBuf,
    /// Set as the app ends: a transfer under way stops.
    stop: Arc<AtomicBool>,
    system: System,
}

/// A fetcher for a check or a download, which stops once its flag is set; or why there is none.
type Network = dyn Fn(&Arc<AtomicBool>) -> Result<Box<dyn Fetch>, UpdateError> + Send + Sync;

/// Opens a page in the browser, or says why not.
type Browse = dyn Fn(&str) -> Result<(), String> + Send + Sync;

/// Starts the installer at the path, and does not wait for it.
type Install = dyn Fn(&Path) -> io::Result<()> + Send + Sync;

/// What the update asks of the system: the network, the browser and the installer. The app's
/// are the system's own ([`System::real`]); the tests give stand-ins.
#[derive(Clone)]
struct System {
    network: Arc<Network>,
    browse: Arc<Browse>,
    install: Arc<Install>,
}

impl fmt::Debug for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("System").finish_non_exhaustive()
    }
}

impl System {
    /// The system's: curl for the network ([`Curl::find`], stopped by the app's flag), the
    /// system's way of opening a web page, and the installer started from its folder
    /// ([`update::start_installer`]).
    fn real() -> System {
        System {
            network: Arc::new(|stop| {
                Curl::find()
                    .map(|curl| Box::new(curl.with_stop(Arc::clone(stop))) as Box<dyn Fetch>)
            }),
            browse: Arc::new(|page| opener::open(page).map_err(|error| error.to_string())),
            install: Arc::new(update::start_installer),
        }
    }
}

/// The start of the app, with its folders `paths` and the `way` this copy updates
/// ([`update::detect`]): the automatic check is set for [`FIRST_CHECK`](update::FIRST_CHECK)
/// from now, and a worker removes the downloads of earlier runs that are a day old
/// ([`update::clean_downloads`]).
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
        temp_dir: paths.temp_dir().to_owned(),
        stop: Arc::new(AtomicBool::new(false)),
        system: System::real(),
    };
    let temp_dir = app.temp_dir.clone();
    set_app(Some(app));
    slint::Timer::single_shot(update::FIRST_CHECK, auto_check);
    // Not waited for: what it does not remove now goes at a later start.
    let _ = std::thread::Builder::new()
        .name("rf-ui-update-clean".to_owned())
        .spawn(move || {
            update::clean_downloads(&temp_dir, SystemTime::now());
        });
}

/// The app ends: a check or a download under way stops, and none starts any more.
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

/// Starts a check that `asked` for on a worker, unless a check or a download is under way or
/// the app ends.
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

/// The download that the window `id` asked for has ended with `result`, on the UI thread: it is
/// no longer under way, and the window that asked, or the active one when it has closed, takes
/// the file or says why there is none ([`AppState::update_downloaded`]).
fn downloaded(id: WindowId, result: Result<PathBuf, UpdateError>) {
    RUN.with(|run| run.borrow_mut().downloading = false);
    match &result {
        Ok(_) | Err(UpdateError::Stopped) => {}
        Err(error) => log(&format!("the download failed: {error}")),
    }
    if let Some(to) = to_window(id) {
        windows::with(to, |c| c.update(|state| state.update_downloaded(result)));
    }
}

/// The installer that the window `id` was to start has started (`Ok`) or not, on the UI
/// thread: the window that waits for it ends the app, or is the window again
/// ([`AppState::install_started`], [`AppState::install_failed`]). Should that window have
/// closed meanwhile, the active one ends the app all the same once the installer runs.
fn installer_started(id: WindowId, result: &Result<(), String>) {
    if let Err(reason) = result {
        log(&format!("the installer did not start: {reason}"));
    }
    if windows::with(id, |_| ()).is_some() {
        windows::with(id, |c| {
            c.update(|state| match result {
                Ok(()) => state.install_started(),
                Err(reason) => state.install_failed(reason),
            });
        });
    } else if result.is_ok() {
        windows::with_active(|c| c.update(AppState::begin_quit));
    }
}

/// The window `id` when it is still open, else the active one; `None` with no window left.
fn to_window(id: WindowId) -> Option<WindowId> {
    windows::with(id, |_| id).or_else(windows::active)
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

/// Tells what happened to a check, a download or the installer where a developer or a report
/// of a user sees it.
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
        match work {
            UpdateWork::OpenPage(page) => self.open_page(&app, page),
            UpdateWork::Download(new) => self.download(app, &new),
            UpdateWork::Install(file) => self.start_installer(&app, file),
        }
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

    /// Downloads the package of `new` on a worker, under a note that stays while it does; the
    /// file comes to [`downloaded`]. Nothing while another download is under way.
    fn download(&self, app: App, new: &update::NewVersion) {
        let Ok(entry) = new.install.clone() else {
            return;
        };
        let refused = RUN.with(|run| {
            let mut run = run.borrow_mut();
            let refused = run.downloading || app.stop.load(Ordering::SeqCst);
            run.downloading |= !refused;
            refused
        });
        if refused {
            return;
        }
        let id = self.id;
        let release = new.release.clone();
        let started = on_worker("rf-ui-update-download", move || {
            let result = (app.system.network)(&app.stop).and_then(|fetch| {
                update::download(fetch.as_ref(), &app.temp_dir, &release, &entry)
            });
            windows::post_app(move || downloaded(id, result));
        });
        if started {
            self.update(AppState::update_downloading);
        } else {
            RUN.with(|run| run.borrow_mut().downloading = false);
            self.notice(words::background_failed());
        }
    }

    /// Starts the installer `file` on a worker (an antivirus may hold its start a while); how
    /// it went comes to [`installer_started`].
    fn start_installer(&self, app: &App, file: PathBuf) {
        let id = self.id;
        let install = Arc::clone(&app.system.install);
        let started = on_worker("rf-ui-update-install", move || {
            let result = install(&file).map_err(|error| error.to_string());
            windows::post_app(move || installer_started(id, &result));
        });
        if !started {
            self.update(|state| state.install_failed(words::background_failed()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
    use rf_update::{Asset, Entry, Release};
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::controller::testkit::Bench;
    use crate::dialogs::{ConfirmPurpose, Modal};
    use crate::update::{NewVersion, NoInstall};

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

    /// What the stand-ins of the browser and the installer were asked.
    #[derive(Clone, Default)]
    struct Record {
        pages: Arc<Mutex<Vec<String>>>,
        installers: Arc<Mutex<Vec<PathBuf>>>,
        networks: Arc<AtomicUsize>,
    }

    /// The app as the start sets it up, in `dir`, over the network `served` (none: no curl),
    /// with an installer that starts unless `install_fails`.
    fn test_app(
        dir: &Path,
        way: UpdateWay,
        served: Option<Served>,
        install_fails: bool,
    ) -> (App, Record) {
        let asked = Record::default();
        let (pages, installers, networks) = (
            Arc::clone(&asked.pages),
            Arc::clone(&asked.installers),
            Arc::clone(&asked.networks),
        );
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
            install: Arc::new(move |file| {
                installers.lock().expect("the record").push(file.to_owned());
                if install_fails {
                    Err(io::Error::other("refused"))
                } else {
                    Ok(())
                }
            }),
        };
        let app = App {
            way,
            current: CURRENT,
            target: Target::current(),
            data_dir: dir.join("data"),
            temp_dir: dir.join("temp"),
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
        let (app, _) = test_app(dir.path(), UpdateWay::PageOnly, Some(served.clone()), false);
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
        let (failing, _) = test_app(dir.path(), UpdateWay::PageOnly, None, false);
        let later = now + 2 * day;
        assert_eq!(
            look(&failing, Asked::Auto, later),
            Some(Err(UpdateError::NoCurl))
        );
        assert_eq!(update::read_stamp(&app.data_dir), Some(now + 3600));
        let broken = Served::new(&[(&rf_update::releases_url(), b"not json")]);
        let (broken, _) = test_app(dir.path(), UpdateWay::PageOnly, Some(broken), false);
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
        let (app, _) = test_app(dir.path(), UpdateWay::PageOnly, None, false);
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
        let (app, asked) = test_app(dir.path(), UpdateWay::PageOnly, None, false);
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
        let (app, asked) = test_app(dir.path(), UpdateWay::Installer, Some(served), false);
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
        let (app, _) = test_app(dir.path(), UpdateWay::Installer, Some(served), false);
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
        let (app, _) = test_app(dir.path(), UpdateWay::PageOnly, Some(served), false);
        set_app(Some(app));

        windows::with_active(|c| c.update_chosen("now"));
        windows::run_posted();
        slint::platform::update_timers_and_animations();
        let latest = words::update_latest(&CURRENT);
        assert!(shown(&bench.window, &latest) > 0, "{latest}");
        assert!(!bench.asks());

        let (app, asked) = test_app(dir.path(), UpdateWay::PageOnly, None, false);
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

    /// A version that can be installed, with the package at `url` holding `body`.
    fn installable(url: &str, body: &[u8]) -> NewVersion {
        let name = "setup.exe";
        let release = Release {
            version: NEWER,
            tag: format!("v{NEWER}"),
            page: PAGE.to_owned(),
            prerelease: false,
            assets: vec![Asset {
                name: name.to_owned(),
                url: url.to_owned(),
                size: body.len() as u64,
            }],
        };
        let entry = Entry {
            name: name.to_owned(),
            sha256: Sha256::digest(body).into(),
            size: body.len() as u64,
        };
        NewVersion {
            release,
            current: CURRENT,
            install: Ok(entry),
        }
    }

    /// 설치하고 다시 시작 with no job running: the package downloads under a note to a fresh
    /// folder in the temp folder, the installer starts from there, and the app ends the way it
    /// always does.
    #[test]
    fn install_downloads_the_package_starts_the_installer_and_ends_the_app() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = bench(dir.path());
        let url = "https://example.invalid/setup.exe";
        let body = b"the new version's installer";
        let served = Served::new(&[(url, body)]);
        let (app, asked) = test_app(dir.path(), UpdateWay::Installer, Some(served), false);
        set_app(Some(app));
        answer(|state| state.new_version_found(installable(url, body)));
        assert!(matches!(shows(), Some(ConfirmPurpose::NewVersion(_))));

        answer(AppState::confirm_alternative);
        slint::platform::update_timers_and_animations();
        assert!(is_busy(), "the download's answer has not run yet");
        let downloading = words::update_downloading();
        assert!(shown(&bench.window, downloading) > 0, "{downloading}");
        windows::run_posted();
        assert!(!is_busy());
        let started = asked.installers.lock().expect("the record").clone();
        assert_eq!(started.len(), 1, "the installer started once");
        let file = &started[0];
        assert_eq!(fs::read(file).expect("the package"), body);
        let folder = file.parent().expect("its folder");
        assert_eq!(folder.parent(), Some(dir.path().join("temp").as_path()));
        let name = folder.file_name().expect("a name").to_string_lossy();
        assert!(name.starts_with(&format!("{}{NEWER}-", update::download_prefix())));
        // The window is the closing note and waits for the installer's start; the app does not
        // end before.
        let waits = || {
            windows::with_active(|c| {
                let installing = c.state.borrow().as_ref().is_some_and(AppState::installing);
                (installing, c.quitting.borrow().is_some())
            })
        };
        assert!(bench.quitting());
        assert_eq!(waits(), Some((true, false)));

        windows::run_posted();
        assert!(bench.quitting(), "the app ends");
        assert_eq!(waits(), Some((false, true)));
        // The end runs on a worker of its own: it is waited for here.
        let end = windows::with_active(|c| c.quitting.borrow_mut().take()).flatten();
        if let Some(end) = end {
            end.join().expect("the end");
        }
        set_app(None);
        bench.finish();
    }

    /// An installer that does not start leaves the app as it was, says why, and a download that
    /// fails says why too.
    #[test]
    fn an_installer_that_does_not_start_leaves_the_app_running() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = bench(dir.path());
        let url = "https://example.invalid/setup.exe";
        let body = b"the new version's installer";
        let served = Served::new(&[(url, body)]);
        let (app, _) = test_app(dir.path(), UpdateWay::Installer, Some(served), true);
        set_app(Some(app));
        answer(|state| state.new_version_found(installable(url, body)));
        answer(AppState::confirm_alternative);
        windows::run_posted();
        windows::run_posted();
        slint::platform::update_timers_and_animations();
        assert!(!bench.quitting());
        let refused = words::update_installer_failed("refused");
        assert!(shown(&bench.window, &refused) > 0, "{refused}");

        // A package that is not the signed list's: the download fails, and leaves nothing.
        answer(|state| state.new_version_found(installable(url, b"another installer")));
        answer(AppState::confirm_alternative);
        windows::run_posted();
        slint::platform::update_timers_and_animations();
        assert!(!bench.quitting());
        assert!(!is_busy());
        let folders = fs::read_dir(dir.path().join("temp"))
            .expect("the temp folder")
            .count();
        assert_eq!(folders, 1, "only the first download's folder");
        set_app(None);
        bench.finish();
    }
}
