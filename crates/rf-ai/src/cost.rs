//! What a request costs: what was used by the table of prices, and before it goes, a guess at it.

use std::iter::Sum;

use crate::{Model, Price};

/// The millionths of a dollar in a cent.
const CENT: u64 = 10_000;

/// The tokens of a request and of its answer, as the service bills them: those of its thinking are in the
/// answer's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Used {
    pub input: u64,
    pub output: u64,
}

/// What one request costs, or several together, in millionths of a dollar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cost(u64);

/// A cost as a person is told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// Less than a cent.
    Less,
    /// Whole cents, of which the last can have begun only.
    Cents(u64),
}

impl Cost {
    /// What one request costs that `used` so much. `None`: the price of the model is not known.
    pub fn of(used: Used, model: &Model) -> Option<Cost> {
        let Price {
            input,
            output,
            long,
        } = model.price?;
        // Above its bound the higher price is that of the whole request.
        let (input, output) = match long {
            Some((above, input, output)) if used.input > above => (input, output),
            _ => (input, output),
        };
        // In hundredths of a millionth, which is a token at a cent for a million of them.
        let cost = u128::from(used.input) * u128::from(input)
            + u128::from(used.output) * u128::from(output);
        Some(Cost(u64::try_from(cost.div_ceil(100)).unwrap_or(u64::MAX)))
    }

    /// Never told too low: a cent that has begun is a cent.
    pub fn dollars(self) -> Shown {
        if self.0 < CENT {
            Shown::Less
        } else {
            Shown::Cents(self.0.div_ceil(CENT))
        }
    }
}

/// Of an errand with several requests: the price goes by the length of each, so their costs are added and
/// not their tokens.
impl Sum for Cost {
    fn sum<I: Iterator<Item = Cost>>(costs: I) -> Cost {
        Cost(costs.fold(0, |sum, cost| sum.saturating_add(cost.0)))
    }
}

/// A guess at the tokens of `text`, as nobody tells how they are counted but the services themselves, who
/// would have to be sent the text first: three letters of ASCII are one, a letter of the rare planes, where
/// the emoji are, is three, and every other letter, digit, sign, blank and line break is one.
///
/// At most there can be as many as the bytes of the text, as no token is smaller than a byte.
pub fn tokens(text: &str) -> u64 {
    let (mut letters, mut others) = (0_u64, 0_u64);
    for letter in text.chars() {
        match letter {
            'a'..='z' | 'A'..='Z' => letters += 1,
            '\u{10000}'.. => others += 3,
            _ => others += 1,
        }
    }
    letters.div_ceil(3) + others
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Grade, Service, model};

    fn good(service: Service) -> &'static Model {
        model(service, Grade::Good, false).expect("a model")
    }

    fn of(service: Service, grade: Grade, input: u64, output: u64) -> Cost {
        let model = model(service, grade, false).expect("a model");
        Cost::of(Used { input, output }, model).expect("a price")
    }

    #[test]
    fn a_million_tokens_cost_what_the_table_says() {
        let million = 1_000_000;
        assert_eq!(
            of(Service::Claude, Grade::Good, million, million),
            Cost(24_000_000)
        );
        // Every token is counted, and a part of a millionth is a whole one.
        assert_eq!(of(Service::Claude, Grade::Cheap, 1, 0), Cost(1));
        assert_eq!(of(Service::Claude, Grade::Cheap, 15, 1), Cost(2));
        assert_eq!(of(Service::Gemini, Grade::Good, 2, 3), Cost(26));
        assert_eq!(of(Service::Claude, Grade::Good, 0, 0), Cost(0));
    }

    /// The higher price is that of the whole request, not only of what is above.
    #[test]
    fn a_long_prompt_costs_more() {
        assert_eq!(
            of(Service::Claude, Grade::Cheap, 100_000, 1_000),
            Cost(10_500)
        );
        assert_eq!(
            of(Service::Claude, Grade::Cheap, 100_001, 1_000),
            Cost(52_501)
        );
        assert_eq!(
            of(Service::ChatGpt, Grade::Good, 272_000, 1_000),
            Cost(554_000)
        );
        assert_eq!(
            of(Service::ChatGpt, Grade::Good, 272_001, 1_000),
            Cost(1_103_004)
        );
        // Claude's good one has one price.
        assert_eq!(
            of(Service::Claude, Grade::Good, 900_000, 0),
            Cost(3_600_000)
        );
    }

    #[test]
    fn a_cent_is_told_as_a_cent() {
        assert_eq!(Cost(0).dollars(), Shown::Less);
        assert_eq!(Cost(9_999).dollars(), Shown::Less);
        assert_eq!(Cost(10_000).dollars(), Shown::Cents(1));
        // Never less than it is.
        assert_eq!(Cost(10_001).dollars(), Shown::Cents(2));
        assert_eq!(Cost(1_120_000).dollars(), Shown::Cents(112));
        assert_eq!(
            Cost(u64::MAX).dollars(),
            Shown::Cents(1_844_674_407_370_956)
        );
    }

    #[test]
    fn an_unknown_price_is_none() {
        let spare = model(Service::Gemini, Grade::Good, true).expect("a spare");
        assert_eq!(spare.price, None);
        let used = Used {
            input: 1,
            output: 1,
        };
        assert_eq!(Cost::of(used, spare), None);
        assert!(Cost::of(used, good(Service::Gemini)).is_some());
    }

    #[test]
    fn numbers_of_a_stranger_do_not_wrap_around() {
        assert_eq!(
            of(Service::Claude, Grade::Good, u64::MAX, u64::MAX),
            Cost(u64::MAX)
        );
    }

    /// Each request has a price of its own: two of half the length can be cheaper than one.
    #[test]
    fn the_cost_of_an_errand_is_that_of_its_requests() {
        let half = of(Service::Claude, Grade::Cheap, 60_000, 0);
        assert_eq!([half, half].into_iter().sum::<Cost>(), Cost(12_000));
        assert!(of(Service::Claude, Grade::Cheap, 120_000, 0) > Cost(12_000));
        assert_eq!([Cost(u64::MAX), half].into_iter().sum::<Cost>().0, u64::MAX);
    }

    #[test]
    fn the_most_is_never_below_the_bytes() {
        for text in [
            "0123456789",
            "漢字仮名交じり文",
            "가정통신문",
            "😀👩\u{200d}🚀🇰🇷",
            "a",
            "ab",
            "The quick brown fox",
            "{\"names\":[{\"id\":1}]}\n\n\n",
            "𠮷野家",
            "",
        ] {
            assert!(tokens(text) <= text.len() as u64, "{text}");
            assert_eq!(tokens(text) == 0, text.is_empty(), "{text}");
        }
    }

    #[test]
    fn letters_are_counted_by_their_kind() {
        assert_eq!(tokens("abc"), 1);
        assert_eq!(tokens("abcd"), 2);
        assert_eq!(tokens("가정통신문"), 5);
        assert_eq!(tokens("\n\n"), 2);
        assert_eq!(tokens("😀"), 3);
        assert_eq!(tokens("ab가cd1"), 4);
    }

    /// Of numbers, a service makes a token of one to three digits, and one of each comma.
    #[test]
    fn a_table_of_numbers_is_not_told_too_low() {
        let row = "1,20260102,김하늘,97.5,88.25,1000\n";
        let table = row.repeat(100);
        let digits_and_signs = row.chars().filter(|c| !c.is_alphabetic()).count() as u64;
        assert!(tokens(&table) >= 100 * digits_and_signs);
    }
}
