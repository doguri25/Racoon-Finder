//! `rf-update` without the network: every download is a fake [`Fetch`] that serves bytes from a
//! map, and nothing runs curl.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use ed25519_dalek::Verifier;
use rf_core::identity::{DATA_DIR_NAME, REPOSITORY, VERSION};
use rf_update::{
    Entry, Fetch, MANIFEST_NAME, Manifest, PUBLIC_KEY, Release, SIGNATURE_NAME, Signed, Target,
    UpdateError, Version, check, check_with_key, curl_args, fetch_file, newest, package_for,
    parse_releases, releases_url,
};
use sha2::{Digest, Sha256};

const RELEASES: &[u8] = include_bytes!("fixtures/releases.json");
const UPDATE_KEY_PEM: &str = include_str!("../../../installer/update/update-key.pub.pem");
const TEST_KEY_PEM: &str = include_str!("fixtures/openssl/test-key.pub.pem");
const SIGNED: &[u8] = include_bytes!("fixtures/openssl/update.json");
const SIGNED_SIG: &[u8] = include_bytes!("fixtures/openssl/update.json.sig");
const OTHER_TAG: &[u8] = include_bytes!("fixtures/openssl/update-0.7.2.json");
const OTHER_TAG_SIG: &[u8] = include_bytes!("fixtures/openssl/update-0.7.2.json.sig");
const LOWER: &[u8] = include_bytes!("fixtures/openssl/update-0.6.0.json");
const LOWER_SIG: &[u8] = include_bytes!("fixtures/openssl/update-0.6.0.json.sig");

fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

// --- A small base64 decoder, for the keys' PEM files -------------------------------------------

fn base64(text: &str) -> Vec<u8> {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut bits, mut count) = (0_u32, 0_u32);
    for c in text
        .bytes()
        .filter(|c| !c.is_ascii_whitespace() && *c != b'=')
    {
        let digit = DIGITS.iter().position(|&d| d == c).expect("a base64 digit");
        bits = (bits << 6) | u32::try_from(digit).unwrap();
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from(bits >> count).unwrap());
            bits &= (1 << count) - 1;
        }
    }
    out
}

/// The raw ed25519 key of a PEM public key: the last 32 bytes of its DER, after the
/// `SubjectPublicKeyInfo` header that names ed25519 (OID 1.3.101.112).
fn pem_key(pem: &str) -> [u8; 32] {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = base64(&body);
    assert_eq!(
        der[..12],
        [
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00
        ]
    );
    der[12..].try_into().expect("32 bytes of key")
}

fn test_key() -> [u8; 32] {
    pem_key(TEST_KEY_PEM)
}

// --- A fake network ----------------------------------------------------------------------------

/// Serves bytes from a map and remembers what it was asked for, with each limit. Like curl, it
/// refuses a body over the limit, and `save` has written it by then.
#[derive(Default)]
struct FakeFetch {
    answers: HashMap<String, Result<Vec<u8>, UpdateError>>,
    asked: RefCell<Vec<(String, u64)>>,
    /// Serve whatever the size, as a server without `Content-Length` and a curl that does not
    /// stop would.
    ignore_max: bool,
}

impl FakeFetch {
    fn serve(mut self, url: &str, body: &[u8]) -> FakeFetch {
        self.answers.insert(url.to_owned(), Ok(body.to_vec()));
        self
    }

    fn fail(mut self, url: &str, error: UpdateError) -> FakeFetch {
        self.answers.insert(url.to_owned(), Err(error));
        self
    }

    fn answer(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError> {
        self.asked.borrow_mut().push((url.to_owned(), max));
        self.answers
            .get(url)
            .cloned()
            .unwrap_or_else(|| Err(UpdateError::Network(format!("404 {url}"))))
    }

    fn over(&self, body: &[u8], max: u64) -> bool {
        !self.ignore_max && body.len() as u64 > max
    }

    fn asked(&self) -> Vec<(String, u64)> {
        self.asked.borrow().clone()
    }
}

impl Fetch for FakeFetch {
    fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError> {
        let body = self.answer(url, max)?;
        if self.over(&body, max) {
            return Err(UpdateError::Network("over the limit".to_owned()));
        }
        Ok(body)
    }

    fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError> {
        let body = self.answer(url, max)?;
        std::fs::write(to, &body).unwrap();
        if self.over(&body, max) {
            return Err(UpdateError::Network("over the limit".to_owned()));
        }
        Ok(())
    }
}

fn fixture() -> Vec<Release> {
    parse_releases(RELEASES).unwrap()
}

fn release(tag: &str) -> Release {
    fixture().into_iter().find(|r| r.tag == tag).unwrap()
}

fn url_of(tag: &str, name: &str) -> String {
    release(tag).asset(name).unwrap().url.clone()
}

/// The fixture's release list, with `v0.7.1`'s files named `drop` taken out.
fn releases_without(drop: &[&str]) -> Vec<u8> {
    let mut list: serde_json::Value = serde_json::from_slice(RELEASES).unwrap();
    for release in list.as_array_mut().unwrap() {
        if release["tag_name"] == "v0.7.1" {
            let assets = release["assets"].as_array_mut().unwrap();
            assets.retain(|a| !drop.contains(&a["name"].as_str().unwrap()));
        }
    }
    serde_json::to_vec(&list).unwrap()
}

/// The fixture's list, and `v0.7.1`'s signed list and signature as given.
fn serving(list: &[u8], sig: &[u8]) -> FakeFetch {
    FakeFetch::default()
        .serve(&releases_url(), RELEASES)
        .serve(&url_of("v0.7.1", MANIFEST_NAME), list)
        .serve(&url_of("v0.7.1", SIGNATURE_NAME), sig)
}

// --- Versions ----------------------------------------------------------------------------------

#[test]
fn versions_are_three_numbers_with_an_optional_v() {
    assert_eq!(Version::parse("0.7.1"), Some(Version::new(0, 7, 1)));
    assert_eq!(Version::parse("v0.7.1"), Some(Version::new(0, 7, 1)));
    assert_eq!(Version::parse("v10.0.12"), Some(Version::new(10, 0, 12)));
    for text in [
        "",
        "v",
        "0.7",
        "0.7.1.2",
        "0.7.1-rc.1",
        "0.7.1+abc",
        "v0.7.2-rc.1",
        "V0.7.1",
        "vv0.7.1",
        " 0.7.1",
        "0.7.1\n",
        "0.07.1",
        "+0.7.1",
        "-1.0.0",
        "0..1",
        "0.7.x",
        "nightly",
        "99999999999999999999.0.0",
    ] {
        assert_eq!(Version::parse(text), None, "{text:?}");
    }
    assert_eq!(Version::new(0, 7, 1).to_string(), "0.7.1");
}

#[test]
fn versions_are_ordered_by_their_numbers() {
    let ordered = [
        "0.0.9", "0.6.0", "0.7.0", "0.7.1", "0.7.2", "0.7.10", "0.8.0", "0.10.0", "1.0.0",
    ];
    for pair in ordered.windows(2) {
        assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
    }
    assert_eq!(v("v1.2.3"), v("1.2.3"));
}

#[test]
fn this_build_has_a_version_the_updates_can_compare() {
    assert!(Version::parse(VERSION).is_some(), "{VERSION}");
}

// --- The release list --------------------------------------------------------------------------

#[test]
fn the_release_list_keeps_published_releases_with_a_version_tag() {
    let releases = fixture();
    let tags: Vec<_> = releases.iter().map(|r| r.tag.as_str()).collect();
    // The draft v0.8.0 and the tag v0.7.2-rc.1 are not releases the app updates to.
    assert_eq!(tags, ["v0.7.1", "v0.7.0"]);

    let signed = &releases[0];
    assert_eq!(signed.version, Version::new(0, 7, 1));
    assert_eq!(
        signed.page,
        format!("https://github.com/{REPOSITORY}/releases/tag/v0.7.1")
    );
    assert!(signed.prerelease);
    assert_eq!(signed.assets.len(), 9);
    let list = signed.asset(MANIFEST_NAME).unwrap();
    assert_eq!(
        list.url,
        format!("https://github.com/{REPOSITORY}/releases/download/v0.7.1/update.json")
    );
    assert_eq!(list.size, SIGNED.len() as u64);
    assert_eq!(signed.asset(SIGNATURE_NAME).unwrap().size, 64);

    assert!(!releases[1].prerelease);
    assert_eq!(releases[1].assets.len(), 7);
    assert_eq!(releases[1].asset(MANIFEST_NAME), None);
}

#[test]
fn the_newest_release_above_the_running_one_is_picked_pre_releases_included() {
    let releases = fixture();
    // v0.7.1 is a pre-release and v0.7.0 is not: the pre-release still wins.
    assert_eq!(newest(&releases, v("0.6.0")).unwrap().tag, "v0.7.1");
    assert_eq!(newest(&releases, v("0.7.0")).unwrap().tag, "v0.7.1");
    assert_eq!(newest(&releases, v("0.7.1")), None);
    assert_eq!(newest(&releases, v("0.9.0")), None);
    assert_eq!(newest(&[], v("0.6.0")), None);

    // Of two releases with one version, the first (GitHub's newest).
    let mut twice = releases.clone();
    let mut copy = twice[0].clone();
    copy.page.push_str("-again");
    twice.push(copy);
    assert_eq!(newest(&twice, v("0.6.0")).unwrap().page, releases[0].page);
}

#[test]
fn a_release_list_that_is_not_one_is_a_format_error() {
    for answer in [
        &b"not json"[..],
        br#"{"message":"API rate limit exceeded"}"#,
        br#"[{"tag_name":"v0.7.1","draft":false}]"#,
        b"",
    ] {
        assert!(
            matches!(parse_releases(answer), Err(UpdateError::Format(_))),
            "{}",
            String::from_utf8_lossy(answer)
        );
    }
    assert_eq!(parse_releases(b"[]"), Ok(vec![]));
}

/// The tags of the releases `parse_releases` keeps of a list with these tags and pages.
fn kept(releases: &[(&str, &str)]) -> Vec<String> {
    let list: Vec<_> = releases
        .iter()
        .map(|(tag, page)| {
            serde_json::json!({
                "tag_name": tag, "draft": false, "prerelease": true, "html_url": page, "assets": [],
            })
        })
        .collect();
    let answer = serde_json::to_vec(&list).unwrap();
    parse_releases(&answer)
        .unwrap()
        .into_iter()
        .map(|r| r.tag)
        .collect()
}

#[test]
fn only_a_tag_with_a_v_is_a_release() {
    let page = |tag: &str| format!("https://github.com/{REPOSITORY}/releases/tag/{tag}");
    let tags = kept(&[
        ("0.7.1", &page("0.7.1")),
        ("V0.7.1", &page("V0.7.1")),
        ("v0.7.0", &page("v0.7.0")),
    ]);
    assert_eq!(tags, ["v0.7.0"]);
}

#[test]
fn a_release_whose_page_is_not_a_github_release_page_is_left_out() {
    let ours = format!("https://github.com/{REPOSITORY}/releases/tag/v0.7.0");
    let tags = kept(&[
        ("v0.7.9", "file:///x"),
        ("v0.7.8", "https://x/"),
        (
            "v0.7.7",
            &format!("http://github.com/{REPOSITORY}/releases/tag/v0.7.7"),
        ),
        // A renamed or moved repository: GitHub answers the old name's list with the new name's
        // pages, which must still count.
        (
            "v0.7.6",
            "https://github.com/someone/renamed/releases/tag/v0.7.6",
        ),
        (
            "v0.7.5",
            &format!("https://github.com.example/{REPOSITORY}/releases/tag/v0.7.5"),
        ),
        (
            "v0.7.4",
            &format!("https://github.com/{REPOSITORY}/archive/v0.7.4.zip"),
        ),
        (
            "v0.7.3",
            &format!("https://github.com/{REPOSITORY}/releases/download/v0.7.3/a.dmg"),
        ),
        ("v0.7.0", &ours),
    ]);
    assert_eq!(tags, ["v0.7.6", "v0.7.0"]);
}

#[test]
fn a_long_value_in_the_release_list_is_cut_in_the_error() {
    let list = serde_json::json!([{
        "tag_name": "v0.7.1",
        "draft": "x".repeat(10_000),
        "prerelease": true,
        "html_url": format!("https://github.com/{REPOSITORY}/releases/tag/v0.7.1"),
        "assets": [],
    }]);
    let error = parse_releases(&serde_json::to_vec(&list).unwrap()).unwrap_err();
    assert!(matches!(error, UpdateError::Format(_)), "{error:?}");
    let length = error.to_string().chars().count();
    assert!(length < 300, "{length} characters");
}

// --- The signed list ---------------------------------------------------------------------------

#[test]
fn the_public_key_is_the_one_in_the_repository() {
    assert_eq!(PUBLIC_KEY, pem_key(UPDATE_KEY_PEM));
    assert_ne!(test_key(), PUBLIC_KEY, "the fixtures' key is a test key");
}

#[test]
fn a_list_signed_by_openssl_verifies() {
    let manifest = Manifest::verified(SIGNED, SIGNED_SIG, &test_key()).unwrap();
    assert_eq!(manifest.version, Version::new(0, 7, 1));
    assert_eq!(manifest.files.len(), 7);
    let package = package_for(Target::LinuxX64, &manifest.version).unwrap();
    let entry = manifest.file(&package).unwrap();
    assert_eq!(entry.size, 19_035_062);

    // The SHA-256 is the list's hex digits, decoded.
    let raw: serde_json::Value = serde_json::from_slice(SIGNED).unwrap();
    let hex = raw["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == package.as_str())
        .unwrap()["sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let decoded: Vec<String> = entry.sha256.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(decoded.concat(), hex);
    assert_eq!(manifest.file("no-such-file"), None);
}

#[test]
fn the_list_the_release_job_writes_is_the_one_openssl_signed() {
    // `Manifest::to_json` is what examples/update-list.rs writes for the release job: the
    // fixture, signed by OpenSSL as the job signs, comes back byte for byte.
    let manifest = Manifest::verified(SIGNED, SIGNED_SIG, &test_key()).unwrap();
    assert_eq!(manifest.to_json(), SIGNED);
}

#[test]
fn a_list_is_refused_with_another_key() {
    assert!(matches!(
        Manifest::verified(SIGNED, SIGNED_SIG, &PUBLIC_KEY),
        Err(UpdateError::Signature(_))
    ));
}

#[test]
fn a_list_with_one_byte_changed_is_refused() {
    let key = test_key();
    for at in [0, SIGNED.len() / 2, SIGNED.len() - 1] {
        let mut list = SIGNED.to_vec();
        list[at] ^= 0x01;
        assert!(
            matches!(
                Manifest::verified(&list, SIGNED_SIG, &key),
                Err(UpdateError::Signature(_))
            ),
            "byte {at} of the list"
        );
    }
    for at in [0, 31, 32, 63] {
        let mut sig = SIGNED_SIG.to_vec();
        sig[at] ^= 0x01;
        assert!(
            matches!(
                Manifest::verified(SIGNED, &sig, &key),
                Err(UpdateError::Signature(_))
            ),
            "byte {at} of the signature"
        );
    }
}

#[test]
fn a_signature_of_the_wrong_length_is_refused() {
    let key = test_key();
    let mut longer = SIGNED_SIG.to_vec();
    longer.push(0);
    for sig in [&[][..], &SIGNED_SIG[..63], &longer[..], &[0; 128][..]] {
        assert!(
            matches!(
                Manifest::verified(SIGNED, sig, &key),
                Err(UpdateError::Signature(_))
            ),
            "{} bytes",
            sig.len()
        );
    }
}

#[test]
fn the_signature_is_checked_before_the_list_is_read() {
    // Not a list at all, and not signed: the answer is about the signature.
    assert!(matches!(
        Manifest::verified(b"not json", SIGNED_SIG, &test_key()),
        Err(UpdateError::Signature(_))
    ));
}

#[test]
fn the_strict_check_refuses_a_weak_key() {
    // The identity point as a key: [s]B = R + [k]A holds for R = B and s = 1 whatever the
    // message, so the plain RFC 8032 check takes this "signature" of anything. The strict check
    // refuses keys of small order.
    let mut identity = [0; 32];
    identity[0] = 1;
    let mut forged = [0x66; 64];
    forged[0] = 0x58; // the base point B, then s = 1
    forged[32..].fill(0);
    forged[32] = 1;
    let plain = ed25519_dalek::VerifyingKey::from_bytes(&identity).unwrap();
    let forgery = ed25519_dalek::Signature::from_bytes(&forged);
    assert!(
        plain.verify(SIGNED, &forgery).is_ok(),
        "the plain check is fooled"
    );
    assert!(matches!(
        Manifest::verified(SIGNED, &forged, &identity),
        Err(UpdateError::Signature(_))
    ));
}

// --- check -------------------------------------------------------------------------------------

#[test]
fn a_release_signed_with_the_key_is_verified() {
    let network = serving(SIGNED, SIGNED_SIG);
    let found = check_with_key(&network, v("0.7.0"), &test_key())
        .unwrap()
        .unwrap();
    assert_eq!(found.release, release("v0.7.1"));
    let Signed::Verified(manifest) = found.signed else {
        panic!("{:?}", found.signed);
    };
    assert_eq!(manifest.version, Version::new(0, 7, 1));
    assert_eq!(
        network.asked(),
        [
            (
                format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=20"),
                4 << 20
            ),
            (url_of("v0.7.1", MANIFEST_NAME), 64 << 10),
            (url_of("v0.7.1", SIGNATURE_NAME), 1 << 10),
        ]
    );
}

#[test]
fn a_release_signed_with_another_key_is_invalid() {
    // `check` holds to the update key, and the fixtures are signed with the test key.
    let found = check(&serving(SIGNED, SIGNED_SIG), v("0.7.0"))
        .unwrap()
        .unwrap();
    assert!(
        matches!(found.signed, Signed::Invalid(UpdateError::Signature(_))),
        "{:?}",
        found.signed
    );
}

#[test]
fn a_release_without_a_signed_list_is_unsigned() {
    for drop in [
        &[MANIFEST_NAME, SIGNATURE_NAME][..],
        &[SIGNATURE_NAME],
        &[MANIFEST_NAME],
    ] {
        let network = FakeFetch::default().serve(&releases_url(), &releases_without(drop));
        let found = check_with_key(&network, v("0.6.0"), &test_key())
            .unwrap()
            .unwrap();
        assert_eq!(found.release.tag, "v0.7.1", "{drop:?}");
        assert_eq!(found.signed, Signed::Unsigned, "{drop:?}");
        assert_eq!(network.asked().len(), 1, "only the release list: {drop:?}");
    }
}

#[test]
fn a_signed_list_for_a_version_below_the_running_one_is_invalid() {
    let found = check_with_key(&serving(LOWER, LOWER_SIG), v("0.6.0"), &test_key())
        .unwrap()
        .unwrap();
    assert!(
        matches!(found.signed, Signed::Invalid(UpdateError::Version(_))),
        "{:?}",
        found.signed
    );
}

#[test]
fn a_signed_list_for_another_version_than_the_tag_is_invalid() {
    let found = check_with_key(&serving(OTHER_TAG, OTHER_TAG_SIG), v("0.7.0"), &test_key())
        .unwrap()
        .unwrap();
    assert_eq!(found.release.tag, "v0.7.1");
    assert!(
        matches!(found.signed, Signed::Invalid(UpdateError::Version(_))),
        "{:?}",
        found.signed
    );
}

#[test]
fn a_signed_list_that_does_not_download_is_invalid() {
    let error = UpdateError::Network("curl: (28) Operation timed out".to_owned());
    let network = serving(SIGNED, SIGNED_SIG).fail(&url_of("v0.7.1", MANIFEST_NAME), error.clone());
    let found = check_with_key(&network, v("0.7.0"), &test_key())
        .unwrap()
        .unwrap();
    assert_eq!(found.signed, Signed::Invalid(error));

    // A signature over its 1 KiB is not read.
    let network = serving(SIGNED, &[0; 2048]);
    let found = check_with_key(&network, v("0.7.0"), &test_key())
        .unwrap()
        .unwrap();
    assert!(
        matches!(found.signed, Signed::Invalid(UpdateError::Network(_))),
        "{:?}",
        found.signed
    );
}

#[test]
fn a_check_stopped_on_its_way_is_stopped() {
    // While the signed list or its signature downloads: not a list that fails its check.
    for name in [MANIFEST_NAME, SIGNATURE_NAME] {
        let network =
            serving(SIGNED, SIGNED_SIG).fail(&url_of("v0.7.1", name), UpdateError::Stopped);
        assert_eq!(
            check_with_key(&network, v("0.7.0"), &test_key()),
            Err(UpdateError::Stopped),
            "{name}"
        );
    }
    // While the release list downloads.
    let network = FakeFetch::default().fail(&releases_url(), UpdateError::Stopped);
    assert_eq!(check(&network, v("0.6.0")), Err(UpdateError::Stopped));
}

#[test]
fn no_newer_release_is_none() {
    let network = serving(SIGNED, SIGNED_SIG);
    assert_eq!(check_with_key(&network, v("0.7.1"), &test_key()), Ok(None));
    assert_eq!(check(&network, v("1.0.0")), Ok(None));
    assert_eq!(
        network.asked().len(),
        2,
        "the release list only, once a check"
    );
}

#[test]
fn a_release_list_that_fails_is_an_error() {
    let url = releases_url();
    for error in [
        UpdateError::NoCurl,
        UpdateError::Network("curl: (6) Could not resolve host: api.github.com".to_owned()),
    ] {
        let network = FakeFetch::default().fail(&url, error.clone());
        assert_eq!(check(&network, v("0.6.0")), Err(error));
    }
    let network = FakeFetch::default().serve(&url, b"<html>a proxy's page</html>");
    assert!(matches!(
        check(&network, v("0.6.0")),
        Err(UpdateError::Format(_))
    ));
}

// --- fetch_file --------------------------------------------------------------------------------

const PACKAGE: &[u8] = b"the bytes of a package";

/// The release `v0.7.1` with one more file, and the signed list's entry for it.
fn package_release(name: &str) -> (Release, Entry) {
    let mut release = release("v0.7.1");
    release.assets.push(rf_update::Asset {
        name: name.to_owned(),
        url: format!("https://example.com/download/{name}"),
        size: PACKAGE.len() as u64,
    });
    let entry = Entry {
        name: name.to_owned(),
        sha256: Sha256::digest(PACKAGE).into(),
        size: PACKAGE.len() as u64,
    };
    (release, entry)
}

#[test]
fn a_file_with_the_lists_size_and_hash_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (release, entry) = package_release("package.tar.gz");
    let network =
        FakeFetch::default().serve("https://example.com/download/package.tar.gz", PACKAGE);
    let path = fetch_file(&network, &release, &entry, dir.path()).unwrap();
    assert_eq!(path, dir.path().join("package.tar.gz"));
    assert_eq!(std::fs::read(&path).unwrap(), PACKAGE);
    assert_eq!(
        network.asked(),
        [(
            "https://example.com/download/package.tar.gz".to_owned(),
            PACKAGE.len() as u64
        )]
    );
}

#[test]
fn a_file_with_another_size_or_hash_is_removed() {
    let url = "https://example.com/download/package.tar.gz";
    let mut changed = PACKAGE.to_vec();
    changed[3] ^= 0x20;
    let mut longer = PACKAGE.to_vec();
    longer.push(b'!');
    // (body, whether the download goes on past the size, whether it fails at the download)
    let cases: [(&[u8], bool, bool); 4] = [
        (&changed, false, false),
        (&PACKAGE[..PACKAGE.len() - 1], false, false),
        // Over the size: the download stops there (curl's --max-filesize) and fails, or it does
        // not, and the size is wrong.
        (&longer, false, true),
        (&longer, true, false),
    ];
    for (body, ignore_max, download_fails) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (release, entry) = package_release("package.tar.gz");
        let mut network = FakeFetch::default().serve(url, body);
        network.ignore_max = ignore_max;
        let result = fetch_file(&network, &release, &entry, dir.path());
        if download_fails {
            assert!(matches!(result, Err(UpdateError::Network(_))), "{result:?}");
        } else {
            assert!(
                matches!(result, Err(UpdateError::Mismatch(_))),
                "{result:?}"
            );
        }
        assert!(
            !dir.path().join("package.tar.gz").exists(),
            "{} bytes, ignore_max {ignore_max}",
            body.len()
        );
    }
}

#[test]
fn a_file_that_fails_to_download_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (release, entry) = package_release("package.tar.gz");
    let network = FakeFetch::default().fail(
        "https://example.com/download/package.tar.gz",
        UpdateError::Network("curl: (56) Recv failure".to_owned()),
    );
    std::fs::write(dir.path().join("package.tar.gz"), b"partly").unwrap();
    assert!(matches!(
        fetch_file(&network, &release, &entry, dir.path()),
        Err(UpdateError::Network(_))
    ));
    assert!(!dir.path().join("package.tar.gz").exists());
}

#[test]
fn a_file_name_with_a_path_in_it_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "",
        ".",
        "..",
        "../package",
        "a/b",
        "a\\b",
        "/abs",
        "C:package",
        "a..b",
        "a\0b",
        "CON",
        "nul.tar.gz",
        "Com1.exe",
        "lpt9.dmg",
    ] {
        let (release, entry) = package_release(name);
        let network =
            FakeFetch::default().serve(&format!("https://example.com/download/{name}"), PACKAGE);
        assert!(
            matches!(
                fetch_file(&network, &release, &entry, dir.path()),
                Err(UpdateError::Format(_))
            ),
            "{name:?}"
        );
        assert_eq!(network.asked(), [], "{name:?}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_file_the_release_does_not_have_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_, entry) = package_release("package.tar.gz");
    let network = FakeFetch::default();
    assert!(matches!(
        fetch_file(&network, &release("v0.7.1"), &entry, dir.path()),
        Err(UpdateError::Format(_))
    ));
    assert_eq!(network.asked(), []);
}

// --- The package of each build -----------------------------------------------------------------

#[test]
fn each_build_installs_from_its_own_package() {
    let version = Version::new(0, 7, 1);
    let names = [
        (Target::WindowsX64, "setup-0.7.1-windows-x64.exe"),
        (Target::WindowsArm64, "setup-0.7.1-windows-arm64.exe"),
        (Target::MacArm64, "demo-0.7.1-macos-arm64.dmg"),
        (Target::LinuxX64, "demo-linux-x64.tar.gz"),
    ];
    for (target, name) in names {
        assert_eq!(
            package_for(target, &version),
            Some(format!("{DATA_DIR_NAME}-{name}"))
        );
    }
}

#[test]
fn the_running_build_knows_its_target() {
    let expected = if cfg!(all(windows, target_arch = "x86_64")) {
        Some(Target::WindowsX64)
    } else if cfg!(all(windows, target_arch = "aarch64")) {
        Some(Target::WindowsArm64)
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(Target::MacArm64)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(Target::LinuxX64)
    } else {
        None
    };
    assert_eq!(Target::current(), expected);
}

// --- curl's arguments --------------------------------------------------------------------------

fn strings(args: &[OsString]) -> Vec<&str> {
    args.iter().map(|a| a.to_str().unwrap()).collect()
}

#[test]
fn curl_is_told_https_only_and_the_address_comes_last() {
    let api = releases_url();
    let args = curl_args(&api, "answer", 1 << 20, Duration::from_secs(60)).unwrap();
    let agent = format!("{DATA_DIR_NAME}/{VERSION}");
    assert_eq!(
        strings(&args),
        [
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "15",
            "--max-time",
            "60",
            "--max-filesize",
            "1048576",
            "--globoff",
            "-A",
            &agent,
            "-H",
            "Accept: application/vnd.github+json",
            "-o",
            "answer",
            "--",
            &api,
        ]
    );

    // `get` and `save` alike: -q works only as the very first argument.
    assert_eq!(strings(&args)[0], "-q");

    // A download is not GitHub's API: no Accept header.
    let download = "https://github.com/o/r/releases/download/v0.7.1/a.dmg";
    let args = curl_args(download, "a.dmg", 5, Duration::from_millis(10)).unwrap();
    let args = strings(&args);
    assert_eq!(args[0], "-q");
    assert!(!args.contains(&"-H"), "{args:?}");
    let at = args.iter().position(|a| *a == "-o").unwrap();
    assert_eq!(args[at + 1], "a.dmg");
    assert_eq!(args[args.len() - 2..], ["--", download]);
    let at = args.iter().position(|a| *a == "--max-time").unwrap();
    assert_eq!(args[at + 1], "1", "at least a second");
}

#[test]
fn curl_is_never_given_an_address_that_is_not_https() {
    for url in [
        "http://api.github.com/",
        "ftp://example.com/a",
        "file:///etc/hosts",
        "-K/etc/curlrc",
        "",
    ] {
        assert!(
            matches!(
                curl_args(url, "a", 5, Duration::from_secs(5)),
                Err(UpdateError::Network(_))
            ),
            "{url:?}"
        );
    }
}

#[test]
fn curl_is_given_a_file_name_never_a_path() {
    // curl runs in the folder it writes to, so a path that is not in the system's code page
    // (Windows) never reaches it.
    for name in [
        "",
        "dir/answer",
        "../answer",
        "/tmp/answer",
        "C:answer",
        "a\\b",
        "NUL",
    ] {
        assert!(
            matches!(
                curl_args("https://example.com/", name, 5, Duration::from_secs(5)),
                Err(UpdateError::Io(_))
            ),
            "{name:?}"
        );
    }
}

#[test]
fn errors_read_plainly_in_the_log() {
    assert_eq!(
        UpdateError::NoCurl.to_string(),
        "curl is not where the system keeps it"
    );
    assert_eq!(
        UpdateError::Network("curl: (6) Could not resolve host".to_owned()).to_string(),
        "download failed: curl: (6) Could not resolve host"
    );
}
