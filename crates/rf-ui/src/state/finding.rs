//! What the field of a viewer's search says, and what was found for it: the text viewer's (VIEW-06)
//! and the PDF viewer's (VIEW-05).
//!
//! The viewer gives each search a number and its worker the [`Search`]; what the worker finds comes
//! back through [`Finding::found`].

use rf_preview::text::Hit;
use rf_search::ContentPattern;

use super::text_search::{Ended, Hits, Point, Search, Searched, Turn};

/// How the search is written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wording {
    pub text: String,
    pub regex: bool,
    pub exact_case: bool,
}

/// How far a search is, for the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tally {
    /// Nothing is looked for.
    Nothing,
    Wrong,
    /// So many so far.
    Looking(usize),
    /// Which one of how many.
    All(usize, usize),
    None,
    /// More than are counted.
    Many(usize),
}

/// Where going on leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Going {
    /// To this place.
    To(Hit),
    /// The worker is to look on from the current place.
    Look,
    Nowhere,
}

/// A search of a viewer.
#[derive(Debug, Default)]
pub struct Finding {
    wording: Wording,
    /// The wording is no regular expression.
    wrong: bool,
    /// Where the search began, which more letters begin at again.
    from: Point,
    /// It is looked for among the bytes of the file, which show as such.
    in_bytes: bool,
    /// The first place that is found is not gone to: the file was read again, and what shows stays.
    stays: bool,
    searched: Option<Searched>,
    /// The place the search was at when it was closed: the key for the next one goes on from there.
    last: Option<Hit>,
}

impl Finding {
    pub fn wording(&self) -> &Wording {
        &self.wording
    }

    /// Something is looked for.
    pub fn is_on(&self) -> bool {
        self.searched.is_some()
    }

    /// The place that is gone to.
    pub fn current(&self) -> Option<Hit> {
        self.searched.as_ref().and_then(Searched::current)
    }

    pub fn searched(&self) -> Option<&Searched> {
        self.searched.as_ref()
    }

    /// What is looked for is looked for among bytes from now on, or in text.
    /// Whether that is another way than before.
    pub fn look_in_bytes(&mut self, in_bytes: bool) -> bool {
        std::mem::replace(&mut self.in_bytes, in_bytes) != in_bytes
    }

    /// The search begins at `from` when it is written anew.
    pub fn begin_at(&mut self, from: Point) {
        self.from = from;
    }

    /// The file ends with the row `last` now: the search begins there at the latest.
    pub fn begin_by(&mut self, last: u64) {
        let last = Point { row: last, at: 0 };
        self.from = self.from.min(last);
    }

    /// The same row has other letters now: the search begins with the whole of it, and there is no
    /// place any more to go on from.
    pub fn rows_changed(&mut self) {
        self.from.at = 0;
        self.last = None;
    }

    /// The search is written so now; whether that is something else than before.
    pub fn write(&mut self, wording: Wording) -> bool {
        let is_new = wording != self.wording || self.searched.is_none();
        self.wording = wording;
        is_new
    }

    /// `words` are looked for as they are: no pattern is meant.
    pub fn write_words(&mut self, words: String) {
        self.wording.text = words;
        self.wording.regex = false;
    }

    /// The search `number` for what is written, from where it began, or on from `past`; `None` when
    /// there is nothing to look for.
    pub fn look(&mut self, number: u64, past: Option<Hit>, back: bool) -> Option<Search> {
        let Wording {
            text,
            regex,
            exact_case,
        } = &self.wording;
        let pattern = if self.in_bytes {
            ContentPattern::of_bytes(text, *regex, !exact_case)
        } else {
            ContentPattern::new(text, *regex, !exact_case)
        };
        self.wrong = pattern.is_err();
        self.stays = false;
        let Ok(Some(pattern)) = pattern else {
            self.searched = None;
            return None;
        };
        self.searched = Some(Searched::new(number, pattern.clone(), past));
        Some(Search {
            number,
            pattern,
            from: past.map_or(self.from, |hit| Point::of(&hit)),
            past: past.is_some(),
            back,
        })
    }

    /// The file was read again: what shows stays when the first place is found.
    pub fn stay(&mut self) {
        self.stays = true;
    }

    /// The worker found something; gives the place to go to, if there is one.
    pub fn found(&mut self, hits: Hits) -> Option<Hit> {
        let first = self.searched.as_mut()?.found(hits)?;
        (!std::mem::take(&mut self.stays)).then_some(first)
    }

    /// The next place that was found, or the one before, is the current one from now on.
    pub fn turn(&mut self, back: bool) -> Going {
        let Some(searched) = self.searched.as_mut() else {
            return Going::Nowhere;
        };
        match searched.turn(back) {
            Turn::To(hit) => {
                searched.go(hit);
                self.from = Point::of(&hit);
                Going::To(hit)
            }
            Turn::Ask => Going::Look,
            Turn::Stay => Going::Nowhere,
        }
    }

    /// The place the search that was closed was at, once.
    pub fn take_last(&mut self) -> Option<Hit> {
        self.last.take()
    }

    /// Nothing is looked for any more, until the search goes on from where it was.
    pub fn close(&mut self) {
        self.last = self.searched.take().and_then(|it| it.current());
        self.wrong = false;
    }

    /// The file is read anew: what was found in it is not known any more.
    pub fn drop_found(&mut self) {
        self.searched = None;
    }

    /// How far the search is.
    pub fn tally(&self) -> Tally {
        if self.wrong {
            return Tally::Wrong;
        }
        let Some(searched) = &self.searched else {
            return Tally::Nothing;
        };
        let (count, place) = searched.count();
        match (searched.ended(), place) {
            (None, _) => Tally::Looking(count),
            // Why it was cut short is told in the place of what is known of the file.
            (Some(Ended::Cut), _) if count == 0 => Tally::Nothing,
            (Some(Ended::Enough | Ended::Cut), _) => Tally::Many(count),
            (Some(Ended::All), Some(place)) => Tally::All(place, count),
            (Some(Ended::All), None) => Tally::None,
        }
    }
}
