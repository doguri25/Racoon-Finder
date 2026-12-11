//! The signed list of a release's files, `update.json`, and its signature `update.json.sig`
//! (PRD 4.3, SEC-02).
//!
//! `update.json` is `{"version":"0.7.1","files":[{"name":"…","sha256":"<64 hex>","size":123}]}`.
//! `update.json.sig` is the 64-byte ed25519 signature of its exact bytes, as
//! `openssl pkeyutl -sign -rawin` writes it. The release job signs with a key that only the
//! repository's secrets hold; the app has the public half, [`PUBLIC_KEY`].

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;

use crate::{UpdateError, Version};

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

#[derive(Deserialize)]
struct RawManifest {
    version: String,
    files: Vec<RawEntry>,
}

#[derive(Deserialize)]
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

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}
