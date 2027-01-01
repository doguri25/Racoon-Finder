//! Names and numbers of persons leave a text before it goes to somebody else, and come back in the answer.
//!
//! Each becomes a token, a word of the app and a number: `학생1`. The same name is the same token in all
//! texts of one errand, so that the other side can tell the pupils apart without knowing them. The numbers
//! follow the order in which the names appear, and never the one of the class.
//!
//! Only a [`Mask`] knows what its tokens stand for. It is for one errand and is not kept, and no writing of
//! it tells anything. What looked like a token before is hidden like a name, or it would come back as one.
//!
//! For what [`Finder::to_hide`](crate::personal::Finder::to_hide) is not sure of the person is asked:
//! [`Mask::spare`] and [`Mask::settle`] are the two answers.

mod sense;
mod tokens;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use unicode_normalization::{IsNormalized, UnicodeNormalization as _, is_nfc_quick};

use crate::key::is_syllable;
use crate::particle::{Count, LONGEST, mended, undoubled};
use crate::personal::{Finder, Grade, Hit, Kind, ToHide};
use tokens::{Next, Read, Words, digits, part};

/// The most signs between a token and its particle: `**학생1**은`.
const MOST_SIGNS: usize = 4;

/// The words the tokens are made of, in the language of the app.
#[derive(Clone, Debug)]
pub struct MaskWords {
    pub pupil: String,
    /// For the number of a pupil in the class or the school.
    pub number: String,
    pub phone: String,
    pub email: String,
    pub address: String,
    /// For the numbers of persons and their papers.
    pub id: String,
    pub account: String,
    pub card: String,
    pub birth: String,
}

/// A token in a covered text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    /// The bytes of the covered text.
    pub at: Range<usize>,
    /// Which one it is: the same in all places where the same stood, and for a name with digits behind it
    /// the one of the name.
    pub what: u32,
    /// Nobody has to say what it is. It is false for just those that [`MaskFinds::unclear`] counts.
    pub sure: bool,
    /// Whether the person may let it go as it is.
    pub may_spare: bool,
}

/// A text as it may go.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Covered {
    pub text: String,
    pub spots: Vec<Spot>,
}

/// A text with the names back in it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Lifted {
    pub text: String,
    /// The bytes at its end that may still grow into a token, or change the particle behind one. They are as
    /// they came.
    pub held: usize,
    /// The tokens in it that stand for nothing.
    pub unknown: usize,
}

/// What was found in all that was covered so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a finding of its own, and any of them can be there with any other"
)]
pub struct MaskFinds {
    /// Names that are covered, of which it is sure that they are names.
    pub pupils: bool,
    /// The same of numbers, addresses and the like.
    pub ids: bool,
    /// Words about health, trouble or money near a name.
    pub sensitive: bool,
    /// Something sure goes as it is.
    pub spared: bool,
    /// How many are covered of which the person has to say yet what they are.
    pub unclear: u32,
}

/// How sure it is what something is. Of what is found as often sure as not each has a token of its own.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Graded(Grade),
    /// It stood in a text and reads like a token.
    Own,
}

/// What the person said of something that was found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Said {
    Nothing,
    /// It is no name.
    NoName,
    /// It has to stay hidden.
    Settled,
    /// It goes, though it is one.
    Goes,
}

/// Something that was found.
struct What {
    /// The place of its word among the words of the tokens.
    word: usize,
    group: Group,
    is_name: bool,
    may_spare: bool,
    /// A word that may hurt the pupil stood near it.
    is_near: bool,
    said: Said,
    /// What it comes back as.
    back: String,
    /// The number of its token, when it has one without anything joined to it.
    number: Option<u32>,
}

/// What a token stands for.
struct Token {
    what: u32,
    /// Only what differs from [`What::back`]: with what was joined to it.
    back: Option<String>,
}

/// Something in a text that goes as a token.
struct Hidden {
    at: Range<usize>,
    what: u32,
    /// So many cells it had, without the first one.
    tabs: usize,
    /// How many bytes at both ends are only joined to it.
    front: usize,
    behind: usize,
}

/// A particle behind a token, with what it has to be.
struct Mend {
    at: Range<usize>,
    right: String,
}

/// Puts tokens in the place of names and numbers, and back.
pub struct Mask {
    finder: Arc<Finder>,
    words: Words,
    /// For each kind of things the place of its word.
    kinds: [usize; 9],
    whats: Vec<What>,
    known: HashMap<(usize, Group), HashMap<String, u32>>,
    /// For each word what its tokens stand for, by their numbers. `None` for one of `kept`, which is never
    /// the last one.
    tokens: Vec<Vec<Option<Token>>>,
    /// The numbers of the tokens with something joined to them.
    joined: HashMap<(u32, String), u32>,
    /// Words with numbers that stay in the texts as they are, though a service may write a token so:
    /// `학생 1`, `번호1번`. No token gets such a number.
    kept: HashSet<(usize, u32)>,
    /// Particles that did not fit in the texts themselves, behind their tokens. Nobody asked to mend them.
    unfit: HashSet<(usize, u32, String)>,
}

impl Mask {
    pub fn new(finder: Arc<Finder>, words: MaskWords) -> Mask {
        let (words, kinds) = Words::new([
            words.pupil,
            words.number,
            words.phone,
            words.email,
            words.address,
            words.id,
            words.account,
            words.card,
            words.birth,
        ]);
        Mask {
            finder,
            tokens: (0..words.len()).map(|_| Vec::new()).collect(),
            words,
            kinds,
            whats: Vec::new(),
            known: HashMap::new(),
            joined: HashMap::new(),
            kept: HashSet::new(),
            unfit: HashSet::new(),
        }
    }

    /// `text` with tokens in the place of all that has to be hidden in it, but for what the person spared.
    /// Its letters are joined first. One table is for all texts that are covered here.
    pub fn cover(&mut self, text: &str) -> Covered {
        let joined: String;
        let text = if is_nfc_quick(text.chars()) == IsNormalized::Yes {
            text
        } else {
            joined = text.nfc().collect();
            &joined
        };
        let (found, words) = self.finder.to_hide_and_sensitive(text);
        let (names, mut hidden) = self.seen(text, found);
        for what in sense::near(text, &words, &names) {
            self.whats[what as usize].is_near = true;
        }
        self.grow(text, &mut hidden);
        let hidden = self.with_own(text, hidden);
        let covered = self.written(text, &hidden);
        self.keep_unfit(&covered.text);
        covered
    }

    /// Lets `what` go as it is from now on. `false` when it has to stay hidden.
    pub fn spare(&mut self, what: u32) -> bool {
        let Some(what) = self.whats.get_mut(what as usize) else {
            return false;
        };
        if what.may_spare {
            what.said = match what.said {
                Said::Nothing | Said::NoName if what.group == Group::Graded(Grade::Ask) => {
                    Said::NoName
                }
                _ => Said::Goes,
            };
        }
        what.may_spare
    }

    /// Hides `what` for good: an unsure one is a name then. It takes [`spare`](Mask::spare) back too.
    pub fn settle(&mut self, what: u32) {
        if let Some(what) = self.whats.get_mut(what as usize) {
            what.said = Said::Settled;
        }
    }

    /// `text` of an answer with everything back in the place of its token, and the particles behind the
    /// names as they have to be. `is_whole`: nothing comes behind it any more, so nothing of it is held.
    pub fn lift(&self, text: &str, is_whole: bool) -> Lifted {
        let mut lifted = Lifted::default();
        let all = Next {
            at: text.len(),
            word: None,
        };
        let (mut done, mut from) = (0, 0);
        while let Some(digits) = digits(text, from) {
            from = digits.end;
            let Some(read) = self.words.read(text, done, &digits, all) else {
                continue;
            };
            let token = self.token(&read);
            let (mend, is_open) = match token {
                Some(back) => self.mend(text, digits.end, &read, back),
                None => (None, false),
            };
            if !is_whole && (read.is_open || is_open) {
                lifted.held = text.len() - read.from;
                break;
            }
            let Some(back) = token else {
                lifted.unknown += usize::from(self.is_unknown(&read));
                continue;
            };
            lifted.text.push_str(part(text, done, read.from));
            lifted.text.push_str(back);
            done = digits.end;
            if let Some(mend) = mend {
                lifted.text.push_str(part(text, done, mend.at.start));
                lifted.text.push_str(&mend.right);
                done = mend.at.end;
            }
        }
        let rest = part(text, done, text.len());
        if !is_whole && lifted.held == 0 {
            lifted.held = self.words.begun(rest);
        }
        lifted.text.push_str(rest);
        lifted
    }

    /// What is in all that was covered so far, by what the person has said of it.
    pub fn found(&self) -> MaskFinds {
        let mut finds = MaskFinds::default();
        for what in &self.whats {
            let (is_sure, goes) = (what.is_sure(), what.said.goes());
            finds.pupils |= is_sure && !goes && what.is_name;
            finds.ids |= is_sure && !goes && !what.is_name;
            finds.spared |= is_sure && goes;
            finds.sensitive |= what.is_near && (is_sure || what.is_unclear());
            finds.unclear += u32::from(what.is_unclear());
        }
        finds
    }

    /// Looks up what was `found` in `text`. Gives where the names are, and all that is to be hidden.
    fn seen(&mut self, text: &str, found: Vec<ToHide>) -> (Vec<(Range<usize>, u32)>, Vec<Hidden>) {
        let mut names = Vec::new();
        let mut hidden = Vec::with_capacity(found.len());
        for one in found {
            let what = self.what_of(text, &one);
            let at = one.hit.at.clone();
            let (is_name, goes) = {
                let what = &self.whats[what as usize];
                (what.is_name, what.said.goes())
            };
            if is_name {
                names.push((at.clone(), what));
            }
            if goes {
                let within = self.within(text, &one.hit, what);
                let (more_names, more) = self.seen(text, within);
                names.extend(more_names);
                hidden.extend(more);
                continue;
            }
            let written = part(text, at.start, at.end);
            hidden.push(Hidden {
                tabs: written.bytes().filter(|byte| *byte == b'\t').count(),
                at,
                what,
                front: 0,
                behind: 0,
            });
        }
        (names, hidden)
    }

    /// The names that were covered by `hit` and are found now that it goes as it is.
    fn within(&self, text: &str, hit: &Hit, what: u32) -> Vec<ToHide> {
        let at = &hit.at;
        let is_no_name = self.whats[what as usize].said == Said::NoName;
        match hit.kind {
            // Who lets a place go does not let the one go who lives there.
            Kind::Address => {
                let mut within = self.finder.to_hide(part(text, at.start, at.end));
                within.retain(|one| matches!(one.hit.kind, Kind::Name(_) | Kind::GivenName));
                for one in &mut within {
                    one.hit.at = at.start + one.hit.at.start..at.start + one.hit.at.end;
                }
                within
            }
            // `이 하늘` of `반장이 하늘이를` is no name, and a part of it is one.
            Kind::Name(_) if is_no_name => self.finder.given_within(text, at),
            _ => Vec::new(),
        }
    }

    /// The number of what was found in `text` among all that was found, which is a new one when it was not
    /// seen before.
    fn what_of(&mut self, text: &str, one: &ToHide) -> u32 {
        let Hit { kind, grade, at } = &one.hit;
        let word = self.kinds[place(*kind)];
        let written = part(text, at.start, at.end);
        let back = match &one.back {
            Some(back) => back.clone(),
            None => on_one_line(written, *kind),
        };
        let what = What {
            word,
            group: Group::Graded(*grade),
            is_name: matches!(kind, Kind::Name(_) | Kind::GivenName),
            may_spare: !matches!(
                kind,
                Kind::Resident
                    | Kind::ResidentMasked
                    | Kind::Foreigner
                    | Kind::Passport
                    | Kind::Licence
            ),
            is_near: false,
            said: Said::Nothing,
            back,
            number: None,
        };
        self.known_as(what)
    }

    fn known_as(&mut self, what: What) -> u32 {
        let known = self.known.entry((what.word, what.group)).or_default();
        if let Some(number) = known.get(&what.back) {
            return *number;
        }
        // A text that has more of them than that fits into no memory.
        let number = u32::try_from(self.whats.len()).unwrap_or(u32::MAX);
        known.insert(what.back.clone(), number);
        self.whats.push(what);
        number
    }

    /// Takes what is joined to something hidden along with it, when its token would be read as another one
    /// with that: digits behind a name, or `전화` before `번호1`.
    fn grow(&self, text: &str, hidden: &mut [Hidden]) {
        let mut floor = 0;
        for one in &mut *hidden {
            let word = self.whats[one.what as usize].word;
            loop {
                let front = part(text, floor, one.at.start);
                let more = self.words.grown_before(front, word);
                if more == 0 {
                    break;
                }
                one.at.start -= more;
                one.front += more;
            }
            floor = one.at.end;
        }
        for at in 0..hidden.len() {
            let next = self.next(text, hidden, at + 1);
            let one = &mut hidden[at];
            // Behind one over several cells there are tabs.
            while one.tabs == 0 {
                let more = self.words.grown(text, one.at.end, next);
                if more == 0 {
                    break;
                }
                one.at.end += more;
                one.behind += more;
            }
        }
    }

    /// Where the text before the hidden one at `at` ends, and with which word it goes on.
    fn next(&self, text: &str, hidden: &[Hidden], at: usize) -> Next {
        match hidden.get(at) {
            Some(next) => Next {
                at: next.at.start,
                word: Some(self.whats[next.what as usize].word),
            },
            None => Next {
                at: text.len(),
                word: None,
            },
        }
    }

    /// `hidden` with all that reads like a token in the text between, which would come back as somebody.
    /// What is more often a heading or a count stays, unless its number is the one of a token already.
    fn with_own(&mut self, text: &str, hidden: Vec<Hidden>) -> Vec<Hidden> {
        let mut own = Vec::new();
        let mut from = 0;
        for at in 0..=hidden.len() {
            let next = self.next(text, &hidden, at);
            let mut floor = from;
            while let Some(digits) = digits(part(text, 0, next.at), from) {
                from = digits.end;
                let Some(read) = self.words.read(text, floor, &digits, next) else {
                    continue;
                };
                if read.count == Count::Yes {
                    continue;
                }
                if read.is_common() && self.token(&read).is_none() {
                    self.kept
                        .extend(read.number.map(|number| (read.word, number)));
                } else {
                    let what = self.known_as(What {
                        word: read.word,
                        group: Group::Own,
                        is_name: false,
                        may_spare: false,
                        is_near: false,
                        said: Said::Nothing,
                        back: part(text, read.from, digits.end).to_owned(),
                        number: None,
                    });
                    floor = digits.end;
                    own.push(Hidden {
                        at: read.from..digits.end,
                        what,
                        tabs: 0,
                        front: 0,
                        behind: 0,
                    });
                }
            }
            from = hidden.get(at).map_or(text.len(), |one| one.at.end);
        }
        if own.is_empty() {
            return hidden;
        }
        let mut all = hidden;
        all.append(&mut own);
        all.sort_by_key(|one| one.at.start);
        all
    }

    /// `text` with a token for each of `hidden`.
    fn written(&mut self, text: &str, hidden: &[Hidden]) -> Covered {
        let mut covered = Covered {
            text: String::with_capacity(text.len()),
            spots: Vec::with_capacity(hidden.len()),
        };
        let mut done = 0;
        for one in hidden {
            covered.text.push_str(part(text, done, one.at.start));
            done = one.at.end;
            let number = self.number(text, one);
            let what = &self.whats[one.what as usize];
            let begin = covered.text.len();
            covered.text.push_str(self.words.shown(what.word));
            covered.text.push_str(&number.to_string());
            covered.spots.push(Spot {
                at: begin..covered.text.len(),
                what: one.what,
                sure: !what.is_unclear(),
                may_spare: what.may_spare,
            });
            covered.text.extend(std::iter::repeat_n('\t', one.tabs));
        }
        covered.text.push_str(part(text, done, text.len()));
        covered
    }

    /// The number of the token for `one`, which is the next one when it has none yet.
    fn number(&mut self, text: &str, one: &Hidden) -> u32 {
        let what = &mut self.whats[one.what as usize];
        let tokens = &mut self.tokens[what.word];
        let (word, kept) = (what.word, &self.kept);
        let mut give = |back| {
            let next = |tokens: &[_]| u32::try_from(tokens.len() + 1).unwrap_or(u32::MAX);
            while kept.contains(&(word, next(tokens))) {
                tokens.push(None);
            }
            let number = next(tokens);
            tokens.push(Some(Token {
                what: one.what,
                back,
            }));
            number
        };
        if one.front + one.behind == 0 {
            return *what.number.get_or_insert_with(|| give(None));
        }
        let front = part(text, one.at.start, one.at.start + one.front);
        let behind = part(text, one.at.end - one.behind, one.at.end);
        let back = format!("{front}{}{behind}", what.back);
        let number = self
            .joined
            .entry((one.what, back))
            .or_insert_with_key(|key| give(Some(key.1.clone())));
        *number
    }

    /// Remembers the particles that do not fit behind what their tokens stand for. They were so before.
    fn keep_unfit(&mut self, text: &str) {
        let all = Next {
            at: text.len(),
            word: None,
        };
        let (mut done, mut from) = (0, 0);
        while let Some(digits) = digits(text, from) {
            from = digits.end;
            let Some(read) = self.words.read(text, done, &digits, all) else {
                continue;
            };
            let Some((number, back)) = read.number.zip(self.token(&read)) else {
                continue;
            };
            done = digits.end;
            if let (Some(mend), _) = self.mend(text, digits.end, &read, back) {
                let joined = part(text, mend.at.start, mend.at.end).to_owned();
                self.unfit.insert((read.word, number, joined));
            }
        }
    }

    /// What the token that was read stands for.
    fn token(&self, read: &Read) -> Option<&str> {
        let number = read.number.filter(|_| !read.is_other())?;
        self.back_of(read.word, number)
    }

    /// What the token of `word` with this number stands for.
    fn back_of(&self, word: usize, number: u32) -> Option<&str> {
        let token = self.tokens[word].get(number as usize - 1)?.as_ref()?;
        let what = self.whats.get(token.what as usize)?;
        Some(token.back.as_ref().unwrap_or(&what.back))
    }

    /// Whether what was read and did not come back looks like a token: one that somebody made up, or one
    /// that may be a count. What the texts had themselves is none.
    fn is_unknown(&self, read: &Read) -> bool {
        let Some(number) = read.number else {
            return !read.is_common() && !read.is_other();
        };
        let is_one = match read.count {
            Count::Yes => false,
            Count::Either if read.is_spaced => self.back_of(read.word, number).is_some(),
            // What is common is a heading or a count when there are no such tokens.
            _ => !read.is_common() || !self.tokens[read.word].is_empty(),
        };
        is_one && !self.kept.contains(&(read.word, number))
    }

    /// What is joined to the token that ends at `at`, when it has to be something else behind `back`, and
    /// whether more text could still change it.
    fn mend(&self, text: &str, at: usize, read: &Read, back: &str) -> (Option<Mend>, bool) {
        let rest = part(text, at, text.len());
        let signs = rest.chars().take(MOST_SIGNS).take_while(|c| is_closing(*c));
        let begin = at + signs.map(char::len_utf8).sum::<usize>();
        let rest = part(text, begin, text.len());
        let letters = rest.chars().take_while(|c| is_syllable(*c));
        let end = begin + letters.take(LONGEST + 1).map(char::len_utf8).sum::<usize>();
        let joined = part(text, begin, end);
        let is_open = end == text.len() && joined.chars().count() <= LONGEST;
        let last = back.chars().next_back();
        let right = last.and_then(|last| mended(last, joined));
        let right = right.or_else(|| undoubled(back, joined).map(str::to_owned));
        let right = right.filter(|_| {
            let unfit = (
                read.word,
                read.number.unwrap_or_default(),
                joined.to_owned(),
            );
            !self.unfit.contains(&unfit)
        });
        let mend = right.map(|right| Mend {
            at: begin..end,
            right,
        });
        (mend, is_open)
    }
}

impl Said {
    /// Whether it is not hidden.
    fn goes(self) -> bool {
        matches!(self, Said::NoName | Said::Goes)
    }
}

impl What {
    /// Whether it is one of somebody: the finder is sure, or the person is, or nobody may say otherwise.
    fn is_sure(&self) -> bool {
        match self.group {
            Group::Graded(Grade::Sure) => true,
            Group::Graded(Grade::Ask) => {
                !self.may_spare || matches!(self.said, Said::Settled | Said::Goes)
            }
            Group::Graded(Grade::Office | Grade::Bare) | Group::Own => false,
        }
    }

    /// Whether the person has to say what it is.
    fn is_unclear(&self) -> bool {
        self.group == Group::Graded(Grade::Ask) && self.may_spare && self.said == Said::Nothing
    }
}

/// Where the word for `kind` is among the nine.
fn place(kind: Kind) -> usize {
    match kind {
        Kind::Name(_) | Kind::GivenName | Kind::List(_) | Kind::Sensitive => 0,
        Kind::SchoolNumber => 1,
        Kind::Mobile | Kind::Phone => 2,
        Kind::Email => 3,
        Kind::Address => 4,
        Kind::Resident
        | Kind::ResidentMasked
        | Kind::Foreigner
        | Kind::Passport
        | Kind::Licence => 5,
        Kind::Account => 6,
        Kind::Card => 7,
        Kind::Birth => 8,
    }
}

/// `text` without its line ends and tabs: what stood in several lines or cells comes back in one. A space
/// is left of them only between words.
fn on_one_line(text: &str, kind: Kind) -> String {
    let is_end = |c: char| matches!(c, '\n' | '\r' | '\t');
    if !text.contains(is_end) {
        return text.to_owned();
    }
    let parts = text.split(is_end).map(str::trim);
    let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let has_words = matches!(
        kind,
        Kind::Name(_) | Kind::Address | Kind::Birth | Kind::SchoolNumber
    );
    parts.join(if has_words { " " } else { "" })
}

/// Whether `c` may stand between a word and its particle. Behind a bracket of a remark the particle is the
/// one of the word before it, and behind `_` comes the next part of a file name.
fn is_closing(c: char) -> bool {
    matches!(
        c,
        '*' | '`'
            | '\''
            | '"'
            | '\u{2019}'
            | '\u{201D}'
            | ']'
            | '\u{300D}'
            | '\u{300F}'
            | '\u{3009}'
            | '\u{300B}'
    )
}

/// Tells how much there is, never what.
impl fmt::Debug for Mask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tokens = self.tokens.iter().flatten().flatten().count();
        f.debug_struct("Mask")
            .field("found", &self.whats.len())
            .field("tokens", &tokens)
            .finish_non_exhaustive()
    }
}

/// Tells how long it is, never what it says.
impl fmt::Debug for Covered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Covered")
            .field("bytes", &self.text.len())
            .field("spots", &self.spots.len())
            .finish()
    }
}

/// Tells how long it is, never what it says.
impl fmt::Debug for Lifted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lifted")
            .field("bytes", &self.text.len())
            .field("held", &self.held)
            .field("unknown", &self.unknown)
            .finish()
    }
}
