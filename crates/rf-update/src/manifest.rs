//! The signed list of a release's files, `update.json`, and its signature `update.json.sig`
//! (PRD 4.3, SEC-02).
//!
//! `update.json` is `{"version":"0.7.1","files":[{"name":"…","sha256":"<64 hex>","size":123}]}`.
//! `update.json.sig` is the 64-byte ed25519 signature of its exact bytes, as
//! `openssl pkeyutl -sign -rawin` writes it. The release job signs with a key that only the
//! repository's secrets hold; the app has the public half, [`PUBLIC_KEY`].
//!
//! The release job writes the list with [`Manifest::of_files`] and [`Manifest::to_json`]
//! (`examples/update-list.rs`), through the same types [`Manifest::verified`] reads: the form
//! has one source.

use std::ffi::OsStr;
use std::path::Path;

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::{UpdateError, Version, is_plain_name, size_and_sha256};

/// The public half of the update-signing key: the raw 32 bytes of
/// `installer/update/update-key.pub.pem` (a test reads the file and compares).
pub const PUBLIC_KEY: [u8; 32] = [
    0xe4, 0xa3, 0x5c, 0xac, 0xfe, 0x69, 0xbc, 0xc4, 0x88, 0xb8, 0xa9, 0x8e, 0xee, 0x7b, 0xf4, 0x2d,
    0x1c, 0x84, 0xbb, 0xc7, 0x4d, 0x3d, 0xc3, 0x85, 0x69, 0xe2, 0x15, 0x4e, 0x59, 0x58, 0x45, 0xde,
];

/// The name of the signed list among a release's files.
pub const MANIFEST_NAME: &str = "update.json";

/// The name of its signature among a release's files.
pub const SIGNATURE_NAME: &str = "update.json.sig";

/// What a release's signed list says: its version, and each file's name, SHA-256 and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub files: Vec<Entry>,
}

/// One file of a signed list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The file's name among the release's files.
    pub name: String,
    pub sha256: [u8; 32],
    /// Its size in bytes.
    pub size: u64,
}

/// `update.json` as it is written and read. The fields are written in this order.
#[derive(Serialize, Deserialize)]
struct RawManifest {
    version: String,
    files: Vec<RawEntry>,
}

#[derive(Serialize, Deserialize)]
struct RawEntry {
    name: String,
    sha256: String,
    size: u64,
}

impl Manifest {
    /// The list `json`, once `sig` is shown to be `key`'s signature of exactly these bytes.
    /// The signature is checked first, so nothing unsigned is ever read. The check is ed25519's
    /// strict one, which refuses malleable signatures and weak keys.
    pub fn verified(json: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<Manifest, UpdateError> {
        let sig: &[u8; 64] = sig.try_into().map_err(|_| {
            UpdateError::Signature(format!("{} bytes, where a signature has 64", sig.len()))
        })?;
        let key = VerifyingKey::from_bytes(key)
            .map_err(|_| UpdateError::Signature("the key is not an ed25519 key".to_owned()))?;
        key.verify_strict(json, &ed25519_dalek::Signature::from_bytes(sig))
            .map_err(|_| UpdateError::Signature("the key did not sign these bytes".to_owned()))?;
        parse(json)
    }

    /// The list's entry for the file named `name`.
    pub fn file(&self, name: &str) -> Option<&Entry> {
        self.files.iter().find(|entry| entry.name == name)
    }

    /// The list of the files at `paths` for `version`, as the release job makes it: each file's
    /// name (the last part of its path), SHA-256 and size, sorted by name. A name that
    /// [`fetch_file`](crate::fetch_file) would refuse, or two files of one name, are an error.
    pub fn of_files<P: AsRef<Path>>(
        version: Version,
        paths: &[P],
    ) -> Result<Manifest, UpdateError> {
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let path = path.as_ref();
            let name = path
                .file_name()
                .and_then(OsStr::to_str)
                .filter(|name| is_plain_name(name))
                .ok_or_else(|| {
                    UpdateError::Format(format!(
                        "{} has no name a signed list can give",
                        path.display()
                    ))
                })?;
            let (size, sha256) = size_and_sha256(path, u64::MAX)?;
            files.push(Entry {
                name: name.to_owned(),
                sha256,
                size,
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(pair) = files.windows(2).find(|pair| pair[0].name == pair[1].name) {
            return Err(UpdateError::Format(format!(
                "two files are named {:?}",
                pair[0].name
            )));
        }
        Ok(Manifest { version, files })
    }

    /// The list as `update.json`, the bytes the release job signs: compact JSON on one line,
    /// then a newline. The version is `x.y.z`, each SHA-256 64 lowercase hex digits, and the
    /// files are in the list's order. The same list always gives the same bytes.
    pub fn to_json(&self) -> Vec<u8> {
        let raw = RawManifest {
            version: self.version.to_string(),
            files: self
                .files
                .iter()
                .map(|entry| RawEntry {
                    name: entry.name.clone(),
                    sha256: hex(&entry.sha256),
                    size: entry.size,
                })
                .collect(),
        };
        let mut json =
            serde_json::to_vec(&raw).expect("strings and numbers always serialize to JSON");
        json.push(b'\n');
        json
    }
}

fn parse(json: &[u8]) -> Result<Manifest, UpdateError> {
    let format = |what: String| UpdateError::Format(format!("the signed list: {what}"));
    let raw: RawManifest = serde_json::from_slice(json).map_err(|e| format(e.to_string()))?;
    let version = Version::parse(&raw.version)
        .ok_or_else(|| format(format!("{:?} is not a version", raw.version)))?;
    let files = raw
        .files
        .into_iter()
        .map(|entry| {
            let sha256 = sha256_from_hex(&entry.sha256).ok_or_else(|| {
                format(format!(
                    "the SHA-256 of {:?} is not 64 hex digits",
                    entry.name
                ))
            })?;
            Ok(Entry {
                name: entry.name,
                sha256,
                size: entry.size,
            })
        })
        .collect::<Result<_, UpdateError>>()?;
    Ok(Manifest { version, files })
}

fn sha256_from_hex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, &[high, low]) in out.iter_mut().zip(pairs) {
        *byte = (nibble(high)? << 4) | nibble(low)?;
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sha2::{Digest, Sha256};

    use super::*;

    const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn a_list_of_files_is_their_names_hashes_and_sizes_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        let abc = dir.path().join("b.exe");
        let empty = dir.path().join("a.tar.gz");
        fs::write(&abc, b"abc").unwrap();
        fs::write(&empty, b"").unwrap();

        let manifest = Manifest::of_files(Version::new(0, 7, 1), &[&abc, &empty]).unwrap();
        let json = String::from_utf8(manifest.to_json()).unwrap();
        assert_eq!(
            json,
            format!(
                "{{\"version\":\"0.7.1\",\"files\":[\
                 {{\"name\":\"a.tar.gz\",\"sha256\":\"{EMPTY_SHA256}\",\"size\":0}},\
                 {{\"name\":\"b.exe\",\"sha256\":\"{ABC_SHA256}\",\"size\":3}}]}}\n"
            )
        );
    }

    #[test]
    fn a_written_list_reads_back_as_the_same_list() {
        let dir = tempfile::tempdir().unwrap();
        // Over the 64 KiB a read takes, so the hash spans several reads.
        let big: Vec<u8> = (0..200_000_u32)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        let files = [
            ("app-setup-1.2.3-windows-x64.exe", &big[..]),
            ("app-demo-linux-x64.tar.gz", &b"abc"[..]),
            ("app-1.2.3-macos-arm64.dmg", &b""[..]),
        ];
        let paths: Vec<_> = files
            .iter()
            .map(|(name, bytes)| {
                let path = dir.path().join(name);
                fs::write(&path, bytes).unwrap();
                path
            })
            .collect();

        let manifest = Manifest::of_files(Version::new(1, 2, 3), &paths).unwrap();
        let json = manifest.to_json();
        assert_eq!(parse(&json), Ok(manifest.clone()));

        let names: Vec<&str> = manifest.files.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "app-1.2.3-macos-arm64.dmg",
                "app-demo-linux-x64.tar.gz",
                "app-setup-1.2.3-windows-x64.exe"
            ]
        );
        for (name, bytes) in files {
            let entry = manifest.file(name).unwrap();
            assert_eq!(entry.size, bytes.len() as u64, "{name}");
            assert_eq!(entry.sha256[..], Sha256::digest(bytes)[..], "{name}");
        }

        // The order the files are given in does not change a byte.
        let reversed: Vec<_> = paths.iter().rev().collect();
        assert_eq!(
            Manifest::of_files(Version::new(1, 2, 3), &reversed)
                .unwrap()
                .to_json(),
            json
        );
    }

    #[test]
    fn a_list_refuses_two_files_of_one_name_and_names_the_app_would_not_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        for folder in [&one, &two] {
            fs::write(folder.join("app.zip"), b"abc").unwrap();
        }
        let same = [one.join("app.zip"), two.join("app.zip")];
        assert!(matches!(
            Manifest::of_files(Version::new(0, 7, 1), &same),
            Err(UpdateError::Format(text)) if text.contains("app.zip")
        ));

        let dotted = dir.path().join("app..zip");
        fs::write(&dotted, b"abc").unwrap();
        assert!(matches!(
            Manifest::of_files(Version::new(0, 7, 1), &[&dotted]),
            Err(UpdateError::Format(_))
        ));

        let missing = dir.path().join("missing.zip");
        assert!(matches!(
            Manifest::of_files(Version::new(0, 7, 1), &[&missing]),
            Err(UpdateError::Io(_))
        ));
    }
}
