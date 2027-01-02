//! What the app does with the services of AI that a person uses with a key of their own (AI-01 to AI-09).
//! What is asked, and how, is the crate `rf_ai`; here is what belongs to the app:
//!
//! - [`desk::Desk`], of which the app has one: the keys, and what is asked right now.
//! - [`lines::Sent`]: what goes out, as the list shows it before it goes.
//! - [`never::Never`]: the folders whose files are never sent.
//! - What the person chose is in the settings ([`AiSettings`]).
//!
//! It is off at first. Until it is switched on no thread is started for it, and neither a file nor the
//! system's store of keys is read.

pub mod desk;
pub mod lines;
pub mod never;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use rf_ai::{Curl, NoVeil, Veil};
use rf_core::InstallMode;
use rf_platform::secrets;

use crate::settings::AiSettings;
use desk::Desk;

/// What hides names in a text before it goes out, and puts them back into the answer. One for each errand.
pub fn veil() -> Box<dyn Veil> {
    Box::new(NoVeil)
}

/// The desk of an app that is installed in this `mode`. Nothing is read and nothing is started for it.
pub fn desk(mode: InstallMode) -> Desk {
    // A build for a trial does not touch the keys of the person who tries it.
    let mode = if cfg!(feature = "trial") {
        InstallMode::Portable
    } else {
        mode
    };
    Desk::new(secrets::store(mode), Arc::new(Curl::new()))
}

/// Readies `desk` as the app starts with the settings `ai`: it opens when AI is on. Where no key outlives
/// the app, what the settings say of stored ones is of another computer, and goes.
pub fn start(desk: &Desk, ai: &mut AiSettings) {
    if !desk.lasts() {
        ai.keyed.clear();
    }
    if ai.may_go() {
        desk.open();
    }
}
