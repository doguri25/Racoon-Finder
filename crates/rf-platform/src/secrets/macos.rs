#![allow(
    unsafe_code,
    reason = "the keychain's functions and the constants that name what is asked"
)]

//! The keychain of the login, over `SecItem`: a generic password for each secret. Its service is the
//! app's for all of them and its account is the secret's own name, so that the clean removal finds them
//! by the service.
//!
//! It is the keychain in a file, not the one that protects its data by itself, which only takes programs
//! with a right that a signature from no developer cannot give (TN3137). Nothing here asks for the other
//! one, and the system leaves it out for a program without that right.
//!
//! An item trusts the program that made it. A secret is therefore kept by deleting the item and making
//! another: changed in place, it would go on to trust the version of the app that made it first, and the
//! system would ask about each read of this one.
//!
//! What the system does not give without a question, it asks for in a window of its own.
//! [`with_asking`] turns that off for a read that may not ask: by the old switch of the keychain, for the
//! attribute that says so (`kSecUseAuthenticationUI`) is for the other keychain. To keep a secret and to
//! forget one may ask: the person has just told the app to, and a keychain that is locked takes nothing.

use std::ptr::{self, NonNull};
use std::slice;
use std::sync::{Arc, Mutex};

use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFData, CFDictionary, CFRetained, CFString, CFType,
};
use objc2_security::{
    SecItemAdd, SecItemCopyMatching, SecItemDelete, SecKeychain, errSecAuthFailed, errSecDecode,
    errSecInteractionNotAllowed, errSecInteractionRequired, errSecItemNotFound, errSecSuccess,
    errSecUserCanceled, kSecAttrAccount, kSecAttrLabel, kSecAttrService, kSecClass,
    kSecClassGenericPassword, kSecMatchLimit, kSecMatchLimitAll, kSecMatchLimitOne,
    kSecReturnAttributes, kSecReturnData, kSecValueData,
};
use rf_core::Secret;
use rf_core::identity::{DISPLAY_NAME, SECRET_PREFIX};
use zeroize::Zeroize;

use super::rules::{Asking, from_keychain, readable, status, with_asking};
use super::{NoSecret, SecretStore};

// The numbers that are tested on every system are this one's.
const _: () = assert!(
    status::NOT_FOUND == errSecItemNotFound
        && status::CANCELLED == errSecUserCanceled
        && status::NOT_AUTHORIZED == errSecAuthFailed
        && status::MAY_NOT_ASK == errSecInteractionNotAllowed
        && status::HAS_TO_ASK == errSecInteractionRequired
);

/// A dictionary that says which items are meant, and what of them.
type Query = CFRetained<CFDictionary<CFString, CFType>>;

/// Does `work` with the keychain while it may ask, or may not. One thread at a time, for the whole
/// process has one switch: the others wait, for the person too. What the system makes on the way goes at
/// the end, and not with the thread.
fn in_turn<T>(may_ask: bool, work: impl FnOnce() -> Result<T, NoSecret>) -> Result<T, NoSecret> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    with_asking(&ONE_AT_A_TIME, &KeychainAsks, may_ask, || {
        autoreleasepool(|_| work())
    })
}

pub(super) fn store() -> Arc<dyn SecretStore> {
    Arc::new(System::of_the_app())
}

pub(super) fn forget_all() -> Result<(), NoSecret> {
    System::of_the_app().forget_all()
}

/// The generic passwords of one `service`.
#[derive(Debug)]
pub(super) struct System {
    service: String,
}

impl System {
    fn of_the_app() -> Self {
        Self {
            service: format!("{SECRET_PREFIX}secrets"),
        }
    }

    /// A place of its own for a test.
    #[cfg(test)]
    pub(super) fn at(place: &str) -> Self {
        Self {
            service: format!("{SECRET_PREFIX}{place}"),
        }
    }

    /// The item with this `name`, or all of the service, and what `more` the call is told.
    fn items(&self, name: Option<&str>, more: &[(&CFString, &CFType)]) -> Query {
        // SAFETY: immutable string constants of the Security framework.
        let (class, password, service, account) = unsafe {
            (
                kSecClass,
                kSecClassGenericPassword,
                kSecAttrService,
                kSecAttrAccount,
            )
        };
        let own_service = CFString::from_str(&self.service);
        let own_account = name.map(CFString::from_str);
        let mut told: Vec<(&CFString, &CFType)> = vec![(class, password), (service, &own_service)];
        if let Some(own_account) = &own_account {
            told.push((account, own_account));
        }
        told.extend_from_slice(more);
        let (keys, values): (Vec<&CFString>, Vec<&CFType>) = told.into_iter().unzip();
        CFDictionary::from_slices(&keys, &values)
    }

    /// The names of all items, as far as the keychain tells them.
    fn names(&self) -> Vec<String> {
        // SAFETY: immutable string constants of the Security framework.
        let (limit, all, attributes, account) = unsafe {
            (
                kSecMatchLimit,
                kSecMatchLimitAll,
                kSecReturnAttributes,
                kSecAttrAccount,
            )
        };
        let query = self.items(None, &[(limit, all), (attributes, CFBoolean::new(true))]);
        let Some(found) = copied(&query)
            .ok()
            .flatten()
            .and_then(|found| found.downcast::<CFArray>().ok())
        else {
            return Vec::new();
        };
        // SAFETY: an array of the Security framework has objects in it.
        let found = unsafe { found.cast_unchecked::<CFType>() };
        found
            .iter()
            .filter_map(|item| {
                let item = item.downcast::<CFDictionary>().ok()?;
                // SAFETY: the attributes of an item have strings for keys, and objects for values.
                let item = unsafe { item.cast_unchecked::<CFString, CFType>() };
                let name = item.get(account)?.downcast::<CFString>().ok()?;
                Some(name.to_string())
            })
            .collect()
    }

    /// Each by its name first, for one that the keychain keeps would keep those behind it. Whether all
    /// are gone is what the keychain says of the service in the end. A person who says no is not asked
    /// about the next one.
    pub(super) fn forget_all(&self) -> Result<(), NoSecret> {
        in_turn(true, || {
            for name in self.names() {
                if deleted(&self.items(Some(&name), &[])) == Err(NoSecret::Refused) {
                    return Err(NoSecret::Refused);
                }
            }
            deleted(&self.items(None, &[]))
        })
    }
}

impl SecretStore for System {
    fn save(&self, name: &str, secret: &Secret) -> Result<(), NoSecret> {
        // SAFETY: immutable string constants of the Security framework.
        let (data, label) = unsafe { (kSecValueData, kSecAttrLabel) };
        // What the system calls the item when it asks about it.
        let shown = CFString::from_static_str(DISPLAY_NAME);
        in_turn(true, || {
            deleted(&self.items(Some(name), &[]))?;
            let bytes = Wiped(CFData::from_bytes(secret.expose().as_bytes()));
            let item = self.items(Some(name), &[(data, &bytes.0), (label, &shown)]);
            // SAFETY: the values are of the types that their keys ask for, and no result is asked for.
            let status = unsafe { SecItemAdd(item.as_opaque(), ptr::null_mut()) };
            if status == errSecSuccess {
                Ok(())
            } else {
                Err(from_keychain(status, true))
            }
        })
    }

    fn read(&self, name: &str, may_ask: bool) -> Result<Secret, NoSecret> {
        // SAFETY: immutable string constants of the Security framework.
        let (limit, one, data) = unsafe { (kSecMatchLimit, kSecMatchLimitOne, kSecReturnData) };
        in_turn(may_ask, || {
            let query = self.items(Some(name), &[(limit, one), (data, CFBoolean::new(true))]);
            let found = copied(&query).map_err(|status| from_keychain(status, may_ask))?;
            let bytes = found
                .and_then(|found| found.downcast::<CFData>().ok())
                .map(Wiped);
            bytes
                // SAFETY: nobody changes the data while they are looked at.
                .and_then(|bytes| readable(unsafe { bytes.0.as_bytes_unchecked() }))
                .ok_or(NoSecret::Failed(errSecDecode))
        })
    }

    /// Asks for what is written on the item, which is no secret. A keychain that would have to ask even
    /// about that has something there.
    fn is_there(&self, name: &str) -> bool {
        // SAFETY: immutable string constants of the Security framework.
        let (limit, one, attributes) =
            unsafe { (kSecMatchLimit, kSecMatchLimitOne, kSecReturnAttributes) };
        let found = in_turn(false, || {
            let yes = CFBoolean::new(true);
            let query = self.items(Some(name), &[(limit, one), (attributes, yes)]);
            copied(&query).map_err(|status| from_keychain(status, false))
        });
        matches!(found, Ok(_) | Err(NoSecret::MustAsk))
    }

    fn forget(&self, name: &str) -> Result<(), NoSecret> {
        in_turn(true, || deleted(&self.items(Some(name), &[])))
    }

    fn lasts(&self) -> bool {
        true
    }
}

/// What the keychain has for `query`, or the status that says why it gives nothing.
fn copied(query: &Query) -> Result<Option<CFRetained<CFType>>, i32> {
    let mut found: *const CFType = ptr::null();
    // SAFETY: the values are of the types that their keys ask for, and `found` is a live variable.
    let status = unsafe { SecItemCopyMatching(query.as_opaque(), &raw mut found) };
    // SAFETY: what a function with "Copy" in its name gives is the caller's to release.
    let found = NonNull::new(found.cast_mut()).map(|found| unsafe { CFRetained::from_raw(found) });
    if status == errSecSuccess {
        Ok(found)
    } else {
        Err(status)
    }
}

/// Deletes all items that `query` means, in a turn that may ask. None is there is `Ok`.
///
/// Again and again, until the keychain finds none: the one in a file deletes the first that it finds,
/// unlike what the header says of both, and there may be one of the same name in each keychain that the
/// person has.
fn deleted(query: &Query) -> Result<(), NoSecret> {
    /// Many more than there are. A keychain that says each time that it did, and does not, ends here.
    const MOST: usize = 1000;

    for _ in 0..MOST {
        // SAFETY: the values are of the types that their keys ask for.
        let status = unsafe { SecItemDelete(query.as_opaque()) };
        if status == errSecItemNotFound {
            return Ok(());
        }
        if status != errSecSuccess {
            return Err(from_keychain(status, true));
        }
    }
    Err(NoSecret::Failed(errSecSuccess))
}

/// Bytes of a secret that `CoreFoundation` holds. They are wiped before it frees them, which it does
/// without. The copies that the system makes for itself on the way to the keychain are out of reach.
struct Wiped(CFRetained<CFData>);

impl Drop for Wiped {
    fn drop(&mut self) {
        let (start, length) = (self.0.byte_ptr().cast_mut(), self.0.len());
        if !start.is_null() {
            // SAFETY: the data is a copy of `length` bytes that was made for this call, in memory that
            // `CoreFoundation` allocated in this process. Nobody else has it any more, or reads it.
            unsafe { slice::from_raw_parts_mut(start, length) }.zeroize();
        }
    }
}

/// Whether the keychains in files may ask the person, in this process.
struct KeychainAsks;

#[allow(
    deprecated,
    reason = "the keychains in files are as old as it is, and have no other switch"
)]
impl Asking for KeychainAsks {
    fn is_on(&self) -> bool {
        let mut is_on = 1;
        // SAFETY: `is_on` is a live variable.
        let status = unsafe { SecKeychain::user_interaction_allowed(NonNull::from(&mut is_on)) };
        // As every process begins, when it does not say.
        status != errSecSuccess || is_on != 0
    }

    fn turn(&self, on: bool) -> Result<(), NoSecret> {
        // SAFETY: changes a setting of this process.
        let status = unsafe { SecKeychain::set_user_interaction_allowed(on) };
        if status == errSecSuccess {
            Ok(())
        } else {
            Err(NoSecret::Failed(status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_is_named_after_the_app() {
        let service = System::of_the_app().service;
        assert_eq!(service.strip_prefix(SECRET_PREFIX), Some("secrets"));
        assert_ne!(System::at("secrets-test").service, service);
    }

    /// The query of one item names it, and that of all names none: no more is deleted than is meant.
    #[test]
    fn a_query_means_one_item_or_the_service() {
        let store = System::at("secrets-test");
        // SAFETY: an immutable string constant of the Security framework.
        let account = unsafe { kSecAttrAccount };
        let (one, all) = (store.items(Some("ai.one"), &[]), store.items(None, &[]));
        let named = one
            .get(account)
            .and_then(|name| name.downcast::<CFString>().ok());
        assert_eq!(
            named.map(|name| name.to_string()).as_deref(),
            Some("ai.one")
        );
        assert_eq!((one.len(), all.len()), (3, 2));
        assert!(!all.contains_key(account));
    }

    #[test]
    fn wiped_bytes_are_zeros() {
        let data = CFData::from_bytes(b"sk-0123456789");
        let kept = data.clone();
        drop(Wiped(data));
        assert_eq!(kept.to_vec(), [0; 13]);
        drop(Wiped(CFData::from_bytes(b"")));
    }
}
