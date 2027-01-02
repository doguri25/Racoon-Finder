//! Test support compiled into the library: a main window with its controller over two folders a
//! test made, for the tests of the screens that need the controller and must run in a binary of
//! their own (`tests/language_switch.rs`, whose tests alone change the language of their run).
//! The app never calls it.
//!
//! What the controller hears from workers and the job engine comes back through the event loop,
//! which the tests' backend does not run: the bench gives the controller the listings and the
//! job's news itself, as those would.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rf_core::{Entry, ErrorKind, Os, VPath};
use rf_jobs::{
    CopiedBy, CreatedItem, FailureReason, ItemFailure, JobEvent, JobId, JobReport, JobSpec,
    JobState, Outcome, Progress, Stage, Totals, TransferMode, TransferOptions, TransferSpec,
    UndoRecord,
};
use rf_preview::Facts;
use rf_vfs::ShellPlace;
use slint::ComponentHandle;

use super::{Controller, connect};
use crate::ai::desk::Desk;
use crate::config_file::Saver;
use crate::format::shell_place_at;
use crate::jobs::{self, Jobs};
use crate::loader::LoadEvent;
use crate::notify::{Tray, TrayHost, TrayView};
use crate::places::{self, Place};
use crate::settings::Settings;
use crate::state::photo::{Loaded, Photos, Pixels, Read};
use crate::state::{AppState, Effect, LEFT, TrayCommand};
use crate::windows;
use crate::words::JobWork;
use crate::{ItemMenu, JobWindow, MainWindow, PhotoWindow, ui_bridge, words};

/// A shown main window with its controller, reachable as the app's is ([`super::with`]), over
/// the folders `left` and `right`, whose listings it was given. Its tray icon is a record of
/// what the controller asks of it ([`TrayRecord`]): the app's own makes the system's icon,
/// which only the main thread may make on macOS, and the tests run on other threads.
pub struct Bench {
    pub window: MainWindow,
    controller: Rc<Controller>,
    jobs: Jobs,
    tray: Rc<TrayRecord>,
    left: VPath,
    right: VPath,
}

impl fmt::Debug for Bench {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bench")
            .field("left", &self.left)
            .field("right", &self.right)
            .finish_non_exhaustive()
    }
}

impl Bench {
    /// The window, `size` (its width and height), shown on the testing backend that the caller
    /// has set up, its controller with the settings of a first run, the job engine's journal and
    /// the settings in `data`; the left pane lists `left` as holding `entries`, the right one
    /// `right` as empty, and the sidebar has the places of the shell (내 PC, 휴지통), which ask
    /// the system nothing.
    pub fn new(
        data: &Path,
        left: &Path,
        right: &Path,
        entries: &[Entry],
        size: (f32, f32),
    ) -> Bench {
        Bench::with_desk(data, left, right, entries, size, Arc::new(Desk::apart()))
    }

    /// The same, where the keys of the services of AI are at `desk`, and what is asked of them goes over its
    /// wire.
    pub fn with_desk(
        data: &Path,
        left: &Path,
        right: &Path,
        entries: &[Entry],
        size: (f32, f32),
        desk: Arc<Desk>,
    ) -> Bench {
        let window = ui_bridge::new_main_window().expect("the main window");
        window
            .window()
            .set_size(slint::LogicalSize::new(size.0, size.1));
        // What the app gives the window once, as it starts (`begin`).
        ui_bridge::show_shortcuts(&window, Os::CURRENT);
        window.set_remove_app_title(words::remove_app_menu().into());
        window.show().expect("the window shows");
        let jobs = Jobs::start(
            rf_vfs::Vfs::with_local_and_shell(),
            &data.join("journal"),
            |_| {},
            |_| false,
        )
        .expect("the engine");
        let saver = Saver::new(data.join("config"), true);
        // A bench of its own: the windows of an earlier bench of the thread leave the list.
        windows::clear();
        let mut controller = Controller::new(&window, jobs.clone(), Settings::default(), saver);
        let tray = Rc::new(TrayRecord::default());
        controller.ai = desk;
        controller.tray = Rc::new(Tray::new(Box::new(Rc::clone(&tray))));
        let controller = Rc::new(controller);
        let id = controller.id();
        windows::insert(id, None, Rc::clone(&controller));
        connect(&window, id);
        leave_the_clipboard(&window);
        let (left, right) = (
            VPath::local(left).expect("a local path"),
            VPath::local(right).expect("a local path"),
        );
        let (mut state, effects) = AppState::new(left.clone(), right.clone(), None);
        for effect in effects {
            if let Effect::Load(request) = effect {
                let listed = if request.path == left {
                    entries.to_vec()
                } else {
                    Vec::new()
                };
                state.loaded(LoadEvent::Listed {
                    generation: request.generation,
                    entries: listed,
                });
            }
        }
        state.share_ejects(controller.ejects.clone());
        *controller.state.borrow_mut() = Some(state);
        controller.set_places(&places::shell_places());
        controller.redraw();
        slint::platform::update_timers_and_animations();
        Bench {
            window,
            controller,
            jobs,
            tray,
            left,
            right,
        }
    }

    /// A second main window beside the bench's, as its 새 창 opens one (LAY-07), over the same
    /// folders, whose listings come through the event loop (the tests' backend runs none): it
    /// shares the bench's engine, settings and tray icon, and keeps its own panes and dialogs.
    pub fn beside(&self) -> Beside {
        let (id, session) = self.controller.show_beside().expect("the new window");
        let (left, right) = (self.left.clone(), self.right.clone());
        let window = windows::with(id, |c| {
            let window = c.window.upgrade().expect("the new window");
            leave_the_clipboard(&window);
            c.open(left, right, session, &[], None, &jiff::tz::TimeZone::UTC);
            window
        })
        .expect("the new window is in the list");
        slint::platform::update_timers_and_animations();
        Beside { window }
    }

    /// The window's close button with the bench's jobs under way, on a system without a tray:
    /// the window asks before the app ends.
    pub fn ask_to_quit(&self) {
        self.controller.update(AppState::request_close);
        slint::platform::update_timers_and_animations();
    }

    /// Whether a dialog shows over the window.
    pub fn asks(&self) -> bool {
        self.controller
            .state
            .borrow()
            .as_ref()
            .is_some_and(|state| state.modal().is_some())
    }

    /// Whether the app is ending.
    pub fn quitting(&self) -> bool {
        self.controller
            .state
            .borrow()
            .as_ref()
            .is_some_and(AppState::quitting)
    }

    /// The settings as the controller keeps them, to be written.
    pub fn settings(&self) -> Settings {
        self.controller.settings.borrow().clone()
    }

    /// A copy of `name` from the left pane's folder to the right one's runs, as the engine
    /// would tell of it: it is under way, a byte of it done, on that file.
    pub fn copy_runs(&self, name: &str) {
        let source = self.left.join(name).expect("a name");
        let spec = JobSpec::Transfer(
            TransferSpec::into_dir(
                TransferMode::Copy,
                std::slice::from_ref(&source),
                &self.right,
                TransferOptions::default(),
            )
            .expect("a transfer"),
        );
        let id = JobId(1);
        self.controller.update(|state| {
            state.track(jobs::Started {
                id,
                work: JobWork::of(&spec),
                spec: Some(Arc::new(spec.clone())),
                origin: Some(LEFT),
                via_history: false,
            });
            Vec::new()
        });
        for event in [
            JobEvent::State {
                id,
                state: JobState::Queued,
            },
            JobEvent::State {
                id,
                state: JobState::Running,
            },
            JobEvent::Progress {
                id,
                progress: Progress {
                    done: Totals {
                        files: 0,
                        dirs: 0,
                        bytes: 1,
                    },
                    total: Totals {
                        files: 1,
                        dirs: 0,
                        bytes: 4,
                    },
                    current: Some(source.clone()),
                    bytes_per_sec: 1,
                    eta: None,
                    checking: false,
                },
            },
        ] {
            self.controller.job_event(event);
        }
        slint::platform::update_timers_and_animations();
    }

    /// The places of the sidebar are `found`, as a worker that looked for them would hand them
    /// over (they may have been made before a change of the language).
    pub fn set_places(&self, found: &[Place]) {
        self.controller.set_places(found);
        slint::platform::update_timers_and_animations();
    }

    /// The tabs that show 내 PC are given its listing, the drives of the sidebar, as the
    /// controller's answer to their request would (it comes through the event loop).
    pub fn list_computer(&self) {
        self.controller.update(|state| {
            let waiting: Vec<u64> = state
                .panes()
                .iter()
                .flat_map(crate::pane::Pane::tabs)
                .filter(|tab| shell_place_at(tab.location()) == Some(ShellPlace::Computer))
                .map(crate::pane::Tab::generation)
                .collect();
            waiting
                .into_iter()
                .flat_map(|generation| state.list_computer(generation))
                .collect()
        });
        slint::platform::update_timers_and_animations();
    }

    /// The copy of `name` from the left pane's folder to the right one's has ended, and its undo
    /// could not send the copy to the trash: a worker looks at the copy's original before the
    /// copy is offered for a delete for good, under a note that stays while it does. Its answer
    /// comes through the event loop: the check stays under way.
    pub fn copies_check_runs(&self, name: &str) {
        let (source, copy) = (
            self.left.join(name).expect("a name"),
            self.right.join(name).expect("a name"),
        );
        let copied = JobSpec::Transfer(
            TransferSpec::into_dir(
                TransferMode::Copy,
                std::slice::from_ref(&source),
                &self.right,
                TransferOptions::default(),
            )
            .expect("a transfer"),
        );
        let record = UndoRecord::Copied {
            created: vec![CreatedItem {
                path: copy.clone(),
                is_dir: false,
                size: 4,
                modified: None,
                identity: None,
            }],
            overwritten: 0,
            at: None,
            by: CopiedBy::Copy,
        };
        let mut report = JobReport::new(JobId(11), &copied);
        report.undo = Some(record.clone());
        self.ended(copied, JobWork::Copy, report);
        let undo = JobSpec::Undo(record);
        let mut report = JobReport::new(JobId(12), &undo);
        report.outcome = Outcome::CompletedWithErrors;
        report.failures = vec![ItemFailure {
            source: Some(copy),
            target: None,
            stage: Stage::Delete,
            kind: ErrorKind::Unsupported,
            message: String::new(),
            reason: Some(FailureReason::TrashRefused),
        }];
        self.ended(undo, JobWork::Undo, report);
    }

    /// The job of `spec`, doing `work`, has ended with `report`, as the engine would tell of it.
    fn ended(&self, spec: JobSpec, work: JobWork, report: JobReport) {
        let id = report.id;
        self.controller.update(|state| {
            state.track(jobs::Started {
                id,
                work,
                spec: Some(Arc::new(spec)),
                origin: Some(LEFT),
                via_history: work == JobWork::Undo,
            });
            Vec::new()
        });
        self.controller.job_event(JobEvent::Finished {
            id,
            report: Arc::new(report),
        });
        slint::platform::update_timers_and_animations();
    }

    /// The window hides while its jobs go on behind the tray icon, as the question before it
    /// closes offers (XFER-15), on a system that has a tray.
    pub fn to_tray(&self) {
        self.controller.update(|state| {
            state.set_tray(true);
            state.request_close()
        });
        self.controller.update(AppState::confirm_alternative);
        slint::platform::update_timers_and_animations();
    }

    /// The window shows again from behind the tray icon (its 창 열기).
    pub fn from_tray(&self) {
        self.controller
            .update(|state| state.tray_command(TrayCommand::Open));
        slint::platform::update_timers_and_animations();
    }

    /// What the tray icon shows, while it shows: the view the controller gave it last.
    pub fn tray(&self) -> Option<TrayView> {
        self.tray.shown.borrow().clone()
    }

    /// How many times the controller had the tray icon take its words again.
    pub fn tray_rewords(&self) -> usize {
        self.tray.rewords.get()
    }

    /// The job panel's own window, once it has been made (LAY-09).
    pub fn job_window(&self) -> Option<JobWindow> {
        self.controller
            .panel
            .window
            .borrow()
            .as_ref()
            .map(ComponentHandle::clone_strong)
    }

    /// The photo viewer opens with the files `names` of the left folder, at the first (VIEW-04).
    /// None is read: the reader's answers come through the event loop.
    pub fn open_photos(&self, names: &[&str]) {
        let photos = names.iter().map(|name| self.left.join(name));
        let photos: Vec<VPath> = photos.map(|path| path.expect("a name")).collect();
        let photos = Photos::new(photos, 0).expect("a photo");
        self.controller.show_photos(photos);
        slint::platform::update_timers_and_animations();
    }

    /// The photo numbered `index` of the open viewer was read: a white one, `width` by `height`.
    pub fn photo_is_read(&self, index: usize, width: u32, height: u32) {
        self.photo_came(index, Ok(white(width, height)));
    }

    /// What came of reading the photo numbered `index` of the open viewer is `read`.
    pub(super) fn photo_came(&self, index: usize, read: Read) {
        let c = &self.controller;
        c.photo_read(c.last_viewer(), index, read);
        slint::platform::update_timers_and_animations();
    }

    /// The photo viewer's window, while it is open.
    pub fn photo_window(&self) -> Option<PhotoWindow> {
        self.controller.photos.window()
    }

    #[cfg(test)]
    pub(super) fn controller(&self) -> &Controller {
        &self.controller
    }

    /// The controller goes, and the engine shuts down.
    pub fn finish(self) {
        let Bench {
            window,
            controller,
            jobs,
            ..
        } = self;
        drop(controller);
        super::end();
        let _ = window.hide();
        let wait = Duration::from_secs(10);
        assert!(jobs.close_down_with_grace(wait, wait), "the engine ends");
    }
}

/// A white photo as a worker reads it, with a camera and the time it was taken.
pub(super) fn white(width: u32, height: u32) -> Loaded {
    let mut pixels = Pixels::new(width, height);
    pixels.make_mut_slice().fill([u8::MAX; 4].into());
    Loaded {
        width,
        height,
        file: 2048,
        see_through: false,
        levels: vec![pixels],
        frames: Vec::new(),
        facts: Facts {
            camera: Some("X-T5".to_owned()),
            iso: Some(400),
            ..Facts::default()
        },
    }
}

/// A main window that a [`Bench`]'s window opened beside it ([`Bench::beside`]). The list of the
/// app's windows keeps it until the bench finishes.
pub struct Beside {
    pub window: MainWindow,
}

impl fmt::Debug for Beside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Beside").finish_non_exhaustive()
    }
}

/// The tray icon of the [`Bench`]: what the controller asked it to show, how many times it was
/// made, and how many times it had it take its words again.
#[derive(Debug, Default)]
pub struct TrayRecord {
    pub(super) shown: RefCell<Option<TrayView>>,
    /// How many icons were made: the first view after none, or after one taken away.
    pub(super) made: Cell<usize>,
    /// What the system says of the icon: that it is there or not, or nothing.
    pub(super) there: Cell<Option<bool>>,
    /// The system has a tray, whatever the one the tests run on has.
    pub(super) offered: Cell<bool>,
    rewords: Cell<usize>,
}

impl TrayHost for TrayRecord {
    fn show(&self, view: &TrayView) -> bool {
        if self.shown.replace(Some(view.clone())).is_none() {
            self.made.set(self.made.get() + 1);
        }
        true
    }

    fn hide(&self) {
        *self.shown.borrow_mut() = None;
    }

    fn reword(&self) {
        self.rewords.set(self.rewords.get() + 1);
    }

    fn offered(&self) -> bool {
        self.offered.get() || rf_platform::desktop::TRAY
    }

    fn there(&self) -> Option<bool> {
        self.there.get()
    }
}

/// The menus of `window`, connected to its controller, ask the tests' answer whether a paste
/// has files (none), not the system's clipboard: the tests run on threads of their own, and on
/// macOS two threads that ask the pasteboard at once can crash the test binary.
pub(crate) fn leave_the_clipboard(window: &MainWindow) {
    window
        .global::<ItemMenu<'_>>()
        .on_no_files_to_paste(|| true);
}
