use std::path::{Path, PathBuf};

use rf_core::identity;

#[test]
fn identity_values() {
    assert_eq!(identity::DISPLAY_NAME, "Raccoon Finder");
    assert_eq!(identity::DATA_DIR_NAME, "RaccoonFinder");
    assert_eq!(identity::BUNDLE_ID, "io.github.doguri25.RaccoonFinder");
    assert_eq!(identity::AUMID, "io.github.doguri25.RaccoonFinder");
    assert_eq!(
        identity::RUNNING_MUTEX,
        "io.github.doguri25.RaccoonFinder.running"
    );
    assert_eq!(identity::SECRET_PREFIX, "io.github.doguri25.RaccoonFinder.");
    // PRD Q1 settled the app's spelling; the repository kept its name.
    assert_eq!(identity::REPOSITORY, "doguri25/Racoon-Finder");
    assert_eq!(identity::URL_SCHEME, "raccoonfinder");
    assert_eq!(identity::TEMP_PREFIX, "RaccoonFinder-");
    assert_eq!(identity::PORTABLE_MARKER, "portable");
    assert_eq!(identity::PORTABLE_DATA_DIR, "data");
    assert_eq!(identity::VERSION, env!("CARGO_PKG_VERSION"));
}

/// The names up to 0.7.1, by which an earlier install is found.
#[test]
fn earlier_identity_values() {
    assert_eq!(identity::EARLIER_DISPLAY_NAME, "Racoon Finder");
    assert_eq!(identity::EARLIER_DATA_DIR_NAME, "RacoonFinder");
    assert_eq!(
        identity::EARLIER_BUNDLE_ID,
        "io.github.doguri25.RacoonFinder"
    );
    assert_eq!(
        identity::EARLIER_RUNNING_MUTEX,
        "io.github.doguri25.RacoonFinder.running"
    );
    assert_eq!(identity::EARLIER_TEMP_PREFIX, "RacoonFinder-");
}

/// The repository the updates come from is the one the workspace names.
#[test]
fn the_update_repository_is_the_workspace_repository() {
    assert_eq!(
        env!("CARGO_PKG_REPOSITORY"),
        format!("https://github.com/{}", identity::REPOSITORY)
    );
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd {
        let p = e.unwrap().path();
        if p.file_name().is_some_and(|n| n == "target") {
            continue;
        }
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Only `identity.rs` may spell the product's name, as it is or as it was up to 0.7.1: other code
/// takes it from the constants, so a rename (PRD Q1) is a one-file change.
#[test]
fn product_name_appears_only_in_identity_module() {
    let core = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = core.parent().unwrap().parent().unwrap();
    let allowed = [
        core.join("src").join("identity.rs"),
        core.join("tests").join("identity.rs"),
    ];
    let needles: Vec<String> = [identity::DISPLAY_NAME, identity::EARLIER_DISPLAY_NAME]
        .iter()
        .map(|name| name.split(' ').next().unwrap().to_lowercase())
        .collect();
    // Neither name is a part of the other, so each is looked for on its own.
    assert_eq!(needles, ["raccoon", "racoon"]);
    let mut files = Vec::new();
    rust_files(&workspace.join("crates"), &mut files);
    rust_files(&workspace.join("apps"), &mut files);
    assert!(
        files.contains(&allowed[0]),
        "scan did not reach identity.rs: {files:?}"
    );
    let offenders: Vec<_> = files
        .iter()
        .filter(|f| !allowed.contains(f))
        .filter(|f| {
            let text = std::fs::read_to_string(f).unwrap().to_lowercase();
            needles.iter().any(|needle| text.contains(needle.as_str()))
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "product name outside identity.rs: {offenders:?}"
    );
}
