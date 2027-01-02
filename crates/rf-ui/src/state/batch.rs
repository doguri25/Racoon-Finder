//! 이름 바꾸기 for several items (REN-01 to REN-06) from the state's side: the window opens for what is
//! selected ([`Batch`]), its rules change as the user edits them, a worker says what they make of the
//! names (`controller::batch`), and 적용 hands the new names to one job. Names that were worked out
//! elsewhere come to it whole ([`Given`]). The lists of rules the user keeps are part of the settings
//! ([`RenameSettings`]).

use rf_jobs::JobSpec;
use rf_rename::Rule;

use super::jobs::submit;
use super::{AppState, Effect};
use crate::batch::{Batch, Chosen, Given, Planned};
use crate::dialogs::{Modal, NameDialog};
use crate::pane::Row;
use crate::settings::{Preset, RenameSettings};

/// What the window works with.
#[derive(Debug, Default)]
pub(super) struct BatchWork {
    settings: RenameSettings,
    /// How many windows there were.
    windows: u64,
}

impl AppState {
    /// The lists of rules the user keeps.
    pub fn rename_settings(&self) -> &RenameSettings {
        &self.shell.batch.settings
    }

    /// Takes them as they were saved, or as another window changed them.
    pub fn set_rename_settings(&mut self, settings: RenameSettings) {
        self.shell.batch.settings = settings;
        let kept = &self.shell.batch.settings;
        let name = self.batch().and_then(|window| window.preset.as_deref());
        let gone = name.is_some_and(|name| kept.presets.iter().all(|preset| preset.name != name));
        // Another window forgot the list that these rules were taken from.
        if gone && let Some(window) = self.batch_mut() {
            window.preset = None;
        }
    }

    /// Opens the window for what is selected in pane `side`, when that is at least `least` items with a
    /// name on a disk, and with the names `given` for them when there are some: what is selected by now
    /// is what they have to be made for. Whether it did; an archive's items get their names one at a
    /// time.
    pub fn open_batch_for(&mut self, side: usize, least: usize, given: Option<Given>) -> bool {
        if self.in_archive(side) || self.shell_place_of(side).is_some() {
            return false;
        }
        let tab = self.tab(side);
        let selected = tab.selection().indices(tab.visible());
        let there = |row: usize| tab.visible().get(row).filter(|row| row.missing.is_none());
        let rows: Vec<Row> = selected.into_iter().filter_map(there).cloned().collect();
        if rows.len() < least {
            return false;
        }
        let paths = tab.paths();
        self.open_names(side, Chosen { rows, paths }, given)
    }

    /// Opens the window for the items `chosen`, whatever the panes show, with the names `given` for them.
    /// Whether it did, as [`AppState::open_batch_for`]; behind a window that shows already it waits for
    /// its turn.
    pub fn open_batch_on(&mut self, chosen: Chosen, given: Given) -> bool {
        self.open_names(self.active, chosen, Some(given))
    }

    /// The window for `chosen`, asked for in pane `side`. None opens for no item, for a proposal with more
    /// or fewer names than there are items, and while the app ends.
    fn open_names(&mut self, side: usize, chosen: Chosen, given: Option<Given>) -> bool {
        if chosen.rows.is_empty() || self.quitting {
            return false;
        }
        let mut window = Batch::new(self.shell.batch.windows + 1, side, chosen);
        if given.is_some_and(|given| !window.give(given)) {
            return false;
        }
        self.shell.batch.windows += 1;
        self.open(Modal::Batch(Box::new(window)));
        true
    }

    /// Puts the names `given` in the place of the rules of the window `id`, for whose items they were
    /// made. Whether it did: that window may be closed by now, and another be open for as many items.
    pub fn batch_given(&mut self, id: u64, given: Given) -> bool {
        let window = self.batch_mut().filter(|window| window.id == id);
        window.is_some_and(|window| window.give(given))
    }

    /// The window, while it is open: also under the one that asks for the name of a list of rules.
    pub fn batch(&self) -> Option<&Batch> {
        let mut windows = self.modal.iter().chain(&self.later);
        windows.find_map(|modal| match modal {
            Modal::Batch(window) => Some(&**window),
            _ => None,
        })
    }

    fn batch_mut(&mut self) -> Option<&mut Batch> {
        let mut windows = self.modal.iter_mut().chain(&mut self.later);
        windows.find_map(|modal| match modal {
            Modal::Batch(window) => Some(&mut **window),
            _ => None,
        })
    }

    /// Changes the window with `change`, while it is the one the user works with.
    pub fn change_batch(&mut self, change: impl FnOnce(&mut Batch)) {
        if let Some(Modal::Batch(window)) = &mut self.modal {
            change(window);
        }
    }

    /// What the worker found of the rules. 적용 that waited for it gives the names now.
    pub fn batch_planned(&mut self, planned: Planned) -> Vec<Effect> {
        let window = self.batch_mut();
        if window.is_some_and(|window| window.answer(planned)) {
            return self.batch_confirmed();
        }
        Vec::new()
    }

    /// No worker could work out what the rules number `number` of the window `id` do: 적용 waits for
    /// it no more, and asks again when it is chosen.
    pub fn batch_failed(&mut self, id: u64, number: u64) {
        let window = self.batch_mut();
        if let Some(window) = window.filter(|window| window.id == id && window.number == number) {
            window.confirming = false;
            window.failed = true;
        }
    }

    /// 적용 (or Enter) in the window: it closes, and a job gives the items their new names. While the
    /// worker has not answered for the rules as they are, that waits for it; while something is in the
    /// way of an item, nothing happens. A name that is being written is taken first. Names that came
    /// whole leave the rules that were used last alone.
    pub fn batch_confirmed(&mut self) -> Vec<Effect> {
        let Some(Modal::Batch(window)) = &mut self.modal else {
            return Vec::new();
        };
        window.finish_edit();
        if !window.can_apply() {
            if window.failed {
                window.asks_again();
            }
            window.confirming = window.takes_apply();
            return Vec::new();
        }
        let items = window
            .preview
            .as_ref()
            .map(|preview| preview.names.clone())
            .unwrap_or_default();
        let side = window.side;
        if window.given().is_none() {
            self.shell.batch.settings.last = window.rules();
        }
        self.close();
        let spec = JobSpec::RenameMany {
            items,
            before: None,
        };
        vec![submit(spec, Some(side))]
    }

    /// The rules of the window are those that gave names last (`None`) or those of the kept list `at`.
    pub fn batch_taken(&mut self, at: Option<usize>) {
        let settings = &self.shell.batch.settings;
        let (rules, name): (Vec<Rule>, Option<String>) = match at {
            None => (settings.last.clone(), None),
            Some(at) => match settings.presets.get(at) {
                Some(preset) => (preset.rules.clone(), Some(preset.name.clone())),
                None => return,
            },
        };
        if !rules.is_empty() {
            self.change_batch(|window| window.take(&rules, name.as_deref()));
        }
    }

    /// Whether the rules of the window can be kept under a name.
    pub fn batch_can_keep(&self) -> bool {
        let settings = self.rename_settings();
        self.batch().is_some_and(|window| {
            // The list they were taken from takes them back.
            let kept = !settings.is_full() || window.preset.is_some();
            let rules = window.given().is_none() && !window.drafts.is_empty();
            kept && rules && window.odd().is_none()
        })
    }

    /// 지금 규칙을 프리셋으로 저장…: the window for the name shows over the one with the rules.
    pub fn batch_keep(&mut self) {
        if !self.batch_can_keep() || !matches!(self.modal, Some(Modal::Batch(_))) {
            return;
        }
        let name = self.batch().and_then(|window| window.preset.clone());
        if let Some(window) = self.modal.take() {
            self.later.push_front(window);
        }
        let dialog = NameDialog::preset(name.as_deref().unwrap_or_default());
        self.modal = Some(Modal::Name(dialog));
    }

    /// The name window over it was confirmed with `name`: the rules are kept under it. The list they
    /// were taken from has them in the place of its own; the name of another list is refused.
    pub(super) fn preset_named(&mut self, name: &str) -> Vec<Effect> {
        let name = name.trim();
        let Some((rules, taken)) = self
            .batch()
            .map(|window| (window.rules(), window.preset.clone()))
        else {
            self.close();
            return Vec::new();
        };
        let settings = &mut self.shell.batch.settings;
        let full = settings.is_full();
        let presets = &mut settings.presets;
        let same = presets.iter().position(|preset| preset.name == name);
        match same {
            Some(at) if taken.as_deref() == Some(name) => presets[at].rules = rules,
            None if !full => presets.push(Preset {
                name: name.to_owned(),
                rules,
            }),
            _ => {
                if let Some(Modal::Name(dialog)) = &mut self.modal {
                    dialog.refuse_preset(same.is_none());
                }
                return Vec::new();
            }
        }
        self.close();
        self.change_batch(|window| window.preset = Some(name.to_owned()));
        Vec::new()
    }

    /// The kept list `at` is kept no more. The rules of the window stay.
    pub fn preset_removed(&mut self, at: usize) {
        let presets = &mut self.shell.batch.settings.presets;
        if at < presets.len() {
            let gone = presets.remove(at).name;
            self.change_batch(|window| {
                if window.preset.as_ref() == Some(&gone) {
                    window.preset = None;
                }
            });
        }
    }
}
