#![allow(
    clippy::many_single_char_names,
    reason = "short fixture names in tests"
)]

use std::collections::BTreeSet;
use std::ffi::OsString;

use rf_core::{ErrorKind, Scheme, VPath};
use rf_jobs::{
    ConflictPolicy, CreateKind, DeleteMethod, DeleteSpec, ErrorPolicy, JobId, JobKind, JobSpec,
    SymlinkMode, TransferItem, TransferMode, TransferOptions, TransferSpec, Verify,
};

fn root() -> VPath {
    VPath::local(if cfg!(windows) { r"C:\" } else { "/" }).unwrap()
}

fn at(parts: &[&str]) -> VPath {
    parts.iter().fold(root(), |p, n| p.join(n).unwrap())
}

#[test]
fn job_ids_are_unique_and_hex() {
    let ids: BTreeSet<JobId> = (0..1_000).map(|_| JobId::generate()).collect();
    assert_eq!(ids.len(), 1_000);
    assert_eq!(JobId(0xab).to_string(), "00000000000000ab");
    assert_eq!(JobId::from_hex("00000000000000ab"), Some(JobId(0xab)));
    assert_eq!(JobId::from_hex("ab"), None);
    assert_eq!(JobId::from_hex("+0000000000000ab"), None);
    assert_eq!(JobId::from_hex("zz000000000000ab"), None);
}

#[test]
fn from_hex_accepts_only_what_display_writes() {
    for id in [0, 0xab, 0xdead_beef_cafe_f00d, u64::MAX] {
        assert_eq!(JobId::from_hex(&JobId(id).to_string()), Some(JobId(id)));
    }
    // Display writes lower-case digits, so an upper-case or mixed spelling is another name.
    assert_eq!(JobId::from_hex("00000000000000AB"), None);
    assert_eq!(JobId::from_hex("00000000000000aB"), None);
    assert_eq!(JobId::from_hex("DEADBEEFCAFEF00D"), None);
    assert_eq!(JobId::from_hex(""), None);
    assert_eq!(JobId::from_hex("00000000000000abc"), None);
    // Sixteen bytes long, but two of them are one Arabic-Indic digit.
    assert_eq!("0000000000000٣b".len(), 16);
    assert_eq!(JobId::from_hex("0000000000000٣b"), None);
}

#[test]
fn defaults_follow_the_prd() {
    let o = TransferOptions::default();
    assert_eq!(
        (o.conflict, o.errors, o.symlinks),
        (
            ConflictPolicy::Ask,
            ErrorPolicy::Continue,
            SymlinkMode::CopyLink
        )
    );
}

#[test]
fn into_dir_targets_each_source_by_name() {
    let sources = [at(&["a", "x.txt"]), at(&["b", "dir"])];
    let spec = TransferSpec::into_dir(
        TransferMode::Move,
        &sources,
        &at(&["dst"]),
        TransferOptions::default(),
    )
    .unwrap();
    assert_eq!(
        spec.items,
        [
            TransferItem {
                source: at(&["a", "x.txt"]),
                target: at(&["dst", "x.txt"])
            },
            TransferItem {
                source: at(&["b", "dir"]),
                target: at(&["dst", "dir"])
            },
        ]
    );
    assert_eq!(JobSpec::Transfer(spec).kind(), JobKind::Move);
}

#[test]
fn into_dir_refuses_volume_roots() {
    let err = TransferSpec::into_dir(
        TransferMode::Copy,
        &[root()],
        &at(&["dst"]),
        TransferOptions::default(),
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    let want = format!("not supported: cannot transfer a volume root: {}", root());
    assert_eq!(err.to_string(), want);
}

/// A name a local file system holds but a remote address cannot: the join fails, and the
/// error says which name.
#[cfg(unix)]
#[test]
fn into_dir_gives_the_join_error_for_a_name_the_target_cannot_hold() {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"\xff.txt");
    let source = VPath::local(std::path::Path::new("/a").join(name)).unwrap();
    let remote = VPath::new(Scheme::Remote, "p", &["dst"]).unwrap();
    let err = TransferSpec::into_dir(
        TransferMode::Copy,
        &[source],
        &remote,
        TransferOptions::default(),
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidPath);
    assert_eq!(err.to_string(), "invalid name `\u{fffd}.txt`");
}

#[test]
fn kinds_and_journaling() {
    let del = JobSpec::Delete(DeleteSpec {
        paths: vec![at(&["x"])],
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    let ren = JobSpec::Rename {
        from: at(&["a"]),
        to: at(&["b"]),
    };
    let mk = JobSpec::Create {
        parent: root(),
        name: OsString::from("새 폴더"),
        kind: CreateKind::Dir,
    };
    let copy = JobSpec::Transfer(TransferSpec {
        mode: TransferMode::Copy,
        items: vec![],
        options: TransferOptions::default(),
        retried: false,
        to_open: false,
        resumes: None,
    });
    assert_eq!(
        [del.kind(), ren.kind(), mk.kind(), copy.kind()],
        [
            JobKind::Delete,
            JobKind::Rename,
            JobKind::Create,
            JobKind::Copy
        ]
    );
    assert_eq!(
        [
            del.journaled(),
            ren.journaled(),
            mk.journaled(),
            copy.journaled()
        ],
        [true, false, false, true]
    );
}

#[test]
fn a_copy_to_open_follows_links_and_is_not_journaled() {
    let spec = TransferSpec::copy_to_open(&at(&["a", "x.txt"]), &at(&["dst"])).unwrap();
    assert_eq!(spec.items[0].target, at(&["dst", "x.txt"]));
    assert_eq!(
        (spec.mode, spec.options.symlinks, spec.to_open),
        (TransferMode::Copy, SymlinkMode::Follow, true)
    );
    let job = JobSpec::Transfer(spec);
    assert_eq!((job.kind(), job.journaled()), (JobKind::Copy, false));
    let json = serde_json::to_string(&job).unwrap();
    assert!(json.contains(r#""to_open":true"#), "{json}");
    assert_eq!(serde_json::from_str::<JobSpec>(&json).unwrap(), job);
}

#[test]
fn specs_roundtrip_through_json() {
    let opts = TransferOptions {
        conflict: ConflictPolicy::OverwriteIfNewer,
        errors: ErrorPolicy::Ask,
        symlinks: SymlinkMode::Follow,
        verify: Verify::Sha256,
        compose: true,
    };
    let specs = [
        JobSpec::Transfer(
            TransferSpec::into_dir(
                TransferMode::Copy,
                &[at(&["한글 100%.txt"])],
                &at(&["dst"]),
                opts,
            )
            .unwrap(),
        ),
        JobSpec::Delete(DeleteSpec {
            paths: vec![VPath::new(Scheme::Remote, "p", &["x"]).unwrap()],
            method: DeleteMethod::Permanent,
            errors: ErrorPolicy::Abort,
            retried: false,
        }),
        JobSpec::Create {
            parent: root(),
            name: OsString::from("🦝"),
            kind: CreateKind::File,
        },
    ];
    for spec in specs {
        let json = serde_json::to_string(&spec).unwrap();
        assert_eq!(
            serde_json::from_str::<JobSpec>(&json).unwrap(),
            spec,
            "{json}"
        );
    }
}
