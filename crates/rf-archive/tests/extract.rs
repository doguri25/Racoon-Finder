//! Jobs that take items out of an archive somebody else made: its passwords, and what it may do to
//! the folder it is unpacked to.

mod common;

use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::Arc;

use common::{at, data, provider, put};
use rf_archive::ArchiveProvider;
use rf_core::{ErrorKind, VPath};
use rf_jobs::testkit::{ResolverCall, ScriptedResolver, temp_files, tree};
use rf_jobs::{
    ConflictPolicy, ErrorPolicy, ExecEnv, FailureReason, IssueKind, JobId, JobReport, JobSpec,
    NonInteractive, Outcome, PasswordAsk, PreflightAnswer, Resolver, TransferItem, TransferMode,
    TransferOptions, TransferSpec, execute,
};
use rf_vfs::{Provider as _, Vfs};
use tar::{Builder, EntryType, Header};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{AesMode, ZipWriter};

/// A folder with an archive in it, and an empty one to unpack it to.
struct Bench {
    archives: TempDir,
    out: TempDir,
    provider: Arc<ArchiveProvider>,
    root: VPath,
}

impl Bench {
    fn new(name: &str, bytes: &[u8]) -> Bench {
        let archives = tempfile::tempdir().expect("a folder");
        Bench {
            root: put(archives.path(), name, bytes),
            provider: Arc::new(provider(archives.path())),
            out: tempfile::tempdir().expect("a folder"),
            archives,
        }
    }

    fn vfs(&self) -> Vfs {
        let mut vfs = Vfs::with_local();
        vfs.register(self.provider.clone());
        vfs
    }

    fn spec(&self, items: &[&str], to: &Path, options: TransferOptions) -> JobSpec {
        let items: Vec<VPath> = items.iter().map(|item| at(&self.root, item)).collect();
        let to = VPath::local(to).expect("a path");
        let spec = TransferSpec::into_dir(TransferMode::Copy, &items, &to, options);
        JobSpec::Transfer(spec.expect("a job"))
    }

    /// All of the archive into the folder `name`.
    fn whole(&self, name: &str) -> JobSpec {
        let item = TransferItem {
            source: self.root.clone(),
            target: VPath::local(self.out.path().join(name)).expect("a path"),
        };
        JobSpec::Transfer(TransferSpec::copies(vec![item], TransferOptions::default()))
    }

    fn run(&self, spec: &JobSpec, resolver: &dyn Resolver) -> JobReport {
        execute(
            JobId::generate(),
            spec,
            &ExecEnv::new(&self.vfs(), resolver),
        )
    }

    fn unpack_with(
        &self,
        items: &[&str],
        options: TransferOptions,
        resolver: &dyn Resolver,
    ) -> JobReport {
        self.run(&self.spec(items, self.out.path(), options), resolver)
    }

    fn unpack(&self, items: &[&str], resolver: &dyn Resolver) -> JobReport {
        self.unpack_with(items, TransferOptions::default(), resolver)
    }

    fn file(&self) -> VPath {
        self.root.holder().expect("the archive")
    }

    fn forget(&self) {
        self.provider.forget(&self.root);
    }

    fn asks(&self, wrong: bool) -> ResolverCall {
        ResolverCall::Password(PasswordAsk {
            archive: self.file(),
            wrong,
        })
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.out.path().join(name)).expect("unpacked")
    }

    fn out(&self) -> Vec<String> {
        tree(self.out.path()).into_keys().collect()
    }
}

/// Items by name: what is in it, and whether it is locked with `가나다`.
fn zip_of(items: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, bytes, locked) in items {
        let mut options = SimpleFileOptions::default();
        if locked {
            options = options.with_aes_encryption(AesMode::Aes256, "가나다");
        }
        zip.start_file(name, options).expect("started");
        zip.write_all(bytes).expect("written");
    }
    zip.finish().expect("made").into_inner()
}

fn locked() -> Bench {
    let items: [(&str, &[u8], bool); 4] = [
        ("docs/a", b"a", true),
        ("docs/b", b"b", true),
        ("open", b"open", false),
        ("c", b"c", true),
    ];
    Bench::new("a.zip", &zip_of(&items))
}

const LOCKED: [&str; 3] = ["docs", "open", "c"];

#[test]
fn a_wrong_password_asks_again_and_a_right_one_goes_on() {
    let bench = locked();
    let resolver = ScriptedResolver::new()
        .on_password(Some("x"))
        .on_password(Some(""))
        .on_password(Some("가나다"));
    let report = bench.unpack(&LOCKED, &resolver);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let asked = [bench.asks(false), bench.asks(true), bench.asks(true)];
    assert_eq!(resolver.calls(), asked);
    for (name, bytes) in [
        ("docs/a", "a"),
        ("docs/b", "b"),
        ("open", "open"),
        ("c", "c"),
    ] {
        assert_eq!(bench.read(name), bytes.as_bytes(), "{name}");
    }
}

#[test]
fn no_password_fails_the_locked_items_and_asks_once() {
    let bench = locked();
    for (errors, outcome) in [
        (ErrorPolicy::Ask, Outcome::CompletedWithErrors),
        (ErrorPolicy::Continue, Outcome::CompletedWithErrors),
        (ErrorPolicy::Abort, Outcome::Aborted),
    ] {
        // One that is wrong before none comes is no other failure.
        let resolver = ScriptedResolver::new()
            .on_password(Some("x"))
            .on_password(None);
        let options = TransferOptions {
            errors,
            conflict: ConflictPolicy::Overwrite,
            ..TransferOptions::default()
        };
        let report = bench.unpack_with(&LOCKED, options, &resolver);
        assert_eq!(report.outcome, outcome, "{errors:?}");
        assert_eq!(resolver.calls(), [bench.asks(false), bench.asks(true)]);
        let kinds: Vec<_> = report.failures.iter().map(|failure| failure.kind).collect();
        let failed = if errors == ErrorPolicy::Abort { 1 } else { 3 };
        assert_eq!(kinds, vec![ErrorKind::PasswordNeeded; failed], "{errors:?}");
        assert_eq!(temp_files(bench.out.path()), Vec::<String>::new());
        if errors != ErrorPolicy::Abort {
            assert_eq!(bench.out(), ["docs", "open"]);
        }
    }
}

/// The archive's provider knows it from then on, until it is told to forget.
#[test]
fn a_right_password_is_not_asked_for_again() {
    let bench = locked();
    let resolver = ScriptedResolver::new().on_password(Some("가나다"));
    let report = bench.unpack(&["c"], &resolver);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let report = bench.unpack(&["docs"], &ScriptedResolver::new());
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);

    let options = TransferOptions {
        conflict: ConflictPolicy::Overwrite,
        ..TransferOptions::default()
    };
    bench.forget();
    let resolver = ScriptedResolver::new().on_password(None);
    let report = bench.unpack_with(&["docs"], options, &resolver);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(resolver.calls(), [bench.asks(false)]);
}

/// Of one stream, where the job is already on its way through it when the password comes.
#[test]
fn a_solid_archive_goes_on_with_the_password_it_was_given() {
    let letters = ["a.txt", "b.txt", "c.txt", "d.txt"];
    let docs = ["one.txt", "docs", "calls.exe"];
    for (name, word, items) in [
        ("rar/rar5_solid_encrypted.rar", "password", &letters[..]),
        ("rar/rar4_solid_encrypted.rar", "password", &letters),
        ("7z/locked.7z", "secret", &docs),
    ] {
        let bytes = std::fs::read(data(name)).expect("it comes with the tests");
        let bench = Bench::new(name.rsplit('/').next().expect("a name"), &bytes);
        let resolver = ScriptedResolver::new()
            .on_password(Some("other"))
            .on_password(Some(word));
        let report = bench.unpack(items, &resolver);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(resolver.calls(), [bench.asks(false), bench.asks(true)]);
        if word == "password" {
            assert_eq!(bench.read("d.txt"), b"This is from d.txt");
        } else {
            assert_eq!(bench.out().len(), 6, "{:?}", bench.out());
        }
    }
}

/// Of two archives, one in the other, the one that is locked is asked for.
#[test]
fn an_archive_in_an_archive_asks_for_the_one_that_is_locked() {
    for outer in [true, false] {
        let inner = zip_of(&[("a", b"a", !outer)]);
        let bench = Bench::new("a.zip", &zip_of(&[("in.zip", &inner, outer)]));
        let inner = at(&bench.root, "in.zip");
        let archive = if outer { bench.file() } else { inner.clone() };
        let inside = Bench {
            root: VPath::archive(&inner),
            ..bench
        };
        let resolver = ScriptedResolver::new()
            .on_password(Some("x"))
            .on_password(Some("가나다"));
        let report = inside.unpack(&["a"], &resolver);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        let ask = |wrong| {
            let archive = archive.clone();
            ResolverCall::Password(PasswordAsk { archive, wrong })
        };
        assert_eq!(resolver.calls(), [ask(false), ask(true)], "{outer}");
        assert_eq!(inside.read("a"), b"a");
    }
}

/// A whole archive is a folder without a name of its own.
#[test]
fn a_whole_archive_goes_into_a_new_folder() {
    let bench = locked();
    let resolver = ScriptedResolver::new().on_password(Some("가나다"));
    let report = bench.run(&bench.whole("새 폴더"), &resolver);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let made = ["", "/c", "/docs", "/docs/a", "/docs/b", "/open"];
    assert_eq!(bench.out(), made.map(|name| format!("새 폴더{name}")));
    assert_eq!(bench.read("새 폴더/docs/b"), b"b");
    let folder = VPath::local(bench.out.path().join("새 폴더")).expect("a path");
    assert_eq!(report.outputs, [folder]);

    // One that is no archive says so, and leaves no folder.
    let bench = Bench::new("a.zip", b"no zip at all");
    let report = bench.run(&bench.whole("b"), &NonInteractive);
    assert_eq!(report.failures.len(), 1, "{report:?}");
    assert_eq!(bench.out(), Vec::<String>::new());
}

/// The archive says of its items that they are larger than they are: what is asked is what it says.
#[test]
fn an_archive_that_swells_asks_before_it_starts() {
    let item = |len: usize| {
        let mut zip = zip_of(&[("large/a", b"a", false), ("large/b", b"b", false)]);
        for at in 0..zip.len() - 28 {
            if zip[at..].starts_with(b"PK\x01\x02") {
                let len = u32::try_from(len).expect("small").to_le_bytes();
                zip[at + 24..at + 28].copy_from_slice(&len);
            }
        }
        Bench::new("a.zip", &zip)
    };
    let swells = |report: &JobReport| {
        let mut issues = report.issues.iter();
        issues
            .find(|issue| matches!(issue.kind, IssueKind::Inflates { .. }))
            .cloned()
    };
    // Together they are over a gigabyte, neither is alone.
    let bench = item(600 << 20);
    let options = TransferOptions::default();
    for spec in [
        bench.spec(&["large"], bench.out.path(), options),
        bench.whole("a"),
    ] {
        let resolver = ScriptedResolver::new().on_preflight(PreflightAnswer::Cancel);
        let report = bench.run(&spec, &resolver);
        assert_eq!(report.outcome, Outcome::Cancelled);
        let issue = swells(&report).expect("it swells");
        let len = std::fs::metadata(bench.archives.path().join("a.zip")).expect("there");
        assert_eq!(issue.target, bench.file());
        assert_eq!(
            issue.kind,
            IssueKind::Inflates {
                packed: len.len(),
                size: 1200 << 20
            }
        );
        assert_eq!(bench.out(), Vec::<String>::new());
    }

    let bench = item(500 << 20);
    let report = bench.unpack(&["large"], &NonInteractive);
    assert_eq!(swells(&report), None);
}

/// A tar of links by name and target, and of files, which have no target.
fn tar_of(items: &[(&str, Option<&str>)]) -> Vec<u8> {
    let mut tar = Builder::new(Vec::new());
    for &(name, target) in items {
        let mut header = Header::new_gnu();
        header.set_mode(0o644);
        if let Some(target) = target {
            header.set_entry_type(EntryType::Symlink);
            header.set_size(0);
            // As it is: the methods of the crate would make it tidy.
            let place = &mut header.as_gnu_mut().expect("of GNU").linkname;
            place[..target.len()].copy_from_slice(target.as_bytes());
            tar.append_data(&mut header, name, &[][..]).expect("added");
        } else {
            header.set_size(name.len() as u64);
            tar.append_data(&mut header, name, name.as_bytes())
                .expect("added");
        }
    }
    tar.into_inner().expect("a tar")
}

#[test]
fn a_link_that_leads_out_is_not_made() {
    let targets = [
        "/etc",
        "/",
        "..",
        "../..",
        "../../x",
        "a/..",
        "a/../..",
        "./../../a",
        "../a/../../..",
    ];
    for target in targets {
        let items = [("top", Some(target)), ("docs/deep/a", None)];
        let bench = Bench::new("a.tar", &tar_of(&items));
        let resolver = ScriptedResolver::new();
        let options = TransferOptions {
            errors: ErrorPolicy::Continue,
            ..TransferOptions::default()
        };
        let report = bench.unpack_with(&["top", "docs"], options, &resolver);
        assert_eq!(report.outcome, Outcome::CompletedWithErrors, "{target}");
        let failed = &report.failures[0];
        assert_eq!(failed.reason, Some(FailureReason::UnsafeLink), "{target}");
        assert_eq!(
            bench.out(),
            ["docs", "docs/deep", "docs/deep/a"],
            "{target}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_stays_inside_is_made() {
    let items = [
        ("docs/a", Some("b")),
        ("docs/b", None),
        ("docs/up", Some("../docs/b")),
        ("docs/deep/up", Some("../.././docs/b")),
        ("docs/deep/out", Some("../../../b")),
        ("gone", Some("docs/none")),
    ];
    let bench = Bench::new("a.tar", &tar_of(&items));
    let options = TransferOptions {
        errors: ErrorPolicy::Continue,
        ..TransferOptions::default()
    };
    let report = bench.unpack_with(&["docs", "gone"], options, &NonInteractive);
    let failed: Vec<_> = report
        .failures
        .iter()
        .map(|failure| failure.source.clone().expect("a source"))
        .collect();
    assert_eq!(failed, [at(&bench.root, "docs/deep/out")]);
    for (name, target) in &items {
        let link = std::fs::read_link(bench.out.path().join(name)).ok();
        let target = target.filter(|_| *name != "docs/deep/out");
        assert_eq!(link, target.map(Into::into), "{name}");
    }
}

/// A link of the archive, or one that was there before, never takes a file to where it leads.
#[cfg(unix)]
#[test]
fn nothing_is_written_through_a_link_that_was_there() {
    let away = tempfile::tempdir().expect("a folder");
    std::fs::write(away.path().join("a"), "mine").expect("written");
    let items = [("docs/a", None), ("docs/b", None), ("a", None)];
    for conflict in [
        ConflictPolicy::Overwrite,
        ConflictPolicy::OverwriteIfNewer,
        ConflictPolicy::OverwriteIfSizeDiffers,
        ConflictPolicy::AutoRename,
        ConflictPolicy::Skip,
    ] {
        let bench = Bench::new("a.tar", &tar_of(&items));
        let there = bench.out.path();
        std::os::unix::fs::symlink(away.path(), there.join("docs")).expect("linked");
        std::os::unix::fs::symlink(away.path().join("a"), there.join("a")).expect("linked");
        let options = TransferOptions {
            conflict,
            errors: ErrorPolicy::Continue,
            ..TransferOptions::default()
        };
        bench.unpack_with(&["docs", "a"], options, &NonInteractive);
        assert_eq!(tree(away.path()).len(), 1, "{conflict:?}");
        let mine = std::fs::read(away.path().join("a")).expect("there");
        assert_eq!(mine, b"mine", "{conflict:?}");
    }

    // An archive that has a link and then something below it.
    let away = away.path().to_str().expect("text");
    let items = [("x", Some(away)), ("x/evil", None)];
    let bench = Bench::new("a.tar", &tar_of(&items));
    bench.unpack(&["x"], &ScriptedResolver::new());
    assert_eq!(tree(Path::new(away)).len(), 1);
}

#[cfg(unix)]
#[test]
fn the_program_bit_comes_along_and_setuid_does_not() {
    use std::os::unix::fs::PermissionsExt;

    let mut tar = Builder::new(Vec::new());
    let mut add = |name: &str, kind: EntryType, mode: u32| {
        let mut header = Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(mode);
        header.set_size(0);
        tar.append_data(&mut header, name, &[][..]).expect("added");
    };
    add("closed", EntryType::Directory, 0o2500);
    add("closed/run", EntryType::Regular, 0o4755);
    add("closed/all", EntryType::Regular, 0o777);
    add("closed/mine", EntryType::Regular, 0o700);
    add("closed/plain", EntryType::Regular, 0o644);
    add("closed/none", EntryType::Regular, 0);
    let bench = Bench::new("a.tar", &tar.into_inner().expect("a tar"));
    let report = bench.unpack(&["closed"], &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(report.warnings, []);
    let mode = |path: &Path| {
        let meta = std::fs::metadata(path).expect("there");
        meta.permissions().mode() & 0o7777
    };
    // What the system gives a new file is what there is to give.
    let new = bench.archives.path().join("new");
    std::fs::write(&new, "").expect("written");
    let new = mode(&new);
    let run = new | (new & 0o444) >> 2;
    let out = bench.out.path().join("closed");
    assert_eq!(mode(&out) & 0o777, 0o700, "a folder can be used");
    for (name, expected) in [
        ("run", run),
        ("all", run),
        ("mine", 0o700),
        ("plain", new),
        ("none", new),
    ] {
        assert_eq!(mode(&out.join(name)), expected, "{name}");
    }
}

/// What came from the internet says so, and so does what was in it: also when that was in another
/// archive in it.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_mark_of_the_web_comes_along() {
    use rf_platform::{origin_mark, put_origin_mark};

    let mark: &[u8] = if cfg!(windows) {
        b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/\r\n"
    } else {
        b"0083;65e71a2b;Browser;8B5C0E0A-3C57-4F0B-9E0A-0123456789AB"
    };
    let inner = zip_of(&[("deep", b"deep", false)]);
    let items: [(&str, &[u8], bool); 2] = [("docs/a", b"a", false), ("in.zip", &inner, false)];
    let bench = Bench::new("a.zip", &zip_of(&items));
    put_origin_mark(&bench.file(), mark).expect("marked");
    let marks = |name: &str| {
        let path = VPath::local(bench.out.path().join(name)).expect("a path");
        origin_mark(&path)
    };
    let report = bench.unpack(&["docs", "in.zip"], &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(report.warnings, []);
    let given = origin_mark(&bench.file()).expect("it has one");
    for name in ["docs/a", "in.zip"] {
        assert_eq!(marks(name).as_ref(), Some(&given), "{name}");
    }
    let inside = Bench {
        root: VPath::archive(&at(&bench.root, "in.zip")),
        ..bench
    };
    let report = inside.unpack(&["deep"], &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let deep = VPath::local(inside.out.path().join("deep")).expect("a path");
    assert_eq!(origin_mark(&deep), Some(given));
}

/// An archive that has an item of its own name stays: it is still read.
#[test]
fn an_item_does_not_replace_the_archive_it_is_in() {
    let inner = zip_of(&[("a.zip", b"deep", false), ("b", b"b", false)]);
    let items: [(&str, &[u8], bool); 3] = [
        ("A.zip", b"other", false),
        ("a.zip", &inner, false),
        ("b", b"b", false),
    ];
    let bytes = zip_of(&items);
    let bench = Bench::new("a.zip", &bytes);
    let options = TransferOptions {
        conflict: ConflictPolicy::Overwrite,
        ..TransferOptions::default()
    };
    let here = bench.archives.path().to_path_buf();
    let run = |bench: &Bench, items: &[&str]| {
        let spec = bench.spec(items, &here, options);
        let report = execute(
            JobId::generate(),
            &spec,
            &ExecEnv::new(&bench.vfs(), &NonInteractive),
        );
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(std::fs::read(here.join("a.zip")).expect("there"), bytes);
        report
    };
    let report = run(&bench, &["a.zip", "b"]);
    let copy = report.outputs[0].as_local().expect("a file");
    assert_eq!(std::fs::read(copy).expect("there"), inner);
    // Nor the one that has that archive in it.
    let inside = Bench {
        root: VPath::archive(&at(&bench.root, "a.zip")),
        archives: tempfile::tempdir().expect("a folder"),
        out: tempfile::tempdir().expect("a folder"),
        provider: bench.provider.clone(),
    };
    run(&inside, &["a.zip", "b"]);
}

/// With a trash of its own: the user's stays as it is.
#[cfg(unix)]
#[test]
fn an_undo_takes_back_what_was_unpacked() {
    use std::time::Duration;

    use common::noise;
    use rf_jobs::testkit::{Fault, FaultyProvider, wait_finished};
    use rf_jobs::{EngineConfig, JobEngine};

    const WAIT: Duration = Duration::from_secs(20);

    let noise = noise(300_000);
    let items: [(&str, &[u8], bool); 3] = [
        ("docs/a", &noise, false),
        ("docs/deep/b", b"b", false),
        ("c", b"c", false),
    ];
    let bytes = zip_of(&items);
    let bench = Bench::new("a.zip", &bytes);
    let bin = tempfile::tempdir().expect("a folder");
    let root = bin.path().join("trash");
    let mut vfs = FaultyProvider::local(vec![Fault::TrashInto { root }]).vfs();
    vfs.register(bench.provider.clone());
    let config = EngineConfig::new(vfs, Arc::new(NonInteractive));
    let (engine, events) = JobEngine::start(config);
    let options = TransferOptions::default();
    for (spec, name) in [
        (
            bench.spec(&["docs", "c"], bench.out.path(), options),
            "docs/a",
        ),
        (bench.whole("새 폴더"), "새 폴더/docs/a"),
    ] {
        let id = engine.submit(spec);
        let report = wait_finished(&events, id, WAIT);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(bench.read(name), noise);
        let undone = engine.undo().expect("something to undo");
        let report = wait_finished(&events, undone, WAIT);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(bench.out(), Vec::<String>::new());
    }
    let archive = bench.archives.path().join("a.zip");
    assert_eq!(std::fs::read(archive).expect("there"), bytes);
    assert!(engine.shutdown(WAIT));
}
