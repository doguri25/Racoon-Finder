#![allow(
    clippy::many_single_char_names,
    reason = "short fixture names in tests"
)]

mod common;

use std::path::{Path, PathBuf};

use common::*;
use rf_core::{ErrorKind, Os};
use rf_jobs::testkit::{
    Fault, FaultyProvider, ResolverCall, ScriptedResolver, temp_files, tree, write_tree,
};
use rf_jobs::{
    Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, ErrorAction, ErrorAnswer,
    ErrorPolicy, ExecEnv, ExecEvent, FailureReason, Issue, ItemFailure, JobId, JobReport, JobSpec,
    NonInteractive, Outcome, PreflightAnswer, Resolver, Stage, TransferMode, TransferOptions,
    execute,
};
use rf_vfs::{NameFolding, Vfs};

fn with(policy: ConflictPolicy) -> TransferOptions {
    TransferOptions {
        conflict: policy,
        ..TransferOptions::default()
    }
}

fn both(f: &Fx, name: &str, src: &str, dst: &str) {
    std::fs::write(f.src.join(name), src).unwrap();
    std::fs::write(f.dst.join(name), dst).unwrap();
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn run_os(job: &JobSpec, os: Os) -> JobReport {
    let (vfs, res) = (Vfs::with_local(), NonInteractive);
    execute(
        JobId::generate(),
        job,
        &ExecEnv::new(&vfs, &res).naming_os(os),
    )
}

#[test]
fn skip_keeps_the_existing_file() {
    let f = fx();
    both(&f, "a.txt", "new", "old");
    let r = run(&spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::Skip),
    ));
    assert_eq!(
        (r.outcome, r.skipped, r.done.files),
        (Outcome::Completed, 1, 0)
    );
    assert_eq!(read(&f.dst.join("a.txt")), "old");
}

#[test]
fn overwrite_replaces_the_file() {
    let f = fx();
    both(&f, "a.txt", "new", "old");
    let r = run(&spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::Overwrite),
    ));
    assert_eq!((r.outcome, r.done.files), (Outcome::Completed, 1));
    assert_eq!(read(&f.dst.join("a.txt")), "new");
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
}

#[test]
fn if_newer_ignores_two_second_clock_noise() {
    let f = fx();
    both(&f, "a.txt", "new", "old");
    set_mtime(&f.dst.join("a.txt"), 1_000_000_000);
    set_mtime(&f.src.join("a.txt"), 1_000_000_001);
    let job = spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::OverwriteIfNewer),
    );
    assert_eq!(run(&job).skipped, 1);
    assert_eq!(read(&f.dst.join("a.txt")), "old");
    set_mtime(&f.src.join("a.txt"), 1_000_000_003);
    assert_eq!(run(&job).done.files, 1);
    assert_eq!(read(&f.dst.join("a.txt")), "new");
}

#[test]
fn if_size_differs() {
    let f = fx();
    both(&f, "a.txt", "abc", "xyz");
    let job = spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::OverwriteIfSizeDiffers),
    );
    assert_eq!(run(&job).skipped, 1);
    std::fs::write(f.src.join("a.txt"), "abcd").unwrap();
    assert_eq!(run(&job).done.files, 1);
    assert_eq!(read(&f.dst.join("a.txt")), "abcd");
}

#[test]
fn auto_rename_follows_the_os_rule() {
    let f = fx();
    both(&f, "a.txt", "new", "old");
    std::fs::write(f.dst.join("a (2).txt"), "taken").unwrap();
    let job = spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::AutoRename),
    );
    assert_eq!(
        run_os(&job, Os::Windows).outputs,
        [v(f.dst.join("a (3).txt"))]
    );
    assert_eq!(run_os(&job, Os::MacOs).outputs, [v(f.dst.join("a 2.txt"))]);
    assert_eq!(
        (read(&f.dst.join("a (3).txt")), read(&f.dst.join("a.txt"))),
        ("new".into(), "old".into())
    );
}

#[test]
fn ask_with_apply_to_all_asks_once() {
    let f = fx();
    for n in ["a", "b", "c"] {
        both(&f, n, "new", "old");
    }
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::Overwrite));
    let srcs: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(&copy(&srcs, &f.dst), &Vfs::with_local(), &r);
    assert_eq!((rep.done.files, r.calls().len()), (3, 1));
    for n in ["a", "b", "c"] {
        assert_eq!(read(&f.dst.join(n)), "new");
    }
}

#[test]
fn ask_cancel_stops_the_job() {
    let f = fx();
    both(&f, "a", "new", "old");
    std::fs::write(f.src.join("b"), "b").unwrap();
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Cancel));
    let rep = run_on(
        &copy(&[f.src.join("a"), f.src.join("b")], &f.dst),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(rep.outcome, Outcome::Cancelled);
    assert!(!f.dst.join("b").exists());
    assert_eq!(read(&f.dst.join("a")), "old");
}

#[test]
fn a_file_never_replaces_a_folder() {
    let f = fx();
    std::fs::write(f.src.join("x"), "file").unwrap();
    write_tree(&f.dst, &[("x/inner.txt", "keep")]);
    let rep = run(&spec(
        TransferMode::Copy,
        &[f.src.join("x")],
        &f.dst,
        with(ConflictPolicy::Overwrite),
    ));
    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (rep.failures[0].stage, rep.failures[0].kind),
        (Stage::Conflict, ErrorKind::AlreadyExists)
    );
    assert!(
        rep.failures[0]
            .message
            .contains(&v(f.dst.join("x")).to_string())
    );
    // Nothing was renamed or written, and the message says why: the name is taken.
    let message = &rep.failures[0].message;
    assert!(message.starts_with("place failed for "), "{message}");
    assert!(message.contains("taken by a folder"), "{message}");
    assert_eq!(rep.failures[0].reason, Some(FailureReason::KindMismatch));
    assert_eq!(read(&f.dst.join("x").join("inner.txt")), "keep");
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
}

#[test]
fn copy_onto_itself_makes_a_numbered_copy() {
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "me").unwrap();
    let rep = run_os(
        &spec(
            TransferMode::Copy,
            &[f.src.join("a.txt")],
            &f.src,
            with(ConflictPolicy::Overwrite),
        ),
        Os::Windows,
    );
    assert_eq!(rep.outputs, [v(f.src.join("a (2).txt"))]);
    assert_eq!(
        (read(&f.src.join("a.txt")), read(&f.src.join("a (2).txt"))),
        ("me".into(), "me".into())
    );
}

#[test]
fn errors_continue_by_default() {
    let f = fx();
    std::fs::write(f.src.join("ok"), "ok").unwrap();
    let rep = run(&copy(&[f.src.join("missing"), f.src.join("ok")], &f.dst));
    assert_eq!(
        (rep.outcome, rep.failures.len(), rep.done.files),
        (Outcome::CompletedWithErrors, 1, 1)
    );
}

#[test]
fn abort_policy_stops_at_the_first_failure() {
    let f = fx();
    std::fs::write(f.src.join("ok"), "ok").unwrap();
    let opts = TransferOptions {
        errors: ErrorPolicy::Abort,
        ..TransferOptions::default()
    };
    let rep = run(&spec(
        TransferMode::Copy,
        &[f.src.join("missing"), f.src.join("ok")],
        &f.dst,
        opts,
    ));
    assert_eq!(rep.outcome, Outcome::Aborted);
    assert!(!f.dst.join("ok").exists());
}

struct FixThenRetry(PathBuf);

impl Resolver for FixThenRetry {
    fn conflict(&self, _: JobId, _: &Conflict) -> ConflictAnswer {
        unreachable!("no conflicts in this test")
    }
    fn error(&self, _: JobId, _: &ItemFailure) -> ErrorAnswer {
        std::fs::write(&self.0, "late").unwrap();
        ErrorAnswer {
            action: ErrorAction::Retry,
            apply_to_all: false,
        }
    }
    fn preflight(&self, _: JobId, _: &[Issue]) -> PreflightAnswer {
        PreflightAnswer::Proceed
    }
}

#[test]
fn ask_retry_runs_the_item_again() {
    let f = fx();
    let late = f.src.join("late.txt");
    let opts = TransferOptions {
        errors: ErrorPolicy::Ask,
        ..TransferOptions::default()
    };
    let rep = run_on(
        &spec(
            TransferMode::Copy,
            std::slice::from_ref(&late),
            &f.dst,
            opts,
        ),
        &Vfs::with_local(),
        &FixThenRetry(late),
    );
    assert_eq!((rep.outcome, rep.done.files), (Outcome::Completed, 1));
    assert_eq!(read(&f.dst.join("late.txt")), "late");
}

#[test]
fn ask_skip_for_all_asks_once() {
    let f = fx();
    let r = ScriptedResolver::new().on_error(ErrorAnswer {
        action: ErrorAction::Skip,
        apply_to_all: true,
    });
    let opts = TransferOptions {
        errors: ErrorPolicy::Ask,
        ..TransferOptions::default()
    };
    let rep = run_on(
        &spec(
            TransferMode::Copy,
            &[f.src.join("m1"), f.src.join("m2")],
            &f.dst,
            opts,
        ),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(
        (rep.outcome, rep.failures.len()),
        (Outcome::CompletedWithErrors, 2)
    );
    assert_eq!(r.calls(), [ResolverCall::Error { stage: Stage::Plan }]);
}

// What follows goes beyond the brief: the rules the controller added for this task.

#[test]
fn an_answer_to_overwrite_still_never_replaces_a_folder() {
    let f = fx();
    std::fs::write(f.src.join("x"), "file").unwrap();
    write_tree(&f.dst, &[("x/inner.txt", "keep")]);
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::Overwrite));
    let rep = run_on(
        &spec(
            TransferMode::Copy,
            &[f.src.join("x")],
            &f.dst,
            with(ConflictPolicy::Ask),
        ),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (rep.failures[0].stage, rep.failures[0].kind),
        (Stage::Conflict, ErrorKind::AlreadyExists)
    );
    assert_eq!(
        r.calls(),
        [ResolverCall::Conflict {
            target: v(f.dst.join("x"))
        }]
    );
    assert_eq!(read(&f.dst.join("x").join("inner.txt")), "keep");
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
}

#[test]
fn a_remembered_overwrite_is_checked_again_for_each_pair() {
    let f = fx();
    both(&f, "a", "new", "old");
    std::fs::write(f.src.join("x"), "file").unwrap();
    write_tree(&f.dst, &[("x/inner.txt", "keep")]);
    both(&f, "z", "new", "old");
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::Overwrite));
    let srcs: Vec<PathBuf> = ["a", "x", "z"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(
        &spec(TransferMode::Copy, &srcs, &f.dst, with(ConflictPolicy::Ask)),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(
        (
            rep.outcome,
            rep.done.files,
            rep.failures.len(),
            r.calls().len()
        ),
        (Outcome::CompletedWithErrors, 2, 1, 1)
    );
    assert_eq!(rep.failures[0].source, Some(v(f.src.join("x"))));
    assert_eq!(rep.failures[0].stage, Stage::Conflict);
    assert_eq!(
        (read(&f.dst.join("a")), read(&f.dst.join("z"))),
        ("new".into(), "new".into())
    );
    assert_eq!(read(&f.dst.join("x").join("inner.txt")), "keep");
}

/// The content and the modification time of `p`: what a file that was left alone still has.
fn kept(p: &Path) -> (String, std::time::SystemTime) {
    (read(p), mtime(p))
}

#[test]
fn an_answer_of_newer_only_for_all_leaves_the_files_that_are_not_older_untouched() {
    let f = fx();
    // `a` and `d` are older at the target, `b` is newer there, `c` is within the clock's noise.
    for (n, src_secs, dst_secs) in [
        ("a", 1_000_000_100, 1_000_000_000),
        ("b", 1_000_000_000, 1_000_000_100),
        ("c", 1_000_000_001, 1_000_000_000),
        ("d", 1_000_000_100, 1_000_000_000),
    ] {
        both(&f, n, "new", "old");
        set_mtime(&f.src.join(n), src_secs);
        set_mtime(&f.dst.join(n), dst_secs);
    }
    let before = [kept(&f.dst.join("b")), kept(&f.dst.join("c"))];
    let r =
        ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::OverwriteIfNewer));
    let srcs: Vec<PathBuf> = ["a", "b", "c", "d"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(
        &spec(TransferMode::Copy, &srcs, &f.dst, with(ConflictPolicy::Ask)),
        &Vfs::with_local(),
        &r,
    );
    // Asked once; the answer is decided anew for each of the conflicts that follow.
    assert_eq!(
        (rep.outcome, rep.done.files, rep.skipped, r.calls().len()),
        (Outcome::Completed, 2, 2, 1)
    );
    assert_eq!(
        (read(&f.dst.join("a")), read(&f.dst.join("d"))),
        ("new".into(), "new".into())
    );
    // The file that is newer at the target, and the one that is as new, are as they were:
    // neither their content nor their time changed.
    assert_eq!([kept(&f.dst.join("b")), kept(&f.dst.join("c"))], before);
    assert_eq!(rep.failures, Vec::new());
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
}

#[test]
fn an_answer_of_size_differs_for_all_leaves_the_files_of_the_same_size_untouched() {
    let f = fx();
    both(&f, "a", "longer", "old");
    both(&f, "b", "new", "old");
    both(&f, "c", "x", "old");
    set_mtime(&f.dst.join("b"), 1_000_000_000);
    let before = kept(&f.dst.join("b"));
    let r = ScriptedResolver::new()
        .on_conflict(ConflictAnswer::all(ConflictAction::OverwriteIfSizeDiffers));
    let srcs: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(
        &spec(TransferMode::Copy, &srcs, &f.dst, with(ConflictPolicy::Ask)),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(
        (rep.outcome, rep.done.files, rep.skipped, r.calls().len()),
        (Outcome::Completed, 2, 1, 1)
    );
    assert_eq!(
        (read(&f.dst.join("a")), read(&f.dst.join("c"))),
        ("longer".into(), "x".into())
    );
    // Three bytes on both sides: the file stays, with its content and its time.
    assert_eq!(kept(&f.dst.join("b")), before);
}

#[test]
fn a_conditional_answer_given_once_settles_that_conflict_alone() {
    let f = fx();
    for n in ["a", "b"] {
        both(&f, n, "new", "old");
        set_mtime(&f.src.join(n), 1_000_000_000);
        set_mtime(&f.dst.join(n), 1_000_000_100);
    }
    let before = kept(&f.dst.join("a"));
    // The first answer is for `a` alone, which is newer at the target and stays; `b` is asked
    // about again, and replaced.
    let r = ScriptedResolver::new()
        .on_conflict(ConflictAnswer::once(ConflictAction::OverwriteIfNewer))
        .on_conflict(ConflictAnswer::once(ConflictAction::Overwrite));
    let srcs: Vec<PathBuf> = ["a", "b"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(
        &spec(TransferMode::Copy, &srcs, &f.dst, with(ConflictPolicy::Ask)),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(
        (rep.outcome, rep.done.files, rep.skipped, r.calls().len()),
        (Outcome::Completed, 1, 1, 2)
    );
    assert_eq!(kept(&f.dst.join("a")), before);
    assert_eq!(read(&f.dst.join("b")), "new");
}

#[test]
fn a_conditional_answer_never_replaces_a_folder_either() {
    for action in [
        ConflictAction::OverwriteIfNewer,
        ConflictAction::OverwriteIfSizeDiffers,
    ] {
        let f = fx();
        std::fs::write(f.src.join("x"), "file").unwrap();
        write_tree(&f.dst, &[("x/inner.txt", "keep")]);
        let r = ScriptedResolver::new().on_conflict(ConflictAnswer::all(action));
        let rep = run_on(
            &spec(
                TransferMode::Copy,
                &[f.src.join("x")],
                &f.dst,
                with(ConflictPolicy::Ask),
            ),
            &Vfs::with_local(),
            &r,
        );
        assert_eq!(rep.outcome, Outcome::CompletedWithErrors, "{action:?}");
        assert_eq!(rep.failures[0].reason, Some(FailureReason::KindMismatch));
        assert_eq!(read(&f.dst.join("x").join("inner.txt")), "keep");
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    }
}

#[test]
fn a_move_under_a_conditional_answer_keeps_the_sources_it_does_not_move() {
    let f = fx();
    both(&f, "a", "new", "old");
    both(&f, "b", "new", "old");
    set_mtime(&f.src.join("a"), 1_000_000_100);
    set_mtime(&f.dst.join("a"), 1_000_000_000);
    set_mtime(&f.src.join("b"), 1_000_000_000);
    set_mtime(&f.dst.join("b"), 1_000_000_100);
    let before = kept(&f.dst.join("b"));
    let r =
        ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::OverwriteIfNewer));
    let srcs: Vec<PathBuf> = ["a", "b"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(
        &spec(TransferMode::Move, &srcs, &f.dst, with(ConflictPolicy::Ask)),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!((rep.outcome, rep.skipped), (Outcome::Completed, 1));
    // `a` moved over the older file; `b`, older than the file at the target, stays where it
    // was on both sides.
    assert!(!f.src.join("a").exists());
    assert_eq!(read(&f.dst.join("a")), "new");
    assert_eq!(read(&f.src.join("b")), "new");
    assert_eq!(kept(&f.dst.join("b")), before);
}

#[test]
fn ask_rename_keeps_both() {
    let f = fx();
    both(&f, "a.txt", "new", "old");
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Rename));
    let rep = run_on(
        &spec(
            TransferMode::Copy,
            &[f.src.join("a.txt")],
            &f.dst,
            with(ConflictPolicy::Ask),
        ),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(
        (rep.outcome, rep.done.files, rep.skipped),
        (Outcome::Completed, 1, 0)
    );
    assert_eq!(rep.outputs.len(), 1);
    assert_eq!(read(&f.dst.join("a.txt")), "old");
    let kept: Vec<_> = tree(&f.dst).into_keys().collect();
    assert_eq!(kept.len(), 2, "{kept:?}");
    let renamed = kept.iter().find(|name| *name != "a.txt").unwrap();
    assert_eq!(read(&f.dst.join(renamed)), "new");
    assert_eq!(rep.outputs, [v(f.dst.join(renamed))]);
}

#[test]
fn ask_skip_for_all_skips_every_later_conflict_unasked() {
    let f = fx();
    for n in ["a", "b"] {
        both(&f, n, "new", "old");
    }
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::Skip));
    let srcs: Vec<PathBuf> = ["a", "b"].iter().map(|n| f.src.join(n)).collect();
    let rep = run_on(
        &spec(TransferMode::Copy, &srcs, &f.dst, with(ConflictPolicy::Ask)),
        &Vfs::with_local(),
        &r,
    );
    assert_eq!(
        (rep.outcome, rep.skipped, rep.done.files, r.calls().len()),
        (Outcome::Completed, 2, 0, 1)
    );
    assert_eq!(rep.failures, Vec::new());
}

#[test]
fn a_numbered_name_that_is_too_long_fails_cleanly() {
    let f = fx();
    // 254 characters: the number added to it takes the name past 255 units on every OS.
    let name = "n".repeat(254);
    both(&f, &name, "new", "old");
    let rep = run(&spec(
        TransferMode::Copy,
        &[f.src.join(&name)],
        &f.dst,
        with(ConflictPolicy::AutoRename),
    ));
    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (rep.failures[0].stage, rep.failures[0].kind),
        (Stage::Conflict, ErrorKind::InvalidPath)
    );
    assert!(
        rep.failures[0].message.contains("limit is 255"),
        "{:?}",
        rep.failures[0]
    );
    assert_eq!(read(&f.dst.join(&name)), "old");
    assert_eq!(tree(&f.dst).len(), 1);
}

#[cfg(unix)]
#[test]
fn a_temp_path_over_the_limit_fails_before_anything_is_written() {
    use std::collections::BTreeMap;
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "a").unwrap();
    // On macOS a path may hold 1,023 bytes. `deep/a.txt` fits; the temporary file next to
    // it (a name of 29 bytes) does not.
    let mut deep = f.dst.clone();
    let mut need = 1_000 - deep.as_os_str().len();
    while need > 1 {
        let part = need.min(200);
        deep.push("d".repeat(part - 1));
        need -= part;
    }
    std::fs::create_dir_all(&deep).unwrap();
    assert!(
        (994..=1_021).contains(&deep.as_os_str().len()),
        "{}",
        deep.as_os_str().len()
    );
    let job = spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &deep,
        TransferOptions::default(),
    );
    let rep = run_os(&job, Os::MacOs);
    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (rep.failures[0].stage, rep.failures[0].kind),
        (Stage::Preflight, ErrorKind::InvalidPath)
    );
    assert_eq!(tree(&deep), BTreeMap::new());
}

/// `stat` of the target fails with something other than `NotFound`, which must never be read
/// as "the name is free".
#[test]
fn a_target_that_cannot_be_examined_is_not_taken_for_missing() {
    use std::collections::BTreeMap;

    use rf_jobs::testkit::{Fault, FaultyProvider};
    use rf_jobs::{TransferItem, TransferSpec};
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "a").unwrap();
    let item = TransferItem {
        source: v(f.src.join("a.txt")),
        target: v(f.dst.join("b.txt")),
    };
    let job = JobSpec::Transfer(TransferSpec {
        mode: TransferMode::Copy,
        items: vec![item],
        options: with(ConflictPolicy::Overwrite),
        retried: false,
        to_open: false,
        resumes: None,
    });
    let p = FaultyProvider::local(vec![Fault::FailStat {
        name: "b.txt".into(),
    }]);
    let rep = run_on(&job, &p.vfs(), &NonInteractive);
    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
    assert_eq!(rep.failures[0].stage, Stage::Conflict);
    assert_eq!((p.opened_writes(), rep.done.files), (0, 0));
    assert_eq!(tree(&f.dst), BTreeMap::new());
}

/// Two names for one file are one item: the copy gets a new name and nothing is replaced.
/// NTFS has hard links too, and there the listing has no identities, so the source is
/// `stat`ed for its own.
#[test]
fn a_hard_link_to_the_source_counts_as_the_source() {
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "me").unwrap();
    std::fs::hard_link(f.src.join("a.txt"), f.dst.join("a.txt")).unwrap();
    let job = spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::Overwrite),
    );
    let rep = run_os(&job, Os::Windows);
    assert_eq!(rep.outputs, [v(f.dst.join("a (2).txt"))]);
    assert_eq!(read(&f.dst.join("a.txt")), "me");
    assert_eq!(read(&f.dst.join("a (2).txt")), "me");
}

/// A failure names the path that was being written: the numbered name, not the taken one.
#[test]
fn a_failure_names_the_numbered_path_it_was_writing() {
    use rf_jobs::testkit::{Fault, FaultyProvider};
    let f = fx();
    both(&f, "a.txt", "new", "old");
    let p = FaultyProvider::local(vec![Fault::FailWrite { file: 0, after: 0 }]);
    let job = spec(
        TransferMode::Copy,
        &[f.src.join("a.txt")],
        &f.dst,
        with(ConflictPolicy::AutoRename),
    );
    let res = NonInteractive;
    let rep = execute(
        JobId::generate(),
        &job,
        &ExecEnv::new(&p.vfs(), &res).naming_os(Os::Windows),
    );
    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (rep.failures[0].stage, rep.failures[0].target.clone()),
        (Stage::Write, Some(v(f.dst.join("a (2).txt"))))
    );
    assert_eq!(rep.failures[0].source, Some(v(f.src.join("a.txt"))));
    assert_eq!(read(&f.dst.join("a.txt")), "old");
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
}

/// A conflict question is asked between `Waiting(true)` and `Waiting(false)`, once the plan is
/// announced, so the UI shows the job as waiting for exactly as long as the question is open.
#[test]
fn a_conflict_question_is_framed_by_waiting() {
    use std::sync::Mutex;

    let f = fx();
    both(&f, "a.txt", "new", "old");
    let r = ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Skip));
    let events = Mutex::new(Vec::new());
    // No exhaustive match: more kinds of event may come.
    let on = |event: ExecEvent| {
        let seen = if matches!(event, ExecEvent::Planned { .. }) {
            "planned"
        } else if let ExecEvent::Waiting(waiting) = event {
            if waiting { "waiting" } else { "answered" }
        } else {
            return;
        };
        events.lock().unwrap().push(seen);
    };
    let vfs = Vfs::with_local();
    let job = copy(&[f.src.join("a.txt")], &f.dst);
    let rep = execute(
        JobId::generate(),
        &job,
        &ExecEnv::new(&vfs, &r).on_event(&on),
    );
    assert_eq!((rep.outcome, rep.skipped), (Outcome::Completed, 1));
    assert_eq!(r.calls().len(), 1);
    assert_eq!(
        events.into_inner().unwrap(),
        ["planned", "waiting", "answered"]
    );
    assert_eq!(read(&f.dst.join("a.txt")), "old");
}

/// Items of one name from several folders, as a list of what is below a folder hands them over:
/// the second one meets the first at its target, and goes by the policy like any other conflict.
#[test]
fn two_items_of_one_name_moved_into_one_folder_go_by_the_policy() {
    let f = fx();
    let files = two_reports(&f);
    let r = run(&spec(
        TransferMode::Move,
        &files,
        &f.dst,
        with(ConflictPolicy::AutoRename),
    ));
    assert_eq!((r.outcome, r.failures.len()), (Outcome::Completed, 0));
    let mut kept: Vec<String> = r
        .outputs
        .iter()
        .map(|path| read(path.as_local().unwrap()))
        .collect();
    kept.sort();
    assert_eq!(kept, ["1", "2"]);
    assert!(files.iter().all(|file| !file.exists()));

    // Left out: the second stays where it was, and is not lost.
    let f = fx();
    let files = two_reports(&f);
    let r = run(&spec(
        TransferMode::Move,
        &files,
        &f.dst,
        with(ConflictPolicy::Skip),
    ));
    assert_eq!(r.skipped, 1);
    assert_eq!(read(&f.dst.join("report.txt")), "1");
    assert!(!files[0].exists());
    assert_eq!(read(&files[1]), "2");
}

/// Two files of one name from two folders, `1` and `2`, each holding the name of its folder.
fn two_reports(f: &Fx) -> [PathBuf; 2] {
    ["1", "2"].map(|month| {
        let file = f.src.join(month).join("report.txt");
        std::fs::create_dir(f.src.join(month)).unwrap();
        std::fs::write(&file, month).unwrap();
        file
    })
}

const OVERWRITING: [ConflictPolicy; 3] = [
    ConflictPolicy::Overwrite,
    ConflictPolicy::OverwriteIfNewer,
    ConflictPolicy::OverwriteIfSizeDiffers,
];

/// To overwrite is about what was there before the job: the first of two items of one name takes
/// the place of an old one, and the second never takes the place of the first, which a move would
/// destroy.
#[test]
fn an_item_never_overwrites_another_of_the_same_job() {
    for mode in [TransferMode::Move, TransferMode::Copy] {
        for policy in OVERWRITING {
            for old in [false, true] {
                let f = fx();
                let files = two_reports(&f);
                if old {
                    let path = f.dst.join("report.txt");
                    std::fs::write(&path, "older").unwrap();
                    set_mtime(&path, 1_000_000_000);
                }
                let r = run_os(&spec(mode, &files, &f.dst, with(policy)), Os::Windows);
                let what = format!("{mode:?} {policy:?}, an old one: {old}");
                assert_eq!(
                    (r.outcome, r.failures.len()),
                    (Outcome::Completed, 0),
                    "{what}"
                );
                assert_eq!(read(&f.dst.join("report.txt")), "1", "{what}");
                assert_eq!(read(&f.dst.join("report (2).txt")), "2", "{what}");
                assert_eq!(files[1].exists(), mode == TransferMode::Copy, "{what}");
            }
        }
    }
}

/// The same for what is in two folders of one name, which merge: whether the first one was renamed
/// to its target whole, or merged into a folder that was there.
#[test]
fn folders_of_one_name_keep_both_of_the_files_they_share() {
    for mode in [TransferMode::Move, TransferMode::Copy] {
        for old in [false, true] {
            let f = fx();
            let folders = ["1", "2"].map(|month| {
                let folder = f.src.join(month).join("photos");
                std::fs::create_dir_all(folder.join("deep")).unwrap();
                std::fs::write(folder.join("a.jpg"), month).unwrap();
                std::fs::write(folder.join("deep").join("b.jpg"), month).unwrap();
                folder
            });
            let photos = f.dst.join("photos");
            if old {
                std::fs::create_dir(&photos).unwrap();
                std::fs::write(photos.join("a.jpg"), "old").unwrap();
            }
            let job = spec(mode, &folders, &f.dst, with(ConflictPolicy::Overwrite));
            let r = run_os(&job, Os::Windows);
            let what = format!("{mode:?}, an old one: {old}");
            assert_eq!(
                (r.outcome, r.failures.len()),
                (Outcome::Completed, 0),
                "{what}"
            );
            for (first, second) in [("a.jpg", "a (2).jpg"), ("deep/b.jpg", "deep/b (2).jpg")] {
                assert_eq!(read(&photos.join(first)), "1", "{what}");
                assert_eq!(read(&photos.join(second)), "2", "{what}");
            }
        }
    }
}

/// An answer for all the conflicts was given about an item that was there before; a question about
/// the two items themselves is answered for them.
#[test]
fn an_overwrite_for_all_does_not_reach_the_items_of_the_job() {
    let moved = |f: &Fx| {
        let files = two_reports(f);
        spec(
            TransferMode::Move,
            &files,
            &f.dst,
            with(ConflictPolicy::Ask),
        )
    };
    let f = fx();
    let job = moved(&f);
    std::fs::write(f.dst.join("report.txt"), "old").unwrap();
    let all = ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::Overwrite));
    let r = run_on(&job, &Vfs::with_local(), &all);
    assert_eq!((r.outcome, all.calls().len()), (Outcome::Completed, 1));
    assert_eq!(read(&f.dst.join("report.txt")), "1");
    assert_eq!(r.outputs.len(), 2);
    assert_eq!(read(r.outputs[1].as_local().unwrap()), "2");

    let f = fx();
    let job = moved(&f);
    let this = ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Overwrite));
    let r = run_on(&job, &Vfs::with_local(), &this);
    assert_eq!((r.outcome, this.calls().len()), (Outcome::Completed, 1));
    assert_eq!(read(&f.dst.join("report.txt")), "2");
}

/// Two names in one folder that differ in case alone are one on a disk that does not tell case apart.
#[test]
fn a_retry_asks_too_when_two_names_differ_in_case_alone() {
    if NameFolding::of(Os::CURRENT).ignores_case() {
        return;
    }
    for (disk, policy) in [
        ("NTFS", ConflictPolicy::Ask),
        ("ext4", ConflictPolicy::Overwrite),
    ] {
        let f = fx();
        write_tree(&f.src, &[("both/a.txt", "small"), ("both/A.txt", "large")]);
        let faults = vec![
            Fault::FsName(disk.to_owned()),
            Fault::CrossDevice,
            Fault::OtherVolume { under: v(&f.dst) },
            Fault::FailRead {
                name: "A.txt".into(),
            },
        ];
        let faulty = FaultyProvider::local(faults);
        let options = with(ConflictPolicy::Overwrite);
        let job = spec(TransferMode::Move, &[f.src.join("both")], &f.dst, options);
        let go_on = ScriptedResolver::new().on_preflight(PreflightAnswer::Proceed);
        let report = run_on(&job, &faulty.vfs(), &go_on);
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        let Some(JobSpec::Transfer(retry)) = report.retry_spec() else {
            panic!("{report:?}")
        };
        assert_eq!(retry.options.conflict, policy, "{disk}");
    }
}

/// A job that does part of such a job again cannot tell what that one put at the target from what
/// was there before: it asks.
#[test]
fn a_retry_of_two_items_of_one_name_asks_before_it_overwrites() {
    let f = fx();
    let files = two_reports(&f);
    let policy_of = |job: Option<JobSpec>| match job {
        Some(JobSpec::Transfer(spec)) => spec.options.conflict,
        other => panic!("{other:?}"),
    };
    let retried = |job: &JobSpec| {
        let JobSpec::Transfer(transfer) = job else {
            panic!("{job:?}")
        };
        let item = transfer.items.last().unwrap();
        let failed = ItemFailure {
            source: Some(item.source.clone()),
            target: Some(item.target.clone()),
            stage: Stage::Read,
            kind: ErrorKind::PermissionDenied,
            message: String::new(),
            reason: None,
        };
        policy_of(rf_jobs::retry_spec(job, &[failed]))
    };
    let of = |files: &[PathBuf], policy| spec(TransferMode::Move, files, &f.dst, with(policy));
    for policy in OVERWRITING {
        let two = of(&files, policy);
        assert_eq!(retried(&two), ConflictPolicy::Ask);
        assert_eq!(policy_of(Some(two.resumed())), ConflictPolicy::Ask);
        // One item of a name: the policy stays.
        let one = of(&files[..1], policy);
        assert_eq!(retried(&one), policy);
        assert_eq!(policy_of(Some(one.resumed())), policy);
    }
    let skip = of(&files, ConflictPolicy::Skip);
    assert_eq!(policy_of(Some(skip.resumed())), ConflictPolicy::Skip);
}
