//! What is shown of a value: enough to know it again, and too little to use it.

use super::Kind;
use super::phone::national;
use crate::fold::Folded;

/// What stands for a letter that is not shown.
const COVER: char = '*';
/// The most of them for one value, as their number tells how long it is.
const MOST: usize = 8;

/// `value` with its middle covered: `991231-3******`, `010-****-1234`, `김*늘`. It is never the whole value,
/// whatever was given.
pub fn masked(kind: Kind, value: &str) -> String {
    let folded = Folded::word(value);
    let letters: Vec<char> = folded.letters.iter().map(|letter| letter.c).collect();
    let digits: String = letters.iter().filter(|c| c.is_ascii_digit()).collect();
    let shown = match kind {
        Kind::Resident | Kind::Foreigner => resident(&digits),
        Kind::ResidentMasked => covered_resident(&digits),
        Kind::Passport => passport(&letters, &digits),
        Kind::Licence => licence(&digits),
        Kind::Mobile | Kind::Phone => phone(&national(&folded.letters)),
        Kind::Email => mail(&letters),
        Kind::Card => card(&digits),
        Kind::Account => ends(&digits.chars().collect::<Vec<_>>(), 3, 2),
        Kind::Address => address(value),
        Kind::Birth => birth(&digits, &letters),
        Kind::Name(_) => Some(name(&letters)),
        Kind::GivenName | Kind::Sensitive => Some(front(&letters)),
        Kind::SchoolNumber if !digits.is_empty() => Some(numbers(value)),
        Kind::SchoolNumber | Kind::List(_) => None,
    };
    shown.unwrap_or_else(|| covers(3))
}

fn covers(count: usize) -> String {
    COVER.to_string().repeat(count.min(MOST))
}

/// The first and the last letters of something, when more are between them than are shown.
fn ends(letters: &[char], first: usize, last: usize) -> Option<String> {
    let between = letters.len().checked_sub(first + last)?;
    (between > 1).then(|| {
        let front: String = letters[..first].iter().collect();
        let back: String = letters[letters.len() - last..].iter().collect();
        front + &covers(between) + &back
    })
}

fn resident(digits: &str) -> Option<String> {
    // A spreadsheet dropped the noughts.
    let whole = format!("{digits:0>13}");
    let born = whole.get(..6)?;
    let sex = whole.get(6..7)?;
    (whole.len() == 13).then(|| format!("{born}-{sex}{}", covers(6)))
}

fn covered_resident(digits: &str) -> Option<String> {
    let year = digits.get(..2)?;
    let sex = digits.get(6..7).unwrap_or("*");
    Some(format!("{year}{}-{sex}{}", covers(4), covers(6)))
}

fn passport(letters: &[char], digits: &str) -> Option<String> {
    let first = letters.first()?.to_ascii_uppercase();
    let last = digits.get(digits.len().checked_sub(2)?..)?;
    (letters.len() > 5).then(|| format!("{first}{}{last}", covers(letters.len() - 3)))
}

fn licence(digits: &str) -> Option<String> {
    let last = digits.get(digits.len().checked_sub(2)?..)?;
    match digits.len() {
        12 => Some(format!("{}-**-{}-{last}", digits.get(..2)?, covers(6))),
        10 => Some(format!("**-{}-{last}", covers(6))),
        _ => None,
    }
}

fn phone(digits: &str) -> Option<String> {
    let first = match digits.as_bytes() {
        [b'0', b'2', ..] => 2,
        [b'0', b'5', b'0', ..] => 4,
        _ => 3,
    };
    let between = digits.len().checked_sub(first + 4)?;
    let (front, back) = (digits.get(..first)?, digits.get(first + between..)?);
    (between > 1).then(|| format!("{front}-{}-{back}", covers(between)))
}

fn mail(letters: &[char]) -> Option<String> {
    let sign = letters.iter().position(|c| *c == '@')?;
    let domain: String = letters[sign..].iter().collect();
    Some(format!("{}{domain}", front(&letters[..sign])))
}

fn card(digits: &str) -> Option<String> {
    let last = digits.get(digits.len().checked_sub(4)?..)?;
    (digits.len() > 12).then(|| format!("{}-****-****-{last}", &digits[..4]))
}

/// The town, without the road and the number of the house.
fn address(value: &str) -> Option<String> {
    let words: Vec<&str> = value.split_whitespace().collect();
    let places = words.len().saturating_sub(2).min(2);
    // A road or a number may be among the first words of an address that begins with them.
    let places = words[..places]
        .iter()
        .take_while(|word| !word.contains(|c: char| c.is_ascii_digit()));
    let places: Vec<&str> = places.copied().collect();
    if places.is_empty() {
        let first = words.first()?.chars().next()?;
        return Some(format!("{first}{}", covers(3)));
    }
    Some(format!("{} {}", places.join(" "), covers(3)))
}

fn birth(digits: &str, letters: &[char]) -> Option<String> {
    let year = letters.iter().take_while(|c| c.is_ascii_digit()).count();
    match (year, digits.len()) {
        (2 | 4, len) if len > year => Some(format!("{}. **. **.", digits.get(..year)?)),
        (8, _) => Some(format!("{}{}", digits.get(..4)?, covers(4))),
        (6, _) => Some(format!("{}{}", digits.get(..2)?, covers(4))),
        (5, _) => Some(format!("{}{}", digits.get(..1)?, covers(4))),
        _ => None,
    }
}

fn name(letters: &[char]) -> String {
    match letters {
        [] => covers(1),
        [first, last] if !last.is_ascii() => format!("{first}{}", covers(1)),
        [first, between @ .., last] if !between.is_empty() => {
            format!("{first}{}{last}", covers(between.len()))
        }
        letters => front(letters),
    }
}

/// The first letter, when there are more.
fn front(letters: &[char]) -> String {
    match letters {
        [first, rest @ ..] if !rest.is_empty() => format!("{first}{}", covers(rest.len().max(1))),
        _ => covers(1),
    }
}

/// A number of a pupil is short, so none of its digits is shown.
fn numbers(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_numeric() { COVER } else { c })
        .collect()
}
