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

use rf_core::{Entry, Os, VPath};
use rf_jobs::{
    JobEvent, JobId, JobSpec, JobState, Progress, Totals, TransferMode, TransferOptions,
    TransferSpec,
};
use slint::ComponentHandle;

use super::{CONTROLLER, Controller, connect};
use crate::jobs::{self, Jobs};
use crate::loader::LoadEvent;
use crate::notify::{Tray, TrayHost, TrayView};
use crate::places;
use crate::settings::{Saver, Settings};
use crate::state::{AppState, Effect, LEFT, TrayCommand};
use crate::{JobWindow, MainWindow, ui_bridge, words};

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
        let window = ui_bridge::new_main_window().expect("the main window");
        window
            .window()
            .set_size(slint::LogicalSize::new(size.0, size.1));
        // What the app gives the window once, as it starts (`begin`).
        ui_bridge::show_shortcuts(&window, Os::CURRENT);
        window.set_remove_app_title(words::remove_app_menu().into());
        window.show().expect("the window shows");
        let jobs = Jobs::start(&data.join("journal"), |_| {}, |_| false).expect("the engine");
        let saver = Saver::new(data.join("config"), true);
        let mut controller = Controller::new(&window, jobs.clone(), Settings::default(), saver);
        let tray = Rc::new(TrayRecord::default());
        controller.tray = Tray::new(Box::new(Rc::clone(&tray)));
        let controller = Rc::new(controller);
        CONTROLLER.with(|cell| *cell.borrow_mut() = Some(Rc::clone(&controller)));
        connect(&window);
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

    /// The controller, as the window's callbacks reach it.
    pub fn controller(&self) -> &Controller {
        &self.controller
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
                work: words::JobWork::of(&spec),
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
                },
            },
        ] {
            self.controller.job_event(event);
        }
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
        assert!(jobs.close_down(Duration::from_secs(10)), "the engine ends");
    }
}

/// The tray icon of the [`Bench`]: what the controller asked it to show, and how many times it
/// had it take its words again.
#[derive(Debug, Default)]
pub struct TrayRecord {
    shown: RefCell<Option<TrayView>>,
    rewords: Cell<usize>,
}

impl TrayHost for TrayRecord {
    fn show(&self, view: &TrayView) -> bool {
        *self.shown.borrow_mut() = Some(view.clone());
        true
    }

    fn hide(&self) {
        *self.shown.borrow_mut() = None;
    }

    fn reword(&self) {
        self.rewords.set(self.rewords.get() + 1);
    }
}
