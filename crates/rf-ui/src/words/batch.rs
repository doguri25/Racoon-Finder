//! The words of the window that gives many items new names (REN): the kinds of rules and their fields,
//! the variables, and why an item cannot have its new name.

use rf_jobs::IssueKind;
use rf_rename::{Act, Outcome, Place, Problem, Variable};

use super::issue_kind;
use crate::batch::{Batch, Counts, Draft, Field, MAX_PRESETS, RowPlan, RuleKind, Trouble};
use crate::i18n::{count, t, t_static};

/// How many items the window is about, beside its title.
pub fn batch_items(items: usize) -> String {
    t("batch-items", &[("count", count(items))])
}

pub fn rule_kind(kind: RuleKind) -> &'static str {
    t_static(match kind {
        RuleKind::Name => "batch-kind-name",
        RuleKind::Replace => "batch-kind-replace",
        RuleKind::Number => "batch-kind-number",
        RuleKind::Insert => "batch-kind-insert",
        RuleKind::Remove => "batch-kind-remove",
        RuleKind::Case => "batch-kind-case",
        RuleKind::Extension => "batch-kind-extension",
        RuleKind::Tidy => "batch-kind-tidy",
        RuleKind::Compose => "batch-kind-compose",
    })
}

/// What a rule does, in short, beside its kind; empty for one whose kind says it all.
pub fn rule_summary(act: &Act) -> String {
    let quoted = |text: &str| t("batch-says-text", &[("text", text.into())]);
    let nothing = || t_static("batch-says-nothing").to_owned();
    match act {
        Act::Name { text } | Act::Insert { text, .. } if text.is_empty() => nothing(),
        Act::Replace { find, .. } if find.is_empty() => nothing(),
        Act::Remove { count: 0, .. } => nothing(),
        Act::Name { text } | Act::Insert { text, .. } => quoted(text),
        Act::Replace { find, with, .. } if with.is_empty() => {
            t("batch-says-delete", &[("find", find.into())])
        }
        Act::Replace { find, with, .. } => t(
            "batch-says-replace",
            &[("find", find.into()), ("with", with.into())],
        ),
        Act::Number {
            start,
            step,
            digits,
            between,
            place,
            ..
        } => {
            let digits = usize::from(*digits);
            let written = |number: u64| match place {
                Place::Front => format!("{number:0digits$}{between}"),
                Place::Back => format!("{between}{number:0digits$}"),
                Place::At(_) => format!("{number:0digits$}"),
            };
            let (first, second) = (u64::from(*start), u64::from(*start) + u64::from(*step));
            t(
                "batch-says-number",
                &[
                    ("first", written(first).into()),
                    ("second", written(second).into()),
                ],
            )
        }
        Act::Remove {
            from,
            count: letters,
            back,
        } => t(
            "batch-says-remove",
            &[
                ("end", if *back { "back" } else { "front" }.into()),
                ("from", from.to_string().into()),
                ("count", letters.to_string().into()),
            ],
        ),
        Act::Case { to, .. } => {
            let at = match to {
                rf_rename::Letters::Lower => 0,
                rf_rename::Letters::Upper => 1,
                rf_rename::Letters::Title => 2,
                rf_rename::Letters::Sentence => 3,
            };
            rule_choice(Field::Letters, at).to_owned()
        }
        Act::Extension { to } if to.trim().trim_start_matches('.').is_empty() => {
            t_static("batch-says-no-extension").to_owned()
        }
        Act::Extension { to } => quoted(to.trim().trim_start_matches('.')),
        Act::Tidy { .. } | Act::Compose => String::new(),
    }
}

/// The name of `field` of a rule of the kind `kind`.
pub fn rule_field(field: Field, kind: RuleKind) -> &'static str {
    t_static(match field {
        Field::Text if kind == RuleKind::Insert => "batch-field-inserted",
        Field::Text => "batch-field-text",
        Field::Find => "batch-field-find",
        Field::With => "batch-field-with",
        Field::Variables => "batch-variable",
        Field::Part => "batch-field-part",
        Field::Start => "batch-field-start",
        Field::Step => "batch-field-step",
        Field::Digits => "batch-field-digits",
        Field::Between => "batch-field-between",
        Field::Place => "batch-field-place",
        Field::At => "batch-field-at",
        Field::Back => "batch-field-back",
        Field::From => "batch-field-from",
        Field::Count => "batch-field-count",
        Field::Letters => "batch-field-letters",
        Field::Extension => "batch-field-extension",
        Field::Regex => "batch-box-regex",
        Field::MatchCase => "batch-box-match-case",
        Field::FirstOnly => "batch-box-first-only",
        Field::PerFolder => "batch-box-per-folder",
        Field::Spaces => "batch-box-spaces",
        Field::Signs => "batch-box-signs",
    })
}

/// What an empty text field shows.
pub fn rule_hint(field: Field) -> &'static str {
    match field {
        Field::Text => t_static("batch-hint-text"),
        Field::With => t_static("batch-hint-with"),
        Field::Extension => t_static("batch-hint-extension"),
        _ => "",
    }
}

/// Choice `at` of `field`, as [`Draft::choose`] counts them.
pub fn rule_choice(field: Field, at: usize) -> &'static str {
    match (field, at) {
        (Field::Part, 0) => t_static("batch-part-stem"),
        (Field::Part, 1) => t_static("batch-part-extension"),
        (Field::Part, _) => t_static("batch-part-whole"),
        (Field::Place, 0) => t_static("batch-place-front"),
        (Field::Place, 1) => t_static("batch-place-back"),
        (Field::Place, _) => t_static("batch-place-at"),
        (Field::Back, 0) => t_static("batch-end-front"),
        (Field::Back, _) => t_static("batch-end-back"),
        (Field::Letters, 0) => t_static("batch-letters-lower"),
        (Field::Letters, 1) => t_static("batch-letters-upper"),
        (Field::Letters, 2) => t_static("batch-letters-title"),
        (Field::Letters, _) => t_static("batch-letters-sentence"),
        _ => "",
    }
}

/// What `variable` stands for.
pub fn variable(variable: Variable) -> &'static str {
    t_static(match variable {
        Variable::Name => "batch-variable-name",
        Variable::Extension => "batch-variable-ext",
        Variable::Parent => "batch-variable-parent",
        Variable::Number => "batch-variable-n",
        Variable::Modified => "batch-variable-modified",
        Variable::Created => "batch-variable-created",
        Variable::Taken => "batch-variable-taken",
        Variable::Camera => "batch-variable-camera",
        Variable::Width => "batch-variable-width",
        Variable::Height => "batch-variable-height",
        Variable::Title => "batch-variable-title",
        Variable::Artist => "batch-variable-artist",
        Variable::Album => "batch-variable-album",
        Variable::Track => "batch-variable-track",
    })
}

fn rule_problem(problem: &Problem) -> String {
    let braced = |name: &str| format!("{{{name}}}");
    match problem {
        Problem::BadPattern => t_static("batch-wrong-pattern").to_owned(),
        Problem::TooComplex => t_static("batch-wrong-complex").to_owned(),
        Problem::TooLong => t_static("batch-wrong-long").to_owned(),
        Problem::NoGroup(group) => t(
            "batch-wrong-group",
            &[("group", format!("${group}").into())],
        ),
        Problem::OpenBrace => t_static("batch-wrong-brace").to_owned(),
        Problem::UnknownVariable(name) => {
            t("batch-wrong-variable", &[("name", braced(name).into())])
        }
        Problem::BadFormat(name) => t("batch-wrong-format", &[("name", braced(name).into())]),
    }
}

/// Why no rule is followed, if that is so: the first rule that is wrong, while the rules make the names,
/// or that nobody worked the names out.
pub fn batch_problem(batch: &Batch) -> Option<String> {
    let of_rules = batch.given().is_none().then(|| rules_problem(batch));
    let failed = || t_static("batch-sum-failed").to_owned();
    of_rules.flatten().or_else(|| batch.failed.then(failed))
}

/// The first rule of `batch` that is wrong. With one rule alone it is clear which.
fn rules_problem(batch: &Batch) -> Option<String> {
    let of_rule = |at: usize, why: String| {
        if batch.drafts.len() < 2 {
            return why;
        }
        t(
            "batch-wrong",
            &[("number", count(at + 1)), ("why", why.into())],
        )
    };
    if batch.drafts.is_empty() {
        return Some(t_static("batch-sum-no-rules").to_owned());
    }
    if let Some((at, field, least, most)) = batch.odd() {
        let kind = batch.drafts.get(at).map_or(RuleKind::Name, Draft::kind);
        let why = t(
            "batch-wrong-number",
            &[
                ("field", rule_field(field, kind).into()),
                ("least", least.to_string().into()),
                ("most", most.to_string().into()),
            ],
        );
        return Some(of_rule(at, why));
    }
    let (at, problem) = batch.problems.first()?;
    Some(of_rule(*at, rule_problem(problem)))
}

/// Why the rules rest while the names came whole, and how one of them is changed: with `key`, as the
/// system writes it.
pub fn batch_given(key: &str) -> String {
    t("batch-given", &[("key", key.into())])
}

/// What becomes of the items, below the table.
pub fn batch_summary(counts: &Counts) -> String {
    if counts.reading > 0 {
        return t("batch-sum-reading", &[("count", count(counts.reading))]);
    }
    if counts.troubles > 0 {
        return t("batch-sum-troubles", &[("count", count(counts.troubles))]);
    }
    if counts.looking && counts.changes > 0 {
        return t_static("batch-sum-looking").to_owned();
    }
    let mut said = if counts.changes > 0 {
        t("batch-sum-changes", &[("count", count(counts.changes))])
    } else {
        t_static("batch-sum-nothing").to_owned()
    };
    if counts.lacks > 0 {
        said.push_str(", ");
        said.push_str(&t("batch-sum-lacks", &[("count", count(counts.lacks))]));
    }
    said
}

/// What the end of the row of an item says: why it cannot have its new name, or why it gets none.
pub fn batch_row_note(row: &RowPlan) -> String {
    let said = match (&row.trouble, &row.outcome) {
        (Some(Trouble::Empty), _) => t_static("batch-row-empty"),
        (Some(Trouble::Dots), _) => t_static("batch-row-dots"),
        (Some(Trouble::Twice), _) => t_static("batch-row-twice"),
        (Some(Trouble::Taken), _) => t_static("batch-row-taken"),
        (Some(Trouble::Bad(IssueKind::NameTooLong { .. })), _) | (None, Outcome::TooLong) => {
            t_static("batch-row-long")
        }
        (Some(Trouble::Bad(issue)), _) => return issue_kind(issue),
        (None, Outcome::Lacks(lacks)) => {
            return t("batch-row-lacks", &[("name", variable(*lacks).into())]);
        }
        (None, Outcome::NotText) => t_static("batch-row-not-text"),
        (None, Outcome::Reading) => t_static("batch-row-reading"),
        (None, Outcome::Same | Outcome::New(_) | Outcome::Bare(_)) => "",
    };
    said.to_owned()
}

/// 지난번에 쓴 규칙 in the list of presets.
pub fn rules_used_last() -> &'static str {
    t_static("batch-preset-last")
}

/// 지금 규칙을 프리셋으로 저장… there.
pub fn keep_rules() -> &'static str {
    t_static("batch-preset-keep")
}

/// 프리셋 지우기 there: the way to the presets that can be forgotten.
pub fn forget_preset() -> &'static str {
    t_static("batch-preset-forget")
}

/// The title of the window for the name of a preset.
pub fn preset_title() -> &'static str {
    t_static("batch-preset-title")
}

/// Another preset has the name.
pub fn preset_name_taken() -> &'static str {
    t_static("batch-preset-taken")
}

/// There are as many presets as the app keeps.
pub fn presets_full() -> String {
    t("batch-preset-full", &[("most", count(MAX_PRESETS))])
}
