//! 휴지통 and 내 PC in the panes (NAV-16). A child of [`state`](super), so these methods see the
//! fields of [`AppState`].
//!
//! Both are places of the shell (`shell://trash`, `shell://computer`): a tab shows them as it
//! shows a folder, with a path row and a path field that name them (`휴지통`, `내 PC`), its
//! history and its back and forward, but they are lists, not folders. What the commands may do
//! there is what the shell provider's capability bits say ([`place_capabilities`]): in the trash
//! putting items back (`RESTORE`) and deleting them for good (`DELETE_FOREVER`), and nothing that
//! writes into a folder (no `WRITE`); in the computer nothing at all. A command the bits leave
//! out says so in a notice ([`AppState::shell_refusal`]), never silently.
//!
//! - **The trash** lists its items by id, each with the record its listing read
//!   ([`Tab::trash_item`](crate::pane::Tab::trash_item)), which a restore or a delete for good
//!   carries to the job: the job acts on the item only while the trash still holds that very item
//!   (rf-platform's stamp), whatever happened to the trash since the list was read. Its menu
//!   offers 복원 (to the original place; off when the trash does not keep one for an item),
//!   위치를 골라 꺼내기… (the picker) and 영구 삭제…. The strip above the list says how much the
//!   trash holds ([`Tab::trash_sum`](crate::pane::Tab::trash_sum)) and has 모두 복원 and
//!   휴지통 비우기…, as the menu of the list's empty part does. The two that delete for good ask
//!   first, saying how many items, their size when known and that it cannot be undone; only their
//!   button confirms ([`Confirm::danger`]). A restore is an undoable job: Ctrl+Z sends the items
//!   back to the trash.
//! - **휴지통 비우기… works from anywhere** ([`AppState::empty_trash`]): also from the menu of the
//!   sidebar's 휴지통 ([`AppState::trash_row_command`]) and from Finder's key on macOS, while the
//!   panes show folders. The trash is read first, by the pane that shows it or for the question
//!   alone ([`EmptyAsk`]), and the question counts what was read: just that is deleted, whatever
//!   comes to the trash while the question waits. Asked again while the trash is read, it goes on
//!   with that read and says so.
//! - **An item goes out of the trash once.** 모두 복원 leaves out the items that a job takes out
//!   already ([`JobRows::leaving_trash`](crate::jobs::JobRows::leaving_trash)), and is off while a job
//!   of 모두 복원 or 휴지통 비우기… goes on ([`AppState::clears_trash`]). No command acts on the row
//!   of an item that a job took out, until the list is read again and the row goes
//!   ([`Tab::forget_trashed`](crate::pane::Tab::forget_trashed)).
//! - **The trash cannot be watched**: every tab that shows it lists it again after a job of the
//!   app's that changes it ends ([`changes_trash`]), when the window comes to the front
//!   ([`AppState::window_focused`]), and on F5. A row may still be stale (another app emptied
//!   the trash meanwhile): the job then fails with `TrashItemChanged` and says so, and its end
//!   lists the trash again.
//! - **The computer** lists the drives of the sidebar (no look of its own at the disks), as tiles
//!   with the bar of how full each is; opening one goes to its top folder. F5 there finds the
//!   drives again ([`Effect::FindPlaces`]).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::Path;

use rf_core::{EntryKind, ErrorKind, VPath};
use rf_jobs::{FailureReason, JobId, JobReport, JobSpec, Outcome, UndoRecord};
use rf_vfs::{Capabilities, ShellPlace, SortSpec, TrashItem, drive_name};

use super::jobs::submit;
use super::{AppState, Effect, RIGHT, ToastAction};
use crate::dialogs::{Confirm, Modal};
use crate::facts::Known;
use crate::format::{folder_label, shell_place_at};
use crate::jobs::Started;
use crate::keys::Command;
use crate::loader::{LoadEvent, LoadRequest};
use crate::pane::{LoadStatus, Pane, Tab, next_generation};
use crate::pick::{PickPurpose, PickRequest, Picker, quick_targets};
use crate::places::{Place, PlaceKind};
use crate::words::{self, Blocked};

/// The names of the commands of the trash's menus and of its strip
/// ([`AppState::trash_command`]): 복원, 위치를 골라 꺼내기…, 영구 삭제…, 모두 복원 and
/// 휴지통 비우기….
pub const TRASH_COMMANDS: [&str; 5] = [
    "restore",
    "restore-elsewhere",
    "delete-from-trash",
    "restore-all",
    "empty-trash",
];

/// The listing of the trash that 휴지통 비우기… waits for, by its generation, to ask with the
/// items as they are then.
#[derive(Debug)]
enum EmptyAsk {
    /// That of a tab that shows the trash: what the question counts is what the list shows.
    Tab(u64),
    /// One of its own, which no tab shows, with the items that have come.
    Alone {
        generation: u64,
        items: Vec<TrashItem>,
    },
}

/// What 휴지통 비우기… and 모두 복원 are at.
#[derive(Debug, Default)]
pub(super) struct TrashWork {
    /// The listing 휴지통 비우기… waits for, to ask with the items as they are then.
    empty: Option<EmptyAsk>,
    /// The job one of them submitted, with how many items of the trash it leaves there, until the
    /// engine starts it ([`AppState::trash_job_started`]), or another when it was not let start.
    submitted: Option<(JobSpec, usize)>,
    /// Their jobs that have not ended, each with how many items of the trash it leaves there:
    /// their ends say so.
    jobs: HashMap<JobId, usize>,
}

/// What the place of the shell `folder` is lets commands do there, as its provider's capability
/// bits say (`ShellPlace::capabilities`); `None` for a folder of a drive, whose provider decides
/// item by item (the job finds out).
pub fn place_capabilities(folder: &VPath) -> Option<Capabilities> {
    ShellPlace::of(folder).map(ShellPlace::capabilities)
}

/// The rows of 내 PC for the drives among `places` (the sidebar's, which a worker found), in
/// their order: each named by its id there (`shell://computer/<id>`, as the shell provider names
/// it), shown by the name the sidebar gives it, with its top folder as its origin and its size.
pub fn computer_entries(places: &[Place]) -> Vec<rf_core::Entry> {
    places
        .iter()
        .filter(|place| place.kind == PlaceKind::Drive)
        .map(|place| {
            let mut entry = rf_core::Entry::new(drive_name(&place.path), EntryKind::Dir);
            entry.label = Some(OsString::from(&place.label));
            entry.origin = place.path.as_local().map(Path::to_path_buf);
            entry.size = place.space.map_or(0, |space| space.total);
            entry
        })
        .collect()
}

/// Whether a job of `spec` changes what the trash holds: a delete to the trash, a restore, a
/// delete from the trash (its emptying too), and an undo or a redo, which may send items to the
/// trash or bring them back. The tabs that show the trash list it again when it ends.
pub fn changes_trash(spec: &JobSpec) -> bool {
    match spec {
        JobSpec::Delete(delete) => delete.method == rf_jobs::DeleteMethod::Trash,
        JobSpec::RestoreFromTrash { .. } | JobSpec::DeleteFromTrash { .. } | JobSpec::Undo(_) => {
            true
        }
        _ => false,
    }
}

/// Where in the trash the items were that the job of `report` took out of it, as far as the report
/// tells: not for a delete that was stopped, nor for an undo.
fn taken_out(report: &JobReport) -> HashSet<&Path> {
    match (&report.spec, &report.undo) {
        (_, Some(UndoRecord::Restored { items })) => items
            .iter()
            .filter_map(|item| item.location.as_ref()?.as_local())
            .collect(),
        (JobSpec::DeleteFromTrash { items }, _)
            if matches!(
                report.outcome,
                Outcome::Completed | Outcome::CompletedWithErrors
            ) =>
        {
            let failed: HashSet<&Path> = report
                .failures
                .iter()
                .filter_map(|failure| failure.source.as_ref()?.as_local())
                .collect();
            items
                .iter()
                .map(|item| item.location.as_path())
                .filter(|place| !failed.contains(place))
                .collect()
        }
        _ => HashSet::new(),
    }
}

/// The restore of `items` of the trash into `folder`, each under the name it had (위치를 골라
/// 꺼내기…), asked for in pane `origin`.
pub(super) fn restore_into(items: Vec<TrashItem>, folder: &VPath, origin: usize) -> Vec<Effect> {
    let Some(local) = folder.as_local() else {
        return vec![Effect::Notice(words::shell_blocked(
            ShellPlace::Trash,
            Blocked::Transfer,
        ))];
    };
    let items = items
        .into_iter()
        .map(|item| {
            let to = local.join(&item.name);
            (item, to)
        })
        .collect();
    vec![submit(JobSpec::RestoreFromTrash { items }, Some(origin))]
}

/// The records of every item of the trash that `tab` shows, in the order of the rows: the hidden
/// ones and those a filter hides too.
fn trash_records(tab: &Tab) -> Vec<TrashItem> {
    tab.all()
        .iter()
        .filter_map(|entry| tab.trash_item(&entry.name).cloned())
        .collect()
}

impl AppState {
    /// The place of the shell that pane `side` shows, if it shows one.
    pub(super) fn shell_place_of(&self, side: usize) -> Option<ShellPlace> {
        shell_place_at(self.tab(side).location())
    }

    /// The listing of 내 PC for the tab whose request is `generation` (the controller's answer
    /// to its [`Effect::Load`]): the drives of the sidebar ([`computer_entries`]), with no look
    /// at the disks. Before the places are found it lists none, and lists them once they are
    /// ([`AppState::set_places`]).
    pub fn list_computer(&mut self, generation: u64) -> Vec<Effect> {
        let entries = computer_entries(&self.places);
        self.loaded(LoadEvent::Listed {
            generation,
            entries,
        })
    }

    /// Every tab that shows 내 PC, hidden or not, lists it again at once from the places, which
    /// it names its rows by ([`computer_entries`]): they took their names in a new language
    /// (I18N-01). What is selected there stays.
    pub(super) fn list_computer_again(&mut self) -> Vec<Effect> {
        self.relist_shell(ShellPlace::Computer)
            .into_iter()
            .flat_map(|effect| match effect {
                Effect::Load(request) => self.list_computer(request.generation),
                other => vec![other],
            })
            .collect()
    }

    /// Every tab that shows `place` lists it again ([`AppState::relist`]).
    pub(super) fn relist_shell(&mut self, place: ShellPlace) -> Vec<Effect> {
        self.relist(|tab| shell_place_at(tab.location()) == Some(place))
    }

    /// Every tab `which` picks lists its folder again, keeping its rows meanwhile; what waits for
    /// one of their listings waits for the new one ([`AppState::relisted`]).
    pub(super) fn relist(&mut self, which: impl Fn(&Tab) -> bool) -> Vec<Effect> {
        let moves: Vec<(u64, LoadRequest)> = self
            .panes
            .iter_mut()
            .flat_map(Pane::tabs_mut)
            .filter(|tab| which(tab))
            .map(|tab| (tab.generation(), tab.reload()))
            .collect();
        moves
            .into_iter()
            .map(|(old, request)| {
                self.relisted(old, request.generation);
                Effect::Load(request)
            })
            .collect()
    }

    /// The tab whose listing was `old` lists its folder again under `generation` (a relist of
    /// the trash, F5, a rescan, a reload after its watch ended): navigation sync's wait, and the
    /// question 휴지통 비우기… waits to ask, go on under the new listing, so that neither is lost.
    pub(super) fn relisted(&mut self, old: u64, generation: u64) {
        self.sync_relisted(old, generation);
        if let Some(EmptyAsk::Tab(waits)) = &mut self.trash_work.empty
            && *waits == old
        {
            *waits = generation;
        }
    }

    /// The job of `report` ended: when it changes the trash ([`changes_trash`]), which cannot be
    /// watched, the tabs that show the trash list it again, so that what it did shows. Until then no
    /// command acts on the rows of what it took out.
    pub(super) fn trash_changed(&mut self, report: &JobReport) -> Vec<Effect> {
        if self.quitting || !changes_trash(&report.spec) {
            return Vec::new();
        }
        let gone = taken_out(report);
        if !gone.is_empty() {
            let tabs = self.panes.iter_mut().flat_map(Pane::tabs_mut);
            tabs.for_each(|tab| tab.forget_trashed(&gone));
        }
        self.relist_shell(ShellPlace::Trash)
    }

    /// The window came to the front: the tabs that show the trash or a collection, which cannot be
    /// watched, list it again, so that what another app put in the trash or took out, or did to an
    /// item of the collection, shows.
    pub fn window_focused(&mut self) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let mut effects = self.relist_shell(ShellPlace::Trash);
        effects.extend(self.relist_collections());
        effects.extend(self.look_again_at_document());
        effects
    }

    /// What `command` does in pane `side` when the pane shows a place of the shell, in the
    /// place of what it does in a folder; `None` for a folder, and for a command that works
    /// there as anywhere (the cursor, the selection, the tabs, the view, F5). The place's
    /// capability bits ([`place_capabilities`]) decide: without `WRITE` nothing is made,
    /// renamed, pasted or moved in or out; with `DELETE_FOREVER` (the trash) Delete deletes for
    /// good after its question, and without `TRASH` nothing goes to a trash from there. The items
    /// of a place of the shell are no files to read (its provider refuses `open_read`), so
    /// nothing copies, previews or shows the properties of them either. Each refusal says why in
    /// a notice.
    pub(super) fn shell_refusal(&mut self, side: usize, command: &Command) -> Option<Vec<Effect>> {
        let place = self.shell_place_of(side)?;
        let caps = place.capabilities();
        let writes = caps.contains(Capabilities::WRITE);
        let blocked = match command {
            Command::Open => return Some(self.open_cursor_in_shell(side, place)),
            Command::Refresh if place == ShellPlace::Computer => {
                let mut effects = self.refresh(side);
                effects.push(Effect::FindPlaces);
                return Some(effects);
            }
            // In the trash, Delete deletes for good, after its question.
            Command::Trash | Command::DeletePermanently
                if caps.contains(Capabilities::DELETE_FOREVER) =>
            {
                return Some(self.delete_from_trash(side));
            }
            Command::Trash if !caps.contains(Capabilities::TRASH) => Blocked::Delete,
            Command::DeletePermanently if !writes => Blocked::Delete,
            Command::NewFolder if !writes => Blocked::NewFolder,
            Command::Rename if !writes => Blocked::Rename,
            Command::Paste | Command::PasteMove if !writes => Blocked::Paste,
            // A move takes the items out, which is a write too; a copy reads them.
            Command::CopyTo | Command::MoveTo => Blocked::Transfer,
            Command::Copy => Blocked::Copy,
            Command::Cut => Blocked::Cut,
            Command::CopyPath => Blocked::CopyPath,
            Command::Properties | Command::SystemProperties => Blocked::Properties,
            Command::OpenWith | Command::RunAsAdmin => Blocked::OpenWith,
            Command::OpenTerminal => Blocked::Terminal,
            Command::QuickLook | Command::View => Blocked::Preview,
            // The system's menu of items knows no list of the shell: the app's menu shows.
            Command::SystemMenu | Command::ContextMenu => return Some(self.app_menu(side)),
            _ => return None,
        };
        Some(vec![Effect::Notice(words::shell_blocked(place, blocked))])
    }

    /// The notice of `what` in pane `side` when it shows a place of the shell, or the inside of an
    /// archive where `what` needs a folder of the disk ([`Blocked::in_archive`]), for a command
    /// that does not go through the keys (a menu's, a toolbar's); `None` for a folder. While a
    /// window shows over the main one, or the app ends, the command does nothing there, and says
    /// nothing under the window (as the keys do then).
    pub(super) fn blocked_here(&self, side: usize, what: Blocked) -> Option<Vec<Effect>> {
        let text = match self.shell_place_of(side) {
            Some(place) => words::shell_blocked(place, what),
            None => self.archive_blocks(side, what)?,
        };
        if self.modal.is_some() || self.quitting {
            return Some(Vec::new());
        }
        Some(vec![Effect::Notice(text)])
    }

    /// Enter, or the menu's 열기, in pane `side` that shows `place`: a drive of the computer
    /// opens at its top folder; an item of the trash does not open (it is not a file anywhere
    /// yet), and a notice says to restore it first.
    fn open_cursor_in_shell(&mut self, side: usize, place: ShellPlace) -> Vec<Effect> {
        let row = self.tab(side).selection().cursor();
        match row {
            Some(row) => self.open_row_in_shell(side, row, place),
            None => Vec::new(),
        }
    }

    /// A double click or Enter on row `row` of pane `side` that shows `place`
    /// ([`AppState::open_cursor_in_shell`]).
    pub(super) fn open_row_in_shell(
        &mut self,
        side: usize,
        row: usize,
        place: ShellPlace,
    ) -> Vec<Effect> {
        match place {
            ShellPlace::Trash => vec![Effect::Notice(words::trash_item_not_opened().to_owned())],
            ShellPlace::Computer => {
                let root = self
                    .tab(side)
                    .visible()
                    .get(row)
                    .and_then(|entry| entry.origin.as_deref())
                    .and_then(|origin| VPath::local(origin).ok());
                match root {
                    Some(root) => super::load(self.navigate_shown(side, root)),
                    None => vec![Effect::Notice(words::drive_gone().to_owned())],
                }
            }
        }
    }

    /// The records of the trash's items that a command acts on in pane `side` (the selected
    /// rows, or the cursor's row the user put there), as the list's listing read them; none when
    /// the pane does not show the trash.
    pub(super) fn trash_targets(&self, side: usize) -> Vec<TrashItem> {
        if self.shell_place_of(side) != Some(ShellPlace::Trash) {
            return Vec::new();
        }
        let tab = self.tab(side);
        self.target_entries(side)
            .into_iter()
            .filter_map(|(_, entry)| tab.trash_item(&entry.name).cloned())
            .collect()
    }

    /// Whether every item 복원 would act on in pane `side` has an original place the trash
    /// keeps: the menu offers 복원 only then, and 위치를 골라 꺼내기… always.
    pub fn can_restore(&self, side: usize) -> bool {
        let items = self.trash_targets(side);
        !items.is_empty() && items.iter().all(|item| item.original.is_some())
    }

    /// 복원 of the trash's menu: the items the active pane's command acts on go back where they
    /// were, a job that asks about a name that is taken there (skip, a numbered name, or
    /// stopping: it never replaces) and that Ctrl+Z undoes. Items whose original place the trash
    /// does not keep are not restored: a notice says to take them out with
    /// 위치를 골라 꺼내기… (the menu offers only that for them).
    pub fn restore_items(&mut self) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let items = self.trash_targets(side);
        if items.is_empty() {
            return Vec::new();
        }
        let Some(items) = items
            .into_iter()
            .map(|item| {
                let to = item.original.clone()?;
                Some((item, to))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return vec![Effect::Notice(words::restore_place_unknown().to_owned())];
        };
        vec![submit(JobSpec::RestoreFromTrash { items }, Some(side))]
    }

    /// 위치를 골라 꺼내기… of the trash's menu: the picker finds the folder the items the active
    /// pane's command acts on go into, each under the name it had.
    pub fn restore_elsewhere(&mut self) -> Vec<Effect> {
        let side = self.active;
        let items = self.trash_targets(side);
        self.pick_restore(side, items)
    }

    /// The picker for taking `items` of the trash out, asked for in pane `side`: its request is
    /// made of the items themselves (their rows, wherever the pane is now), as a move out of the
    /// folder of the trash that holds them, so that the worker that looks at a target tells
    /// whether it is on their volume (a restore renames: [`crate::pick::Picker::validity`]). Items of the
    /// trashes of more than one volume are refused, saying why: no one folder takes them all.
    fn pick_restore(&mut self, side: usize, items: Vec<TrashItem>) -> Vec<Effect> {
        if self.quitting || items.is_empty() {
            return Vec::new();
        }
        let bins: HashSet<&Path> = items
            .iter()
            .filter_map(|item| item.location.parent())
            .collect();
        let bin = match bins.into_iter().collect::<Vec<_>>().as_slice() {
            [bin] => VPath::local(bin).ok(),
            [] => None,
            _ => return vec![Effect::Notice(words::restore_from_two_volumes().to_owned())],
        };
        let trash = ShellPlace::Trash.path();
        let request = PickRequest {
            mode: rf_jobs::TransferMode::Move,
            sources: items
                .iter()
                .filter_map(|item| trash.join(item.id.as_str()).ok())
                .collect(),
            file_bytes: items
                .iter()
                .filter(|item| !item.is_dir)
                .filter_map(|item| item.size)
                .fold(0, u64::saturating_add),
            folder_count: items.iter().filter(|item| item.is_dir).count(),
            other_count: 0,
            from_dir: bin.unwrap_or_else(|| trash.clone()),
            archives: None,
        };
        let opposite = self.tab(RIGHT - side).location().clone();
        let tabs = self.open_tab_folders();
        let groups = quick_targets(&request, &opposite, &tabs, &self.recent, &self.places);
        let picker = Picker::for_purpose(PickPurpose::Restore { items }, request, side, groups);
        self.show_picker(picker)
    }

    /// 영구 삭제… in the trash (and Delete there): the question before the items the command acts
    /// on in pane `side` are deleted for good ([`Confirm::delete_from_trash`]). Nothing is
    /// deleted before its button is pressed.
    pub(super) fn delete_from_trash(&mut self, side: usize) -> Vec<Effect> {
        let items = self.trash_targets(side);
        if !items.is_empty() {
            self.open(Modal::Confirm(Confirm::delete_from_trash(items)));
        }
        Vec::new()
    }

    /// 영구 삭제… of the trash's menu, for the active pane.
    pub fn delete_from_trash_menu(&mut self) -> Vec<Effect> {
        let side = self.active;
        self.delete_from_trash(side)
    }

    /// The pane on screen that shows the trash, the active one before the other.
    fn trash_side(&self) -> Option<usize> {
        [self.active, RIGHT - self.active]
            .into_iter()
            .take(if self.layout.dual { 2 } else { 1 })
            .find(|side| self.shell_place_of(*side) == Some(ShellPlace::Trash))
    }

    /// 휴지통 비우기… from anywhere (the strip and the menus of the trash, the sidebar's menu,
    /// Finder's key on macOS): the trash is read first, so that the question says how many items
    /// it holds now, by the pane on screen that shows it, whose list then shows what the question
    /// counts, or else for the question alone, and the panes stay where they are. The question
    /// opens when that listing comes ([`AppState::empty_listed`], [`AppState::empty_event`]);
    /// asked again before that, it goes on with that read, and a notice says so. Nothing is deleted
    /// before its button is pressed, and nothing is asked over another window.
    pub(super) fn empty_trash(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        if self.reads_to_empty() {
            return vec![Effect::Notice(words::reading_trash().to_owned())];
        }
        let (ask, request) = if let Some(side) = self.trash_side() {
            let request = self.tab_mut(side).reload();
            (EmptyAsk::Tab(request.generation), request)
        } else {
            let request = LoadRequest {
                generation: next_generation(),
                path: ShellPlace::Trash.path(),
                sort: SortSpec::default(),
                deep: None,
                known: Known::default(),
                kept: None,
            };
            let ask = EmptyAsk::Alone {
                generation: request.generation,
                items: Vec::new(),
            };
            (ask, request)
        };
        self.trash_work.empty = Some(ask);
        vec![Effect::Load(request)]
    }

    /// Whether the listing 휴지통 비우기… waits for is on its way: not once the tab that read it
    /// closed or went elsewhere.
    fn reads_to_empty(&self) -> bool {
        match &self.trash_work.empty {
            Some(EmptyAsk::Alone { .. }) => true,
            Some(EmptyAsk::Tab(waits)) => {
                let mut tabs = self.panes.iter().flat_map(Pane::tabs);
                tabs.any(|tab| tab.generation() == *waits)
            }
            None => false,
        }
    }

    /// The generation of the listing 휴지통 비우기… reads for its question alone, which no tab
    /// waits for ([`AppState::generations`]).
    pub(super) fn empty_generation(&self) -> Option<u64> {
        match &self.trash_work.empty {
            Some(EmptyAsk::Alone { generation, .. }) => Some(*generation),
            _ => None,
        }
    }

    /// The window hides behind the tray icon: 휴지통 비우기… waits for no listing any more, as no
    /// question brings the window back.
    pub(super) fn drop_empty_ask(&mut self) {
        self.trash_work.empty = None;
    }

    /// Takes `event` when it is of a listing no tab waits for: one of a list of the address bar,
    /// or the one 휴지통 비우기… reads; gives any other back.
    pub(super) fn tabless_loaded(&mut self, event: LoadEvent) -> Result<Vec<Effect>, LoadEvent> {
        self.address_loaded(event)
            .or_else(|event| self.empty_event(event))
    }

    /// Takes `event` when it is of the listing 휴지통 비우기… reads for its question alone, and
    /// asks once that is whole ([`AppState::ask_to_empty`]); gives any other back. When macOS
    /// keeps the trash from the app, the active pane shows the trash instead of a notice: the
    /// reason is there, with the button that opens the settings (MACX-05).
    fn empty_event(&mut self, event: LoadEvent) -> Result<Vec<Effect>, LoadEvent> {
        let Some(EmptyAsk::Alone { generation, items }) = &mut self.trash_work.empty else {
            return Err(event);
        };
        if event.generation() != *generation {
            return Err(event);
        }
        let read = match event {
            LoadEvent::TrashItems { items: came, .. } => {
                *items = came;
                return Ok(Vec::new());
            }
            LoadEvent::Listed { .. } => Ok(std::mem::take(items)),
            LoadEvent::Failed { kind, .. } => Err(kind),
            _ => return Ok(Vec::new()),
        };
        self.trash_work.empty = None;
        Ok(match read {
            Err(ErrorKind::PrivacyDenied) => self.go_to(ShellPlace::Trash.path()),
            read => self.ask_to_empty(read),
        })
    }

    /// The listing `generation` of a tab came (whole or failed): when 휴지통 비우기… waits for
    /// it, its question opens ([`AppState::ask_to_empty`]).
    pub(super) fn empty_listed(&mut self, generation: u64) -> Vec<Effect> {
        if !matches!(&self.trash_work.empty, Some(EmptyAsk::Tab(waits)) if *waits == generation) {
            return Vec::new();
        }
        self.trash_work.empty = None;
        let mut tabs = self.panes.iter().flat_map(Pane::tabs);
        let Some(tab) = tabs.find(|tab| tab.generation() == generation) else {
            return Vec::new();
        };
        let read = match tab.status() {
            LoadStatus::Failed(kind) => Err(kind),
            _ => Ok(trash_records(tab)),
        };
        self.ask_to_empty(read)
    }

    /// The question of 휴지통 비우기… about the items `read` just now, every one of them, the
    /// hidden ones and those a filter hides too; or the notice that the trash is empty, or why it
    /// could not be read.
    fn ask_to_empty(&mut self, read: Result<Vec<TrashItem>, ErrorKind>) -> Vec<Effect> {
        match read {
            Err(kind) => vec![Effect::Notice(words::trash_unreadable(kind))],
            Ok(items) if items.is_empty() => {
                vec![Effect::Notice(words::trash_already_empty().to_owned())]
            }
            Ok(items) => {
                self.open(Modal::Confirm(Confirm::empty_trash(items)));
                Vec::new()
            }
        }
    }

    /// The question of 휴지통 비우기… was answered yes: the job that deletes just the items it
    /// counted, whose end says that the trash was emptied ([`AppState::emptied_text`]).
    pub(super) fn empty_confirmed(&mut self, spec: JobSpec) -> Effect {
        self.trash_work.submitted = Some((spec.clone(), 0));
        submit(spec, None)
    }

    /// The engine started `started`: when 휴지통 비우기… or 모두 복원 submitted it, it is theirs
    /// until it ends ([`AppState::trash_job_ended`]).
    pub(super) fn trash_job_started(&mut self, started: &Started) {
        if let Some((spec, stay)) = self.trash_work.submitted.take()
            && started.spec.as_deref() == Some(&spec)
        {
            self.trash_work.jobs.insert(started.id, stay);
        }
    }

    /// Whether 휴지통 비우기… submitted the job `started`, which the engine has started just now
    /// ([`AppState::track`] comes after it).
    pub fn empties_trash(&self, started: &Started) -> bool {
        let submitted = self.trash_work.submitted.as_ref();
        submitted.is_some_and(|(spec, _)| {
            matches!(spec, JobSpec::DeleteFromTrash { .. }) && started.spec.as_deref() == Some(spec)
        })
    }

    /// Whether a job of 모두 복원 or 휴지통 비우기… of this window goes on: 모두 복원 is off
    /// meanwhile, as that job takes out what it would.
    pub fn clears_trash(&self) -> bool {
        !self.trash_work.jobs.is_empty()
    }

    /// What the end of the job of `report`, without failures, says when 휴지통 비우기… submitted it:
    /// how many items it deleted, without those that another app took out meanwhile. Nothing for
    /// 영구 삭제… of some items, which the list shows.
    pub(super) fn emptied_text(&self, report: &JobReport) -> Option<String> {
        let asked = matches!(report.spec, JobSpec::DeleteFromTrash { .. })
            && self.trash_work.jobs.contains_key(&report.id);
        asked.then(|| words::trash_emptied(report.done.files.saturating_add(report.done.dirs)))
    }

    /// The job `id` ended and was told of: when it is one of 휴지통 비우기… or 모두 복원, what was
    /// kept to tell of it goes.
    pub(super) fn trash_job_ended(&mut self, id: JobId) {
        self.trash_work.jobs.remove(&id);
    }

    /// 모두 복원 of the strip and of the menu: every item of the trash that the active pane shows,
    /// whatever is chosen or a filter hides, goes back where it was, as 복원 puts them back
    /// ([`AppState::restore_items`]), in one job that one Ctrl+Z undoes. An item whose original
    /// place the trash does not keep (often on macOS) stays, and the end of the job says how many
    /// do ([`AppState::restore_toast`]). An item that a job takes out already is left to that job:
    /// pressed twice, it restores once.
    fn restore_all(&mut self) -> Vec<Effect> {
        let side = self.active;
        if self.modal.is_some()
            || self.quitting
            || self.shell_place_of(side) != Some(ShellPlace::Trash)
        {
            return Vec::new();
        }
        let all = trash_records(self.tab(side));
        if all.is_empty() {
            return vec![Effect::Notice(words::trash_already_empty().to_owned())];
        }
        let leaving = self.jobs.leaving_trash();
        let mut stay = 0;
        let mut items = Vec::new();
        for item in all {
            if leaving.contains(item.location.as_path()) {
                continue;
            }
            match item.original.clone() {
                Some(to) => items.push((item, to)),
                None => stay += 1,
            }
        }
        if items.is_empty() {
            // The jobs that take the rest out tell of it.
            if !leaving.is_empty() {
                return Vec::new();
            }
            return vec![Effect::Notice(words::restore_place_unknown().to_owned())];
        }
        let spec = JobSpec::RestoreFromTrash { items };
        self.trash_work.submitted = Some((spec.clone(), stay));
        vec![submit(spec, Some(side))]
    }

    /// An item of the menu of row `row` of tree `tree`, when it is the sidebar's 휴지통: `open`
    /// (in the active pane), `open-other` (in the other one), `empty-trash`.
    pub fn trash_row_command(&mut self, tree: usize, row: usize, name: &str) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting || !self.is_trash_row(tree, row) {
            return Vec::new();
        }
        self.activate_tree_pane(tree);
        let trash = ShellPlace::Trash.path();
        match name {
            "open" => self.go_to(trash),
            "open-other" => super::load(self.navigate_shown(RIGHT - self.active, trash)),
            "empty-trash" => self.empty_trash(),
            _ => Vec::new(),
        }
    }

    /// Whether row `row` of tree `tree` is the sidebar's 휴지통.
    pub(crate) fn is_trash_row(&self, tree: usize, row: usize) -> bool {
        self.trees
            .get(tree)
            .and_then(|shown| shown.node(shown.node_at(row)?))
            .is_some_and(|node| shell_place_at(&node.path) == Some(ShellPlace::Trash))
    }

    /// The command of the trash's menus and its strip `name` (one of [`TRASH_COMMANDS`]); `None`
    /// for another name.
    pub fn trash_command(&mut self, name: &str) -> Option<Vec<Effect>> {
        Some(match name {
            "restore" => self.restore_items(),
            "restore-elsewhere" => self.restore_elsewhere(),
            "delete-from-trash" => self.delete_from_trash_menu(),
            "restore-all" => self.restore_all(),
            "empty-trash" => self.empty_trash(),
            _ => return None,
        })
    }

    /// The toast of a restore that ended (NAV-16), when it has no failure, or only items whose
    /// original folder is gone: where the items went, with the button that undoes it; for those
    /// whose folder is gone, the button that takes them out elsewhere (위치를 골라 꺼내기…). That
    /// of 모두 복원 also says how many items it left, whose place the trash does not keep.
    /// `None` for another job, or one with other failures (the usual notice tells of them).
    pub(super) fn restore_toast(&mut self, report: &JobReport) -> Option<Effect> {
        let JobSpec::RestoreFromTrash { items } = &report.spec else {
            return None;
        };
        let gone: Vec<TrashItem> = items
            .iter()
            .filter(|(item, _)| {
                report.failures.iter().any(|failure| {
                    failure.reason == Some(FailureReason::OriginalFolderGone)
                        && failure.source.as_ref().and_then(VPath::as_local)
                            == Some(item.location.as_path())
                })
            })
            .map(|(item, _)| item.clone())
            .collect();
        if gone.len() != report.failures.len() {
            return None;
        }
        let stay = self.trash_work.jobs.get(&report.id).copied().unwrap_or(0);
        if !gone.is_empty() {
            let text = words::and_stay(words::restore_folders_gone(gone.len()), stay);
            return Some(self.toast(text, Some(ToastAction::RestoreElsewhere(gone))));
        }
        if report.outcome != Outcome::Completed {
            return None;
        }
        let restored = report.undo.as_ref().map_or(0, UndoRecord::item_count);
        if restored == 0 {
            return None;
        }
        // The one folder they went into, when there is one.
        let mut folders = report.outputs.iter().filter_map(VPath::parent);
        let first = folders.next();
        let one = first
            .as_ref()
            .filter(|first| folders.all(|folder| folder == **first))
            .map(folder_label);
        let text = words::and_stay(words::restored(restored, one.as_deref()), stay);
        Some(self.toast(text, report.undo.clone().map(ToastAction::Undo)))
    }

    /// The button of the toast of a restore whose original folders were gone: the picker finds
    /// a place for `items`.
    pub(super) fn restore_elsewhere_items(&mut self, items: Vec<TrashItem>) -> Vec<Effect> {
        let side = self.active;
        self.pick_restore(side, items)
    }
}
