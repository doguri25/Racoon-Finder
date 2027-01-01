//! The key file that somebody signs in with. It stays where it is: only its path is kept, and it is read
//! for each connection.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use rf_core::{RemoteProblem, Secret};
use russh::keys::{Error, PrivateKey, decode_secret_key, ssh_key};

/// No key is longer: one of RSA with 16,384 bits has 13 KiB.
const MOST: u64 = 64 * 1024;

/// The line in a file that `openssl` has locked, and in one that `PuTTY` has. Their errors do not tell that
/// from nonsense.
const LOCKED: [&str; 2] = ["-----BEGIN ENCRYPTED PRIVATE KEY-----", "Encryption: aes"];

/// Reads the key at `path`, as `OpenSSH`, `openssl` or `PuTTY` writes it. `LoginNeeded` means that it is
/// locked and no passphrase was given. This can take long: the file can be on a disk that is asleep, and a
/// passphrase is made slow to guess.
pub(super) fn read(path: &Path, passphrase: Option<&Secret>) -> io::Result<PrivateKey> {
    let text = text(path).ok_or(RemoteProblem::BadKeyFile)?;
    let text = text.expose();
    decode_secret_key(text, passphrase.map(Secret::expose)).map_err(|error| {
        let says_so = matches!(
            error,
            Error::KeyIsEncrypted | Error::SshKey(ssh_key::Error::Encrypted)
        );
        let has = |mark| text.lines().any(|line| line.starts_with(mark));
        let problem = if passphrase.is_none() && (says_so || LOCKED.into_iter().any(has)) {
            RemoteProblem::LoginNeeded
        } else {
            RemoteProblem::BadKeyFile
        };
        problem.into()
    })
}

fn text(path: &Path) -> Option<Secret> {
    // A pipe would have somebody wait for its other end.
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    // With room for all of it at once: what a buffer leaves behind when it grows is not wiped.
    let mut bytes = Vec::with_capacity(usize::try_from(MOST + 1).ok()?);
    let file = File::open(path).ok()?;
    let n = file.take(MOST + 1).read_to_end(&mut bytes).ok()?;
    if n as u64 > MOST {
        return None;
    }
    String::from_utf8(bytes).ok().map(Secret::new)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const OPENSSH: &str = include_str!("../../tests/keys/ed25519");
    const PUTTY: &str = include_str!("../../tests/keys/ed25519.ppk");
    const PEM: &str = include_str!("../../tests/keys/ecdsa.pem");

    fn said_of(text: &str, passphrase: Option<&str>) -> Option<RemoteProblem> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        fs::write(&path, text).unwrap();
        let passphrase = passphrase.map(|text| Secret::new(text.to_owned()));
        let error = read(&path, passphrase.as_ref()).err()?;
        // Nothing of the file and nothing of the passphrase is in it.
        assert_eq!(
            error.to_string(),
            io::Error::from(RemoteProblem::of(&error)?).to_string()
        );
        RemoteProblem::of(&error)
    }

    #[test]
    fn a_locked_key_asks_for_its_passphrase() {
        for text in [OPENSSH, PUTTY, PEM] {
            assert_eq!(said_of(text, None), Some(RemoteProblem::LoginNeeded));
            assert_eq!(said_of(text, Some("hunter2")), None);
            let wrong = said_of(text, Some("hunter3"));
            assert_eq!(wrong, Some(RemoteProblem::BadKeyFile));
            let half = said_of(&text[..text.len() / 2], Some("hunter2"));
            assert_eq!(half, Some(RemoteProblem::BadKeyFile));
        }
    }

    /// A file of `PuTTY` says by itself how much it takes, and what the system cannot give would end the
    /// program. The crate that reads it has a limit.
    #[test]
    fn a_file_does_not_take_all_memory() {
        let greedy = PUTTY.replace("Argon2-Memory: 8192", "Argon2-Memory: 4194303");
        assert_ne!(greedy, PUTTY);
        let said = said_of(&greedy, Some("hunter2"));
        assert_eq!(said, Some(RemoteProblem::BadKeyFile));
    }
}
