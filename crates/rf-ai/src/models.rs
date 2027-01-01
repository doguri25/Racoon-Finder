//! The models and what they cost, in one table. Both change every few months: the table is looked over at
//! each release of the app, and [`PRICED`] is told with every price.

use serde::{Deserialize, Serialize};

use crate::Service;

/// What the person chooses between. The name of a model is never kept: an update of the app changes the
/// table, and the choice stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grade {
    #[default]
    Good,
    /// Fast and cheap.
    Cheap,
}

/// Cents for a million tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Price {
    pub input: u32,
    pub output: u32,
    /// For a request with more input tokens than the first number, the input and output prices of all of it.
    pub long: Option<(u64, u32, u32)>,
}

/// A model of one of the services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: &'static str,
    /// How much it thinks before it answers: the least that is good enough. Left out, a service takes more,
    /// and thinking is billed as the answer is.
    pub effort: &'static str,
    /// `None`: not known, and then no cost is told.
    pub price: Option<Price>,
}

/// The year and the month the prices were read.
pub const PRICED: (i16, i8) = (2027, 1);

const fn flat(input: u32, output: u32) -> Price {
    Price {
        input,
        output,
        long: None,
    }
}

const fn with_long(input: u32, output: u32, long: (u64, u32, u32)) -> Price {
    Price {
        input,
        output,
        long: Some(long),
    }
}

const fn row(id: &'static str, effort: &'static str, price: Option<Price>) -> Model {
    Model { id, effort, price }
}

/// The good model of each service, the cheap one, and the one that is offered when the good one is gone.
static CLAUDE: [Model; 3] = [
    row("claude-opus-5-6", "low", Some(flat(400, 2_000))),
    row(
        "claude-haiku-5-5",
        "low",
        Some(with_long(10, 50, (100_000, 50, 250))),
    ),
    row("claude-opus-5-5", "low", Some(flat(400, 2_000))),
];
static CHATGPT: [Model; 3] = [
    row(
        "gpt-6.2-sol",
        "low",
        Some(with_long(200, 1_000, (272_000, 400, 1_500))),
    ),
    row(
        "gpt-6-luna",
        "none",
        Some(with_long(10, 50, (272_000, 20, 75))),
    ),
    row(
        "gpt-6.1-terra",
        "low",
        Some(with_long(100, 500, (272_000, 200, 750))),
    ),
];
static GEMINI: [Model; 3] = [
    row("gemini-helium", "low", Some(flat(150, 750))),
    row("gemini-3.5-flash-lite", "minimal", Some(flat(30, 250))),
    row("gemini-3.8-flash", "low", None),
];

/// The model of `grade`, or with `spare` the one that the person is offered in its place. `None`: there is
/// none, as the good one is offered in the place of the cheap one.
pub fn model(service: Service, grade: Grade, spare: bool) -> Option<&'static Model> {
    let [good, cheap, in_place_of_good] = match service {
        Service::Claude => &CLAUDE,
        Service::ChatGpt => &CHATGPT,
        Service::Gemini => &GEMINI,
    };
    match (grade, spare) {
        (Grade::Good, false) => Some(good),
        (Grade::Cheap, false) => Some(cheap),
        (Grade::Good, true) => Some(in_place_of_good),
        (Grade::Cheap, true) => None,
    }
}

impl Model {
    /// Whether a service means this model by `name`: its id, or that with a date or a number behind it.
    pub(crate) fn is_named(&self, name: &str) -> bool {
        name.strip_prefix(self.id).is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix('-').is_some_and(|day| {
                    day.starts_with(|c: char| c.is_ascii_digit())
                        && day.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(service: Service, grade: Grade, spare: bool) -> (&'static str, &'static str) {
        let model = model(service, grade, spare).expect("a model");
        (model.id, model.effort)
    }

    #[test]
    fn every_grade_has_its_model() {
        use Grade::{Cheap, Good};
        use Service::{ChatGpt, Claude, Gemini};
        for (service, grade, id, effort) in [
            (Claude, Good, "claude-opus-5-6", "low"),
            (Claude, Cheap, "claude-haiku-5-5", "low"),
            (ChatGpt, Good, "gpt-6.2-sol", "low"),
            (ChatGpt, Cheap, "gpt-6-luna", "none"),
            (Gemini, Good, "gemini-helium", "low"),
            (Gemini, Cheap, "gemini-3.5-flash-lite", "minimal"),
        ] {
            assert_eq!(known(service, grade, false), (id, effort));
        }
        assert_eq!(known(Claude, Good, true).0, "claude-opus-5-5");
        assert_eq!(known(ChatGpt, Good, true).0, "gpt-6.1-terra");
        assert_eq!(known(Gemini, Good, true).0, "gemini-3.8-flash");
        // In the place of the cheap one the good one is offered, and not a third.
        for service in Service::ALL {
            assert_eq!(model(service, Cheap, true), None);
        }
    }

    #[test]
    fn every_price_is_that_of_the_day_it_was_read() {
        use Grade::{Cheap, Good};
        let price = |service, grade, spare| {
            let price = model(service, grade, spare)?.price?;
            Some((price.input, price.output, price.long))
        };
        assert_eq!(
            price(Service::Claude, Good, false),
            Some((400, 2_000, None))
        );
        assert_eq!(
            price(Service::Claude, Cheap, false),
            Some((10, 50, Some((100_000, 50, 250))))
        );
        assert_eq!(price(Service::Claude, Good, true), Some((400, 2_000, None)));
        assert_eq!(
            price(Service::ChatGpt, Good, false),
            Some((200, 1_000, Some((272_000, 400, 1_500))))
        );
        assert_eq!(
            price(Service::ChatGpt, Cheap, false),
            Some((10, 50, Some((272_000, 20, 75))))
        );
        assert_eq!(
            price(Service::ChatGpt, Good, true),
            Some((100, 500, Some((272_000, 200, 750))))
        );
        assert_eq!(price(Service::Gemini, Good, false), Some((150, 750, None)));
        assert_eq!(price(Service::Gemini, Cheap, false), Some((30, 250, None)));
        assert_eq!(price(Service::Gemini, Good, true), None);
        assert_eq!(PRICED, (2027, 1));
    }

    /// A service can name a model with the day it was made behind it.
    #[test]
    fn a_model_is_known_by_its_name_and_its_day() {
        let cheap = model(Service::Gemini, Grade::Cheap, false).expect("a model");
        for it in [
            "gemini-3.5-flash-lite",
            "gemini-3.5-flash-lite-001",
            "gemini-3.5-flash-lite-2026-11-02",
            "gemini-3.5-flash-lite-20261102",
        ] {
            assert!(cheap.is_named(it), "{it}");
        }
        for other in [
            "",
            "gemini-3.5-flash",
            "gemini-3.5-flash-lite-",
            "gemini-3.5-flash-lite-preview",
            "gemini-3.5-flash-lite-preview-01",
            "gemini-3.5-flash-lite2",
            "x-gemini-3.5-flash-lite",
        ] {
            assert!(!cheap.is_named(other), "{other}");
        }
    }

    #[test]
    fn a_grade_is_kept_by_its_name() {
        assert_eq!(
            serde_json::to_string(&Grade::Cheap).expect("json"),
            "\"cheap\""
        );
        assert_eq!(
            serde_json::from_str::<Grade>("\"good\"").expect("a grade"),
            Grade::default()
        );
    }
}
