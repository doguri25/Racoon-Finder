//! Exactly what goes out, as it is shown before it goes.
//!
//! [`prepare`] writes an [`Outgoing`] of what the person wants, and nothing else makes one. Every text goes
//! one way into it: [`Pen::put`] has it covered by the [`Veil`] and adds it to the text that is shown. What
//! is sent is made of pieces of that text ([`Sent::Words`]), and else of the app's own keys, numbers and
//! marks. There is no way to send words that are not shown.
//!
//! The pieces are strings of a JSON text. A file that has quotes, brackets or something like the end of the
//! question in it cannot get out of its string.

use std::ffi::OsStr;
use std::ops::Range;

use rf_vfs::composed;
use serde::ser::{Serialize, SerializeMap, Serializer};

use crate::names::Asked;
use crate::service::Prompt;
use crate::{
    Cost, Covered, Finds, Grade, Model, Service, Shape, Spot, Used, Veil, clean_text, find, limits,
    model, names, question, rules, tokens,
};

/// The most letters a word at the end of a cut text has. More is a text without blanks.
const LONGEST_WORD: usize = 100;
/// The same for a number with blanks in it, as those of phones and cards are written.
const LONGEST_NUMBER: usize = 30;

/// What goes out, at its most telling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What the person has typed, and nothing of a file.
    Sentence,
    /// Names of files, and a sentence.
    Names,
    /// What is in files, or what they are.
    Contents,
}

/// What the person wants from a service.
#[derive(Clone, PartialEq, Eq)]
pub enum Errand {
    Find(find::Wish),
    /// With examples it is [`Kind::Names`].
    Rules(rules::Wish),
    Names(names::Wish),
    Question(question::Wish),
}

/// Where it goes and on what terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct To {
    pub service: Service,
    /// Searches and rules are asked of the cheap one.
    pub grade: Grade,
    /// The model that the person is offered when the one of `grade` is gone.
    pub spare: bool,
    /// Nothing is paid for the key, and what is sent with it may be read and used: of Gemini alone.
    pub is_free: bool,
}

impl To {
    pub(crate) fn model(self) -> Option<&'static Model> {
        model(self.service, self.grade, self.spare)
    }
}

/// More was given than is ever sent, with the most there may be. Nothing was looked at yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TooMuch {
    /// Letters of the sentence.
    Sentence {
        most: usize,
    },
    /// Names as examples.
    Examples {
        most: usize,
    },
    Files {
        most: usize,
    },
    /// Letters of the files: of each when they are to get names, and else of all together.
    Letters {
        most: usize,
    },
}

/// A part of what is shown that belongs together: the sentence, or a file.
#[derive(Clone, PartialEq, Eq)]
pub struct Block {
    /// The name of the file as it goes out. `None`: the sentence.
    pub name: Option<String>,
    /// Its bytes in what is shown, with the name.
    pub at: Range<usize>,
    /// The letters of its text, without the name and what else is said of the file.
    pub letters: usize,
}

/// Exactly what goes out, where it goes, and what was found in it. Made by [`prepare`] alone.
pub struct Outgoing {
    kind: Kind,
    to: To,
    finds: Finds,
    shown: String,
    spots: Vec<Spot>,
    blocks: Vec<Block>,
    system: String,
    form: Form,
    parts: Vec<Part>,
    back: Back,
}

tells_nothing!(Errand, Block, Outgoing, Agreed);

/// What the person has to do before something goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// It may go.
    Open,
    /// It goes once the person has read who gets it.
    Tell,
    /// It goes once the person has seen it and what it costs.
    Ask,
    /// It goes once the person has also confirmed a warning.
    Warn,
    /// The person says of each unsure word whether it is a name, and then it is prepared anew.
    Settle,
    /// It does not go there.
    Refuse,
}

/// What the person did on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Nothing,
    Pressed,
    PressedAfterWarning,
}

/// What the person agreed to send.
///
/// It is sent once: nothing copies it, and whoever sends it has to give it away.
///
/// ```
/// use rf_ai::find::Wish;
/// use rf_ai::{Agreed, Errand, Grade, Language, NoVeil, Seen, Service, To, agree, prepare};
///
/// fn send(_: Agreed) {}
///
/// let errand = Errand::Find(Wish {
///     sentence: "photos of last month".to_owned(),
///     today: jiff::civil::date(2027, 1, 1),
///     is_windows: true,
///     language: Language::English,
/// });
/// let to = To { service: Service::Claude, grade: Grade::Cheap, spare: false, is_free: false };
/// let draft = prepare(&errand, to, &mut NoVeil).expect("a short sentence");
/// let agreed = agree(draft, true, Seen::Nothing).expect("the service is known already");
/// send(agreed);
/// ```
///
/// A second time it does not even compile:
///
/// ```compile_fail,E0382
/// use rf_ai::find::Wish;
/// use rf_ai::{Agreed, Errand, Grade, Language, NoVeil, Seen, Service, To, agree, prepare};
///
/// fn send(_: Agreed) {}
///
/// let errand = Errand::Find(Wish {
///     sentence: "photos of last month".to_owned(),
///     today: jiff::civil::date(2027, 1, 1),
///     is_windows: true,
///     language: Language::English,
/// });
/// let to = To { service: Service::Claude, grade: Grade::Cheap, spare: false, is_free: false };
/// let draft = prepare(&errand, to, &mut NoVeil).expect("a short sentence");
/// let agreed = agree(draft, true, Seen::Nothing).expect("the service is known already");
/// send(agreed);
/// send(agreed);
/// ```
///
/// Nor does a copy of it:
///
/// ```compile_fail,E0599
/// fn twice(agreed: rf_ai::Agreed) -> [rf_ai::Agreed; 2] {
///     [agreed.clone(), agreed]
/// }
/// ```
pub struct Agreed(Outgoing);

/// What is the same in all requests of an errand.
#[derive(Clone, Copy)]
pub(crate) struct Form {
    /// `None`: an answer in words.
    pub shape: Option<&'static Shape>,
    pub most_out: u32,
    pub streams: bool,
}

/// One request.
struct Part {
    /// JSON, of pieces of what is shown.
    text: String,
    /// The tokens that its answer will have about.
    guess: u64,
}

/// How the answer is read.
pub(crate) enum Back {
    Find {
        is_windows: bool,
    },
    Rules,
    /// The files that are named, in the order of the requests.
    Names(Vec<Asked>),
    Text,
}

/// What an errand makes of its wish, with the words in the [`Pen`].
pub(crate) struct Draft {
    pub kind: Kind,
    /// What the service is to do, in the app's words alone.
    pub system: String,
    pub form: Form,
    /// What each request has, and the tokens that its answer will have about.
    pub requests: Vec<(Fields, u64)>,
    pub back: Back,
}

/// An object of what is sent, its keys in their order.
#[derive(Default)]
pub(crate) struct Fields(Vec<(&'static str, Sent)>);

/// What is sent: words of the person's only as a piece of what is shown.
enum Sent {
    Words(Range<usize>),
    List(Vec<Range<usize>>),
    Number(usize),
    Yes,
    Files(Vec<Fields>),
}

impl Fields {
    /// Words of the person's. Without any the key is left out.
    pub fn words(&mut self, key: &'static str, words: Range<usize>) {
        if !words.is_empty() {
            self.0.push((key, Sent::Words(words)));
        }
    }

    pub fn list(&mut self, key: &'static str, list: Vec<Range<usize>>) {
        if !list.is_empty() {
            self.0.push((key, Sent::List(list)));
        }
    }

    pub fn number(&mut self, key: &'static str, number: usize) {
        self.0.push((key, Sent::Number(number)));
    }

    /// Says `key` when it is so, and nothing when not.
    pub fn mark(&mut self, key: &'static str, is_so: bool) {
        if is_so {
            self.0.push((key, Sent::Yes));
        }
    }

    pub fn files(&mut self, files: Vec<Fields>) {
        self.0.push(("files", Sent::Files(files)));
    }
}

/// [`Fields`] with the text that their pieces are of.
struct Written<'a> {
    fields: &'a Fields,
    shown: &'a str,
}

impl Serialize for Written<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Written { fields, shown } = *self;
        let mut object = serializer.serialize_map(Some(fields.0.len()))?;
        for (key, sent) in &fields.0 {
            match sent {
                Sent::Words(at) => object.serialize_entry(key, &shown[at.clone()])?,
                Sent::List(list) => {
                    let list: Vec<&str> = list.iter().map(|at| &shown[at.clone()]).collect();
                    object.serialize_entry(key, &list)?;
                }
                Sent::Number(number) => object.serialize_entry(key, number)?,
                Sent::Yes => object.serialize_entry(key, &true)?,
                Sent::Files(files) => {
                    let files: Vec<Written<'_>> = files
                        .iter()
                        .map(|fields| Written { fields, shown })
                        .collect();
                    object.serialize_entry(key, &files)?;
                }
            }
        }
        object.end()
    }
}

/// Writes what is shown.
pub(crate) struct Pen<'a> {
    veil: &'a mut dyn Veil,
    shown: String,
    spots: Vec<Spot>,
    blocks: Vec<Block>,
}

impl<'a> Pen<'a> {
    fn new(veil: &'a mut dyn Veil) -> Pen<'a> {
        Pen {
            veil,
            shown: String::new(),
            spots: Vec::new(),
            blocks: Vec::new(),
        }
    }

    /// Puts `text` on a line of its own, covered, and tells where it stands.
    pub fn put(&mut self, text: &str) -> Range<usize> {
        self.put_plain(&plain(text))
    }

    /// The same for the text of a file. When it `is_cut`, a word at its end stays here that may be half of
    /// one: nobody knows half of a name for what it is.
    pub fn put_text(&mut self, text: &str, is_cut: bool) -> Range<usize> {
        let text = plain(text);
        self.put_plain(if is_cut { whole_words(&text) } else { &text })
    }

    /// The same for the name of a file. Should its whole path have been given, the folders stay here.
    pub fn put_name(&mut self, name: &str) -> Range<usize> {
        self.put(name.rsplit(['/', '\\']).next().unwrap_or_default())
    }

    /// The same for the sentence, which is a block of its own.
    pub fn sentence(&mut self, text: &str) -> Range<usize> {
        let at = self.put(text);
        if !at.is_empty() {
            self.blocks.push(Block {
                name: None,
                at: at.clone(),
                letters: letters(self.read(&at)),
            });
        }
        at
    }

    /// Ends the block of a file called `name`, which begins at `from` and has its text at `text`.
    pub fn block(&mut self, name: String, from: usize, text: &Range<usize>) {
        // Without any name what comes next has begun the block, behind the end of the line before.
        let is_line_end = from > 0 && self.shown[from..].starts_with('\n');
        let from = from + usize::from(is_line_end);
        self.blocks.push(Block {
            name: Some(name),
            at: from..self.shown.len(),
            letters: letters(self.read(text)),
        });
    }

    /// What was put `at`.
    pub fn read(&self, at: &Range<usize>) -> &str {
        &self.shown[at.clone()]
    }

    fn put_plain(&mut self, text: &str) -> Range<usize> {
        // Nothing has no line, and the veil has nothing to look at.
        if text.is_empty() {
            return self.shown.len()..self.shown.len();
        }
        let Covered { text, spots } = self.veil.cover(text);
        if !self.shown.is_empty() {
            self.shown.push('\n');
        }
        let from = self.shown.len();
        self.shown.push_str(&text);
        self.spots.extend(spots.into_iter().map(|spot| Spot {
            at: from + spot.at.start..from + spot.at.end,
            ..spot
        }));
        from..self.shown.len()
    }
}

/// `text` as it is shown and sent: its lines end in one way, what nobody sees is gone, and its split letters
/// are joined. What nobody sees could be an order to the service, and nobody would be shown it. A veil knows a
/// name by its usual letters, and those are joined last, as something unseen can stand between two parts.
fn plain(text: &str) -> String {
    let lines: String = text
        .replace("\r\n", "\n")
        .chars()
        .map(|letter| match letter {
            '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => '\n',
            _ => letter,
        })
        .collect();
    let clean = clean_text(&lines);
    composed(OsStr::new(&clean))
        .and_then(|joined| joined.into_string().ok())
        .unwrap_or(clean)
}

/// `text` without what may be half of something at its end: of a word, a number or an address. Nobody knows
/// the half for what it is, and it still tells a day of birth or most of a phone's number.
fn whole_words(text: &str) -> &str {
    // A number goes on behind a blank as well, but not behind a letter, or the end of a cell or a line.
    let in_number = |letter: char| {
        !letter.is_alphabetic() && !ends_word(letter) && !matches!(letter, '\n' | '\t')
    };
    let near = last_letters(text, LONGEST_NUMBER);
    let length = near.len() - near.trim_end_matches(in_number).len();
    let (before, number) = text.split_at(text.len() - length);
    if number.contains(char::is_numeric) {
        // It can begin in a word, which is then no whole one either.
        let is_in_word =
            before.ends_with(char::is_alphanumeric) && !number.starts_with(char::is_whitespace);
        return if is_in_word {
            without_last_word(before)
        } else {
            before
        };
    }
    let mut letters = text.chars().rev();
    let is_whole = match letters.next() {
        // That of an address stands behind another letter than the one of a sentence.
        Some('.') => letters.next().is_some_and(is_of_words),
        last => last.is_none_or(|last| last.is_whitespace() || ends_word(last)),
    };
    if is_whole {
        text
    } else {
        without_last_word(text)
    }
}

/// `text` without the word at its end. Where there is no blank near, as in the lines of a table, the word
/// begins behind the last sign that ends one. Without such a sign it is a text that has no blanks, which
/// stays but for what can be of a number or an address.
fn without_last_word(text: &str) -> &str {
    let near = last_letters(text, LONGEST_WORD);
    let at = near
        .rfind(char::is_whitespace)
        .or_else(|| near.rfind(ends_word))
        .unwrap_or_else(|| near.trim_end_matches(|letter| !is_of_words(letter)).len());
    &text[..text.len() - near.len() + at]
}

/// Whether a word is whole that has the sign `letter` behind it: it ends a cell or a sentence. Any other may
/// stand in a number or an address, as in `900101-`, `(02)` and `name@`.
fn ends_word(letter: char) -> bool {
    matches!(
        letter,
        ',' | ';' | '|' | '!' | '?' | '、' | '。' | '，' | '；' | '！' | '？'
    )
}

/// Whether `letter` is one that neither a number nor an address of mail has.
fn is_of_words(letter: char) -> bool {
    letter.is_alphabetic() && !letter.is_ascii()
}

/// The last `count` letters of `text`, or all when it has no more.
fn last_letters(text: &str, count: usize) -> &str {
    let from = text.char_indices().rev().take(count).last();
    from.map_or(text, |(at, _)| &text[at..])
}

/// How many letters `text` has.
pub(crate) fn letters(text: &str) -> usize {
    text.chars().count()
}

/// Writes what goes out for `errand`, every word of it covered by `veil`, which has to lift the answer too.
/// What is too much is refused before anything is looked at.
pub fn prepare(errand: &Errand, to: To, veil: &mut dyn Veil) -> Result<Outgoing, TooMuch> {
    let mut pen = Pen::new(veil);
    let draft = match errand {
        Errand::Find(wish) => wish.fits().map(|()| wish.write(&mut pen)),
        Errand::Rules(wish) => wish.fits().map(|()| wish.write(&mut pen)),
        Errand::Names(wish) => wish.fits().map(|()| wish.write(&mut pen)),
        Errand::Question(wish) => wish.fits().map(|()| wish.write(&mut pen)),
    }?;
    let finds = pen.veil.found();
    let Pen {
        shown,
        spots,
        blocks,
        ..
    } = pen;
    let parts = draft
        .requests
        .iter()
        .map(|(fields, guess)| Part {
            // It is words and numbers, which can always be written.
            text: serde_json::to_string(&Written {
                fields,
                shown: &shown,
            })
            .unwrap_or_default(),
            guess: *guess,
        })
        .collect();
    Ok(Outgoing {
        kind: draft.kind,
        to,
        finds,
        shown,
        spots,
        blocks,
        system: draft.system,
        form: draft.form,
        parts,
        back: draft.back,
    })
}

impl Outgoing {
    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn to(&self) -> To {
        self.to
    }

    pub fn finds(&self) -> Finds {
        self.finds
    }

    /// All that is sent of the person's, letter by letter: a line for each name and each fact, and then the
    /// text. The numbers of the files and what the app itself tells the service are not in it.
    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// The sentence, if there is one, and then a block for each file.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// What is hidden in [`shown`](Self::shown), in its bytes.
    pub fn spots(&self) -> &[Spot] {
        &self.spots
    }

    /// What it costs about. `None`: the price is not known.
    pub fn about(&self) -> Option<Cost> {
        self.cost(tokens, |part| part.guess.min(self.form.most_out.into()))
    }

    /// What it costs at most: no token is smaller than a byte, and no answer longer than it may be.
    pub fn most(&self) -> Option<Cost> {
        self.cost(
            |text| u64::try_from(text.len()).unwrap_or(u64::MAX),
            |_| self.form.most_out.into(),
        )
    }

    /// What all requests cost when `input` counts the tokens of what goes, and `output` those of an answer.
    fn cost(&self, input: impl Fn(&str) -> u64, output: impl Fn(&Part) -> u64) -> Option<Cost> {
        let model = self.to.model()?;
        let schema = self.form.shape.map_or("", |shape| shape.schema);
        let same = limits::FRAME + input(&self.system) + input(schema);
        self.parts
            .iter()
            .map(|part| {
                let used = Used {
                    input: same + input(&part.text),
                    output: output(part),
                };
                Cost::of(used, model)
            })
            .sum()
    }

    /// What each request asks.
    pub(crate) fn prompts(&self) -> impl Iterator<Item = Prompt<'_>> {
        self.parts.iter().map(|part| Prompt {
            system: &self.system,
            text: &part.text,
            shape: self.form.shape,
            most_out: self.form.most_out,
            streams: self.form.streams,
        })
    }

    pub(crate) fn back(&self) -> &Back {
        &self.back
    }
}

/// What the person has to do before `out` goes. `told`: that what they type goes to this service, with a
/// free key or not, was explained to them once.
///
/// What a pupil is known by does not go where it may be read and used. `ChatGPT` takes it covered only, as
/// its terms want no data of children that were not hidden.
pub fn gate(out: &Outgoing, told: bool) -> Gate {
    let Finds {
        pupils,
        ids,
        sensitive,
        spared,
        unclear,
    } = out.finds;
    let is_free = out.to.is_free;
    let is_strict = is_free || out.to.service == Service::ChatGpt;
    let is_plain = spared || sensitive;
    let is_covered = pupils || ids;
    if out.kind == Kind::Sentence {
        if is_plain {
            if is_strict { Gate::Refuse } else { Gate::Ask }
        } else if is_covered || unclear > 0 || !told {
            Gate::Tell
        } else {
            Gate::Open
        }
    } else if (is_plain && is_strict) || (is_covered && is_free) {
        Gate::Refuse
    } else if is_plain || is_covered {
        Gate::Warn
    } else if !is_free {
        Gate::Ask
    } else if unclear > 0 {
        Gate::Settle
    } else {
        Gate::Warn
    }
}

/// Takes what the person did for their agreement, or gives the draft back when that is less than
/// [`gate`] wants.
#[expect(
    clippy::result_large_err,
    reason = "the draft comes back whole, and is no larger than what it becomes"
)]
pub fn agree(out: Outgoing, told: bool, seen: Seen) -> Result<Agreed, Outgoing> {
    let is_enough = match gate(&out, told) {
        Gate::Open => true,
        Gate::Tell | Gate::Ask => seen != Seen::Nothing,
        Gate::Warn => seen == Seen::PressedAfterWarning,
        Gate::Settle | Gate::Refuse => false,
    };
    if is_enough { Ok(Agreed(out)) } else { Err(out) }
}

impl Agreed {
    pub fn to(&self) -> To {
        self.0.to
    }

    /// The draft again, which then wants to be agreed to anew.
    pub fn into_draft(self) -> Outgoing {
        self.0
    }
}

#[cfg(test)]
mod tests;
