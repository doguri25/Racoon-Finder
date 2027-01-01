//! The numbers in the name of a file: which of them are of a pupil, and which are a day, a class, the number
//! of a task, of a picture or of a version.
//!
//! A number that is taken for a pupil's and is none makes one of two doubts: whose the file is, or whether
//! the name beside it is right. So each says with it how much it is good for ([`Can`]), and what can only
//! be something else is left out.

use std::ops::RangeInclusive;

use super::marks::{MARKS, Word, holds};
use super::seen::{starting, word_length, word_start};

/// The highest number of a pupil: a class has no more pupils.
const HIGHEST: u32 = 200;
/// The grades of a school, and the rooms of a grade.
const GRADES: RangeInclusive<u32> = 1..=6;
const ROOMS: RangeInclusive<u32> = 1..=40;

/// How a number was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    /// `15`
    Plain,
    /// `15번`
    Marked,
    /// `3215`
    Short,
    /// `3-2-15`
    Dashed,
    /// `30215`, `3학년 2반 15번`
    Full,
    /// `3학년 2반 15`: the class is clear, and the number may be that of a picture of it.
    Worded,
    /// `3학년 2반`
    Class,
}

/// What a number is clear enough for. That it agrees with the name beside it counts for every one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Can(u8);

impl Can {
    pub(super) const NOTHING: Can = Can(0);
    /// To be against the name beside it. `과제 2 김하늘` is not.
    pub(super) const DENY: Can = Can(1);
    /// To tell two pupils of one name apart.
    pub(super) const SETTLE: Can = Can(2);
    /// To say which one of several who are named has written it.
    pub(super) const OWN: Can = Can(4);
    /// To ask about the pupil with this number where there is no name.
    pub(super) const HINT: Can = Can(8);
    pub(super) const ALL: Can = Can(15);
    /// Less than [`Can::SETTLE`]: to say who of two of one name it rather is, and that a name which is a word
    /// too is meant as a name. `과제 03 김하늘` may be the third task of the other one.
    pub(super) const LEAN: Can = Can(16);

    pub(super) fn has(self, other: Can) -> bool {
        self.0 & other.0 != 0
    }

    pub(super) const fn and(self, other: Can) -> Can {
        Can(self.0 | other.0)
    }
}

/// What a number of a name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stated {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) form: Form,
    pub(super) grade: Option<u8>,
    pub(super) room: Option<u8>,
    pub(super) number: Option<u16>,
    /// Whether nothing but numbers stands before it.
    pub(super) is_front: bool,
    pub(super) can: Can,
}

pub(super) struct Numbers {
    pub(super) stated: Vec<Stated>,
    /// Where what belongs to a number ends, such as `번` and `모둠`: a word may begin there.
    pub(super) ends: Vec<usize>,
}

/// The word behind the digits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Label {
    Nothing,
    Grade,
    Room,
    Number,
    /// `2번 과제` is of the second pupil, or the second one.
    Task,
    /// It counts something else.
    Unit,
}

/// What a number counts by the word before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Counting {
    Nothing,
    /// The word is not known, and the number has one digit: `국어 2`.
    Maybe,
    /// A letter is joined to its front, or the word says what it counts: `과제 2`.
    Work,
    /// The same with the name of a camera or a program: `IMG_0015`.
    Picture,
}

/// What stands right before a number in its chain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    Nothing,
    /// Another number, and nobody knows which of the two is the pupil's: `1 15`.
    Number,
    /// A number that counts something: `과제 2 15`.
    Counted,
    /// The number of the pupil (`15번-1`), or the name of a picture.
    Said,
}

/// Digits and the word behind them.
#[derive(Clone, Copy)]
struct Token {
    from: usize,
    to: usize,
    digits: usize,
    value: u32,
    label: Label,
    /// What is between it and the one before, when nothing but signs is.
    join: Option<char>,
    is_front: bool,
    counting: Counting,
}

impl Token {
    fn is(&self, label: Label) -> bool {
        self.label == label
    }

    fn is_joined(&self, by: &[char]) -> bool {
        self.join.is_some_and(|join| by.contains(&join))
    }

    fn small(&self) -> Option<u8> {
        u8::try_from(self.value).ok()
    }

    /// The number of a pupil that it may be.
    fn number(&self) -> Option<u16> {
        let is_one = (1..=HIGHEST).contains(&self.value) && self.digits <= 3;
        u16::try_from(self.value).ok().filter(|_| is_one)
    }

    /// What it says alone, in `form`.
    fn says(&self, form: Form, can: Can) -> Stated {
        Stated {
            from: self.from,
            to: self.to,
            form,
            grade: None,
            room: None,
            number: self.number(),
            is_front: self.is_front,
            can,
        }
    }
}

/// The numbers of `text`. A pupil's name may start at `names`: what begins there is no word behind a number.
pub(super) fn read(text: &[char], names: &[usize]) -> Numbers {
    let tokens = tokens(text, names);
    let mut stated = Vec::new();
    let mut from = 0;
    while from < tokens.len() {
        let more = tokens[from + 1..].iter();
        let to = from + 1 + more.take_while(|token| token.join.is_some()).count();
        chain(&tokens[from..to], &mut stated);
        from = to;
    }
    Numbers {
        stated,
        ends: tokens.iter().map(|token| token.to).collect(),
    }
}

fn tokens(text: &[char], names: &[usize]) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut is_front = true;
    let mut at = 0;
    while at < text.len() {
        if !text[at].is_ascii_digit() {
            // A bracket in front is a word as well: `[국어] 2`.
            is_front &= !text[at].is_alphabetic();
            at += 1;
            continue;
        }
        let digits = text[at..].iter().take_while(|c| c.is_ascii_digit()).count();
        let end = at + digits;
        let (label, to) = label(text, end, names);
        let value = text[at..end].iter().filter_map(|c| c.to_digit(10));
        let before = tokens.last().map(|token| token.to);
        let join = before.and_then(|before| join(&text[before..at]));
        tokens.push(Token {
            from: at,
            to,
            digits,
            value: value.fold(0, |all, digit| all.saturating_mul(10).saturating_add(digit)),
            label,
            join,
            is_front,
            counting: match counting(&text[before.unwrap_or(0)..at]) {
                _ if join.is_some() => Counting::Nothing,
                Counting::Maybe if digits > 1 => Counting::Nothing,
                counting => counting,
            },
        });
        at = to;
    }
    tokens
}

/// The sign between two numbers of a chain: the first that is no space, and `+` for none at all.
fn join(between: &[char]) -> Option<char> {
    let is_one = between.iter().all(|c| " -_./~:".contains(*c));
    let sign = between.iter().find(|c| **c != ' ').or(between.first());
    is_one.then(|| sign.copied().unwrap_or('+'))
}

/// What stands behind the digits that end at `at`, and where it ends.
fn label(text: &[char], at: usize, names: &[usize]) -> (Label, usize) {
    if names.contains(&at) {
        return (Label::Nothing, at);
    }
    let behind = &text[at..];
    if let Some((label, length)) = label_of(behind, |to| names.contains(&(at + to))) {
        return checked(text, label, at + length);
    }
    // `3 학년`: a whole word.
    let Some(apart) = behind.strip_prefix(&[' ']) else {
        return (Label::Nothing, at);
    };
    let length = word_length(apart);
    match label_of(&apart[..length], |_| false) {
        Some((label, all)) if all == length && !names.contains(&(at + 1)) => {
            checked(text, label, at + 1 + length)
        }
        _ => (Label::Nothing, at),
    }
}

/// `2번 문제` is the number of a question.
fn checked(text: &[char], label: Label, to: usize) -> (Label, usize) {
    let behind = &text[to..];
    let behind = behind.strip_prefix(&[' ']).unwrap_or(behind);
    let is_before = |words: &[Word]| starting(behind, words).is_some();
    let label = match label {
        Label::Number if is_before(&MARKS.asked) => Label::Unit,
        Label::Number if is_before(&MARKS.task) => Label::Task,
        _ => label,
    };
    (label, to)
}

/// The word that `behind` starts with and its length, when it says what a number is.
fn label_of(behind: &[char], is_name: impl Fn(usize) -> bool) -> Option<(Label, usize)> {
    let whole = |word: &Word, label| behind.starts_with(word).then_some((label, word.len()));
    let unit = starting(behind, &MARKS.unit).map(|length| (Label::Unit, length));
    let alone = starting(behind, &MARKS.unit_alone).filter(|length| {
        let rest = &behind[*length..];
        let rest = &rest[..word_length(rest)];
        rest.is_empty() || is_name(*length) || MARKS.starts_known(rest)
    });
    [
        whole(&MARKS.grade, Label::Grade),
        whole(&MARKS.room, Label::Room),
        whole(&MARKS.number, Label::Number),
        unit,
        alone.map(|length| (Label::Unit, length)),
    ]
    .into_iter()
    .flatten()
    .max_by_key(|(_, length)| *length)
}

/// What a number counts that stands right behind `before`.
fn counting(before: &[char]) -> Counting {
    let is_between = |c: &char| !" ._-#([".contains(*c);
    let end = before.iter().rposition(is_between).map_or(0, |at| at + 1);
    let word = &before[word_start(&before[..end])..end];
    if word.is_empty() {
        return Counting::Nothing;
    }
    let is_latin = word.iter().all(char::is_ascii);
    let mut ends = (0..word.len()).map(|at| &word[at..]);
    let is_known = if is_latin {
        MARKS.counted.contains(word)
    } else {
        ends.any(|end| MARKS.counted.contains(end))
    };
    match (is_known || end == before.len(), is_latin) {
        (false, _) => Counting::Maybe,
        (true, false) => Counting::Work,
        (true, true) => Counting::Picture,
    }
}

/// Puts what the numbers of one chain say into `stated`.
fn chain(tokens: &[Token], stated: &mut Vec<Stated>) {
    let is_picture = tokens[0].counting == Counting::Picture && tokens[0].digits > 4;
    let usual = if is_picture {
        Before::Said
    } else {
        Before::Nothing
    };
    let mut before = usual;
    let mut at = 0;
    let mut is_after_day = false;
    while let Some(first) = tokens.get(at) {
        let rest = &tokens[at..];
        let beside = std::mem::replace(&mut before, usual);
        if let Some(length) = day(rest) {
            is_after_day = true;
            at += length;
        } else if let Some(length) = phone(rest) {
            at += length;
        } else if first.digits > 5 {
            is_after_day = true;
            at += 1;
        } else if first.is(Label::Unit) {
            at += 1;
        } else if is_after_day && is_time(rest) {
            at += 3;
        } else {
            let (length, says) = one(rest, beside);
            before = match says.map(|says| says.form) {
                None => usual,
                Some(Form::Plain) if beside != Before::Said => match first.counting {
                    Counting::Nothing | Counting::Maybe => Before::Number,
                    Counting::Work | Counting::Picture => Before::Counted,
                },
                Some(_) => Before::Said,
            };
            stated.extend(says);
            at += length;
        }
    }
}

/// How many of `tokens` are a day or the month of a year.
fn day(tokens: &[Token]) -> Option<usize> {
    let first = tokens.first().filter(|token| token.is(Label::Nothing))?;
    let is_year = first.digits == 4 && (1950..=2099).contains(&first.value);
    let is_short = first.digits == 2 && first.value > 12;
    let part = |at: usize, most: u32| {
        tokens.get(at).is_some_and(|token| {
            token.is(Label::Nothing)
                && token.digits <= 2
                && (1..=most).contains(&token.value)
                && (token.is_joined(&['-', '.', '_', '/']) || is_year && token.is_joined(&[' ']))
        })
    };
    if (is_year || is_short) && part(1, 12) && part(2, 31) {
        return Some(3);
    }
    let is_month = part(1, 12) && !tokens[1].is_joined(&[' ']);
    is_year.then_some(if is_month { 2 } else { 1 })
}

/// How many of `tokens` are a phone: `010-0000-1234`, `0000-1234`.
fn phone(tokens: &[Token]) -> Option<usize> {
    let part = |at: usize, digits: RangeInclusive<usize>| {
        tokens.get(at).is_some_and(|token| {
            let is_joined = at == 0 || token.is_joined(&['-', '.', ' ']);
            token.is(Label::Nothing) && digits.contains(&token.digits) && is_joined
        })
    };
    // The first part of one starts with a zero.
    let is_first = tokens.first().is_some_and(|token| match token.digits {
        2 => token.value < 10,
        3 => token.value < 100,
        _ => false,
    });
    if is_first && part(1, 3..=4) && part(2, 4..=4) {
        return Some(3);
    }
    let is_rest = part(0, 3..=4) && part(1, 4..=4) && tokens[1].is_joined(&['-']);
    is_rest.then_some(2)
}

/// Whether `tokens` start with a time behind a day: `10-11-12`.
fn is_time(tokens: &[Token]) -> bool {
    let of_two = |token: &Token| token.is(Label::Nothing) && token.digits == 2;
    tokens.len() >= 3
        && tokens[..3].iter().all(of_two)
        && !tokens[1..3].iter().any(|token| token.is_joined(&[' ']))
}

/// What the first of `tokens` says, and how many of them it took.
fn one(tokens: &[Token], beside: Before) -> (usize, Option<Stated>) {
    let first = &tokens[0];
    if let Some(worded) = worded(tokens) {
        return worded;
    }
    if first.is(Label::Number) || first.is(Label::Task) {
        let can = if first.is(Label::Task) {
            Can::HINT
        } else {
            Can::ALL
        };
        return (1, first.number().map(|_| first.says(Form::Marked, can)));
    }
    if let Some(says) = school_number(first) {
        return (1, Some(says));
    }
    if first.digits > 3 {
        return (1, None);
    }
    if let Some(says) = dashed(tokens) {
        return (3, Some(says));
    }
    let is_plain = |token: &&Token| token.is(Label::Nothing);
    let is_apart = |token: &Token| token.is_joined(&[' ', '_']);
    let parts = tokens[1..]
        .iter()
        .filter(is_plain)
        .take_while(|token| !is_apart(token));
    let parts = parts.count();
    let is_first_of_two = tokens.get(1).filter(is_plain).is_some_and(is_apart);
    let can = if parts > 0 || is_first_of_two {
        // `15-1`, `15_1`: no month is so high, so that it may be a part of what the pupil did.
        let may_be_pupil = first.is_front && first.value > 12;
        if may_be_pupil {
            Can::HINT
        } else {
            Can::NOTHING
        }
    } else {
        plain_can(first, beside)
    };
    // `3-15` is a day, a class or the third part of fifteen.
    let is_something = parts == 0 || can != Can::NOTHING;
    let says = first.number().filter(|_| is_something);
    (1 + parts, says.map(|_| first.says(Form::Plain, can)))
}

/// What a number by itself is clear enough for.
fn plain_can(token: &Token, beside: Before) -> Can {
    match (beside, token.counting) {
        (Before::Counted, _) => Can::SETTLE,
        (Before::Nothing, Counting::Nothing) if token.is_front => Can::ALL,
        (Before::Nothing, Counting::Nothing) => Can::DENY.and(Can::SETTLE).and(Can::OWN),
        (Before::Nothing, Counting::Maybe) => Can::OWN,
        // Few tasks come to two digits, and pupils are often numbered with two.
        (Before::Nothing, Counting::Work) if token.digits == 2 => Can::LEAN,
        _ => Can::NOTHING,
    }
}

/// `3-2-15`, `3-2 15번`.
fn dashed(tokens: &[Token]) -> Option<Stated> {
    let [first, second, third, ..] = tokens else {
        return None;
    };
    let is_plain = |token: &Token| token.is(Label::Nothing) && token.digits <= 2;
    let is_one = is_plain(first)
        && is_plain(second)
        && (third.is(Label::Nothing) || third.is(Label::Number))
        && GRADES.contains(&first.value)
        && ROOMS.contains(&second.value)
        && !second.is_joined(&[' '])
        && !(third.is_joined(&[' ', '_']) && is_month_and_day(third, tokens.get(3)));
    let number = third.number().filter(|_| is_one)?;
    let is_free = matches!(first.counting, Counting::Nothing | Counting::Maybe);
    Some(Stated {
        to: third.to,
        grade: first.small(),
        room: second.small(),
        number: Some(number),
        ..first.says(Form::Dashed, if is_free { Can::ALL } else { Can::NOTHING })
    })
}

/// Whether the two may be the day of a month: `3.15`.
fn is_month_and_day(month: &Token, day: Option<&Token>) -> bool {
    let is_part = |token: &Token, most: u32| {
        token.is(Label::Nothing) && token.digits <= 2 && (1..=most).contains(&token.value)
    };
    is_part(month, 12) && day.is_some_and(|day| is_part(day, 31))
}

/// `3학년 2반 15번`, `2반 15`, `3-2반`: what a word says to be a class.
fn worded(tokens: &[Token]) -> Option<(usize, Option<Stated>)> {
    let first = tokens[0];
    let is_room = |at: usize| tokens.get(at).is_some_and(|token| token.is(Label::Room));
    let has_grade = first.is(Label::Grade) || first.is(Label::Nothing) && is_room(1);
    let at = usize::from(has_grade);
    if !is_room(at) {
        // A grade alone says too little: each of its classes may be meant.
        return first.is(Label::Grade).then_some((1, None));
    }
    let grade = first
        .small()
        .filter(|_| has_grade && GRADES.contains(&first.value));
    let class = Stated {
        to: tokens[at].to,
        grade,
        room: tokens[at].small(),
        number: None,
        ..first.says(Form::Class, Can::ALL)
    };
    // Without its word it is the pupil's only when it is alone: `3학년 2반 3.15` is a day, `3학년 2반 1-3모둠`
    // are three groups.
    let goes_on = tokens.get(at + 2).is_some_and(|token| {
        !token.is_joined(&[' ', '_']) || token.is(Label::Nothing) && token.digits <= 2
    });
    let pupil = tokens.get(at + 1).and_then(|next| {
        let form = match next.label {
            Label::Number => Form::Full,
            Label::Nothing if !goes_on => Form::Worded,
            _ => return None,
        };
        Some((next.to, form, next.number()?))
    });
    Some(match pupil {
        Some((to, form, number)) => {
            let number = Some(number);
            (
                at + 2,
                Some(Stated {
                    to,
                    form,
                    number,
                    ..class
                }),
            )
        }
        None => (at + 1, Some(class)),
    })
}

/// `30215` and `3215`. What may be a day as well says nothing.
fn school_number(token: &Token) -> Option<Stated> {
    let (grades, form) = match token.digits {
        4 => (1_000, Form::Short),
        5 => (10_000, Form::Full),
        _ => return None,
    };
    let (grade, rest) = (token.value / grades, token.value % grades);
    let (room, number) = (rest / 100, rest % 100);
    let (month, day) = (token.value / 100, token.value % 100);
    let may_be_day = (1..=12).contains(&month) && (1..=31).contains(&day);
    let is_one = GRADES.contains(&grade) && ROOMS.contains(&room) && number > 0 && !may_be_day;
    if !is_one || !token.is(Label::Nothing) {
        return None;
    }
    // Five digits are hardly ever the number of a task, but a camera comes to them.
    let is_clear = match token.counting {
        Counting::Nothing | Counting::Maybe => true,
        Counting::Work => form == Form::Full,
        Counting::Picture => false,
    };
    let small = |value: u32| u8::try_from(value).ok();
    Some(Stated {
        grade: small(grade),
        room: small(room),
        number: u16::try_from(number).ok(),
        ..token.says(form, if is_clear { Can::ALL } else { Can::NOTHING })
    })
}

/// Whether `text` says that it is the work of a group: `1모둠`, `2조`.
pub(super) fn is_of_a_group(text: &[char], ends: &[usize]) -> bool {
    let is_group_number = |end: &usize| {
        let before = &text[..*end];
        let fitting = MARKS
            .group_number
            .iter()
            .find(|word| before.ends_with(word));
        fitting.is_some_and(|word| {
            let digits = &before[..before.len() - word.len()];
            digits
                .last()
                .is_some_and(|c| c.is_ascii_digit() || *c == ' ')
        })
    };
    MARKS.group.iter().any(|word| holds(text, word)) || ends.iter().any(is_group_number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::seen::Seen;

    /// Each number of `text` as grade, room, number, and what it can do by its first letters. `f` is for
    /// one in front.
    fn said(text: &str) -> Vec<String> {
        let seen = Seen::new(text);
        let all = read(&seen.text, &[]).stated.into_iter();
        let part = |part: Option<u16>| part.map_or("-".to_owned(), |part| part.to_string());
        all.map(|one| {
            let [grade, room] = [one.grade, one.room].map(|part| part.map(u16::from));
            let can = [
                (Can::DENY, 'd'),
                (Can::SETTLE, 's'),
                (Can::OWN, 'o'),
                (Can::HINT, 'h'),
                (Can::LEAN, 'l'),
            ];
            let can = can
                .iter()
                .filter(|(can, _)| one.can.has(*can))
                .map(|(_, sign)| *sign);
            let can: String = can.chain(one.is_front.then_some('f')).collect();
            let [grade, room, number] = [grade, room, one.number].map(part);
            format!("{:?} {grade} {room} {number} {can}", one.form)
        })
        .collect()
    }

    #[test]
    fn numbers_say_what_they_are() {
        for (text, expected) in [
            ("15 가", "Plain - - 15 dsohf"),
            ("015가", "Plain - - 15 dsohf"),
            ("(15)가", "Plain - - 15 dsohf"),
            ("가 15 나", "Plain - - 15 dso"),
            ("15번가", "Marked - - 15 dsohf"),
            ("15 번 가", "Marked - - 15 dsohf"),
            ("15번 과제", "Marked - - 15 hf"),
            ("3-2-15 가", "Dashed 3 2 15 dsohf"),
            ("3_2_15", "Dashed 3 2 15 dsohf"),
            ("3-2 15 가", "Dashed 3 2 15 dsohf"),
            ("3-2-15번", "Dashed 3 2 15 dsohf"),
            ("30215", "Full 3 2 15 dsohf"),
            ("3215 가", "Short 3 2 15 dsohf"),
            ("3학년 2반 15번 가", "Full 3 2 15 dsohf"),
            ("3학년2반15번가", "Full 3 2 15 dsohf"),
            ("3 학년 2 반 15 번", "Full 3 2 15 dsohf"),
            ("3학년 2반 15", "Worded 3 2 15 dsohf"),
            ("3학년 2반_1", "Worded 3 2 1 dsohf"),
            ("3학년 2반 3.15", "Class 3 2 - dsohf"),
            ("3학년 2반 27.3.2", "Class 3 2 - dsohf"),
            ("3학년 2반 3-1", "Class 3 2 - dsohf"),
            ("3-2반 15번", "Full 3 2 15 dsohf"),
            ("2반 15번", "Full - 2 15 dsohf"),
            ("3학년 2반 가", "Class 3 2 - dsohf"),
            ("2반", "Class - 2 - dsohf"),
            // What it counts is said before it: its two digits may help, and settle nothing.
            ("과제 2 가", "Plain - - 2 "),
            ("국어숙제2", "Plain - - 2 "),
            ("국어 2 가", "Plain - - 2 o"),
            ("국어 12 가", "Plain - - 12 dso"),
            ("독서록 15 가", "Plain - - 15 l"),
            ("IMG_2", "Plain - - 2 "),
            ("IMG_15 가", "Plain - - 15 "),
            ("v03 가", "Plain - - 3 "),
            ("ver.2", "Plain - - 2 "),
            ("IMG_1234", "Short 1 2 34 "),
            ("DSC_30215", "Full 3 2 15 "),
            ("과제_30215", "Full 3 2 15 dsoh"),
            // A day, and what is behind it.
            ("20270302_15_가", "Plain - - 15 dsohf"),
            ("2027-03-02 15", "Plain - - 15 dsohf"),
            ("27.3.2. 15번", "Marked - - 15 dsohf"),
            ("2027-03-02 3-2-15", "Dashed 3 2 15 dsohf"),
            ("KakaoTalk_20270302_101112345_01", "Plain - - 1 "),
            // Parts of what a pupil did.
            ("15-1", "Plain - - 15 hf"),
            ("15-1-40", "Plain - - 15 hf"),
            ("3조사보고서", "Plain - - 3 dsohf"),
            ("3장래희망", "Plain - - 3 dsohf"),
        ] {
            assert_eq!(said(text), [expected], "{text}");
        }
    }

    #[test]
    fn two_numbers_side_by_side_are_no_evidence() {
        for (text, expected) in [
            ("1 15 가", ["Plain - - 1 f", "Plain - - 15 f"]),
            ("3_15_가", ["Plain - - 3 f", "Plain - - 15 f"]),
            ("15_2", ["Plain - - 15 hf", "Plain - - 2 f"]),
            // But where the first one is known the other is known too.
            ("15번-1", ["Marked - - 15 dsohf", "Plain - - 1 f"]),
            ("3-2-15_2", ["Dashed 3 2 15 dsohf", "Plain - - 2 f"]),
            ("3학년 2반 15번-1", ["Full 3 2 15 dsohf", "Plain - - 1 f"]),
            ("3학년 2반 1-3모둠", ["Class 3 2 - dsohf", "Plain - - 1 f"]),
            ("과제 2 16 가", ["Plain - - 2 ", "Plain - - 16 s"]),
        ] {
            assert_eq!(said(text), expected, "{text}");
        }
    }

    #[test]
    fn what_is_no_pupils_says_nothing() {
        for text in [
            "20270302",
            "270302",
            "2027-03-02",
            "2027.3.2.",
            "27-3-2",
            "15-1-2",
            "2027",
            "2027-03",
            "2027 03 02",
            "2027년 3월 2일",
            "0302",
            "1215",
            "3-2",
            "3-15",
            "3.2.",
            "3-2 3.15",
            "3-2_12.24",
            "7-77-77",
            "1학기",
            "3학년 1학기",
            "3학년",
            "3월",
            "2주차",
            "1단원",
            "2조",
            "2조발표",
            "2모둠",
            "제2회",
            "15쪽",
            "15번 문제",
            "2번문제",
            "0",
            "0번",
            "999",
            "71215",
            "12345678901234567890",
            "010-0000-1234",
            "0000-1234",
            "02 000 1234",
            "2027-03-05-10-11-12",
            "2027-03-02 01.02.15",
        ] {
            assert_eq!(said(text), <[String; 0]>::default(), "{text}");
        }
    }
}
