//! The locks of files: who may open them.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::encryption::encrypt_object;
use lopdf::{
    Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream, StringFormat,
    Writer, dictionary,
};
use rf_preview::guarded;

use super::smaller::Counted;
use crate::NotMade;

/// The most bytes that are written for an object besides itself: its number, where it is, and what a
/// lock adds to it.
const AROUND: u64 = 80;
/// The most bytes that such a lock takes of a password. Some readers, that of the app among them, do
/// not leave out the rest of a longer one, and would not open the file.
const LONGEST: usize = 127;

/// A lock as it is put on a file. It is never written out but as the file has it, which gives neither
/// its key nor its password away.
pub(super) struct Lock {
    state: EncryptionState,
    /// What told the file it was on from others: the keys of older locks are made of it too.
    id: Option<Vec<u8>>,
}

impl Lock {
    pub fn of(state: EncryptionState, id: Option<Vec<u8>>) -> Lock {
        Lock { state, id }
    }

    /// One of the strongest kind there is (AES-256), with a key of its own, that `password` opens.
    pub fn new(password: &str) -> Result<Lock, NotMade> {
        if password.len() > LONGEST {
            return Err(NotMade::Password);
        }
        let mut key = [0; 32];
        random(&mut key)?;
        let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        let kind = b"StdCF".to_vec();
        let version = EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(kind.clone(), filter)]),
            file_encryption_key: &key,
            stream_filter: kind.clone(),
            string_filter: kind,
            owner_password: password,
            user_password: password,
            permissions: Permissions::all(),
        };
        // It takes no password with letters that nobody can type.
        let state = EncryptionState::try_from(version).map_err(|_| NotMade::Password)?;
        Ok(Lock { state, id: None })
    }

    /// Whether `password` is one of the two that open it.
    pub fn opens_with(&self, password: &str) -> bool {
        self.asked(|file| file.authenticate_password(password).is_ok())
    }

    /// Whether who has `password` may take it off. One that opens for everyone is there against
    /// changes, and comes off with the other of the two passwords only.
    pub fn comes_off_with(&self, password: &str) -> bool {
        if self.opens_with("") {
            self.asked(|file| file.authenticate_owner_password(password).is_ok())
        } else {
            self.opens_with(password)
        }
    }

    fn asked(&self, ask: impl FnOnce(&Document) -> bool) -> bool {
        // Only a file can be asked, so there is one that has nothing but the lock.
        let Ok(lock) = self.state.encode() else {
            return false;
        };
        let mut file = Document::new();
        let lock = file.add_object(lock);
        file.trailer.set("Encrypt", lock);
        file.trailer.set("ID", self.ids(Vec::new()));
        guarded(|| ask(&file)).unwrap_or(false)
    }

    /// Puts it on `document`, which is whole otherwise.
    pub fn put(&self, document: &mut Document) -> Result<(), NotMade> {
        let mut new = vec![0; 16];
        random(&mut new)?;
        document.trailer.set("ID", self.ids(new));
        if self.state.version() >= 5 {
            // How files of before PDF 2.0 say that they have this lock.
            if document.version.as_str() < "1.7" {
                "1.7".clone_into(&mut document.version);
            }
            let level = dictionary! { "BaseVersion" => "1.7", "ExtensionLevel" => 8 };
            let extensions = dictionary! { "ADBE" => level };
            let root = document.catalog_mut().map_err(|_| NotMade::Broken)?;
            root.set("Extensions", extensions);
        }
        let put = guarded(|| document.encrypt(&self.state).is_ok());
        put.filter(|put| *put).map(|_| ()).ok_or(NotMade::Broken)
    }

    /// How long the file of `document` is about, and no longer, once this is on it.
    pub fn measured(&self, document: &Document) -> u64 {
        // A lock is put on each object, which is then written by itself.
        let mut counted = Counted(4096);
        for (id, object) in &document.objects {
            let (mut object, content) = match object {
                Object::Stream(stream) => {
                    let bare = Stream::new(stream.dict.clone(), Vec::new());
                    (Object::Stream(bare), stream.content.len())
                }
                object => (object.clone(), 0),
            };
            let locked = encrypt_object(&self.state, *id, &mut object).is_ok();
            if !locked || Writer::write_object(&mut counted, &object).is_err() {
                return u64::MAX;
            }
            counted.0 += content as u64 + AROUND;
        }
        counted.0
    }

    fn ids(&self, new: Vec<u8>) -> Object {
        let first = self.id.clone().unwrap_or_else(|| new.clone());
        id_of(first, new)
    }
}

/// What tells `document` from all others.
pub(super) fn mark(document: &mut Document) -> Result<(), NotMade> {
    let mut id = vec![0; 16];
    random(&mut id)?;
    document.trailer.set("ID", id_of(id.clone(), id));
    Ok(())
}

fn id_of(first: Vec<u8>, last: Vec<u8>) -> Object {
    let half = |half| Object::String(half, StringFormat::Hexadecimal);
    Object::Array(vec![half(first), half(last)])
}

fn random(bytes: &mut [u8]) -> Result<(), NotMade> {
    getrandom::fill(bytes).map_err(|error| io::Error::other(error.to_string()).into())
}
