//! What a list of rules makes of names.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};

use regex::{Captures, Regex, RegexBuilder};
use rf_core::{Facts, Moment};
use rf_vfs::composed;

use crate::letters::{nth, nth_back, written};
use crate::rule::{Act, Letters, MAX_TEXT, Part, Place, Problem, Rule};
use crate::template::{Template, Variable, Without, is_sign, numbered, split};

/// The most bytes a name has on the way through the rules: far more than any system takes.
pub const LONGEST: usize = 4_096;
/// The most memory that an expression compiles to, and that matching with it takes.
const PATTERN_SIZE: usize = 1 << 20;

/// An item to give a name to, and what is known of it.
#[derive(Clone, Copy, Debug)]
pub struct Item<'a> {
    pub name: &'a OsStr,
    pub is_dir: bool,
    /// Which folder it is in: items with the same number are in the same one.
    pub folder: usize,
    /// The name of that folder.
    pub parent: &'a str,
    /// In the time of this computer, as are `created` and what a camera says.
    pub modified: Option<Moment>,
    pub created: Option<Moment>,
    /// What its file says of itself; `None` while it has not been read.
    pub facts: Option<&'a Facts>,
}

/// What the rules make of a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It stays as it is.
    Same,
    /// Another name, whether an item can have it or not.
    New(String),
    /// Nothing is left of the name but its extension: what is written so (`.jpg`) is no name to give, and
    /// hides the item on many systems. A rule for the whole name that writes it so means it (`.bashrc`).
    Bare(String),
    /// It stays, as the item has no value for this variable.
    Lacks(Variable),
    /// It is not known yet: the file has not been read.
    Reading,
    /// It stays, as it is no text.
    NotText,
    /// The new one has more than [`LONGEST`] bytes.
    TooLong,
}

/// A list of rules, ready to be followed.
#[derive(Clone, Debug)]
pub struct Rules {
    steps: Vec<Step>,
    /// There is an [`Act::Compose`].
    joins: bool,
}

#[derive(Clone, Debug)]
enum Step {
    Name(Template),
    Replace {
        find: Regex,
        with: Template,
        /// `$1` in `with` stands for what a group found.
        groups: bool,
        first_only: bool,
        part: Part,
    },
    Number {
        start: u32,
        step: u32,
        digits: usize,
        between: String,
        place: Place,
        per_folder: bool,
    },
    Insert(Template, Place),
    Remove {
        from: u32,
        count: u32,
        back: bool,
    },
    Case(Letters, Part),
    Extension(String),
    Tidy {
        spaces: bool,
        signs: bool,
    },
}

/// Why an item gets no name.
enum Stop {
    Without(Without),
    TooLong,
}

impl From<Without> for Stop {
    fn from(without: Without) -> Stop {
        Stop::Without(without)
    }
}

/// A name on its way through the rules.
struct Name {
    stem: String,
    extension: Option<String>,
    is_dir: bool,
}

impl Rules {
    /// The rules of `rules` that are on. When some cannot be followed, the place of each of those in
    /// `rules`, and why.
    pub fn new(rules: &[Rule]) -> Result<Rules, Vec<(usize, Problem)>> {
        let mut steps = Vec::new();
        let mut problems = Vec::new();
        let on = rules.iter().enumerate().filter(|(_, rule)| rule.on);
        for (at, rule) in on {
            match step(&rule.act) {
                Ok(step) => steps.extend(step),
                Err(problem) => problems.push((at, problem)),
            }
        }
        let joins = rules.iter().any(|rule| rule.on && rule.act == Act::Compose);
        if problems.is_empty() {
            Ok(Rules { steps, joins })
        } else {
            Err(problems)
        }
    }

    /// Whether some rule takes something from the files themselves ([`Variable::needs_file`]).
    pub fn reads_files(&self) -> bool {
        self.steps.iter().any(|step| match step {
            Step::Name(text) | Step::Replace { with: text, .. } | Step::Insert(text, _) => {
                text.asks().any(Variable::needs_file)
            }
            _ => false,
        })
    }

    /// What becomes of the name of each of `items`, in their order, by which they are numbered. Fewer
    /// than there are items once `stop` says so.
    pub fn apply<'a>(
        &self,
        items: impl IntoIterator<Item = Item<'a>>,
        stop: impl Fn() -> bool,
    ) -> Vec<Outcome> {
        let mut in_folder: HashMap<usize, usize> = HashMap::new();
        let mut out = Vec::new();
        for (at, item) in items.into_iter().enumerate() {
            if stop() {
                break;
            }
            let here = in_folder.entry(item.folder).or_default();
            out.push(self.one(&item, at, *here));
            *here += 1;
        }
        out
    }

    /// What becomes of the name of `item`, number `at` of the list and number `here` of its folder.
    fn one(&self, item: &Item<'_>, at: usize, here: usize) -> Outcome {
        let Some(old) = item.name.to_str() else {
            return Outcome::NotText;
        };
        let whole = joined(old);
        let mut name = Name::new(&whole, item.is_dir);
        for step in &self.steps {
            match follow(step, &mut name, item, (at, here)) {
                Ok(()) => {}
                Err(Stop::TooLong) => return Outcome::TooLong,
                Err(Stop::Without(Without::Reading)) => return Outcome::Reading,
                Err(Stop::Without(Without::Lacks(variable))) => return Outcome::Lacks(variable),
            }
        }
        let new = name.whole();
        let new = joined(&new);
        if new == old || (new == whole && !self.joins) {
            Outcome::Same
        } else if name.stem.is_empty() && name.extension.is_some() {
            Outcome::Bare(new.into_owned())
        } else {
            Outcome::New(new.into_owned())
        }
    }
}

/// `text` with its split letters joined.
pub(crate) fn joined(text: &str) -> Cow<'_, str> {
    match composed(OsStr::new(text)).map(OsString::into_string) {
        Some(Ok(joined)) => Cow::Owned(joined),
        _ => Cow::Borrowed(text),
    }
}

impl Name {
    fn new(whole: &str, is_dir: bool) -> Name {
        let (stem, extension) = split(whole, is_dir);
        Name {
            stem: stem.to_owned(),
            extension: extension.map(str::to_owned),
            is_dir,
        }
    }

    fn whole(&self) -> String {
        match &self.extension {
            Some(extension) => format!("{}.{extension}", self.stem),
            None => self.stem.clone(),
        }
    }

    /// Makes `with` of the part `part` of the name.
    fn change(
        &mut self,
        part: Part,
        with: impl FnOnce(&str) -> Result<String, Stop>,
    ) -> Result<(), Stop> {
        match part {
            Part::Stem => self.stem = with(&self.stem)?,
            Part::Extension => {
                if let Some(extension) = &self.extension {
                    self.extension = Some(with(extension)?).filter(|new| !new.is_empty());
                }
            }
            Part::Whole => *self = Name::new(&with(&self.whole())?, self.is_dir),
        }
        Ok(())
    }

    /// Puts `text` at `place` of the name before its extension.
    fn put(&mut self, text: &str, place: Place) {
        let at = match place {
            Place::Front => 0,
            Place::Back => self.stem.len(),
            Place::At(at) => nth(&self.stem, at),
        };
        self.stem.insert_str(at, text);
    }
}

/// What to do for `act`, if anything.
fn step(act: &Act) -> Result<Option<Step>, Problem> {
    let short = |text: &str| match text.chars().nth(MAX_TEXT) {
        Some(_) => Err(Problem::TooLong),
        None => Ok(()),
    };
    Ok(match act {
        Act::Name { text } => {
            let text = Template::new(text)?;
            (!text.is_empty()).then_some(Step::Name(text))
        }
        Act::Replace {
            find,
            with,
            regex,
            match_case,
            first_only,
            part,
        } => {
            short(find)?;
            let with = Template::new(with)?;
            if find.is_empty() {
                return Ok(None);
            }
            let find = pattern(&joined(find), *regex, *match_case)?;
            if *regex {
                groups_exist(&find, &with)?;
            }
            Some(Step::Replace {
                find,
                with,
                groups: *regex,
                first_only: *first_only,
                part: *part,
            })
        }
        Act::Number {
            start,
            step,
            digits,
            between,
            place,
            per_folder,
        } => {
            short(between)?;
            Some(Step::Number {
                start: *start,
                step: *step,
                digits: (*digits).min(20).into(),
                between: joined(between).into_owned(),
                place: *place,
                per_folder: *per_folder,
            })
        }
        Act::Insert { text, place } => {
            let text = Template::new(text)?;
            (!text.is_empty()).then_some(Step::Insert(text, *place))
        }
        Act::Remove { from, count, back } => Some(Step::Remove {
            from: *from,
            count: *count,
            back: *back,
        }),
        Act::Case { to, part } => Some(Step::Case(*to, *part)),
        Act::Extension { to } => {
            short(to)?;
            Some(Step::Extension(
                joined(to.trim().trim_start_matches('.')).into_owned(),
            ))
        }
        Act::Tidy { spaces, signs } => Some(Step::Tidy {
            spaces: *spaces,
            signs: *signs,
        }),
        Act::Compose => None,
    })
}

/// What finds the text or expression `find`.
fn pattern(find: &str, regex: bool, match_case: bool) -> Result<Regex, Problem> {
    let find = if regex {
        find.to_owned()
    } else {
        regex::escape(find)
    };
    RegexBuilder::new(&find)
        .case_insensitive(!match_case)
        .dot_matches_new_line(true)
        .size_limit(PATTERN_SIZE)
        .dfa_size_limit(PATTERN_SIZE)
        .build()
        .map_err(|error| match error {
            regex::Error::CompiledTooBig(_) => Problem::TooComplex,
            _ => Problem::BadPattern,
        })
}

/// A bit of a text with `$1` in it.
enum Bit<'a> {
    Text(&'a str),
    Group(u32),
}

/// The bits of `text`: `$1` is a group, and so is `${1}`; `$$` is a `$`, and any other `$` too.
fn bits(text: &str) -> impl Iterator<Item = Bit<'_>> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(after) = rest.strip_prefix('$') else {
            let (plain, more) = rest.split_at(rest.find('$').unwrap_or(rest.len()));
            rest = more;
            return Some(Bit::Text(plain));
        };
        let braced = after
            .strip_prefix('{')
            .and_then(|inside| inside.split_once('}'));
        let bare = after.trim_start_matches(|letter: char| letter.is_ascii_digit());
        let bare = after.split_at(after.len() - bare.len());
        for (number, more) in braced.into_iter().chain([bare]) {
            if let Ok(number) = number.parse() {
                rest = more;
                return Some(Bit::Group(number));
            }
        }
        rest = after.strip_prefix('$').unwrap_or(after);
        Some(Bit::Text("$"))
    })
}

/// Whether `find` has all the groups that `with` asks for.
fn groups_exist(find: &Regex, with: &Template) -> Result<(), Problem> {
    let most = find.captures_len();
    for text in with.texts() {
        for bit in bits(text) {
            if let Bit::Group(group) = bit
                && usize::try_from(group).is_ok_and(|group| group >= most)
            {
                return Err(Problem::NoGroup(group));
            }
        }
    }
    Ok(())
}

/// Does `step` to `name`, the one that `item` has got so far; `places` are its numbers in the list and
/// in its folder.
fn follow(
    step: &Step,
    name: &mut Name,
    item: &Item<'_>,
    (at, here): (usize, usize),
) -> Result<(), Stop> {
    match step {
        Step::Name(text) => name.stem = text.text(item, at)?,
        Step::Replace {
            find,
            with,
            groups,
            first_only,
            part,
        } => {
            // What is put in place of each: a text of the user's, in which `$1` stands for a group,
            // or a value, in which it does not.
            let mut pieces: Vec<(String, bool)> = Vec::new();
            with.fill(item, at, |text, is_value| {
                pieces.push((text.to_owned(), *groups && !is_value));
            })?;
            name.change(*part, |text| replaced(text, find, &pieces, *first_only))?;
        }
        Step::Number {
            start,
            step,
            digits,
            between,
            place,
            per_folder,
        } => {
            let number = numbered(*start, *step, *digits, if *per_folder { here } else { at });
            let number = match place {
                Place::Front => number + between,
                Place::Back => format!("{between}{number}"),
                Place::At(_) => number,
            };
            name.put(&number, *place);
        }
        Step::Insert(text, place) => name.put(&text.text(item, at)?, *place),
        Step::Remove { from, count, back } => {
            let from = from.saturating_sub(1);
            let until = from.saturating_add(*count);
            let range = if *back {
                nth_back(&name.stem, until)..nth_back(&name.stem, from)
            } else {
                nth(&name.stem, from)..nth(&name.stem, until)
            };
            name.stem.replace_range(range, "");
        }
        Step::Case(to, part) => name.change(*part, |text| Ok(written(text, *to)))?,
        Step::Extension(to) => {
            if !name.is_dir {
                name.extension = Some(to.clone()).filter(|to| !to.is_empty());
            }
        }
        Step::Tidy { spaces, signs } => tidy(name, *spaces, *signs),
    }
    let length = name.stem.len() + name.extension.as_ref().map_or(0, String::len);
    if length > LONGEST {
        return Err(Stop::TooLong);
    }
    Ok(())
}

/// `text` with every match of `find`, or the first one, made into `pieces`; in those that say so, `$1`
/// is what a group found.
fn replaced(
    text: &str,
    find: &Regex,
    pieces: &[(String, bool)],
    first_only: bool,
) -> Result<String, Stop> {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    let most = if first_only { 1 } else { usize::MAX };
    let put = |out: &mut String, found: &Captures<'_>| {
        for (piece, groups) in pieces {
            if !groups {
                out.push_str(piece);
                continue;
            }
            for bit in bits(piece) {
                out.push_str(match bit {
                    Bit::Text(text) => text,
                    Bit::Group(group) => usize::try_from(group)
                        .ok()
                        .and_then(|group| found.get(group))
                        .map_or("", |found| found.as_str()),
                });
            }
        }
    };
    for found in find.captures_iter(text).take(most) {
        let whole = found.get_match();
        out.push_str(&text[from..whole.start()]);
        put(&mut out, &found);
        from = whole.end();
        if out.len() > LONGEST {
            return Err(Stop::TooLong);
        }
    }
    out.push_str(&text[from..]);
    Ok(out)
}

/// Whether `letter` shows as nothing and is no part of a letter that does.
fn is_hidden(letter: char) -> bool {
    matches!(letter, '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{ad}')
}

/// Does what [`Act::Tidy`] says.
fn tidy(name: &mut Name, spaces: bool, signs: bool) {
    let clean = |text: &str| {
        let text: String = if signs {
            text.chars()
                .filter(|letter| !is_hidden(*letter))
                .map(|letter| if is_sign(letter) { '_' } else { letter })
                .collect()
        } else {
            text.to_owned()
        };
        if spaces {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            text
        }
    };
    // No name ends in a dot or a space on Windows.
    let ended = |mut text: String| {
        if signs {
            text.truncate(text.trim_end_matches(['.', ' ']).len());
        }
        text
    };
    let stem = clean(&name.stem);
    let extension = name.extension.as_deref().map(clean).map(ended);
    match extension.filter(|extension| !extension.is_empty()) {
        Some(extension) => {
            name.stem = stem;
            name.extension = Some(extension);
        }
        None if name.extension.is_none() && ended(stem.clone()) == stem => name.stem = stem,
        // Nothing is left behind the last dot, which goes too. What comes before may have another one.
        None => *name = Name::new(&ended(stem), name.is_dir),
    }
}
