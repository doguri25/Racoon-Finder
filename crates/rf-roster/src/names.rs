//! The names of the pupils in a text.
//!
//! A name of three syllables is hardly ever a part of another word, and one of two often is: `이수` is in
//! `이수증`, and `정의` is a word itself. So a name is sure only when nothing but a particle is joined to it,
//! and a short one only when something else says that it is a name. Everything else is left to the person.
//!
//! Who hides names looks wider than who reports them: a name that is not hidden is given away, and one
//! that was hidden by mistake comes back.

mod marked;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::class::{Roster, Who};
use crate::fold::{Folded, Gap, Lexicon, Part, STEP};
use crate::key::{
    has_final, is_family, is_hangul, is_letter, is_letter_or_number, is_syllable, shown, unmarked,
};
use crate::near::{Near, Run};
use crate::words::{WORDS, words};

const PARTICLES: &str = include_str!("words/particles.txt");
const BEFORE: &str = include_str!("words/before.txt");

/// The longest that may be joined to a name.
const LONGEST_TAIL: usize = 12;
/// How many letters may stand before a name that has its line or cell for itself: `15번`.
const MOST_IN_FRONT: usize = 6;
/// In a line of a text that is no table another pupil says that a word is a name when it is this near.
const TOGETHER: usize = 30;
/// How many names on each side are asked.
const ASKED: usize = 8;
/// The most signs between a name and its number: `**15번** **`.
const MOST_SIGNS: usize = 5;

static JOINED: LazyLock<Joined> = LazyLock::new(|| Joined {
    first: words(PARTICLES, "first").next().unwrap_or_default(),
    person: words(PARTICLES, "person").collect(),
    case: words(PARTICLES, "case").collect(),
    more: words(PARTICLES, "more").collect(),
    end: words(PARTICLES, "end").collect(),
    call: words(PARTICLES, "call").collect(),
    link: words(PARTICLES, "link").collect(),
    said: words(PARTICLES, "said").collect(),
    whatever: words(PARTICLES, "whatever").collect(),
    wide: words(PARTICLES, "wide").collect(),
    before: words(BEFORE, "").chain(words(BEFORE, "name")).collect(),
    name: words(BEFORE, "name").collect(),
});

/// What may be joined to a name. Each is a section of `particles.txt` or `before.txt`.
struct Joined {
    first: &'static str,
    person: Vec<&'static str>,
    case: Vec<&'static str>,
    more: HashSet<&'static str>,
    end: HashSet<&'static str>,
    call: HashSet<&'static str>,
    link: Vec<&'static str>,
    said: Vec<&'static str>,
    whatever: Vec<&'static str>,
    wide: Vec<&'static str>,
    before: Vec<&'static str>,
    name: Vec<&'static str>,
}

/// What is joined to the end of a name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tail {
    Nothing,
    Particle,
    /// A word for somebody, as in `이수학생이`.
    Person,
}

impl Joined {
    /// What `text` is behind a name; `None` when it makes another word of it.
    fn tail(&self, text: &str) -> Option<Tail> {
        self.tail_by(text, |text| self.is_said(text))
    }

    /// The same behind a word of any kind, where less is known to leave it the same word.
    fn word_tail(&self, text: &str) -> Option<Tail> {
        self.tail_by(text, |text| self.is_particle(text))
    }

    fn tail_by(&self, text: &str, may_follow: impl Fn(&str) -> bool) -> Option<Tail> {
        if text.is_empty() {
            return Some(Tail::Nothing);
        }
        let bare = text.strip_prefix(self.first);
        for text in [Some(text), bare].into_iter().flatten() {
            if may_follow(text) {
                return Some(Tail::Particle);
            }
            let mut rests = self
                .person
                .iter()
                .filter_map(|word| text.strip_prefix(word));
            if rests.any(&may_follow) {
                return Some(Tail::Person);
            }
        }
        None
    }

    fn is_particle(&self, text: &str) -> bool {
        let mut rests = self.case.iter().filter_map(|word| text.strip_prefix(word));
        text.is_empty()
            || self.end.contains(text)
            || self.more.contains(text)
            || rests.any(|rest| rest.is_empty() || self.more.contains(rest))
    }

    /// Whether a sentence goes on with `text` behind a name: with a particle, several of them
    /// (`민수에게까지도`), or a form of `이다` (`민수였는데`).
    fn is_said(&self, text: &str) -> bool {
        let bare = text.strip_prefix(self.first);
        let mut ways = [Some(text), bare].into_iter().flatten();
        ways.any(|text| {
            let behind = |word: &&'static str| text.strip_prefix(*word);
            let mut said = self.said.iter().filter_map(behind);
            let mut cases = self.case.iter().filter_map(behind);
            self.is_particle(text)
                || self.whatever.iter().any(|word| text.starts_with(word))
                || said.any(|rest| rest.is_empty() || self.more.contains(rest))
                || cases.any(|rest| self.is_said(rest))
        })
    }

    /// Whether `text` shows that even the one syllable before it is a name: `솔이가`, `솔아`.
    fn is_call(&self, text: &str) -> bool {
        let rest = text
            .strip_prefix(self.first)
            .filter(|rest| !rest.is_empty());
        self.call.contains(text) || rest.is_some_and(|rest| self.tail(rest).is_some())
    }

    /// Whether `text` may be joined to the first name `name`, for who hides it.
    fn is_given(&self, name: &[char], text: &str) -> bool {
        let bare = text.strip_prefix(self.first);
        if let [_] = name {
            return self.is_call(text) || bare.is_some_and(|text| self.is_wide(text));
        }
        // Behind a consonant this syllable is hardly ever anything but the one that makes a name easy to
        // say, whatever follows: `하늘이가요`. In a text without spaces that is the whole sentence.
        bare.is_some_and(|_| name.last().is_some_and(|c| has_final(*c))) || self.may_follow(text)
    }

    /// Whether `text` may be joined to any name, for who hides it.
    fn may_follow(&self, text: &str) -> bool {
        let bare = text.strip_prefix(self.first);
        self.tail(text).is_some()
            || self.is_wide(text)
            || bare.is_some_and(|text| self.is_wide(text))
    }

    fn is_wide(&self, text: &str) -> bool {
        let bare = self
            .person
            .iter()
            .filter_map(|word| text.strip_prefix(word));
        let mut ways = std::iter::once(text).chain(bare);
        ways.any(|text| {
            let mut rests = self.wide.iter().filter_map(|word| text.strip_prefix(word));
            rests.any(|rest| self.is_said(rest))
        })
    }
}

/// A name of the lists as it is looked for.
struct Written {
    /// Those who have it, with their numbers.
    pupils: Vec<(Who, Option<u16>)>,
    /// As the list shows it.
    shown: String,
    /// Before which of its letters a space belongs.
    spaces: Vec<bool>,
    /// It may be a word as well, or a part of one.
    is_weak: bool,
}

/// How a name stands in a text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Together,
    /// One line ends in it.
    Cut,
    /// Spread out, with a cell or a line for itself or behind a word such as `이름`.
    Alone,
    /// The family name in one cell, and the rest in the next.
    Cells,
    /// Spread out or cut in a sentence, where it may be no name.
    Spread,
    /// With signs between its letters.
    Marked,
}

/// A name that was found.
pub(crate) struct Named<'a> {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) who: Who,
    /// The number of this pupil.
    pub(crate) number: Option<u16>,
    pub(crate) is_sure: bool,
    /// It is a word of its own and no part of another one, whether it means the pupil or not.
    pub(crate) is_word: bool,
    pub(crate) way: Way,
    /// As the list shows it.
    pub(crate) shown: &'a str,
}

/// All names of the lists.
pub(crate) struct Names {
    whole: Lexicon<Written>,
    /// The names without the family name, and the numbers of those who have them.
    given: Lexicon<Vec<u16>>,
    /// How many letters the longest name has.
    longest: usize,
}

impl Names {
    pub(crate) fn of(roster: &Roster) -> Names {
        let mut whole: HashMap<Vec<char>, Written> = HashMap::new();
        let mut given: HashMap<Vec<char>, Vec<u16>> = HashMap::new();
        let classes = roster.classes.iter();
        let pupils = classes.flat_map(|class| class.pupils.iter().map(move |one| (class.id, one)));
        for (class, pupil) in pupils {
            let who = Who {
                class,
                pupil: pupil.id,
            };
            for name in std::iter::once(&pupil.name).chain(&pupil.also) {
                let folded = Folded::word(name);
                let letters: Vec<char> = folded.letters.iter().map(|letter| letter.c).collect();
                if letters.len() < 2 {
                    continue;
                }
                let key: String = letters.iter().collect();
                let spaces = folded.letters.iter().map(|letter| letter.gap > Gap::Unseen);
                let written = whole.entry(letters).or_insert_with_key(|letters| Written {
                    pupils: Vec::new(),
                    shown: name.clone(),
                    spaces: spaces.collect(),
                    is_weak: letters.len() == 2 || WORDS.common.contains(&*key),
                });
                if written.pupils.iter().all(|(known, _)| *known != who) {
                    written.pupils.push((who, pupil.number));
                }
            }
            for rest in given_names(&pupil.name) {
                given.entry(rest).or_default().extend(pupil.number);
            }
        }
        Names {
            longest: whole.keys().map(Vec::len).max().unwrap_or_default(),
            whole: Lexicon::new(whole),
            given: Lexicon::new(given),
        }
    }

    /// How many names there are.
    pub(crate) fn len(&self) -> usize {
        self.whole.len()
    }

    /// Finds the names in a text. `is_wide`: also those that may be none, for who hides them.
    pub(crate) fn find(
        &self,
        near: &Near,
        is_wide: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Option<Vec<Named<'_>>> {
        let letters = near.letters();
        let most = if is_wide { Gap::Cell } else { Gap::Line };
        let (mut all, mut weak) = (Vec::new(), Vec::new());
        let mut found = Vec::new();
        let (mut at, mut asked) = (0, 0);
        while at < letters.len() {
            if at >= asked {
                if cancel() {
                    return None;
                }
                asked = at + STEP;
            }
            self.whole.at(letters, at, most, &mut found);
            let named = found.iter().rev().find_map(|(word, written)| {
                let to = at + word.len();
                let way = way(near, (at, to), written, is_wide)?;
                // `이 수` may begin in front of a name that is all there: `이 수민`.
                let mut later = at + 1..to;
                let is_over = |later| {
                    self.is_together(near, later)
                        || (is_wide
                            && self
                                .given_at(near, later, false)
                                .is_some_and(|(end, _)| end > to))
                };
                (way == Way::Together || !later.any(is_over)).then_some((to, way, written))
            });
            let Some((to, way, written)) = named else {
                at += 1;
                continue;
            };
            let (who, number, has_number) = whose(near, (at, to), written);
            let tail = tail(near, to);
            let is_free = is_free(near, at) && tail.is_some();
            let has_sign = || {
                let part = near.part(at);
                let is_cell =
                    part.is_some_and(|part| part.row.is_some() && (part.from, part.to) == (at, to));
                has_number || is_cell || tail == Some(Tail::Person) || is_called(near, at, to)
            };
            let is_weak = written.is_weak && !has_sign();
            weak.extend((is_free && is_weak && way == Way::Together).then_some(all.len()));
            all.push(Named {
                from: at,
                to,
                who,
                number,
                is_sure: match way {
                    Way::Together | Way::Cut => is_free && !is_weak,
                    Way::Alone | Way::Cells => true,
                    Way::Spread | Way::Marked => false,
                },
                is_word: is_free,
                way,
                shown: &written.shown,
            });
            at = to;
        }
        settle(near, &mut all, &weak);
        Some(if is_wide {
            self.with_marked(near, all)
        } else {
            all
        })
    }

    /// Whether a name begins at the letter `at` that is not cut or spread out.
    fn is_together(&self, near: &Near, at: usize) -> bool {
        let mut found = Vec::new();
        self.whole.at(near.letters(), at, Gap::Unseen, &mut found);
        !found.is_empty() && is_free(near, at)
    }

    /// Finds the names without a family name, where what is joined to them shows that they may be names.
    /// Gives the letters of each, and the numbers of the pupils it may be. `named` are the whole names.
    pub(crate) fn given(&self, near: &Near, named: &[Named<'_>]) -> Vec<(usize, usize, &[u16])> {
        let mut all = Vec::new();
        // Where a name may begin though something is joined to it: `민수랑하늘이랑`.
        let links = named.iter().filter_map(|named| self.link(near, named.to));
        let mut links: HashSet<usize> = links.collect();
        let mut at = 0;
        while at < near.letters().len() {
            match self.given_at(near, at, links.contains(&at)) {
                Some((to, numbers)) => {
                    all.push((at, to, numbers));
                    links.extend(self.link(near, to));
                    at = to;
                }
                None => at += 1,
            }
        }
        self.given_marked(near, &mut all);
        all
    }

    /// Where the name without a family name ends that begins at the letter `at`, and the numbers of the
    /// pupils it may be. `is_linked`: what is joined to it there is a name too, with a word such as `랑`.
    fn given_at(&self, near: &Near, at: usize, is_linked: bool) -> Option<(usize, &[u16])> {
        let mut found = Vec::new();
        self.given.at(near.letters(), at, Gap::Line, &mut found);
        let (word, numbers) = found.into_iter().rev().find(|(word, _)| {
            let to = at + word.len();
            let is_linked = word.len() > 1 && is_linked;
            if !(is_linked || is_free(near, at)) || !is_cut_once(near, at, to) {
                return false;
            }
            let tail = tail_of(&near.folded, to);
            let has_link = || JOINED.link.iter().any(|link| tail.starts_with(link));
            JOINED.is_given(word, &tail)
                || (is_linked && has_link())
                || (word.len() > 1 && self.link(near, to).is_some())
        })?;
        Some((at + word.len(), numbers))
    }

    /// Where another name begins behind the one that ends at `to`, with nothing but a word such as `랑`
    /// between them. Behind a consonant `이` may come before that word: `하늘이와바다가`.
    fn link(&self, near: &Near, to: usize) -> Option<usize> {
        let mut found = Vec::new();
        let is_closed = to > 0 && has_final(near.letters()[to - 1].c);
        let bare = || near.folded.begins_with(to, JOINED.first, Gap::Unseen);
        let bare = is_closed.then(bare).flatten();
        let begins = [Some(to), bare].into_iter().flatten();
        let mut links = begins.flat_map(|begin| JOINED.link.iter().map(move |link| (begin, link)));
        links.find_map(|(begin, link)| {
            let next = near.folded.begins_with(begin, link, Gap::Unseen)?;
            near.folded.joined_behind(next)?;
            let mut found_given = Vec::new();
            self.given
                .at(near.letters(), next, Gap::Unseen, &mut found_given);
            self.whole.at(near.letters(), next, Gap::Unseen, &mut found);
            let is_name = !found.is_empty() || found_given.iter().any(|(word, _)| word.len() > 1);
            is_name.then_some(next)
        })
    }
}

/// Whether the letters `from..to` are one word, or one that the end of a line cut in two.
fn is_cut_once(near: &Near, from: usize, to: usize) -> bool {
    let letters = &near.letters()[from + 1..to];
    let mut gaps = letters.iter().map(|letter| letter.gap);
    let mut gaps = gaps.by_ref().filter(|gap| *gap > Gap::Unseen);
    match gaps.next() {
        None => true,
        Some(gap) => {
            // The last cell of one row and the first of the next are two things.
            let is_in_row = |at: usize| near.part(at).is_none_or(|part| part.row.is_some());
            gap == Gap::Line && gaps.next().is_none() && !(is_in_row(from) && is_in_row(to - 1))
        }
    }
}

/// What a Korean name is without its family name, and without the mark that tells two pupils of one name
/// apart (`김하늘A`). The list keeps a space before a long given name (`김 하늘솔`), and it says where that
/// begins. In a name from abroad nobody knows which word is the family name (`마리 수잔`, `응우옌 티 하늘`), so
/// each that is no single syllable may be what the pupil is called.
fn given_names(name: &str) -> Vec<Vec<char>> {
    let name = shown(name);
    let name = unmarked(&name).unwrap_or(&name);
    let words: Vec<&str> = name.split(' ').collect();
    let (is_korean, words) = match words[..] {
        [whole] if is_hangul(whole) => return without_family(whole),
        [family, ref rest @ ..] if is_family(family) => (rest.len() == 1, rest),
        _ => (false, &words[..]),
    };
    let words = words.iter().map(|word| unmarked(word).unwrap_or(word));
    let words = words
        .filter(|word| is_hangul(word))
        .map(|word| word.chars().collect());
    words
        .filter(|word: &Vec<char>| is_korean || word.len() > 1)
        .collect()
}

/// What is behind the family name of a name that is written as one word. Of four syllables two may be the
/// family name, or one of each parent.
fn without_family(name: &str) -> Vec<Vec<char>> {
    let letters: Vec<char> = name.chars().collect();
    let front: String = letters.iter().take(2).collect();
    let has_long = letters.len() > 3 || WORDS.family.contains(&*front);
    let rests = [1, 2].into_iter().filter(|family| *family == 1 || has_long);
    let rests = rests.filter_map(|family| letters.get(family..));
    rests
        .filter(|rest| !rest.is_empty())
        .map(<[char]>::to_vec)
        .collect()
}

/// Whether the letters `from..to` are a part of a longer word in letters that have words of their own:
/// `ann` is in `planning`.
fn is_within_word(near: &Near, from: usize, to: usize) -> bool {
    let letters = near.letters();
    let is_part = |own: char, beside: Option<char>| {
        !is_syllable(own) && beside.is_some_and(|c| !is_syllable(c) && c.is_alphabetic())
    };
    is_part(letters[from].c, near.folded.joined_before(from))
        || is_part(letters[to - 1].c, near.folded.joined_behind(to))
}

/// How the name at `from..to` is written; `None` when these letters are none.
fn way(near: &Near, (from, to): (usize, usize), name: &Written, is_wide: bool) -> Option<Way> {
    let letters = near.letters();
    if is_within_word(near, from, to) {
        return None;
    }
    let (mut spaces, mut lines, mut cells) = (0, 0, 0);
    for at in from + 1..to {
        let (gap, is_space) = (letters[at].gap, name.spaces[at - from]);
        match gap {
            Gap::None | Gap::Unseen => continue,
            Gap::Space => spaces += usize::from(!is_space),
            Gap::Line => lines += 1,
            Gap::Cell => cells += 1,
            Gap::Blank => return None,
        }
        if !is_space && !is_syllable(letters[at].c) && !is_syllable(letters[at - 1].c) {
            return None;
        }
    }
    let first = near.part(from)?;
    let last = near.part(to - 1)?;
    if cells > 0 {
        let is_whole = first.from == from && last.to == to;
        // In a sentence a tab is a wide blank.
        let is_word = || cells == 1 && is_free(near, from) && tail(near, to).is_some();
        return match lines {
            0 if is_wide && is_whole => Some(Way::Cells),
            0 if is_wide && is_word() => Some(Way::Spread),
            _ => None,
        };
    }
    let is_in_rows = first.row.is_some() || last.row.is_some();
    match (spaces, lines) {
        (0, 0) => Some(Way::Together),
        (0, 1) if to - from > 2 && !is_in_rows => Some(Way::Cut),
        (_, 0) if is_alone(near, (from, to), first) => Some(Way::Alone),
        _ => (is_wide && is_free(near, from)).then_some(Way::Spread),
    }
}

/// Whether the name at `from..to` has its line or cell for itself, but for a number, or a word before it
/// says that it is a name.
fn is_alone(near: &Near, (from, to): (usize, usize), part: Part) -> bool {
    let letters = near.letters();
    let is_sign = |c: char| !is_letter(c) || WORDS.number.contains(c);
    let in_front = &letters[part.from..from];
    let is_whole = in_front.len() <= MOST_IN_FRONT
        && in_front.iter().all(|letter| is_sign(letter.c))
        && letters[to..part.to]
            .iter()
            .take(MOST_IN_FRONT)
            .all(|letter| !is_letter_or_number(letter.c));
    // `학생이 안` is a particle and the next word, and so is `(학생)이 안`.
    let before = near.folded.joined_before(from);
    let is_apart = before.is_none_or(|c| !is_syllable(c) && c != ')');
    is_whole || (is_apart && is_named(near, from) && tail(near, to).is_some())
}

/// Whether no other word goes on at `from`: nothing is joined to it there, or a word such as `학생`.
fn is_free(near: &Near, from: usize) -> bool {
    let mut before = JOINED.before.iter();
    !near.folded.joined_before(from).is_some_and(is_syllable)
        || before.any(|word| near.folded.ends_with(from, word, Gap::Unseen).is_some())
}

/// What is joined to the letter before `to`: the rest of a word. `None` when that is too long.
fn joined(folded: &Folded, to: usize) -> Option<String> {
    Some(tail_of(folded, to)).filter(|joined| joined.chars().count() <= LONGEST_TAIL)
}

/// The same, and of what is too long the beginning.
fn tail_of(folded: &Folded, to: usize) -> String {
    let letters = folded.letters.get(to..).unwrap_or_default();
    let joined = letters
        .iter()
        .take_while(|letter| letter.gap <= Gap::Unseen && is_syllable(letter.c));
    joined
        .take(LONGEST_TAIL + 1)
        .map(|letter| letter.c)
        .collect()
}

/// Whether `text` may be joined to a word and leaves it the same word.
pub(crate) fn is_particle(text: &str) -> bool {
    JOINED.is_particle(text)
}

/// Whether `text` may be joined to a number that stands for somebody (`학생 1에게까지`), and is not what the
/// number counts: behind one `일` is a day, and `면` a page.
pub(crate) fn may_follow_number(text: &str) -> bool {
    let bare = text.strip_prefix(JOINED.first);
    let mut cases = JOINED
        .case
        .iter()
        .filter_map(|word| text.strip_prefix(word));
    JOINED.word_tail(text).is_some()
        || bare.is_some_and(|rest| JOINED.is_said(rest))
        || cases.any(|rest| JOINED.is_said(rest))
}

/// Where the word ends that the letter before `to` is in.
pub(crate) fn word_end(near: &Near, to: usize) -> usize {
    to + tail_of(&near.folded, to).chars().count()
}

fn tail(near: &Near, to: usize) -> Option<Tail> {
    JOINED.tail(&joined(&near.folded, to)?)
}

/// Whether the word that the letter before `to` is in ends there, but for a particle.
pub(crate) fn ends_word(near: &Near, to: usize) -> bool {
    is_word_end(&near.folded, to)
}

/// The same for a text of which nothing else is known yet.
pub(crate) fn is_word_end(folded: &Folded, to: usize) -> bool {
    joined(folded, to).is_some_and(|joined| JOINED.word_tail(&joined).is_some())
}

/// Whether a word such as `이름` stands before `from`.
fn is_named(near: &Near, from: usize) -> bool {
    let letters = near.letters();
    let mut end = from;
    while from - end < 2 && end > 0 && matches!(letters[end - 1].c, ':' | '-' | ')' | '.') {
        end -= 1;
    }
    let mut words = JOINED.name.iter();
    words.any(|word| near.folded.ends_with(end, word, Gap::Line).is_some())
}

/// Whether the words on either side say that what is between them is a name.
fn is_called(near: &Near, from: usize, to: usize) -> bool {
    let mut person = JOINED.name.iter();
    is_named(near, from)
        || person.any(|word| near.folded.begins_with(to, word, Gap::Space).is_some())
}

/// Which pupil a name is of, with the number of that one, and whether the number stands beside it.
fn whose(near: &Near, (from, to): (usize, usize), name: &Written) -> (Who, Option<u16>, bool) {
    let beside = [Beside::before(near, from), Beside::behind(near, to)];
    for beside in beside.into_iter().flatten() {
        let mut pupils = name.pupils.iter();
        if let Some((who, number)) = pupils.find(|(_, number)| *number == Some(beside.number)) {
            return (*who, *number, true);
        }
    }
    let (who, number) = name.pupils[0];
    (who, number, false)
}

/// Makes the `weak` names sure that stand in a line with other pupils.
fn settle(near: &Near, all: &mut [Named<'_>], weak: &[usize]) {
    let is_near = |one: &Named<'_>, other: &Named<'_>| {
        let part = near.part(one.from).zip(near.part(other.from));
        part.is_some_and(|(part, beside)| {
            let far = one.from.max(other.from) - one.to.min(other.to);
            let is_one_line = part.from == beside.from && far <= TOGETHER;
            part.row.map_or(is_one_line, |row| beside.row == Some(row))
        })
    };
    let mut sure = Vec::new();
    for at in weak {
        let one = &all[*at];
        let before = all[..*at]
            .iter()
            .rev()
            .take(ASKED)
            .take_while(|other| is_near(one, other));
        let behind = all[at + 1..]
            .iter()
            .take(ASKED)
            .take_while(|other| is_near(one, other));
        let others = before.chain(behind).filter(|other| other.who != one.who);
        // Two words that are names as well may stand beside each other: `정의와 이수`.
        let (mut firm, mut different) = (false, HashSet::new());
        for other in others {
            firm |= other.is_sure;
            different.insert(other.who);
        }
        sure.extend((firm || different.len() > 1).then_some(*at));
    }
    for at in sure {
        all[at].is_sure = true;
    }
}

/// A number beside a name that may be the one of the pupil.
#[derive(Clone, Copy)]
pub(crate) struct Beside {
    pub(crate) from: usize,
    pub(crate) to: usize,
    /// The grade and the room, when they stand with it.
    pub(crate) class: Option<(u8, u8)>,
    pub(crate) number: u16,
    /// Nothing says that it is a number of a pupil.
    pub(crate) is_plain: bool,
}

impl Beside {
    /// The number right before the name at `from`: `15 `, `15.`, `15번 `, `3학년 2반 15번 `, `3-2-15 `, or
    /// one in the cell or the line before it. The last cell of the row above is none: it has a score.
    /// What makes a word thick or parts the cells of a text for the web may stand between them.
    pub(crate) fn before(near: &Near, from: usize) -> Option<Beside> {
        let row = |at: usize| near.part(at).map(|part| part.row);
        Beside::ahead(near, from).filter(|beside| row(beside.from) == row(from))
    }

    fn ahead(near: &Near, from: usize) -> Option<Beside> {
        let letters = near.letters();
        let is_sign = |at: usize| {
            // A comma parts the cells of a file with commas, and elsewhere two things.
            let is_joined = letters[at].gap <= Gap::Unseen && letters[at + 1].gap <= Gap::Unseen;
            ".)_-:/\"'*|;([".contains(letters[at].c) || (letters[at].c == ',' && is_joined)
        };
        let mut end = from;
        while from - end < MOST_SIGNS && end > 0 && is_sign(end - 1) {
            end -= 1;
        }
        if let Some(number) = end.checked_sub(1).and_then(|at| circled(letters[at].c)) {
            return (letters[end].gap <= Gap::Cell).then_some(Beside {
                from: end - 1,
                to: end,
                class: None,
                number,
                is_plain: true,
            });
        }
        let mut words = JOINED.name.iter();
        if let Some(begin) = words.find_map(|word| near.folded.ends_with(end, word, Gap::Space)) {
            end = begin;
        }
        let unit = near.folded.ends_with(end, WORDS.number, Gap::Space);
        let at = near.run_before(unit.unwrap_or(end))?;
        let run = near.runs[at];
        let number = value(near, run).filter(|number| (1..100).contains(number))?;
        let mut beside = Beside {
            from: run.from,
            to: end,
            class: None,
            number,
            is_plain: unit.is_none(),
        };
        let whole = at.checked_sub(2).and_then(|at| Beside::whole(near, at));
        if let Some(whole) = whole.filter(|whole| whole.to == end) {
            beside = whole;
        } else if unit.is_some()
            && let Some(room) = at.checked_sub(1).map(|at| near.runs[at])
            && near.folded.begins_with(room.to, WORDS.room, Gap::Space) == Some(run.from)
            && run.from - room.from <= 3
        {
            beside.from = room.from;
        } else if unit.is_none() && is_joined(near, run.from) {
            return None;
        }
        // In another cell or line it must be all that is there.
        let gap = near.folded.widest(run.to - 1, from + 1);
        let is_one = gap <= Gap::Space || (gap <= Gap::Cell && beside.is_whole(near));
        is_one.then_some(beside)
    }

    /// The number right behind the name that ends at `to`: ` 15번`, `(3-2-15)`, `(15)`, `** 15번`.
    pub(crate) fn behind(near: &Near, to: usize) -> Option<Beside> {
        let letters = near.letters();
        let signs = letters.get(to..).unwrap_or_default().iter();
        let signs = signs.take(MOST_SIGNS);
        let to = to + signs.take_while(|sign| "*|~\"'".contains(sign.c)).count();
        let sign = letters
            .get(to)
            .filter(|letter| matches!(letter.c, '(' | ',' | '/' | '-' | '_'));
        let begin = to + usize::from(sign.is_some());
        let at = near.run_at(begin)?;
        if near.folded.widest(to - 1, begin + 1) > Gap::Space {
            return None;
        }
        if let Some(whole) = Beside::whole(near, at) {
            return Some(whole);
        }
        let run = near.runs[at];
        let number = value(near, run).filter(|number| (1..100).contains(number))?;
        let unit = near.folded.begins_with(run.to, WORDS.number, Gap::Space);
        let is_closed = || letters.get(run.to).is_some_and(|letter| letter.c == ')');
        let is_one = match unit {
            // `3번째` is none.
            Some(end) => tail(near, end).is_some(),
            None => sign.is_some_and(|sign| sign.c == '(') && is_closed(),
        };
        is_one.then_some(Beside {
            from: run.from,
            to: unit.unwrap_or(run.to),
            class: None,
            number,
            is_plain: unit.is_none(),
        })
    }

    /// Whether nothing else stands in its cell or line.
    pub(crate) fn is_whole(&self, near: &Near) -> bool {
        // The word behind a number may be in the next cell.
        let Some(part) = near.part(self.from).filter(|part| self.to <= part.to) else {
            return false;
        };
        let letters = near.letters();
        let around = [part.from..self.from, self.to..part.to];
        around.into_iter().all(|around| {
            around.len() <= 2
                && !letters[around]
                    .iter()
                    .any(|letter| is_letter_or_number(letter.c))
        })
    }

    /// Grade, room and number from the digits `at` on: `3학년 2반 15번`, `3-2-15`.
    pub(crate) fn whole(near: &Near, at: usize) -> Option<Beside> {
        let [grade, room, number] = near.runs.get(at..at + 3)?.try_into().ok()?;
        let parts: [Run; 3] = [grade, room, number];
        if parts.iter().any(|run| run.len() > 2)
            || near.folded.widest(grade.from, number.to) > Gap::Space
        {
            return None;
        }
        let is_between = |run: Run, word: &str, next: Run| {
            near.folded.begins_with(run.to, word, Gap::Space) == Some(next.from)
        };
        let is_written =
            is_between(grade, WORDS.grade, room) && is_between(room, WORDS.room, number);
        let is_dashed = is_between(grade, "-", room)
            && is_between(room, "-", number)
            && !is_joined(near, grade.from)
            && !is_followed(near, number.to);
        let unit = near.folded.begins_with(number.to, WORDS.number, Gap::Space);
        let class = u8::try_from(value(near, grade)?).ok()?;
        let class = (class, u8::try_from(value(near, room)?).ok()?);
        (is_written || is_dashed).then_some(Beside {
            from: grade.from,
            to: unit.unwrap_or(number.to),
            class: Some(class),
            number: value(near, number)?,
            is_plain: false,
        })
    }
}

/// The number in a circle: `⑮`.
fn circled(c: char) -> Option<u16> {
    let number = u32::from(c)
        .checked_sub(0x2460)
        .filter(|number| *number < 20)?;
    u16::try_from(number + 1).ok()
}

/// Whether the digits at `from` are a part of something before them: `3.15`, `2-15`, `a15`.
fn is_joined(near: &Near, from: usize) -> bool {
    let letters = near.letters();
    match near.folded.joined_before(from) {
        Some('.' | ',' | '/' | '-' | ':' | '~') => {
            let before = from.checked_sub(2).map(|at| letters[at].c);
            before.is_some_and(|c| c.is_ascii_digit())
        }
        Some(c) => c.is_ascii_alphanumeric(),
        None => false,
    }
}

/// Whether the digits before `to` go on behind it: `15-2`, `15.5`.
fn is_followed(near: &Near, to: usize) -> bool {
    match near.folded.joined_behind(to) {
        Some('.' | ',' | '/' | '-' | ':' | '~') => near
            .folded
            .joined_behind(to + 1)
            .is_some_and(|c| c.is_ascii_digit()),
        Some(c) => c.is_ascii_alphanumeric(),
        None => false,
    }
}

/// The number that a few digits are.
pub(crate) fn value(near: &Near, run: Run) -> Option<u16> {
    let digits = near.letters().get(run.from..run.to)?;
    if digits.len() > 4 {
        return None;
    }
    let digits = digits.iter().filter_map(|letter| letter.c.to_digit(10));
    u16::try_from(digits.fold(0, |value, digit| value * 10 + digit)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key;

    #[test]
    fn every_section_is_read_and_every_word_is_written_as_it_is_compared() {
        let particles = [
            "first", "person", "case", "more", "end", "call", "link", "said", "whatever", "wide",
        ];
        for (file, sections) in [(PARTICLES, &particles[..]), (BEFORE, &["", "name"])] {
            let mut count = 0;
            for section in sections {
                let all: Vec<_> = words(file, section).collect();
                assert!(!all.is_empty(), "[{section}] is empty");
                for word in &all {
                    assert_eq!(key(word), *word, "[{section}]");
                }
                let different: HashSet<_> = all.iter().collect();
                assert_eq!(different.len(), all.len(), "[{section}] has a word twice");
                count += all.len();
            }
            let lines = file.lines().map(str::trim);
            let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(['#', '[']));
            assert_eq!(lines.count(), count, "a section nobody reads");
        }
    }
}
