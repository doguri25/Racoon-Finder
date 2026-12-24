//! What happens between a file of a group being written and its getting a name: the drive goes and comes
//! back, somebody saves a file at the target, the disk fills up, the job is killed.

mod common;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use rf_core::{Entry, Os, Result, Scheme, VPath};
use rf_jobs::testkit::{Fault, FaultyProvider, temp_files, tree, wait_finished, wait_for};
use rf_jobs::{
    Conflict, ConflictAnswer, ConflictPolicy, Control, EngineConfig, ErrorAction, ErrorAnswer,
    ErrorPolicy, ExecEnv, ExecEvent, Issue, ItemFailure, JobEngine, JobEvent, JobId, JobReport,
    JobSpec, NonInteractive, Outcome, PreflightAnswer, Resolver, TransferMode, TransferOptions,
    Verify, execute, numbered_name,
};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, LocalProvider, Medium,
    MetadataPatch, Provider, ReadStream, RenameMode, Vfs, WatchHandle, WatchSink, WriteMode,
    WriteStream,
};

const WAIT: Duration = Duration::from_secs(20);

/// Long enough for the hands to be done with what they have, or to have stopped.
const MOMENT: Duration = Duration::from_millis(200);

/// The disks a group is worked on in different ways for.
const MEDIA: [Medium; 4] = [
    Medium::Unknown,
    Medium::Spinning,
    Medium::Network,
    Medium::Solid,
];

fn name(n: usize) -> String {
    format!("{n:03}.txt")
}

/// Puts `count` files into the source folder, and gives their paths, in order.
fn files(f: &Fx, count: usize) -> Vec<PathBuf> {
    let made = (0..count).map(|n| {
        let path = f.src.join(name(n));
        std::fs::write(&path, pattern(n as u64 * 7 + 1)).unwrap();
        path
    });
    made.collect()
}

/// `medium`, with the target on a drive of its own that can be pulled out.
fn stick(f: &Fx, medium: Medium) -> Vec<Fault> {
    let under = v(&f.dst);
    vec![
        Fault::Medium(medium),
        Fault::CrossDevice,
        Fault::OtherVolume {
            under: under.clone(),
        },
        Fault::Drive { under, after: None },
    ]
}

/// Runs `job` until `disk` holds it, does `meanwhile`, and lets it go on.
fn run_held(
    disk: &Arc<FaultyProvider>,
    job: &JobSpec,
    control: &Control,
    meanwhile: impl FnOnce(),
) -> JobReport {
    let vfs = disk.vfs();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            let env = ExecEnv::new(&vfs, &NonInteractive).control(control.clone());
            execute(JobId::generate(), job, &env)
        });
        assert!(disk.wait_held(WAIT));
        meanwhile();
        disk.release();
        running.join().unwrap()
    })
}

/// The job was paused, or was not; the drive was pulled out and put back before the job asked for it, and
/// has lost what it was not given for sure. No file is taken for whole that is not.
#[test]
fn a_drive_that_was_gone_for_a_moment_has_every_file_whole() {
    for mode in [TransferMode::Copy, TransferMode::Move] {
        for medium in MEDIA {
            for pauses in [true, false] {
                let f = fx();
                let sources = files(&f, 24);
                let whole = tree(&f.src);
                // The job looks whether the name is free: no file is open then.
                let path = v(f.dst.join(name(20)));
                let held = Fault::HoldAt { path };
                let disk = FaultyProvider::local([stick(&f, medium), vec![held]].concat());
                let control = Control::new();
                let job = spec(mode, &sources, &f.dst, TransferOptions::default());
                let report = run_held(&disk, &job, &control, || {
                    std::thread::sleep(MOMENT);
                    if pauses {
                        control.pause();
                    }
                    disk.unplug();
                    disk.plug_in();
                    control.resume();
                });
                let case = format!("{mode:?} {medium:?} {pauses}");
                assert_eq!(report.outcome, Outcome::Completed, "{case}: {report:?}");
                assert_eq!(tree(&f.dst), whole, "{case}");
                assert_eq!(tree(&f.src).is_empty(), mode == TransferMode::Move);
            }
        }
    }
}

/// As above, while the files are read back: those that were already are not sure either as long as the
/// drive has them in its cache only.
#[test]
fn a_drive_that_was_gone_while_files_were_checked_has_every_file_whole() {
    for pauses in [true, false] {
        let f = fx();
        let mut sources = Vec::new();
        for n in 0..40 {
            sources.push(f.src.join(name(n)));
            std::fs::write(&sources[n], pattern(1 << 20)).unwrap();
        }
        let whole = tree(&f.src);
        let mut faults = stick(&f, Medium::Solid);
        faults.push(Fault::DriveHasCache);
        let disk = FaultyProvider::local(faults);
        let control = Control::new();
        let pulled = Cell::new(false);
        let on_event = |event| {
            if let ExecEvent::Progress(progress) = event
                && progress.checking
                && progress.done.bytes > progress.total.bytes / 10 * 7
                && !pulled.replace(true)
            {
                if pauses {
                    control.pause();
                    std::thread::sleep(MOMENT);
                }
                disk.unplug();
                std::thread::sleep(Duration::from_millis(2));
                disk.plug_in();
                control.resume();
            }
        };
        let options = TransferOptions {
            verify: Verify::Xxh3,
            ..TransferOptions::default()
        };
        let vfs = disk.vfs();
        let env = ExecEnv::new(&vfs, &NonInteractive)
            .control(control.clone())
            .on_event(&on_event);
        let job = spec(TransferMode::Move, &sources, &f.dst, options);
        let report = execute(JobId::generate(), &job, &env);
        assert!(pulled.get());
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        assert_eq!(tree(&f.dst), whole);
        assert!(tree(&f.src).is_empty());
    }
}

/// Skips what fails, but only after something else has happened.
struct Meanwhile<'a>(&'a (dyn Fn() + Sync));

impl Resolver for Meanwhile<'_> {
    fn conflict(&self, job: JobId, conflict: &Conflict) -> ConflictAnswer {
        NonInteractive.conflict(job, conflict)
    }

    fn error(&self, _job: JobId, _failure: &ItemFailure) -> ErrorAnswer {
        (self.0)();
        ErrorAnswer {
            action: ErrorAction::Skip,
            apply_to_all: false,
        }
    }

    fn preflight(&self, job: JobId, issues: &[Issue]) -> PreflightAnswer {
        NonInteractive.preflight(job, issues)
    }
}

/// While a question is up about an earlier file of the group, or the job is paused, the user saves the
/// file at the target. It is the newer one now, and "replace only older ones" leaves it alone.
#[test]
fn a_file_saved_meanwhile_is_not_replaced_by_an_older_one() {
    for medium in MEDIA {
        for asks in [true, false] {
            let f = fx();
            let sources = files(&f, 8);
            for source in &sources {
                set_mtime(source, 2_000_000);
            }
            let theirs = f.dst.join(name(5));
            std::fs::write(&theirs, "as it was").unwrap();
            set_mtime(&theirs, 1_000_000);
            let path = v(f.dst.join(name(7)));
            let fault = if asks {
                let name = name(2).into();
                Fault::FailRead { name }
            } else {
                Fault::HoldAt { path }
            };
            let disk = FaultyProvider::local(vec![Fault::Medium(medium), fault]);
            let options = TransferOptions {
                conflict: ConflictPolicy::OverwriteIfNewer,
                errors: ErrorPolicy::Ask,
                ..TransferOptions::default()
            };
            let job = spec(TransferMode::Copy, &sources, &f.dst, options);
            let save = || std::fs::write(&theirs, "an hour of work").unwrap();
            let report = if asks {
                run_on(&job, &disk.vfs(), &Meanwhile(&save))
            } else {
                let control = Control::new();
                run_held(&disk, &job, &control, || {
                    control.pause();
                    save();
                    control.resume();
                })
            };
            let case = format!("{medium:?} {asks}: {report:?}");
            assert_eq!(report.failures.len(), usize::from(asks), "{case}");
            assert_eq!(
                std::fs::read(&theirs).unwrap(),
                b"an hour of work",
                "{case}"
            );
            assert_eq!(temp_files(&f.dst), Vec::<String>::new());
        }
    }
}

/// The same with a name that was free: what the user wants for a name that is taken is done, and it is no
/// error.
#[test]
fn a_file_that_came_meanwhile_meets_the_rule() {
    let policies = [
        ConflictPolicy::AutoRename,
        ConflictPolicy::Skip,
        ConflictPolicy::Overwrite,
    ];
    for medium in MEDIA {
        for (mode, policy) in [TransferMode::Copy, TransferMode::Move]
            .into_iter()
            .flat_map(|mode| policies.map(|policy| (mode, policy)))
        {
            let f = fx();
            let sources = files(&f, 8);
            let theirs = f.dst.join(name(5));
            let ours = std::fs::read(&sources[5]).unwrap();
            let fail = Fault::FailRead {
                name: name(2).into(),
            };
            let disk = FaultyProvider::local([stick(&f, medium), vec![fail]].concat());
            let options = TransferOptions {
                conflict: policy,
                errors: ErrorPolicy::Ask,
                ..TransferOptions::default()
            };
            let save = || std::fs::write(&theirs, "an hour of work").unwrap();
            let job = spec(mode, &sources, &f.dst, options);
            let report = run_on(&job, &disk.vfs(), &Meanwhile(&save));
            let case = format!("{medium:?} {mode:?} {policy:?}: {report:?}");
            assert_eq!(report.failures.len(), 1, "{case}");
            let left = [2]
                .into_iter()
                .chain((policy == ConflictPolicy::Skip).then_some(5));
            let left: u64 = left.map(|n| n * 7 + 1).sum();
            assert_eq!(report.done.bytes + left, report.planned.bytes, "{case}");
            let is_ours = |path: PathBuf| std::fs::read(path).is_ok_and(|read| read == ours);
            let is_replaced = policy == ConflictPolicy::Overwrite;
            // macOS numbers a name in its own way.
            let numbered = numbered_name(name(5).as_ref(), 2, false, Os::CURRENT);
            let numbered = is_ours(f.dst.join(numbered));
            assert_eq!(is_ours(theirs.clone()), is_replaced, "{case}");
            assert_eq!(numbered, policy == ConflictPolicy::AutoRename, "{case}");
            let stays = mode == TransferMode::Copy || policy == ConflictPolicy::Skip;
            assert_eq!(sources[5].exists(), stays, "{case}");
            assert_eq!(temp_files(&f.dst), Vec::<String>::new(), "{case}");
        }
    }
}

/// Files that fit when one takes the place of the other fit when a group copies them, too.
#[test]
fn files_that_fit_one_after_the_other_fit() {
    const UNIT: usize = 64 << 10;
    for medium in MEDIA {
        let f = fx();
        let mut sources = Vec::new();
        for n in 0..6 {
            let length = if n == 0 { 5 * UNIT } else { UNIT };
            sources.push(f.src.join(name(n)));
            std::fs::write(&sources[n], pattern(length as u64)).unwrap();
            std::fs::write(f.dst.join(name(n)), vec![1; length]).unwrap();
        }
        // The largest fits next to what is there, and nothing else with it.
        let disk = FaultyProvider::local(vec![
            Fault::Medium(medium),
            Fault::Hold { file: 0 },
            Fault::Room {
                under: v(&f.dst),
                bytes: 15 * UNIT as u64 + 100,
            },
        ]);
        let options = TransferOptions {
            conflict: ConflictPolicy::Overwrite,
            ..TransferOptions::default()
        };
        let job = spec(TransferMode::Copy, &sources, &f.dst, options);
        let report = run_held(&disk, &job, &Control::new(), || {
            std::thread::sleep(MOMENT);
        });
        assert_eq!(report.outcome, Outcome::Completed, "{medium:?}: {report:?}");
        assert_eq!(tree(&f.dst), tree(&f.src));
    }
}

/// A new file among many that are skipped has its name after a second, and not only once all of them were
/// looked at.
#[test]
fn a_file_does_not_wait_for_all_that_are_skipped() {
    for medium in MEDIA {
        let f = fx();
        let sources = files(&f, 40);
        for n in 1..40 {
            std::fs::write(f.dst.join(name(n)), "there").unwrap();
        }
        let hold = |n| v(f.dst.join(name(n)));
        let disk = FaultyProvider::local(vec![
            Fault::Medium(medium),
            Fault::HoldAt { path: hold(5) },
            Fault::SecondHoldAt { path: hold(39) },
        ]);
        let options = TransferOptions {
            conflict: ConflictPolicy::Skip,
            ..TransferOptions::default()
        };
        let job = spec(TransferMode::Copy, &sources, &f.dst, options);
        let vfs = disk.vfs();
        std::thread::scope(|scope| {
            let running = scope.spawn(|| run_on(&job, &vfs, &NonInteractive));
            assert!(disk.wait_held(WAIT));
            // Looking takes its time.
            std::thread::sleep(Duration::from_secs(1));
            disk.release();
            assert!(disk.wait_held_again(WAIT));
            let is_named = f.dst.join(name(0)).exists();
            disk.release_again();
            let report = running.join().unwrap();
            assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
            assert!(is_named, "{medium:?}");
        });
    }
}

/// The local disk, where a folder takes `A` and `a` for one name and its file system has a name nobody
/// knows, as a share or one in user space has it.
#[derive(Debug)]
struct Folding {
    disk: LocalProvider,
    /// Elsewhere `A` and `a` may be two.
    under: VPath,
    /// A look for a name and the making of a file of that name are one step.
    one_at_a_time: Mutex<()>,
}

impl Folding {
    /// The path of what is there under the name of `path`, or `path`.
    fn find(&self, path: &VPath) -> VPath {
        let there = || {
            if !path.starts_with(&self.under) {
                return None;
            }
            let native = path.to_extended_length()?;
            let wanted = native.file_name()?.to_str()?.to_owned();
            let mut items = std::fs::read_dir(native.parent()?).ok()?.flatten();
            let item = items.find(|item| {
                let name = item.file_name();
                let name = name.to_str();
                name.is_some_and(|name| name.eq_ignore_ascii_case(&wanted))
            })?;
            VPath::local(item.path()).ok()
        };
        there().unwrap_or_else(|| path.clone())
    }
}

impl Provider for Folding {
    fn scheme(&self) -> Scheme {
        self.disk.scheme()
    }

    fn capabilities(&self, path: &VPath) -> Capabilities {
        self.disk.capabilities(&self.find(path))
    }

    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        self.disk.list(dir, cancel, sink)
    }

    fn stat(&self, path: &VPath) -> Result<Entry> {
        self.disk.stat(&self.find(path))
    }

    fn create_dir(&self, path: &VPath) -> Result<()> {
        self.disk.create_dir(&self.find(path))
    }

    fn create_file(&self, path: &VPath) -> Result<()> {
        self.disk.create_file(&self.find(path))
    }

    fn rename(&self, from: &VPath, to: &VPath, mode: RenameMode) -> Result<()> {
        let _guard = self.one_at_a_time.lock();
        self.disk.rename(&self.find(from), &self.find(to), mode)
    }

    fn delete(&self, path: &VPath, mode: DeleteMode) -> Result<Deleted> {
        self.disk.delete(&self.find(path), mode)
    }

    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
        self.disk.open_read(&self.find(path))
    }

    fn open_write(&self, path: &VPath, mode: WriteMode) -> Result<Box<dyn WriteStream>> {
        let _guard = self.one_at_a_time.lock();
        self.disk.open_write(&self.find(path), mode)
    }

    fn write_out(&self, path: &VPath) -> Result<Option<u64>> {
        self.disk.write_out(&self.find(path))
    }

    fn space(&self, path: &VPath) -> Result<Option<DiskSpace>> {
        self.disk.space(path)
    }

    fn watch(&self, dir: &VPath, sink: WatchSink) -> Result<WatchHandle> {
        self.disk.watch(dir, sink)
    }

    fn set_metadata(&self, path: &VPath, patch: &MetadataPatch) -> Result<()> {
        self.disk.set_metadata(&self.find(path), patch)
    }

    fn fs_name(&self, _path: &VPath) -> Option<String> {
        Some("webdav".to_owned())
    }
}

/// The second of two files whose names are one at the target meets the conflict rule, also where only the
/// file system itself knows that they are.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "the source folder cannot have two such names"
)]
fn names_that_are_one_to_the_file_system_meet_the_rule() {
    for policy in [
        ConflictPolicy::AutoRename,
        ConflictPolicy::Skip,
        ConflictPolicy::Overwrite,
    ] {
        let f = fx();
        let folder = f.src.join("t");
        std::fs::create_dir(&folder).unwrap();
        for n in 0..4 {
            std::fs::write(folder.join(name(n)), "x").unwrap();
        }
        std::fs::write(folder.join("Note.txt"), "first").unwrap();
        std::fs::write(folder.join("note.txt"), "second").unwrap();
        let options = TransferOptions {
            conflict: policy,
            ..TransferOptions::default()
        };
        let mut vfs = Vfs::new();
        vfs.register(Arc::new(Folding {
            disk: LocalProvider::new(),
            under: v(&f.dst),
            one_at_a_time: Mutex::new(()),
        }));
        let job = spec(TransferMode::Copy, &[folder], &f.dst, options);
        let report = run_on(&job, &vfs, &NonInteractive);
        assert_eq!(report.outcome, Outcome::Completed, "{policy:?}: {report:?}");
        let count = if policy == ConflictPolicy::AutoRename {
            6
        } else {
            5
        };
        let there = std::fs::read_dir(f.dst.join("t")).unwrap().count();
        assert_eq!(there, count, "{policy:?}");
    }
}

/// A job that is killed while a group is written, or while the sources of one go, leaves no temporary file
/// after the next start, and when it is run again every file is there once.
#[test]
fn a_job_killed_in_a_group_is_done_by_the_next_run() {
    for medium in [Medium::Spinning, Medium::Solid] {
        for (mode, is_deleting) in [
            (TransferMode::Copy, false),
            (TransferMode::Move, false),
            (TransferMode::Move, true),
        ] {
            let f = fx();
            let mut sources = files(&f, 12);
            for folder in ["a", "a/b", "c"] {
                let folder = f.src.join(folder);
                std::fs::create_dir_all(&folder).unwrap();
                for n in 0..6 {
                    std::fs::write(folder.join(name(n)), pattern(n as u64 + 9)).unwrap();
                }
            }
            sources.extend(["a", "c"].map(|folder| f.src.join(folder)));
            let whole = tree(&f.src);
            let crash = if is_deleting {
                let path = v(f.src.join("a/b/003.txt"));
                Fault::CrashAt { path }
            } else {
                Fault::Crash { file: 15, after: 0 }
            };
            let options = TransferOptions {
                conflict: ConflictPolicy::AutoRename,
                ..TransferOptions::default()
            };
            let start = |faults: Vec<Fault>| {
                let disk = FaultyProvider::local([stick(&f, medium), faults].concat());
                let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive))
                    .with_journal(f.root.join("state"));
                let (engine, events) = JobEngine::start(config);
                let is_recovered = |event: &JobEvent| matches!(event, JobEvent::Recovered { .. });
                let JobEvent::Recovered { jobs, .. } = wait_for(&events, WAIT, is_recovered) else {
                    unreachable!()
                };
                (disk, engine, events, jobs)
            };
            let (disk, engine, _events, _) = start(vec![crash]);
            engine.submit(spec(mode, &sources, &f.dst, options));
            assert!(disk.wait_crashed(WAIT));
            let (_disk, again, events, jobs) = start(Vec::new());
            assert_eq!(temp_files(&f.dst), Vec::<String>::new());
            let id = again.resubmit_recovered(jobs[0].id).unwrap();
            let report = wait_finished(&events, id, WAIT);
            assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
            assert_eq!(tree(&f.dst), whole, "{medium:?} {mode:?} {is_deleting}");
            assert_eq!(tree(&f.src).is_empty(), mode == TransferMode::Move);
        }
    }
}
