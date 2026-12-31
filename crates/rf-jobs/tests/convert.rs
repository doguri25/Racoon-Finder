//! Making files of another kind (CONV), with one who only pretends to: what is made goes beside its
//! source under a free name, nothing is ever replaced, and nothing that is not finished stays.

mod common;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use rf_core::ErrorKind;
use rf_jobs::testkit::{
    Fault, FaultyProvider, ResolverCall, ScriptedResolver, temp_files, wait_finished, wait_for,
};
use rf_jobs::{
    Control, ConvertSpec, CopiedBy, DefaultLanes, DeleteMethod, DeleteSpec, EngineConfig,
    ErrorPolicy, ExecEnv, ExecEvent, FailureReason, IncompleteJob, JobEngine, JobEvent, JobId,
    JobKind, JobReport, JobSpec, JobState, LaneId, LanePolicy, NonInteractive, Outcome, Resolver,
    UndoRecord, execute, retry_spec,
};
use rf_vfs::convert::{Converter, Made, NotMade, Order, Progress, Results, What};
use rf_vfs::{CancelToken, Lock, Password, Vfs};

const WAIT: Duration = Duration::from_secs(20);

/// What is done at the end of the call of this number, from 0, to what came of it.
#[derive(Default)]
struct Then(Option<Box<Does>>);
type Does = dyn Fn(usize, &mut Results) + Send + Sync;

impl Then {
    fn new(does: impl Fn(usize, &mut Results) + Send + Sync + 'static) -> Then {
        Then(Some(Box::new(does)))
    }
}

impl fmt::Debug for Then {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Then")
    }
}

/// Writes for each source a file with `made of` before its content, called `<stem>.out`. Its names say
/// what else it does: `broken`, `locked` (opens with `right`, or with what comes after `locked-by-`),
/// `pages` (a folder), `none`, `outside`, `within` (it is made in a folder of its own), `linked` (as that,
/// and the folder is a link), `slow`.
#[derive(Debug, Default)]
struct Pretend {
    /// The names of the sources of each call.
    calls: Mutex<Vec<Vec<String>>>,
    /// Cancelled at the end of this call, from 0.
    cancel_at: Option<(usize, Control)>,
    panics: bool,
    then: Then,
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

impl Pretend {
    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }

    fn one(
        source: &Path,
        at: usize,
        into: &Path,
        passwords: &[Password],
    ) -> Result<Vec<Made>, NotMade> {
        let name = file_name(source);
        let mut place = into.join(format!("{at}.rfpart-of-it"));
        if name.contains("within") {
            place = into.join(at.to_string());
            std::fs::create_dir(&place).unwrap();
            place.push(&name);
        }
        #[cfg(unix)]
        if name.contains("linked") {
            place = into.join("link");
            std::os::unix::fs::symlink(source.parent().unwrap(), &place).unwrap();
            place.push("made.txt");
        }
        let mut called = PathBuf::from(&name).with_extension("out").into_os_string();
        if name.contains("broken") {
            std::fs::write(place, "half").unwrap();
            return Err(NotMade::Broken);
        }
        let wanted = name
            .split_once("locked-by-")
            .map_or("right", |(_, by)| by.trim_end_matches(".in"));
        if name.contains("locked") && passwords.iter().all(|own| own.text() != wanted) {
            return Err(NotMade::Password);
        }
        if name.contains("none") {
            return Ok(Vec::new());
        }
        if name.contains("outside") {
            return Ok(vec![Made::new("../kept.txt".into(), called)]);
        }
        if name.contains("pages") {
            called = PathBuf::from(&name).with_extension("").into_os_string();
            std::fs::create_dir(&place).unwrap();
            std::fs::write(place.join("1.out"), "one").unwrap();
            std::fs::write(place.join("2.out"), "two").unwrap();
        } else {
            let content = std::fs::read_to_string(source).unwrap();
            std::fs::write(&place, format!("made of {content}")).unwrap();
        }
        Ok(vec![Made {
            path: place,
            name: called,
            source: at,
            is_partial: name.contains("partly"),
        }])
    }
}

impl Converter for Pretend {
    fn convert(
        &self,
        order: &Order<'_>,
        into: &Path,
        tell: &mut dyn FnMut(Progress),
        cancel: &CancelToken,
    ) -> Results {
        let sources = order.sources;
        assert_eq!(
            std::fs::read_dir(into).unwrap().count(),
            0,
            "an empty folder"
        );
        let names = sources.iter().map(|path| file_name(path)).collect();
        let number = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(names);
            calls.len() - 1
        };
        let mut results = Vec::new();
        for (at, source) in sources.iter().enumerate() {
            if cancel.is_cancelled() {
                results.push(Err(NotMade::Cancelled));
                continue;
            }
            if file_name(source).contains("slow") {
                // Longer than two events of the progress are apart.
                std::thread::sleep(Duration::from_millis(150));
            }
            #[allow(clippy::cast_precision_loss, reason = "a few sources")]
            let done = at as f32 / sources.len() as f32;
            tell(Progress { source: at, done });
            results.push(Self::one(source, at, into, order.passwords));
        }
        if order.together && results.iter().all(Result::is_ok) {
            let first = results.remove(0).unwrap();
            results = vec![Ok(Vec::new()); sources.len()];
            results[0] = Ok(first);
        }
        assert!(!self.panics, "the one who makes them has a mistake");
        if let Some((at, control)) = &self.cancel_at
            && *at == number
        {
            control.cancel();
        }
        if let Some(then) = &self.then.0 {
            then(number, &mut results);
        }
        results
    }
}

fn job(sources: &[PathBuf]) -> ConvertSpec {
    ConvertSpec {
        sources: sources.iter().map(v).collect(),
        what: What::Text,
        together: false,
        tail: String::new(),
        lock: Lock::None,
        errors: ErrorPolicy::Continue,
    }
}

fn merging(sources: &[PathBuf]) -> ConvertSpec {
    ConvertSpec {
        what: What::Merged,
        together: true,
        ..job(sources)
    }
}

fn make(spec: ConvertSpec, by: &Pretend, resolver: &dyn Resolver) -> JobReport {
    let vfs = Vfs::with_local();
    let env = ExecEnv::new(&vfs, resolver).converter(Some(by));
    execute(JobId::generate(), &JobSpec::Convert(spec), &env)
}

/// An engine with a journal, whose files `by` makes.
fn start(f: &Fx, vfs: Vfs, by: Pretend) -> (JobEngine, Receiver<JobEvent>) {
    let config = EngineConfig::new(vfs, Arc::new(NonInteractive))
        .with_journal(f.root.join("journal"))
        .with_converter(Arc::new(by));
    JobEngine::start(config)
}

/// The one job that the engine of `events` found cut off.
fn recovered(events: &Receiver<JobEvent>) -> IncompleteJob {
    let found = wait_for(events, WAIT, |event| {
        matches!(event, JobEvent::Recovered { .. })
    });
    let JobEvent::Recovered { mut jobs, .. } = found else {
        unreachable!()
    };
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    jobs.remove(0)
}

/// The folder of the sources, which can be pulled out like a stick.
fn on_a_stick(f: &Fx, more: Option<Fault>) -> Arc<FaultyProvider> {
    let stick = Fault::Drive {
        under: v(&f.src),
        after: None,
    };
    FaultyProvider::local([stick].into_iter().chain(more).collect())
}

/// Runs `spec` on `disk`, which is put back as soon as the job says that it is gone.
fn make_on(disk: &Arc<FaultyProvider>, spec: ConvertSpec, by: &Pretend) -> JobReport {
    let on_event = |event: ExecEvent| {
        if matches!(event, ExecEvent::Away(Some(_))) {
            disk.plug_in();
        }
    };
    let vfs = disk.vfs();
    let env = ExecEnv::new(&vfs, &NonInteractive)
        .converter(Some(by))
        .on_event(&on_event);
    execute(JobId::generate(), &JobSpec::Convert(spec), &env)
}

fn until(done: impl Fn() -> bool) {
    let since = Instant::now();
    while !done() {
        assert!(since.elapsed() < WAIT, "it takes too long");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn files(folder: &Path, names: &[&str]) -> Vec<PathBuf> {
    let write = |name: &&str| {
        let path = folder.join(name);
        std::fs::write(&path, name.as_bytes()).unwrap();
        path
    };
    names.iter().map(write).collect()
}

fn listed(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn numbered(stem: &str, n: u32, end: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("{stem} {n}{end}")
    } else {
        format!("{stem} ({n}){end}")
    }
}

/// The names of the items the job says it made, in their order.
fn made(report: &JobReport) -> Vec<String> {
    let Some(UndoRecord::Copied {
        created,
        overwritten: 0,
        at: Some(_),
        by: CopiedBy::Convert,
    }) = &report.undo
    else {
        panic!("{:?}", report.undo);
    };
    let paths: Vec<_> = created.iter().map(|item| item.path.clone()).collect();
    assert_eq!(paths, report.outputs);
    let name = |path: &rf_core::VPath| path.file_name().unwrap().to_str().unwrap().to_owned();
    paths.iter().map(name).collect()
}

fn reasons(report: &JobReport) -> Vec<(String, Option<FailureReason>)> {
    let of = |failure: &rf_jobs::ItemFailure| {
        let source = failure.source.as_ref().unwrap();
        let name = source.file_name().unwrap().to_str().unwrap().to_owned();
        (name, failure.reason.clone())
    };
    report.failures.iter().map(of).collect()
}

#[test]
fn what_is_made_goes_beside_its_source_which_stays() {
    let f = fx();
    let mut sources = files(&f.src, &["a.in", "b.in"]);
    sources.extend(files(&f.dst, &["c.in"]));
    let by = Pretend::default();
    let report = make(job(&sources), &by, &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed);
    assert_eq!(report.done, report.planned);
    assert_eq!((report.done.files, report.done.bytes), (3, 12));
    assert_eq!(made(&report), ["a.out", "b.out", "c.out"]);
    assert_eq!(listed(&f.src), ["a.in", "a.out", "b.in", "b.out"]);
    assert_eq!(listed(&f.dst), ["c.in", "c.out"]);
    assert_eq!(read(f.src.join("a.out")), "made of a.in");
    assert_eq!(read(f.src.join("a.in")), "a.in");
    // Each folder has its own part.
    assert_eq!(by.calls(), [vec!["a.in", "b.in"], vec!["c.in"]]);
}

#[test]
fn a_taken_name_is_numbered_and_nothing_is_replaced() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "a.txt", "pages.in"]);
    std::fs::write(f.src.join("a.out"), "mine").unwrap();
    std::fs::create_dir(f.src.join("pages")).unwrap();
    let report = make(job(&sources), &Pretend::default(), &NonInteractive);
    let (second, third) = (numbered("a", 2, ".out"), numbered("a", 3, ".out"));
    let pages = numbered("pages", 2, "");
    assert_eq!(made(&report), [&second, &third, &pages].map(String::clone));
    assert_eq!(read(f.src.join("a.out")), "mine");
    assert_eq!(read(f.src.join(second)), "made of a.in");
    assert_eq!(read(f.src.join(third)), "made of a.txt");
    assert_eq!(listed(&f.src.join("pages")), Vec::<String>::new());
    assert_eq!(listed(&f.src.join(pages)), ["1.out", "2.out"]);
}

#[test]
fn one_that_is_broken_is_told_and_the_others_are_made() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "broken.in", "c.in"]);
    let missing = f.src.join("missing.in");
    let mut all = sources.clone();
    all.push(missing.clone());
    all.push(f.dst.clone());
    let spec = job(&all);
    let report = make(spec.clone(), &Pretend::default(), &NonInteractive);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(made(&report), ["a.out", "c.out"]);
    assert_eq!(report.done.files, 2);
    let broken = Some(FailureReason::NotConverted(NotMade::Broken));
    assert_eq!(
        reasons(&report),
        [
            ("missing.in".to_owned(), None),
            ("dst".to_owned(), Some(FailureReason::NotARegularFile)),
            ("broken.in".to_owned(), broken),
        ]
    );
    assert_eq!(temp_files(&f.root), Vec::<String>::new());
    // The one that is broken stays so.
    let again = retry_spec(&JobSpec::Convert(spec), &report.failures[..]);
    let Some(JobSpec::Convert(again)) = again else {
        panic!("{again:?}");
    };
    assert_eq!(again.sources, [v(missing), v(&f.dst)]);
    let only = retry_spec(&JobSpec::Convert(again), &report.failures[2..]);
    assert_eq!(only, None);
}

/// It is there and may be all that somebody wants, so it is no failure; but they are to know.
#[test]
fn one_that_is_not_whole_is_made_and_told() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "partly.in"]);
    let report = make(job(&sources), &Pretend::default(), &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed);
    assert_eq!(made(&report), ["a.out", "partly.out"]);
    assert_eq!(report.failures, Vec::new());
    let [warning] = &report.warnings[..] else {
        panic!("{:?}", report.warnings);
    };
    assert_eq!(warning.reason, Some(FailureReason::PartlyConverted));
    assert_eq!(warning.source, Some(v(&sources[1])));
    assert_eq!(warning.target, Some(v(f.src.join("partly.out"))));
}

#[test]
fn of_all_of_them_one_file_is_made_or_none() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "b.in"]);
    let mut all = files(&f.dst, &["first.in"]);
    all.extend(sources);
    let report = make(merging(&all), &Pretend::default(), &NonInteractive);
    assert_eq!(made(&report), ["first.out"]);
    assert_eq!((report.done.files, report.done.bytes), (3, 16));
    assert_eq!(listed(&f.dst), ["first.in", "first.out"]);

    all.extend(files(&f.src, &["broken.in"]));
    let spec = merging(&all);
    let report = make(spec.clone(), &Pretend::default(), &NonInteractive);
    assert_eq!((report.done.files, &report.undo), (0, &None));
    let broken = Some(FailureReason::NotConverted(NotMade::Broken));
    assert_eq!(reasons(&report), [("broken.in".to_owned(), broken)]);
    assert_eq!(listed(&f.dst), ["first.in", "first.out"]);
    assert_eq!(temp_files(&f.root), Vec::<String>::new());

    // One that is not there is not left out of it in silence.
    std::fs::remove_file(&all[1]).unwrap();
    let by = Pretend::default();
    let report = make(merging(&all[..3]), &by, &NonInteractive);
    assert_eq!((by.calls().len(), report.failures.len()), (0, 1));
    let again = retry_spec(&JobSpec::Convert(merging(&all[..3])), &report.failures);
    assert_eq!(again, Some(JobSpec::Convert(merging(&all[..3]))));
}

#[test]
fn small_sources_share_a_turn_and_a_large_one_has_its_own() {
    let f = fx();
    let names: Vec<_> = (10..50).map(|n| format!("{n}.in")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut sources = files(&f.src, &names);
    let large = f.src.join("large.in");
    let file = std::fs::File::create(&large).unwrap();
    file.set_len(65 << 20).unwrap();
    sources.insert(5, large);
    // Its content is not looked at.
    std::fs::rename(&sources[5], f.src.join("none.in")).unwrap();
    sources[5] = f.src.join("none.in");
    let by = Pretend::default();
    let report = make(job(&sources), &by, &NonInteractive);
    assert_eq!(
        (report.outcome, report.done.files),
        (Outcome::Completed, 41)
    );
    let turns: Vec<_> = by.calls().iter().map(Vec::len).collect();
    assert_eq!(turns, [5, 1, 16, 16, 3]);
}

#[test]
fn a_locked_source_is_asked_about_and_the_next_may_have_the_same_password() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "locked-1.in", "locked-2.in"]);
    let asked = ScriptedResolver::new()
        .on_password(Some("wrong"))
        .on_password(Some("right"));
    let by = Pretend::default();
    let report = make(job(&sources), &by, &asked);
    assert_eq!(made(&report), ["a.out", "locked-1.out", "locked-2.out"]);
    assert_eq!(report.done, report.planned);
    let asks: Vec<_> = asked
        .calls()
        .into_iter()
        .map(|call| match call {
            ResolverCall::Password(ask) => (ask.archive, ask.wrong),
            other => panic!("{other:?}"),
        })
        .collect();
    let locked = v(&sources[1]);
    assert_eq!(asks, [(locked.clone(), false), (locked, true)]);
    assert_eq!(temp_files(&f.root), Vec::<String>::new());
}

#[test]
fn a_password_nobody_knows_is_told_once_and_the_job_goes_on() {
    let f = fx();
    let sources = files(&f.src, &["locked.in", "z.in"]);
    let password = Some(FailureReason::NotConverted(NotMade::Password));
    // Whoever is to be asked about failures is not asked about this one again.
    let asked = ScriptedResolver::new().on_password(None);
    let spec = ConvertSpec {
        errors: ErrorPolicy::Ask,
        ..job(&sources)
    };
    let report = make(spec, &Pretend::default(), &asked);
    assert_eq!(made(&report), ["z.out"]);
    let told = [("locked.in".to_owned(), password)];
    assert_eq!(reasons(&report), told);
    // With nobody to ask, it is the same; and what is to be locked is not opened first.
    let report = make(job(&sources), &Pretend::default(), &NonInteractive);
    assert_eq!(reasons(&report), told);
    let locking = ConvertSpec {
        what: What::Locked,
        lock: Lock::With {
            password: Password::new("new"),
            names: false,
        },
        ..job(&sources)
    };
    let report = make(locking, &Pretend::default(), &ScriptedResolver::new());
    assert_eq!(reasons(&report), told);
}

#[test]
fn a_cancel_keeps_what_has_its_place_and_nothing_else() {
    let f = fx();
    let names: Vec<_> = (10..40).map(|n| format!("{n}.in")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let sources = files(&f.src, &names);
    let control = Control::new();
    let by = Pretend {
        cancel_at: Some((1, control.clone())),
        ..Pretend::default()
    };
    let vfs = Vfs::with_local();
    let env = ExecEnv::new(&vfs, &NonInteractive)
        .converter(Some(&by))
        .control(control);
    let report = execute(JobId::generate(), &JobSpec::Convert(job(&sources)), &env);
    assert_eq!(report.outcome, Outcome::Cancelled);
    assert_eq!(made(&report).len(), 16);
    assert_eq!(listed(&f.src).len(), 46);
    assert_eq!(temp_files(&f.root), Vec::<String>::new());
}

/// Each source may have a folder of its own among what is made: two of one name do not meet there.
#[test]
fn what_is_made_in_a_folder_of_its_own_is_found_there() {
    let f = fx();
    let mut sources = files(&f.src, &["within.in", "within.txt", "pages within.in"]);
    let together = make(merging(&sources[..1]), &Pretend::default(), &NonInteractive);
    assert_eq!(made(&together), ["within.out"]);
    sources.remove(0);
    let report = make(job(&sources), &Pretend::default(), &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let second = numbered("within", 2, ".out");
    assert_eq!(made(&report), [second.as_str(), "pages within"]);
    assert_eq!(read(f.src.join(second)), "made of within.txt");
    assert_eq!(listed(&f.src.join("pages within")), ["1.out", "2.out"]);
    assert_eq!(temp_files(&f.root), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn nothing_is_taken_through_a_link_in_the_folder_of_the_job() {
    let f = fx();
    let sources = files(&f.src, &["linked.in"]);
    let report = make(job(&sources), &Pretend::default(), &NonInteractive);
    assert_eq!((report.failures.len(), report.outputs.len()), (1, 0));
    // It was made through the link, and stays: only the link went with the folder of the job.
    assert_eq!(listed(&f.src), ["linked.in", "made.txt"]);
    assert_eq!(read(f.src.join("linked.in")), "linked.in");
}

#[test]
fn nothing_stays_of_one_who_panics_or_points_elsewhere() {
    let f = fx();
    let sources = files(&f.src, &["a.in"]);
    let by = Pretend {
        panics: true,
        ..Pretend::default()
    };
    let report = make(job(&sources), &by, &NonInteractive);
    assert_eq!(report.outcome, Outcome::Aborted);
    assert_eq!(listed(&f.src), ["a.in"]);

    std::fs::write(f.src.join("kept.txt"), "mine").unwrap();
    let sources = files(&f.src, &["outside.in"]);
    let report = make(job(&sources), &Pretend::default(), &NonInteractive);
    assert_eq!(report.failures[0].kind, ErrorKind::Unsupported);
    assert_eq!(listed(&f.src), ["a.in", "kept.txt", "outside.in"]);
}

#[test]
fn a_folder_that_takes_nothing_fails_all_of_its_sources() {
    let f = fx();
    let mut sources = files(&f.src, &["a.in", "b.in"]);
    sources.extend(files(&f.dst, &["c.in"]));
    let disk = FaultyProvider::local(vec![Fault::FailCreateDir { call: 0 }]);
    let by = Pretend::default();
    let vfs = disk.vfs();
    let env = ExecEnv::new(&vfs, &NonInteractive).converter(Some(&by));
    let report = execute(JobId::generate(), &JobSpec::Convert(job(&sources)), &env);
    let told: Vec<_> = report
        .failures
        .iter()
        .map(|failure| (failure.source.clone(), failure.target.clone()))
        .collect();
    let folder = Some(v(&f.src));
    assert_eq!(
        told,
        [
            (Some(v(&sources[0])), folder.clone()),
            (Some(v(&sources[1])), folder),
        ]
    );
    assert_eq!(made(&report), ["c.out"]);
}

/// The words of the app's language come after the name of the source, and the ending stays that of what was
/// made.
#[test]
fn what_is_made_is_called_after_its_source_with_the_words_of_the_job() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "b.v2.in"]);
    std::fs::write(f.src.join("a_locked.out"), "mine").unwrap();
    let spec = ConvertSpec {
        tail: "_locked".to_owned(),
        ..job(&sources)
    };
    let report = make(spec, &Pretend::default(), &NonInteractive);
    let numbered = if cfg!(target_os = "macos") {
        "a_locked 2.out"
    } else {
        "a_locked (2).out"
    };
    assert_eq!(made(&report), [numbered, "b.v2_locked.out"]);
    let spec = ConvertSpec {
        tail: " and 1 more".to_owned(),
        ..merging(&sources)
    };
    let report = make(spec, &Pretend::default(), &NonInteractive);
    assert_eq!(made(&report), ["a and 1 more.out"]);
}

#[test]
fn a_name_that_is_not_given_is_tried_again_from_the_start() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "b.in"]);
    let disk = FaultyProvider::local(vec![Fault::FailRename { call: 0 }]);
    let by = Pretend::default();
    let vfs = disk.vfs();
    let asked = ScriptedResolver::new().on_error(rf_jobs::ErrorAnswer {
        action: rf_jobs::ErrorAction::Retry,
        apply_to_all: false,
    });
    let env = ExecEnv::new(&vfs, &asked).converter(Some(&by));
    let spec = ConvertSpec {
        errors: ErrorPolicy::Ask,
        ..job(&sources)
    };
    let report = execute(JobId::generate(), &JobSpec::Convert(spec), &env);
    assert_eq!(report.outcome, Outcome::Completed);
    assert_eq!(made(&report), ["a.out", "b.out"]);
    // What was made is not made again.
    assert_eq!(by.calls().len(), 1);
}

#[test]
fn the_progress_is_told_in_the_bytes_of_the_sources() {
    let f = fx();
    let sources = files(&f.src, &["aaaa.in", "bbbb.in"]);
    let told = Mutex::new(Vec::new());
    let on_event = |event: ExecEvent| {
        if let ExecEvent::Progress(progress) = event {
            told.lock().unwrap().push(progress.done.bytes);
        }
    };
    let (vfs, by) = (Vfs::with_local(), Pretend::default());
    let env = ExecEnv::new(&vfs, &NonInteractive)
        .converter(Some(&by))
        .on_event(&on_event);
    execute(JobId::generate(), &JobSpec::Convert(job(&sources)), &env);
    let told = told.into_inner().unwrap();
    assert!(told.is_sorted(), "{told:?}");
    assert_eq!(told.last(), Some(&14));
}

#[test]
fn it_is_a_job_of_a_lane_of_its_own_that_the_journal_keeps_no_password_of() {
    let f = fx();
    let sources = files(&f.src, &["a.in"]);
    let spec = JobSpec::Convert(ConvertSpec {
        what: What::Locked,
        lock: Lock::With {
            password: Password::new("secret"),
            names: false,
        },
        ..job(&sources)
    });
    assert_eq!(spec.kind(), JobKind::Convert);
    assert_eq!(DefaultLanes.lane(&spec), LaneId::CONVERTING);
    assert!(spec.journaled() && spec.undoable() && spec.can_run_again());
    assert!(spec.works_in(&v(&f.src)) && !spec.works_in(&v(&f.dst)));
    let written = serde_json::to_string(&spec).unwrap();
    assert!(!written.contains("secret") && !format!("{spec:?}").contains("secret"));
    let read: JobSpec = serde_json::from_str(&written).unwrap();
    assert!(!read.can_run_again());
}

#[test]
fn without_one_who_makes_them_it_fails() {
    let f = fx();
    let sources = files(&f.src, &["a.in"]);
    let report = run(&JobSpec::Convert(job(&sources)));
    assert_eq!(report.failures[0].kind, ErrorKind::Unsupported);
    assert_eq!(listed(&f.src), ["a.in"]);
}

#[test]
fn an_engine_makes_them_and_the_next_start_clears_the_folder_of_one_cut_off() {
    let f = fx();
    let sources = files(&f.src, &["a.in"]);
    let journal = f.root.join("journal");
    let (engine, events) = start(&f, Vfs::with_local(), Pretend::default());
    let id = engine.submit(JobSpec::Convert(job(&sources)));
    let report = wait_finished(&events, id, WAIT);
    assert_eq!(made(&report), ["a.out"]);
    assert!(engine.shutdown(WAIT));

    // The app ends just before a folder of pages is taken out of the folder of the job.
    let sources = files(&f.dst, &["pages.in"]);
    let disk = FaultyProvider::local(vec![Fault::CrashAtRenameNumber { call: 0 }]);
    let (crashed, _events) = start(&f, disk.vfs(), Pretend::default());
    crashed.submit(JobSpec::Convert(job(&sources)));
    assert!(disk.wait_crashed(WAIT));
    assert_eq!(listed(&f.dst).len(), 2);
    let (engine, _events, jobs, removed) = restart(&journal, WAIT);
    assert_eq!((jobs.len(), removed), (1, 1));
    assert_eq!(listed(&f.dst), ["pages.in"]);
    assert!(engine.shutdown(WAIT));
}

/// Files that are locked with a password each become one: each is asked about once, and no password that
/// was right is called wrong.
#[test]
fn files_with_passwords_of_their_own_become_one() {
    let f = fx();
    let sources = files(&f.src, &["1-locked-by-a.in", "2-locked-by-b.in"]);
    let asked = ScriptedResolver::new()
        .on_password(Some("a"))
        .on_password(Some("wrong"))
        .on_password(Some("b"));
    let by = Pretend::default();
    let report = make(merging(&sources), &by, &asked);
    assert_eq!(made(&report), ["1-locked-by-a.out"]);
    assert_eq!(report.done, report.planned);
    let asks = asked.calls().into_iter().map(|call| match call {
        ResolverCall::Password(ask) => (ask.archive, ask.wrong),
        other => panic!("{other:?}"),
    });
    let [a, b] = [v(&sources[0]), v(&sources[1])];
    assert_eq!(
        asks.collect::<Vec<_>>(),
        [(a, false), (b.clone(), false), (b, true)]
    );
    assert_eq!(by.calls().len(), 4);
}

/// The one that is wrong is told, and not the one before it that was.
#[test]
fn of_several_the_one_that_is_wrong_is_told() {
    let f = fx();
    let sources = files(&f.src, &["a-locked.in", "b-broken.in"]);
    let asked = ScriptedResolver::new().on_password(Some("right"));
    let report = make(merging(&sources), &Pretend::default(), &asked);
    let broken = Some(FailureReason::NotConverted(NotMade::Broken));
    assert_eq!(reasons(&report), [("b-broken.in".to_owned(), broken)]);
    assert_eq!(report.done.bytes, report.planned.bytes);
    assert_eq!(temp_files(&f.root), Vec::<String>::new());
}

/// What was made when the stick was pulled out may not be whole, and what failed for that does not fail
/// once it is back: all of it is made anew.
#[test]
fn what_was_made_before_its_drive_was_away_is_made_anew() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "b.in", "c.in"]);
    let disk = on_a_stick(&f, None);
    let pulled = Arc::clone(&disk);
    let by = Pretend {
        then: Then::new(move |call, results| {
            if call == 0 {
                pulled.unplug();
                for result in &mut results[1..] {
                    let error = std::io::Error::from_raw_os_error(2);
                    *result = Err(error.into());
                }
            }
        }),
        ..Pretend::default()
    };
    let report = make_on(&disk, job(&sources), &by);
    assert_eq!(report.failures, []);
    assert_eq!(made(&report), ["a.out", "b.out", "c.out"]);
    assert_eq!(report.done, report.planned);
    let all = ["a.in", "b.in", "c.in"].map(str::to_owned);
    let mut calls = vec![all.to_vec()];
    calls.extend(all.map(|name| vec![name]));
    assert_eq!(by.calls(), calls);
    assert_eq!(temp_files(&f.root), Vec::<String>::new());

    // Nobody saw that it was gone: the drive tells it.
    let pulled = Arc::clone(&disk);
    let by = Pretend {
        then: Then::new(move |call, _| {
            if call == 0 {
                pulled.unplug();
                pulled.plug_in();
            }
        }),
        ..Pretend::default()
    };
    let report = make_on(&disk, job(&sources[..1]), &by);
    assert_eq!(made(&report), [numbered("a", 2, ".out")]);
    assert_eq!(by.calls().len(), 2);
}

/// Nobody saw that the stick was out for a moment, and what was made on it is gone: that is no failure of
/// a file, whatever is said of it.
#[test]
fn what_a_stick_lost_while_nobody_looked_is_made_anew() {
    for says_so in [true, false] {
        let f = fx();
        let sources = files(&f.src, &["a.in", "b.in"]);
        let disk = on_a_stick(&f, None);
        let pulled = Arc::clone(&disk);
        let by = Pretend {
            then: Then::new(move |call, results| {
                if call > 0 {
                    return;
                }
                pulled.unplug();
                pulled.plug_in();
                for result in results {
                    if says_so {
                        *result = Err(std::io::Error::from_raw_os_error(2).into());
                    } else {
                        std::fs::remove_file(&result.as_ref().unwrap()[0].path).unwrap();
                    }
                }
            }),
            ..Pretend::default()
        };
        let report = make_on(&disk, job(&sources), &by);
        assert_eq!(report.failures, []);
        assert_eq!(made(&report), ["a.out", "b.out"]);
        assert_eq!(report.done, report.planned);
        assert_eq!(temp_files(&f.root), Vec::<String>::new());
    }
}

/// A file that has its name is not made twice, whatever the drive said as it got it.
#[test]
fn what_has_its_name_is_not_made_again() {
    let calls = |names: &[&[&str]]| {
        let owned = |names: &&[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        names.iter().map(owned).collect::<Vec<Vec<_>>>()
    };
    for (fault, made_in) in [
        // It goes as it is told to keep the name.
        (
            Fault::DriveGoesAtSyncDir,
            calls(&[&["a.in", "b.in"], &["b.in"]]),
        ),
        (
            Fault::RenameSaysItFailed { call: 0 },
            calls(&[&["a.in", "b.in"]]),
        ),
        // A folder that nobody may open for it.
        (Fault::FailSyncDir, calls(&[&["a.in", "b.in"]])),
    ] {
        let f = fx();
        let sources = files(&f.src, &["a.in", "b.in"]);
        let told = format!("{fault:?}");
        let disk = on_a_stick(&f, Some(fault));
        let by = Pretend::default();
        let report = make_on(&disk, job(&sources), &by);
        assert_eq!(report.failures, [], "{told}");
        assert_eq!(made(&report), ["a.out", "b.out"], "{told}");
        assert_eq!(report.done, report.planned, "{told}");
        assert_eq!(by.calls(), made_in, "{told}");
        assert_eq!(listed(&f.src), ["a.in", "a.out", "b.in", "b.out"]);
    }
}

/// A folder of pages has the drive flushed once, and one that is taken away meanwhile is made again when
/// it is tried again.
#[test]
fn what_is_gone_from_its_folder_is_made_again() {
    let f = fx();
    let sources = files(&f.src, &["pages.in"]);
    let disk = FaultyProvider::local(vec![Fault::DriveHasCache]);
    let room = f.src.clone();
    let by = Pretend {
        then: Then::new(move |call, results| {
            if let (0, Ok(made)) = (call, &results[0]) {
                assert_eq!(temp_files(&room).len(), 1);
                std::fs::remove_dir_all(&made[0].path).unwrap();
            }
        }),
        ..Pretend::default()
    };
    let asked = ScriptedResolver::new().on_error(rf_jobs::ErrorAnswer {
        action: rf_jobs::ErrorAction::Retry,
        apply_to_all: false,
    });
    let vfs = disk.vfs();
    let env = ExecEnv::new(&vfs, &asked).converter(Some(&by));
    let spec = ConvertSpec {
        errors: ErrorPolicy::Ask,
        ..job(&sources)
    };
    let report = execute(JobId::generate(), &JobSpec::Convert(spec), &env);
    assert_eq!(
        (made(&report), by.calls().len()),
        (vec!["pages".to_owned()], 2)
    );
    assert_eq!(disk.flushes(), 1);
}

/// Run again after a crash, it makes what is left and not what has its place.
#[test]
fn a_job_that_was_cut_off_makes_the_rest() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "b.in", "c.in"]);
    let disk = FaultyProvider::local(vec![Fault::CrashAtRenameNumber { call: 1 }]);
    let (crashed, _events) = start(&f, disk.vfs(), Pretend::default());
    crashed.submit(JobSpec::Convert(job(&sources)));
    assert!(disk.wait_crashed(WAIT));
    let journal = f.root.join("journal").join("jobs.journal");
    until(|| read(&journal).contains("\"Named\""));

    let (engine, events) = start(&f, Vfs::with_local(), Pretend::default());
    let old = recovered(&events);
    let again = engine.resubmit_recovered(old.id).unwrap();
    let report = wait_finished(&events, again, WAIT);
    assert_eq!(made(&report), ["b.out", "c.out"]);
    assert_eq!(listed(&f.src).len(), 6);
    assert!(engine.shutdown(WAIT));
}

/// A job that was cut off when all it was to make had its place is not to run again: it would make that a
/// second time.
#[test]
fn a_job_that_was_cut_off_at_its_very_end_is_over() {
    for spec in [job, merging] {
        let f = fx();
        let sources = files(&f.src, &["a.in", "b.in"]);
        // Its folder is made, each file gets its place, and the folder goes.
        let call = if spec(&sources).together { 2 } else { 3 };
        let disk = FaultyProvider::local(vec![Fault::CrashAtChange { call }]);
        let (crashed, _events) = start(&f, disk.vfs(), Pretend::default());
        crashed.submit(JobSpec::Convert(spec(&sources)));
        assert!(disk.wait_crashed(WAIT));
        assert_eq!(temp_files(&f.root).len(), 1);
        let journal = f.root.join("journal").join("jobs.journal");
        let named = call - 1;
        until(|| read(&journal).matches("\"Named\"").count() == named);

        let (engine, events) = start(&f, Vfs::with_local(), Pretend::default());
        wait_for(
            &events,
            WAIT,
            |event| matches!(event, JobEvent::Recovered { jobs, .. } if jobs.is_empty()),
        );
        assert_eq!(engine.recovered(), []);
        assert_eq!(listed(&f.src).len(), 2 + named);
        assert!(engine.shutdown(WAIT));
    }
}

/// The folder of a job whose stick is not there goes once it is: whether the job was cut off and is not to
/// go on, or was cancelled while the stick was away, or something held a file of it.
#[test]
fn a_folder_that_could_not_be_cleared_goes_at_a_later_start() {
    let f = fx();
    let sources = files(&f.src, &["pages.in"]);
    let cleared = || {
        let (engine, _events) = start(&f, Vfs::with_local(), Pretend::default());
        until(|| listed(&f.src) == ["pages.in"]);
        assert!(engine.shutdown(WAIT));
        // Then the journal has nothing of it any more.
        let (engine, _events) = start(&f, Vfs::with_local(), Pretend::default());
        assert!(engine.shutdown(WAIT));
        assert_eq!(read(f.root.join("journal").join("jobs.journal")), "");
    };
    let disk = on_a_stick(&f, Some(Fault::CrashAtRenameNumber { call: 0 }));
    let (crashed, _events) = start(&f, disk.vfs(), Pretend::default());
    crashed.submit(JobSpec::Convert(job(&sources)));
    assert!(disk.wait_crashed(WAIT));
    let away = on_a_stick(&f, None);
    away.unplug();
    let (engine, events) = start(&f, away.vfs(), Pretend::default());
    let old = recovered(&events);
    assert_eq!(old.unswept, [v(&f.src)]);
    assert!(engine.dismiss_recovered(old.id));
    assert!(engine.shutdown(WAIT));
    assert_eq!(temp_files(&f.root).len(), 1);
    cleared();

    let pulled = on_a_stick(&f, None);
    let stick = Arc::clone(&pulled);
    let by = Pretend {
        then: Then::new(move |_, _| stick.unplug()),
        ..Pretend::default()
    };
    let (engine, events) = start(&f, pulled.vfs(), by);
    let id = engine.submit(JobSpec::Convert(job(&sources)));
    wait_for(&events, WAIT, |event| {
        matches!(
            event,
            JobEvent::State {
                state: JobState::Away,
                ..
            }
        )
    });
    assert!(engine.cancel(id));
    let report = wait_finished(&events, id, WAIT);
    let left = |report: &JobReport| {
        let reasons = report.warnings.iter().map(|warning| warning.reason.clone());
        reasons.collect::<Vec<_>>()
    };
    assert_eq!(left(&report), [Some(FailureReason::TempLeftBehind)]);
    assert!(engine.shutdown(WAIT));
    cleared();

    // The other page goes at once.
    let held = FaultyProvider::local(vec![
        Fault::FailRename { call: 0 },
        Fault::FailDelete {
            name: "1.out".into(),
        },
    ]);
    let (engine, events) = start(&f, held.vfs(), Pretend::default());
    let id = engine.submit(JobSpec::Convert(job(&sources)));
    let report = wait_finished(&events, id, WAIT);
    assert_eq!(left(&report), [Some(FailureReason::TempLeftBehind)]);
    assert!(engine.shutdown(WAIT));
    let room = report.warnings[0].target.as_ref().unwrap();
    let pages = room.as_local().unwrap().join("0.rfpart-of-it");
    assert_eq!(listed(&pages), ["1.out"]);
    cleared();
}

/// Photos that are deleted while they are being converted go once that is done, though the two jobs are in
/// lanes of their own; others go at once.
#[test]
fn what_is_being_converted_is_deleted_after_that() {
    let f = fx();
    let sources = files(&f.src, &["a.in", "b.in"]);
    let other = files(&f.src, &["other.txt"]);
    let (go, held) = mpsc::channel::<()>();
    let (began, begins) = mpsc::channel();
    let held = Mutex::new((held, began));
    let by = Pretend {
        then: Then::new(move |_, _| {
            let held = held.lock().unwrap();
            held.1.send(()).unwrap();
            let _ = held.0.recv();
        }),
        ..Pretend::default()
    };
    let (engine, events) = start(&f, Vfs::with_local(), by);
    let convert = engine.submit(JobSpec::Convert(job(&sources)));
    begins.recv_timeout(WAIT).unwrap();
    let delete = |paths: &[PathBuf]| {
        JobSpec::Delete(DeleteSpec {
            paths: paths.iter().map(v).collect(),
            method: DeleteMethod::Permanent,
            errors: ErrorPolicy::Continue,
            retried: false,
        })
    };
    let last = engine.submit(delete(&sources));
    let first = engine.submit(delete(&other));
    wait_finished(&events, first, WAIT);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(engine.jobs().len(), 2);
    drop(go);
    let report = wait_finished(&events, convert, WAIT);
    assert_eq!(made(&report), ["a.out", "b.out"]);
    wait_finished(&events, last, WAIT);
    assert_eq!(listed(&f.src), ["a.out", "b.out"]);
    assert!(engine.shutdown(WAIT));
}

/// The bytes of a source that wants a password are not done before it is made.
#[test]
fn what_is_made_again_is_counted_once() {
    let f = fx();
    let sources = files(&f.src, &["locked.in"]);
    let told = Mutex::new(Vec::new());
    let on_event = |event: ExecEvent| match event {
        ExecEvent::Progress(progress) => told.lock().unwrap().push(progress.done.bytes),
        ExecEvent::Waiting(true) => told.lock().unwrap().push(u64::MAX),
        _ => {}
    };
    let asked = ScriptedResolver::new().on_password(Some("right"));
    let (vfs, by) = (Vfs::with_local(), Pretend::default());
    let env = ExecEnv::new(&vfs, &asked)
        .converter(Some(&by))
        .on_event(&on_event);
    let report = execute(JobId::generate(), &JobSpec::Convert(job(&sources)), &env);
    assert_eq!(report.done, report.planned);
    let told = told.into_inner().unwrap();
    let asked = told.iter().position(|bytes| *bytes == u64::MAX).unwrap();
    assert!(told[..asked].iter().all(|bytes| *bytes == 0), "{told:?}");
    assert_eq!(told.last(), Some(&9));
}

/// The bar stays where it is while something is made a second time.
#[test]
fn the_progress_never_goes_back() {
    let f = fx();
    let sources = files(&f.src, &["1-slow.in", "2-slow-locked.in"]);
    let told = Mutex::new(Vec::new());
    let on_event = |event: ExecEvent| {
        if let ExecEvent::Progress(progress) = event {
            told.lock().unwrap().push(progress.done.bytes);
        }
    };
    let asked = ScriptedResolver::new().on_password(Some("right"));
    let (vfs, by) = (Vfs::with_local(), Pretend::default());
    let env = ExecEnv::new(&vfs, &asked)
        .converter(Some(&by))
        .on_event(&on_event);
    let spec = JobSpec::Convert(merging(&sources));
    let report = execute(JobId::generate(), &spec, &env);
    assert_eq!((report.done, by.calls().len()), (report.planned, 2));
    let told = told.into_inner().unwrap();
    assert!(told.len() > 3 && told.is_sorted(), "{told:?}");
}
