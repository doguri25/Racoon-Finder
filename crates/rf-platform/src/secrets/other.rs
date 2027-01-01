//! A system whose secure store the app does not use (Linux, which is for development): the secrets are
//! in memory, as a portable copy's are.

use std::sync::Arc;

use super::{InMemory, NoSecret, SecretStore};

pub(super) fn store() -> Arc<dyn SecretStore> {
    Arc::new(InMemory::default())
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "the signature of the systems that have a store"
)]
pub(super) fn forget_all() -> Result<(), NoSecret> {
    Ok(())
}
