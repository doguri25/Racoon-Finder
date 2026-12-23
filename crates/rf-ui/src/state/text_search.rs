//! What was found in the file of the text viewer (VIEW-06) or of the PDF viewer (VIEW-05), whose
//! rows are its pages, and which of it is the next one.
//!
//! The worker (`file_reader`) goes from where the search began to the end of the file
//! and then round from its start, and tells what it finds as it goes. So the first place shows at
//! once in a file of any length, and going on from place to place needs no reading once they are
//! all known.

use rf_preview::text::Hit;
use rf_search::ContentPattern;

/// A place in the text: a byte of the text of the row that begins at `row`. The end of the file is
/// the row that would begin there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub row: u64,
    pub at: usize,
}

impl Point {
    pub fn of(hit: &Hit) -> Point {
        Point {
            row: hit.row,
            at: hit.at,
        }
    }
}

/// How many places are counted.
pub const MOST_HITS: usize = 100_000;

/// What the worker looks for.
#[derive(Clone, Debug)]
pub struct Search {
    /// The number of the search: it comes back with what was found.
    pub number: u64,
    pub pattern: ContentPattern,
    pub from: Point,
    /// A place that begins at `from` is not it.
    pub past: bool,
    /// The nearest place before `from` is wanted first, and what follows from there on.
    pub back: bool,
}

/// Why a search ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It went through the whole file.
    All,
    /// It found [`MOST_HITS`].
    Enough,
    /// The file could not be read on.
    Cut,
}

/// What the worker found since it told last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hits {
    pub number: u64,
    /// In the order of the file.
    pub hits: Vec<Hit>,
    /// They come before where the search began: it went round the end of the file.
    pub round: bool,
    pub ended: Option<Ended>,
}

/// Where going on leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    To(Hit),
    /// The worker has to look.
    Ask,
    Stay,
}

/// A search and what it found.
#[derive(Clone, Debug)]
pub struct Searched {
    number: u64,
    pattern: ContentPattern,
    /// The places from where it began to the end of the file, and those before.
    after: Vec<Hit>,
    before: Vec<Hit>,
    ended: Option<Ended>,
    current: Option<Hit>,
    /// Nothing was found yet since it began: the first place that is will be the current one.
    fresh: bool,
}

impl Searched {
    /// The search numbered `number`, which has found nothing yet; `current` stays marked until it
    /// does.
    pub fn new(number: u64, pattern: ContentPattern, current: Option<Hit>) -> Searched {
        Searched {
            number,
            pattern,
            after: Vec::new(),
            before: Vec::new(),
            ended: None,
            current,
            fresh: true,
        }
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn pattern(&self) -> &ContentPattern {
        &self.pattern
    }

    /// The place that is gone to.
    pub fn current(&self) -> Option<Hit> {
        self.current
    }

    pub fn ended(&self) -> Option<Ended> {
        self.ended
    }

    /// How many places are known, and which of them the current one is, from 1, once that is sure.
    pub fn count(&self) -> (usize, Option<usize>) {
        let all = self.before.len() + self.after.len();
        let current = self.current.filter(|_| self.ended == Some(Ended::All));
        let place = current.and_then(|current| {
            let before = self.before.binary_search(&current);
            let after = || self.after.binary_search(&current);
            before
                .or_else(|_| after().map(|at| self.before.len() + at))
                .ok()
        });
        (all, place.map(|place| place + 1))
    }

    /// The places that were found in the row `row`, in its order.
    pub fn in_row(&self, row: u64) -> impl Iterator<Item = &Hit> {
        let of = |hits: &[Hit]| {
            let from = hits.partition_point(|hit| hit.row < row);
            from..from + hits[from..].partition_point(|hit| hit.row == row)
        };
        let before = &self.before[of(&self.before)];
        before.iter().chain(&self.after[of(&self.after)])
    }

    /// The worker found `hits`; gives the place to go to, when it is the first.
    pub fn found(&mut self, hits: Hits) -> Option<Hit> {
        if hits.number != self.number {
            return None;
        }
        self.ended = hits.ended;
        let first = hits.hits.first().copied();
        if hits.round {
            self.before.extend(hits.hits);
        } else {
            self.after.extend(hits.hits);
        }
        if !self.fresh {
            return None;
        }
        if first.is_some() || hits.ended.is_some() {
            (self.fresh, self.current) = (false, first);
        }
        first
    }

    /// The next place, or the one before when `back`; round the end of the file.
    pub fn turn(&self, back: bool) -> Turn {
        let Some(current) = self.current.filter(|_| !self.fresh) else {
            return Turn::Stay;
        };
        let all = self.ended == Some(Ended::All);
        // What follows the current place, and what comes before it, nearest first; what is behind
        // them is known only when the search went through the whole file.
        let next = |hits: &[Hit]| {
            let at = hits.partition_point(|hit| *hit <= current);
            hits.get(at).copied()
        };
        let last = |hits: &[Hit]| {
            let at = hits.partition_point(|hit| *hit < current);
            at.checked_sub(1).map(|at| hits[at])
        };
        let is_round = self.before.last().is_some_and(|hit| current <= *hit);
        let near = match (back, is_round) {
            (false, true) => next(&self.before).or(self.after.first().copied()),
            (false, false) => next(&self.after),
            (true, true) => last(&self.before),
            (true, false) => last(&self.after),
        };
        let far = || {
            let (first, second) = (&self.before, &self.after);
            if back {
                // Before the first place of `after` come those of `before`.
                let over = if is_round {
                    second.last()
                } else {
                    first.last()
                };
                over.or(second.last()).or(first.last()).copied()
            } else {
                first.first().or(second.first()).copied()
            }
        };
        match near.or_else(|| far().filter(|_| all)) {
            Some(hit) => Turn::To(hit),
            None if all => Turn::Stay,
            None => Turn::Ask,
        }
    }

    /// The current place is `hit`, one that was found.
    pub fn go(&mut self, hit: Hit) {
        self.current = Some(hit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(row: u64) -> Hit {
        Hit { row, at: 0, len: 1 }
    }

    fn pattern() -> ContentPattern {
        ContentPattern::new("a", false, true)
            .expect("a pattern")
            .expect("something to find")
    }

    fn hits(number: u64, rows: &[u64], round: bool, ended: Option<Ended>) -> Hits {
        Hits {
            number,
            hits: rows.iter().map(|row| hit(*row)).collect(),
            round,
            ended,
        }
    }

    /// Goes on `times` times; the rows of the places it comes to.
    fn walk(searched: &mut Searched, back: bool, times: usize) -> Vec<u64> {
        let mut rows = Vec::new();
        for _ in 0..times {
            let Turn::To(hit) = searched.turn(back) else {
                break;
            };
            searched.go(hit);
            rows.push(hit.row);
        }
        rows
    }

    #[test]
    fn the_first_place_after_the_start_is_gone_to_at_once() {
        let mut searched = Searched::new(3, pattern(), None);
        assert_eq!(searched.turn(false), Turn::Stay);
        assert_eq!(searched.found(hits(2, &[1], false, None)), None);
        assert_eq!(searched.found(hits(3, &[], false, None)), None);
        assert_eq!(
            searched.found(hits(3, &[50, 60], false, None)),
            Some(hit(50))
        );
        assert_eq!(searched.found(hits(3, &[70], false, None)), None);
        // Which one of all it is shows once all are known.
        assert_eq!(searched.count(), (3, None));
        assert_eq!(
            searched.found(hits(3, &[10, 20], true, Some(Ended::All))),
            None
        );
        assert_eq!(searched.count(), (5, Some(3)));
        assert_eq!(searched.current(), Some(hit(50)));
    }

    #[test]
    fn going_on_goes_round_the_file() {
        let mut searched = Searched::new(1, pattern(), None);
        searched.found(hits(1, &[50, 60], false, None));
        searched.found(hits(1, &[10, 20], true, Some(Ended::All)));
        assert_eq!(walk(&mut searched, false, 5), [60, 10, 20, 50, 60]);
        assert_eq!(walk(&mut searched, true, 5), [50, 20, 10, 60, 50]);
        for round in [false, true] {
            let mut one = Searched::new(1, pattern(), None);
            one.found(hits(1, &[7], round, Some(Ended::All)));
            assert_eq!(walk(&mut one, false, 2), [7, 7]);
            assert_eq!(walk(&mut one, true, 2), [7, 7]);
            assert_eq!(one.count(), (1, Some(1)));
            // Only after the start, or only before it.
            let mut two = Searched::new(1, pattern(), None);
            two.found(hits(1, &[7, 9], round, Some(Ended::All)));
            assert_eq!(walk(&mut two, false, 3), [9, 7, 9]);
            assert_eq!(walk(&mut two, true, 3), [7, 9, 7]);
        }
        let mut none = Searched::new(1, pattern(), Some(hit(3)));
        assert_eq!(none.found(hits(1, &[], true, Some(Ended::All))), None);
        assert_eq!((none.current(), none.count()), (None, (0, None)));
        assert_eq!(none.turn(false), Turn::Stay);
    }

    #[test]
    fn what_is_not_known_is_asked_for() {
        let mut searched = Searched::new(1, pattern(), None);
        searched.found(hits(1, &[50, 60], false, None));
        assert_eq!(searched.turn(true), Turn::Ask);
        assert_eq!(walk(&mut searched, false, 9), [60]);
        assert_eq!(searched.turn(false), Turn::Ask);
        searched.found(hits(1, &[], false, Some(Ended::Enough)));
        assert_eq!(searched.turn(false), Turn::Ask);
        assert_eq!(searched.count(), (2, None));
        // The place stays marked while the worker looks for the next one.
        let mut again = Searched::new(2, pattern(), searched.current());
        assert_eq!(again.current(), Some(hit(60)));
        assert_eq!(again.turn(false), Turn::Stay);
        again.found(hits(2, &[80], false, None));
        assert_eq!(again.current(), Some(hit(80)));
    }
}
