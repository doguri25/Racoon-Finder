//! The light behind the panes (THEME-02, [`crate::light`]): the controller tells the window's
//! [`Stage`] what happens (a folder came, the pane with the keyboard changed, a job runs or ended,
//! the window is used, hidden or behind), paints the pictures it asks for and gives them to the
//! window (`MainWindow.light`).
//!
//! The [`Lamp`] has the only timer, one shot for each picture that is due. While nothing moves none
//! is, and the app does nothing. A theme without light never starts it.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_jobs::{JobEvent, JobId, JobReport, JobSpec, JobState, Outcome};
use rf_vfs::ShellPlace;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Image, TimerMode};

use super::{Controller, spawn_worker, with};
use crate::jobs::{Started, part_done};
use crate::light::paint::{Area, enlarged, paint};
use crate::light::sky::Sky;
use crate::light::stage::{End, Stage};
use crate::own_theme;
use crate::pane::LoadStatus;
use crate::settings::Motion;
use crate::state::{AppState, LEFT, RIGHT};
use crate::ui_bridge::{self, post};
use crate::words::JobWork;
use crate::{MainWindow, PanePlace, Theme};

/// The picture for a renderer that does not smooth it has this many times the cells each way.
const ENLARGED: u32 = 3;

/// How long after a window shows the desktop of Linux is asked a second time.
const ASK_AGAIN: Duration = Duration::from_secs(5);

/// The light of one window.
pub(super) struct Lamp {
    stage: RefCell<Stage<JobId>>,
    timer: slint::Timer,
    /// The jobs that run, and what the light knows of each.
    jobs: RefCell<Vec<Way>>,
    /// The system asks apps to move less.
    still: Cell<bool>,
    /// The system saves power.
    spares: Cell<bool>,
    pulse: RefCell<Pulse>,
    /// Whether the system's own widgets are dark, as the window told last.
    pub(super) system_dark: Cell<bool>,
}

/// What the light knows of a job.
struct Way {
    id: JobId,
    work: JobWork,
    /// This window started it.
    own: bool,
    /// It empties the trash.
    empties: bool,
    /// It goes on: neither does it wait for an answer nor was it paused.
    flows: bool,
    /// The folders it takes something from and brings it to, where its spec names one of each.
    from: Option<VPath>,
    to: Option<VPath>,
}

impl Way {
    fn of(started: &Started, own: bool, empties: bool) -> Way {
        let (from, to) = started.spec.as_deref().map_or((None, None), folders);
        Way {
            id: started.id,
            work: started.work,
            own,
            empties,
            flows: true,
            from,
            to,
        }
    }

    /// What the light says of its end.
    fn end(&self, outcome: Outcome) -> End {
        match (outcome, self.work) {
            (Outcome::CompletedWithErrors | Outcome::Aborted, _) => End::Failed,
            (Outcome::Completed, _) if self.empties => End::Emptied,
            (Outcome::Completed, JobWork::Undo) => End::Undone,
            (Outcome::Completed, _) if self.to.is_some() => End::Done,
            (Outcome::Completed, JobWork::Redo | JobWork::Sync) => End::Done,
            // It was cancelled; or what only made, renamed or trashed something, which the list shows.
            _ => End::Nothing,
        }
    }
}

/// The folder a job takes items from and the one it brings them to: those of its first item, which
/// are those of all where the window makes the job.
fn folders(spec: &JobSpec) -> (Option<VPath>, Option<VPath>) {
    match spec {
        JobSpec::Transfer(transfer) => transfer.items.first().map_or((None, None), |item| {
            (item.source.parent(), item.target.parent())
        }),
        JobSpec::Pack(pack) => (
            pack.sources.first().and_then(VPath::parent),
            pack.target.parent(),
        ),
        JobSpec::Convert(convert) => {
            let folder = convert.sources.first().and_then(VPath::parent);
            (folder.clone(), folder)
        }
        JobSpec::RestoreFromTrash { items } => {
            let home = items.first().and_then(|(_, to)| to.parent());
            let trash = ShellPlace::Trash.path();
            (Some(trash), home.and_then(|home| VPath::local(home).ok()))
        }
        _ => (None, None),
    }
}

/// How late the pictures come. A window that cannot be drawn as often as the light moves is slow to
/// use while it does: the light then moves only as something happens, until the next start or the
/// next choice in the menu.
#[derive(Debug, Default)]
struct Pulse {
    due: Option<Instant>,
    /// The mean lateness of late, in seconds.
    late: f32,
    count: u32,
}

impl Pulse {
    /// The mean lateness that is too much, and how many pictures tell it.
    const LATE: f32 = 0.045;
    const ENOUGH: u32 = 20;

    /// A picture is made at `now`; the next one is due at `next`.
    fn beat(&mut self, now: Instant, next: Option<Instant>) {
        if let Some(due) = self.due {
            // One that is very late says no more than one that is late: the window was dragged, or
            // the computer slept.
            let late = now.saturating_duration_since(due).as_secs_f32().min(0.25);
            self.late += (late - self.late) / 12.0;
            self.count = self.count.saturating_add(1);
        }
        self.due = next;
    }

    fn tired(&self) -> bool {
        self.count >= Self::ENOUGH && self.late > Self::LATE
    }
}

impl Lamp {
    pub(super) fn new() -> Lamp {
        Lamp {
            stage: RefCell::default(),
            timer: slint::Timer::default(),
            jobs: RefCell::default(),
            still: Cell::new(false),
            spares: Cell::new(false),
            pulse: RefCell::default(),
            system_dark: Cell::new(false),
        }
    }

    fn lit(&self) -> bool {
        self.stage.borrow().lit()
    }

    /// How the light moves when the settings say `chosen`.
    fn motion(&self, chosen: Motion) -> Motion {
        match chosen {
            _ if self.still.get() => Motion::Still,
            Motion::Flowing if self.spares.get() || self.pulse.borrow().tired() => Motion::Calm,
            chosen => chosen,
        }
    }
}

/// Where a pane is, as the painter wants it; none for one that does not show.
fn area(place: &PanePlace) -> Option<Area> {
    (place.width >= 1.0 && place.height >= 1.0).then_some(Area {
        x: place.x,
        y: place.y,
        width: place.width,
        height: place.height,
    })
}

/// The pane that shows `folder`, or lists what is below a folder above it.
fn side_of(state: &AppState, folder: &VPath) -> Option<usize> {
    let shows = |side: &usize| {
        let tab = state.panes()[*side].active_tab();
        tab.location() == folder || tab.deep().is_some() && folder.starts_with(tab.location())
    };
    [LEFT, RIGHT].into_iter().find(shows)
}

impl Controller {
    /// The window took the tokens of its theme (`theme-shown`), with the system's own widgets dark
    /// or not: the light takes its colors from the same theme, and the system's title bar too.
    pub(super) fn dress_light(&self, system_dark: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.lamp.system_dark.set(system_dark);
        let lit = window.global::<Theme<'_>>().get_lit();
        if !lit && !self.lamp.lit() {
            return;
        }
        let look = self.look.get();
        let high_contrast = rf_platform::desktop::high_contrast();
        let tokens = own_theme::tokens(look.theme, system_dark, high_contrast);
        let trails = tokens.light.as_ref().is_some_and(|light| light.trail > 0.0);
        for pane in &self.panes {
            pane.show_trails(trails);
        }
        let newly_lit = {
            let mut stage = self.lamp.stage.borrow_mut();
            let dark = !stage.lit();
            if dark {
                // The choice of the theme is a use of the window.
                stage.used(Instant::now());
            }
            stage.dress(&tokens, self.lamp.motion(look.motion));
            dark && stage.lit()
        };
        if newly_lit {
            // Nobody asked while nothing moved.
            self.ask_light_signals();
        }
        self.color_title_bar();
        // What it says now shows at once, not when the picture before it was over.
        self.lamp.timer.stop();
        if self.lamp.lit() {
            self.follow_light();
        } else {
            window.set_light(Image::default());
        }
    }

    /// A theme of light shows.
    pub(super) fn is_lit(&self) -> bool {
        self.lamp.lit()
    }

    /// The settings, or the system, say something else of how the light moves.
    fn redress_light(&self) {
        if self.lamp.lit() {
            self.dress_light(self.lamp.system_dark.get());
        }
    }

    /// The movement chosen in the 보기 menu, here or in another window.
    pub(super) fn light_motion_chosen(&self) {
        *self.lamp.pulse.borrow_mut() = Pulse::default();
        self.redress_light();
    }

    /// The system's title bar has the color of the window below it under a theme of light, and the
    /// system's own under the others (Windows 11 alone lets an app say so).
    pub(super) fn color_title_bar(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let shown = window.global::<Theme<'_>>();
        let color = |color: slint::Color| [color.red(), color.green(), color.blue()];
        let colors = shown
            .get_lit()
            .then(|| (color(shown.get_bg()), color(shown.get_text())));
        let (ground, text) = colors.unzip();
        rf_platform::desktop::color_title_bar(self.owner(), ground, text);
    }

    /// Asks the system whether apps should move less and whether it saves power, on a worker: on
    /// Linux its answer may take a moment. Asked as the window shows and each time it comes to the
    /// front.
    pub(super) fn ask_light_signals(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        // A window of the tests' backend asks the system nothing.
        let real = window.window().with_winit_window(|_| ()).is_some();
        if !real || !self.lamp.lit() {
            return;
        }
        let id = self.id;
        spawn_worker(id, "rf-ui-signals", move || {
            let still = rf_platform::desktop::reduced_motion();
            let spares = rf_platform::desktop::saves_power();
            post(id, move |c| c.light_signals(still, spares));
        });
    }

    /// What the system asks of what moves.
    fn light_signals(&self, still: bool, spares: bool) {
        let before = (
            self.lamp.still.replace(still),
            self.lamp.spares.replace(spares),
        );
        if before != (still, spares) {
            self.redress_light();
        }
    }

    /// The panes came to show something else, or stand elsewhere: the light follows.
    pub(super) fn follow_light(&self) {
        if !self.lamp.lit() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let now = Instant::now();
        {
            let mut stage = self.lamp.stage.borrow_mut();
            let size = window.window();
            let size = size.size().to_logical(size.scale_factor());
            let panes = [window.get_left_place(), window.get_right_place()];
            stage.lay_out(size.width, size.height, panes.each_ref().map(area));
            if let Some(state) = self.state.borrow().as_ref() {
                stage.turn_to(state.active(), now);
                for side in [LEFT, RIGHT] {
                    let tab = state.panes()[side].active_tab();
                    match tab.status() {
                        // The light of the folder before stays until this one is known.
                        LoadStatus::Loading => {}
                        LoadStatus::Ready => {
                            let place = tab.location().to_string();
                            let sky = Sky::of(Path::new(&place), tab.mix());
                            stage.show(side, Some(sky), now);
                        }
                        LoadStatus::Failed(_) => stage.show(side, None, now),
                    }
                }
            }
        }
        self.light_moves();
    }

    /// Something of the light changed: its next picture is made at once, unless the timer has it
    /// made in a moment anyway.
    fn light_moves(&self) {
        if !self.lamp.timer.running() {
            self.lamp.pulse.borrow_mut().due = None;
            self.light_step();
        }
    }

    /// Makes the picture that is due, if one is, and has the timer make the one after it.
    fn light_step(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let now = Instant::now();
        let shown = window.window();
        let due = {
            let mut stage = self.lamp.stage.borrow_mut();
            stage.seen(shown.is_visible() && !shown.is_minimized());
            stage.next(now)
        };
        let Some((scene, next)) = due else {
            self.lamp.timer.stop();
            return;
        };
        let picture = paint(&scene);
        let picture = if ui_bridge::blends(shown) {
            picture
        } else {
            enlarged(&picture, ENLARGED)
        };
        window.set_light(Image::from_rgb8(picture));
        let tired = {
            let mut pulse = self.lamp.pulse.borrow_mut();
            let before = pulse.tired();
            pulse.beat(now, next.map(|next| now + next));
            pulse.tired() && !before
        };
        let Some(next) = next else {
            self.lamp.timer.stop();
            return;
        };
        let id = self.id;
        let wait = next
            .saturating_sub(now.elapsed())
            .max(Duration::from_millis(1));
        self.lamp.timer.start(TimerMode::SingleShot, wait, move || {
            with(id, Controller::light_step);
        });
        if tired {
            self.redress_light();
        }
    }

    /// A job started, in this window (`own`) or in another.
    pub(super) fn light_started(&self, started: &Started, own: bool) {
        let state = self.state.borrow();
        let empties = state
            .as_ref()
            .is_some_and(|state| state.empties_trash(started));
        drop(state);
        let way = Way::of(started, own, empties);
        self.lamp.jobs.borrow_mut().push(way);
    }

    /// The panes that show the folders the job `way` takes from and brings to.
    fn light_sides(&self, way: &Way) -> (Option<usize>, Option<usize>) {
        let state = self.state.borrow();
        let side = |folder: &Option<VPath>| {
            let folder = folder.as_ref()?;
            side_of(state.as_ref()?, folder)
        };
        (side(&way.from), side(&way.to))
    }

    /// The jobs that ran as the window opened are followed as those that start later.
    pub(super) fn light_joins(&self) {
        let under_way = self.state.borrow().as_ref().map(AppState::jobs_under_way);
        for (started, flows) in under_way.unwrap_or_default() {
            self.light_started(&started, false);
            if let Some(way) = self.lamp.jobs.borrow_mut().last_mut() {
                way.flows = flows;
            }
        }
    }

    /// News of a job that runs.
    pub(super) fn light_follows(&self, event: &JobEvent) {
        // Remembered without a light too: one may be chosen while the job waits.
        if let JobEvent::State { id, state } = event
            && let Some(way) = (self.lamp.jobs.borrow_mut().iter_mut()).find(|way| way.id == *id)
        {
            way.flows = matches!(state, JobState::Planning | JobState::Running);
        }
        if !self.lamp.lit() {
            return;
        }
        let now = Instant::now();
        match event {
            JobEvent::Progress { id, progress } => {
                let jobs = self.lamp.jobs.borrow();
                // A job that was paused still tells of the piece it was at.
                let Some(way) = jobs.iter().find(|way| way.id == *id && way.flows) else {
                    return;
                };
                let (from, to) = self.light_sides(way);
                let mut stage = self.lamp.stage.borrow_mut();
                stage.work(*id, from, to, now);
                stage.progress(*id, part_done(progress));
            }
            // It waits: nothing flows meanwhile.
            JobEvent::State { id, state }
                if !matches!(state, JobState::Planning | JobState::Running) =>
            {
                self.lamp.stage.borrow_mut().work_stops(*id, now);
            }
            _ => return,
        }
        self.light_moves();
    }

    /// A job ended.
    pub(super) fn light_ended(&self, id: JobId, report: &Arc<JobReport>) {
        let way = {
            let mut jobs = self.lamp.jobs.borrow_mut();
            let at = jobs.iter().position(|way| way.id == id);
            at.map(|at| jobs.swap_remove(at))
        };
        let Some(way) = way.filter(|_| self.lamp.lit()) else {
            return;
        };
        let now = Instant::now();
        let (from, to) = self.light_sides(&way);
        // The light speaks of what this window shows or did.
        let end = if way.own || to.is_some() {
            way.end(report.outcome)
        } else {
            End::Nothing
        };
        {
            let mut stage = self.lamp.stage.borrow_mut();
            // One that was quick, or ended out of sight, has its sign where it brought something.
            stage.work(id, from, to, now);
            stage.work_ended(id, end, now);
        }
        self.light_moves();
    }

    /// The user does something in the window: a key, a click, the wheel.
    pub(super) fn light_used(&self) {
        if self.lamp.lit() {
            self.lamp.stage.borrow_mut().used(Instant::now());
            self.light_moves();
        }
    }

    /// The window came to the front, or another one did.
    pub(super) fn light_in_front(&self, front: bool) {
        if front {
            self.ask_light_signals();
            self.ask_accent();
        }
        // Told without a light too: one may be chosen while the window is in front.
        self.lamp.stage.borrow_mut().in_front(front, Instant::now());
        if self.lamp.lit() {
            self.light_moves();
        }
    }

    /// The window shows again: its light goes on.
    pub(super) fn light_shown(&self) {
        self.color_title_bar();
        self.ask_light_signals();
        self.ask_accent();
        self.follow_light();
        // Right after the user signed in, the desktop of Linux may answer too late for the first
        // question.
        if cfg!(target_os = "linux") && (self.lamp.lit() || self.look.get().follow_accent) {
            let id = self.id;
            slint::Timer::single_shot(ASK_AGAIN, move || {
                with(id, |c| {
                    c.ask_light_signals();
                    c.ask_accent();
                });
            });
        }
    }
}

/// Has the window tell of its theme and of where its panes stand.
pub(super) fn connect_light(window: &MainWindow, id: crate::windows::WindowId) {
    window.on_theme_shown(move |system_dark| {
        with(id, |c| c.dress_light(system_dark));
    });
    window.on_places_changed(move || {
        with(id, Controller::follow_light);
    });
}

#[cfg(test)]
mod tests;
