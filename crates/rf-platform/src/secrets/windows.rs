#![allow(unsafe_code, reason = "Credential Manager FFI")]

//! Windows Credential Manager: a generic credential for each secret, whose target is the prefix of the
//! app's secrets and the secret's own name. It stays on this computer (`CRED_PERSIST_LOCAL_MACHINE`)
//! instead of going with the user's profile to others, and the system never asks about it.
//!
//! What the system hands out has the secrets in it, also when only the names are wanted
//! (`CredEnumerateW`): [`Block`] wipes them before it gives the memory back.

use std::ffi::{OsStr, c_void};
use std::sync::Arc;
use std::{ptr, slice};

use rf_core::Secret;
use rf_core::identity::SECRET_PREFIX;
use windows::Win32::Foundation::{ERROR_BAD_LENGTH, ERROR_INVALID_DATA, WIN32_ERROR};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW,
    CredFree, CredReadW, CredWriteW,
};
use windows::core::{Error, PCWSTR, PWSTR};
use zeroize::Zeroize;

use super::rules::{forget_each, from_win32, full_name, is_named_after, readable};
use super::{NoSecret, SecretStore};
use crate::win_util::wide;

pub(super) fn store() -> Arc<dyn SecretStore> {
    Arc::new(System::of_the_app())
}

pub(super) fn forget_all() -> Result<(), NoSecret> {
    System::of_the_app().forget_all()
}

/// The credentials whose targets begin with `prefix`.
#[derive(Debug)]
pub(super) struct System {
    prefix: String,
}

impl System {
    fn of_the_app() -> Self {
        Self {
            prefix: SECRET_PREFIX.to_owned(),
        }
    }

    /// A place of its own for a test, below the app's: what a test left there goes with the app.
    #[cfg(test)]
    pub(super) fn at(place: &str) -> Self {
        Self {
            prefix: format!("{SECRET_PREFIX}{place}."),
        }
    }

    fn target(&self, name: &str) -> Vec<u16> {
        wide(OsStr::new(&full_name(&self.prefix, name)))
    }

    fn found(&self, name: &str) -> Result<Block, NoSecret> {
        let target = self.target(name);
        let mut found = ptr::null_mut();
        // SAFETY: the target ends in a zero and outlives the call, which writes to a live variable.
        unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &raw mut found,
            )
        }
        .map_err(|error| told(&error))?;
        // SAFETY: the call was successful, so `found` is a block of the system's with one credential, which
        // is ours to free.
        Ok(unsafe { Block::new(found.cast(), vec![found]) })
    }

    pub(super) fn forget_all(&self) -> Result<(), NoSecret> {
        let all = wide(OsStr::new(&full_name(&self.prefix, "*")));
        let (mut count, mut found) = (0, ptr::null_mut());
        // SAFETY: the filter ends in a zero and outlives the call, which writes to live variables.
        let listed =
            unsafe { CredEnumerateW(PCWSTR(all.as_ptr()), None, &raw mut count, &raw mut found) };
        match listed.map_err(|error| told(&error)) {
            Err(NoSecret::Missing) => return Ok(()),
            listed => listed?,
        }
        // SAFETY: the call was successful, so `found` is a block of the system's that begins with `count`
        // pointers to the credentials behind them, and is ours to free.
        let block = unsafe {
            let each = slice::from_raw_parts(found, count as usize).to_vec();
            Block::new(found.cast(), each)
        };
        let of_the_app = block.credentials().filter(|credential| {
            // The filter is the system's to read: what is deleted is looked at here too.
            credential.Type == CRED_TYPE_GENERIC
                && target_of(credential).is_some_and(|full| is_named_after(&self.prefix, &full))
        });
        forget_each(of_the_app, |credential| {
            // SAFETY: the target is a text of the block, which is still there.
            unsafe { delete(PCWSTR(credential.TargetName.0)) }
        })
    }
}

impl SecretStore for System {
    fn save(&self, name: &str, secret: &Secret) -> Result<(), NoSecret> {
        let bytes = secret.expose().as_bytes();
        let (mut target, mut user) = (self.target(name), wide(OsStr::new(name)));
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            // By its size: a secret does not end in a zero.
            CredentialBlobSize: u32::try_from(bytes.len())
                .map_err(|_| NoSecret::Failed(number(ERROR_BAD_LENGTH)))?,
            CredentialBlob: bytes.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            // Shown beside the target where a person looks at the credentials.
            UserName: PWSTR(user.as_mut_ptr()),
            ..CREDENTIALW::default()
        };
        // SAFETY: the texts end in a zero, the secret is as long as is said, and all of them outlive the
        // call, which only reads them and takes the place of a credential with the same target.
        unsafe { CredWriteW(&raw const credential, 0) }.map_err(|error| told(&error))
    }

    fn read(&self, name: &str, _may_ask: bool) -> Result<Secret, NoSecret> {
        let found = self.found(name)?;
        found
            .credentials()
            .next()
            .and_then(|credential| readable(blob_of(credential)))
            .ok_or(NoSecret::Failed(number(ERROR_INVALID_DATA)))
    }

    fn is_there(&self, name: &str) -> bool {
        self.found(name).is_ok()
    }

    fn forget(&self, name: &str) -> Result<(), NoSecret> {
        let target = self.target(name);
        // SAFETY: the target ends in a zero and outlives the call.
        unsafe { delete(PCWSTR(target.as_ptr())) }
    }

    fn lasts(&self) -> bool {
        true
    }
}

/// Deletes the generic credential with this `target`. None is there is `Ok`.
///
/// # Safety
/// `target` is a text that ends in a zero, and lives until this returns.
unsafe fn delete(target: PCWSTR) -> Result<(), NoSecret> {
    // SAFETY: the caller's promise.
    match unsafe { CredDeleteW(target, CRED_TYPE_GENERIC, None) }.map_err(|error| told(&error)) {
        Err(NoSecret::Missing) => Ok(()),
        done => done,
    }
}

/// Memory of the system with credentials in it. Their secrets are wiped before it goes back.
struct Block {
    start: *const c_void,
    credentials: Vec<*mut CREDENTIALW>,
}

impl Block {
    /// # Safety
    /// `start` is a block that `CredReadW` or `CredEnumerateW` gave and nobody else frees, and
    /// `credentials` are all those in it.
    unsafe fn new(start: *const c_void, credentials: Vec<*mut CREDENTIALW>) -> Self {
        Self { start, credentials }
    }

    fn credentials(&self) -> impl Iterator<Item = &CREDENTIALW> {
        // SAFETY: they are in the block, which lives as long as `self` and is changed by nobody until then.
        self.credentials
            .iter()
            .map(|credential| unsafe { &**credential })
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        for credential in self.credentials() {
            if !credential.CredentialBlob.is_null() {
                // SAFETY: the blob is as long as its credential says, in memory of this process that the
                // system allocated for this call, and the slices of it that were lent have ended.
                unsafe {
                    slice::from_raw_parts_mut(
                        credential.CredentialBlob,
                        credential.CredentialBlobSize as usize,
                    )
                }
                .zeroize();
            }
        }
        // SAFETY: the block is the system's to free, and nothing of it is used from here on.
        unsafe { CredFree(self.start) };
    }
}

fn blob_of(credential: &CREDENTIALW) -> &[u8] {
    if credential.CredentialBlob.is_null() {
        return &[];
    }
    // SAFETY: the blob is as long as its credential says, and lives in the same block.
    unsafe {
        slice::from_raw_parts(
            credential.CredentialBlob,
            credential.CredentialBlobSize as usize,
        )
    }
}

fn target_of(credential: &CREDENTIALW) -> Option<String> {
    if credential.TargetName.is_null() {
        return None;
    }
    // SAFETY: the target ends in a zero, and lives in the same block.
    Some(String::from_utf16_lossy(unsafe {
        credential.TargetName.as_wide()
    }))
}

/// Without the system's text, which is no error's to show.
fn told(error: &Error) -> NoSecret {
    from_win32(error.code().0.cast_unsigned())
}

fn number(error: WIN32_ERROR) -> i32 {
    error.0.cast_signed()
}
