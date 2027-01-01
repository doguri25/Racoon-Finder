//! An errand from what the person agreed to send to what they get for it.

use rf_core::Secret;
use rf_rename::Rule;
use rf_vfs::CancelToken;

use crate::client::{REPEATS, Whom};
use crate::names::{Asked, Name};
use crate::outgoing::Back;
use crate::service::Prompt;
use crate::{
    Agreed, Answer, Client, Cost, Outgoing, Trouble, Used, Veil, clean_text, find, limits, names,
    rules,
};

/// What came back, looked at.
#[derive(Clone, PartialEq, Eq)]
pub enum Found {
    Find(find::Conditions),
    /// Empty: it cannot be done with rules.
    Rules(Vec<Rule>),
    /// One for each file, in their order.
    Names(Vec<Name>),
    /// An answer in words, without the letters that nobody sees.
    Text(Answer),
}

/// How far it is.
#[derive(Clone, PartialEq, Eq)]
pub enum Step {
    /// All of the answer so far. It is taken away again when the service then declines.
    Text(String),
    /// `done` files were asked about, and this was proposed for them. It stays when the rest does not come.
    Names { done: usize, so_far: Vec<Name> },
}

tells_nothing!(Found, Step);

/// What an errand has used, in all of its requests together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    /// As far as the service said it.
    pub used: Used,
    /// `None`: the price is not known, or not all that was used.
    pub cost: Option<Cost>,
}

impl Client {
    /// Sends what was agreed to, waits for the answer and looks at it. `veil` is the one it was prepared with.
    ///
    /// Names come in several requests, and the last [`Step::Names`] has what there is when one of them fails.
    pub fn run(
        &self,
        agreed: Agreed,
        key: &Secret,
        veil: &dyn Veil,
        tell: &mut dyn FnMut(Step),
        cancel: &CancelToken,
    ) -> Result<(Found, Spent), Trouble> {
        let out = agreed.into_draft();
        let to = out.to();
        let mut going = Going {
            client: self,
            whom: Whom {
                service: to.service,
                model: to.model().ok_or(Trouble::NoModel)?,
                key,
            },
            veil,
            cancel,
            tries: REPEATS,
            used: Used::default(),
            costs: Some(Vec::new()),
        };
        let found = match out.back() {
            Back::Find { is_windows } => {
                find::read(&going.whole(&out)?, *is_windows, veil).map(Found::Find)
            }
            Back::Rules => rules::read(&going.whole(&out)?, veil).map(Found::Rules),
            Back::Names(asked) => going.names(&out, asked, tell).map(Found::Names),
            Back::Text => going.words(&out, tell).map(Found::Text),
        }?;
        Ok((found, going.spent()))
    }
}

/// An errand on its way.
struct Going<'a> {
    client: &'a Client,
    whom: Whom<'a>,
    veil: &'a dyn Veil,
    cancel: &'a CancelToken,
    /// How often something may still go again by itself.
    tries: u8,
    used: Used,
    /// That of each request. `None`: one of them is not known.
    costs: Option<Vec<Cost>>,
}

impl Going<'_> {
    /// Asks one request. What it used is counted before anybody looks at the answer.
    fn ask(&mut self, prompt: &Prompt<'_>, tell: &mut dyn FnMut(&str)) -> Result<Answer, Trouble> {
        // Between two requests nobody else looks.
        if self.cancel.is_cancelled() {
            return Err(Trouble::Stopped);
        }
        let Going {
            client,
            whom,
            cancel,
            tries,
            ..
        } = self;
        let answer = client.ask(whom, prompt, tries, tell, cancel);
        let used = answer.as_ref().ok().and_then(|answer| answer.used);
        let cost = used.and_then(|used| Cost::of(used, self.whom.model));
        match (&mut self.costs, cost) {
            (Some(costs), Some(cost)) => costs.push(cost),
            _ => self.costs = None,
        }
        let Used { input, output } = used.unwrap_or_default();
        self.used.input = self.used.input.saturating_add(input);
        self.used.output = self.used.output.saturating_add(output);
        answer
    }

    /// The text of an answer in a form, all of it: half of one has no form.
    fn form(&mut self, prompt: &Prompt<'_>) -> Result<String, Trouble> {
        let answer = self.ask(prompt, &mut |_| {})?;
        if answer.is_cut {
            return Err(Trouble::CutOff);
        }
        Ok(answer.text)
    }

    /// The same for an errand of one request.
    fn whole(&mut self, out: &Outgoing) -> Result<String, Trouble> {
        let prompt = out.prompts().next().ok_or(Trouble::BadRequest)?;
        self.form(&prompt)
    }

    fn names(
        &mut self,
        out: &Outgoing,
        asked: &[Asked],
        tell: &mut dyn FnMut(Step),
    ) -> Result<Vec<Name>, Trouble> {
        let mut names = Vec::with_capacity(asked.len());
        let (mut is_any, mut first) = (false, None);
        for (prompt, asked) in out.prompts().zip(asked.chunks(limits::NAMES_AT_ONCE)) {
            let answer = self.form(&prompt);
            match answer.and_then(|answer| names::read(&answer, asked, self.veil)) {
                Ok(found) => {
                    is_any = true;
                    names.extend(found);
                }
                Err(trouble) if is_of_one_answer(trouble) => {
                    first = first.or(Some(trouble));
                    names.extend(asked.iter().map(Asked::without_name));
                }
                Err(trouble) => return Err(trouble),
            }
            tell(Step::Names {
                done: names.len(),
                so_far: names.clone(),
            });
        }
        match first {
            Some(trouble) if !is_any => Err(trouble),
            _ => Ok(names),
        }
    }

    fn words(&mut self, out: &Outgoing, tell: &mut dyn FnMut(Step)) -> Result<Answer, Trouble> {
        let prompt = out.prompts().next().ok_or(Trouble::BadRequest)?;
        let veil = self.veil;
        let mut coming = Coming::default();
        let answer = self.ask(&prompt, &mut |text| {
            tell(Step::Text(coming.so_far(text, veil)));
        })?;
        Ok(Answer {
            text: veil.lift(&clean_text(&answer.text), true).text,
            ..answer
        })
    }

    fn spent(self) -> Spent {
        Spent {
            used: self.used,
            cost: self.costs.map(|costs| costs.into_iter().sum()),
        }
    }
}

/// Whether `trouble` is with one answer, so that another request can still have a good one. The rest is with
/// the key, the money, the way or the kind of text, and the next request would only end the same.
fn is_of_one_answer(trouble: Trouble) -> bool {
    matches!(
        trouble,
        Trouble::Refused | Trouble::CutOff | Trouble::Unusable | Trouble::Empty
    )
}

/// An answer in words while it comes. Its whole lines are made ready once and then kept, as it comes in
/// thousands of bits, and the names can only be looked for in lines.
#[derive(Default)]
struct Coming {
    /// How much of what came is in `lines`.
    taken: usize,
    lines: String,
}

impl Coming {
    /// What can be shown of `text`, which is all that came so far: clean, with the names back in it, and
    /// without what may still grow into one.
    fn so_far(&mut self, text: &str, veil: &dyn Veil) -> String {
        let new = text.get(self.taken..).unwrap_or_default();
        let (lines, last) = new.split_at(new.rfind('\n').map_or(0, |at| at + 1));
        self.taken += lines.len();
        self.lines
            .push_str(&veil.lift(&clean_text(lines), true).text);
        let last = veil.lift(&clean_text(last), false);
        let sure = last.text.len().saturating_sub(last.held);
        let mut shown = self.lines.clone();
        shown.push_str(last.text.get(..sure).unwrap_or_default());
        shown
    }
}

#[cfg(test)]
mod tests;
