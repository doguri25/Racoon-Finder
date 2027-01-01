//! PDF files: their pages, their password, their size and their text.
//!
//! `lopdf` takes them apart. What is made of their objects is a new file with those that it needs, all
//! numbered anew ([`copy`]); nothing is changed in a file as it is. What pages say and show is read by
//! `rf_preview::pdf`, as everywhere else in the app.

mod beside;
mod book;
mod copy;
mod form;
mod layers;
mod lock;
mod open;
mod outline;
mod ranges;
mod read;
mod scan;
mod smaller;
mod target;
#[cfg(test)]
pub mod tests;
mod tree;

use std::ffi::OsString;

use lopdf::Document;
use rf_preview::guarded;
use rf_vfs::CancelToken;

use crate::text::{Gathered, NoText};
use crate::work::{Work, share};
use crate::{Made, NotMade, Password, PictureFormat, What, whole};
use book::Book;
use lock::Lock;
use open::Opened;

// What is made is called after its source and one of these, which are the same in all languages. Who
// gives the files their names knows what was asked for, and of how many files, and says it in words.
const MERGED: &str = "_merged.pdf";
const LOCKED: &str = "_locked.pdf";
const UNLOCKED: &str = "_unlocked.pdf";
const SMALLER: &str = "_smaller.pdf";

/// The file of `work`. When one of several is why there is none, `blamed` is its place.
pub(crate) fn make(work: &mut Work<'_>, blamed: &mut usize) -> Result<Vec<Made>, NotMade> {
    whole::checkpoint(work)?;
    match work.what {
        What::Pick(pages) => picked(work, pages),
        What::Merged => merged(work, blamed),
        What::Locked => locked(work),
        What::Unlocked => unlocked(work),
        What::Smaller { at_most } => {
            let (new, lock) = smaller::made(work, *at_most)?;
            let name = work.named(SMALLER);
            written(work, name, new, lock.as_ref())
        }
        What::Text => read::text(work),
        What::Pages(format) => {
            let bytes = whole::bytes(work, 0, open::LARGEST)?;
            pages(work, bytes, *format)
        }
        _ => Err(NotMade::Broken),
    }
}

/// A folder with a picture of every page of the PDF file in `bytes`, for the sources of `work`, which it
/// may have been made of.
pub(crate) fn pages(
    work: &mut Work<'_>,
    bytes: Vec<u8>,
    format: PictureFormat,
) -> Result<Vec<Made>, NotMade> {
    read::pages(work, bytes, format)
}

/// Keeps what is written on the pages of the PDF file in `bytes`, and what it has beside them.
pub(crate) fn words(
    bytes: Vec<u8>,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NoText> {
    Ok(read::words(bytes, gathered, cancel)?)
}

/// A file with the pages that `list` asks for: `1-3, 5`.
fn picked(work: &mut Work<'_>, list: &str) -> Result<Vec<Made>, NotMade> {
    let opened = open::source(work, 0, &mut { open::LARGEST })?;
    (work.tell)(0.4);
    let ranges = ranges::read(list, opened.pages.len())?;
    let mut book = Book::new();
    book.take(
        opened.document,
        &opened.pages,
        &ranges.pages,
        false,
        work.cancel,
    )?;
    (work.tell)(0.7);
    let name = work.named(&format!("_{}.pdf", ranges.label));
    let new = New {
        document: book.done(),
        pages: ranges.pages.len(),
        is_partial: opened.is_partial,
    };
    written(work, name, new, opened.lock.as_ref())
}

/// One file with the pages of all.
fn merged(work: &mut Work<'_>, blamed: &mut usize) -> Result<Vec<Made>, NotMade> {
    let mut book = Book::new();
    let mut left = open::LARGEST;
    let mut lock: Option<Lock> = None;
    let (mut pages, mut is_partial) = (0, false);
    let count = work.sources.len();
    for index in 0..count {
        *blamed = index;
        (work.tell)(share(index, count));
        whole::checkpoint(work)?;
        let opened = open::source(work, index, &mut left)?;
        let order: Vec<usize> = (0..opened.pages.len()).collect();
        book.take(opened.document, &opened.pages, &order, true, work.cancel)?;
        pages += order.len();
        is_partial |= opened.is_partial;
        // What nobody may open without a password does not get out by this. One that is locked against
        // changes alone has less to say.
        let is_closed = |lock: &Lock| !lock.opens_with("");
        if let Some(new) = opened.lock
            && lock
                .as_ref()
                .is_none_or(|lock| is_closed(&new) && !is_closed(lock))
        {
            lock = Some(new);
        }
    }
    // What goes wrong from here on is the fault of none of them.
    *blamed = 0;
    let name = work.named(MERGED);
    let new = New {
        document: book.done(),
        pages,
        is_partial,
    };
    written(work, name, new, lock.as_ref())
}

/// A file that opens with the password only.
fn locked(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let password = work.passwords.first().map_or("", Password::text);
    if password.is_empty() {
        return Err(NotMade::Password);
    }
    let opened = open::source(work, 0, &mut { open::LARGEST })?;
    // Who cannot take a lock off cannot put another in its place.
    let old = opened.lock.as_ref();
    if old.is_some_and(|lock| !lock.comes_off_with(password)) {
        return Err(NotMade::Password);
    }
    let new = anew(work, opened)?;
    let lock = Lock::new(password)?;
    let name = work.named(LOCKED);
    written(work, name, new, Some(&lock))
}

/// A file that opens for everyone.
fn unlocked(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let opened = open::source(work, 0, &mut { open::LARGEST })?;
    let lock = opened.lock.as_ref().ok_or(NotMade::Nothing)?;
    let mut passwords = work.passwords.iter().map(Password::text);
    if !lock.comes_off_with("") && !passwords.any(|password| lock.comes_off_with(password)) {
        return Err(NotMade::Password);
    }
    let new = anew(work, opened)?;
    let name = work.named(UNLOCKED);
    written(work, name, new, None)
}

/// A file that is still to be written.
struct New {
    document: Document,
    /// How many pages it is to have.
    pages: usize,
    /// Whether it lacks something that its source has, or once had.
    is_partial: bool,
}

/// All of the file that is needed, without its signatures.
fn anew(work: &mut Work<'_>, opened: Opened) -> Result<New, NotMade> {
    (work.tell)(0.2);
    let mut document = opened.document;
    let was_signed = form::unsign(&mut document);
    let document = copy::whole(document, work.cancel)?;
    Ok(New {
        document,
        pages: opened.pages.len(),
        is_partial: opened.is_partial || was_signed,
    })
}

/// The file `name` as `new` is, with `lock` on it.
fn written(
    work: &mut Work<'_>,
    name: OsString,
    new: New,
    lock: Option<&Lock>,
) -> Result<Vec<Made>, NotMade> {
    whole::checkpoint(work)?;
    let mut document = new.document;
    // Rather none than one that lacks a page.
    if tree::pages(&mut document)?.len() != new.pages {
        return Err(NotMade::Broken);
    }
    match lock {
        Some(lock) => lock.put(&mut document)?,
        None => lock::mark(&mut document)?,
    }
    let mut made = whole::one(work, name, |file| {
        let written = guarded(|| open::write(&mut document, file));
        Ok(written.ok_or(NotMade::Broken)??)
    })?;
    for made in &mut made {
        made.is_partial = new.is_partial;
    }
    Ok(made)
}
