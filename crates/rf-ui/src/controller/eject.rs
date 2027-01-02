//! Carries out 꺼내기 (MACX-04, [`crate::state::EJECT_COMMAND`]): every window lets go of the files it has
//! open on the drive, then a worker has the system eject it, and every window learns whether it went.
//! The list of the drives may be older than the disk, so that a worker first asks the system for all
//! that goes with it.

use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_platform::Look;
use rf_platform::eject::{EjectError, Ejected, all_of, eject, is_mounted};
use slint::{Model as _, ModelRc, VecModel};

use super::Controller;
use super::usage::{Reads, all_reads};
use crate::counting::desk::Desk;
use crate::jobs::JobEffect;
use crate::state::{Answer, Effect, is_on};
use crate::windows::WindowId;
use crate::{EjectNote, MainWindow, windows, words};

/// How long a disk may take to go before a note says that it is on its way.
const EJECT_SHOWS_AFTER: Duration = Duration::from_secs(1);

/// How long what was counted on a disk may take to notice that it is to stop, before the system is asked
/// all the same. A disk that answers needs no more than one list for that.
const COUNT_ENDS_WITHIN: Duration = Duration::from_secs(1);

/// Waits until `desk` and the windows of 디스크 사용량 (`reads`) read nothing at `roots` any more, which would
/// keep them from going. Not for the UI thread.
fn end_counts(desk: &Desk, reads: &[Reads], roots: &[VPath]) {
    let since = Instant::now();
    // Each of them is left, whatever the others say.
    while (roots.iter().filter(|root| !desk.leave(root)).count() > 0
        || reads.iter().any(|reads| reads.is_on(roots)))
        && since.elapsed() < COUNT_ENDS_WITHIN
    {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Has `eject` eject the disk whose volumes are mounted at `roots`, once nothing reads there any more, and
/// says which of them went too. Not for the UI thread.
fn let_go<T>(
    roots: &[VPath],
    counts_end: impl FnOnce(),
    eject: impl FnOnce(&[VPath]) -> T,
) -> (T, Vec<VPath>) {
    // Who looks at all drives meanwhile, for another disk that came, asks this one nothing: the system
    // would not let it go.
    let spared = Look::spare(roots);
    counts_end();
    spared.wait(COUNT_ENDS_WITHIN);
    let result = eject(roots);
    // Some may have gone although one is in use.
    let went = |root: &&VPath| !is_mounted(root);
    (result, roots.iter().filter(went).cloned().collect())
}

/// The volumes at `gone` have gone: every window shows that, whichever of them asked, `id` if it is there.
fn have_gone(id: WindowId, gone: Vec<VPath>) {
    // The windows have the labels and tags in common: once is enough.
    let roots = gone.clone();
    windows::post_or_active(id, move |c| {
        c.stickers.disks_gone(&roots);
        c.share_stickers();
    });
    windows::post_all(move |c| c.update(|state| state.ejected(&gone)));
}

/// Every window shows which disks go, and their notes, as they are now.
fn show_ejects() {
    windows::post_all(|c| c.update(|_| Vec::new()));
}

impl Controller {
    /// Ejects the disk whose volumes are mounted at `roots`, which shows as `name`.
    pub(super) fn eject(&self, roots: Vec<VPath>, name: String) {
        let id = self.id;
        let Some(disk) = self.ejects.begin(&roots, &name) else {
            show_ejects();
            return;
        };
        let going = roots.clone();
        windows::post_all(move |c| c.let_go_of(&going));
        let ejects = self.ejects.clone();
        slint::Timer::single_shot(EJECT_SHOWS_AFTER, move || {
            ejects.takes_long(disk);
            show_ejects();
        });
        // After it, in the order they were posted; and whichever window is left then.
        windows::post_or_active(id, move |c| {
            if c.stays(disk, &roots, &name) {
                return;
            }
            c.eject_worker(disk, move || {
                let all = all_of(&roots);
                windows::post_or_active(id, move |c| c.eject_all(disk, roots.len(), all, name));
            });
        });
    }

    /// Goes on with all that goes with the disk `disk`, `name`, whose volumes are mounted at `roots`:
    /// the first `known` of them were asked for, and every window lets go of the others now.
    fn eject_all(&self, disk: u64, known: usize, roots: Vec<VPath>, name: String) {
        let id = self.id;
        let more = roots.get(known..).unwrap_or_default().to_vec();
        let state = self.state.borrow();
        let name = match state.as_ref() {
            Some(state) => state.eject_name(&name, &more),
            None => name,
        };
        drop(state);
        if !more.is_empty() {
            self.ejects.goes_with(disk, &more, &name);
            windows::post_all(move |c| c.let_go_of(&more));
        }
        windows::post_or_active(id, move |c| {
            if c.stays(disk, &roots, &name) {
                return;
            }
            let (desk, reads) = (c.counter.desk.clone(), all_reads());
            c.eject_worker(disk, move || {
                let counts_end = || end_counts(&desk, &reads, &roots);
                let (result, gone) = let_go(&roots, counts_end, eject);
                have_gone(id, gone);
                windows::post_or_active(id, move |c| {
                    c.eject_answered(disk, &name, result);
                    c.disks.find();
                });
            });
        });
    }

    /// Runs `work` for the disk `disk` on a worker. Without one the disk stays, and is free again.
    fn eject_worker(&self, disk: u64, work: impl FnOnce() + Send + 'static) {
        let worker = std::thread::Builder::new().name("rf-ui-eject".to_owned());
        if worker.spawn(work).is_err() {
            self.eject_ends(disk, Answer::Stays);
            self.notice(words::background_failed());
        }
    }

    /// The system has answered for the disk `disk`, `name`: this window says what came of it.
    pub(super) fn eject_answered(
        &self,
        disk: u64,
        name: &str,
        result: Result<Ejected, EjectError>,
    ) {
        let answer = match result {
            Ok(_) => Answer::Went,
            Err(EjectError::Unfinished) => Answer::Unsure,
            Err(_) => Answer::Stays,
        };
        self.eject_ends(disk, answer);
        self.update(|state| state.eject_said(name, result));
    }

    /// It was answered for the disk `disk`. What was being counted there was left for it: on one that may stay
    /// it is asked for again.
    fn eject_ends(&self, disk: u64, answer: Answer) {
        self.ejects.end(disk, answer);
        if answer != Answer::Went {
            Controller::sums_changed(|tab| tab.sums().ask_again());
        }
        show_ejects();
    }

    /// Whether the disk `disk`, `name`, whose volumes are at `roots`, is not to go after all, which is
    /// said then: a job may have begun there since it was asked for.
    fn stays(&self, disk: u64, roots: &[VPath], name: &str) -> bool {
        let state = self.state.borrow();
        let waits = state
            .as_ref()
            .and_then(|state| state.eject_waits(roots, name));
        drop(state);
        let Some(notice) = waits else {
            return false;
        };
        self.eject_ends(disk, Answer::Stays);
        self.apply(vec![notice]);
        true
    }

    /// The user closed the note of the disk `disk`, which goes from every window.
    pub(super) fn eject_note_closed(&self, disk: u64) {
        self.ejects.close_note(disk);
        show_ejects();
    }

    /// The notes of the disks in `window`. The same notes are left as they are: the pointer may be on
    /// the button of one.
    pub(super) fn show_eject_notes(&self, window: &MainWindow) {
        let notes = self.ejects.notes().into_iter().map(|(id, text)| EjectNote {
            id: i32::try_from(id).unwrap_or(0),
            text: text.into(),
        });
        let notes: Vec<EjectNote> = notes.collect();
        if !window.get_eject_notes().iter().eq(notes.iter().cloned()) {
            window.set_eject_notes(ModelRc::new(VecModel::from(notes)));
        }
    }

    /// Says that the job `effect` is not started, for the disk that it would work on is being ejected;
    /// `None` when it may start.
    pub(super) fn held_by_eject(&self, effect: &JobEffect) -> Option<Effect> {
        let next = |redone: bool| {
            let engine = self.jobs.engine();
            let mut records = if redone {
                engine.redo_history()
            } else {
                engine.undo_history()
            };
            records.pop()
        };
        let state = self.state.borrow();
        let held = !state.as_ref()?.may_run(effect, next);
        held.then(|| Effect::Notice(words::eject_under_way().to_owned()))
    }

    /// The viewers that show a file of the volumes at `roots` close, and nothing else of them is read.
    pub(super) fn let_go_of(&self, roots: &[VPath]) {
        for root in roots {
            // What is being read there stops soon: the eject sees to it that it has.
            self.counter.desk.leave(root);
        }
        self.close_what_shows(roots);
        self.update(|state| state.let_go_of(roots));
        self.schedule_reads();
    }

    /// The windows that show something of the volumes at `roots` close.
    pub(super) fn close_what_shows(&self, roots: &[VPath]) {
        let is_there = |path: &VPath| is_on(path, roots);
        if self.text_file().is_some_and(|path| is_there(&path)) {
            self.close_text();
        }
        if self.pdf_file().is_some_and(|path| is_there(&path)) {
            self.close_pdf();
        }
        if self.photo_file().is_some_and(|path| is_there(&path)) {
            self.close_photos();
        }
        let compared = self.compare.folders();
        if compared.is_some_and(|folders| folders.iter().any(is_there)) {
            self.close_compare();
        }
        if self.dups.folders().iter().any(is_there) {
            self.close_dups();
        }
        if self.usage.is_on(roots) {
            self.close_usage();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rf_jobs::{JobId, JobSpec, TransferMode, TransferOptions, TransferSpec};

    use super::super::testkit::Bench;
    use super::*;
    use crate::jobs::Started;
    use crate::keys::Mods;
    use crate::stickers::Label;
    use crate::stickers::disks::DiskSeen;
    use crate::words::JobWork;

    fn told(bench: &Bench) -> Vec<VPath> {
        let c = bench.controller();
        c.state.borrow().as_ref().expect("a state").ejecting()
    }

    /// The list of the drives may be older than the disk: a volume of it that nobody has asked for is
    /// let go of too, and keeps the disk while a job works there.
    #[test]
    fn all_that_goes_with_a_disk_is_let_go_of() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let folder = |name: &str| VPath::local(dir.path().join(name)).expect("a local path");
        // The volumes are not there: the worker finds nothing to take out, whatever disk the temporary
        // folder is on.
        for name in ["left", "right"] {
            std::fs::create_dir(dir.path().join(name)).expect("a folder");
        }
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        let bench = Bench::new(dir.path(), &left, &right, &[], (1280.0, 800.0));
        let c = bench.controller();
        let both = vec![folder("usb"), folder("store")];

        let disk = c.ejects.begin(&both[..1], "USB").expect("it goes");
        assert_eq!(told(&bench), both[..1]);
        c.eject_all(disk, 1, both.clone(), "USB".to_owned());
        assert_eq!(told(&bench), both);
        windows::run_posted();
        assert_eq!(told(&bench), both, "nobody has answered");
        c.eject_answered(disk, "USB", Err(EjectError::Stays));
        assert_eq!(told(&bench), []);

        let copy = TransferSpec::into_dir(
            TransferMode::Copy,
            &[folder("right").join("a.txt").expect("a name")],
            &both[1],
            TransferOptions::default(),
        );
        c.update(|state| {
            state.track(Started {
                id: JobId(1),
                spec: Some(Arc::new(JobSpec::Transfer(copy.expect("a transfer")))),
                work: JobWork::Copy,
                origin: None,
                via_history: false,
            });
            Vec::new()
        });
        let disk = c.ejects.begin(&both[..1], "USB").expect("it goes");
        c.eject_all(disk, 1, both, "USB".to_owned());
        windows::run_posted();
        assert_eq!(told(&bench), [], "the disk stays, and is free again");
        bench.finish();
    }

    /// The drives are looked at by itself now: an open folder would keep the disk.
    #[test]
    fn no_look_asks_a_disk_that_is_being_ejected() {
        // Any disk of this computer that can be read, which a drive without a disk cannot: nothing is
        // ejected here.
        let all = Look::begin(|| {});
        assert!(all.wait(Duration::from_secs(60)));
        let root = all.found().roots[0].root.path.clone();
        let silent = |look: &Look| look.found().silent.iter().any(|one| one.path == root);
        let counted = std::cell::Cell::new(false);
        let (look, gone) = let_go(
            std::slice::from_ref(&root),
            || counted.set(true),
            |roots| {
                assert_eq!(roots, std::slice::from_ref(&root));
                assert!(counted.get(), "nothing is counted there any more");
                let look = Look::begin(|| {});
                // It waits for the others only.
                assert!(look.wait(Duration::from_secs(60)));
                look
            },
        );
        assert!(silent(&look));
        assert_eq!(gone, []);
        // Whether it goes or stays, it is asked again from then on.
        let after = Look::begin(|| {});
        assert!(after.wait(Duration::from_secs(60)) && !silent(&after));
    }

    /// Another stick may be put in its place before anyone asks.
    #[test]
    fn nothing_shows_the_labels_of_a_disk_that_went() {
        use crate::stickers::tests::{at, give, items, label_at};

        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let c = bench.controller();
        c.stickers.change(|all| {
            for (id, root) in [("one", "usb"), ("two", "card")] {
                all.disk_seen(&DiskSeen::new(Some(id.to_owned()), at(root), true));
                all.change(&items(root, &["a.txt"]), &give(Label::Red));
            }
        });
        let shows = || ["usb/a.txt", "card/a.txt"].map(|path| label_at(&c.stickers.all(), path));
        assert_eq!(shows(), [Some(Label::Red); 2]);
        have_gone(c.id(), vec![at("usb")]);
        windows::run_posted();
        assert_eq!(shows(), [None, Some(Label::Red)]);
        bench.finish();
    }

    /// What is counted on a disk would keep it from going.
    #[test]
    fn nothing_is_counted_on_a_disk_that_goes() {
        use std::sync::mpsc;

        use crate::counting::desk::{Counted, Why};

        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let c = bench.controller();
        let usb = VPath::local(dir.path().join("usb")).expect("a local path");
        let folder = usb.join("a").expect("a name");
        // A job works, so that it does not begin.
        c.counter.desk.rest(true);
        let (tell, told) = mpsc::channel();
        let tell = std::sync::Mutex::new(tell);
        let _turn = c
            .counter
            .desk
            .ask(vec![folder.clone()], Why::Shown, move |one| {
                let _ = tell.lock().expect("one teller").send(one);
            });
        c.eject(vec![usb], "usb".to_owned());
        windows::run_posted();
        let wait = Duration::from_secs(20);
        assert_eq!(told.recv_timeout(wait), Ok(Counted::NotCounted(folder)));
        assert_eq!(told.recv_timeout(wait), Ok(Counted::Ended));
        bench.finish();
    }

    /// Whether the window of the bench shows the text `text`.
    fn shows(bench: &Bench, text: &str) -> bool {
        slint::platform::update_timers_and_animations();
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&bench.window, text)
            .next()
            .is_some()
    }

    /// A user who does not see that a disk is still going may unplug it: neither the note of another
    /// disk nor a notice takes that away.
    #[test]
    fn every_disk_that_goes_says_so_until_it_is_answered() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let c = bench.controller();
        let disk = |name: &str| VPath::local(dir.path().join(name)).expect("a local path");
        for name in ["usb", "card"] {
            c.eject(vec![disk(name)], name.to_owned());
        }
        windows::run_posted();
        i_slint_backend_testing::mock_elapsed_time(EJECT_SHOWS_AFTER);
        windows::run_posted();
        assert!(shows(&bench, &words::eject_going("card")));
        assert!(shows(&bench, &words::eject_going("usb")));
        c.notice("다른 알림");
        assert!(shows(&bench, "다른 알림"));
        assert!(shows(&bench, &words::eject_going("usb")));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(9));
        assert!(!shows(&bench, "다른 알림"));
        assert!(shows(&bench, &words::eject_going("usb")));

        // The answer for the one says nothing of the other: what a worker posts is lost here, so that
        // it is given by hand.
        c.eject_answered(2, "card", Ok(Ejected::Free));
        windows::run_posted();
        assert!(!shows(&bench, &words::eject_going("card")));
        assert!(shows(&bench, &words::eject_done("card", Ejected::Free)));
        assert!(shows(&bench, &words::eject_going("usb")));
        assert_eq!(told(&bench), [disk("usb")]);
        // It is asked for again, and answered once.
        c.eject(vec![disk("usb")], "usb".to_owned());
        windows::run_posted();
        c.eject_answered(1, "usb", Err(EjectError::Unfinished));
        windows::run_posted();
        assert_eq!(told(&bench), []);
        assert!(!shows(&bench, &words::eject_going("usb")));
        c.notice("다른 알림");
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(9));
        assert!(shows(&bench, &words::eject_unfinished("usb")));
        bench.window.invoke_eject_note_closed(1);
        windows::run_posted();
        assert!(!shows(&bench, &words::eject_unfinished("usb")));
        bench.finish();
    }

    /// Once the disk has gone after all, nothing says that it must stay; and who has only the keys
    /// closes the note with Esc.
    #[test]
    fn the_note_that_would_stay_goes_with_the_disk_and_by_esc() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let c = bench.controller();
        let usb = VPath::local(dir.path().join("usb")).expect("a local path");
        let answered = |disk: u64, result: Result<Ejected, EjectError>| {
            c.eject(vec![usb.clone()], "usb".to_owned());
            windows::run_posted();
            c.eject_answered(disk, "usb", result);
            windows::run_posted();
        };
        let warning = words::eject_unfinished("usb");
        answered(1, Err(EjectError::Unfinished));
        assert!(shows(&bench, &warning));
        answered(2, Err(EjectError::Stays));
        assert!(shows(&bench, &warning), "nobody knows more than before");
        answered(3, Ok(Ejected::Free));
        assert!(shows(&bench, &words::eject_done("usb", Ejected::Free)));
        assert!(!shows(&bench, &warning));

        answered(4, Err(EjectError::Unfinished));
        assert!(shows(&bench, &warning));
        let escape = char::from(slint::platform::Key::Escape).to_string();
        assert!(c.key(&escape, Mods::NONE, false));
        windows::run_posted();
        assert!(!shows(&bench, &warning));
        bench.finish();
    }
}
