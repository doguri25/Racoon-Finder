//! The destination picker of a copy or a move (PICK, PRD 5.5), as plain data.
//!
//! [`PickRequest`] is what goes where from: the items, their size, the folder they are in,
//! and whether they are copied or moved. [`quick_targets`] gives the folders the picker
//! offers on its right: the folder of the other pane first, which is chosen when the picker
//! opens (PICK-05's default), then the folders of the open tabs, the recent targets and the
//! favorites, each folder once. [`validate`] tells whether a folder can take the items: an
//! item itself, a folder inside one and, for a move, the folder the items are in cannot be
//! chosen (PICK-06, DND-09), nor, once a worker has looked, a path that is no folder; a
//! read-only location or too little room only warns, since the job checks again and the user
//! may know better (PICK-06: a warning before the confirmation).
//!
//! [`Picker`] is the picker's state while it shows: the request, the offered folders, the
//! chosen one and what a worker found about it ([`TargetFacts`]), the path typed, the filter
//! of its folder tree, the conflict policy (one of [`POLICIES`], XFER-06) and whether a copy
//! follows links (XFER-11). [`AppState`](crate::state::AppState) keeps it
//! in its queue of windows and does the rest: the picker's folder tree, the workers and the
//! job.

use std::collections::HashSet;
use std::ffi::OsString;

use rf_core::{ErrorKind, VPath};
use rf_jobs::{ConflictPolicy, LinkKind, SymlinkMode, TransferMode, TransferOptions, TransferSpec};

use crate::format::{folder_label, short_path};
use crate::gathered::is_gathered;
use crate::i18n::Spoken;
use crate::jobs::SharedReport;
use crate::pane::next_generation;
use crate::places::Place;
use crate::stickers::past::Said;
use crate::words;

/// How many recent targets the picker offers and the app keeps.
pub const RECENT_TARGETS: usize = 10;

/// How many characters the path under a quick target shows; the middle of a longer one is
/// left out, so that its end stays in view.
const NOTE_CHARS: usize = 56;

/// The conflict policies the picker offers (XFER-06), in the order of its buttons: 물어보기,
/// 덮어쓰기, 건너뛰기, 이름 바꾸기, 더 새 파일만 덮어쓰기, 크기가 다를 때만 덮어쓰기. The two
/// conditional ones come last, as in the conflict window, whose choices they also are.
pub const POLICIES: [ConflictPolicy; 6] = [
    ConflictPolicy::Ask,
    ConflictPolicy::Overwrite,
    ConflictPolicy::Skip,
    ConflictPolicy::AutoRename,
    ConflictPolicy::OverwriteIfNewer,
    ConflictPolicy::OverwriteIfSizeDiffers,
];

/// Whether `policy` may replace a file that is there, always or when its condition is met: the
/// picker then says so, and only its button confirms it, never Enter alone.
pub fn overwrites(policy: ConflictPolicy) -> bool {
    matches!(
        policy,
        ConflictPolicy::Overwrite
            | ConflictPolicy::OverwriteIfNewer
            | ConflictPolicy::OverwriteIfSizeDiffers
    )
}

/// What the picker is asked to find a folder for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickRequest {
    pub mode: TransferMode,
    /// The items, all in `from_dir`, but for those of a list of what is below a folder.
    pub sources: Vec<VPath>,
    /// The bytes of the items that are no folder; what is inside a folder is not counted.
    pub file_bytes: u64,
    /// How many of the items are folders.
    pub folder_count: usize,
    /// How many of the items are links or other items that are neither a file nor a folder:
    /// they have no size to add.
    pub other_count: usize,
    /// The folder the items are in; the first one's, when they are in several.
    pub from_dir: VPath,
    /// The archives known to take changes, by their files: the items go into them, and move out
    /// of them. `None` for what never goes into an archive (a log, links, what is unpacked).
    pub archives: Option<HashSet<VPath>>,
}

impl PickRequest {
    /// Whether the folder `target`, which is in the archive `file`, takes the items, with what a
    /// worker found there once it has.
    fn goes_into(&self, file: &VPath, facts: Option<&TargetFacts>) -> bool {
        self.archives.as_ref().is_some_and(|known| match facts {
            // One that could not be looked at tells why itself.
            Some(facts) => facts.writable || facts.folder.is_err(),
            None => known.contains(file),
        })
    }

    /// Whether every item is in `folder` already.
    fn all_in(&self, folder: &VPath) -> bool {
        let in_folder = |source: &VPath, folder: &VPath| source.parent().as_ref() == Some(folder);
        // Items of the trash are in the shell's list, not in the bin they come from, and a
        // request without items is for the folder alone.
        if self
            .sources
            .first()
            .is_none_or(|first| !in_folder(first, &self.from_dir))
        {
            return *folder == self.from_dir;
        }
        self.sources.iter().all(|source| in_folder(source, folder))
    }

    /// The items a copy or a move into `folder` is of: a move leaves out those that are there
    /// already (some of several folders' may be), since it would do nothing to them (DND-09).
    fn going_to(&self, folder: &VPath) -> Vec<VPath> {
        moving(self.mode, &self.sources, folder)
    }

    /// How many of the items are files: neither a folder nor a link or the like.
    pub fn file_count(&self) -> usize {
        self.sources
            .len()
            .saturating_sub(self.folder_count)
            .saturating_sub(self.other_count)
    }
}

/// `sources` but, for a move, those that are in `folder` already: a move there does nothing to
/// them (DND-09), and is no error. All of them when every one is there, which is asked for
/// nowhere ([`Validity::SameFolder`]).
pub fn moving(mode: TransferMode, sources: &[VPath], folder: &VPath) -> Vec<VPath> {
    let elsewhere: Vec<VPath> = sources
        .iter()
        .filter(|source| mode == TransferMode::Copy || source.parent().as_ref() != Some(folder))
        .cloned()
        .collect();
    if elsewhere.is_empty() {
        sources.to_vec()
    } else {
        elsewhere
    }
}

/// Whether a folder can take the items of a [`PickRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validity {
    Ok,
    /// A move into the folder the items are in already: it would do nothing (DND-09).
    SameFolder,
    /// One of the items, or a folder inside one.
    IntoSource,
    /// The path is no folder, or nothing is there (any more).
    NotAFolder,
    /// A place of the shell (휴지통, 내 PC, NAV-16): a list that nothing is copied or moved
    /// into. (A drop on the 휴지통 of the sidebar sends the items to the trash instead.)
    ShellPlace,
    /// The inside of an archive that takes no changes, or a place in one for what never goes there.
    InArchive,
    /// No folder, for what is in an archive: only a folder takes that.
    FromArchive,
    /// The part without a folder's row of a list of what is below a folder (the flat view, what
    /// a search found): a drop there would be in no folder the user can tell.
    DeepList,
    /// The 휴지통 of the sidebar, under a drag of another app: it takes this window's rows alone
    /// (that app sends its own items to the trash).
    ForeignToTrash,
    /// A collection that has all the items already.
    InCollection,
    /// The 휴지통 of the sidebar, under rows of a collection: Delete takes such a row out and leaves the
    /// original, so a drop there does not say which of the two is meant.
    FromCollection,
    /// A label or a tag that all the items have already.
    Worn(Said),
    /// The 휴지통 of the sidebar, under rows of the list of a label or a tag, as for those of a collection.
    FromWearing,
    /// The location is read-only: a warning, the job may still fail.
    NotWritable,
    /// The files need more room than is free there: a warning. With folders among the items
    /// `need` counts the files alone, so the job may need more.
    NotEnoughSpace {
        need: u64,
        available: u64,
    },
    /// Items of the trash cannot go there (위치를 골라 꺼내기…): the folder is on another volume
    /// than the trash that holds them, and a restore puts an item back by renaming it, which
    /// cannot cross volumes ([`Picker::validity`]). A copy or a move goes there all the same.
    OtherVolume,
}

impl Validity {
    /// Whether the folder can be chosen: with no problem, or with a warning.
    pub fn can_choose(self) -> bool {
        matches!(
            self,
            Validity::Ok | Validity::NotWritable | Validity::NotEnoughSpace { .. }
        )
    }
}

/// What a worker found at a target ([`Loader::inspect_target`](crate::loader::Loader::inspect_target)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetFacts {
    /// `Ok` when the path is a folder (or a link to one); else why not: `NotADirectory` for
    /// an item that is no folder, the error's kind when it could not be looked at.
    pub folder: Result<(), ErrorKind>,
    /// Whether the location takes changes (`Capabilities::WRITE`).
    pub writable: bool,
    /// The bytes the user can still write there, when the location tells.
    pub available: Option<u64>,
    /// Whether the folder is on the volume of the folder the items are in: a move there only
    /// renames, and needs no room.
    pub same_volume: bool,
    /// Whether the folder is known to be on another volume than the folder the items are in:
    /// both volumes are known and differ. Neither this nor `same_volume` when a volume is not
    /// known.
    pub other_volume: bool,
}

/// One folder the picker offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: VPath,
    /// The name it shows: the folder's own, or a favorite's.
    pub label: String,
    /// The path under the name, its middle left out when it is long.
    pub note: String,
    /// Whether it can be chosen, as far as is known without looking at it.
    pub validity: Validity,
}

/// The folders under one head of the picker's quick targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetGroup {
    pub head: TargetHead,
    pub items: Vec<Target>,
}

/// What a group of the picker's quick targets holds, which its head says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetHead {
    /// The folder of the opposite pane (반대편 패널), first.
    Opposite,
    /// The app's folder for logs, first in the picker of a log's folder (PICK-09).
    LogFolder,
    /// The folders of the open tabs.
    Tabs,
    /// The recent targets.
    Recent,
    /// The favorites.
    Favorites,
}

impl TargetHead {
    /// The head's words, in the language of the moment (made as the picker is drawn, I18N-01).
    pub fn title(self) -> &'static str {
        match self {
            TargetHead::Opposite => words::pick_opposite(),
            TargetHead::LogFolder => words::pick_log_folder(),
            TargetHead::Tabs => words::pick_tabs(),
            TargetHead::Recent => words::pick_recent(),
            TargetHead::Favorites => words::pick_favorites(),
        }
    }
}

/// The picker's line under its title: `항목 3개 · 1.2 GB`, or with folders, whose size is
/// not known before the job looks inside them, `항목 3개 · 파일 1.2 MB와 폴더 1개`. Links
/// count as items, with no size.
pub fn summary(req: &PickRequest) -> String {
    words::pick_summary(
        req.sources.len(),
        req.file_count(),
        req.file_bytes,
        req.folder_count,
    )
}

/// Whether `target` can take the items of `req`, with what a worker found there (`facts`)
/// once it has. Without facts only what the paths tell is checked: the items themselves and
/// the folders inside them, and the folder of a move.
///
/// Paths are compared as they are spelled, name by name: a path typed in another letter case
/// on a volume that ignores case is not caught here, and the job refuses it instead.
pub fn validate(req: &PickRequest, target: &VPath, facts: Option<&TargetFacts>) -> Validity {
    if !crate::tree::holds_folders(target) {
        return Validity::ShellPlace;
    }
    if let Some(file) = target.holder()
        && !req.goes_into(&file, facts)
    {
        return Validity::InArchive;
    }
    if req
        .sources
        .iter()
        .any(|source| goes_into_itself(source, target))
    {
        return Validity::IntoSource;
    }
    if req.mode == TransferMode::Move && req.all_in(target) {
        return Validity::SameFolder;
    }
    let Some(facts) = facts else {
        return Validity::Ok;
    };
    if facts.folder.is_err() {
        return Validity::NotAFolder;
    }
    if !facts.writable {
        return Validity::NotWritable;
    }
    // A move on one volume only renames.
    let needs_room = req.mode == TransferMode::Copy || !facts.same_volume;
    match facts.available {
        Some(available) if needs_room && req.file_bytes > available => Validity::NotEnoughSpace {
            need: req.file_bytes,
            available,
        },
        _ => Validity::Ok,
    }
}

/// Whether the folder `target` is `source` or in it: an archive is where its file is.
pub(crate) fn goes_into_itself(source: &VPath, target: &VPath) -> bool {
    target.starts_with(source) || target.outermost().starts_with(source)
}

/// The folders the picker offers for `req`, under their heads: the folder of the other pane
/// (`opposite`), the folders of the open tabs, the `recent` targets (the first
/// [`RECENT_TARGETS`]), and the favorites among `places` (the drives are in the tree). A
/// folder shows once, under the first head that has it, and a head without folders is left
/// out.
pub fn quick_targets(
    req: &PickRequest,
    opposite: &VPath,
    open_tabs: &[VPath],
    recent: &[VPath],
    places: &[Place],
) -> Vec<TargetGroup> {
    grouped(
        req,
        (TargetHead::Opposite, opposite),
        open_tabs,
        recent,
        places,
    )
}

/// The folders the picker offers when it chooses where a job's log goes (PICK-09): the app's
/// folder for logs `log_dir` first, which is chosen when the picker opens, then the folders of
/// the open tabs, the `recent` targets and the favorites among `places`, as
/// [`quick_targets`] gives them.
pub fn log_targets(
    req: &PickRequest,
    log_dir: &VPath,
    open_tabs: &[VPath],
    recent: &[VPath],
    places: &[Place],
) -> Vec<TargetGroup> {
    grouped(
        req,
        (TargetHead::LogFolder, log_dir),
        open_tabs,
        recent,
        places,
    )
}

/// The request of the picker that chooses where a log goes: no items, so any folder can be
/// chosen, and `log_dir`, the app's folder for logs, as the folder they would be in (a worker
/// looks at a target from there).
pub fn log_request(log_dir: VPath) -> PickRequest {
    PickRequest {
        mode: TransferMode::Copy,
        sources: Vec::new(),
        file_bytes: 0,
        folder_count: 0,
        other_count: 0,
        from_dir: log_dir,
        archives: None,
    }
}

/// The heads of the quick targets: `first` (its head and its folder), then the open tabs, the
/// recent targets and the favorites.
fn grouped(
    req: &PickRequest,
    first: (TargetHead, &VPath),
    open_tabs: &[VPath],
    recent: &[VPath],
    places: &[Place],
) -> Vec<TargetGroup> {
    let named = |path: &VPath| (folder_label(path), path.clone());
    let heads: [(TargetHead, Vec<(String, VPath)>); 4] = [
        (first.0, vec![named(first.1)]),
        (TargetHead::Tabs, open_tabs.iter().map(named).collect()),
        (
            TargetHead::Recent,
            recent.iter().take(RECENT_TARGETS).map(named).collect(),
        ),
        (
            TargetHead::Favorites,
            places
                .iter()
                .filter(|place| place.kind.is_favorite())
                .map(|place| (place.label.clone(), place.path.clone()))
                .collect(),
        ),
    ];
    let mut seen: HashSet<VPath> = HashSet::new();
    heads
        .into_iter()
        .filter_map(|(head, folders)| {
            let items: Vec<Target> = folders
                .into_iter()
                // A list of items of many places is no folder: nothing goes into it from here.
                .filter(|(_, path)| !is_gathered(path) && seen.insert(path.clone()))
                .map(|(label, path)| Target {
                    note: short_path(&path.to_string(), NOTE_CHARS),
                    validity: validate(req, &path, None),
                    label,
                    path,
                })
                .collect();
            (!items.is_empty()).then_some(TargetGroup { head, items })
        })
        .collect()
}

/// What the picker chooses a folder for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickPurpose {
    /// The items of its request are copied or moved there.
    Transfer,
    /// The log of the job that left `report` is saved there as `name` (PICK-09; XFER-14's 로그
    /// 저장). The request has no items, and the picker no move/copy toggle and no conflict
    /// policy: a log never goes over a file ([`crate::jobs::save_log`]).
    SaveLog {
        report: SharedReport,
        /// How the job ended and what it worked on, for the picker's summary, in every
        /// language.
        words: Spoken<(String, String)>,
    },
    /// Links of `kind` to the items of its request are made there (PICK-09; OPS-08). Nothing is
    /// copied, so the picker has no move/copy toggle and no conflict policy: a link never goes
    /// over an item, it is numbered.
    Link { kind: LinkKind },
    /// The items of the trash its request names are taken out there, each under the name it
    /// had (휴지통 ▸ 위치를 골라 꺼내기…, NAV-16): `items` as the trash's list showed them. A
    /// restore never replaces anything, so the picker has no move/copy toggle and no conflict
    /// policy: a name that is taken asks.
    Restore { items: Vec<rf_vfs::TrashItem> },
    /// The archives its request names, by their insides, are unpacked there (압축 풀기 ▸ 위치를 골라
    /// 풀기…, ARC-05), each as 알아서 풀기 does it. That never goes over an item, so the picker has no
    /// move/copy toggle and no conflict policy.
    Unpack,
    /// The archive that the window under the picker makes goes there (압축하기…, ARC-03). The request
    /// has no items, and the window's job asks about a name that is taken.
    Pack,
}

/// The picker while it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is a separate fact of the picker, not states of one machine"
)]
pub struct Picker {
    pub purpose: PickPurpose,
    pub request: PickRequest,
    /// The pane the items are in.
    pub origin: usize,
    pub groups: Vec<TargetGroup>,
    /// The folder the items go to, once one is chosen.
    pub target: Option<VPath>,
    /// What a worker found at `target`; `None` until it has told.
    pub facts: Option<TargetFacts>,
    /// The generation of the last look a worker was asked to take at the target. The result
    /// of an earlier one is late, and dropped.
    pub looking: u64,
    /// A path typed into the path field, being looked at: it becomes the target once it is
    /// known to be a folder. Nothing is confirmed meanwhile.
    pub typed: Option<VPath>,
    /// The generation of the look at `typed`, apart from the target's: a refused path leaves
    /// the target's look to come.
    pub typing: u64,
    /// Why the path typed cannot be the target ([`Picker::path_problem`] says it); `None` when
    /// nothing is wrong with it.
    pub path_error: Option<ErrorKind>,
    /// The path field holds text typed into it that is not the target's path: nothing is
    /// confirmed until it is entered and found to be a folder, or another target is chosen.
    pub path_edited: bool,
    /// The text typed into the path field last is blank (the field was cleared): Enter has
    /// no path to look at there.
    pub path_blank: bool,
    /// What the filter of the folder tree holds.
    pub filter: String,
    /// The filter has changed since a target was last chosen: Enter takes the first folder it
    /// finds that can be chosen, rather than confirming.
    pub filter_fresh: bool,
    pub policy: ConflictPolicy,
    /// 링크는 가리키는 것을 복사 (XFER-11): a copy copies what a link points at rather than the
    /// link itself. Off at first. A move never follows links, whatever this says: its box does
    /// not show then ([`Picker::offers_follow_links`]).
    pub follow_links: bool,
    /// The folder 새 폴더 asked for, by its folder and its name: it becomes the target once
    /// its job has made it.
    pub making: Option<(VPath, OsString)>,
    /// The target is the last place a copy or a move went to, which 보기 ▸ 설정 has the picker
    /// start at (PICK-05), and no choice of the user's: when a worker finds that it can take
    /// nothing (it is gone), the picker goes to its first quick target. Any input of the user's
    /// since clears it (a target chosen, a path typed or entered, the filter changed), even while
    /// the look at that place is still out: what the user does is never replaced.
    pub from_last: bool,
}

/// What [`Picker::looked`] did with a worker's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked {
    /// It was late: the picker has looked elsewhere since.
    Stale,
    /// It told about the target.
    Facts,
    /// The typed path is a folder, and the target now.
    Chosen,
    /// The typed path cannot be the target; [`Picker::path_problem`] says why.
    Refused,
}

impl Picker {
    /// The picker of `request` for the items of pane `origin`, offering `groups`, with the
    /// first folder that can be chosen as the target, conflicts asked about, and nothing
    /// looked at yet.
    pub fn new(request: PickRequest, origin: usize, groups: Vec<TargetGroup>) -> Picker {
        let target = groups
            .iter()
            .flat_map(|group| &group.items)
            .find(|item| item.validity.can_choose())
            .map(|item| item.path.clone());
        Picker {
            purpose: PickPurpose::Transfer,
            request,
            origin,
            groups,
            target,
            facts: None,
            looking: 0,
            typed: None,
            typing: 0,
            path_error: None,
            path_edited: false,
            path_blank: false,
            filter: String::new(),
            filter_fresh: false,
            policy: ConflictPolicy::Ask,
            follow_links: false,
            making: None,
            from_last: false,
        }
    }

    /// The picker that chooses where the log of a job goes, for `purpose`, with `request`
    /// ([`log_request`]) and the app's folder for logs as the first of `groups`
    /// ([`log_targets`]), chosen; it was opened from pane `origin`.
    pub fn for_log(
        purpose: PickPurpose,
        request: PickRequest,
        origin: usize,
        groups: Vec<TargetGroup>,
    ) -> Picker {
        Picker::for_purpose(purpose, request, origin, groups)
    }

    /// The picker of `request` for the items of pane `origin`, for `purpose` other than a copy or
    /// a move, with the first folder that can be chosen as the target.
    pub fn for_purpose(
        purpose: PickPurpose,
        request: PickRequest,
        origin: usize,
        groups: Vec<TargetGroup>,
    ) -> Picker {
        Picker {
            purpose,
            ..Picker::new(request, origin, groups)
        }
    }

    /// Why the path typed cannot be the target, in words ([`words::pick_path_error`]); empty when
    /// nothing is wrong with it.
    pub fn path_problem(&self) -> String {
        self.path_error
            .map(words::pick_path_error)
            .unwrap_or_default()
    }

    /// The names of the quick targets' folders in the language of the moment (I18N-01), as
    /// `fresh`, the same quick targets made again, has them: each folder by its path, under
    /// whichever head. What a worker found of them stays. (The heads say what they hold as they
    /// are drawn, [`TargetHead::title`].)
    pub fn relabel(&mut self, fresh: &[TargetGroup]) {
        let labels: Vec<(&VPath, &str)> = fresh
            .iter()
            .flat_map(|group| &group.items)
            .map(|item| (&item.path, item.label.as_str()))
            .collect();
        for item in self.groups.iter_mut().flat_map(|group| &mut group.items) {
            if let Some((_, label)) = labels.iter().find(|(path, _)| **path == item.path) {
                (*label).clone_into(&mut item.label);
            }
        }
    }

    /// Whether it chooses where a log goes, rather than where items go.
    pub fn for_a_log(&self) -> bool {
        matches!(self.purpose, PickPurpose::SaveLog { .. })
    }

    /// Whether it chooses where links go.
    pub fn for_links(&self) -> bool {
        matches!(self.purpose, PickPurpose::Link { .. })
    }

    /// Whether it takes items out of the trash.
    pub fn for_restore(&self) -> bool {
        matches!(self.purpose, PickPurpose::Restore { .. })
    }

    /// Whether it has no move/copy toggle and no conflict policy: a log never goes over a file,
    /// a link and what is unpacked are numbered when their name is taken, and a restore never
    /// replaces anything.
    pub fn without_options(&self) -> bool {
        self.purpose != PickPurpose::Transfer
    }

    /// Whether it can move the items as well as copy them: what is in an archive that takes no
    /// changes comes out as a copy.
    pub fn offers_move(&self) -> bool {
        let known = self.request.archives.as_ref();
        let stays = |file: &VPath| !known.is_some_and(|known| known.contains(file));
        !self.without_options() && !self.request.from_dir.holder().as_ref().is_some_and(stays)
    }

    /// Whether 링크는 가리키는 것을 복사 shows: for a copy of items alone. A move takes the
    /// links as they are, and a log or a link has no such choice.
    pub fn offers_follow_links(&self) -> bool {
        !self.without_options() && self.request.mode == TransferMode::Copy
    }

    /// How the transfer treats links: it follows them only as a copy whose box is on.
    pub fn symlinks(&self) -> SymlinkMode {
        if self.offers_follow_links() && self.follow_links {
            SymlinkMode::Follow
        } else {
            SymlinkMode::CopyLink
        }
    }

    /// The first quick target that can be chosen, as far as is known without looking at it,
    /// other than `not`: where the picker starts by default (the other pane's folder).
    pub fn first_target(&self, not: &VPath) -> Option<VPath> {
        self.targets()
            .find(|item| item.validity.can_choose() && item.path != *not)
            .map(|item| item.path.clone())
    }

    /// The quick targets in the order they show, every head's in turn.
    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.groups.iter().flat_map(|group| &group.items)
    }

    /// Whether the target can take the items, with what is known about it; `None` without a
    /// target. Items of the trash go only to a folder on the volume of the trash that holds
    /// them (`Validity::OtherVolume` once a worker found the target on another one).
    pub fn validity(&self) -> Option<Validity> {
        let target = self.target.as_ref()?;
        let validity = validate(&self.request, target, self.facts.as_ref());
        let other_volume = self.facts.as_ref().is_some_and(|facts| facts.other_volume);
        if self.for_restore() && other_volume && validity.can_choose() {
            return Some(Validity::OtherVolume);
        }
        Some(validity)
    }

    /// Whether the confirm button works: a target that can be chosen, and the path field
    /// showing it (no path typed and not entered, or entered and still being looked at). Items
    /// of the trash go only once a worker has looked at the target, which tells its volume.
    pub fn can_confirm(&self) -> bool {
        !self.path_edited
            && self.typed.is_none()
            && (self.facts.is_some() || !self.for_restore())
            && self.validity().is_some_and(Validity::can_choose)
    }

    /// The quick target `delta` steps from the target among those that can be chosen (an
    /// arrow key): the first one (or with a negative `delta` the last one) when the target is
    /// not among them. `None` when none can be chosen.
    pub fn step(&self, delta: isize) -> Option<VPath> {
        let choosable: Vec<&Target> = self
            .targets()
            .filter(|item| item.validity.can_choose())
            .collect();
        let last = choosable.len().checked_sub(1)?;
        let current = self
            .target
            .as_ref()
            .and_then(|target| choosable.iter().position(|item| item.path == *target));
        let next = match current {
            Some(at) => at.saturating_add_signed(delta).min(last),
            None if delta < 0 => last,
            None => 0,
        };
        Some(choosable[next].path.clone())
    }

    /// Copies or moves from now on, as `mode` says: the quick targets are checked again.
    pub fn set_mode(&mut self, mode: TransferMode) {
        self.request.mode = mode;
        self.check_targets();
    }

    /// The archives that take changes are `known` now: the quick targets are checked again. Nothing
    /// for a picker whose items never go into one.
    pub fn set_archives(&mut self, known: HashSet<VPath>) {
        if self.request.archives.is_some() {
            self.request.archives = Some(known);
            self.check_targets();
        }
    }

    fn check_targets(&mut self) {
        for group in &mut self.groups {
            for item in &mut group.items {
                item.validity = validate(&self.request, &item.path, None);
            }
        }
    }

    /// Makes `path` the target, with nothing known about it yet, and gives the generation of
    /// the look a worker is to take at it. The path field shows it from now on, whatever was
    /// typed there, and the filter's first folder is no longer taken by Enter.
    pub fn choose(&mut self, path: VPath) -> u64 {
        self.from_last = false;
        self.target = Some(path);
        self.facts = None;
        self.typed = None;
        self.path_error = None;
        self.path_edited = false;
        self.filter_fresh = false;
        self.looking = next_generation();
        self.looking
    }

    /// The target is there no more, as its disk is gone: nothing is confirmed until another is chosen. The
    /// result of a look at it is late.
    pub fn lose_target(&mut self) {
        self.target = None;
        self.facts = None;
        self.looking = next_generation();
    }

    /// The path typed into the path field: a worker looks at it before it is chosen. Gives
    /// the generation of that look; the target's own look goes on.
    pub fn type_path(&mut self, path: VPath) -> u64 {
        self.from_last = false;
        self.typed = Some(path);
        self.path_error = None;
        self.typing = next_generation();
        self.typing
    }

    /// The path field now holds `text`, typed but not entered: unless it is the target's path,
    /// nothing is confirmed until it is. A path entered before and still being looked at is
    /// forgotten, and so is why the last one was refused.
    pub fn edit_path(&mut self, text: &str) {
        self.from_last = false;
        self.path_edited = self
            .target
            .as_ref()
            .is_none_or(|target| target.to_string() != text);
        self.path_blank = text.trim().is_empty();
        self.typed = None;
        self.path_error = None;
    }

    /// The filter of the tree now holds `text`.
    pub fn set_filter(&mut self, text: &str) {
        if self.filter != text {
            self.from_last = false;
            text.clone_into(&mut self.filter);
            self.filter_fresh = !text.trim().is_empty();
        }
    }

    /// Takes what a worker found at `path` for the look `generation`: at the target, or at a
    /// typed path, which becomes the target if it is a folder. That one may be another than was
    /// typed: a path that goes on into an archive is a place in it.
    pub fn looked(&mut self, generation: u64, path: &VPath, facts: TargetFacts) -> Looked {
        if generation == self.typing && self.typed.is_some() {
            self.typed = None;
            return match facts.folder {
                Ok(()) => {
                    self.from_last = false;
                    self.target = Some(path.clone());
                    self.facts = Some(facts);
                    // A look at the target before is of no use any more.
                    self.looking = generation;
                    self.path_edited = false;
                    self.filter_fresh = false;
                    Looked::Chosen
                }
                Err(kind) => {
                    self.path_error = Some(kind);
                    Looked::Refused
                }
            };
        }
        if generation != self.looking || self.target.is_none() {
            return Looked::Stale;
        }
        self.target = Some(path.clone());
        self.facts = Some(facts);
        Looked::Facts
    }

    /// The transfer the confirm button submits, with the conflict policy chosen and links
    /// followed or not ([`Picker::symlinks`]); `None` without a target. What it does about errors and
    /// what it checks are the defaults: the state sets those of 보기 ▸ 설정 as it submits the job.
    pub fn spec(&self) -> Option<rf_core::Result<TransferSpec>> {
        let target = self.target.as_ref()?;
        Some(TransferSpec::into_dir(
            self.request.mode,
            &self.request.going_to(target),
            target,
            TransferOptions {
                conflict: self.policy,
                symlinks: self.symlinks(),
                ..TransferOptions::default()
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::PlaceKind;

    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;

    fn folder(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    /// `base` with `names` below it.
    fn under(base: &VPath, names: &[&str]) -> VPath {
        names.iter().fold(base.clone(), |path, name| {
            path.join(name).expect("a plain name")
        })
    }

    /// A request for the folder `docs` and the file `x.txt` of the folder `a`.
    fn request(mode: TransferMode) -> PickRequest {
        let a = folder("a");
        PickRequest {
            mode,
            sources: vec![under(&a, &["docs"]), under(&a, &["x.txt"])],
            file_bytes: 2 * MB,
            folder_count: 1,
            other_count: 0,
            from_dir: a,
            archives: None,
        }
    }

    fn facts(available: Option<u64>, same_volume: bool) -> TargetFacts {
        TargetFacts {
            folder: Ok(()),
            writable: true,
            available,
            same_volume,
            other_volume: false,
        }
    }

    fn favorite(label: &str, path: &VPath) -> Place {
        Place {
            label: label.to_owned(),
            path: path.clone(),
            kind: PlaceKind::Favorite(rf_platform::KnownFolder::Home),
            space: None,
            ejects: None,
        }
    }

    /// The groups as `(title, [label, …])`, a target that cannot be chosen marked with `-`.
    fn shown(groups: &[TargetGroup]) -> Vec<(String, Vec<String>)> {
        groups
            .iter()
            .map(|group| {
                let labels = group
                    .items
                    .iter()
                    .map(|item| {
                        let mark = if item.validity.can_choose() { "" } else { "-" };
                        format!("{mark}{}", item.label)
                    })
                    .collect();
                (group.head.title().to_owned(), labels)
            })
            .collect()
    }

    fn group(title: &str, labels: &[&str]) -> (String, Vec<String>) {
        (
            title.to_owned(),
            labels.iter().map(|&label| label.to_owned()).collect(),
        )
    }

    /// A pane or a tab that shows a collection is no folder to offer.
    #[test]
    fn a_collection_is_no_quick_target() {
        let req = request(TransferMode::Copy);
        let kept = crate::collections::collection_path("여행");
        let tabs = [kept.clone(), folder("b")];
        let groups = quick_targets(&req, &kept, &tabs, &[], &[]);
        assert_eq!(shown(&groups), [group("열린 탭", &["b"])]);
        let picker = Picker::new(req, 0, groups);
        assert_eq!(picker.target, Some(folder("b")));
    }

    /// The picker's heads and folder names follow a change of the language (I18N-01): the heads
    /// say what they hold as they are drawn, and the folders take their names from the same
    /// quick targets made in it, each by its path; what a worker found of them, and the target,
    /// stay.
    #[test]
    fn the_picker_takes_its_heads_and_names_again() {
        use crate::i18n::{Lang, Localizer, speaking};

        let english = Localizer::new(Lang::En);
        let req = request(TransferMode::Copy);
        let (b, home) = (folder("b"), folder("home"));
        let groups = |label: &str| {
            quick_targets(
                &req,
                &b,
                std::slice::from_ref(&b),
                &[],
                &[favorite(label, &home)],
            )
        };
        let mut picker = Picker::new(req.clone(), 0, groups("홈"));
        picker.groups[0].items[0].validity = Validity::NotWritable;
        let target = picker.target.clone();
        assert_eq!(
            shown(&picker.groups),
            [group("반대편 패널", &["b"]), group("즐겨찾기", &["홈"])]
        );
        let fresh = speaking(Lang::En, || groups("Home"));
        picker.relabel(&fresh);
        let heads = [
            english.text("pick-opposite", &[]),
            english.text("pick-favorites", &[]),
        ];
        assert_eq!(
            speaking(Lang::En, || shown(&picker.groups)),
            [group(&heads[0], &["b"]), group(&heads[1], &["Home"])]
        );
        assert_eq!(picker.groups[0].items[0].validity, Validity::NotWritable);
        assert_eq!(picker.target, target);
    }

    /// Each head of the picker says what its group holds, whichever groups have folders: when
    /// the quick targets made again in another language have a group the picker lacks (or lack
    /// one it has), no head moves onto another group, and each folder takes its name by its path.
    #[test]
    fn each_head_says_what_its_group_holds_in_a_new_language() {
        use crate::i18n::{Lang, Localizer, speaking};

        let english = Localizer::new(Lang::En);
        let heads =
            ["pick-opposite", "pick-tabs", "pick-favorites"].map(|key| english.text(key, &[]));
        let req = request(TransferMode::Copy);
        let (b, c, home) = (folder("b"), folder("c"), folder("home"));
        let groups = |tabs: &[VPath], label: &str| {
            quick_targets(&req, &b, tabs, &[], &[favorite(label, &home)])
        };
        // The open tabs show the opposite pane's folder alone: no group of theirs.
        let mut picker = Picker::new(req.clone(), 0, groups(std::slice::from_ref(&b), "홈"));
        assert_eq!(
            shown(&picker.groups),
            [group("반대편 패널", &["b"]), group("즐겨찾기", &["홈"])]
        );
        let fresh = speaking(Lang::En, || groups(&[b.clone(), c.clone()], "Home"));
        assert_eq!(fresh.len(), 3);
        picker.relabel(&fresh);
        assert_eq!(
            speaking(Lang::En, || shown(&picker.groups)),
            [group(&heads[0], &["b"]), group(&heads[2], &["Home"])]
        );
        // And the other way round.
        let mut picker = Picker::new(req.clone(), 0, groups(std::slice::from_ref(&c), "홈"));
        let fresh = speaking(Lang::En, || groups(&[], "Home"));
        assert_eq!(fresh.len(), 2);
        picker.relabel(&fresh);
        assert_eq!(
            speaking(Lang::En, || shown(&picker.groups)),
            [
                group(&heads[0], &["b"]),
                group(&heads[1], &["c"]),
                group(&heads[2], &["Home"])
            ]
        );
    }

    #[test]
    fn pick_rejects_source_and_descendants() {
        let a = folder("a");
        let docs = under(&a, &["docs"]);
        for mode in [TransferMode::Move, TransferMode::Copy] {
            let req = request(mode);
            // An item itself, and every folder inside it, however deep.
            for target in [
                docs.clone(),
                under(&docs, &["sub"]),
                under(&docs, &["sub", "deeper"]),
            ] {
                assert_eq!(validate(&req, &target, None), Validity::IntoSource);
                // What a worker found changes nothing.
                assert_eq!(
                    validate(&req, &target, Some(&facts(Some(GB), true))),
                    Validity::IntoSource
                );
            }
            // A folder whose name only starts the same is another folder.
            assert_eq!(validate(&req, &under(&a, &["docs2"]), None), Validity::Ok);
            assert!(!Validity::IntoSource.can_choose());
        }

        // A tab inside a folder that moves is offered, but cannot be chosen, and is not the
        // default.
        let req = request(TransferMode::Move);
        let inside = under(&docs, &["sub"]);
        let groups = quick_targets(&req, &inside, &[folder("b")], &[], &[]);
        assert_eq!(
            shown(&groups),
            [group("반대편 패널", &["-sub"]), group("열린 탭", &["b"])]
        );
        assert_eq!(groups[0].items[0].validity, Validity::IntoSource);
        let picker = Picker::new(req, 0, groups);
        assert_eq!(picker.target, Some(folder("b")));
    }

    #[test]
    fn move_to_same_folder_is_rejected_copy_is_allowed() {
        let a = folder("a");
        let moving = request(TransferMode::Move);
        let copying = request(TransferMode::Copy);
        assert_eq!(validate(&moving, &a, None), Validity::SameFolder);
        assert!(!Validity::SameFolder.can_choose());
        // A copy into the folder the items are in makes copies beside them.
        assert_eq!(validate(&copying, &a, None), Validity::Ok);

        // A path that is no folder cannot be chosen once a worker has looked.
        let b = folder("b");
        let gone = TargetFacts {
            folder: Err(ErrorKind::NotFound),
            ..facts(None, false)
        };
        assert_eq!(validate(&copying, &b, Some(&gone)), Validity::NotAFolder);
        assert!(!Validity::NotAFolder.can_choose());

        // A read-only location and too little room only warn.
        let read_only = TargetFacts {
            writable: false,
            ..facts(Some(GB), false)
        };
        assert_eq!(
            validate(&copying, &b, Some(&read_only)),
            Validity::NotWritable
        );
        let full = facts(Some(MB), false);
        let too_little = Validity::NotEnoughSpace {
            need: 2 * MB,
            available: MB,
        };
        assert_eq!(validate(&copying, &b, Some(&full)), too_little);
        assert!(Validity::NotWritable.can_choose() && too_little.can_choose());
        // A move to another volume needs the room too; on the same volume it only renames.
        assert_eq!(validate(&moving, &b, Some(&full)), too_little);
        assert_eq!(
            validate(&moving, &b, Some(&facts(Some(MB), true))),
            Validity::Ok
        );
        // Room that is not known is no warning.
        assert_eq!(
            validate(&copying, &b, Some(&facts(None, false))),
            Validity::Ok
        );

        // The mode can change while the picker shows: the folder of the items becomes a
        // target of a copy, and stops being one of a move.
        let groups = quick_targets(&moving, &b, std::slice::from_ref(&a), &[], &[]);
        let mut picker = Picker::new(moving, 0, groups);
        assert_eq!(picker.groups[1].items[0].validity, Validity::SameFolder);
        picker.set_mode(TransferMode::Copy);
        assert_eq!(picker.groups[1].items[0].validity, Validity::Ok);
        picker.choose(a.clone());
        assert!(picker.can_confirm());
        picker.set_mode(TransferMode::Move);
        assert_eq!(picker.validity(), Some(Validity::SameFolder));
        assert!(!picker.can_confirm());
    }

    #[test]
    fn opposite_pane_comes_first_and_is_default() {
        let req = request(TransferMode::Copy);
        let (b, c, home) = (folder("b"), folder("c"), folder("home"));
        let docs = under(&home, &["문서"]);
        let drive = Place {
            kind: PlaceKind::Drive,
            ..favorite("시스템 디스크", &folder("drive"))
        };
        let groups = quick_targets(
            &req,
            &b,
            &[folder("a"), c.clone()],
            &[under(&c, &["백업"])],
            &[favorite("홈", &home), favorite("문서", &docs), drive],
        );
        // The drives are in the tree, not among the quick targets.
        assert_eq!(
            shown(&groups),
            [
                group("반대편 패널", &["b"]),
                group("열린 탭", &["a", "c"]),
                group("최근 위치", &["백업"]),
                group("즐겨찾기", &["홈", "문서"]),
            ]
        );
        // Each shows its path under its name, the middle of a long one left out (the
        // temporary folder's path is long on macOS).
        let note = &groups[3].items[1].note;
        assert_eq!(*note, short_path(&docs.to_string(), NOTE_CHARS));
        assert!(note.ends_with("문서"), "{note}");
        let picker = Picker::new(req, 1, groups);
        assert_eq!(picker.target, Some(b));
        assert_eq!(picker.origin, 1);
        assert_eq!(picker.policy, ConflictPolicy::Ask);
        assert_eq!(picker.validity(), Some(Validity::Ok));
        assert!(picker.can_confirm());

        // A move whose other pane shows the items' own folder starts at the next folder that
        // can take them.
        let a = folder("a");
        let req = request(TransferMode::Move);
        let groups = quick_targets(&req, &a, std::slice::from_ref(&c), &[], &[]);
        assert_eq!(
            shown(&groups),
            [group("반대편 패널", &["-a"]), group("열린 탭", &["c"])]
        );
        assert_eq!(Picker::new(req, 0, groups).target, Some(c));

        // Nothing to choose: no target, and nothing to confirm.
        let req = request(TransferMode::Move);
        let groups = quick_targets(&req, &a, &[], &[], &[]);
        let picker = Picker::new(req, 0, groups);
        assert_eq!(picker.target, None);
        assert_eq!(picker.validity(), None);
        assert!(!picker.can_confirm());
        assert!(picker.spec().is_none());
    }

    #[test]
    fn duplicates_are_removed() {
        let req = request(TransferMode::Copy);
        let (b, c, d) = (folder("b"), folder("c"), folder("d"));
        let recent: Vec<VPath> = (0..14).map(|i| folder(&format!("r{i}"))).collect();
        let mut with_repeats = vec![c.clone(), d.clone(), b.clone()];
        with_repeats.extend(recent.iter().cloned());
        let groups = quick_targets(
            &req,
            &b,
            &[b.clone(), c.clone(), c.clone()],
            &with_repeats,
            &[favorite("D", &d), favorite("E", &folder("e"))],
        );
        // Each folder once, under the first head that has it; the ten most recent targets
        // only, a repeated one counting among them.
        let mut recent_labels = vec!["d".to_owned()];
        recent_labels.extend((0..7).map(|i| format!("r{i}")));
        let recent_labels: Vec<&str> = recent_labels.iter().map(String::as_str).collect();
        assert_eq!(
            shown(&groups),
            [
                group("반대편 패널", &["b"]),
                group("열린 탭", &["c"]),
                group("최근 위치", &recent_labels),
                group("즐겨찾기", &["E"]),
            ]
        );
        let paths: Vec<&VPath> = groups
            .iter()
            .flat_map(|group| &group.items)
            .map(|item| &item.path)
            .collect();
        let unique: HashSet<&VPath> = paths.iter().copied().collect();
        assert_eq!(unique.len(), paths.len());
    }

    #[test]
    fn summary_counts_files_and_folders() {
        let a = folder("a");
        let files = PickRequest {
            mode: TransferMode::Move,
            sources: vec![
                under(&a, &["1.txt"]),
                under(&a, &["2.txt"]),
                under(&a, &["3.txt"]),
            ],
            file_bytes: 1_288_490_189,
            folder_count: 0,
            other_count: 0,
            from_dir: a.clone(),
            archives: None,
        };
        assert_eq!(summary(&files), "항목 3개 · 1.2 GB");
        let mixed = PickRequest {
            file_bytes: 1_258_291,
            folder_count: 1,
            ..files.clone()
        };
        assert_eq!(mixed.file_count(), 2);
        assert_eq!(summary(&mixed), "항목 3개 · 파일 1.2 MB와 폴더 1개");
        let folders = PickRequest {
            sources: vec![under(&a, &["x"]), under(&a, &["y"])],
            file_bytes: 0,
            folder_count: 2,
            ..files.clone()
        };
        assert_eq!(summary(&folders), "항목 2개 · 폴더 2개");
        // A link moves as a link: it is an item, with no size of its own.
        let link = PickRequest {
            sources: vec![under(&a, &["latest"])],
            file_bytes: 0,
            folder_count: 0,
            other_count: 1,
            ..folders.clone()
        };
        assert_eq!(link.file_count(), 0);
        assert_eq!(summary(&link), "항목 1개");
        let with_link = PickRequest {
            sources: vec![under(&a, &["latest"]), under(&a, &["x"])],
            file_bytes: 0,
            folder_count: 1,
            other_count: 1,
            ..folders
        };
        assert_eq!(summary(&with_link), "항목 2개 · 폴더 1개");
    }

    #[test]
    fn arrows_move_among_the_targets_that_can_be_chosen() {
        let a = folder("a");
        let docs = under(&a, &["docs"]);
        let (b, c) = (folder("b"), folder("c"));
        let req = request(TransferMode::Move);
        let groups = quick_targets(&req, &b, &[a, under(&docs, &["sub"]), c.clone()], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        assert_eq!(picker.target, Some(b.clone()));
        // The items' folder and the folder inside an item are passed over.
        assert_eq!(picker.step(1), Some(c.clone()));
        picker.choose(c.clone());
        assert_eq!(picker.step(1), Some(c.clone()));
        assert_eq!(picker.step(-1), Some(b.clone()));
        assert_eq!(picker.step(-5), Some(b.clone()));
        // From a target chosen elsewhere (the tree, a typed path), down starts at the first
        // and up at the last.
        picker.choose(folder("elsewhere"));
        assert_eq!(picker.step(1), Some(b));
        assert_eq!(picker.step(-1), Some(c));
    }

    #[test]
    fn late_looks_are_dropped_and_typed_paths_wait_for_theirs() {
        let req = request(TransferMode::Copy);
        let (b, c) = (folder("b"), folder("c"));
        let groups = quick_targets(&req, &b, &[], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        let first = picker.choose(b.clone());
        let second = picker.choose(c.clone());
        assert_ne!(first, second);
        // The look at `b` comes after `c` was chosen: it says nothing about `c`.
        assert_eq!(
            picker.looked(first, &b, facts(Some(MB), false)),
            Looked::Stale
        );
        assert_eq!(picker.facts, None);
        assert_eq!(
            picker.looked(second, &c, facts(Some(MB), false)),
            Looked::Facts
        );
        assert_eq!(
            picker.validity(),
            Some(Validity::NotEnoughSpace {
                need: 2 * MB,
                available: MB
            })
        );
        assert!(picker.can_confirm());

        // A typed path that is no folder stays out, and says why.
        let file = folder("notes.txt");
        let look = picker.type_path(file.clone());
        let not_a_folder = TargetFacts {
            folder: Err(ErrorKind::NotADirectory),
            ..facts(None, false)
        };
        assert_eq!(picker.looked(look, &file, not_a_folder), Looked::Refused);
        assert_eq!(picker.target, Some(c.clone()));
        assert_eq!(picker.path_problem(), "폴더가 아닙니다");
        // One that is a folder becomes the target, with what was found there.
        let d = folder("d");
        let look = picker.type_path(d.clone());
        assert_eq!(picker.path_problem(), "");
        assert_eq!(
            picker.looked(look, &d, facts(Some(GB), false)),
            Looked::Chosen
        );
        assert_eq!(picker.target, Some(d));
        assert_eq!(picker.validity(), Some(Validity::Ok));
        // A typed path whose look is overtaken by a click is forgotten.
        let look = picker.type_path(folder("e"));
        picker.choose(b.clone());
        assert_eq!(
            picker.looked(look, &folder("e"), facts(None, false)),
            Looked::Stale
        );
        assert_eq!(picker.target, Some(b));
    }

    #[test]
    fn nothing_is_confirmed_while_the_path_field_says_otherwise() {
        let req = request(TransferMode::Move);
        let (b, c) = (folder("b"), folder("c"));
        let groups = quick_targets(&req, &b, &[], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        assert!(picker.can_confirm());
        // Text typed into the field and not entered: the button would not go where the field
        // says.
        picker.edit_path(&c.to_string());
        assert!(picker.path_edited);
        assert!(!picker.can_confirm());
        // Typed back to the target's own path, it says the target again.
        picker.edit_path(&b.to_string());
        assert!(!picker.path_edited && picker.can_confirm());
        // Entered: nothing is confirmed until the worker has looked.
        picker.edit_path(&c.to_string());
        let look = picker.type_path(c.clone());
        assert!(!picker.can_confirm());
        assert_eq!(picker.looked(look, &c, facts(None, false)), Looked::Chosen);
        assert!(!picker.path_edited && picker.can_confirm());
        assert_eq!(picker.target, Some(c.clone()));

        // A path refused keeps the field's text, and the button off, until another target is
        // chosen.
        let file = folder("notes.txt");
        picker.edit_path(&file.to_string());
        let look = picker.type_path(file.clone());
        let not_a_folder = TargetFacts {
            folder: Err(ErrorKind::NotADirectory),
            ..facts(None, false)
        };
        assert_eq!(picker.looked(look, &file, not_a_folder), Looked::Refused);
        assert!(picker.path_edited && !picker.can_confirm());
        picker.choose(b);
        assert!(!picker.path_edited && picker.can_confirm());
        // Editing again forgets a look on its way: its result cannot change the target.
        picker.edit_path(&c.to_string());
        let look = picker.type_path(c.clone());
        picker.edit_path(&folder("elsewhere").to_string());
        assert_eq!(picker.looked(look, &c, facts(None, false)), Looked::Stale);
        assert_eq!(picker.target, Some(folder("b")));
        assert!(!picker.can_confirm());
    }

    #[test]
    fn a_typed_look_leaves_the_targets_look_alone() {
        let req = request(TransferMode::Copy);
        let b = folder("b");
        let groups = quick_targets(&req, &b, &[], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        let target_look = picker.choose(b.clone());
        // A path is typed and refused while the target's look is on its way: the target's
        // look still tells about the target.
        let file = folder("notes.txt");
        picker.edit_path(&file.to_string());
        let typed_look = picker.type_path(file.clone());
        let not_a_folder = TargetFacts {
            folder: Err(ErrorKind::NotADirectory),
            ..facts(None, false)
        };
        assert_eq!(
            picker.looked(typed_look, &file, not_a_folder),
            Looked::Refused
        );
        assert_eq!(
            picker.looked(target_look, &b, facts(Some(MB), false)),
            Looked::Facts
        );
        assert_eq!(
            picker.validity(),
            Some(Validity::NotEnoughSpace {
                need: 2 * MB,
                available: MB
            })
        );
    }

    #[test]
    fn the_spec_carries_the_chosen_policy() {
        let req = request(TransferMode::Move);
        let b = folder("b");
        let groups = quick_targets(&req, &b, &[], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        picker.policy = POLICIES[3];
        let spec = picker.spec().expect("a target").expect("a transfer");
        assert_eq!(spec.mode, TransferMode::Move);
        assert_eq!(spec.options.conflict, ConflictPolicy::AutoRename);
        assert_eq!(spec.items.len(), 2);
        assert_eq!(spec.items[0].target, under(&b, &["docs"]));
    }

    #[test]
    fn the_picker_offers_every_conflict_policy_of_the_engine() {
        // The four of the first demos keep their places; the two conditional ones follow.
        assert_eq!(
            POLICIES,
            [
                ConflictPolicy::Ask,
                ConflictPolicy::Overwrite,
                ConflictPolicy::Skip,
                ConflictPolicy::AutoRename,
                ConflictPolicy::OverwriteIfNewer,
                ConflictPolicy::OverwriteIfSizeDiffers,
            ]
        );
        // Each one reaches the engine as it is.
        let req = request(TransferMode::Copy);
        let b = folder("b");
        let groups = quick_targets(&req, &b, &[], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        for policy in POLICIES {
            picker.policy = policy;
            let spec = picker.spec().expect("a target").expect("a transfer");
            assert_eq!(spec.options.conflict, policy);
        }
        // The ones that may replace a file, always or by their condition, and the others.
        let replacing: Vec<ConflictPolicy> =
            POLICIES.into_iter().filter(|p| overwrites(*p)).collect();
        assert_eq!(
            replacing,
            [
                ConflictPolicy::Overwrite,
                ConflictPolicy::OverwriteIfNewer,
                ConflictPolicy::OverwriteIfSizeDiffers,
            ]
        );
    }

    #[test]
    fn only_a_copy_follows_links_and_only_when_asked() {
        let b = folder("b");
        let req = request(TransferMode::Copy);
        let groups = quick_targets(&req, &b, &[], &[], &[]);
        let mut picker = Picker::new(req, 0, groups);
        let symlinks = |picker: &Picker| {
            let spec = picker.spec().expect("a target").expect("a transfer");
            spec.options.symlinks
        };
        // Off at first: a link is copied as a link.
        assert!(picker.offers_follow_links() && !picker.follow_links);
        assert_eq!(symlinks(&picker), SymlinkMode::CopyLink);
        picker.follow_links = true;
        assert_eq!(symlinks(&picker), SymlinkMode::Follow);
        // A move has no such box, and takes the links as they are whatever the box said.
        picker.set_mode(TransferMode::Move);
        assert!(!picker.offers_follow_links());
        assert_eq!(symlinks(&picker), SymlinkMode::CopyLink);
        // Back to a copy, the box is as it was left.
        picker.set_mode(TransferMode::Copy);
        assert_eq!(symlinks(&picker), SymlinkMode::Follow);

        // The picker of a log or of links offers none.
        let links = Picker::for_purpose(
            PickPurpose::Link {
                kind: LinkKind::Symlink,
            },
            request(TransferMode::Copy),
            0,
            Vec::new(),
        );
        assert!(!links.offers_follow_links());
    }
}
