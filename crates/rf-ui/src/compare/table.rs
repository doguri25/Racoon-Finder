//! The table of a comparison: which of its rows show, folded or not, which are picked, and what is to be
//! done with each. A row is numbered as [`Compared::rows`] numbers it, a line by its place among those
//! that show.

use std::sync::Arc;

use rf_core::VPath;
use rf_sync::{Act, Choice, Compared, Mode, Offers, Plan, Row, Side, State, Sums};

use crate::format::location_text;

/// What a row is to the buttons that leave rows out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    OnlyLeft,
    LeftNewer,
    Differs,
    RightNewer,
    OnlyRight,
    /// Nothing can be done about it.
    Trouble,
    Same,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::OnlyLeft,
        Kind::LeftNewer,
        Kind::Differs,
        Kind::RightNewer,
        Kind::OnlyRight,
        Kind::Trouble,
        Kind::Same,
    ];

    pub fn of(row: &Row) -> Kind {
        if row.trouble.is_some() {
            return Kind::Trouble;
        }
        match row.state {
            State::Same => Kind::Same,
            State::OnlyLeft => Kind::OnlyLeft,
            State::OnlyRight => Kind::OnlyRight,
            State::LeftNewer => Kind::LeftNewer,
            State::RightNewer => Kind::RightNewer,
            State::Differs => Kind::Differs,
        }
    }

    fn at(self) -> usize {
        self as usize
    }
}

/// The kinds of rows that show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shows([bool; Kind::ALL.len()]);

impl Default for Shows {
    /// Every kind but what is the same.
    fn default() -> Shows {
        let mut shows = Shows([true; Kind::ALL.len()]);
        shows.set(Kind::Same, false);
        shows
    }
}

impl Shows {
    pub fn has(self, kind: Kind) -> bool {
        self.0[kind.at()]
    }

    pub fn set(&mut self, kind: Kind, shown: bool) {
        self.0[kind.at()] = shown;
    }
}

/// Where the keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Way {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// A line of the table.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each says a thing of its own, and the window shows each apart"
)]
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub row: &'a Row,
    pub kind: Kind,
    /// Both sides have the folder: what is in it has lines of its own.
    pub shared: bool,
    pub act: Act,
    /// The user chose it.
    pub by_hand: bool,
    pub can_fold: bool,
    pub folded: bool,
    pub picked: bool,
    pub current: bool,
}

#[derive(Debug)]
pub struct Table {
    compared: Arc<Compared>,
    /// What the way chosen says, and what the user made of it.
    planned: Plan,
    plan: Plan,
    /// Of each side whether it has a trash.
    pub trash: [bool; 2],
    /// How many rows there are of each kind, those of the folders both sides have left out.
    counts: [u64; Kind::ALL.len()],
    /// How many items each side has.
    items: [u64; 2],
    shows: Shows,
    folded: Vec<bool>,
    /// The folders with something in them that shows, or would once they are unfolded.
    holds: Vec<bool>,
    /// The rows that show, from the first to the last.
    lines: Vec<usize>,
    picked: Vec<bool>,
    many_picked: usize,
    /// The row the keys are on, and the one from which more are picked.
    current: Option<usize>,
    anchor: Option<usize>,
    sums: Sums,
    hidden_acts: u64,
    /// Another number whenever a line looks otherwise, and whenever other lines show.
    look: u64,
    shape: u64,
}

fn is_shared(row: &Row) -> bool {
    row.is_dir() && row.trouble.is_none() && row.left.is_some() && row.right.is_some()
}

impl Table {
    /// The table of `compared`, by what `mode` says; `trash` tells of each side whether it has one. It goes
    /// over every row: not for the thread of the windows.
    pub fn new(compared: Compared, mode: Mode, trash: [bool; 2]) -> Table {
        let plan = Plan::of(&compared, mode);
        let rows = &compared.rows;
        let mut counts = [0; Kind::ALL.len()];
        for row in rows.iter().filter(|row| !is_shared(row)) {
            counts[Kind::of(row).at()] += 1;
        }
        let there = |side| rows.iter().filter(|row| row.side(side).is_some()).count() as u64;
        let mut table = Table {
            items: [there(Side::Left), there(Side::Right)],
            // What is in a folder that one side alone has goes with it, as a rule.
            folded: rows
                .iter()
                .map(|row| row.is_dir() && !is_shared(row))
                .collect(),
            picked: vec![false; rows.len()],
            holds: Vec::new(),
            planned: plan.clone(),
            plan,
            compared: Arc::new(compared),
            trash,
            counts,
            shows: Shows::default(),
            lines: Vec::new(),
            many_picked: 0,
            current: None,
            anchor: None,
            sums: Sums::default(),
            hidden_acts: 0,
            look: 0,
            shape: 0,
        };
        table.add_up();
        table.lay_out();
        table
    }

    pub fn compared(&self) -> &Arc<Compared> {
        &self.compared
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn mode(&self) -> Mode {
        self.plan.mode()
    }

    pub fn sums(&self) -> Sums {
        self.sums
    }

    pub fn count(&self, kind: Kind) -> u64 {
        self.counts[kind.at()]
    }

    /// Whether the folders are alike, as far as they could be read.
    pub fn is_alike(&self) -> bool {
        let others = Kind::ALL.iter().filter(|kind| **kind != Kind::Same);
        others.map(|kind| self.count(*kind)).sum::<u64>() == 0
    }

    pub fn items(&self) -> [u64; 2] {
        self.items
    }

    /// How many rows that do not show something happens to.
    pub fn hidden_acts(&self) -> u64 {
        self.hidden_acts
    }

    pub fn look(&self) -> (u64, u64) {
        (self.shape, self.look)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn line(&self, line: usize) -> Option<Line<'_>> {
        let at = *self.lines.get(line)?;
        let row = &self.compared.rows[at];
        let act = self.plan.act(at);
        Some(Line {
            row,
            kind: Kind::of(row),
            shared: is_shared(row),
            act,
            by_hand: act != self.planned.act(at),
            can_fold: self.holds[at],
            folded: self.folded[at],
            picked: self.picked[at],
            current: self.current == Some(at),
        })
    }

    /// Where the row on line `line` is, on the left side if that has it.
    pub fn place(&self, line: usize) -> Option<String> {
        let at = *self.lines.get(line)?;
        let left = self.compared.rows[at].left.is_some();
        let path = self
            .compared
            .path(at, if left { Side::Left } else { Side::Right });
        Some(path.as_ref().map(location_text).unwrap_or_default())
    }

    /// The line the keys are on.
    pub fn current(&self) -> Option<usize> {
        self.lines.binary_search(&self.current?).ok()
    }

    pub fn has_picked(&self) -> bool {
        self.many_picked > 0
    }

    pub fn many_picked(&self) -> usize {
        self.many_picked
    }

    /// Which rows show, from what is folded and what is left out.
    fn lay_out(&mut self) {
        let rows = &self.compared.rows;
        // A folder shows for the sake of what is in it.
        let mut wanted: Vec<bool> = rows
            .iter()
            .map(|row| self.shows.has(Kind::of(row)))
            .collect();
        let mut holds = vec![false; rows.len()];
        for (at, row) in rows.iter().enumerate().rev() {
            if let Some(folder) = row.parent
                && wanted[at]
            {
                wanted[folder] = true;
                holds[folder] = true;
            }
        }
        self.holds = holds;
        self.lines.clear();
        let mut at = 0;
        while at < rows.len() {
            let folded = self.folded[at] || !wanted[at];
            if wanted[at] {
                self.lines.push(at);
            }
            at = if folded { rows[at].end } else { at + 1 };
        }
        // What does not show is not picked, and the keys go to what is above it.
        let mut shown = self.lines.iter().peekable();
        for (at, picked) in self.picked.iter_mut().enumerate() {
            let shows = shown.next_if(|line| **line == at).is_some();
            *picked &= shows;
        }
        self.many_picked = self.picked.iter().filter(|picked| **picked).count();
        self.current = self.current.and_then(|at| {
            let after = self.lines.partition_point(|line| *line <= at);
            self.lines.get(after.saturating_sub(1)).copied()
        });
        if self.many_picked == 0
            && let Some(at) = self.current
        {
            self.picked[at] = true;
            self.many_picked = 1;
        }
        self.anchor = self.current;
        self.count_hidden();
        self.shape += 1;
    }

    fn count_hidden(&mut self) {
        let rows = self.compared.rows.iter().enumerate();
        let hidden = rows.filter(|(at, row)| {
            !matches!(self.plan.act(*at), Act::Leave | Act::Choose)
                && !self.shows.has(Kind::of(row))
        });
        self.hidden_acts = hidden.count() as u64;
    }

    /// The plan is another one.
    fn add_up(&mut self) {
        self.sums = self.plan.sums(&self.compared);
        self.count_hidden();
        self.look += 1;
    }

    pub fn show(&mut self, shows: Shows) {
        if self.shows != shows {
            self.shows = shows;
            self.lay_out();
        }
    }

    pub fn go_by(&mut self, mode: Mode) {
        self.planned = Plan::of(&self.compared, mode);
        self.plan = self.planned.clone();
        self.add_up();
    }

    /// Does what the user chose in `before`, an earlier table of the same folders by the same way, where the
    /// rows are as they were. Gives how many choices came to nothing.
    pub fn choose_as(&mut self, before: &Table) -> usize {
        let lost = self
            .plan
            .choose_as(&self.compared, &before.compared, &before.plan);
        if self.plan != self.planned {
            self.add_up();
        }
        lost
    }

    /// For how many rows something else is to be done than the way chosen says.
    pub fn chosen_by_hand(&self) -> usize {
        let rows = 0..self.compared.rows.len();
        rows.filter(|at| self.plan.act(*at) != self.planned.act(*at))
            .count()
    }

    /// The rows that a choice for the picked ones is about: of a folder both sides have, those in it that
    /// show, or would once it is unfolded. Nothing of another kind is changed unseen.
    fn targets(&self) -> Vec<usize> {
        let rows = &self.compared.rows;
        let mut targets = Vec::new();
        let mut at = 0;
        // As far as a picked folder that both sides have goes.
        let mut within = 0;
        while at < rows.len() {
            let row = &rows[at];
            let wanted = self.picked[at] || at < within;
            if is_shared(row) {
                if self.picked[at] {
                    within = within.max(row.end);
                }
                at += 1;
            } else if wanted && self.shows.has(Kind::of(row)) {
                targets.push(at);
                at = row.end;
            } else {
                at += 1;
            }
        }
        targets
    }

    pub fn offers(&self) -> Offers {
        let mut offers = Offers::default();
        for at in self.targets() {
            let own = self.plan.offers(&self.compared, at);
            offers.to_right |= own.to_right;
            offers.to_left |= own.to_left;
            offers.delete |= own.delete;
        }
        offers
    }

    /// Whether something is to be done with a picked row, or left to be chosen.
    pub fn does_something(&self) -> bool {
        let rows = &self.compared.rows;
        let mut below = self.targets().into_iter().flat_map(|at| at..rows[at].end);
        below.any(|at| self.plan.act(at) != Act::Leave)
    }

    /// Does `choice` with what is picked, where it can be done; whether that was anywhere.
    pub fn choose(&mut self, choice: Choice) -> bool {
        let before = self.plan.clone();
        let mut possible = false;
        for at in self.targets() {
            let offers = self.plan.offers(&self.compared, at);
            let can = match choice {
                Choice::ToRight => offers.to_right,
                Choice::ToLeft => offers.to_left,
                Choice::Delete => offers.delete,
                Choice::Leave | Choice::Planned => true,
            };
            if can {
                possible = true;
                self.plan.choose(&self.compared, at, choice);
            }
        }
        if self.plan != before {
            self.add_up();
        }
        possible
    }

    /// Where the row the keys are on is, on each side that has it.
    pub fn places(&self) -> Option<[Option<VPath>; 2]> {
        let at = self.current?;
        let row = &self.compared.rows[at];
        let place = |side| row.side(side).and_then(|_| self.compared.path(at, side));
        Some([place(Side::Left), place(Side::Right)])
    }

    fn pick_alone(&mut self, at: usize) {
        self.picked.fill(false);
        self.picked[at] = true;
        self.many_picked = 1;
    }

    /// Picks the lines from the anchor to `line`, and no other.
    fn pick_through(&mut self, line: usize) {
        let anchor = self
            .anchor
            .and_then(|at| self.lines.binary_search(&at).ok());
        let anchor = anchor.unwrap_or(line);
        self.picked.fill(false);
        let lines = &self.lines[anchor.min(line)..=anchor.max(line)];
        for at in lines {
            self.picked[*at] = true;
        }
        self.many_picked = lines.len();
    }

    pub fn click(&mut self, line: usize, more: bool, through: bool) {
        let Some(&at) = self.lines.get(line) else {
            return;
        };
        if through {
            self.pick_through(line);
        } else if more {
            self.picked[at] = !self.picked[at];
            self.many_picked = self.picked.iter().filter(|picked| **picked).count();
            self.anchor = Some(at);
        } else {
            self.pick_alone(at);
            self.anchor = Some(at);
        }
        self.current = Some(at);
        self.look += 1;
    }

    pub fn press_for_menu(&mut self, line: usize) {
        match self.lines.get(line) {
            Some(&at) if self.picked[at] => {
                self.current = Some(at);
                self.look += 1;
            }
            _ => self.click(line, false, false),
        }
    }

    pub fn go(&mut self, way: Way, extend: bool, page: usize) {
        let Some(last) = self.lines.len().checked_sub(1) else {
            return;
        };
        let page = page.max(1);
        let to = match (self.current(), way) {
            (_, Way::Top) | (None, Way::Down | Way::PageDown) => 0,
            (_, Way::Bottom) | (None, _) => last,
            (Some(at), Way::Up) => at.saturating_sub(1),
            (Some(at), Way::Down) => (at + 1).min(last),
            (Some(at), Way::PageUp) => at.saturating_sub(page),
            (Some(at), Way::PageDown) => (at + page).min(last),
        };
        self.click(to, false, extend);
    }

    pub fn pick_all(&mut self) {
        for at in &self.lines {
            self.picked[*at] = true;
        }
        self.many_picked = self.lines.len();
        self.current = self.current.or_else(|| self.lines.first().copied());
        self.look += 1;
    }

    pub fn toggle_fold(&mut self, line: usize) {
        let Some(&at) = self.lines.get(line) else {
            return;
        };
        if self.holds[at] {
            self.folded[at] = !self.folded[at];
            self.lay_out();
        }
    }

    /// Folds the folder the keys are on, or goes to the one its row is in.
    pub fn fold_or_leave(&mut self) {
        let Some(line) = self.current() else {
            return;
        };
        let at = self.lines[line];
        if self.holds[at] && !self.folded[at] {
            self.toggle_fold(line);
        } else if let Some(folder) = self.compared.rows[at].parent
            && let Ok(line) = self.lines.binary_search(&folder)
        {
            self.click(line, false, false);
        }
    }

    /// Unfolds the folder the keys are on, or goes to the first row in it.
    pub fn unfold_or_enter(&mut self) {
        let Some(line) = self.current() else {
            return;
        };
        let at = self.lines[line];
        if !self.holds[at] {
            return;
        }
        if self.folded[at] {
            self.toggle_fold(line);
        } else {
            self.click(line + 1, false, false);
        }
    }
}
