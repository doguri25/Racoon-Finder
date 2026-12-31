//! 바꾸기 ▸ (CONV) from the state's side: what the files chosen in a pane can be made into, and the job
//! that does it, after its window when it needs the pages or a password.

use rf_convert::Kind;
use rf_core::{EntryKind, VPath};
use rf_jobs::{ConvertSpec, JobSpec};
use rf_vfs::Lock;

use super::jobs::submit;
use super::{AppState, Effect};
use crate::convert::{
    ConvertAsk, ConvertDraft, ConvertField, ConvertOffer, command, same_format, tail,
};
use crate::dialogs::Modal;
use crate::jobs::JobEffect;
use crate::words;

impl AppState {
    /// The files that 바꾸기 of pane `side` is about, and what each is; `None` when nothing is chosen,
    /// or something that is no file on a disk or becomes nothing else.
    fn files_to_convert(&self, side: usize) -> Option<(Vec<VPath>, Vec<Kind>)> {
        if self.in_archive(side) || self.shell_place_of(side).is_some() {
            return None;
        }
        let items = self.target_entries(side);
        let mut sources = Vec::with_capacity(items.len());
        let mut kinds = Vec::with_capacity(items.len());
        for (path, entry) in items {
            if entry.kind != EntryKind::File {
                return None;
            }
            kinds.push(Kind::of_name(path.as_local()?.file_name()?)?);
            sources.push(path);
        }
        (!sources.is_empty()).then_some((sources, kinds))
    }

    /// What 바꾸기 ▸ of pane `side` offers, on a computer with a program that converts sounds and videos
    /// or not (`media`); `None` when it is not there.
    pub fn convert_offer(&self, side: usize, media: bool) -> Option<ConvertOffer> {
        self.offered(side, media).map(|(_, _, offer)| offer)
    }

    fn offered(&self, side: usize, media: bool) -> Option<(Vec<VPath>, Vec<Kind>, ConvertOffer)> {
        let (sources, kinds) = self.files_to_convert(side)?;
        let names: Vec<_> = sources.iter().filter_map(VPath::as_local).collect();
        let same = same_format(names.iter().copied());
        let offer = ConvertOffer::of(&kinds, same, media)?.but_for(&names);
        Some((sources, kinds, offer))
    }

    /// An item of 바꾸기 ▸ for the active pane, by its `name` ([`command`]): the job, or the window that
    /// asks what it needs. One that the files chosen do not have (they changed since the menu opened)
    /// does nothing but say so.
    pub fn convert_chosen(&mut self, name: &str, media: bool) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let found = self
            .offered(side, media)
            .and_then(|(sources, kinds, offer)| {
                let what = offer.ways.into_iter().find(|what| command(what) == name)?;
                Some((sources, kinds, what))
            });
        let Some((sources, kinds, what)) = found else {
            return vec![Effect::Notice(words::nothing_to_convert().to_owned())];
        };
        self.archives.packs = self.archives.packs.wrapping_add(1);
        let serial = self.archives.packs;
        if let Some(draft) = ConvertDraft::new(&what, sources.clone(), Some(side), serial) {
            self.open(Modal::Convert(Box::new(draft)));
            return Vec::new();
        }
        let together = rf_convert::makes_one(&what, &kinds);
        let spec = ConvertSpec {
            tail: tail(&what, &kinds, if together { sources.len() } else { 1 }),
            together,
            sources,
            what,
            lock: Lock::None,
            errors: self.error_policy(),
        };
        vec![submit(JobSpec::Convert(spec), Some(side))]
    }

    /// The window that shows, when it is the one that asks what 바꾸기 needs.
    fn convert_draft(&mut self) -> Option<&mut ConvertDraft> {
        match &mut self.modal {
            Some(Modal::Convert(draft)) => Some(draft),
            _ => None,
        }
    }

    /// The text of the window's field `field` changed to `text`.
    pub fn convert_edited(&mut self, field: ConvertField, text: &str) {
        if let Some(draft) = self.convert_draft() {
            draft.edit(field, text);
        }
    }

    /// 암호 표시 in the window is on or off.
    pub fn convert_shown(&mut self, on: bool) {
        if let Some(draft) = self.convert_draft()
            && let ConvertAsk::Lock { shown, .. } = &mut draft.ask
        {
            *shown = on;
        }
    }

    /// The window's button (or Enter): it closes, and its job is submitted. While something is wrong or
    /// missing it stays open.
    pub fn convert_confirmed(&mut self) -> Vec<Effect> {
        let errors = self.error_policy();
        let Some(draft) = self.convert_draft() else {
            return Vec::new();
        };
        let Ok(spec) = draft.spec(errors) else {
            return Vec::new();
        };
        let (origin, replaces) = (draft.origin, draft.replaces);
        self.close();
        let mut effects = Vec::new();
        if let Some(id) = replaces {
            effects.push(Effect::Job(JobEffect::Dismiss(id)));
            self.recovered_anew(id);
        }
        effects.push(submit(JobSpec::Convert(spec), origin));
        effects
    }
}
