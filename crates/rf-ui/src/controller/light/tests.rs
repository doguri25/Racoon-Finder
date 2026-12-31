//! The light in a window: when it is drawn, when it rests, and what a job says with it.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_core::{Entry, EntryKind};
use rf_jobs::{
    ConflictPolicy, JobEvent, JobId, JobReport, JobSpec, JobState, Outcome, Progress, Totals,
    TransferMode, TransferOptions, TransferSpec, UndoRecord,
};
use slint::ComponentHandle;

use super::super::testkit::Bench;
use super::Pulse;
use crate::jobs::Started;
use crate::light::paint::Scene;
use crate::settings::{Motion, ThemeChoice};
use crate::state::LEFT;
use crate::words::JobWork;

/// A window over two folders, the left one with three files.
fn bench(dir: &Path) -> Bench {
    i_slint_backend_testing::init_no_event_loop();
    let (left, right) = (dir.join("left"), dir.join("right"));
    let names = ["a.png", "b.rs", "c.zip"];
    let entries = names.map(|name| Entry::new(name, EntryKind::File));
    let bench = Bench::new(dir, &left, &right, &entries, (1000.0, 700.0));
    // As the app does for each window it makes.
    crate::ui_bridge::follow_theme(&bench.window);
    bench.controller().light_in_front(true);
    bench
}

/// Chooses a theme, and has the window hear of it: what follows from a property runs with the timers.
fn choose(bench: &Bench, theme: ThemeChoice) {
    bench.controller().choose_theme(theme);
    slint::platform::update_timers_and_animations();
}

/// The size of the picture the window has.
fn picture(bench: &Bench) -> (u32, u32) {
    let size = bench.window.get_light().size();
    (size.width, size.height)
}

fn runs(bench: &Bench) -> bool {
    bench.controller().lamp.timer.running()
}

fn started(id: u64, spec: JobSpec, work: JobWork) -> Started {
    Started {
        id: JobId(id),
        work,
        spec: Some(Arc::new(spec)),
        origin: Some(LEFT),
        via_history: false,
    }
}

/// A copy from the left pane's folder to the right one's.
fn copy(dir: &Path) -> JobSpec {
    let at = |name: &str| rf_core::VPath::local(dir.join(name)).expect("a local path");
    let source = at("left").join("a.png").expect("a name");
    let options = TransferOptions {
        conflict: ConflictPolicy::Skip,
        ..TransferOptions::default()
    };
    JobSpec::Transfer(
        TransferSpec::into_dir(TransferMode::Copy, &[source], &at("right"), options)
            .expect("a transfer"),
    )
}

fn progress(id: u64, done: u64) -> JobEvent {
    let bytes = |bytes| Totals {
        files: 1,
        dirs: 0,
        bytes,
    };
    JobEvent::Progress {
        id: JobId(id),
        progress: Progress {
            done: bytes(done),
            total: bytes(100),
            current: None,
            bytes_per_sec: 1,
            eta: None,
            checking: false,
        },
    }
}

/// The last picture that was due up to `after` from now.
fn last(bench: &Bench, after: Duration) -> Option<Scene> {
    let mut stage = bench.controller().lamp.stage.borrow_mut();
    let now = Instant::now();
    let due = (1..=80).filter_map(|step| stage.next(now + after * step / 80));
    due.last().map(|(scene, _)| scene)
}

/// The scene the stage shows `after` from now.
fn scene(bench: &Bench, after: Duration) -> Scene {
    last(bench, after).expect("a picture is due")
}

/// THEME-02: a theme without light draws no picture and starts no timer; one with light does both,
/// and leaves nothing behind once another is chosen.
#[test]
fn only_a_theme_of_light_draws_and_only_while_it_shows() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path());
    choose(&bench, ThemeChoice::Light);
    assert_eq!(picture(&bench), (0, 0));
    assert!(!runs(&bench));

    choose(&bench, ThemeChoice::Firefly);
    let (width, height) = picture(&bench);
    assert!(width > 100 && height > 100, "{width} x {height}");
    assert!(runs(&bench), "the lights move");
    let shown = scene(&bench, Duration::from_secs(2));
    assert_eq!(shown.panes.len(), 2);
    assert_eq!(shown.panes[0].motes.len(), 3, "a firefly for each file");
    assert_eq!(shown.panes[1].motes.len(), 0, "none in an empty folder");
    assert!(shown.panes[0].active > 0.9 && shown.panes[1].active < 0.1);

    // Hidden, it rests, and shows again as the window does.
    bench.window.hide().expect("hidden");
    bench.controller().light_step();
    assert!(!runs(&bench), "no timer for a window that is not seen");
    bench.window.show().expect("shown");
    bench.controller().light_shown();
    assert!(runs(&bench));

    choose(&bench, ThemeChoice::Dark);
    assert_eq!(picture(&bench), (0, 0));
    assert!(!runs(&bench));
    bench.finish();
}

/// 멈춤 draws one picture for each change and no timer runs; the settings keep it; and what the
/// system asks counts more than what the settings say.
#[test]
fn still_light_has_no_timer_and_the_system_can_ask_for_it() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path());
    choose(&bench, ThemeChoice::Dawn);
    assert!(runs(&bench));

    bench.controller().choose_motion(Motion::Still);
    assert_eq!(bench.window.get_light_motion(), 2);
    assert!(!runs(&bench));
    assert_ne!(picture(&bench), (0, 0));
    assert_eq!(bench.controller().look.get().motion, Motion::Still);

    bench.controller().choose_motion(Motion::Flowing);
    assert!(runs(&bench));
    // The system asks for less motion.
    bench.controller().light_signals(true, false);
    assert!(!runs(&bench));
    bench.controller().light_signals(false, false);
    assert!(runs(&bench));
    // It saves power: calm, which rests once nothing happens.
    bench.controller().light_signals(false, true);
    let mut stage = bench.controller().lamp.stage.borrow_mut();
    let later = Instant::now() + Duration::from_secs(60);
    stage.next(later);
    let rests = stage.next(later).is_none_or(|(_, next)| next.is_none());
    assert!(rests);
    drop(stage);
    bench.finish();
}

/// The lights of a copy fly from the pane of its source to that of its target while it runs, stop
/// while it waits, and end with a ring.
#[test]
fn a_copy_streams_from_its_source_to_its_target() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path());
    let c = bench.controller();
    choose(&bench, ThemeChoice::Firefly);
    c.light_started(&started(7, copy(dir.path()), JobWork::Copy), true);
    assert_eq!(scene(&bench, Duration::from_millis(1)).flow, None);

    c.light_follows(&progress(7, 40));
    let flow = scene(&bench, Duration::from_secs(3))
        .flow
        .expect("a stream");
    let (from, to) = (flow.from.expect("a source"), flow.to);
    assert!(
        from.x < to.x,
        "from the left pane to the right one: {from:?} {to:?}"
    );
    let done = flow.done.expect("it tells how far it is");
    assert!((done - 0.4).abs() < 0.02, "{done}");

    // It asks something: nothing flies meanwhile.
    c.light_follows(&JobEvent::State {
        id: JobId(7),
        state: JobState::Paused,
    });
    assert_eq!(scene(&bench, Duration::from_secs(9)).flow, None);
    // The piece it was at as it paused is done, and told: still nothing flies.
    c.light_follows(&progress(7, 60));
    assert!(last(&bench, Duration::from_secs(9)).is_none_or(|scene| scene.flow.is_none()));
    c.light_follows(&JobEvent::State {
        id: JobId(7),
        state: JobState::Running,
    });

    c.light_follows(&progress(7, 90));
    assert!(scene(&bench, Duration::from_secs(1)).flow.is_some());
    let spec = copy(dir.path());
    c.light_ended(JobId(7), &Arc::new(JobReport::new(JobId(7), &spec)));
    let shown = scene(&bench, Duration::from_millis(400));
    assert_eq!(shown.ripples.len(), 1);
    assert!(c.lamp.jobs.borrow().is_empty());
    bench.finish();
}

/// What each end says: only what brought something to a pane rings, a cancelled job says nothing,
/// and a job of another window that no pane here shows says nothing here.
#[test]
fn an_end_rings_only_where_it_means_something() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path());
    let c = bench.controller();
    choose(&bench, ThemeChoice::Firefly);
    let at = |name: &str| rf_core::VPath::local(dir.path().join(name)).expect("a path");
    let elsewhere = {
        let source = at("x").join("a.png").expect("a name");
        let options = TransferOptions::default();
        JobSpec::Transfer(
            TransferSpec::into_dir(TransferMode::Copy, &[source], &at("y"), options)
                .expect("a transfer"),
        )
    };
    let undo = JobSpec::Undo(UndoRecord::Renamed {
        from: at("left/a.png"),
        to: at("left/b.png"),
    });
    let cases = [
        (copy(dir.path()), JobWork::Copy, Outcome::Completed, true, 1),
        (copy(dir.path()), JobWork::Copy, Outcome::Aborted, true, 1),
        (copy(dir.path()), JobWork::Copy, Outcome::Cancelled, true, 0),
        (
            copy(dir.path()),
            JobWork::Copy,
            Outcome::Completed,
            false,
            1,
        ),
        (elsewhere, JobWork::Copy, Outcome::Completed, false, 0),
        (undo, JobWork::Undo, Outcome::Completed, true, 1),
    ];
    for (at, (spec, work, outcome, own, rings)) in cases.into_iter().enumerate() {
        let id = 20 + at as u64;
        let mut report = JobReport::new(JobId(id), &spec);
        report.outcome = outcome;
        // The rings of the case before have gone.
        let _ = last(&bench, Duration::from_secs(20));
        c.light_started(&started(id, spec, work), own);
        c.light_ended(JobId(id), &Arc::new(report));
        let shown = last(&bench, Duration::from_millis(200));
        assert_eq!(
            shown.map_or(0, |scene| scene.ripples.len()),
            rings,
            "case {at}: {work:?} {outcome:?}"
        );
    }
    bench.finish();
}

/// A window whose pictures come late moves less; one late picture is nothing.
#[test]
fn pictures_that_come_too_late_tire_the_light() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let mut pulse = Pulse::default();
    let mut now = start;
    for _ in 0..60 {
        pulse.beat(now, Some(now + ms(33)));
        now += ms(40);
    }
    pulse.beat(now + ms(700), Some(now + ms(733)));
    assert!(!pulse.tired());
    now += ms(740);
    for _ in 0..60 {
        pulse.beat(now, Some(now + ms(33)));
        now += ms(40);
    }
    assert!(!pulse.tired());
    for _ in 0..40 {
        pulse.beat(now, Some(now + ms(33)));
        now += ms(120);
    }
    assert!(pulse.tired());
}
