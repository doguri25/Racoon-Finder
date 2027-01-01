//! AI with the person's own key (PRD 5.23): Claude, `ChatGPT` and Gemini behind one door.
//!
//! - [`Service`] is who is asked, [`model`] which of its models for a [`Grade`], and [`Cost`] what that
//!   costs, by one table that has its date ([`PRICED`]).
//! - What goes out is made here as bytes, and what comes back is read into an [`Answer`] or a
//!   [`Trouble`]. An answer is a stranger's data: its size, its form and its letters are looked at, and the
//!   words of a service about what went wrong are never kept, as they can repeat the key.
//! - [`Client`] asks. Its [`Wire`] is the system's [`Curl`] in the app and a made-up one in the tests, which
//!   never reach a service.
//! - An [`Errand`] is what a person wants: conditions for a search ([`find`]), rules for names ([`rules`]),
//!   names by what is in the files ([`names`]), or an answer about them ([`question`]). [`prepare`] makes an
//!   [`Outgoing`] of it, in which a [`Veil`] has hidden who is meant. What that shows is exactly what goes.
//! - Only what was [`agree`]d to goes, and once: [`gate`] says what the person has to have done for it, and
//!   [`Client::run`] takes the [`Agreed`] away. What it gives back was looked at by the kind of the errand.
//!
//! No UI and no reading of files. Everything that asks blocks, so it is a worker's.

#[cfg(all(feature = "trial", not(debug_assertions)))]
compile_error!("`trial` sends every question to this computer: no release has it");

/// A `Debug` that tells what something is, and nothing of what is in it: that is of the person's files and
/// words, and goes into no log.
macro_rules! tells_nothing {
    ($($kind:ident),+ $(,)?) => {$(
        impl std::fmt::Debug for $kind {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($kind)).finish_non_exhaustive()
            }
        }
    )+};
}

mod answer;
mod clean;
mod client;
mod cost;
pub mod find;
mod key;
pub mod limits;
mod models;
pub mod names;
mod outgoing;
pub mod question;
pub mod rules;
mod run;
mod service;
mod sse;
#[cfg(test)]
mod testing;
mod trouble;
mod veil;
mod wire;

pub use answer::Answer;
pub use clean::{clean_name, clean_text};
pub use client::{Checked, Client};
pub use cost::{Cost, Shown, Used, tokens};
pub use key::{BadKeyText, key_from, looks_like};
pub use models::{Grade, Model, PRICED, Price, model};
pub use outgoing::{
    Agreed, Block, Errand, Gate, Kind, Outgoing, Seen, To, TooMuch, agree, gate, prepare,
};
pub use question::Language;
pub use run::{Found, Spent, Step};
pub use service::{Page, Service, Shape};
pub use trouble::Trouble;
pub use veil::{Covered, Finds, Lifted, NoVeil, Spot, Veil};
pub use wire::{Call, Curl, Head, Wire};
