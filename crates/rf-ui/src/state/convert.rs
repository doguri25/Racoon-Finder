//! 바꾸기 ▸ (CONV) from the state's side: what the files chosen in a pane can be made into, and the job
//! that does it, after its window when it needs the pages or a password.
//!
//! The toolbar has a button for it too, which files are dropped on ([`DropSpot::Convert`]), from a pane, a
//! window of the app or another app: nothing is moved, and the menu under the button asks what they are
//! made into ([`AppState::convert_menu_offer`]). A click on it asks the same of the files chosen. Whether
//! the button takes a drag is found from the names alone, once for each drag, as it hovers.
//!
//! [`DropSpot::Convert`]: super::DropSpot::Convert

use std::collections::HashSet;

use rf_convert::Kind;
use rf_core::{EntryKind, VPath};
use rf_jobs::{ConvertSpec, JobSpec};
use rf_vfs::Lock;

use super::drag::{Drag, Hover};
use super::jobs::submit;
use super::{AppState, Effect, MenuShown};
use crate::convert::{
    ConvertAsk, ConvertDraft, ConvertField, ConvertOffer, command, same_format, tail,
};
use crate::dialogs::Modal;
use crate::jobs::JobEffect;
use crate::words;

/// Why items are not made into others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoConvert {
    /// There are none.
    Nothing,
    /// They are in the trash or are drives.
    NotHere,
    /// A folder or a link is among them.
    NotFiles,
    /// They are in an archive.
    InArchive,
    /// One of them is of a kind that becomes nothing else.
    Kind,
    /// Each becomes something, but all of them nothing in common.
    Mixed,
}

/// The files that wait for the menu under the button of 바꾸기.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AskedConvert {
    sources: Vec<VPath>,
    /// The pane they came from, or the active one for those of another window or app.
    side: usize,
}

/// What the files at `sources` are, and what all of them can be made into, on a computer with a program
/// that converts sounds and videos or not (`media`).
fn offer_of(sources: &[VPath], media: bool) -> Result<(Vec<Kind>, ConvertOffer), NoConvert> {
    if sources.is_empty() {
        return Err(NoConvert::Nothing);
    }
    if sources.iter().any(|source| source.holder().is_some()) {
        return Err(NoConvert::InArchive);
    }
    let names: Vec<_> = sources.iter().filter_map(VPath::as_local).collect();
    let kinds: Option<Vec<Kind>> = names
        .iter()
        .map(|name| Kind::of_name(name.file_name()?))
        .collect();
    let kinds = kinds
        .filter(|kinds| kinds.len() == sources.len())
        .ok_or(NoConvert::Kind)?;
    let same = same_format(names.iter().copied());
    if let Some(offer) = ConvertOffer::of(&kinds, same, media) {
        return Ok((kinds, offer.but_for(&names)));
    }
    let alone = |kind: &Kind| ConvertOffer::of(&[*kind], same, media).is_some();
    let each: HashSet<Kind> = kinds.into_iter().collect();
    Err(if each.iter().all(alone) {
        NoConvert::Mixed
    } else {
        NoConvert::Kind
    })
}

/// What the button makes of the items of `drag`, a drag of rows, found at its first hover there.
fn taken(drag: &mut Drag) -> Result<(), NoConvert> {
    let request = &drag.request;
    *drag.converts.get_or_insert_with(|| {
        // The items of an archive tell so first: they have to come out of it, folders or not.
        if request.from_dir.holder().is_none() && request.folder_count + request.other_count > 0 {
            return Err(NoConvert::NotFiles);
        }
        offer_of(&request.sources, false).map(|_| ())
    })
}

/// `taken` as the window shows it.
fn hover_of(taken: Result<(), NoConvert>) -> Hover {
    match taken {
        Ok(()) => Hover::Converts,
        Err(why) => Hover::NoConvert(why),
    }
}

impl AppState {
    /// The files that 바꾸기 of pane `side` is about; why not, when nothing is chosen or something that is
    /// no file on a disk.
    fn files_to_convert(&self, side: usize) -> Result<Vec<VPath>, NoConvert> {
        if self.shell_place_of(side).is_some() {
            return Err(NoConvert::NotHere);
        }
        if self.in_archive(side) {
            return Err(NoConvert::InArchive);
        }
        let items = self.target_entries(side);
        if (items.iter()).any(|(_, entry)| entry.kind != EntryKind::File) {
            return Err(NoConvert::NotFiles);
        }
        Ok(items.into_iter().map(|(path, _)| path).collect())
    }

    /// What 바꾸기 ▸ of pane `side` offers, on a computer with a program that converts sounds and videos
    /// or not (`media`); `None` when it is not there.
    pub fn convert_offer(&self, side: usize, media: bool) -> Option<ConvertOffer> {
        self.offered(side, media).map(|(_, _, offer)| offer)
    }

    fn offered(&self, side: usize, media: bool) -> Option<(Vec<VPath>, Vec<Kind>, ConvertOffer)> {
        let sources = self.files_to_convert(side).ok()?;
        let (kinds, offer) = offer_of(&sources, media).ok()?;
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
        let offered = self.offered(side, media);
        self.convert_as(name, offered, side)
    }

    /// The button of 바꾸기 was clicked: the menu under it asks what the files chosen in the active pane are
    /// made into. Without any, a notice says how the button is used; with others, why they stay what they
    /// are.
    pub fn convert_pressed(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let asked = self.files_to_convert(side).and_then(|sources| {
            offer_of(&sources, false)?;
            Ok(sources)
        });
        match asked {
            Ok(sources) => self.ask_convert(sources, side),
            Err(why) => vec![Effect::Notice(words::not_converted(why).to_owned())],
        }
    }

    /// The menu under the button asks what `sources` are made into.
    fn ask_convert(&mut self, sources: Vec<VPath>, side: usize) -> Vec<Effect> {
        self.asked_convert = Some(AskedConvert { sources, side });
        vec![Effect::ShowMenu(MenuShown::Convert)]
    }

    /// What the menu under the button offers for the files that wait for it, as
    /// [`AppState::convert_offer`] does for those of a pane; `None` while none do.
    pub fn convert_menu_offer(&self, media: bool) -> Option<ConvertOffer> {
        let asked = self.asked_convert.as_ref()?;
        offer_of(&asked.sources, media).ok().map(|(_, offer)| offer)
    }

    /// The item `name` of that menu was chosen: the files that waited for it are made into it. They are
    /// answered once.
    pub fn convert_menu_chosen(&mut self, name: &str, media: bool) -> Vec<Effect> {
        let Some(AskedConvert { sources, side }) = self.asked_convert.take() else {
            return Vec::new();
        };
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let offered = offer_of(&sources, media).ok();
        let offered = offered.map(|(kinds, offer)| (sources, kinds, offer));
        self.convert_as(name, offered, side)
    }

    /// The menu under the button closed with nothing chosen: the files stay what they are.
    pub fn convert_menu_closed(&mut self) {
        self.asked_convert = None;
    }

    /// What the button makes of the drag of rows whose payload carries `id`.
    pub(super) fn convert_hover_rows(&mut self, id: u64) -> Hover {
        if self.modal.is_some() || self.quitting {
            return Hover::Nothing;
        }
        let Some(drag) = self.drag_mut(id) else {
            return Hover::Nothing;
        };
        drag.shown = None;
        hover_of(taken(drag))
    }

    /// The drag of rows whose payload carries `id` was dropped on the button.
    pub(super) fn convert_dropped_rows(&mut self, id: u64) -> Vec<Effect> {
        match self.convert_hover_rows(id) {
            Hover::Converts => {}
            Hover::NoConvert(why) => {
                return vec![Effect::Notice(words::not_converted(why).to_owned())];
            }
            _ => return Vec::new(),
        }
        let Some((drag, beside)) = self.take_drag(id) else {
            return Vec::new();
        };
        let side = if beside { self.active } else { drag.side };
        self.ask_convert(drag.request.sources, side)
    }

    /// What the button makes of the paths of another app's drag that the app takes. Which of them are
    /// folders is not looked at, as the UI thread never touches the disk: one that has the name of a file
    /// fails in the job.
    pub(super) fn convert_hover_foreign(&mut self) -> Hover {
        if self.modal.is_some() || self.quitting {
            return Hover::Nothing;
        }
        let Some(outside) = self.outside.as_mut() else {
            return Hover::Nothing;
        };
        if outside.sources.is_empty() {
            return Hover::NoPaths;
        }
        hover_of(
            *outside
                .converts
                .get_or_insert_with(|| offer_of(&outside.sources, false).map(|_| ())),
        )
    }

    /// `sources` of another app's drag were dropped on the button.
    pub(super) fn convert_dropped_foreign(&mut self, sources: Vec<VPath>) -> Vec<Effect> {
        match offer_of(&sources, false) {
            Ok(_) => self.ask_convert(sources, self.active),
            Err(why) => vec![Effect::Notice(words::not_converted(why).to_owned())],
        }
    }

    /// The way `name` ([`command`]) of those `offered` for files, which are what they are: the job that pane
    /// `side` asked for, or the window that asks what it needs.
    fn convert_as(
        &mut self,
        name: &str,
        offered: Option<(Vec<VPath>, Vec<Kind>, ConvertOffer)>,
        side: usize,
    ) -> Vec<Effect> {
        let found = offered.and_then(|(sources, kinds, offer)| {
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
