//! An [`Ask`] made ready for looking ([`Question`]), and the look at a run of items.

use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use memchr::memmem::Finder;

use crate::above::{Above, GONE, MOST_WORDS, VEILED};
use crate::ask::{AnyOf, Ask, NameTest, Part};
use crate::store::{Block, FOLDER, HIDDEN, IS_TOP, ItemKind, LINK, REMOVED, Store};
use crate::words::{Like, PathWord, SOMEWHERE, rank};

/// How many items are looked at in one go. Between two of them the store is let go of, for who wants to
/// change it, and the search stops if it is to.
pub(crate) const RUN: usize = 1 << 13;

/// Takes the items that are found.
pub(crate) trait Sink {
    /// `rank` is how well the names match, the less the better.
    fn take(&mut self, id: u32, parent: u32, rank: u8, modified: u32);
}

pub(crate) struct Question<'a> {
    groups: Vec<Group>,
    /// The group whose words are looked for in all the names at once: only the items that it finds are
    /// looked at.
    first: Option<usize>,
    /// The marks of an item of which each leaves it out, and those of its folder.
    never: u16,
    never_above: u8,
    /// Whether files, folders and links are left out.
    no_files: bool,
    no_folders: bool,
    no_links: bool,
    extensions: Vec<Vec<String>>,
    size: Option<Range<u64>>,
    modified: Option<Range<u32>>,
    created: Option<Range<u32>>,
    also: Option<&'a NameTest>,
}

struct Group {
    parts: Vec<Test>,
    not: bool,
}

enum Test {
    Has(Box<Finder<'static>>),
    Like(Like),
    /// A word of the path, by its place among them.
    InPath(usize),
}

/// The items of a run that are to be looked at, a bit for each.
pub(crate) struct Marked([u64; RUN / 64]);

impl Marked {
    pub(crate) fn new() -> Marked {
        Marked([0; RUN / 64])
    }

    fn mark(&mut self, at: usize) {
        self.0[at / 64] |= 1 << (at % 64);
    }
}

impl<'a> Question<'a> {
    /// What `ask` asks for, and the words of it that are looked for in the paths, [`MOST_WORDS`] at most.
    pub(crate) fn new(ask: &'a Ask) -> (Question<'a>, Vec<PathWord>) {
        let mut words = Vec::new();
        let groups: Vec<Group> = ask
            .all
            .iter()
            .map(|any| Group::new(any, &mut words))
            .collect();
        let leaves_out = |kind| ask.not_kinds.contains(&kind);
        let hidden = if ask.hidden { (0, 0) } else { (HIDDEN, VEILED) };
        let question = Question {
            first: first_of(&groups, &words),
            groups,
            never: REMOVED | IS_TOP | hidden.0,
            never_above: GONE | hidden.1,
            no_files: leaves_out(ItemKind::File),
            no_folders: leaves_out(ItemKind::Folder),
            no_links: leaves_out(ItemKind::Link),
            extensions: ask
                .extensions
                .iter()
                .map(|group| {
                    group
                        .iter()
                        .map(|one| format!(".{}", crate::folded(one)))
                        .collect()
                })
                .collect(),
            size: (ask.size != (None, None)).then(|| {
                let (least, most) = ask.size;
                least.unwrap_or(0)..most.map_or(u64::MAX, |most| most.saturating_add(1))
            }),
            modified: seconds(ask.modified),
            created: seconds(ask.created),
            also: ask.also.as_ref(),
        };
        (question, words)
    }

    /// Looks at the items of `block` from `start` on, [`RUN`] of them at most, and gives those that match
    /// to `found`. `base` is the number of the first item of the block.
    pub(crate) fn look(
        &self,
        (store, above): (&Store, &Above<'_>),
        (block, base): (&Block, u32),
        start: usize,
        marked: &mut Marked,
        found: &mut impl Sink,
    ) {
        let end = block.len().min(start + RUN);
        match self.first {
            Some(first) => {
                marked.0.fill(0);
                self.mark(
                    &self.groups[first],
                    (store, above),
                    block,
                    start..end,
                    marked,
                );
            }
            None => marked.0.fill(u64::MAX),
        }
        for (word, bits) in marked.0.iter().enumerate() {
            let mut bits = *bits;
            while bits != 0 {
                let at = start + word * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if at >= end {
                    break;
                }
                let id = base + u32::from(crate::names::place(at));
                if let Some(rank) = self.rank((store, above), block, at, id) {
                    found.take(id, block.parent[at], rank, block.modified[at]);
                }
            }
        }
    }

    /// Marks the items of `run` that `group` matches, by looking for its words in all the names at once.
    fn mark(
        &self,
        group: &Group,
        (store, above): (&Store, &Above<'_>),
        block: &Block,
        run: Range<usize>,
        marked: &mut Marked,
    ) {
        let (names, offset) = block.names.run(run.start, run.end);
        for part in &group.parts {
            let word = match part {
                Test::Has(word) => word,
                Test::InPath(word) => {
                    for at in run.clone() {
                        let folder = block.parent[at];
                        if above.of(store, folder) & self.never_above == 0
                            && above.holds(folder, *word)
                        {
                            marked.mark(at - run.start);
                        }
                    }
                    let Some(word) = above.in_name(*word) else {
                        continue;
                    };
                    word
                }
                Test::Like(_) => continue,
            };
            let mut at = run.start;
            // Where the name ends that was marked last.
            let mut end = offset;
            for place in word.find_iter(names) {
                let place = offset + place;
                if place < end {
                    continue;
                }
                end = block.names.begin(at + 1);
                while end <= place {
                    at += 1;
                    end = block.names.begin(at + 1);
                }
                marked.mark(at - run.start);
            }
        }
    }

    /// How well an item matches, if it does.
    fn rank(
        &self,
        (store, above): (&Store, &Above<'_>),
        block: &Block,
        at: usize,
        id: u32,
    ) -> Option<u8> {
        let flags = block.flags[at];
        let no_kind = if flags & FOLDER != 0 {
            self.no_folders
        } else if flags & LINK != 0 {
            self.no_links
        } else {
            self.no_files
        };
        if no_kind || flags & self.never != 0 {
            return None;
        }
        let in_range = |range: &Option<Range<u32>>, time: u32| {
            range.as_ref().is_none_or(|range| range.contains(&time))
        };
        if !in_range(&self.modified, block.modified[at])
            || !in_range(&self.created, block.created[at])
            || above.of(store, block.parent[at]) & self.never_above != 0
        {
            return None;
        }
        let is_file = flags & (FOLDER | LINK) == 0;
        if let Some(size) = &self.size
            && !(is_file && size.contains(&block.size_of(at)))
        {
            return None;
        }
        let name = block.names.folded(at);
        let has = |extension: &String| {
            extension.len() > 1
                && name.len() > extension.len()
                && name.ends_with(extension.as_bytes())
        };
        let fits = |group: &Vec<String>| is_file && group.iter().any(has);
        if !self.extensions.iter().all(fits) {
            return None;
        }
        let mut sum = 0_u8;
        for group in &self.groups {
            let best = group
                .parts
                .iter()
                .filter_map(|part| match part {
                    Test::Has(word) => rank(name, word),
                    Test::Like(like) => like.fits(name).then_some(SOMEWHERE),
                    Test::InPath(word) => (above.holds(block.parent[at], *word)
                        || above.ends_in(store, id, *word))
                    .then_some(SOMEWHERE),
                })
                .min();
            match (group.not, best) {
                (false, Some(rank)) => sum = sum.saturating_add(rank),
                (true, None) => {}
                _ => return None,
            }
        }
        if let Some(also) = self.also
            && !also(&block.name(at))
        {
            return None;
        }
        Some(sum)
    }
}

impl Group {
    fn new(any: &AnyOf, words: &mut Vec<PathWord>) -> Group {
        let parts = any.parts.iter().map(|part| match part {
            Part::InPath(word) if words.len() < MOST_WORDS => {
                words.push(PathWord::new(word));
                Test::InPath(words.len() - 1)
            }
            Part::Has(word) | Part::InPath(word) => {
                Test::Has(Box::new(Finder::new(word).into_owned()))
            }
            Part::Like(parts) => Test::Like(Like::new(parts)),
        });
        Group {
            parts: parts.collect(),
            not: any.not,
        }
    }
}

/// The group to look for first: of those that are just words, the one whose shortest word is the longest,
/// as the fewest names are likely to have it. Words of the path come after those of the name.
fn first_of(groups: &[Group], words: &[PathWord]) -> Option<usize> {
    let worth = |group: &Group| {
        let mut worth = (true, usize::MAX);
        for part in &group.parts {
            let (in_name, word) = match part {
                Test::Has(word) => (true, &**word),
                Test::InPath(word) => (false, words[*word].in_name()?),
                Test::Like(_) => return None,
            };
            if word.needle().is_empty() {
                return None;
            }
            worth = (worth.0 && in_name, worth.1.min(word.needle().len()));
        }
        (!group.not && !group.parts.is_empty()).then_some(worth)
    };
    let all = groups.iter().enumerate();
    all.filter_map(|(at, group)| Some((worth(group)?, at)))
        .max_by_key(|(worth, _)| *worth)
        .map(|(_, at)| at)
}

/// The seconds of a time from the first one on and before the second; `None` if neither is asked for. A
/// time that is not known is kept as 0, which is in none.
fn seconds((from, until): (Option<SystemTime>, Option<SystemTime>)) -> Option<Range<u32>> {
    if from.is_none() && until.is_none() {
        return None;
    }
    let since = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let from = from.map_or(1, |from| {
        u32::try_from(since(from).as_secs()).unwrap_or(u32::MAX)
    });
    // Times are kept without their parts of a second: one of the same second as the end may be before it.
    let until = until.map_or(u32::MAX, |until| {
        let since = since(until);
        let whole = since.as_secs() + u64::from(since.subsec_nanos() > 0);
        u32::try_from(whole).unwrap_or(u32::MAX)
    });
    Some(from.max(1)..until)
}
