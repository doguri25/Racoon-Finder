//! The app's secrets: the keys of AI services and the passwords of servers.
//!
//! - **Windows:** Credential Manager, where each is a generic credential. Every program of the same
//!   user can read it, and nobody is asked.
//! - **macOS:** the keychain of the login, where each is a generic password. The program that made one
//!   reads it without a question; for another program, which an updated app may be taken for, the system
//!   asks the person first.
//! - **Linux, and a portable copy anywhere:** the memory of the process ([`InMemory`]).
//!
//! A secret is in a [`Secret`] on all its ways, what the system hands out is wiped before it goes back,
//! and what went wrong is told by a kind and the system's number ([`NoSecret`]), without its text.
//! Every function here waits for the system, and some for the person: for a worker thread, never the
//! window's.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rf_core::{InstallMode, Secret};

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
mod rules;
#[cfg(windows)]
mod windows;

/// Why there is no secret, or why one was not kept or not forgotten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoSecret {
    /// There is none of this name.
    Missing,
    /// The system would have to ask the person, which it was not to do.
    MustAsk,
    /// The person did not allow it, or the system could not ask.
    Refused,
    /// Anything else, by the system's number: a Win32 error, or an `OSStatus` of macOS.
    Failed(i32),
}

/// Keeps secrets by name. A name begins with what the secret is for, as `ai.` and the service do.
pub trait SecretStore: Send + Sync + fmt::Debug {
    /// Keeps `secret` under `name`, in the place of what was there. A store that is locked has the system
    /// ask the person to open it.
    fn save(&self, name: &str, secret: &Secret) -> Result<(), NoSecret>;

    /// The secret under `name`. With `may_ask` false the system shows no window: `MustAsk` when it
    /// would have to. With `may_ask` true this waits for the answer, and so does every other call.
    fn read(&self, name: &str, may_ask: bool) -> Result<Secret, NoSecret>;

    /// Whether there is a secret under `name`. Never asks the person.
    fn is_there(&self, name: &str) -> bool;

    /// Forgets the secret under `name`. None is there is `Ok`. Asks as [`save`](Self::save) does.
    fn forget(&self, name: &str) -> Result<(), NoSecret>;

    /// Whether the secrets are there when the app runs again. `false`: until it ends.
    fn lasts(&self) -> bool;
}

/// The store of an app installed in this `mode`. Makes it without a look at the system's. Each store in
/// memory has its own secrets: the app makes one.
pub fn store(mode: InstallMode) -> Arc<dyn SecretStore> {
    match mode {
        InstallMode::Installed => imp::store(),
        // PRD INST-06: it leaves nothing in the system it runs on.
        InstallMode::Portable => Arc::new(InMemory::default()),
    }
}

/// Forgets every secret that the app, of this version or another, keeps in the system's store. One that
/// the system keeps does not keep the others, and the error tells of it; a person who says no is asked no
/// more, and the rest stays. None is there is `Ok`.
pub fn forget_all() -> Result<(), NoSecret> {
    imp::forget_all()
}

/// Secrets in the memory of this process, which are gone when it ends.
#[derive(Debug, Default)]
pub struct InMemory(Mutex<HashMap<String, Secret>>);

impl InMemory {
    fn held(&self) -> MutexGuard<'_, HashMap<String, Secret>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SecretStore for InMemory {
    fn save(&self, name: &str, secret: &Secret) -> Result<(), NoSecret> {
        self.held().insert(name.to_owned(), secret.clone());
        Ok(())
    }

    fn read(&self, name: &str, _may_ask: bool) -> Result<Secret, NoSecret> {
        self.held().get(name).cloned().ok_or(NoSecret::Missing)
    }

    fn is_there(&self, name: &str) -> bool {
        self.held().contains_key(name)
    }

    fn forget(&self, name: &str) -> Result<(), NoSecret> {
        self.held().remove(name);
        Ok(())
    }

    fn lasts(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Secret {
        Secret::new(text.to_owned())
    }

    fn read(store: &dyn SecretStore, name: &str) -> Result<String, NoSecret> {
        store
            .read(name, false)
            .map(|secret| secret.expose().to_owned())
    }

    /// What every store does. Begins and ends with nothing under the two names.
    fn keeps_and_forgets(store: &dyn SecretStore) {
        let (one, two) = ("ai.one", "ai.two");
        for name in [one, two] {
            assert!(!store.is_there(name), "{name}");
            assert_eq!(read(store, name), Err(NoSecret::Missing), "{name}");
            assert_eq!(store.forget(name), Ok(()), "nothing to forget is no error");
        }
        // Longer first: the end of an earlier secret is not the end of the next.
        store
            .save(one, &secret("sk-a-long-one-0123456789"))
            .unwrap();
        store.save(one, &secret("sk-short")).unwrap();
        store.save(two, &secret("a b\u{e9}\u{1f511}\n\"")).unwrap();
        assert!(store.is_there(one) && store.is_there(two));
        assert_eq!(read(store, one).as_deref(), Ok("sk-short"));
        assert_eq!(read(store, two).as_deref(), Ok("a b\u{e9}\u{1f511}\n\""));

        store.forget(one).unwrap();
        assert!(!store.is_there(one));
        assert_eq!(read(store, one), Err(NoSecret::Missing));
        assert_eq!(read(store, two).as_deref(), Ok("a b\u{e9}\u{1f511}\n\""));
        store.forget(two).unwrap();
        assert!(!store.is_there(two));
    }

    #[test]
    fn the_memory_store_forgets() {
        let store = InMemory::default();
        keeps_and_forgets(&store);
        assert!(!store.lasts());
    }

    #[test]
    fn a_store_shows_no_secret() {
        let store = InMemory::default();
        store.save("ai.one", &secret("sk-0123456789")).unwrap();
        for shown in [format!("{store:?}"), format!("{store:#?}")] {
            assert!(!shown.contains("sk-"), "{shown}");
            assert!(!shown.contains("0123"), "{shown}");
        }
    }

    /// INST-06: a portable copy leaves nothing in the system it runs on.
    #[test]
    fn a_portable_copy_keeps_its_secrets_in_memory() {
        let store = store(InstallMode::Portable);
        assert!(!store.lasts());
        keeps_and_forgets(store.as_ref());
    }

    /// Only made, and not used: it is the real one on Windows and macOS.
    #[test]
    fn an_installed_app_has_the_systems_store_where_there_is_one() {
        let store = store(InstallMode::Installed);
        assert_eq!(store.lasts(), cfg!(any(windows, target_os = "macos")));
    }

    /// The one test that uses the system's store, in a place of its own there, which it leaves empty.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    #[ignore = "writes to the store of the system"]
    fn the_real_store_keeps_and_forgets() {
        struct Emptied(imp::System);
        impl Drop for Emptied {
            fn drop(&mut self) {
                let _ = self.0.forget_all();
            }
        }

        let (tested, neighbour) = (
            Emptied(imp::System::at("secrets-test")),
            Emptied(imp::System::at("secrets-test2")),
        );
        let (store, other) = (&tested.0, &neighbour.0);
        // What a run that was ended left behind.
        store.forget_all().unwrap();
        other.forget_all().unwrap();
        keeps_and_forgets(store);
        assert!(store.lasts());

        for name in ["ai.one", "ai.two", "server.1"] {
            store.save(name, &secret("sk-0123456789")).unwrap();
        }
        other.save("ai.one", &secret("another's")).unwrap();
        store.forget_all().unwrap();
        for name in ["ai.one", "ai.two", "server.1"] {
            assert!(!store.is_there(name), "{name}");
        }
        assert_eq!(read(other, "ai.one").as_deref(), Ok("another's"));
        assert_eq!(store.forget_all(), Ok(()), "nothing to forget is no error");
    }
}
