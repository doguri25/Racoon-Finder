//! A system without a way to print: Linux, which is for development.

use std::io;

use super::{Pages, Printed, Prints, Wish};
use crate::shell::Owner;

pub const PRINTS: Prints = Prints::Nothing;

fn unsupported() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "nothing is printed here")
}

pub fn print_pages(_owner: Owner, _wish: &Wish<'_>, _pages: &mut dyn Pages) -> io::Result<Printed> {
    Err(unsupported())
}

pub fn print_pdf(
    _owner: Owner,
    _title: &str,
    _bytes: &[u8],
    _password: Option<&str>,
) -> io::Result<()> {
    Err(unsupported())
}
