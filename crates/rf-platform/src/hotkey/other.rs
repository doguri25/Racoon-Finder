//! No keys for every program: see the module above.

use super::{HotKey, HotKeyError};

/// There is none.
pub(super) enum Claim {}

pub(super) fn claim(_keys: HotKey, _pressed: Box<dyn Fn()>) -> Result<Claim, HotKeyError> {
    Err(HotKeyError::Unsupported)
}
