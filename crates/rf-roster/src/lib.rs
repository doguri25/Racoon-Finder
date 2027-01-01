//! Class lists for teachers: what was pasted from a spreadsheet, a school system or a mail becomes the
//! numbers and names of the pupils ([`paste`]), and they are kept as a text ([`mod@file`]).
//!
//! Nothing here knows a screen, a disk, the network or the time of day: texts and cells come in, and
//! texts go out. What a list says besides numbers and names (phones, addresses, birthdays) shows in the
//! table that was read and never gets into what is kept.
//!
//! Two more things are made of the lists: what is somebody's in a text is found ([`personal`]), and it
//! leaves the text before that goes to an AI, and comes back in the answer ([`mask`]).
//!
//! Every type that holds a name writes its own `Debug`, which tells how many there are and never which:
//! a name must not get into a log, an error or the text of a panic. For the same reason no text is cut
//! here at a place that was only counted: a wrong one would end in a panic that quotes the text.
//!
//! The Korean words that the reading needs are in `words/*.txt`, not in the code.

mod class;
pub mod file;
mod fold;
mod key;
mod letters;
pub mod mask;
pub mod matching;
mod names;
pub mod naming;
mod near;
mod particle;
pub mod paste;
pub mod personal;
pub mod tally;
mod words;

pub use class::{Class, ClassId, MOST_CLASSES, MOST_PUPILS, Pupil, PupilId, Roster, TooMany, Who};
pub use key::{key, shown};
