//! Archives in the panes (PRD ARC-01, 06, 08), from the state's side: a file with an archive's
//! name opens as a folder in its pane, and what is in it is listed, looked at, searched and copied
//! out as in a folder of the disk (`rf_archive`).
//!
//! - **Opening goes by the name alone** ([`AppState::open_file`]): no look at the file on this
//!   thread. When its bytes turn out to be no archive the app reads, the tab goes back and the file
//!   opens in its own app ([`AppState::archive_event`]).
//! - **A locked list asks for its password** ([`AppState::list_locked`]) over the pane that shows
//!   it. The password goes to a worker ([`ArchiveWork::Unlock`]) and from there to the provider alone:
//!   no state, log or setting keeps it. One that 기억 was off for is forgotten when no tab shows
//!   the archive any more and no job runs ([`AppState::forget_passwords`]).
//! - **What shows of an archive is a choice**: the encoding of its names
//!   ([`AppState::set_name_encoding`], for a zip that does not say), and for every archive whether
//!   macOS's own files show and names in pieces are put together ([`ArchiveSettings`]).
//! - **Only some archives take changes** (ARC-04): the listing of one tells ([`LoadEvent::Archive`]).
//!   In another a command that would change it is refused with a notice
//!   ([`AppState::archive_refusal`]), and in every one so is a command that needs a file of the disk.
//!   A file opens in its app from a copy (module `open_inside`).

use std::collections::HashSet;

use rf_archive::{Format, NameEncoding, Options};
use rf_core::{Entry, EntryKind, ErrorKind, VPath};
use rf_jobs::JobReport;
use rf_vfs::Password;

use super::jobs::touched_items;
use super::menu::MenuItem;
use super::wearing::ask_originals;
use super::{AppState, Effect, LEFT, RIGHT, ToOriginals, load};
use crate::dialogs::{Modal, PasswordDialog, PasswordFor};
use crate::history::Way;
use crate::jobs::JobEffect;
use crate::keys::Command;
use crate::loader::{LoadEvent, is_locked};
use crate::pane::{LoadStatus, Pane, Tab};
use crate::resolver::QuestionId;
use crate::settings::ArchiveSettings;
use crate::unpack::Unpack;
use crate::words::{self, Blocked};

/// What the state asks of the provider of archives, or of a worker, with [`Effect::Archive`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchiveWork {
    /// Try `password` on the archive at `path` on a worker thread (`Provider::unlock`), then call
    /// [`AppState::unlocked`] with `path` and what came of it.
    Unlock { path: VPath, password: Password },
    /// Look into the archives of `asked` on a worker thread (`crate::unpack::plan`), then call
    /// [`AppState::unpack_planned`] with what it found; `note` is the notice that shows meanwhile.
    Plan { asked: Unpack, note: u64 },
    /// The password of this archive is no longer to be kept (`Provider::forget`).
    ForgetPassword(VPath),
    /// The names of the archive in `file` are read in `encoding` from now on
    /// (`ArchiveProvider::set_encoding`).
    SetNameEncoding { file: VPath, encoding: NameEncoding },
    /// The listings of archives follow these from now on (`ArchiveProvider::set_options`).
    SetOptions(Options),
    /// Make a folder on a worker thread that this file, which is in an archive, is copied into to
    /// be opened (`Files::folder_for_copy`), then call [`AppState::copy_to_open`] with it.
    FolderForCopy(VPath),
    /// Open this copy of a file of an archive in its app, read-only (`crate::open::open_copy`).
    OpenCopy(VPath),
}

/// The encodings 이름 인코딩 ▸ offers: the name of the command that chooses each, and the key of its
/// title in `ui/tr.slint`, which are one.
const ENCODINGS: [(NameEncoding, &str); 7] = [
    (NameEncoding::Auto, "encoding-auto"),
    (NameEncoding::Utf8, "encoding-utf-8"),
    (NameEncoding::Korean, "encoding-korean"),
    (NameEncoding::Japanese, "encoding-japanese"),
    (
        NameEncoding::ChineseSimplified,
        "encoding-chinese-simplified",
    ),
    (
        NameEncoding::ChineseTraditional,
        "encoding-chinese-traditional",
    ),
    (NameEncoding::Western, "encoding-western"),
];

/// Files that are zips (`cbr` a RAR, `cb7` a 7z, `cbt` a tar) and belong to an app: they open
/// there, and as archives only when asked to.
const PACKED_DOCUMENTS: [&str; 34] = [
    "docx", "docm", "dotx", "xlsx", "xlsm", "xltx", "pptx", "pptm", "potx", "hwpx", "odt", "ods",
    "odp", "odg", "epub", "jar", "war", "ear", "apk", "aab", "xapk", "ipa", "xpi", "vsix", "nupkg",
    "whl", "msix", "appx", "cbz", "cbr", "cb7", "cbt", "kmz", "3mf",
];

/// The encoding the command `name` chooses.
pub fn name_encoding_of(name: &str) -> Option<NameEncoding> {
    ENCODINGS
        .iter()
        .find(|(_, command)| *command == name)
        .map(|(encoding, _)| *encoding)
}

/// 이름 인코딩 ▸ of an archive whose names are read in `chosen`, in the words of `word`; `id` makes
/// the id of an item from its command.
pub(super) fn encoding_menu(
    chosen: NameEncoding,
    word: &dyn Fn(&str) -> String,
    id: &dyn Fn(&str) -> String,
) -> MenuItem {
    let items = ENCODINGS
        .iter()
        .map(|(encoding, name)| {
            MenuItem::item(id(name), word(name)).checked_if(*encoding == chosen)
        })
        .collect();
    MenuItem::submenu(word("view-encoding"), items)
}

/// What the item menu offers for a file that is an archive or may be one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ArchiveWays {
    /// 압축 파일로 열기: it is one of an app's own, or archives open in their app.
    pub as_archive: bool,
    /// 기본 프로그램으로 열기: it opens as a folder otherwise.
    pub in_app: bool,
}

/// What the window keeps of the archives it opened.
#[derive(Debug)]
pub(super) struct Archives {
    /// The tabs sent into a file by its name, until their listing says what the file is.
    opening: Vec<Opening>,
    /// The files of the archives that jobs can change, as their last listing found.
    changeable: HashSet<VPath>,
    /// Those of the archives that no job can change, likewise.
    fixed: HashSet<VPath>,
    /// The archives whose passwords are to be forgotten.
    lent: Vec<VPath>,
    /// Whether 기억 is on in the next window that asks for a password.
    keep: bool,
    /// The folder whose photos the photo viewer goes through, while it is open.
    pub(super) photos_from: Option<VPath>,
    /// The file the text viewer shows, while it is open.
    pub(super) text_from: Option<VPath>,
    /// Likewise the file of the PDF viewer.
    pub(super) pdf_from: Option<VPath>,
    /// How many looks into archives to unpack are under way, which read with the passwords.
    looks: usize,
    /// [`PasswordDialog::serial`] of the last one.
    serial: i32,
    /// [`PackDraft::serial`](crate::pack::PackDraft::serial) of the last one.
    pub(super) packs: i32,
    pub(super) settings: ArchiveSettings,
}

impl Default for Archives {
    fn default() -> Archives {
        Archives {
            opening: Vec::new(),
            changeable: HashSet::new(),
            fixed: HashSet::new(),
            lent: Vec::new(),
            keep: true,
            photos_from: None,
            text_from: None,
            pdf_from: None,
            looks: 0,
            serial: 0,
            packs: 0,
            settings: ArchiveSettings::default(),
        }
    }
}

impl Archives {
    pub(super) fn look_begins(&mut self) {
        self.looks += 1;
    }

    pub(super) fn look_ends(&mut self) {
        self.looks = self.looks.saturating_sub(1);
    }

    /// A look is under way, whose notice says so.
    pub(super) fn is_looking(&self) -> bool {
        self.looks > 0
    }
}

/// A tab on its way into a file that may be an archive.
#[derive(Debug)]
struct Opening {
    /// The tab's request.
    generation: u64,
    file: VPath,
    /// The tab was opened for it, beside a pinned one.
    forked: bool,
    /// The user asked for its inside, not only for the file.
    asked: bool,
}

/// Whether `place` is in the archive `file`, or in one that is in it.
pub(super) fn is_inside(place: &VPath, file: &VPath) -> bool {
    std::iter::successors(place.holder(), VPath::holder).any(|holder| holder == *file)
}

/// Whether every name on the way from the archive `file` to `place`, which is in it, is the same
/// in every encoding.
fn is_plain_below(place: &VPath, file: &VPath) -> bool {
    std::iter::successors(Some(place.clone()), VPath::holder)
        .take_while(|at| at != file)
        .all(|at| {
            let names = at.segments().unwrap_or_default();
            names.iter().all(|name| name.is_ascii())
        })
}

impl AppState {
    /// The file of the archive that pane `side` shows the inside of.
    pub fn archive_of(&self, side: usize) -> Option<VPath> {
        self.tab(side).location().holder()
    }

    /// Whether pane `side` shows the inside of an archive.
    pub(super) fn in_archive(&self, side: usize) -> bool {
        self.archive_of(side).is_some()
    }

    /// The files of the archives whose insides take changes, as far as this window has listed them.
    pub(super) fn changeable(&self) -> &HashSet<VPath> {
        &self.archives.changeable
    }

    /// Whether `place` is in an archive that takes changes.
    pub(super) fn changes(&self, place: &VPath) -> bool {
        place
            .holder()
            .is_some_and(|file| self.archives.changeable.contains(&file))
    }

    /// Why `what` cannot be done in pane `side` when it shows the inside of an archive; `None` when
    /// it can, and for a folder of the disk.
    pub(super) fn archive_blocks(&self, side: usize, what: Blocked) -> Option<String> {
        let file = self.archive_of(side)?;
        if !what.in_archive(self.archives.changeable.contains(&file)) {
            return None;
        }
        // It is not listed yet: whether it takes changes is still to come.
        let told = what.in_archive(true) || self.archives.fixed.contains(&file);
        Some(if told {
            words::archive_blocked(what)
        } else {
            words::archive_still_read()
        })
    }

    /// Whether items can be put into the folder `folder`: one of a disk, or in an archive that
    /// takes changes.
    pub(super) fn takes_items(&self, folder: &VPath) -> bool {
        folder.as_local().is_some() || self.changes(folder)
    }

    /// The job of `report` ended, of this window or another one: every tab in an archive it put
    /// something into or took something out of lists its folder again, for no watch follows what is
    /// in an archive. A list of what is below a folder looks at the items themselves
    /// ([`AppState::items_changed`]). When the job did something to the file of the archive itself
    /// (or to a folder it is in), both kinds list again: another archive may be there now, or none.
    pub(super) fn archives_changed(&mut self, report: &JobReport) -> Vec<Effect> {
        let mut tabs = self.panes.iter().flat_map(Pane::tabs);
        if self.quitting || !tabs.any(|tab| tab.location().holder().is_some()) {
            return Vec::new();
        }
        let (inside, files): (Vec<VPath>, Vec<VPath>) = touched_items(report)
            .into_iter()
            .flat_map(|(path, was)| std::iter::once(path).chain(was))
            .partition(|path| path.holder().is_some());
        let inside: HashSet<VPath> = inside.iter().map(VPath::outermost).collect();
        self.relist(|tab| {
            let place = tab.location();
            if place.holder().is_none() {
                return false;
            }
            let file = place.outermost();
            (inside.contains(&file) && tab.deep().is_none())
                || files.iter().any(|touched| file.starts_with(touched))
        })
    }

    /// How archives open and what shows of them (보기 ▸ 설정 ▸ 압축 파일).
    pub fn archive_settings(&self) -> ArchiveSettings {
        self.archives.settings
    }

    /// Takes them as they were saved, before anything is listed.
    pub fn set_archive_settings(&mut self, settings: ArchiveSettings) {
        self.archives.settings = settings;
    }

    /// Takes them as they are now: when what shows of an archive changed, every tab in one lists
    /// it again.
    pub fn change_archive_settings(&mut self, settings: ArchiveSettings) -> Vec<Effect> {
        let before = std::mem::replace(&mut self.archives.settings, settings);
        let options = settings.options();
        if before.options() == options {
            return Vec::new();
        }
        let mut effects = vec![Effect::Archive(ArchiveWork::SetOptions(options))];
        effects.extend(self.relist(|tab| tab.location().holder().is_some()));
        effects
    }

    /// 이름 인코딩 ▸: the names of the archive in the active pane are read in `encoding`.
    pub fn set_name_encoding(&mut self, encoding: NameEncoding) -> Vec<Effect> {
        let Some(file) = self.archive_of(self.active) else {
            return Vec::new();
        };
        let mut effects = vec![Effect::Archive(ArchiveWork::SetNameEncoding {
            file: file.clone(),
            encoding,
        })];
        effects.extend(self.reread_archive(&file));
        effects
    }

    /// The names in the archive `file` read otherwise from now on: every tab in it lists its folder
    /// again. One in a folder whose own name may be another now goes to the archive's top.
    pub fn reread_archive(&mut self, file: &VPath) -> Vec<Effect> {
        let top = VPath::archive(file);
        for tab in self.panes.iter_mut().flat_map(Pane::tabs_mut) {
            if is_inside(tab.location(), file) && !is_plain_below(tab.location(), file) {
                tab.stand_at(top.clone());
            }
        }
        self.relist(|tab| is_inside(tab.location(), file))
    }

    /// What the item menu offers for `items` besides 열기, when it is one file that is an archive
    /// or may be one.
    pub(super) fn archive_ways(&self, items: &[(VPath, &Entry)]) -> ArchiveWays {
        let [(path, entry)] = items else {
            return ArchiveWays::default();
        };
        let Some(name) = path.file_name().filter(|_| entry.kind == EntryKind::File) else {
            return ArchiveWays::default();
        };
        let is_archive = Format::is_archive_name(name);
        let opens_here = is_archive && self.archives.settings.open_here;
        let of_an_app = entry
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase())
            .is_some_and(|extension| PACKED_DOCUMENTS.contains(&&*extension));
        ArchiveWays {
            as_archive: (is_archive && !opens_here) || of_an_app,
            in_app: opens_here && path.as_local().is_some(),
        }
    }

    /// 압축 파일로 열기 of the item menu: the inside of the one file chosen, whatever its name.
    pub fn open_as_archive(&mut self) -> Vec<Effect> {
        let side = self.active;
        match self.chosen_file(side) {
            Some(file) => self.go_into(side, self.panes[side].active(), file, true),
            None => Vec::new(),
        }
    }

    /// 기본 프로그램으로 열기 of the item menu: the one file chosen in its app, an archive too.
    pub fn open_in_app(&mut self) -> Vec<Effect> {
        match self.chosen_file(self.active) {
            Some(file) => match self.wears_of(self.active) {
                Some(what) => ask_originals(what, vec![file], ToOriginals::OpenInApp),
                None => self.open_outside(file),
            },
            None => Vec::new(),
        }
    }

    /// The one file chosen in pane `side`.
    fn chosen_file(&self, side: usize) -> Option<VPath> {
        if self.modal.is_some() || self.quitting {
            return None;
        }
        match self.target_entries(side).as_slice() {
            [(path, entry)] if entry.kind == EntryKind::File => Some(path.clone()),
            _ => None,
        }
    }

    /// Opens `file` from tab `index` of pane `side`: an archive shows its inside there (or in a
    /// tab beside a pinned one) unless the setting says otherwise, any other file opens in its app.
    pub(super) fn open_file(&mut self, side: usize, index: usize, file: VPath) -> Vec<Effect> {
        let is_archive = file.file_name().is_some_and(Format::is_archive_name);
        if is_archive && self.archives.settings.open_here {
            self.go_into(side, index, file, false)
        } else {
            self.open_outside(file)
        }
    }

    /// Sends tab `index` of pane `side` into `file`, which is an archive or is `asked` to open as
    /// one.
    fn go_into(&mut self, side: usize, index: usize, file: VPath, asked: bool) -> Vec<Effect> {
        let pane = &self.panes[side];
        let shows = pane.active() == index;
        let forked = pane.tabs().get(index).is_some_and(Tab::pinned);
        let Some(request) = self.navigate_tab(side, index, VPath::archive(&file)) else {
            return Vec::new();
        };
        let generation = request.generation;
        let known = self.generations();
        let opening = &mut self.archives.opening;
        opening.retain(|opening| known.contains(&opening.generation));
        opening.push(Opening {
            generation,
            file,
            forked,
            asked,
        });
        let mut effects = vec![Effect::Load(request)];
        // No one move of the other pane follows it there.
        if shows {
            effects.extend(self.sync_lost());
        }
        effects
    }

    /// Takes what the listing of a folder in an archive tells of that, and the end of a tab's first
    /// listing of a file it was sent into: when that is no archive the app can read, the tab goes
    /// back to where it was, and the file opens in its own app unless its inside was asked for.
    /// `None` for any other event.
    pub(super) fn archive_event(&mut self, event: &LoadEvent) -> Option<Vec<Effect>> {
        if let LoadEvent::Archive { file, changes, .. } = event {
            let archives = &mut self.archives;
            let (now, before) = if *changes {
                (&mut archives.changeable, &mut archives.fixed)
            } else {
                (&mut archives.fixed, &mut archives.changeable)
            };
            before.remove(file);
            if now.insert(file.clone()) {
                self.archives_known();
            }
            return Some(Vec::new());
        }
        if !matches!(
            event,
            LoadEvent::Failed { .. }
                | LoadEvent::Listed { .. }
                | LoadEvent::Found { .. }
                | LoadEvent::Locked { .. }
        ) {
            return None;
        }
        let generation = event.generation();
        let opening = &mut self.archives.opening;
        let at = opening
            .iter()
            .position(|opening| opening.generation == generation)?;
        let Opening {
            file,
            forked,
            asked,
            ..
        } = opening.swap_remove(at);
        let LoadEvent::Failed {
            kind: ErrorKind::Unsupported,
            ..
        } = event
        else {
            return None;
        };
        let (side, index) = self.place_of(generation)?;
        let mut effects = if forked {
            let shows = self.panes[side].active() == index;
            self.close_one(side, index);
            if shows {
                self.panes[side].select_tab(index.saturating_sub(1));
            }
            Vec::new()
        } else {
            load(self.panes[side].tabs_mut()[index].go_back())
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        effects.push(Effect::Notice(words::archive_not_read(&name, !asked)));
        if !asked {
            effects.extend(self.open_outside(file));
        }
        Some(effects)
    }

    /// Another archive takes changes than was known, or takes none: a drag of rows and an open
    /// picker go by it from now on.
    fn archives_known(&mut self) {
        let known = self.archives.changeable.clone();
        self.drags_know(&known);
        if let Some(picker) = self.picker_mut() {
            picker.set_archives(known);
        }
    }

    /// The list of the archive that the tab whose request was `generation` shows is locked, and
    /// `path` is what its password unlocks. The window asks for it, unless another shows already or
    /// the pane shows another tab: the tab's own message has 다시 시도, which asks then.
    pub(super) fn list_locked(&mut self, generation: u64, path: VPath) {
        let shows = [LEFT, RIGHT].into_iter().any(|side| {
            (self.layout.dual || side == self.active) && self.tab(side).generation() == generation
        });
        let Some(archive) = path.holder().filter(|_| shows && self.modal.is_none()) else {
            return;
        };
        let dialog = self.password_dialog(archive, PasswordFor::List(path), false);
        self.open(Modal::Password(dialog));
    }

    /// The window that asks for the password of `archive`. `wrong`: the last one given was.
    pub(super) fn password_dialog(
        &mut self,
        archive: VPath,
        asks: PasswordFor,
        wrong: bool,
    ) -> PasswordDialog {
        self.archives.serial = self.archives.serial.wrapping_add(1);
        PasswordDialog {
            archive,
            asks,
            wrong,
            trying: false,
            keep: self.archives.keep,
            serial: self.archives.serial,
        }
    }

    /// 확인 in the window that asks for a password: a worker tries it, or the job that asked goes
    /// on with it. `keep`: 기억, until the app ends.
    pub fn password_given(&mut self, text: &str, keep: bool) -> Vec<Effect> {
        let Some(Modal::Password(dialog)) = &mut self.modal else {
            return Vec::new();
        };
        if text.is_empty() || dialog.trying {
            return Vec::new();
        }
        let password = Password::new(text);
        if !matches!(dialog.asks, PasswordFor::Document(_)) {
            self.archives.keep = keep;
            dialog.keep = keep;
        }
        match &dialog.asks {
            PasswordFor::List(path) | PasswordFor::Unpack { path, .. } => {
                let path = path.clone();
                dialog.trying = true;
                vec![Effect::Archive(ArchiveWork::Unlock { path, password })]
            }
            PasswordFor::Document(id) => {
                let id = *id;
                self.close();
                vec![Effect::Job(JobEffect::AnswerPassword(id, Some(password)))]
            }
            PasswordFor::Job(id) => {
                let (id, archive) = (*id, dialog.archive.clone());
                self.close();
                self.note_lent(archive, keep);
                vec![Effect::Job(JobEffect::AnswerPassword(id, Some(password)))]
            }
        }
    }

    /// The password of `archive` was given with 기억 on (`keep`) or off.
    fn note_lent(&mut self, archive: VPath, keep: bool) {
        self.archives.lent.retain(|lent| *lent != archive);
        if !keep {
            self.archives.lent.push(archive);
        }
    }

    /// Another window is done with the password of `archive`, which was given with 기억 off. When a
    /// tab shows the archive here, this window has it forgotten in its turn; `false` for none.
    pub fn takes_lent(&mut self, archive: &VPath) -> bool {
        let shows = self.shows_archive(archive);
        if shows {
            self.note_lent(archive.clone(), false);
        }
        shows
    }

    /// The archives whose passwords this window would have forgotten: it closes, and hands them to
    /// another one ([`AppState::inherit_lent`]).
    pub fn take_lent(&mut self) -> Vec<VPath> {
        std::mem::take(&mut self.archives.lent)
    }

    /// Takes over what a window that closed left ([`AppState::take_lent`]).
    pub fn inherit_lent(&mut self, archives: Vec<VPath>) {
        for archive in archives {
            self.note_lent(archive, false);
        }
    }

    /// Whether a tab shows the inside of `archive`, or a viewer something from there.
    fn shows_archive(&self, archive: &VPath) -> bool {
        let tabs = self.panes.iter().flat_map(Pane::tabs);
        tabs.map(Tab::location)
            .chain(&self.archives.photos_from)
            .chain(&self.archives.text_from)
            .chain(&self.archives.pdf_from)
            .any(|at| is_inside(at, archive))
    }

    /// What the worker found of the password given for the list at `path`
    /// ([`ArchiveWork::Unlock`]): the tabs that wait for it list their folders and an unpack goes on,
    /// or the window asks again.
    pub fn unlocked(&mut self, path: &VPath, result: Result<(), ErrorKind>) -> Vec<Effect> {
        let Some(archive) = path.holder() else {
            return Vec::new();
        };
        let waits = |modal: &Modal| {
            matches!(modal, Modal::Password(dialog) if dialog.trying
                && matches!(&dialog.asks,
                    PasswordFor::List(at) | PasswordFor::Unpack { path: at, .. } if at == path))
        };
        let shown = self.modal.as_ref().is_some_and(waits);
        let Some(at) = self
            .modal
            .iter()
            .chain(&self.later)
            .position(waits)
            .filter(|_| !self.quitting)
        else {
            // It was closed meanwhile: nobody wants the password kept.
            return result
                .map(|()| Effect::Archive(ArchiveWork::ForgetPassword(archive)))
                .into_iter()
                .collect();
        };
        let serial = self.archives.serial.wrapping_add(1);
        let dialog = self.modal.iter_mut().chain(&mut self.later).nth(at);
        let Some(Modal::Password(dialog)) = dialog else {
            return Vec::new();
        };
        if matches!(result, Err(kind) if is_locked(kind)) {
            dialog.wrong = true;
            dialog.trying = false;
            dialog.serial = serial;
            self.archives.serial = serial;
            return Vec::new();
        }
        let (keep, asks) = (dialog.keep, dialog.asks.clone());
        if shown {
            self.close();
        } else {
            self.later.retain(|modal| !waits(modal));
        }
        if let Err(kind) = result {
            return vec![Effect::Notice(words::cannot_open(kind))];
        }
        self.note_lent(archive.clone(), keep);
        let mut effects =
            self.relist(|tab| waits_for_password(tab) && is_inside(tab.location(), &archive));
        if let PasswordFor::Unpack { asked, .. } = asks {
            effects.extend(self.look_into(asked));
        }
        effects
    }

    /// The window that asks for the password of a list closed without one: each pane that shows it
    /// goes back to the folder the archive is in, where the archive is selected.
    pub(super) fn password_refused(&mut self, path: &VPath) -> Vec<Effect> {
        let Some((archive, folder)) = path.holder().zip(path.above()) else {
            return Vec::new();
        };
        let name = archive.file_name().unwrap_or_default().to_os_string();
        let mut effects = Vec::new();
        for side in [LEFT, RIGHT] {
            let tab = self.tab(side);
            if !waits_for_password(tab) || !is_inside(tab.location(), &archive) {
                continue;
            }
            let back = tab.history().list(Way::Back).next();
            let came_from_there = back.is_some_and(|place| place.folder == folder);
            let request = self.move_shown(side, |tab| {
                if came_from_there {
                    tab.go_back()
                } else {
                    Some(tab.navigate(folder.clone()))
                }
            });
            effects.extend(load(request));
            let selected = self.tab_mut(side).select_names(std::slice::from_ref(&name));
            effects.extend(selected.map(|row| Effect::ScrollTo { side, row }));
        }
        effects
    }

    /// The question `id` of a job for a password was closed without one.
    pub(super) fn job_password_refused(id: QuestionId) -> Vec<Effect> {
        vec![Effect::Job(JobEffect::AnswerPassword(id, None))]
    }

    /// The passwords given with 기억 off go once no tab and no photo viewer shows their archives, nothing looks into any
    /// to unpack it or waits for the password of another one to do so, and no job, which may read
    /// from them, runs or is about to start with `effects`. The controller calls this after every
    /// change.
    pub fn forget_passwords(&mut self, effects: &[Effect]) -> Vec<Effect> {
        let starts = |effect: &Effect| matches!(effect, Effect::Job(JobEffect::Submit { .. }));
        let unpacks = |modal: &Modal| {
            matches!(modal, Modal::Password(dialog)
                if matches!(dialog.asks, PasswordFor::Unpack { .. }))
        };
        if self.archives.lent.is_empty()
            || self.archives.is_looking()
            || self.jobs.active() > 0
            || effects.iter().any(starts)
            || self.modal.iter().chain(&self.later).any(unpacks)
        {
            return Vec::new();
        }
        let (kept, gone) = self
            .take_lent()
            .into_iter()
            .partition(|archive| self.shows_archive(archive));
        self.archives.lent = kept;
        gone.into_iter()
            .map(|archive| Effect::Archive(ArchiveWork::ForgetPassword(archive)))
            .collect()
    }

    /// What `command` does in pane `side` when it shows the inside of an archive, in the place of
    /// what it does in a folder of the disk; `None` for such a folder, and for a command that works
    /// in an archive as well.
    pub(super) fn archive_refusal(
        &mut self,
        side: usize,
        command: &Command,
    ) -> Option<Vec<Effect>> {
        if !self.in_archive(side) {
            return None;
        }
        let what = match command {
            Command::NewFolder => Blocked::NewFolder,
            Command::Rename => Blocked::Rename,
            Command::Trash | Command::DeletePermanently => Blocked::Delete,
            Command::Paste | Command::PasteMove => Blocked::Paste,
            Command::Cut => Blocked::Cut,
            Command::OpenWith | Command::RunAsAdmin => Blocked::OpenWith,
            Command::OpenTerminal => Blocked::Terminal,
            // The system knows no item in an archive: the app's own window and menu show.
            Command::SystemProperties => return Some(self.open_properties(side)),
            Command::SystemMenu | Command::ContextMenu => return Some(self.app_menu(side)),
            _ => return None,
        };
        self.archive_blocks(side, what)
            .map(|why| vec![Effect::Notice(why)])
    }
}

/// Whether `tab` could not list its folder for want of a password.
fn waits_for_password(tab: &Tab) -> bool {
    matches!(tab.status(), LoadStatus::Failed(kind) if is_locked(kind))
}
