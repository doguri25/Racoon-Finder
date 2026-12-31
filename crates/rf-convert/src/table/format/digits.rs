//! Numbers as people read them.

use super::parse::Token;

/// How many digits of a number are true.
const TRUE: usize = 15;
/// The powers of ten from and up to which a number is written out.
const WRITTEN_OUT: std::ops::RangeInclusive<i32> = -9..=20;

/// A number by its digits: `0.` and then `digits`, times ten to the `point`.
#[derive(Clone, Debug)]
pub(super) struct Digits {
    digits: Vec<u8>,
    point: i32,
}

impl Digits {
    /// Those of `value`, which is not below nothing.
    pub fn of(value: f64) -> Digits {
        let text = format!("{value:.*e}", TRUE - 1);
        let (digits, power) = text.split_once('e').unwrap_or(("0", "0"));
        let digits = digits.bytes().filter(u8::is_ascii_digit);
        let mut digits = Digits {
            digits: digits.map(|digit| digit - b'0').collect(),
            point: power.parse::<i32>().unwrap_or(0) + 1,
        };
        digits.trim();
        digits
    }

    fn trim(&mut self) {
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.digits.is_empty() {
            self.point = 0;
        }
    }

    /// Rounds it to so many digits after the point. A five goes up, as people do it.
    fn round(&mut self, after: usize) {
        let kept = i64::from(self.point) + i64::try_from(after).unwrap_or(i64::MAX);
        let Ok(kept) = usize::try_from(kept) else {
            self.digits.clear();
            self.trim();
            return;
        };
        if kept >= self.digits.len() {
            return;
        }
        let is_up = self.digits[kept] >= 5;
        self.digits.truncate(kept);
        if is_up {
            loop {
                match self.digits.pop() {
                    Some(9) => {}
                    Some(digit) => {
                        self.digits.push(digit + 1);
                        break;
                    }
                    None => {
                        self.digits.push(1);
                        self.point += 1;
                        break;
                    }
                }
            }
        }
        self.trim();
    }

    /// The digit `place` places before the point, from 0; or after it, from -1.
    fn at(&self, place: i32) -> u8 {
        let index = usize::try_from(i64::from(self.point) - 1 - i64::from(place));
        let digit = index.ok().and_then(|index| self.digits.get(index));
        digit.map_or(b'0', |digit| b'0' + digit)
    }
}

/// `value` by itself, with all its digits that are true.
pub(super) fn plain(value: f64) -> String {
    let digits = Digits::of(value.abs());
    let mut text = String::new();
    if value < 0.0 && !digits.digits.is_empty() {
        text.push('-');
    }
    let length = i32::try_from(digits.digits.len()).unwrap_or(0);
    let power = digits.point - 1;
    if WRITTEN_OUT.contains(&power) || digits.digits.is_empty() {
        for place in (0..digits.point.max(1)).rev() {
            text.push(digits.at(place).into());
        }
        if length > digits.point {
            text.push('.');
            for place in 1..=length - digits.point {
                text.push(digits.at(-place).into());
            }
        }
        return text;
    }
    for (index, digit) in digits.digits.iter().enumerate() {
        if index == 1 {
            text.push('.');
        }
        text.push((b'0' + digit).into());
    }
    let sign = if power < 0 { '-' } else { '+' };
    text + &format!("E{sign}{:02}", power.abs())
}

/// `number` as `tokens` show it.
pub(super) fn formatted(tokens: &[Token], mut number: Digits) -> String {
    let is_digit = |token: &Token| matches!(token, Token::Digit(_));
    let power = tokens
        .iter()
        .position(|token| matches!(token, Token::Power(_)));
    let (tokens, power) = tokens.split_at(power.unwrap_or(tokens.len()));
    let point = tokens.iter().position(|token| *token == Token::Point);
    let (whole, after) = tokens.split_at(point.unwrap_or(tokens.len()));
    let after_count = after.iter().filter(|token| is_digit(token)).count();
    if !number.digits.is_empty() {
        for token in tokens.iter().chain(power) {
            number.point += if *token == Token::Percent { 2 } else { 0 };
        }
        // Commas behind the last digit are thousands.
        let last = tokens.iter().rposition(is_digit).unwrap_or(0);
        let thousands = tokens[last..]
            .iter()
            .filter(|token| **token == Token::Comma);
        number.point -= 3 * i32::try_from(thousands.count()).unwrap_or(0);
    }
    let mut shown = String::new();
    let mut raised = 0;
    if let Some(Token::Power(_)) = power.first() {
        let count = whole.iter().filter(|token| is_digit(token)).count();
        raised = raise(&mut number, count, after_count);
    } else {
        number.round(after_count);
    }
    put_whole(&mut shown, whole, &number);
    put_after(&mut shown, after, &number);
    if let Some((Token::Power(is_signed), rest)) = power.split_first() {
        shown.push('E');
        if raised < 0 {
            shown.push('-');
        } else if *is_signed {
            shown.push('+');
        }
        put_whole(&mut shown, rest, &Digits::of(f64::from(raised.abs())));
    }
    shown
}

/// Makes `number` one with so many digits before the point and after it, and gives the power of ten
/// that makes it what it was.
fn raise(number: &mut Digits, before: usize, after: usize) -> i32 {
    if number.digits.is_empty() {
        return 0;
    }
    let before = i32::try_from(before).unwrap_or(1).max(1);
    loop {
        // With more than one digit before the point, the power goes in steps of as many.
        let power = (number.point - 1).div_euclid(before) * before;
        let mut lower = number.clone();
        lower.point -= power;
        lower.round(after);
        // 9.99 may have become 10.
        if lower.point <= before {
            *number = lower;
            return power;
        }
        *number = lower;
        number.point += power;
    }
}

/// Writes the part before the point.
fn put_whole(shown: &mut String, tokens: &[Token], number: &Digits) {
    let is_digit = |token: &Token| matches!(token, Token::Digit(_));
    let first = tokens.iter().position(is_digit);
    let last = tokens.iter().rposition(is_digit);
    let is_grouped = first
        .zip(last)
        .is_some_and(|(first, last)| tokens[first..last].contains(&Token::Comma));
    let mut place =
        i32::try_from(tokens.iter().filter(|token| is_digit(token)).count()).unwrap_or(0);
    let put = |shown: &mut String, place: i32, digit: char| {
        shown.push(digit);
        if is_grouped && place > 0 && place % 3 == 0 {
            shown.push(',');
        }
    };
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Digit(how) => {
                // The first one takes all that are before it.
                if Some(index) == first {
                    for place in (place..number.point).rev() {
                        put(shown, place, number.at(place).into());
                    }
                }
                place -= 1;
                if place < number.point || *how == '0' {
                    put(shown, place, number.at(place).into());
                } else if *how == '?' {
                    shown.push(' ');
                }
            }
            Token::Text(text) => shown.push_str(text),
            Token::Percent => shown.push('%'),
            _ => {}
        }
    }
}

/// Writes the point and the part after it.
fn put_after(shown: &mut String, tokens: &[Token], number: &Digits) {
    let length = i32::try_from(number.digits.len()).unwrap_or(0);
    let mut place = 0;
    for token in tokens {
        match token {
            Token::Point => shown.push('.'),
            Token::Digit(how) => {
                place += 1;
                // Whether there is a digit here or behind.
                if place <= length - number.point || *how == '0' {
                    shown.push(number.at(-place).into());
                } else if *how == '?' {
                    shown.push(' ');
                }
            }
            Token::Text(text) => shown.push_str(text),
            Token::Percent => shown.push('%'),
            _ => {}
        }
    }
}
