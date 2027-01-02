//! The words about the services of AI (AI-01 to AI-09): what the settings window says by its state, what is
//! said before something is sent, and why there is no answer. What that window always says is the screen's
//! own (`ui.ftl`).

use rf_ai::{
    Cost, Grade, Kind, Model, Outgoing, PRICED, Page, Service, Shown, Trouble, Used, model,
};
use rf_core::Os;

use crate::i18n::{count, t, t_static};

/// The letters that the price of a grade is told for. One of Hangul is a token, as far as anybody can tell.
const PRICED_LETTERS: u64 = 10_000;

/// What it costs to begin with `service`, beside its name.
pub fn ai_pick(service: Service) -> &'static str {
    t_static(match service {
        Service::Claude => "ai-pick-claude",
        Service::ChatGpt => "ai-pick-chatgpt",
        Service::Gemini => "ai-pick-gemini",
    })
}

/// The second of the three steps to a key of `service`.
pub fn ai_step_pay(service: Service) -> &'static str {
    match service {
        Service::Claude | Service::ChatGpt => t_static("ai-step-pay"),
        Service::Gemini => t_static("ai-step-pay-gemini"),
    }
}

/// What to mind while the key is made, where there is something.
pub fn ai_step_key(service: Service) -> Option<&'static str> {
    (service == Service::Claude).then(|| t_static("ai-step-key-claude"))
}

pub fn ai_key_none() -> &'static str {
    t_static("ai-key-none")
}

pub fn ai_key_saved() -> &'static str {
    t_static("ai-key-saved")
}

/// The key is gone when the app ends.
pub fn ai_key_this_run() -> &'static str {
    t_static("ai-key-this-run")
}

/// Where a key is stored on `os`, and who can use it there.
pub fn ai_key_place(os: Os) -> String {
    let shared = t_static("ai-key-shared");
    let place = match os {
        Os::Windows => t_static("ai-key-place-windows"),
        Os::MacOs => t_static("ai-key-place-macos"),
        Os::Other => return shared.to_owned(),
    };
    format!("{place}\n{shared}")
}

/// AI is off, and the key is still there.
pub fn ai_key_kept_off() -> &'static str {
    t_static("ai-key-kept-off")
}

/// The system will ask about the key.
pub fn ai_key_asks() -> &'static str {
    t_static("ai-key-asks")
}

/// The button that lets it ask.
pub fn ai_key_go_on() -> &'static str {
    t_static("ai-key-go-on")
}

pub fn ai_key_works() -> &'static str {
    t_static("ai-key-works")
}

pub fn ai_key_no_credit() -> &'static str {
    t_static("ai-key-no-credit")
}

/// The model of `grade` is not there for the key.
pub fn ai_key_lacks(grade: Grade) -> String {
    t("ai-key-lacks", &[("grade", ai_grade(grade).into())])
}

/// The key begins like those of `service`, which is another one than it was given for.
pub fn ai_key_other(service: Service) -> String {
    t("ai-key-other", &[("service", service.name().into())])
}

pub fn ai_key_admin() -> &'static str {
    t_static("ai-key-admin")
}

pub fn ai_key_odd() -> &'static str {
    t_static("ai-key-odd")
}

pub fn ai_key_not_stored() -> &'static str {
    t_static("ai-key-not-stored")
}

pub fn ai_key_not_forgotten() -> &'static str {
    t_static("ai-key-not-forgotten")
}

/// Whether the key is paid for could not be noted beside it.
pub fn ai_paid_not_noted() -> &'static str {
    t_static("ai-paid-not-noted")
}

/// What `service` does with what it gets. `is_paid` counts for Gemini alone.
pub fn ai_keeps(service: Service, is_paid: bool) -> &'static str {
    match service {
        Service::Claude => t_static("ai-keeps-claude"),
        Service::ChatGpt => t_static("ai-keeps-openai"),
        Service::Gemini if is_paid => t_static("ai-keeps-gemini-paid"),
        Service::Gemini => t_static("ai-keeps-gemini-free"),
    }
}

pub fn ai_grade(grade: Grade) -> &'static str {
    match grade {
        Grade::Good => t_static("ai-grade-good"),
        Grade::Cheap => t_static("ai-grade-cheap"),
    }
}

/// What it costs `service` to read a few pages with the model of `grade`.
pub fn ai_grade_price(service: Service, grade: Grade) -> String {
    let used = Used {
        input: PRICED_LETTERS,
        output: 0,
    };
    let cost = model(service, grade, false).and_then(|model| Cost::of(used, model));
    match cost {
        Some(cost) => t("ai-grade-price", &[("cost", ai_cost(cost).into())]),
        None => ai_cost_unknown().to_owned(),
    }
}

/// What always uses the cheap model, and how old the prices are.
pub fn ai_grade_note() -> String {
    let (year, month) = PRICED;
    // As text: it is no count, and gets no mark between its digits.
    let year = year.to_string().into();
    let month = t("ai-month", &[("year", year), ("month", month.into())]);
    t("ai-grade-note", &[("month", month.into())])
}

/// A folder of those never sent is not there.
pub fn ai_never_missing() -> &'static str {
    t_static("ai-never-missing")
}

/// The list of the folders never sent cannot be read.
pub fn ai_never_broken() -> &'static str {
    t_static("ai-never-broken")
}

/// A guess at what something costs: `about $0.12`.
pub fn ai_cost(cost: Cost) -> String {
    match cost.dollars() {
        Shown::Less => t_static("ai-cost-less").to_owned(),
        Shown::Cents(cents) => t("ai-cost-about", &[("dollars", dollars(cents).into())]),
    }
}

/// What something costs at most: `$0.12`.
pub fn ai_most(cost: Cost) -> String {
    let cents = match cost.dollars() {
        Shown::Less => 1,
        Shown::Cents(cents) => cents,
    };
    format!("${}", dollars(cents))
}

fn dollars(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

pub fn ai_cost_unknown() -> &'static str {
    t_static("ai-send-cost-unknown")
}

/// How many letters of a file go out.
pub fn ai_letters(letters: usize) -> String {
    t("ai-send-letters", &[("letters", count(letters))])
}

/// What is said above all that goes out: to whom, what it is, and what it costs. A line for each.
pub fn ai_send_head(out: &Outgoing) -> Vec<String> {
    let service = out.to().service;
    let files = || out.blocks().iter().filter(|block| block.name.is_some());
    let mut lines = vec![t("ai-send-to", &[("service", service.name().into())])];
    match out.kind() {
        // The window of each says it in its own words.
        Kind::Sentence => {}
        Kind::Names => lines.push(t("ai-send-names", &[("count", count(files().count()))])),
        Kind::Contents => {
            let letters = files().map(|file| file.letters).sum();
            lines.push(t(
                "ai-send-contents",
                &[
                    ("count", count(files().count())),
                    ("letters", count(letters)),
                ],
            ));
        }
    }
    lines.push(match (out.about(), out.most()) {
        (Some(about), Some(most)) => t(
            "ai-send-cost",
            &[
                ("cost", ai_cost(about).into()),
                ("most", ai_most(most).into()),
            ],
        ),
        _ => ai_cost_unknown().to_owned(),
    });
    lines
}

/// The button of a window that opens the settings of AI.
pub fn ai_settings_open() -> &'static str {
    t_static("ai-settings-open")
}

/// The settings cannot open: the main window asks something.
pub fn ai_settings_busy() -> &'static str {
    t_static("ai-settings-busy")
}

/// The button that opens `page`.
pub fn ai_page(page: Page) -> &'static str {
    match page {
        Page::Billing => t_static("ai-credit-page"),
        Page::Limits => t_static("ai-limit-page"),
        Page::Join | Page::Keys => t_static("ai-open-page"),
    }
}

/// A page of a service did not open in the browser.
pub fn ai_page_failed(reason: &str) -> String {
    t("ai-page-failed", &[("reason", reason.into())])
}

/// The good model is offered, as the cheap one is not there. `cost`: of the same with it, when it is known.
pub fn ai_no_cheap(cost: Option<Cost>) -> String {
    t("ai-no-cheap", &[("cost", cost_or_not(cost).into())])
}

/// `model` is offered, as the good one is not there.
pub fn ai_no_good(model: &Model, cost: Option<Cost>) -> String {
    let args = [
        ("model", model.id.into()),
        ("cost", cost_or_not(cost).into()),
    ];
    t("ai-no-good", &args)
}

fn cost_or_not(cost: Option<Cost>) -> String {
    cost.map_or_else(|| ai_cost_unknown().to_owned(), ai_cost)
}

/// The button that takes the model that is offered.
pub fn ai_use_it() -> &'static str {
    t_static("ai-use-it")
}

/// The service or its key is another one than what was shown was for.
pub fn ai_changed() -> &'static str {
    t_static("ai-changed")
}

pub fn ai_no_key() -> &'static str {
    t_static("ai-trouble-no-key")
}

pub fn ai_key_kept() -> &'static str {
    t_static("ai-trouble-key-kept")
}

/// Why `service` gave no answer. `again`: the time of the day from which its day begins anew. Nothing for
/// what the person stopped.
pub fn ai_trouble(trouble: Trouble, service: Service, again: &str) -> String {
    let says = |key: &str| t(key, &[("service", service.name().into())]);
    let text = match trouble {
        Trouble::Stopped => return String::new(),
        Trouble::Offline => return says("ai-trouble-offline"),
        Trouble::NoPermission => return says("ai-trouble-no-permission"),
        Trouble::Busy { .. } => return says("ai-trouble-busy"),
        Trouble::Refused => return says("ai-trouble-refused"),
        Trouble::DayQuota => return t("ai-trouble-day-quota", &[("time", again.into())]),
        Trouble::NoCurl => t_static("ai-trouble-no-curl"),
        Trouble::Blocked => t_static("ai-trouble-blocked"),
        Trouble::Slow => t_static("ai-trouble-slow"),
        Trouble::BadKey => t_static("ai-trouble-bad-key"),
        Trouble::KeyScope => t_static("ai-trouble-key-scope"),
        Trouble::Retention => t_static("ai-trouble-retention"),
        Trouble::NoCredit => t_static("ai-trouble-no-credit"),
        Trouble::NoBilling => t_static("ai-trouble-no-billing"),
        Trouble::SpendLimit => t_static("ai-trouble-spend-limit"),
        Trouble::TooFast { .. } => t_static("ai-trouble-too-fast"),
        Trouble::NoModel => t_static("ai-trouble-no-model"),
        Trouble::TooLong | Trouble::TooLarge => t_static("ai-trouble-too-long"),
        Trouble::Personal => t_static("ai-trouble-personal"),
        Trouble::CutOff => t_static("ai-trouble-cut-off"),
        Trouble::Unusable | Trouble::Empty => t_static("ai-trouble-unusable"),
        // One that this version has no words for is no answer that the app understands either.
        _ => return says("ai-trouble-broken"),
    };
    text.to_owned()
}
