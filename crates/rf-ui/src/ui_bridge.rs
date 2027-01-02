//! What the Slint screens are given: the row models of a file list and of the folder trees,
//! the conversions from the panes' state, the address bar's lists, the dialogs, the
//! destination picker and the properties window to Slint structs, the payload of a drag of
//! rows, the keys the toolbar and the menus show, the words of every window ([`speak`]), and
//! [`post`], which brings a worker thread's result back to the UI thread.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use i_slint_core::graphics::{GradientStop, LinearGradientBrush};
use jiff::tz::TimeZone;
use rf_core::{Attributes, Cloud, Entry, EntryKind, ErrorKind, Missing, Os, Tag, TagColor, VPath};
use rf_jobs::TransferMode;
use rf_platform::dnd::{DragMods, DropEffect};
use rf_platform::shell::{Owner, WindowPoint};
use rf_preview::media::MediaKind;
use rf_vfs::{PackFormat, SortKey, SortOrder, Strength};
use slint::language::DragAction;
use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::keyboard::ModifiersState;
use slint::{
    ComponentHandle, DataTransfer, Model, ModelNotify, ModelRc, ModelTracker, PhysicalSize,
    SetRenderingNotifierError, SharedString, VecModel,
};

use crate::controller::{self, Controller};
use crate::convert::{ConvertAsk, ConvertDraft, ConvertField};
use crate::dialogs::{
    Confirm, ConflictChoice, ConflictQuestion, Counting, ErrorChoice, ErrorQuestion, Failures,
    Modal, NameCheck, NameDialog, PasswordDialog, PasswordFor, PatternDialog, PreflightQuestion,
    Recovery, SearchDialog,
};
use crate::facts::Known;
use crate::format::{
    attribute_letters, file_extension, file_icon, folder_label, format_moment, format_play_time,
    format_size, format_time_in, kind_label, place_label, place_text, short_path, shown_name,
};
use crate::gathered::{Gathered, away_folder, gathered_at, is_gathered};
use crate::hashing::Algorithm;
use crate::history::{HISTORY_KEY_MENU, HISTORY_MENU, Way};
use crate::i18n::{self, Localizer};
use crate::icons::{self, IconOf, IconShelf, IconWant, Whereabouts};
use crate::jobs::{JobRow, RecentRow, speed_points};
use crate::keys::{
    self, Command, CompareKey, DupsKey, PanelKey, PdfKey, QuickLookKey, TextKey, UsageKey,
    ViewerKey,
};
use crate::light::hue::Hue;
use crate::marks::{Rows, ShownLines, Tones};
use crate::own_theme;
use crate::pack::{PackDraft, PackField, Split};
use crate::pane::{Asked, Deep, Flat, LoadStatus, Pane, Row, Tab, TabPlace, Worn, ancestors};
use crate::pick::{POLICIES, PickPurpose, PickRequest, Picker, overwrites, validate};
use crate::places::{Place, PlaceKind, recent_slot, worn_slot};
use crate::preview::{DocumentPreview, Drawer, FontPreview, PreviewContent};
use crate::properties::{self, Properties, Verdict};
use crate::search::{SearchError, SearchField, SearchKind, SearchLabel};
use crate::selection::Selection;
use crate::settings::{DragDefault, FilterBy, FontScale, OpenIn};
use crate::state::drop_rule::DropChoice;
use crate::state::{
    AppState, Column, Completion, DropSpot, HistoryView, LEFT, LabelNames, LinkFacts, MenuFacts,
    Names, PLAYER_STEP, PathForm, PlayerShown, PreviewShown, RIGHT, RecentAt, SelectState, Spread,
    TagForm, ViewMode, WornChip,
};
use crate::stickers::past::Said;
use crate::stickers::{Label, Stickers, Wears};
use crate::theme::{self, Colors, Fonts, IconStyle, LightTokens, Rgba, Sizes, Tokens};
use crate::tree::{NodeId, Tree, TreeRowData};
use crate::windows::WindowId;
use crate::words;
use crate::{
    ColumnView, CompareKeys, CompareWindow, ConfirmView, ConflictView, ConvertView, Crumb,
    DialogKind, DragPointer, DropAt, DropPlace, DupsKeys, DupsWindow, ErrorView, FactRow, FileRow,
    FilterChip, FolderMenuRow, FolderMenuView, HashRowView, HistoryRowView, ItemMenu, JobGraph,
    JobRowView, JobTray, JobWindow, LabelNamesView, LinkEntry, MainWindow, MessageView, NameView,
    NoticeWindow, PackView, PaneView, PasswordView, PatternView, PdfKeys, PdfWindow, PhotoKeys,
    PhotoWindow, PickTarget, PickView, PlaceFit, PlayerView, PreflightView, PreviewKind,
    PreviewView, PropertiesView, RecentRowView, RecoveryView, RowKind, SearchView, SectionHead,
    Shortcuts, TabItem, TagChipView, TagsView, TextKeys, TextWindow, Theme, Tr, TrashView, TreeRow,
    UsageKeys, UsageWindow, VisitEntry,
};

mod ai;
mod sizes;

pub use ai::{
    SentLines, ai_grade, ai_send_head, ai_service, ai_stop_after, ai_view, trouble_buttons,
};
use sizes::RowSizes;

/// What separates the parts of a pane's status line in `PaneView.status`:
/// the window picks as many of them as the pane's width takes ([`fit_status`]).
pub const STATUS_SEPARATOR: &str = "\n";

/// The status line of `joined` (the parts of `PaneView.status`, apart by
/// [`STATUS_SEPARATOR`]) for a pane `cells` wide ([`words::fit_status`]).
pub fn fit_status(joined: &str, cells: i32) -> String {
    let parts: Vec<&str> = joined.split(STATUS_SEPARATOR).collect();
    words::fit_status(&parts, usize::try_from(cells).unwrap_or(0))
}

/// How many characters the folder of a conflict card shows, and the folder in its sentence;
/// the middle of a longer path is left out, so that its end stays in view.
const CARD_PLACE_CHARS: usize = 36;
const SENTENCE_PLACE_CHARS: usize = 48;
/// How many characters the folder beside a folder the picker's filter found shows.
const FOUND_PLACE_CHARS: usize = 40;
/// How many of its first lines the window of failed items, and the pre-flight window, lay out
/// to fit their lists to them: enough to fill a list of 360px even when each takes one text
/// line (32px).
const MEASURED_LINES: usize = 12;
/// How many names of the items the picker shows before "외 N개".
const PICK_CHIPS: usize = 3;

/// Runs `f` with the controller on the UI thread, from any thread, and returns at once. Once
/// the window has closed nothing runs and `f` is dropped.
pub fn post(id: WindowId, f: impl FnOnce(&Controller) + Send + 'static) {
    // An error means the event loop has ended; there is no window left to update.
    let _ = slint::invoke_from_event_loop(move || {
        controller::with(id, f);
    });
}

/// The strip above the trash's list that `tab` shows: none in a folder, before the first listing,
/// and above the reason why the trash could not be read.
fn trash_strip(tab: &Tab) -> TrashView {
    match tab.trash_sum() {
        Some(sum) if !matches!(tab.status(), LoadStatus::Failed(_)) => TrashView {
            shows: true,
            note: words::trash_note(sum).into(),
            empty: sum.items == 0,
            restores: sum.restorable > 0,
        },
        _ => TrashView::default(),
    }
}

/// The models one pane's view keeps between redraws, so that the screen is told only what
/// changed.
#[derive(Default)]
pub struct PaneModels {
    rows: Rc<FileRows>,
    tabs: Rc<VecModel<TabItem>>,
    crumbs: Rc<VecModel<Crumb>>,
    completions: Rc<VecModel<FolderMenuRow>>,
    /// The columns of 자세히 after the name, and which columns show by number.
    columns: Rc<VecModel<ColumnView>>,
    shows: Rc<VecModel<bool>>,
    /// What the labels are called.
    stickers: RefCell<Arc<Stickers>>,
}

impl fmt::Debug for PaneModels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaneModels")
            .field("rows", &self.rows.row_count())
            .field("tabs", &self.tabs.row_count())
            .finish_non_exhaustive()
    }
}

impl PaneModels {
    /// Shows the dates in `tz` from now on ([`FileRows::set_time_zone`]).
    pub fn set_time_zone(&self, tz: TimeZone) {
        self.rows.set_time_zone(tz);
    }

    /// The items show how large they are as bars, or not ([`FileRows::show_bars`]).
    pub fn show_bars(&self, shown: bool) {
        self.rows.show_bars(shown);
    }

    /// Shows what the tab `tab` of the pane knows of the sizes of its folders by now, in the rows on screen.
    pub fn show_sums(&self, tab: &Tab) {
        self.rows.follow_sizes(tab);
        self.rows.tell_sizes();
    }

    /// Shows the extensions of the files' names or not ([`FileRows::set_show_extensions`]).
    pub fn set_show_extensions(&self, show: bool) {
        self.rows.set_show_extensions(show);
    }

    /// Marks the names whose letters are split, or not ([`FileRows::set_mark_split_names`]).
    pub fn set_mark_split_names(&self, mark: bool) {
        self.rows.set_mark_split_names(mark);
    }

    /// Shows `image` as the thumbnail of the file at `path`, asked for at `size` pixels, while
    /// the pane shows its folder ([`FileRows::set_thumb`]); `row` is where the file was.
    pub fn set_thumb(
        &self,
        row: Option<usize>,
        path: &Path,
        stamp: ThumbStamp,
        image: slint::Image,
    ) {
        self.rows.set_thumb(row, path, stamp, image);
    }

    /// Whether the file at `path` shows its thumbnail for `stamp`.
    pub fn has_thumb(&self, path: &Path, stamp: ThumbStamp) -> bool {
        self.rows.has_thumb(path, stamp)
    }

    /// Shows the icons of `shelf` from now on ([`crate::icons`]).
    pub fn set_icons(&self, shelf: Rc<IconShelf>) {
        self.rows.set_icons(shelf);
    }

    /// The setting of the system's icons changed: every row is drawn again.
    pub fn icons_turned(&self) {
        self.rows.notify.reset();
    }

    /// The icons are those of a view of `mode` at the screen's `scale` from now on.
    pub fn fit_icons(&self, mode: ViewMode, scale: f32) {
        self.rows.fit_icons(mode, scale);
    }

    /// The icons `of` came: the rows on screen that show them are drawn again.
    pub fn tell_icons(&self, of: &HashSet<IconOf>) {
        self.rows.tell_icons(of);
    }

    /// The icons that the rows on screen lack.
    pub fn icon_wants(&self) -> Vec<IconWant> {
        self.rows.icon_wants()
    }

    /// The rows `first..=last` are on screen ([`FileRows::set_on_screen`]).
    pub fn set_on_screen(&self, first: usize, last: usize) {
        self.rows.set_on_screen(first, last);
    }

    /// Shows each kind's icon again in the place of every thumbnail.
    pub fn clear_thumbs(&self) {
        self.rows.clear_thumbs();
    }

    /// The language changed (I18N-01): the rows are made again, with their words in the new
    /// one ([`FileRows::reword`]). The other models are made at each [`PaneModels::view`].
    pub fn reword(&self) {
        self.rows.reword();
    }

    /// Shows the rows named `names` dimmed from the next [`PaneModels::view`] on: the items cut
    /// to the clipboard ([`FileRows::set_cut`]).
    pub fn set_cut(&self, names: HashSet<OsString>) {
        self.rows.set_cut(names);
    }

    /// Gives the rows of 내 PC the space of the drives among `places`, the sidebar's, while the
    /// pane shows `folder` (none elsewhere): [`FileRows::set_drives`].
    pub fn set_drives(&self, folder: &VPath, places: &[Place]) {
        let drives = if crate::format::shell_place_at(folder) == Some(rf_vfs::ShellPlace::Computer)
        {
            places
                .iter()
                .filter(|place| place.kind == PlaceKind::Drive)
                .map(|place| {
                    let (info, fill) = place_space(place);
                    (
                        OsString::from(rf_vfs::drive_name(&place.path)),
                        (SharedString::from(info), fill),
                    )
                })
                .collect()
        } else {
            HashMap::new()
        };
        self.rows.set_drives(drives);
    }

    /// The texts of `column` in `count` rows of the list from row `first` on, one a line, as
    /// the list shows them: what a double click on the column's border fits it to.
    pub fn column_texts(&self, column: Column, first: usize, count: usize) -> String {
        self.rows.texts(column, first, count)
    }

    /// The labels are called as `stickers` say from the next [`PaneModels::view`] on.
    pub fn know_labels(&self, stickers: &Arc<Stickers>) {
        *self.stickers.borrow_mut() = Arc::clone(stickers);
    }

    /// What `pane` shows; `active` when it has the keyboard. The models are brought up to
    /// date and handed over as they are.
    pub fn view(&self, pane: &Pane, active: bool) -> PaneView {
        self.view_with(pane, active, None)
    }

    /// [`PaneModels::view`], the status line's room taken from `drive_free`, the sidebar's
    /// knowledge of the drive, while the pane has not read its own.
    pub fn view_with(&self, pane: &Pane, active: bool, drive_free: Option<u64>) -> PaneView {
        let tab = pane.active_tab();
        self.rows.set_folder(tab.disk_folder());
        self.rows
            .computer
            .set(whereabouts_of(tab) == Whereabouts::Computer);
        self.rows
            .fit_icons(tab.view().mode, self.rows.icon_scale.get());
        let deep = tab.deep();
        match deep {
            // Each row tells the folder it is in by its way from the list's.
            Some(_) => self.rows.set_parent(words::deep_here()),
            None => self.rows.set_parent(&tab.location().to_string()),
        }
        self.rows.set_by_folder(tab.by_folder());
        self.rows.know(tab.known(), tab.tagged());
        self.rows.wear(tab.worn());
        self.rows.follow_sizes(tab);
        self.rows.sync_look(tab);
        self.rows.tell_known();
        self.rows.tell_sizes();
        self.sync_tabs(pane);
        let stickers = self.stickers.borrow();
        set_rows(
            &self.crumbs,
            crumbs_in(&ancestors(tab.location()), &stickers),
        );
        let view = tab.view();
        self.sync_columns(tab);
        let sort = view.sort;
        PaneView {
            tabs: ModelRc::from(Rc::clone(&self.tabs)),
            active_tab: i32::try_from(pane.active()).unwrap_or(0),
            crumbs: ModelRc::from(Rc::clone(&self.crumbs)),
            path_text: place_text(tab.location(), &stickers).into(),
            rows: ModelRc::from(Rc::clone(&self.rows)),
            cursor: tab
                .selection()
                .cursor()
                .and_then(|row| i32::try_from(row).ok())
                .unwrap_or(-1),
            mode: view.mode.number(),
            thumb_size: thumb_size_number(view.mode),
            columns: ModelRc::from(Rc::clone(&self.columns)),
            shows: ModelRc::from(Rc::clone(&self.shows)),
            path_column: path_column(tab),
            size_column: size_column(tab),
            counting: counting_text(tab),
            sort_key: sort_column(sort.primary.key),
            sort_ascending: sort.primary.order == SortOrder::Ascending,
            then_key: sort.secondary.map_or(-1, |by| sort_column(by.key)),
            then_ascending: sort
                .secondary
                .is_none_or(|by| by.order == SortOrder::Ascending),
            folders_first: sort.folders_first,
            own_view: false,
            count: match tab.items() {
                0 => SharedString::new(),
                items => crate::format::grouped(items as u64).into(),
            },
            // A folder that could not be listed has no items to count.
            status: match tab.status() {
                LoadStatus::Failed(_) => SharedString::new(),
                LoadStatus::Loading | LoadStatus::Ready => {
                    tab.status_parts(drive_free).join(STATUS_SEPARATOR).into()
                }
            },
            deep: deep.is_some(),
            deep_title: deep
                .map_or_else(String::new, |d| {
                    words::deep_title(d.asked(), |label| tab.worn().label_name(label))
                })
                .into(),
            deep_note: deep
                .map_or_else(String::new, |d| words::deep_note(d, tab.unfiltered()))
                .into(),
            deep_going: tab.walking(),
            deep_flat: deep.is_some_and(|deep| matches!(deep.asked(), Asked::Flat(_))),
            deep_search: deep.is_some_and(|deep| matches!(deep.asked(), Asked::Search(_))),
            deep_folders: deep.is_some_and(|deep| *deep.asked() == Asked::Flat(Flat::All)),
            deep_by_folder: tab.by_folder(),
            deep_empty: empty_text(tab).into(),
            loading: tab.status() == LoadStatus::Loading,
            error: match tab.status() {
                LoadStatus::Failed(ErrorKind::NotFound) if tab.is_collection() => {
                    words::collection_gone().into()
                }
                LoadStatus::Failed(kind) => words::error_kind(kind).into(),
                LoadStatus::Loading | LoadStatus::Ready => SharedString::new(),
            },
            private_folder: tab.status() == LoadStatus::Failed(ErrorKind::PrivacyDenied),
            active,
            select_state: match SelectState::of(tab) {
                SelectState::None => 0,
                SelectState::All => 1,
                SelectState::Some => 2,
            },
            can_reopen: pane.can_reopen(),
            completion: FolderMenuView::default(),
            chevron: -1,
            place: place_number(tab.location()),
            trash: trash_strip(tab),
        }
    }

    /// Brings the tabs of `pane` up to date.
    fn sync_tabs(&self, pane: &Pane) {
        let stickers = self.stickers.borrow();
        // The last tab that is not pinned: the menu of a tab before it can close tabs to its
        // right, and the menu of any other tab, when there is one, can close others.
        let unpinned: Vec<usize> = (0..pane.tabs().len())
            .filter(|&i| !pane.tabs()[i].pinned())
            .collect();
        set_rows(
            &self.tabs,
            pane.tabs()
                .iter()
                .enumerate()
                .map(|(i, each)| TabItem {
                    title: tab_title(each.location(), each.deep().map(Deep::asked), &stickers)
                        .into(),
                    active: i == pane.active(),
                    pinned: each.pinned(),
                    in_archive: each.location().holder().is_some(),
                    place: place_number(each.location()),
                    can_close_others: unpinned.iter().any(|&other| other != i),
                    can_close_right: unpinned.last().is_some_and(|&last| last > i),
                })
                .collect(),
        );
    }

    /// Brings the columns of the list of `tab` up to date, and which of all columns show in it.
    fn sync_columns(&self, tab: &Tab) {
        set_rows(
            &self.columns,
            tab.view()
                .columns
                .iter()
                .scan(0.0, |before, shown| {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "a column is at most a few hundred pixels wide"
                    )]
                    let width = shown.width() as f32;
                    let view = ColumnView {
                        id: shown.column.number(),
                        title: shown.column.title().into(),
                        width,
                        before: *before,
                        align_end: shown.column.align_end(),
                        // The path is the same on every row of a folder, but not below it, nor in a
                        // collection.
                        sortable: (tab.gathers() || shown.column != Column::Path)
                            && shown.column.sort_key().is_some(),
                    };
                    *before += width;
                    Some(view)
                })
                .collect(),
        );
        let view = tab.view();
        let mut shows = vec![false; Column::COUNT];
        for &column in std::iter::once(&Column::Name).chain(Column::offered(tab.location())) {
            let slot = usize::try_from(column.number()).ok();
            if let Some(slot) = slot.and_then(|slot| shows.get_mut(slot)) {
                *slot = view.shows(column);
            }
        }
        set_rows(&self.shows, shows);
    }

    /// Gives `view` the address bar's part of the pane: the completion list of its path field
    /// (`completion`), and the piece of its path row whose `›` has its list of folders open
    /// (`chevron`).
    pub fn show_address(
        &self,
        view: &mut PaneView,
        completion: Option<&Completion>,
        chevron: Option<usize>,
    ) {
        let list = completion.map(|completion| (completion.names(), completion.cursor()));
        view.completion = folder_menu(&self.completions, list, false);
        // A Tab waits whenever a request for the text is out, rows or not.
        view.completion.pending = completion.is_some_and(Completion::waiting);
        view.chevron = chevron
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(-1);
    }
}

/// What a list of the address bar shows of `list` (its names and the keyboard's row; `None`
/// when it is closed), with `model` as its rows. The list of a piece's folders (`notes`) shows
/// from the click on, and says while the folder is listed, when it could not be, when it has
/// no folder, and when links it did not follow may lead to more; the completion list shows only
/// while it has names. Both say how many folders more
/// there are than their rows, and mark the links among them, and whether their first names are
/// still on their way (`pending`).
pub fn folder_menu(
    model: &Rc<VecModel<FolderMenuRow>>,
    list: Option<(&Names, Option<usize>)>,
    notes: bool,
) -> FolderMenuView {
    let Some((names, cursor)) = list else {
        set_rows(model, Vec::new());
        return FolderMenuView {
            rows: ModelRc::from(Rc::clone(model)),
            cursor: -1,
            ..FolderMenuView::default()
        };
    };
    let rows: Vec<FolderMenuRow> = names
        .rows()
        .iter()
        .map(|each| FolderMenuRow {
            name: each.name.to_string_lossy().as_ref().into(),
            link: each.link,
        })
        .collect();
    let note = match names {
        Names::Listed { more, .. } if *more > 0 => words::more_folders(*more),
        // Only links the listing did not follow cut the list short: it may have more folders.
        Names::Listed {
            links_left: true, ..
        } if notes => words::links_unexamined().to_owned(),
        Names::Listed { names, .. } if names.is_empty() && notes => {
            words::no_subfolders().to_owned()
        }
        Names::Loading if notes => words::listing_folders().to_owned(),
        Names::Failed(kind) if notes => words::cannot_open(*kind),
        Names::Listed { .. } | Names::Loading | Names::Failed(_) => String::new(),
    };
    let open = notes || !rows.is_empty();
    set_rows(model, rows);
    FolderMenuView {
        open,
        rows: ModelRc::from(Rc::clone(model)),
        cursor: cursor.and_then(|row| i32::try_from(row).ok()).unwrap_or(-1),
        note: note.into(),
        pending: *names == Names::Loading,
    }
}

/// The rows of one pane's file list as a Slint model.
///
/// It keeps the entries it shows and formats a row only when the list asks for it, which it
/// does only for the rows on screen: a folder of 100,000 items costs no more to show than one
/// of a hundred. [`FileRows::sync`] tells the list which rows came, went or changed, so the
/// rows on screen, the scroll position and the rows' hover state stay where they were.
pub struct FileRows {
    rows: RefCell<Vec<ShownRow>>,
    notify: ModelNotify,
    /// The time zone the dates show in: UTC until [`FileRows::set_time_zone`].
    tz: RefCell<TimeZone>,
    /// The names show their extensions (NAV-11): on until [`FileRows::set_show_extensions`].
    extensions: Cell<bool>,
    /// A name whose letters are split has its mark (I18N-04): off until
    /// [`FileRows::set_mark_split_names`].
    marks_split: Cell<bool>,
    /// A folder's row is the head of the rows below it ([`Tab::by_folder`]).
    by_folder: Cell<bool>,
    /// The names of the rows that show dimmed, cut to the clipboard ([`FileRows::set_cut`]).
    cut: RefCell<HashSet<OsString>>,
    /// The look the rows were brought up to date with last ([`Tab::look`]).
    looked: Cell<Option<u64>>,
    /// The local folder of the rows, whose files' thumbnails show ([`FileRows::set_folder`]).
    folder: RefCell<Option<PathBuf>>,
    /// The folder the rows are in, as the 경로 column shows it ([`FileRows::set_parent`]).
    parent: RefCell<SharedString>,
    /// The first and the last row on screen ([`FileRows::set_on_screen`]).
    on_screen: Cell<(usize, usize)>,
    /// The thumbnails that show, by the file's path: what they were made for, the picture and
    /// when it came (a count), at most [`SHOWN_THUMBS`].
    thumbs: RefCell<ShownThumbs>,
    thumbs_came: Cell<u64>,
    /// The drives of 내 PC by the names of their rows: the space line and the used share each
    /// row's bar shows (as the sidebar's, [`place_space`]); empty elsewhere
    /// ([`FileRows::set_drives`]).
    drives: RefCell<HashMap<OsString, (SharedString, f32)>>,
    /// What is known of what is in the files, and of the tags of the items.
    known: Told,
    tagged: Told,
    /// What the rows wear, and what they wore as the list was told of it last.
    worn: RefCell<Worn>,
    worn_told: RefCell<Worn>,
    /// The system's icons, which all lists share, and the side of those this one shows, in pixels of
    /// the screen ([`FileRows::set_icons`], [`FileRows::fit_icons`]).
    icons: RefCell<Rc<IconShelf>>,
    icon_size: Cell<u32>,
    icon_scale: Cell<f32>,
    /// The rows are the drives of 내 PC.
    computer: Cell<bool>,
    /// How large the folders are, and every item beside the largest.
    sizes: RowSizes,
}

/// What is known of the rows, and how much of it those on screen show: `None` when that has to be
/// looked at anew.
#[derive(Default)]
struct Told {
    known: RefCell<Known>,
    shown: Cell<Option<u64>>,
}

impl Told {
    /// From now on the rows show what is `known`.
    fn follow(&self, known: &Known) {
        let last = self.known.replace(known.clone());
        if last != *known {
            // The rows of another folder may be as they were, and their files not.
            let nothing = last.times() == 0 && known.times() == 0;
            self.shown.set(nothing.then_some(0));
        }
    }

    /// Which rows are told something else since the last call; `None` for none.
    fn newer(&self) -> Option<impl Fn(&Entry) -> bool + use<>> {
        let known = self.known.borrow().clone();
        let times = known.times();
        let shown = self.shown.replace(Some(times));
        (shown != Some(times))
            .then_some(move |entry: &Entry| shown.is_none_or(|shown| known.is_newer(entry, shown)))
    }
}

/// What a shown thumbnail was made for: the size asked, and the length and modification time the
/// file had. A file that changed (the same name, another length or time) shows its kind's icon
/// until its new thumbnail comes, and is asked for again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbStamp {
    pub size: u32,
    pub len: u64,
    pub mtime: Option<std::time::SystemTime>,
}

impl ThumbStamp {
    /// Whether `entry` is the file as the thumbnail saw it.
    fn is_of(&self, entry: &Entry) -> bool {
        self.len == entry.size && self.mtime == entry.modified
    }
}

/// The most thumbnails a list (each pane's) keeps, and the most bytes of pixels: the pane's pool
/// keeps as many ([`crate::thumbs::MEMORY_THUMBS`], [`crate::thumbs::MEMORY_BYTES`]), so one
/// forgotten here that comes on screen again comes back from there. The list's pictures share
/// their pixels with the pool's, so a pane holds about that much, twice at most.
const SHOWN_THUMBS: usize = crate::thumbs::MEMORY_THUMBS;
const SHOWN_BYTES: usize = crate::thumbs::MEMORY_BYTES;

/// The thumbnails a list shows, by the file's path: what each was made for, the picture, and
/// when it came (a count).
type ShownThumbs = HashMap<PathBuf, (ThumbStamp, slint::Image, u64)>;

/// Forgets the thumbnails that came first while there are more than `most` of them or they hold
/// more than `budget` bytes of pixels, but those of the files on screen (`on_screen`), so that a
/// screenful larger than the budget is not forgotten and asked for again at every redraw; the
/// one that came last stays, however large.
fn trim_shown(thumbs: &mut ShownThumbs, most: usize, budget: usize, on_screen: &HashSet<PathBuf>) {
    let mut held: usize = thumbs
        .values()
        .map(|(_, image, _)| image_bytes(image))
        .sum();
    let last = thumbs.values().map(|(_, _, came)| *came).max();
    while (thumbs.len() > most || held > budget)
        && let Some(first) = thumbs
            .iter()
            .filter(|(path, (_, _, came))| Some(*came) != last && !on_screen.contains(*path))
            .min_by_key(|(_, (_, _, came))| *came)
            .map(|(path, _)| path.clone())
    {
        if let Some((_, gone, _)) = thumbs.remove(&first) {
            held = held.saturating_sub(image_bytes(&gone));
        }
    }
}

/// How many bytes the pixels of `image` take (4 a pixel).
fn image_bytes(image: &slint::Image) -> usize {
    let size = image.size();
    usize::try_from(u64::from(size.width) * u64::from(size.height) * 4).unwrap_or(usize::MAX)
}

/// One row as [`FileRows`] keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ShownRow {
    entry: Row,
    selected: bool,
    /// Cut to the clipboard: it shows dimmed.
    cut: bool,
}

impl fmt::Debug for FileRows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileRows")
            .field("rows", &self.rows.borrow().len())
            .finish_non_exhaustive()
    }
}

/// The rows a list is taken to show at least.
const FIRST_ROWS: usize = 64;

/// Past this many changes, [`FileRows::sync`] tells the list to start over instead.
const MAX_ROW_CHANGES: usize = 512;

impl Default for FileRows {
    fn default() -> FileRows {
        FileRows {
            rows: RefCell::default(),
            notify: ModelNotify::default(),
            tz: RefCell::new(TimeZone::UTC),
            extensions: Cell::new(true),
            marks_split: Cell::new(false),
            by_folder: Cell::new(false),
            cut: RefCell::default(),
            looked: Cell::new(None),
            folder: RefCell::default(),
            parent: RefCell::default(),
            on_screen: Cell::new((1, 0)),
            thumbs: RefCell::default(),
            thumbs_came: Cell::new(0),
            drives: RefCell::new(HashMap::new()),
            known: Told::default(),
            tagged: Told::default(),
            worn: RefCell::default(),
            worn_told: RefCell::default(),
            icons: RefCell::default(),
            icon_size: Cell::new(0),
            icon_scale: Cell::new(1.0),
            computer: Cell::new(false),
            sizes: RowSizes::default(),
        }
    }
}

impl FileRows {
    /// Shows the dates in `tz` from now on. Looking up the system's time zone reads the
    /// system's settings, so that is done on a worker thread and handed in here.
    pub fn set_time_zone(&self, tz: TimeZone) {
        *self.tz.borrow_mut() = tz;
        self.notify.reset();
    }

    /// Shows the extensions of the files' names (`show`) or not, in every view, from now on;
    /// the rows are drawn again when that changes.
    pub fn set_show_extensions(&self, show: bool) {
        if self.extensions.replace(show) != show {
            self.notify.reset();
        }
    }

    /// Marks the names whose letters are split (`mark`) or not, in every view, from now on; the rows
    /// are drawn again when that changes.
    pub fn set_mark_split_names(&self, mark: bool) {
        if self.marks_split.replace(mark) != mark {
            self.notify.reset();
        }
    }

    /// The folders among the rows head the rows below them (`by_folder`) or not, from now on; the
    /// rows are drawn again when that changes.
    fn set_by_folder(&self, by_folder: bool) {
        if self.by_folder.replace(by_folder) != by_folder {
            self.notify.reset();
        }
    }

    /// Shows the rows named `names` dimmed, and the others not, from the next
    /// [`FileRows::sync`] on, which tells the list of the rows that changed.
    pub fn set_cut(&self, names: HashSet<OsString>) {
        if *self.cut.borrow() != names {
            *self.cut.borrow_mut() = names;
            self.looked.set(None);
        }
    }

    /// [`FileRows::sync`] with the rows of `tab`, unless they are those it had last
    /// ([`Tab::look`]).
    fn sync_look(&self, tab: &Tab) {
        let look = Some(tab.look());
        if self.looked.replace(look) != look {
            self.sync(tab.visible(), tab.selection());
        }
        debug_assert!(
            self.shows(tab.visible(), tab.selection()),
            "the rows changed and the look did not"
        );
    }

    /// Whether the rows are `entries`, selected as `selection` says.
    fn shows(&self, entries: &[Row], selection: &Selection) -> bool {
        let rows = self.rows.borrow();
        let same = |(row, entry): (&ShownRow, &Row)| {
            row.entry == *entry && row.selected == selection.is_selected(&entry.name)
        };
        rows.len() == entries.len() && rows.iter().zip(entries).all(same)
    }

    /// Shows each row of 내 PC named in `drives` with its space line and the bar of how full the
    /// drive is (its tile's second and third lines), and no row else; the rows are drawn again
    /// when that changes (a job read the space again).
    pub fn set_drives(&self, drives: HashMap<OsString, (SharedString, f32)>) {
        if *self.drives.borrow() != drives {
            *self.drives.borrow_mut() = drives;
            self.notify.reset();
        }
    }

    /// Makes the rows `entries`, in that order, selected as `selection` says and dimmed as
    /// [`FileRows::set_cut`] said, and tells the list what changed: only the selection or the
    /// dimming (a click or a key, a cut), a few rows (a change another app made), or everything
    /// (another folder), in the cheapest way that keeps it right.
    pub fn sync(&self, entries: &[Row], selection: &Selection) {
        let cut = self.cut.borrow();
        let same_entries = {
            let rows = self.rows.borrow();
            rows.len() == entries.len() && rows.iter().zip(entries).all(|(row, e)| row.entry == *e)
        };
        if same_entries {
            let flipped: Vec<usize> = {
                let mut rows = self.rows.borrow_mut();
                rows.iter_mut()
                    .enumerate()
                    .filter_map(|(i, row)| {
                        let selected = selection.is_selected(&row.entry.name);
                        let dimmed = cut.contains(&row.entry.name);
                        (row.selected != selected || row.cut != dimmed).then(|| {
                            row.selected = selected;
                            row.cut = dimmed;
                            i
                        })
                    })
                    .collect()
            };
            // The list reads the row back while it is told, so the borrow has ended.
            for i in flipped {
                self.notify.row_changed(i);
            }
            return;
        }

        let new: Vec<ShownRow> = entries
            .iter()
            .map(|entry| ShownRow {
                selected: selection.is_selected(&entry.name),
                cut: cut.contains(&entry.name),
                entry: entry.clone(),
            })
            .collect();
        let changes = {
            let old = self.rows.borrow();
            match rows_added(&old, &new, |a, b| Arc::ptr_eq(&a.entry, &b.entry)) {
                Added::Steps(steps) => Some(steps),
                Added::TooMany => None,
                Added::NotOnly => diff_rows(&old, &new, |row| &row.entry.name),
            }
        };
        let others = self.sizes.measure(entries.iter()) && changes.is_some();
        *self.rows.borrow_mut() = new;
        tell(&self.notify, changes);
        if others {
            // Beside another largest item every bar and every trail has another length.
            self.tell_near(|_| true);
        }
    }
}

impl FileRows {
    /// The names of the rows lead on from the local folder `folder` ([`Tab::disk_folder`]; `None`:
    /// they are of no disk) from now on: in another folder than before, no thumbnail shows until it comes for that folder.
    pub fn set_folder(&self, folder: Option<&Path>) {
        if self.folder.borrow().as_deref() == folder {
            return;
        }
        *self.folder.borrow_mut() = folder.map(Path::to_path_buf);
        self.clear_thumbs();
    }

    /// The rows are in the folder `parent` (as the path field shows it) from now on: what the
    /// 경로 column shows on each row but those of a folder below ([`FileRows::folder_of`]). The
    /// rows are drawn again when it changes.
    pub fn set_parent(&self, parent: &str) {
        if self.parent.borrow().as_str() == parent {
            return;
        }
        *self.parent.borrow_mut() = parent.into();
        self.notify.reset();
    }

    /// Shows `image` (asked for at `size` pixels) as the thumbnail of the file at `path`, when
    /// it is in the rows' folder or, in a list of what is below the folder, below it, and tells
    /// the list of its row (at `row`, or found by its name). Past
    /// [`crate::thumbs::MEMORY_THUMBS`] the one that came first is forgotten.
    pub fn set_thumb(
        &self,
        row: Option<usize>,
        path: &Path,
        stamp: ThumbStamp,
        image: slint::Image,
    ) {
        let folder = self.folder.borrow();
        let Some(name) = folder
            .as_deref()
            .and_then(|folder| path.strip_prefix(folder).ok())
            .map(Path::as_os_str)
        else {
            return;
        };
        let (at, stale) = {
            let rows = self.rows.borrow();
            let at = row
                .filter(|&at| rows.get(at).is_some_and(|shown| shown.entry.name == name))
                .or_else(|| rows.iter().position(|shown| shown.entry.name == name));
            let stale = at
                .and_then(|at| rows.get(at))
                .is_some_and(|shown| !stamp.is_of(&shown.entry));
            (at, stale)
        };
        // A picture of the file as it was, before it changed, is not shown.
        if stale {
            return;
        }
        let came = self.thumbs_came.get() + 1;
        self.thumbs_came.set(came);
        {
            let mut thumbs = self.thumbs.borrow_mut();
            thumbs.insert(path.to_path_buf(), (stamp, image, came));
            trim_shown(
                &mut thumbs,
                SHOWN_THUMBS,
                SHOWN_BYTES,
                &self.on_screen_paths(),
            );
        }
        // The list reads the row back while it is told, so the borrow has ended.
        if let Some(at) = at {
            self.notify.row_changed(at);
        }
    }

    /// The rows `first..=last` are on screen from now on (the list tells it): their
    /// thumbnails are the last a trim forgets ([`trim_shown`]). An empty range when `last` is
    /// before `first`.
    pub fn set_on_screen(&self, first: usize, last: usize) {
        self.on_screen.set((first, last));
    }

    /// The paths of the files on the rows on screen ([`FileRows::set_on_screen`]).
    fn on_screen_paths(&self) -> HashSet<PathBuf> {
        let (first, last) = self.on_screen.get();
        let Some(folder) = self.folder.borrow().clone() else {
            return HashSet::new();
        };
        if last < first {
            return HashSet::new();
        }
        self.rows
            .borrow()
            .iter()
            .skip(first)
            .take(last - first + 1)
            .map(|shown| folder.join(&shown.entry.name))
            .collect()
    }

    /// Whether the file at `path` shows the thumbnail for `stamp`: asked for at that size, of
    /// the file as it has that length and modification time.
    pub fn has_thumb(&self, path: &Path, stamp: ThumbStamp) -> bool {
        self.thumbs
            .borrow()
            .get(path)
            .is_some_and(|(shown, _, _)| *shown == stamp)
    }

    /// The list makes every row again, as it shows it ([`file_row`]): its words (the name the
    /// checkbox of the row says, a drive's space) in the language of the moment (I18N-01).
    /// What the rows are, which are selected and their thumbnails stay.
    pub fn reword(&self) {
        self.notify.reset();
    }

    /// From now on the rows show what is `known` of what is in their files, and which tags they are
    /// `tagged` with. Once they are those of the list, [`FileRows::tell_known`] tells it.
    pub fn know(&self, known: &Known, tagged: &Known) {
        self.known.follow(known);
        self.tagged.follow(tagged);
    }

    /// From now on the rows wear `worn`, of which [`FileRows::tell_known`] tells the list too.
    pub fn wear(&self, worn: &Worn) {
        if *self.worn.borrow() != *worn {
            *self.worn.borrow_mut() = worn.clone();
        }
    }

    /// Tells the list of the rows on screen of which something was learned since the last call, or that wear
    /// something else.
    pub fn tell_known(&self) {
        let (known, tagged) = (self.known.newer(), self.tagged.newer());
        let worn = self.worn.borrow().clone();
        let wore = self.worn_told.replace(worn.clone());
        let is_worn_anew = wore != worn;
        if known.is_none() && tagged.is_none() && !is_worn_anew {
            return;
        }
        self.tell_near(|entry| {
            known.as_ref().is_some_and(|is_new| is_new(entry))
                || tagged.as_ref().is_some_and(|is_new| is_new(entry))
                // What a label is called may have changed too.
                || is_worn_anew && (worn.of(entry).is_some() || wore.of(entry).is_some())
        });
    }

    /// Tells the list of the rows on screen that `is_new` is true of.
    fn tell_near(&self, is_new: impl Fn(&Entry) -> bool) {
        let (first, last) = self.on_screen.get();
        let newer: Vec<usize> = {
            let rows = self.rows.borrow();
            // The list tells late what it shows: a screen more on either side is told.
            let screen = (last + 1).saturating_sub(first).max(FIRST_ROWS);
            let from = first.min(rows.len()).saturating_sub(screen);
            let rows = rows.iter().enumerate().skip(from).take(3 * screen);
            rows.filter(|(_, row)| is_new(&row.entry))
                .map(|(at, _)| at)
                .collect()
        };
        // The list reads the row back while it is told, so the borrow has ended.
        for at in newer {
            self.notify.row_changed(at);
        }
    }

    /// The rows show the icons of `shelf` from now on.
    fn set_icons(&self, shelf: Rc<IconShelf>) {
        *self.icons.borrow_mut() = shelf;
        self.notify.reset();
    }

    /// The icons are those of a view of `mode` at the screen's `scale` from now on.
    fn fit_icons(&self, mode: ViewMode, scale: f32) {
        self.icon_scale.set(scale);
        let size = icons::physical(icons::icon_side(mode), scale);
        if self.icon_size.replace(size) != size && self.icons.borrow().is_on() {
            self.tell_near(|_| true);
        }
    }

    /// The icons `of` came, or changed.
    fn tell_icons(&self, of: &HashSet<IconOf>) {
        let folder = self.folder.borrow().clone();
        let at = self.whereabouts(folder.as_deref());
        self.tell_near(|entry| IconShelf::concerns(entry, at, of));
    }

    /// The icons that the rows on screen lack.
    fn icon_wants(&self) -> Vec<IconWant> {
        let shelf = self.icons.borrow();
        let folder = self.folder.borrow();
        let at = self.whereabouts(folder.as_deref());
        let (first, last) = self.on_screen.get();
        // Before the list has told what it shows.
        let count = (last + 1).checked_sub(first).filter(|count| *count > 0);
        let rows = self.rows.borrow();
        rows.iter()
            .skip(if count.is_some() { first } else { 0 })
            .take(count.unwrap_or(FIRST_ROWS))
            .flat_map(|row| shelf.wants(&row.entry, at, self.icon_size.get()))
            .collect()
    }

    /// Where the rows are, those of a disk in `folder`.
    fn whereabouts<'a>(&self, folder: Option<&'a Path>) -> Whereabouts<'a> {
        match folder {
            _ if self.computer.get() => Whereabouts::Computer,
            Some(folder) => Whereabouts::Disk(folder),
            None => Whereabouts::Nowhere,
        }
    }

    /// Writes into `row`, that of `entry`, what is known of what is in its file.
    fn tell_facts(&self, row: &mut FileRow, entry: &Entry) {
        let Some(facts) = self.known.known.borrow().of(entry) else {
            return;
        };
        let text = |text: Option<String>| SharedString::from(text.unwrap_or_default());
        let size = |(width, height)| words::preview_image_size(width, height);
        row.dimensions = text(facts.size.map(size));
        row.taken = text(facts.taken.map(format_moment));
        row.plays = text(facts.length.map(format_play_time));
        row.artist = facts.artist.as_deref().unwrap_or_default().into();
        row.album = facts.album.as_deref().unwrap_or_default().into();
        row.pages = text(facts.pages.map(words::page_count));
    }

    /// Writes into `row`, that of `entry`, what it wears.
    fn tell_worn(&self, row: &mut FileRow, entry: &Entry) {
        let worn = self.worn.borrow();
        let Some(sticker) = worn.of(entry) else {
            return;
        };
        if let Some(label) = sticker.label {
            row.label = i32::from(label.number());
            row.label_name = words::label_name(label, worn.label_name(label)).into();
        }
        row.tagged = !sticker.tags.is_empty();
        row.tag_names = sticker.tags_text().into();
        row.worn = words::worn_says(&row.label_name, &row.tag_names).into();
    }

    /// Writes into `row`, that of `entry`, the tags that Finder gave it.
    fn tell_tags(&self, row: &mut FileRow, entry: &Entry) {
        if let Some(known) = self.tagged.known.borrow().last(entry)
            && !known.tags.is_empty()
        {
            row.dots = dots(&known.tags);
            row.tags = words::row_tags(&known.tags).into();
        }
    }

    /// Forgets every thumbnail: each row shows its kind's icon.
    pub fn clear_thumbs(&self) {
        let had = !self.thumbs.borrow().is_empty();
        self.thumbs.borrow_mut().clear();
        if had {
            self.notify.reset();
        }
    }

    /// The texts of `column` in `count` rows from row `first` on, one a line
    /// ([`PaneModels::column_texts`]).
    fn texts(&self, column: Column, first: usize, count: usize) -> String {
        let rows = self.rows.borrow();
        let tz = self.tz.borrow();
        let mut texts: Vec<String> = rows
            .iter()
            .skip(first)
            .take(count)
            .map(|shown| {
                let mut row = file_row(&shown.entry, shown.selected, &tz, self.extensions.get());
                row.path = self.folder_of(&shown.entry);
                self.tell_facts(&mut row, &shown.entry);
                self.tell_worn(&mut row, &shown.entry);
                self.sizes.tell(&mut row, &shown.entry);
                cell_text(&row, column)
            })
            .collect();
        texts.sort_unstable();
        texts.dedup();
        texts.join("\n")
    }

    /// What the 경로 column shows for the row `entry`: the way from the list's folder to the one
    /// the item is in, for an item further below, and what [`FileRows::set_parent`] said for one
    /// in the folder itself. Of one whose disk is not there, the folder that it was in.
    fn folder_of(&self, entry: &Entry) -> SharedString {
        if let Some(folder) = away_folder(&entry.name) {
            return folder.into();
        }
        match Path::new(&entry.name).parent() {
            Some(below) if !below.as_os_str().is_empty() => below.display().to_string().into(),
            _ => self.parent.borrow().clone(),
        }
    }
}

/// What `entry` is in a list by folder ([`FileRow`]'s `group`), and for a head its way from the
/// listed folder.
fn in_group(entry: &Entry) -> (i32, SharedString) {
    let path = Path::new(&entry.name);
    if entry.kind == EntryKind::Dir {
        return (1, path.display().to_string().into());
    }
    let is_below = path
        .parent()
        .is_some_and(|folder| !folder.as_os_str().is_empty());
    (if is_below { 2 } else { 0 }, SharedString::new())
}

/// The text of `column` in `row`.
fn cell_text(row: &FileRow, column: Column) -> String {
    match column {
        Column::Name => &row.name,
        Column::Size => &row.size,
        Column::Modified => &row.modified,
        Column::Created => &row.created,
        Column::Kind => &row.kind,
        Column::Extension => &row.extension,
        Column::Attributes => &row.attributes,
        Column::Accessed => &row.accessed,
        Column::Path => &row.path,
        Column::Original => &row.original,
        Column::Deleted => &row.deleted,
        Column::Dimensions => &row.dimensions,
        Column::Taken => &row.taken,
        Column::Length => &row.plays,
        Column::Artist => &row.artist,
        Column::Album => &row.album,
        Column::Pages => &row.pages,
        Column::Label => &row.label_name,
        Column::Tags => &row.tag_names,
    }
    .to_string()
}

impl Model for FileRows {
    type Data = FileRow;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<FileRow> {
        let rows = self.rows.borrow();
        let shown = rows.get(row)?;
        let mut file = file_row(
            &shown.entry,
            shown.selected,
            &self.tz.borrow(),
            self.extensions.get(),
        );
        file.cut = shown.cut;
        self.sizes.tell(&mut file, &shown.entry);
        if file.tag == 0 && self.marks_split.get() && crate::state::is_split(&shown.entry) {
            file.tag = 1;
        }
        file.path = self.folder_of(&shown.entry);
        if self.by_folder.get() {
            (file.group, file.way) = in_group(&shown.entry);
            if file.group == 1 {
                file.select = words::row_select(&file.way).into();
            }
        }
        self.tell_facts(&mut file, &shown.entry);
        self.tell_worn(&mut file, &shown.entry);
        self.tell_tags(&mut file, &shown.entry);
        if let Some((info, fill)) = self.drives.borrow().get(&shown.entry.name) {
            file.kind = SharedString::new();
            file.size = info.clone();
            file.fill = *fill;
        }
        if let Some(folder) = self.folder.borrow().as_ref()
            && let Some((stamp, image, _)) =
                self.thumbs.borrow().get(&folder.join(&shown.entry.name))
            && stamp.is_of(&shown.entry)
        {
            file.thumb = image.clone();
        }
        let folder = self.folder.borrow();
        let at = self.whereabouts(folder.as_deref());
        let icon = self
            .icons
            .borrow()
            .icon(&shown.entry, at, self.icon_size.get());
        if let Some(icon) = icon {
            file.own_icon = icon;
            file.badge = icons::has_badge(&shown.entry);
        }
        Some(file)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// Tells a list what [`diff_rows`] found: each step, or to start over when it found too many.
/// The rows have been replaced already, since the list reads them back while it is told.
fn tell(notify: &ModelNotify, changes: Option<Vec<RowChange>>) {
    match changes {
        Some(changes) => {
            for change in changes {
                match change {
                    RowChange::Removed { at, count } => notify.row_removed(at, count),
                    RowChange::Added { at, count } => notify.row_added(at, count),
                    RowChange::Changed { at } => notify.row_changed(at),
                }
            }
        }
        None => notify.reset(),
    }
}

/// The rows of a folder tree (the sidebar's, the picker's) as a Slint model.
///
/// [`TreeRows::sync`] makes them the tree's rows and tells the list which rows came, went or
/// changed (a node opened or closed, the selection moved), so the list keeps its scroll
/// position and draws only the rows on screen, however many folders are open.
/// [`TreeRows::show`] shows rows made elsewhere: the picker's, marked for its items, or what
/// its filter found, flat.
///
/// The sidebar's rows hold the group of recent folders ([`TreeRows::set_recent`]) too, between
/// the favorites and the drives: a head and the folders, which are no rows of the tree. The tree
/// keeps its own numbers for its rows (`TreeRow.row`), and the window's list counts the group's
/// rows among them: [`TreeRows::display_of`] and [`TreeRows::slot_at`] go from one to the other. So it is
/// with the head "라벨과 태그", which shows before the labels ([`TreeRows::set_worn_head`]).
#[derive(Default)]
pub struct TreeRows {
    rows: RefCell<Vec<(NodeId, TreeRow)>>,
    notify: ModelNotify,
    /// The [`Tree::revision`] of the rows shown.
    revision: Cell<Option<u64>>,
    /// The group of recent folders the rows hold.
    recent: RefCell<RecentBlock>,
    /// The top folders of the volumes that are being ejected.
    ejecting: RefCell<Vec<VPath>>,
    /// Where the group starts among the rows (the row of the tree it lies before), and how many
    /// rows it has (none while it is empty).
    block: Cell<(usize, usize)>,
    /// Whether the labels and tags are folded to their head, which shows while there are any.
    worn_folded: Cell<Option<bool>>,
    /// The row of the tree that this head lies before, never one before the group; `None` without it.
    worn_at: Cell<Option<usize>>,
}

/// The group of recent folders as the sidebar shows it ([`TreeRows::set_recent`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentBlock {
    /// Only its head shows.
    pub folded: bool,
    /// The folders, the latest visited first.
    pub folders: Vec<RecentFolder>,
    /// The folders of the favorites a worker found gone: their rows dim.
    pub missing_favorites: HashSet<VPath>,
}

/// One folder of the group of recent folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentFolder {
    /// The folder's name.
    pub label: String,
    /// The name of the folder it is in: it tells folders of one name apart.
    pub place: String,
    /// A worker found it gone: its row dims.
    pub missing: bool,
    /// It is the folder of the active pane.
    pub selected: bool,
}

/// What a row of the sidebar's list is: a row of the tree, a part of the group of recent folders, or the
/// head of the labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowSlot {
    /// Row `n` of the tree.
    Tree(usize),
    /// The head of the group of recent folders.
    RecentHead,
    /// Recent folder `n`.
    Recent(usize),
    /// The head of the labels and tags.
    WornHead,
}

/// The key a model of rows gives the head of the group of recent folders: no node of a tree has
/// it, and a folder of the group has the keys below it.
const RECENT_KEY: NodeId = NodeId::MAX - 1;
/// That of the head of the labels and tags.
const WORN_KEY: NodeId = NodeId::MAX;

impl fmt::Debug for TreeRows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeRows")
            .field("rows", &self.rows.borrow().len())
            .field("revision", &self.revision.get())
            .finish_non_exhaustive()
    }
}

impl TreeRows {
    /// Makes the rows those of `tree`, whose roots are `places` in order, and tells the list
    /// what changed. Nothing is done while the tree's revision stays the same: the places
    /// change only with a new tree ([`Tree::set_roots`]).
    pub fn sync(&self, tree: &Tree, places: &[Place]) {
        let revision = Some(tree.revision());
        if self.revision.replace(revision) == revision {
            return;
        }
        let data = tree.rows();
        let mut rows = tree_rows(&data, places);
        {
            let (recent, ejecting) = (self.recent.borrow(), self.ejecting.borrow());
            for ((_, shown), row) in rows.iter_mut().zip(&data) {
                let Some(place) = row.root.and_then(|root| places.get(root)) else {
                    continue;
                };
                shown.dimmed =
                    place.kind.is_favorite() && recent.missing_favorites.contains(&place.path);
                shown.ejecting = shown.ejects && ejecting.contains(&place.path);
            }
        }
        let slot = recent_slot(&data, places);
        self.hold_worn_head(&mut rows, worn_slot(&data, places).max(slot));
        self.hold_recent(&mut rows, slot);
        self.replace(rows);
    }

    /// Has the next [`TreeRows::sync`] draw its tree again, whatever its revision: the places
    /// changed without a new tree (a drive's free space).
    pub fn invalidate(&self) {
        self.revision.set(None);
    }

    /// Makes `block` the group of recent folders the rows hold, from the next
    /// [`TreeRows::sync`] on.
    pub fn set_recent(&self, block: RecentBlock) {
        if *self.recent.borrow() != block {
            *self.recent.borrow_mut() = block;
            self.revision.set(None);
        }
    }

    /// Has the rows hold the head of the labels and tags from the next [`TreeRows::sync`] on, which are
    /// `folded` or not; without it while there are none.
    pub fn set_worn_head(&self, folded: Option<bool>) {
        if self.worn_folded.replace(folded) != folded {
            self.revision.set(None);
        }
    }

    /// Makes the drives at `roots` those that are being ejected, from the next [`TreeRows::sync`] on.
    pub fn set_ejecting(&self, roots: &[VPath]) {
        if *self.ejecting.borrow() != roots {
            *self.ejecting.borrow_mut() = roots.to_vec();
            self.revision.set(None);
        }
    }

    /// Makes the rows `rows`, whatever a tree's revision says (the picker's tree, marked for
    /// its items, or what its filter found), and tells the list what changed.
    pub fn show(&self, rows: Vec<(NodeId, TreeRow)>) {
        // The next `sync` draws its tree again, whatever its revision.
        self.revision.set(None);
        self.block.set((rows.len(), 0));
        self.worn_at.set(None);
        self.replace(rows);
    }

    /// Puts the head of the labels and tags into `rows` before the tree's row `slot`.
    fn hold_worn_head(&self, rows: &mut Vec<(NodeId, TreeRow)>, slot: usize) {
        let folded = self.worn_folded.get();
        self.worn_at.set(folded.map(|_| slot));
        if let Some(folded) = folded {
            let head = TreeRow {
                label: words::stickers_place().into(),
                kind: RowKind::WornHead,
                row: -1,
                recent: -1,
                expandable: true,
                expanded: !folded,
                ..TreeRow::default()
            };
            rows.insert(slot, (WORN_KEY, head));
        }
    }

    /// Puts the group of recent folders into `rows` before the tree's row `slot`.
    fn hold_recent(&self, rows: &mut Vec<(NodeId, TreeRow)>, slot: usize) {
        let recent = self.recent.borrow();
        if recent.folders.is_empty() {
            self.block.set((slot, 0));
            return;
        }
        let head = TreeRow {
            label: words::recent_folders().into(),
            kind: RowKind::RecentHead,
            row: -1,
            recent: -1,
            expandable: true,
            expanded: !recent.folded,
            ..TreeRow::default()
        };
        let shown = if recent.folded {
            0
        } else {
            recent.folders.len()
        };
        let folders = recent
            .folders
            .iter()
            .take(shown)
            .enumerate()
            .map(|(i, folder)| {
                let row = TreeRow {
                    label: folder.label.as_str().into(),
                    // One level in, under the head.
                    depth: 1,
                    info: folder.place.as_str().into(),
                    kind: RowKind::Recent,
                    row: -1,
                    recent: i32::try_from(i).unwrap_or(i32::MAX),
                    selected: folder.selected,
                    dimmed: folder.missing,
                    ..TreeRow::default()
                };
                (RECENT_KEY - 1 - i, row)
            });
        let block: Vec<(NodeId, TreeRow)> =
            std::iter::once((RECENT_KEY, head)).chain(folders).collect();
        self.block.set((slot, block.len()));
        rows.splice(slot..slot, block);
    }

    /// The place in the list of row `row` of the tree.
    pub fn display_of(&self, row: usize) -> usize {
        let (slot, len) = self.block.get();
        let head = self.worn_at.get().is_some_and(|at| row >= at);
        let row = row + usize::from(head);
        if row < slot { row } else { row + len }
    }

    /// The place in the list of the part `at` of the group of recent folders, or of the head of the labels.
    pub fn recent_display(&self, at: RecentAt) -> usize {
        let (slot, len) = self.block.get();
        match at {
            RecentAt::Head => slot,
            RecentAt::Item(i) => slot + 1 + i,
            RecentAt::Worn => self.worn_at.get().unwrap_or(slot) + len,
        }
    }

    /// What row `display` of the list is.
    pub fn slot_at(&self, display: usize) -> RowSlot {
        let (slot, len) = self.block.get();
        if display < slot {
            RowSlot::Tree(display)
        } else if display == slot && len > 0 {
            RowSlot::RecentHead
        } else if display < slot + len {
            RowSlot::Recent(display - slot - 1)
        } else {
            let row = display - len;
            match self.worn_at.get() {
                Some(at) if row == at => RowSlot::WornHead,
                Some(at) if row > at => RowSlot::Tree(row - 1),
                _ => RowSlot::Tree(row),
            }
        }
    }

    fn replace(&self, new: Vec<(NodeId, TreeRow)>) {
        let changes = {
            let old = self.rows.borrow();
            diff_rows(&old, &new, |(id, _)| *id)
        };
        *self.rows.borrow_mut() = new;
        tell(&self.notify, changes);
    }
}

impl Model for TreeRows {
    type Data = TreeRow;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<TreeRow> {
        self.rows.borrow().get(row).map(|(_, data)| data.clone())
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// Which of the columns that `tab` shows after the name has the folder of each row, from 1 on, in a list
/// of many folders; 0 in any other, and when it does not show.
fn path_column(tab: &Tab) -> i32 {
    let mut columns = tab.view().columns.iter();
    let at = columns.position(|shown| shown.column == Column::Path);
    at.filter(|_| tab.gathers())
        .and_then(|at| i32::try_from(at + 1).ok())
        .unwrap_or(0)
}

/// Which of the columns that `tab` shows after the name has the sizes, likewise.
fn size_column(tab: &Tab) -> i32 {
    let mut columns = tab.view().columns.iter();
    let at = columns.position(|shown| shown.column == Column::Size);
    at.and_then(|at| i32::try_from(at + 1).ok()).unwrap_or(0)
}

/// What the status line of pane `side`, which shows `tab`, says of the count of its folders, apart from the
/// rest of the window: it says something else again and again.
pub fn show_counting(window: &MainWindow, side: usize, tab: &Tab) {
    let counting = counting_text(tab);
    let mut view = if side == LEFT {
        window.get_left_pane()
    } else {
        window.get_right_pane()
    };
    if view.counting == counting {
        return;
    }
    view.counting = counting;
    if side == LEFT {
        window.set_left_pane(view);
    } else {
        window.set_right_pane(view);
    }
}

fn counting_text(tab: &Tab) -> SharedString {
    let progress = tab.sums().progress();
    let text = progress.map(|(done, of)| words::folders_counting(done, of));
    text.unwrap_or_default().into()
}

/// What the list of `tab` says in the place of its rows when it has none: a list of what is below a
/// folder, a collection, and the list of a label. Nothing in a folder.
fn empty_text(tab: &Tab) -> String {
    if tab.unfiltered() > 0 {
        return String::new();
    }
    match (tab.deep(), gathered_at(tab.location())) {
        (Some(deep), _) => words::deep_empty(deep).to_owned(),
        _ if tab.status() != LoadStatus::Ready => String::new(),
        (None, Some(Gathered::Collection(_))) => words::collection_empty().to_owned(),
        (None, Some(Gathered::Wears(what))) => words::worn_empty(Said::of(&what)),
        (None, None) => String::new(),
    }
}

/// The section of the sidebar a place of `kind` is in: "즐겨찾기" for the favorites, "모음" for the
/// collections, "드라이브" for 내 PC and the drives; 휴지통 after them, under no head of its own. The head of
/// the labels and tags is a row ([`TreeRows::set_worn_head`]).
fn section_of(kind: PlaceKind) -> SectionHead {
    match kind {
        PlaceKind::Favorite(_) | PlaceKind::Kept => SectionHead::Favorites,
        PlaceKind::Collection => SectionHead::Collections,
        PlaceKind::Drive | PlaceKind::Shell(rf_vfs::ShellPlace::Computer) => SectionHead::Drives,
        PlaceKind::Shell(rf_vfs::ShellPlace::Trash) | PlaceKind::Label(_) | PlaceKind::Tag => {
            SectionHead::None
        }
    }
}

/// The icon of the row of a place of `kind` (`Icon.name`): a drive's, 내 PC's screen, 휴지통's
/// bin, a collection's stack, a tag's; a folder's for the others. A label has a square of its color instead.
fn place_icon(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::Drive => "drive",
        PlaceKind::Shell(rf_vfs::ShellPlace::Computer) => "computer",
        PlaceKind::Shell(rf_vfs::ShellPlace::Trash) => "delete",
        PlaceKind::Collection => "collection",
        PlaceKind::Label(_) | PlaceKind::Tag => "tag",
        PlaceKind::Favorite(_) | PlaceKind::Kept => "folder",
    }
}

/// The sidebar rows of the tree rows `rows`, whose roots are `places` in order, each with its
/// node. A place shows whether it is a drive, and a drive how full it is; the first favorite
/// carries the head "즐겨찾기", the first collection "모음", and the first place after them of 내 PC and
/// the drives "드라이브" ([`section_of`]); 휴지통 comes last, under no head. A row shows a chevron when it has
/// folders below it, or may have.
pub fn tree_rows(rows: &[TreeRowData], places: &[Place]) -> Vec<(NodeId, TreeRow)> {
    // The section of the last place.
    let mut last_section = None;
    // The last favorite's place in the list of favorites, to say which one is the last.
    let favorites = places
        .iter()
        .filter(|place| place.kind.is_favorite())
        .count();
    rows.iter()
        .enumerate()
        .map(|(number, row)| {
            let place = row.root.and_then(|root| places.get(root));
            let is_drive = place.is_some_and(|place| place.kind == PlaceKind::Drive);
            let section = place.map(|place| section_of(place.kind));
            let head = match section {
                Some(section) if last_section != Some(section) => section,
                _ => SectionHead::None,
            };
            if section.is_some() {
                last_section = section;
            }
            // A favorite's place in the list: the places before it that are favorites.
            let favorite = row
                .root
                .zip(place)
                .filter(|(_, place)| place.kind.is_favorite())
                .map(|(root, _)| {
                    places[..root]
                        .iter()
                        .filter(|place| place.kind.is_favorite())
                        .count()
                });
            let (info, fill) = place.map_or_else(|| (String::new(), 0.0), place_space);
            let expandable = row.has_children_unknown || row.has_children;
            let shown = TreeRow {
                label: row.label.as_str().into(),
                depth: i32::try_from(row.depth).unwrap_or(i32::MAX),
                head,
                is_place: place.is_some(),
                is_drive,
                is_collection: place.is_some_and(|place| place.kind == PlaceKind::Collection),
                worn: place.map_or(0, |place| match place.kind {
                    PlaceKind::Label(label) => i32::from(label.number()),
                    PlaceKind::Tag => -1,
                    _ => 0,
                }),
                is_trash: place
                    .is_some_and(|p| p.kind == PlaceKind::Shell(rf_vfs::ShellPlace::Trash)),
                ejects: place.is_some_and(|place| place.ejects.is_some()),
                ejecting: false,
                icon: place
                    .map_or("folder", |place| place_icon(place.kind))
                    .into(),
                info: info.into(),
                fill,
                expandable,
                expanded: expandable && row.expanded,
                selected: row.selected,
                dimmed: false,
                hidden: row.hidden,
                kind: RowKind::Folder,
                row: i32::try_from(number).unwrap_or(i32::MAX),
                is_favorite: favorite.is_some(),
                favorite: favorite
                    .map_or(-1, |favorite| i32::try_from(favorite).unwrap_or(i32::MAX)),
                favorite_last: favorite.is_some_and(|favorite| favorite + 1 == favorites),
                can_up: favorite.is_some_and(|favorite| favorite > 0),
                can_down: favorite.is_some_and(|favorite| favorite + 1 < favorites),
                recent: -1,
            };
            (row.id, shown)
        })
        .collect()
}

/// The rows of the folders `found` in `tree`, flat: each with the folder it is in beside it,
/// and marked when it is the folder the tree follows.
pub fn found_rows(tree: &Tree, found: &[NodeId]) -> Vec<(NodeId, TreeRow)> {
    found
        .iter()
        .enumerate()
        .filter_map(|(number, &id)| {
            let node = tree.node(id)?;
            let info = node
                .path
                .parent()
                .map(|folder| short_path(&folder.to_string(), FOUND_PLACE_CHARS))
                .unwrap_or_default();
            let row = TreeRow {
                label: node.label.as_str().into(),
                depth: 0,
                head: SectionHead::None,
                is_place: false,
                is_drive: false,
                is_collection: false,
                worn: 0,
                is_trash: false,
                ejects: false,
                ejecting: false,
                icon: "folder".into(),
                info: info.into(),
                fill: 0.0,
                expandable: false,
                expanded: false,
                selected: tree.target() == Some(&node.path),
                dimmed: false,
                hidden: node.attributes.contains(Attributes::HIDDEN),
                kind: RowKind::Folder,
                row: i32::try_from(number).unwrap_or(i32::MAX),
                is_favorite: false,
                favorite: -1,
                favorite_last: false,
                can_up: false,
                can_down: false,
                recent: -1,
            };
            Some((id, row))
        })
        .collect()
}

/// One step that turns a list into another, as Slint's model notifications take them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowChange {
    /// `count` rows go from position `at`.
    Removed { at: usize, count: usize },
    /// `count` rows come at position `at`.
    Added { at: usize, count: usize },
    /// The row at position `at` of the new list shows something else under the same name.
    Changed { at: usize },
}

/// The steps that turn `old` into `new`, where a row is known by its `key` (unique in a
/// list: a file's name, a tree node): first the removals and additions, each at its position
/// in the list as the steps before it have left it, then the changes, at positions in `new`.
/// A row that moved is removed and added. `None` when there are more than 512 steps
/// (`MAX_ROW_CHANGES`), which a fresh start shows faster.
pub fn diff_rows<'a, T: PartialEq, K: Eq + Hash>(
    old: &'a [T],
    new: &'a [T],
    key: impl Fn(&'a T) -> K,
) -> Option<Vec<RowChange>> {
    // The rows that are the same at both ends need no step, and no lookup.
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);

    let position: HashMap<K, usize> = new
        .iter()
        .enumerate()
        .map(|(j, row)| (key(row), j))
        .collect();
    let mut steps: Vec<RowChange> = Vec::new();
    let mut changed = Vec::new();
    // `i` walks `old`, `j` walks `new`, and `at` is where the list being changed is: every
    // row before it is already as in `new`.
    let (mut i, mut j, mut at) = (0, 0, head);
    while i < old.len() || j < new.len() {
        if steps.len() + changed.len() > MAX_ROW_CHANGES {
            return None;
        }
        if let Some(row) = old.get(i) {
            // Gone, or met earlier in `new` (it moved up and was added there).
            let stays = position.get(&key(row)).is_some_and(|&p| p >= j);
            if !stays {
                match steps.last_mut() {
                    Some(RowChange::Removed { at: last, count }) if *last == at => *count += 1,
                    _ => steps.push(RowChange::Removed { at, count: 1 }),
                }
                i += 1;
                continue;
            }
        }
        let same_name = old.get(i).is_some_and(|row| key(row) == key(&new[j]));
        if !same_name {
            match steps.last_mut() {
                Some(RowChange::Added { at: first, count }) if *first + *count == at => {
                    *count += 1;
                }
                _ => steps.push(RowChange::Added { at, count: 1 }),
            }
            at += 1;
            j += 1;
            continue;
        }
        if old[i] != new[j] {
            changed.push(RowChange::Changed { at });
        }
        i += 1;
        j += 1;
        at += 1;
    }
    steps.extend(changed);
    (steps.len() <= MAX_ROW_CHANGES).then_some(steps)
}

/// What a look at the rows alone tells of a change of the list ([`rows_added`]).
#[derive(Debug, PartialEq, Eq)]
enum Added {
    /// Rows only came: the steps that put them in.
    Steps(Vec<RowChange>),
    /// Rows only came, so far as was looked at, at more than [`MAX_ROW_CHANGES`] places: a
    /// fresh start of the list shows that faster.
    TooMany,
    /// A row went, moved or changed: [`diff_rows`] tells how.
    NotOnly,
}

/// The steps that turn `old` into `new` when rows only came and those there are the very same
/// (`same`), in their order: what a search finds. It looks no name up, so it is cheap for a long
/// list.
fn rows_added<T: PartialEq>(old: &[T], new: &[T], same: impl Fn(&T, &T) -> bool) -> Added {
    let mut steps: Vec<RowChange> = Vec::new();
    let mut there = old.iter().peekable();
    for (at, row) in new.iter().enumerate() {
        if let Some(old) = there.next_if(|old| same(old, row)) {
            if old != row {
                return Added::NotOnly;
            }
            continue;
        }
        match steps.last_mut() {
            Some(RowChange::Added { at: first, count }) if *first + *count == at => *count += 1,
            _ => steps.push(RowChange::Added { at, count: 1 }),
        }
        if steps.len() > MAX_ROW_CHANGES {
            return Added::TooMany;
        }
    }
    if there.next().is_some() {
        return Added::NotOnly;
    }
    Added::Steps(steps)
}

/// The row the list shows for `entry`, not dimmed. Only a file has a size here, and only one that is there; a time that is not
/// known (the creation time on a file system that keeps none) or beyond what can be shown shows
/// nothing.
pub fn file_row(entry: &Entry, selected: bool, tz: &TimeZone, show_extensions: bool) -> FileRow {
    let time = |time: Option<std::time::SystemTime>| -> SharedString {
        time.map(|time| format_time_in(time, tz))
            .unwrap_or_default()
            .into()
    };
    let name = shown_name(entry, show_extensions);
    FileRow {
        select: words::row_select(&name).into(),
        name: name.into(),
        size: if entry.kind == EntryKind::File && entry.missing.is_none() {
            format_size(entry.size).into()
        } else {
            SharedString::new()
        },
        modified: time(entry.modified),
        created: time(entry.created),
        accessed: time(entry.accessed),
        // The folder the row is in, which the list knows ([`FileRows::set_parent`]).
        path: SharedString::new(),
        original: entry
            .origin
            .as_deref()
            .map(|origin| origin.display().to_string())
            .unwrap_or_default()
            .into(),
        deleted: time(entry.deleted),
        // What is in the file, which the list knows ([`FileRows::know`]).
        dimensions: SharedString::new(),
        taken: SharedString::new(),
        plays: SharedString::new(),
        artist: SharedString::new(),
        album: SharedString::new(),
        pages: SharedString::new(),
        // The label and the tags, which the list knows ([`FileRows::wear`]).
        label_name: SharedString::new(),
        tag_names: SharedString::new(),
        label: 0,
        tagged: false,
        worn: SharedString::new(),
        kind: kind_label(entry).into(),
        extension: file_extension(entry)
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .unwrap_or_default()
            .into(),
        attributes: attribute_letters(entry.attributes).into(),
        icon: file_icon(entry).into(),
        is_dir: entry.kind == EntryKind::Dir,
        is_link: entry.kind == EntryKind::Symlink,
        // No bar; a drive of 내 PC has one ([`FileRows::set_drives`]).
        fill: -1.0,
        selected,
        hidden: entry.attributes.contains(Attributes::HIDDEN),
        cut: false,
        // The list looks at split names where it marks them ([`FileRows::set_mark_split_names`]).
        tag: match entry.missing {
            None => 0,
            Some(Missing::Gone) => 2,
            Some(Missing::Offline) => 3,
        },
        cloud: match entry.cloud {
            None => 0,
            Some(Cloud::Online) => 1,
            Some(Cloud::Local) => 2,
            Some(Cloud::Kept) => 3,
        },
        // Finder's tags, which the list knows too.
        dots: 0,
        tags: SharedString::new(),
        thumb: slint::Image::default(),
        // The list has the system's icons too.
        own_icon: slint::Image::default(),
        badge: false,
        // The list knows whether it is by folder ([`FileRows`]).
        group: 0,
        way: SharedString::new(),
        hue: i32::try_from(Hue::of_entry(entry) as usize).unwrap_or(0),
        // The list knows its largest item, and the sizes of its folders.
        share: 0.0,
        part: 0.0,
        size_stale: false,
        size_spoken: SharedString::new(),
    }
}

/// The dots of `tags` as the list takes them (`TagDots`): the colors of the first three that have
/// one, each a digit to the base 8, the first one the lowest.
fn dots(tags: &[Tag]) -> i32 {
    let colors = tags.iter().map(|tag| match tag.color {
        TagColor::None => 0,
        TagColor::Gray => 1,
        TagColor::Green => 2,
        TagColor::Purple => 3,
        TagColor::Blue => 4,
        TagColor::Yellow => 5,
        TagColor::Red => 6,
        TagColor::Orange => 7,
    });
    let shown = colors.filter(|color| *color != 0).take(3);
    shown
        .zip([1, 8, 64])
        .map(|(color, digit)| color * digit)
        .sum()
}

/// The path row of `ancestors` (the root first, the folder itself last).
pub fn crumbs(ancestors: &[VPath]) -> Vec<Crumb> {
    crumbs_in(ancestors, &Stickers::default())
}

/// [`crumbs`], with the names that the labels have in `stickers`.
fn crumbs_in(ancestors: &[VPath], stickers: &Stickers) -> Vec<Crumb> {
    ancestors
        .iter()
        .zip(0..)
        .map(|(path, index)| {
            let label = if is_gathered(path) {
                place_text(path, stickers)
            } else {
                folder_label(path)
            };
            Crumb {
                subfolders: words::crumb_subfolders(&label).into(),
                label: label.into(),
                index,
            }
        })
        .collect()
}

/// The space line of `place` and the used share of its drive (0..1): a drive shows how full
/// it is when the system tells; a favorite shows nothing.
pub fn place_space(place: &Place) -> (String, f32) {
    match (place.kind, place.space) {
        (PlaceKind::Drive, Some(space)) if space.total > 0 => {
            let used = space.total.saturating_sub(space.available);
            #[expect(
                clippy::cast_precision_loss,
                reason = "a share of a drive needs no more than f32 precision"
            )]
            let fill = used as f32 / space.total as f32;
            (words::drive_space(space.available, space.total), fill)
        }
        _ => (String::new(), 0.0),
    }
}

/// What the screen knows the place of `folder` by (`PaneView.place`): 0 a folder, 1 the trash,
/// 2 the computer, 3 a collection, 4 what has one label, 5 what has one tag.
pub fn place_number(folder: &VPath) -> i32 {
    match rf_vfs::ShellPlace::of(folder) {
        None => match gathered_at(folder) {
            None => 0,
            Some(Gathered::Collection(_)) => 3,
            Some(Gathered::Wears(Wears::Label(_))) => 4,
            Some(Gathered::Wears(Wears::Tag(_))) => 5,
        },
        Some(rf_vfs::ShellPlace::Trash) => 1,
        Some(rf_vfs::ShellPlace::Computer) => 2,
    }
}

/// The thumbnail view's size as the screen takes it (`PaneView.thumb-size`); 0 in another view.
fn thumb_size_number(mode: ViewMode) -> i32 {
    mode.thumb_size()
        .and_then(|size| i32::try_from(size).ok())
        .unwrap_or(0)
}

/// The chips beside the filter box are `chips` now: `window` is told when they are others.
pub fn show_chips(window: &MainWindow, chips: Vec<WornChip>) {
    let chips = chips.into_iter().map(|chip| FilterChip {
        text: chip.text.into(),
        says: chip.says.into(),
        drops: chip.drops.into(),
    });
    let chips: Vec<FilterChip> = chips.collect();
    if !window.get_filter_chips().iter().eq(chips.iter().cloned()) {
        window.set_filter_chips(ModelRc::new(VecModel::from(chips)));
    }
}

/// The number of the column of the file list that sorts by `key` ([`Column::number`]: 0 name,
/// 1 size, 2 modified, 3 kind, 4 created, 5 extension, 7 accessed).
pub fn sort_column(key: SortKey) -> i32 {
    Column::of_key(key).number()
}

/// The key that the column numbered `column` sorts by; `None` for no column, or the
/// attributes, which sort nothing.
pub fn sort_key(column: i32) -> Option<SortKey> {
    Column::from_number(column)?.sort_key()
}

/// The place of the state that a drag over `place` names, with the pane or tree `side` and the
/// row or tab `index` of the window (`drop-check`, `spot-at`); `None` for a negative tab or tree
/// row. The favorites are one list, whichever tree shows it.
pub fn spot_of(place: DropPlace, side: i32, index: i32) -> Option<DropSpot> {
    let side = if side == 1 { RIGHT } else { LEFT };
    let index = usize::try_from(index).ok();
    Some(match place {
        DropPlace::List => DropSpot::Pane { side, row: index },
        DropPlace::Tab => DropSpot::Tab {
            side,
            index: index?,
        },
        DropPlace::Tree => DropSpot::Tree {
            tree: side,
            row: index?,
        },
        DropPlace::Favorites => DropSpot::Favorites { index },
        DropPlace::Convert => DropSpot::Convert,
    })
}

/// The place under the point `at` of the window's content, for a drag of another app: the
/// window's `spot-at`, which finds it by the reckoning of each place's own drop area (the rows
/// and the items of a list, the tabs of a strip). `None` where nothing takes drops, and while a
/// dialog, quick look or a menu of the window shows over it. See [`drop_place`].
///
/// # Preconditions
///
/// No drag of Slint's (a drag of rows or of a tab) is under way, `DragPointer.over`: over the
/// tree the window takes one move of the pointer ([`drop_place`]), which Slint would make a
/// step of that drag. While one is, the tree is not looked at, and its rows give `None`.
pub fn drop_spot(window: &MainWindow, at: WindowPoint) -> Option<DropSpot> {
    spot_found(&drop_place(window, at))
}

/// The place under the point `at` of the window's content, as `spot-at` names it, whether a
/// drop there takes the drag or not ([`drop_spot`] in the window's words): for the list or the
/// tree that scrolls under a drag of another app held near its ends (DND-08).
///
/// The rows of the tree differ in height (a head above the first favorite and the first drive,
/// a drive's space bar), and its list places the rows it has not drawn by their average
/// height, so no reckoning from outside them finds the one under a point: over the tree, the
/// pointer moves there first (a `PointerMoved` of the window), and the row under it says it is
/// the one (`pointed-row`), by Slint's own hit test. That changes only which row shows the
/// pointer over it, as a move of the mouse there would. Not while a drag of Slint's is under
/// way (see [`drop_spot`]'s preconditions): the tree's row is then -1, none.
pub fn drop_place(window: &MainWindow, at: WindowPoint) -> DropAt {
    let mut found = window.invoke_spot_at(at.x, at.y);
    if found.found && in_sidebar(found.place) {
        window.invoke_forget_tree_pointer();
        // While a drag of Slint's is under way the pointer cannot be moved to ask: the point is
        // in the tree, and nothing more is known of it (not its empty part, which a pointer
        // that was moved there and found no row would say).
        if window.global::<DragPointer<'_>>().get_over() {
            return DropAt {
                found: true,
                place: DropPlace::Tree,
                side: 0,
                index: -1,
            };
        }
        let position = slint::LogicalPosition::new(at.x, at.y);
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
        found = window.invoke_spot_at(at.x, at.y);
    }
    found
}

/// Whether `place` is one of the sidebar's: a row of its tree, or the list of favorites in it.
pub fn in_sidebar(place: DropPlace) -> bool {
    matches!(place, DropPlace::Tree | DropPlace::Favorites)
}

/// The pointer that [`drop_place`] moved over the tree leaves the window again (a
/// `PointerExited`, as when the mouse leaves it), so that no row of the tree stays shown as
/// under the mouse after a drag of another app has passed over it. Not while a drag of Slint's
/// is under way, to which no move of `drop_place` went.
pub fn leave_tree(window: &MainWindow) {
    if !window.global::<DragPointer<'_>>().get_over() {
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerExited);
    }
}

/// The place of the state that `found` names ([`spot_of`]); `None` for none.
pub fn spot_found(found: &DropAt) -> Option<DropSpot> {
    found
        .found
        .then(|| spot_of(found.place, found.side, found.index))
        .flatten()
}

/// `spot` as the window names it ([`spot_of`] the other way round), for the frame of the place
/// a drag of another app takes; not `found` for none.
pub fn drop_at(spot: Option<DropSpot>) -> DropAt {
    let number = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
    let (place, side, index) = match spot {
        None => return DropAt::default(),
        Some(DropSpot::Pane { side, row }) => (DropPlace::List, side, row.map_or(-1, number)),
        Some(DropSpot::Tab { side, index }) => (DropPlace::Tab, side, number(index)),
        Some(DropSpot::Tree { tree, row }) => (DropPlace::Tree, tree, number(row)),
        Some(DropSpot::Favorites { index }) => {
            (DropPlace::Favorites, LEFT, index.map_or(-1, number))
        }
        Some(DropSpot::Convert) => (DropPlace::Convert, LEFT, 0),
    };
    DropAt {
        found: true,
        place,
        side: number(side),
        index,
    }
}

/// What the payload of a drag of rows holds: the id under which the state noted the items
/// ([`AppState::drag_id`](crate::state::AppState::drag_id)). It stays in this app: no path
/// goes through the system's drag and drop.
#[derive(Debug)]
struct DragToken(u64);

/// The payload of a drag whose items the state noted under `id`.
pub fn drag_payload(id: u64) -> DataTransfer {
    let mut data = DataTransfer::default();
    data.set_user_data(Rc::new(DragToken(id)));
    data
}

/// The id a drag's payload carries; 0, which no drag has, for a payload not made by
/// [`drag_payload`].
pub fn drag_id(data: &DataTransfer) -> u64 {
    data.user_data()
        .and_then(|value| value.downcast::<DragToken>().ok())
        .map_or(0, |token| token.0)
}

/// What the payload of a drag of a tab holds: the id of the tab
/// ([`Tab::id`](crate::pane::Tab::id)). Like a drag of rows, it stays in this app.
#[derive(Debug)]
struct TabToken(u64);

/// The payload of a drag of the tab whose id is `id`.
pub fn tab_payload(id: u64) -> DataTransfer {
    let mut data = DataTransfer::default();
    data.set_user_data(Rc::new(TabToken(id)));
    data
}

/// The id of the tab a drag's payload carries; `None` for a payload not made by
/// [`tab_payload`] (a drag of rows, or one from elsewhere).
pub fn tab_id(data: &DataTransfer) -> Option<u64> {
    data.user_data()
        .and_then(|value| value.downcast::<TabToken>().ok())
        .map(|token| token.0)
}

/// What the payload of a drag of a favorite holds: its place in the list and its folder (so that
/// a list that changed since the press is not mistaken for the one it was dragged from). Like the
/// others, it stays in this app.
#[derive(Debug)]
struct FavoriteToken {
    index: usize,
    folder: String,
}

/// The payload of a drag of the favorite at `index`, whose folder is `folder` (as the settings
/// keep it).
pub fn favorite_payload(index: usize, folder: &str) -> DataTransfer {
    let mut data = DataTransfer::default();
    data.set_user_data(Rc::new(FavoriteToken {
        index,
        folder: folder.to_owned(),
    }));
    data
}

/// The place in the list and the folder of the favorite a drag's payload carries; `None` for a
/// payload not made by [`favorite_payload`].
pub fn favorite_dragged(data: &DataTransfer) -> Option<(usize, String)> {
    data.user_data()
        .and_then(|value| value.downcast::<FavoriteToken>().ok())
        .map(|token| (token.index, token.folder.clone()))
}

/// What the window answers a drag over a place where a drop does `choice`, which its pointer
/// shows: a copy, a move (the menu of 놓을 때 묻기 too, which takes the drop), a link, or none.
pub fn drop_action(choice: DropChoice) -> DragAction {
    match choice {
        DropChoice::Do(DropEffect::Copy) => DragAction::Copy,
        DropChoice::Do(DropEffect::Move) | DropChoice::Ask => DragAction::Move,
        DropChoice::Do(DropEffect::Link) => DragAction::Link,
        DropChoice::Refuse(_) => DragAction::None,
    }
}

/// The modifier keys winit tells (`ModifiersChanged`), as a drop's rule reads them: ⌘ on macOS
/// and the Windows key are `logo`.
pub fn drag_mods(state: ModifiersState) -> DragMods {
    DragMods {
        ctrl: state.control_key(),
        shift: state.shift_key(),
        alt: state.alt_key(),
        logo: state.super_key(),
    }
}

/// Whether the pointer at `position` (winit's, in physical pixels of the window's content) is
/// beyond an edge of the window of `size`: a drag holds the pointer, so the window hears of it
/// there, though nothing in the window is under it.
pub fn outside_window(position: PhysicalPosition<f64>, size: PhysicalSize) -> bool {
    position.x < 0.0
        || position.y < 0.0
        || position.x >= f64::from(size.width)
        || position.y >= f64::from(size.height)
}

/// The number of `default` among the items of 보기 ▸ 설정 ▸ 끌어 놓기: 0 이동, 1 복사, 2 OS
/// 방식, 3 매번 묻기.
pub fn drag_default_number(default: DragDefault) -> i32 {
    match default {
        DragDefault::Move => 0,
        DragDefault::Copy => 1,
        DragDefault::System => 2,
        DragDefault::Ask => 3,
    }
}

/// The default whose item is number `number` ([`drag_default_number`]); `None` for no item.
pub fn drag_default_of(number: i32) -> Option<DragDefault> {
    match number {
        0 => Some(DragDefault::Move),
        1 => Some(DragDefault::Copy),
        2 => Some(DragDefault::System),
        3 => Some(DragDefault::Ask),
        _ => None,
    }
}

/// The number of the item of the filter box's menu that `by` is (the window's `filter-by`,
/// `state::pane_menus::filter_menu`).
pub fn filter_by_number(by: FilterBy) -> i32 {
    match by {
        FilterBy::Wildcards => 0,
        FilterBy::Text => 1,
        FilterBy::Regex => 2,
    }
}

/// The number of the item of 보기 ▸ 설정 ▸ 밖에서 연 폴더 that `open_in` is (the window's
/// `open-in`): 0 새 탭, 1 새 창, 2 활성 패널.
pub fn open_in_number(open_in: OpenIn) -> i32 {
    match open_in {
        OpenIn::Tab => 0,
        OpenIn::Window => 1,
        OpenIn::Pane => 2,
    }
}

/// The place whose item is number `number` ([`open_in_number`]); `None` for no item.
pub fn open_in_of(number: i32) -> Option<OpenIn> {
    match number {
        0 => Some(OpenIn::Tab),
        1 => Some(OpenIn::Window),
        2 => Some(OpenIn::Pane),
        _ => None,
    }
}

/// The way of the visit history's menu the window names `number` (0 behind, 1 ahead); `None`
/// for both, the menu of its key (-1).
pub fn way_of(number: i32) -> Option<Way> {
    match number {
        0 => Some(Way::Back),
        1 => Some(Way::Forward),
        _ => None,
    }
}

/// The lines of the visit history's menu of the active pane's tab (NAV-04), each with the
/// folder it names: the folders `way` goes, nearest first; with no way (its key), the
/// [`HISTORY_KEY_MENU`] nearest ahead, the farthest of them first, then the current folder
/// (checked, off), then the nearest behind, the nearest first, as File Explorer's list of
/// recent locations has them, in no more lines than a menu of one way. Each line is the
/// folder's name and the folder it is in.
pub fn visit_rows(state: &AppState, way: Option<Way>) -> Vec<(VisitEntry, TabPlace)> {
    let line = |place: &TabPlace, number: i32, index: usize| {
        let entry = VisitEntry {
            title: visit_title(place, state.stickers()).into(),
            way: number,
            index: i32::try_from(index).unwrap_or(i32::MAX),
        };
        (entry, place.clone())
    };
    let lines = |way: Way, number: i32, most: usize| {
        state
            .history_entries(way)
            .iter()
            .take(most)
            .enumerate()
            .map(|(index, place)| line(place, number, index))
            .collect::<Vec<_>>()
    };
    match way {
        Some(Way::Back) => lines(Way::Back, 0, HISTORY_MENU),
        Some(Way::Forward) => lines(Way::Forward, 1, HISTORY_MENU),
        None => {
            let mut rows: Vec<(VisitEntry, TabPlace)> = lines(Way::Forward, 1, HISTORY_KEY_MENU)
                .into_iter()
                .rev()
                .collect();
            let current = state.panes()[state.active()].active_tab().place();
            rows.push(line(&current, -1, 0));
            rows.extend(lines(Way::Back, 0, HISTORY_KEY_MENU));
            rows
        }
    }
}

/// How many characters of the folder a line of the visit history's menu is in show; the middle
/// of a longer path is left out.
const VISIT_PLACE_CHARS: usize = 48;

/// The line of `place` in the visit history's menu ([`words::history_entry`]), as it is: the menu
/// the app draws shows a folder `R&D` as `R&D`. A list of what is below a folder says so after
/// the folder's name ([`tab_title`]). A label is called as `stickers` say.
pub fn visit_title(place: &TabPlace, stickers: &Stickers) -> String {
    let path = &place.folder;
    let parent = path
        .shown_name()
        .and(path.above())
        .map(|parent| short_path(&parent.to_string(), VISIT_PLACE_CHARS));
    let title = tab_title(path, place.asked.as_ref(), stickers);
    words::history_entry(&title, parent.as_deref())
}

/// The name of a place on its tab and in the visit history's menu: the folder's
/// ([`place_label`]), and that it is what is below the folder (`asked`) after it.
fn tab_title(folder: &VPath, asked: Option<&Asked>, stickers: &Stickers) -> String {
    let name = place_label(folder, stickers);
    match asked {
        Some(asked) => words::deep_place(&name, asked),
        None => name,
    }
}

/// A property of the window's words (the `Tr` global, `ui/tr.slint`): the key of its message in
/// `ui.ftl`, which is its name, then how to set it and how to read it.
type TrProperty = (
    &'static str,
    fn(&Tr<'_>, SharedString),
    fn(&Tr<'_>) -> SharedString,
);

/// Every property of `Tr`, in the order of `ui/tr.slint`, as the build lists them (build.rs).
static TR_PROPERTIES: &[TrProperty] = &include!(concat!(env!("OUT_DIR"), "/tr_properties.rs"));

/// The keys of the window's words, one for each property of `Tr` (the names of its properties),
/// in the order of `ui/tr.slint`.
pub fn tr_keys() -> impl Iterator<Item = &'static str> {
    TR_PROPERTIES.iter().map(|&(key, _, _)| key)
}

/// Gives `window` its words in the language of the run (I18N-01): every property of its `Tr`,
/// from `ui.ftl`. A global is per window, so each window, the tray icon too, is given them right
/// after it is made: [`new_main_window`], [`new_notice_window`], [`new_job_window`],
/// [`new_photo_window`], [`new_text_window`], [`new_pdf_window`], [`new_compare_window`],
/// [`new_dups_window`], [`new_usage_window`] and [`new_job_tray`] make them so, and nothing else
/// makes them. When the language changes, the controller gives each window that is there its words
/// again (`Controller::reword`).
pub fn speak<'a, W>(window: &'a W)
where
    Tr<'a>: slint::Global<'a, W>,
{
    fill_words(window, |key| i18n::t(key, &[]));
}

/// Gives `window` the words of `words` ([`speak`] in a language of its own): for the tests of
/// the screens in English, where the language of the run stays Korean.
pub fn speak_in<'a, W>(window: &'a W, words: &Localizer)
where
    Tr<'a>: slint::Global<'a, W>,
{
    fill_words(window, |key| words.text(key, &[]));
}

/// Sets every property of `window`'s `Tr` to `text` of its key.
fn fill_words<'a, W>(window: &'a W, text: impl Fn(&str) -> String)
where
    Tr<'a>: slint::Global<'a, W>,
{
    let tr = <Tr<'a> as slint::Global<'a, W>>::get(window);
    for (key, set, _) in TR_PROPERTIES {
        set(&tr, text(key).into());
    }
}

/// The word of `key` (a property of `ui/tr.slint`) that `window` shows now ([`speak`]): for the
/// items Rust makes of a menu the app draws (`controller::menus`). Empty for a key that is not
/// there.
pub fn word<'a, W>(window: &'a W, key: &str) -> String
where
    Tr<'a>: slint::Global<'a, W>,
{
    let tr = <Tr<'a> as slint::Global<'a, W>>::get(window);
    TR_PROPERTIES
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, _, get)| get(&tr).to_string())
        .unwrap_or_default()
}

/// The words `window` shows ([`speak`]), each with its key, in the order of `ui/tr.slint`: for
/// the tests.
pub fn spoken<'a, W>(window: &'a W) -> Vec<(&'static str, SharedString)>
where
    Tr<'a>: slint::Global<'a, W>,
{
    let tr = <Tr<'a> as slint::Global<'a, W>>::get(window);
    TR_PROPERTIES
        .iter()
        .map(|(key, _, get)| (*key, get(&tr)))
        .collect()
}

/// The main window, with its words ([`speak`]).
pub fn new_main_window() -> Result<MainWindow, slint::PlatformError> {
    let window = MainWindow::new()?;
    speak(&window);
    controller::menus::wire(&window);
    Ok(window)
}

/// The small window of a notice, with its words ([`speak`]).
pub fn new_notice_window() -> Result<NoticeWindow, slint::PlatformError> {
    let window = NoticeWindow::new()?;
    speak(&window);
    Ok(window)
}

/// The job panel's own window (LAY-09), with its words ([`speak`]).
pub fn new_job_window() -> Result<JobWindow, slint::PlatformError> {
    let window = JobWindow::new()?;
    speak(&window);
    Ok(window)
}

/// The photo viewer's window (VIEW-04), with its words ([`speak`]).
pub fn new_photo_window() -> Result<PhotoWindow, slint::PlatformError> {
    let window = PhotoWindow::new()?;
    speak(&window);
    Ok(window)
}

/// The text viewer's window (VIEW-06), with its words ([`speak`]).
pub fn new_text_window() -> Result<TextWindow, slint::PlatformError> {
    let window = TextWindow::new()?;
    speak(&window);
    Ok(window)
}

/// The PDF viewer's window (VIEW-05), with its words ([`speak`]).
pub fn new_pdf_window() -> Result<PdfWindow, slint::PlatformError> {
    let window = PdfWindow::new()?;
    speak(&window);
    Ok(window)
}

/// The window that compares two folders (SYNC), with its words ([`speak`]).
pub fn new_compare_window() -> Result<CompareWindow, slint::PlatformError> {
    let window = CompareWindow::new()?;
    speak(&window);
    size_dates(&window);
    Ok(window)
}

/// The dates of `window` have the room they need as they are written now.
pub fn size_dates(window: &CompareWindow) {
    window.set_date_width(date_width());
}

/// The width a date needs as dates are written now, in logical pixels.
pub fn date_width() -> f32 {
    let width = Column::Modified.default_width();
    f32::from(u16::try_from(width).unwrap_or(u16::MAX))
}

/// The window that finds duplicate files (DUP), with its words ([`speak`]).
pub fn new_dups_window() -> Result<DupsWindow, slint::PlatformError> {
    let window = DupsWindow::new()?;
    speak(&window);
    window.set_date_width(date_width());
    let fit =
        |place: SharedString, cells| words::dups_place(&place, usize::try_from(cells).unwrap_or(0));
    window
        .global::<PlaceFit<'_>>()
        .on_fit(move |place, cells| fit(place, cells).into());
    Ok(window)
}

/// The keys on `os` of the buttons of the window that finds duplicate files.
pub fn dups_keys(os: Os) -> DupsKeys {
    let key = |key: DupsKey| SharedString::from(keys::dups_shortcut(key, os));
    DupsKeys {
        find: key(DupsKey::Find),
        trash: key(DupsKey::Trash),
    }
}

/// The window that shows what takes the room of a disk, with its words ([`speak`]).
pub fn new_usage_window() -> Result<UsageWindow, slint::PlatformError> {
    let window = UsageWindow::new()?;
    speak(&window);
    Ok(window)
}

/// The keys on `os` of the buttons of that window.
pub fn usage_keys(os: Os) -> UsageKeys {
    let key = |key: UsageKey| SharedString::from(keys::usage_shortcut(key, os));
    UsageKeys {
        up: key(UsageKey::Leave),
        again: key(UsageKey::Again),
        show: key(UsageKey::Show),
    }
}

/// The keys on `os` of the buttons of the window that compares two folders.
pub fn compare_keys(os: Os) -> CompareKeys {
    let key = |key: CompareKey| SharedString::from(keys::compare_shortcut(key, os));
    CompareKeys {
        again: key(CompareKey::Again),
        sync: key(CompareKey::Sync),
    }
}

/// The keys on `os` of the PDF viewer's buttons.
pub fn pdf_keys(os: Os) -> PdfKeys {
    let key = |key: PdfKey| SharedString::from(keys::pdf_shortcut(key, os));
    PdfKeys {
        go_to_page: key(PdfKey::GoToPage),
        smaller: key(PdfKey::Smaller),
        larger: key(PdfKey::Larger),
        fit_width: key(PdfKey::FitWidth),
        fit_page: key(PdfKey::FitPage),
        pairs: key(PdfKey::Pairs),
        side: key(PdfKey::Side),
        copy: key(PdfKey::Copy),
        print: key(PdfKey::Print),
        find: key(PdfKey::Find),
        find_next: key(PdfKey::FindNext),
        find_previous: key(PdfKey::FindPrevious),
        full_screen: key(PdfKey::FullScreen),
    }
}

/// The keys on `os` of the text viewer's buttons.
pub fn text_keys(os: Os) -> TextKeys {
    let key = |key: TextKey| SharedString::from(keys::text_shortcut(key, os));
    TextKeys {
        find: key(TextKey::Find),
        find_next: key(TextKey::FindNext),
        find_previous: key(TextKey::FindPrevious),
        encodings: key(TextKey::Encodings),
        wrap: key(TextKey::Wrap),
        smaller: key(TextKey::Smaller),
        larger: key(TextKey::Larger),
        full_screen: key(TextKey::FullScreen),
    }
}

/// The keys on `os` of the photo viewer's buttons.
pub fn photo_keys(os: Os) -> PhotoKeys {
    let key = |key: ViewerKey| SharedString::from(keys::viewer_shortcut(key, os));
    PhotoKeys {
        previous: key(ViewerKey::Previous),
        next: key(ViewerKey::Next),
        smaller: key(ViewerKey::Smaller),
        larger: key(ViewerKey::Larger),
        fit: key(ViewerKey::Fit),
        actual: key(ViewerKey::Actual),
        turn_left: key(ViewerKey::TurnLeft),
        turn_right: key(ViewerKey::TurnRight),
        slideshow: key(ViewerKey::Slideshow),
        facts: key(ViewerKey::Facts),
        full_screen: key(ViewerKey::FullScreen),
    }
}

/// What shows behind a see-through photo, side by side: four squares, two of each of two light
/// greys, which tell what is see-through in every theme.
pub fn see_through_pattern() -> slint::Image {
    const SQUARE: usize = 8;
    const LIGHT: slint::Rgb8Pixel = slint::Rgb8Pixel::new(255, 255, 255);
    const DARK: slint::Rgb8Pixel = slint::Rgb8Pixel::new(222, 222, 222);
    let mut pixels = slint::SharedPixelBuffer::new(16, 16);
    for (at, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (column, row) = (at % (2 * SQUARE) / SQUARE, at / (2 * SQUARE) / SQUARE);
        *pixel = if column == row { LIGHT } else { DARK };
    }
    slint::Image::from_rgb8(pixels)
}

/// `length` in logical pixels as the screens take it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a place on a screen: a part of a pixel is lost at most"
)]
pub fn length(length: f64) -> f32 {
    length as f32
}

/// The tray icon (XFER-15), with the words of its menu ([`speak`]).
pub fn new_job_tray() -> Result<JobTray, slint::PlatformError> {
    let tray = JobTray::new()?;
    speak(&tray);
    Ok(tray)
}

/// Gives the window's toolbar, tooltips and menus the keys of their commands on `os`, from the
/// shortcut table (KEY-03), and the hint of quick look the key that closes it.
pub fn show_shortcuts(window: &MainWindow, os: Os) {
    let shown = window.global::<Shortcuts<'_>>();
    let key =
        |command: Command| SharedString::from(keys::shortcut(&command, os).unwrap_or_default());
    shown.set_back(key(Command::Back));
    shown.set_forward(key(Command::Forward));
    shown.set_visits_menu(key(Command::HistoryMenu));
    shown.set_up(key(Command::Up));
    shown.set_new_folder(key(Command::NewFolder));
    shown.set_copy_to(key(Command::CopyTo));
    shown.set_move_to(key(Command::MoveTo));
    shown.set_trash(key(Command::Trash));
    shown.set_delete_permanently(key(Command::DeletePermanently));
    shown.set_empty_trash(key(Command::EmptyTrash));
    shown.set_rename(key(Command::Rename));
    shown.set_undo(key(Command::Undo));
    shown.set_redo(key(Command::Redo));
    shown.set_open(key(Command::Open));
    shown.set_toggle_hidden(key(Command::ToggleHidden));
    shown.set_view_menu(key(Command::ViewMenu));
    shown.set_filter(key(Command::FocusFilter));
    shown.set_new_tab(key(Command::NewTab));
    shown.set_close_tab(key(Command::CloseTab));
    shown.set_reopen_tab(key(Command::ReopenTab));
    shown.set_move_tab_left(key(Command::MoveTabLeft));
    shown.set_move_tab_right(key(Command::MoveTabRight));
    shown.set_new_window(key(Command::NewWindow));
    shown.set_close_window(key(Command::CloseWindow));
    shown.set_quit(key(Command::Quit));
    shown.set_toggle_tree(key(Command::ToggleTree));
    shown.set_focus_tree(key(Command::FocusTree));
    shown.set_toggle_preview(key(Command::TogglePreview));
    shown.set_toggle_dual_pane(key(Command::ToggleDualPane));
    shown.set_toggle_split(key(Command::ToggleSplit));
    shown.set_swap_panes(key(Command::SwapPanes));
    shown.set_same_folder(key(Command::SameFolderInOther));
    shown.set_sync_navigation(key(Command::SyncNavigation));
    shown.set_compare_folders(key(Command::CompareFolders));
    shown.set_find_dups(key(Command::FindDups));
    shown.set_view_details(key(Command::ViewDetails));
    shown.set_view_list(key(Command::ViewList));
    shown.set_view_small_icons(key(Command::ViewSmallIcons));
    shown.set_view_medium_icons(key(Command::ViewMediumIcons));
    shown.set_view_large_icons(key(Command::ViewLargeIcons));
    shown.set_fit_columns(key(Command::FitColumns));
    shown.set_select_all(key(Command::SelectAll));
    shown.set_clear_selection(key(Command::ClearSelection));
    shown.set_invert_selection(key(Command::InvertSelection));
    shown.set_select_pattern(key(Command::SelectPattern));
    shown.set_select_same_extension(key(Command::SelectSameExtension));
    shown.set_refresh(key(Command::Refresh));
    shown.set_search(key(Command::Search));
    shown.set_flat_view(key(Command::FlatView));
    shown.set_open_location(key(Command::OpenLocation));
    shown.set_unpack(key(Command::Unpack));
    shown.set_pack(key(Command::Pack));
    shown.set_quick_look(key(Command::QuickLook));
    shown.set_view(key(Command::View));
    shown.set_cut(key(Command::Cut));
    shown.set_copy(key(Command::Copy));
    shown.set_paste(key(Command::Paste));
    shown.set_paste_move(key(Command::PasteMove));
    shown.set_copy_path(key(Command::CopyPath));
    shown.set_copy_path_form(PathForm::of_key(os).number());
    let labels = Label::ALL.map(|label| key(Command::GiveLabel(label)));
    shown.set_labels(ModelRc::from(labels));
    shown.set_label_off(key(Command::TakeLabelOff));
    shown.set_edit_tags(key(Command::EditTags));
    shown.set_properties(key(Command::Properties));
    shown.set_open_terminal(key(Command::OpenTerminal));
    shown.set_system_menu(key(Command::SystemMenu));
    show_panel_shortcuts(window, os);
    let player = |key: QuickLookKey| keys::player_shortcut(key, os);
    shown.set_player_play(player(QuickLookKey::Play).into());
    shown.set_player_mute(player(QuickLookKey::Mute).into());
    let close = key(Command::QuickLook);
    window.set_quick_look_hint(words::quick_look_hint(&close).into());
    let hint = words::quick_look_player_hint(
        &player(QuickLookKey::Play),
        &player(QuickLookKey::Back),
        &player(QuickLookKey::Ahead),
        PLAYER_STEP,
        &close,
    );
    window.set_quick_look_player_hint(hint.into());
}

/// What the bar of a sound or a video shows (`Playback.now`): `player` is how it is (`None`:
/// nothing that can play shows). Its place changes in steps as small as a bar shows, so that a view
/// equals the last one, and nothing is drawn, for most of the moments it is looked at.
pub fn player_view(player: Option<PlayerShown>) -> PlayerView {
    const STEPS: f32 = 1000.0;
    let Some(player) = player else {
        return PlayerView::default();
    };
    let length = player.length.filter(|length| !length.is_zero());
    let heard = if player.sound.muted {
        0
    } else {
        player.sound.volume
    };
    let silent = player.silent.then(words::media_silent);
    PlayerView {
        shown: true,
        playing: player.playing,
        at: length.map_or(0.0, |length| {
            (player.at.div_duration_f32(length) * STEPS).round() / STEPS
        }),
        can_seek: length.is_some() && player.trouble.is_none(),
        time: format_play_time(player.at).into(),
        length: length.map(format_play_time).unwrap_or_default().into(),
        said: words::media_said(player.at, length).into(),
        volume: f32::from(player.sound.volume) / 100.0,
        volume_said: words::volume(heard).into(),
        muted: player.sound.muted,
        trouble: player.trouble.is_some(),
        note: player
            .trouble
            .map(|why| words::no_play(why, player.kind))
            .or(silent)
            .unwrap_or_default()
            .into(),
    }
}

/// `part` (0 to 1) in whole percent.
pub fn percent_of(part: f32) -> u8 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to 100, rounded"
    )]
    let percent = (part.clamp(0.0, 1.0) * 100.0).round() as u8;
    percent
}

/// Gives a window that shows the job panel, the main one or the panel's own (LAY-09), the keys
/// on `os` of the panel's 위로 and 아래로 (KEY-03), from the panel's table
/// ([`keys::panel_shortcut`]). Each window has its own `Shortcuts`: the main window's are set
/// with the rest of its keys ([`show_shortcuts`]), and the panel's own window gets these.
pub fn show_panel_shortcuts<'a, W>(window: &'a W, os: Os)
where
    W: ComponentHandle,
    Shortcuts<'a>: slint::Global<'a, W>,
{
    let shown = window.global::<Shortcuts<'a>>();
    let key = |key: PanelKey| SharedString::from(keys::panel_shortcut(key, os).unwrap_or_default());
    shown.set_move_job_up(key(PanelKey::MoveUp));
    shown.set_move_job_down(key(PanelKey::MoveDown));
}

/// Has `window` take the tokens of its theme from here whenever it asks for them (`Theme.pick`,
/// as it starts, as its `theme-choice`, `density` or `font-scale` changes and as the system's
/// colors turn light or dark): the theme of the choice it shows ([`own_theme::tokens`]),
/// with the system's high contrast setting read then (`rf_platform::desktop::high_contrast`, a
/// quick look at a setting, never per frame), at the window's density and size of text
/// ([`theme::scaled`], THEME-07; a number it does not know is 보통 or 100 %). Each window that
/// uses `Theme` is given this once, as it is made; its `show-theme` then shows the theme before
/// its first frame.
pub fn follow_theme<W>(window: &W)
where
    W: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, W>,
{
    let weak = window.as_weak();
    window
        .global::<Theme<'_>>()
        .on_pick(move |choice, system_dark, density, font_scale| {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let choice = controller::theme_of(choice).unwrap_or_default();
            let high_contrast = rf_platform::desktop::high_contrast();
            let tokens = own_theme::tokens(choice, system_dark, high_contrast);
            let density = controller::density_of(density).unwrap_or_default();
            let font_scale = FontScale::of_percent(i64::from(font_scale)).unwrap_or_default();
            show_theme(&window, &theme::scaled(tokens, density, font_scale));
        });
}

/// Gives `window` the tokens of a theme (its `Theme` global): every screen of it shows them at
/// once (THEME-09).
pub fn show_theme<'a, W>(window: &'a W, tokens: &Tokens)
where
    W: ComponentHandle,
    Theme<'a>: slint::Global<'a, W>,
{
    let shown = window.global::<Theme<'a>>();
    let Tokens {
        dark,
        icon_style,
        marks,
        dim_cut,
        dim_hidden,
        color,
        font,
        size,
        light,
    } = tokens;
    shown.set_dark(*dark);
    shown.set_marks(*marks);
    shown.set_icon_weight(icon_style.weight());
    shown.set_dim_cut(*dim_cut);
    shown.set_dim_hidden(*dim_hidden);
    let c = |rgba: Rgba| slint::Color::from_argb_u8(rgba.alpha, rgba.red, rgba.green, rgba.blue);
    shown.set_bg(c(color.bg));
    shown.set_panel(c(color.panel));
    shown.set_raised(c(color.raised));
    shown.set_text(c(color.text));
    shown.set_muted(c(color.muted));
    shown.set_faint(c(color.faint));
    shown.set_disabled(c(color.disabled));
    shown.set_border(c(color.border));
    shown.set_pressed(c(color.pressed));
    shown.set_folder(c(color.folder));
    shown.set_warning(c(color.warning));
    shown.set_accent(c(color.accent));
    shown.set_on_accent(c(color.on_accent));
    shown.set_selection(c(color.selection));
    shown.set_text_selection(c(color.text_selection));
    shown.set_on_text_selection(c(color.on_text_selection));
    shown.set_code_letters(c(color.code_letters));
    shown.set_code_number(c(color.code_number));
    shown.set_code_keyword(c(color.code_keyword));
    shown.set_code_tag(c(color.code_tag));
    shown.set_toast_bg(c(color.toast_bg));
    shown.set_toast_text(c(color.toast_text));
    shown.set_toast_link(c(color.toast_link));
    shown.set_toast_hover(c(color.toast_hover));
    shown.set_toast_pressed(c(color.toast_pressed));
    shown.set_shadow(c(color.shadow));
    shown.set_shadow_small(c(color.shadow_small));
    shown.set_shadow_toast(c(color.shadow_toast));
    shown.set_shadow_dialog(c(color.shadow_dialog));
    shown.set_scrim(c(color.scrim));
    shown.set_scrim_light(c(color.scrim_light));
    shown.set_font_ui(font.ui.as_str().into());
    shown.set_font_list(font.list.as_str().into());
    shown.set_font_mono(font.mono.as_str().into());
    shown.set_font_small(font.small);
    shown.set_font_note(font.note);
    shown.set_font_body(font.body);
    shown.set_font_app_name(font.app_name);
    shown.set_font_heading(font.heading);
    shown.set_font_title(font.title);
    shown.set_gap_xs(size.gap_xs);
    shown.set_gap_s(size.gap_s);
    shown.set_gap_m(size.gap_m);
    shown.set_gap_l(size.gap_l);
    shown.set_row_height(size.row_height);
    shown.set_radius(size.radius);
    shown.set_radius_large(size.radius_large);
    // Asked only for a light: a window that is asked draws each picture with more work from then on.
    let blended = light.is_some() && blends(window.window());
    show_glass(&shown, color, light.as_ref(), blended);
    let kinds: Vec<slint::Color> = theme::kind_colors(tokens).into_iter().map(c).collect();
    shown.set_kinds(ModelRc::new(VecModel::from(kinds)));
    shown.set_kind_strength(theme::kind_strength(tokens));
    shown.set_stain(theme::stain_strength(tokens));
    shown.set_stain_veil(theme::stain_veil(tokens));
    shown.set_stain_fades(blended);
    shown.invoke_given();
}

/// Gives a window what a theme of light has besides its colors: how much of the light the panes
/// and bars let through, and the bands of its three colors, each one color where the renderer
/// `blends` none. In a theme without light the panes are what they are and the bands one color.
fn show_glass(shown: &Theme<'_>, color: &Colors, light: Option<&LightTokens>, blends: bool) {
    let c = |rgba: Rgba| slint::Color::from_argb_u8(rgba.alpha, rgba.red, rgba.green, rgba.blue);
    let glass = |share: f32| c(color.panel).with_alpha(share);
    shown.set_lit(light.is_some());
    let Some(light) = light else {
        for set in [
            Theme::set_glass_pane,
            Theme::set_glass_active,
            Theme::set_glass_bar,
        ] {
            set(shown, c(color.panel));
        }
        shown.set_glow(c(color.accent).into());
        shown.set_band(c(color.selection).into());
        shown.set_on_glow(c(color.on_accent));
        shown.set_number(slint::Color::default());
        shown.set_beam(slint::Brush::default());
        shown.set_trails(ModelRc::default());
        return;
    };
    shown.set_glass_pane(glass(light.pane));
    shown.set_glass_active(glass(light.pane_active));
    shown.set_glass_bar(glass(light.bar));
    shown.set_number(c(color.text).with_alpha(light.number));
    let trails = if light.trail > 0.0 {
        Hue::ALL
            .map(|hue| c(light.of(hue)).with_alpha(light.trail))
            .to_vec()
    } else {
        Vec::new()
    };
    shown.set_trails(ModelRc::new(VecModel::from(trails)));
    let band = light.band(color.panel, color.selection);
    let beam = slint::Color::from_rgb_u8(255, 255, 255).with_alpha(light.beams);
    if blends {
        let run = |angle: f32, stops: &[(slint::Color, f32)]| {
            let stops = stops.iter().map(|(color, position)| GradientStop {
                color: *color,
                position: *position,
            });
            slint::Brush::from(LinearGradientBrush::new(angle, stops))
        };
        let three = |angle, [start, middle, end]: [Rgba; 3]| {
            run(angle, &[(c(start), 0.0), (c(middle), 0.5), (c(end), 1.0)])
        };
        shown.set_glow(three(120.0, light.glow));
        shown.set_band(three(90.0, band));
        shown.set_on_glow(c(light.glow_text));
        let gone = beam.with_alpha(0.0);
        shown.set_beam(run(
            90.0,
            &[(gone, 0.0), (beam, 0.3), (beam, 0.75), (gone, 1.0)],
        ));
    } else {
        shown.set_glow(c(color.accent).into());
        shown.set_band(c(band[1]).into());
        shown.set_on_glow(c(color.on_accent));
        shown.set_beam(beam.with_alpha(0.5 * light.beams).into());
    }
}

/// Whether the renderer of `window` draws bands of more than one color, and a small picture
/// smoothly as a large one: OpenGL's does both, and Slint's own, for a machine without it, does
/// neither. That one says so by hearing of no frame it draws.
pub fn blends(window: &slint::Window) -> bool {
    let heard = window.set_rendering_notifier(|_, _| {});
    !matches!(heard, Err(SetRenderingNotifierError::Unsupported))
}

/// The tokens `window` shows (its `Theme` global), as [`show_theme`] gave them, but the light's
/// (`light`), of which a window has only what [`show_glass`] makes of it: for the tests of the
/// windows.
pub fn shown_theme<'a, W>(window: &'a W) -> Tokens
where
    W: ComponentHandle,
    Theme<'a>: slint::Global<'a, W>,
{
    let shown = window.global::<Theme<'a>>();
    let c = |color: slint::Color| Rgba {
        red: color.red(),
        green: color.green(),
        blue: color.blue(),
        alpha: color.alpha(),
    };
    Tokens {
        dark: shown.get_dark(),
        icon_style: if shown.get_icon_weight() > IconStyle::Line.weight() {
            IconStyle::Bold
        } else {
            IconStyle::Line
        },
        marks: shown.get_marks(),
        dim_cut: shown.get_dim_cut(),
        dim_hidden: shown.get_dim_hidden(),
        color: Colors {
            bg: c(shown.get_bg()),
            panel: c(shown.get_panel()),
            raised: c(shown.get_raised()),
            text: c(shown.get_text()),
            muted: c(shown.get_muted()),
            faint: c(shown.get_faint()),
            disabled: c(shown.get_disabled()),
            border: c(shown.get_border()),
            pressed: c(shown.get_pressed()),
            folder: c(shown.get_folder()),
            warning: c(shown.get_warning()),
            accent: c(shown.get_accent()),
            on_accent: c(shown.get_on_accent()),
            selection: c(shown.get_selection()),
            text_selection: c(shown.get_text_selection()),
            on_text_selection: c(shown.get_on_text_selection()),
            code_letters: c(shown.get_code_letters()),
            code_number: c(shown.get_code_number()),
            code_keyword: c(shown.get_code_keyword()),
            code_tag: c(shown.get_code_tag()),
            toast_bg: c(shown.get_toast_bg()),
            toast_text: c(shown.get_toast_text()),
            toast_link: c(shown.get_toast_link()),
            toast_hover: c(shown.get_toast_hover()),
            toast_pressed: c(shown.get_toast_pressed()),
            shadow: c(shown.get_shadow()),
            shadow_small: c(shown.get_shadow_small()),
            shadow_toast: c(shown.get_shadow_toast()),
            shadow_dialog: c(shown.get_shadow_dialog()),
            scrim: c(shown.get_scrim()),
            scrim_light: c(shown.get_scrim_light()),
        },
        font: Fonts {
            ui: shown.get_font_ui().into(),
            list: shown.get_font_list().into(),
            mono: shown.get_font_mono().into(),
            small: shown.get_font_small(),
            note: shown.get_font_note(),
            body: shown.get_font_body(),
            app_name: shown.get_font_app_name(),
            heading: shown.get_font_heading(),
            title: shown.get_font_title(),
        },
        size: Sizes {
            gap_xs: shown.get_gap_xs(),
            gap_s: shown.get_gap_s(),
            gap_m: shown.get_gap_m(),
            gap_l: shown.get_gap_l(),
            row_height: shown.get_row_height(),
            radius: shown.get_radius(),
            radius_large: shown.get_radius_large(),
        },
        light: None,
    }
}

/// The app's window as the owner of a dialog of the system and of the window's drop target: its
/// Windows `HWND`, so that the dialogs and the consent prompt come in front of it; on macOS the
/// `NSView` of its content. [`Owner::NONE`] on other systems, for a window of another backend
/// than winit's (the tests'), and before the window is made.
pub fn owner_of(window: &MainWindow) -> Owner {
    use slint::winit_030::WinitWindowAccessor;
    window
        .window()
        .with_winit_window(Owner::of)
        .unwrap_or(Owner::NONE)
}

/// Gives the item menu what it offers for the items it opens for ([`MenuFacts`]).
pub fn show_item_menu(window: &MainWindow, facts: MenuFacts) {
    let menu = window.global::<ItemMenu<'_>>();
    menu.set_one_file(facts.one_file);
    menu.set_runnable(facts.runnable);
    menu.set_one_folder(facts.one_folder);
    menu.set_one_dir(facts.one_dir);
    menu.set_one_item(facts.one_item);
    menu.set_scattered(facts.scattered);
    menu.set_can_restore(facts.can_restore);
    menu.set_can_eject(facts.can_eject);
    menu.set_as_archive(facts.archive.as_archive);
    menu.set_in_app(facts.archive.in_app);
    menu.set_photos(facts.photos);
    menu.set_text(facts.text);
    menu.set_pdf(facts.pdf);
    menu.set_joins(facts.joins);
    menu.set_compares(facts.compares);
    menu.set_dups(facts.dups);
}

/// Gives the item menu its 링크 만들기 ▸: the kinds of link `links` offers, named for `os`.
pub fn show_item_links(window: &MainWindow, links: LinkFacts, os: Os) {
    let entries: Vec<LinkEntry> = links
        .choices()
        .map(|choice| LinkEntry {
            title: words::link_entry(choice.kind, choice.enabled, os).into(),
            enabled: choice.enabled,
        })
        .collect();
    window
        .global::<ItemMenu<'_>>()
        .set_links(ModelRc::new(VecModel::from(entries)));
}

/// The models the view of the preview panel and quick look keeps between redraws: the rows of
/// a text and the image of the item shown go to the screen once for each item, not at every
/// redraw.
pub struct PreviewModels {
    lines: Rc<ShownLines>,
    /// The bytes of a file that is no text, eight and four in a row; `lines` has sixteen.
    narrow: [Rc<ShownLines>; 2],
    columns: Rc<VecModel<i32>>,
    image: RefCell<slint::Image>,
    /// The generation of the item whose content `lines` and `image` hold, and which frame of its
    /// animation: how many it has, and the number of this one.
    held: Cell<Option<(u64, usize, usize)>>,
    /// The generation of the item that shows, and how many there were.
    items: Cell<(u64, i32)>,
}

impl fmt::Debug for PreviewModels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreviewModels")
            .field("lines", &self.lines.row_count())
            .field("held", &self.held.get())
            .finish_non_exhaustive()
    }
}

impl PreviewModels {
    /// The models for `window`, which take the colors of its theme, and those of each it gets
    /// later.
    pub fn of<W>(window: &W) -> PreviewModels
    where
        W: ComponentHandle + 'static,
        for<'a> Theme<'a>: slint::Global<'a, W>,
    {
        let rows = || Rc::new(ShownLines::new(Tones::of(&shown_theme(window))));
        let models = PreviewModels {
            lines: rows(),
            narrow: [rows(), rows()],
            columns: Rc::default(),
            image: RefCell::default(),
            held: Cell::default(),
            items: Cell::default(),
        };
        let [eight, four] = models.narrow.clone();
        let all = [Rc::clone(&models.lines), eight, four];
        let weak = window.as_weak();
        window.global::<Theme<'_>>().on_given(move || {
            if let Some(window) = weak.upgrade() {
                let tones = Tones::of(&shown_theme(&window));
                for rows in &all {
                    rows.color(tones);
                }
            }
        });
        models
    }

    /// Gives the models the rows of `content`.
    fn take_rows(&self, content: Option<&PreviewContent>) {
        let [eight, four] = &self.narrow;
        let by = |width| match content {
            Some(PreviewContent::Bytes { bytes, .. }) => Rows::Bytes(Arc::clone(bytes), width),
            _ => Rows::None,
        };
        let rows = match content {
            Some(PreviewContent::Text(text)) => text.rows.clone(),
            Some(PreviewContent::Archive(archive)) => archive.rows.clone(),
            _ => by(16),
        };
        self.columns.set_vec(match &rows {
            Rows::Table(table) => table.widths.iter().copied().map(i32::from).collect(),
            _ => Vec::new(),
        });
        self.lines.show(rows);
        eight.show(by(8));
        four.show(by(4));
    }

    /// The view of `preview`, what the preview shows (`None`: nothing), with the names as the
    /// panes show them (`show_extensions`) and the dates in `tz`.
    pub fn view(
        &self,
        preview: Option<PreviewShown<'_>>,
        show_extensions: bool,
        tz: &TimeZone,
    ) -> PreviewView {
        let held = preview.and_then(|shown| {
            let frames = match shown.content? {
                PreviewContent::Image(image) => image.frames.len(),
                // Its picture may come after the rest.
                PreviewContent::Media(media) => usize::from(media.still.is_some()),
                PreviewContent::Document(DocumentPreview::Drawn { picture, .. }) => {
                    usize::from(picture.is_some())
                }
                _ => 0,
            };
            Some((shown.generation, frames, shown.frame))
        });
        if self.held.replace(held) != held {
            let content = preview.and_then(|shown| shown.content);
            self.take_rows(content);
            *self.image.borrow_mut() = match content {
                Some(
                    PreviewContent::Pages {
                        first: Some(page), ..
                    }
                    | PreviewContent::Font(FontPreview {
                        letters: Some(page),
                        ..
                    })
                    | PreviewContent::Document(DocumentPreview::Drawn {
                        picture: Some(page),
                        ..
                    }),
                ) => slint::Image::from_rgba8(page.pixels.clone()),
                Some(PreviewContent::Image(image)) => {
                    let frame = preview.and_then(|shown| image.frames.get(shown.frame));
                    let pixels = frame.map_or(&image.pixels, |(pixels, _)| pixels);
                    slint::Image::from_rgba8(pixels.clone())
                }
                Some(PreviewContent::Media(media)) => match &media.still {
                    Some(still) => slint::Image::from_rgba8(still.pixels.clone()),
                    None => slint::Image::default(),
                },
                _ => slint::Image::default(),
            };
        }
        let [eight, four] = &self.narrow;
        let rows = PreviewView {
            lines: ModelRc::from(Rc::clone(&self.lines)),
            bytes_by_eight: ModelRc::from(Rc::clone(eight)),
            bytes_by_four: ModelRc::from(Rc::clone(four)),
            columns: ModelRc::from(Rc::clone(&self.columns)),
            ..PreviewView::default()
        };
        let Some(shown) = preview else {
            return PreviewView {
                kind: PreviewKind::None,
                ..rows
            };
        };
        let entry = shown.entry;
        let (generation, count) = self.items.get();
        if generation != shown.generation {
            self.items.set((shown.generation, (count + 1) % 1024));
        }
        let (kind, note) = kind_and_note(shown.content);
        let size = (entry.kind == EntryKind::File).then(|| format_size(entry.size));
        let modified = entry.modified.map(|time| format_time_in(time, tz));
        let media = match shown.content {
            Some(PreviewContent::Media(media)) => Some(media),
            _ => None,
        };
        // The title of a video is what a program wrote there more often than its name.
        let song = media.filter(|media| media.kind == MediaKind::Sound);
        PreviewView {
            kind,
            name: shown_name(entry, show_extensions).into(),
            icon: file_icon(entry).into(),
            folder: entry.kind == EntryKind::Dir,
            facts: words::preview_facts(&kind_label(entry), size.as_deref(), modified.as_deref())
                .into(),
            note: note.into(),
            image: self.image.borrow().clone(),
            mask: matches!(shown.content, Some(PreviewContent::Font(_))),
            bytes: matches!(shown.content, Some(PreviewContent::Bytes { .. })),
            video: media.is_some_and(|media| media.kind == MediaKind::Video),
            headline: song
                .and_then(|song| song.about.title.as_deref())
                .unwrap_or_default()
                .into(),
            byline: song
                .map(|song| words::media_byline(&song.about))
                .unwrap_or_default()
                .into(),
            item: self.items.get().1,
            ..rows
        }
    }
}

/// The same of a document of another program.
fn document_kind_and_note(document: &DocumentPreview) -> (PreviewKind, String) {
    let (kind, note) = match document {
        DocumentPreview::Nobody => (PreviewKind::Plain, words::preview_document_nobody()),
        DocumentPreview::Withheld(why) => {
            (PreviewKind::Plain, words::preview_document_withheld(*why))
        }
        DocumentPreview::Paused => (PreviewKind::Plain, words::preview_document_paused()),
        DocumentPreview::Drawn { by, picture, ended } => match (by, picture) {
            (Drawer::System, None) => (PreviewKind::Loading, words::preview_document_opening()),
            (Drawer::System, Some(_)) => (PreviewKind::Image, words::preview_document_page()),
            (Drawer::Program(_), None) => {
                (PreviewKind::Document, words::preview_document_opening())
            }
            (Drawer::Program(_), Some(_)) if *ended => {
                (PreviewKind::Document, words::preview_document_ended())
            }
            (Drawer::Program(_), Some(_)) => (PreviewKind::Document, ""),
        },
    };
    (kind, note.to_owned())
}

/// As what `content` shows, and what is said under it.
fn kind_and_note(content: Option<&PreviewContent>) -> (PreviewKind, String) {
    match content {
        None => (PreviewKind::Loading, String::new()),
        Some(PreviewContent::Image(image)) => (
            PreviewKind::Image,
            words::preview_image_size(image.width, image.height),
        ),
        Some(PreviewContent::Pages { first, pages }) => {
            let kind = if first.is_some() {
                PreviewKind::Image
            } else {
                PreviewKind::Plain
            };
            (kind, words::preview_pages(*pages))
        }
        Some(PreviewContent::Text(text)) => {
            let note = match &text.rows {
                Rows::Table(table) if table.more => words::preview_table_part(text.encoding),
                _ => words::preview_text_note(text.encoding, text.truncated),
            };
            (PreviewKind::Text, note)
        }
        Some(PreviewContent::Bytes { truncated, .. }) => {
            (PreviewKind::Text, words::preview_bytes_note(*truncated))
        }
        Some(PreviewContent::Folder { count, size }) => {
            (PreviewKind::Folder, words::preview_folder(*count, *size))
        }
        Some(PreviewContent::Archive(archive)) => {
            let kind = if archive.rows == Rows::Items(Arc::default()) {
                PreviewKind::Plain
            } else {
                PreviewKind::Text
            };
            (kind, words::preview_archive(archive))
        }
        Some(PreviewContent::Media(media)) => {
            (PreviewKind::Media, words::preview_media(&media.about))
        }
        Some(PreviewContent::Document(document)) => document_kind_and_note(document),
        Some(PreviewContent::Font(font)) => {
            let kind = if font.letters.is_some() {
                PreviewKind::Image
            } else {
                PreviewKind::Plain
            };
            (kind, words::preview_font(font))
        }
        Some(PreviewContent::Plain) => (PreviewKind::Plain, String::new()),
        Some(PreviewContent::OnlineOnly) => {
            (PreviewKind::Plain, words::preview_online_only().to_owned())
        }
        Some(PreviewContent::Locked) => (PreviewKind::Plain, words::preview_locked().to_owned()),
        Some(PreviewContent::NoCodec) => (PreviewKind::Plain, words::preview_no_codec().to_owned()),
        Some(PreviewContent::TooLarge) => {
            (PreviewKind::Large, words::preview_too_large().to_owned())
        }
        Some(PreviewContent::Unavailable) => (
            PreviewKind::Unavailable,
            words::preview_unavailable().to_owned(),
        ),
    }
}

/// The box the line of a job's speed graph is drawn in, its width and its height: what the job
/// panel says it is (`JobGraph` in `job-panel.slint`, the one place the size is written). The
/// `Path` of the panel's row has this viewbox, in the main window and in the panel's own alike,
/// so the points made for it ([`job_row_view`]) fit the box the row shows.
pub fn graph_box(window: &MainWindow) -> (f32, f32) {
    let graph = window.global::<JobGraph<'_>>();
    (graph.get_width(), graph.get_height())
}

/// The line through `points` as the commands of an SVG path (`M x y L x y …`), to a tenth of a
/// pixel. Empty for fewer than two points, which make no line.
pub fn graph_path(points: &[(f32, f32)]) -> String {
    use std::fmt::Write as _;

    if points.len() < 2 {
        return String::new();
    }
    let mut path = String::new();
    for (i, (x, y)) in points.iter().enumerate() {
        let command = if i == 0 { 'M' } else { 'L' };
        // Writing into a string does not fail.
        let _ = write!(path, "{command}{x:.1} {y:.1} ");
    }
    path.truncate(path.trim_end().len());
    path
}

/// A row of the job panel: of a job a worker has taken up, with the file it works on and the
/// line of its speed graph ([`speed_points`] in the box `graph`, its width and its height:
/// [`graph_box`]), or of a job that waits, with whether it can go up and down the queue.
pub fn job_row_view(row: &JobRow, (width, height): (f32, f32)) -> JobRowView {
    let graph = row.speeds.as_deref().map_or_else(String::new, |speeds| {
        graph_path(&speed_points(speeds, width, height))
    });
    JobRowView {
        title: row.title.as_str().into(),
        detail: row.detail.as_str().into(),
        progress: row.fraction,
        progress_text: row.progress.as_str().into(),
        paused: row.paused,
        waiting: row.waiting,
        current: row.current.as_str().into(),
        graphed: row.speeds.is_some(),
        graph: graph.into(),
        can_up: row.queued.is_some_and(|moves| moves.up),
        can_down: row.queued.is_some_and(|moves| moves.down),
    }
}

/// The rows of the job panel's 되돌리기 기록: the head of the list of what can be undone and its
/// rows, then the head of what can be done again and its rows, each list latest first, and how
/// many heads there are. A list without rows has no head. The rows number their places among
/// the rows of the keys, as [`AppState::panel_lines`](crate::state::AppState::panel_lines) does.
pub fn history_rows(view: &HistoryView) -> (Vec<HistoryRowView>, i32) {
    let count = |n: usize| i32::try_from(n).unwrap_or(i32::MAX);
    let mut rows = Vec::new();
    let mut heads = 0_usize;
    let mut line = 0_usize;
    for (lines, redo, total) in [
        (&view.undo, false, view.undo_total),
        (&view.redo, true, view.redo_total),
    ] {
        if lines.is_empty() {
            continue;
        }
        let title = if redo {
            words::history_redo_section(total)
        } else {
            words::history_undo_section(total)
        };
        rows.push(HistoryRowView {
            head: true,
            title: title.into(),
            line: -1,
            heads_before: count(heads),
            ..HistoryRowView::default()
        });
        heads += 1;
        for (index, each) in lines.iter().enumerate() {
            rows.push(HistoryRowView {
                head: false,
                title: each.text.as_str().into(),
                time: each.time.as_str().into(),
                note: each.note.as_str().into(),
                next: each.next,
                enabled: each.runnable,
                dimmed: each.dimmed,
                redo,
                button: words::history_button(redo).into(),
                line: count(line),
                index: count(index),
                heads_before: count(heads),
            });
            line += 1;
        }
    }
    (rows, count(heads))
}

/// A line of the job panel's 최근 완료.
pub fn recent_row_view(row: &RecentRow) -> RecentRowView {
    RecentRowView {
        title: row.title.as_str().into(),
        detail: row.detail.as_str().into(),
        stats: row.stats.as_str().into(),
        details: row.details,
        ok: row.ok,
    }
}

/// Which dialog shows for `modal`, or the closing note while the app ends.
pub fn dialog_kind(modal: Option<&Modal>, quitting: bool) -> DialogKind {
    if quitting {
        return DialogKind::Closing;
    }
    match modal {
        None => DialogKind::None,
        Some(Modal::Name(_)) => DialogKind::Name,
        Some(Modal::Confirm(_)) => DialogKind::Confirm,
        Some(Modal::Failures(_)) => DialogKind::Message,
        Some(Modal::Recovery(_)) => DialogKind::Recovery,
        Some(Modal::Conflict(_)) => DialogKind::Conflict,
        Some(Modal::Error(_)) => DialogKind::Error,
        Some(Modal::Preflight(_)) => DialogKind::Preflight,
        Some(Modal::Password(_)) => DialogKind::Password,
        Some(Modal::Pack(_)) => DialogKind::Pack,
        Some(Modal::Convert(_)) => DialogKind::Convert,
        Some(Modal::Pick(_)) => DialogKind::Pick,
        Some(Modal::Pattern(_)) => DialogKind::Pattern,
        Some(Modal::Search(_)) => DialogKind::Search,
        Some(Modal::Batch(_)) => DialogKind::Batch,
        Some(Modal::Tags(_)) => DialogKind::Tags,
        Some(Modal::LabelNames(_)) => DialogKind::LabelNames,
        Some(Modal::Ai(_)) => DialogKind::Ai,
        Some(Modal::Properties) => DialogKind::Properties,
    }
}

/// The models the view of the properties window keeps between its views, and which window and
/// revision of it they show: a view is made only when the window changed (a worker's news, a
/// choice), not at each redraw of the main window.
#[derive(Default)]
pub struct PropertiesModels {
    facts: Rc<VecModel<FactRow>>,
    hashes: Rc<VecModel<HashRowView>>,
    /// The id and revision of the window the models show.
    shown: Cell<Option<(u64, u64)>>,
}

impl fmt::Debug for PropertiesModels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PropertiesModels")
            .field("hashes", &self.hashes.row_count())
            .field("shown", &self.shown.get())
            .finish_non_exhaustive()
    }
}

impl PropertiesModels {
    /// The next [`PropertiesModels::view`] is made whatever it shows: its words are in another
    /// language now (I18N-01).
    pub fn reword(&self) {
        self.shown.set(None);
    }

    /// The view of `properties`, with its times in `tz`, when it is another window or another
    /// revision of it than the one shown last; `None` when the screen shows it already.
    pub fn view(&self, properties: &Properties, tz: &TimeZone) -> Option<PropertiesView> {
        let now = Some((properties.id, properties.revision));
        if self.shown.replace(now) == now {
            return None;
        }
        set_rows(
            &self.facts,
            properties::facts(properties, tz)
                .into_iter()
                .map(|fact| FactRow {
                    label: fact.label.into(),
                    value: fact.value.into(),
                    full: fact.full.unwrap_or_default().into(),
                })
                .collect(),
        );
        // Made once, for the rows and for the comparison.
        let lines = properties::hash_lines(properties);
        let verdict = properties::verdict(properties, &lines);
        set_rows(
            &self.hashes,
            lines
                .into_iter()
                .map(|line| HashRowView {
                    name: line.name.into(),
                    value: line.value.into(),
                    progress: line.progress.unwrap_or(-1.0),
                    done: line.done,
                    copied: line.copied,
                    matched: line.matched,
                })
                .collect(),
        );
        let (title, icon, folder) = match properties.single() {
            Some(item) => {
                let (icon, folder) = item.entry.as_ref().map_or(("folder", true), |entry| {
                    (file_icon(entry), entry.kind == EntryKind::Dir)
                });
                (properties.name(0), icon, folder)
            }
            None if properties.chosen.files == 0 => {
                (words::item_count(properties.items.len()), "folder", true)
            }
            None => (words::item_count(properties.items.len()), "file", false),
        };
        let verdict_text = match &verdict {
            Verdict::None => String::new(),
            Verdict::Match(name, count) => words::verdict_match(name.as_deref(), *count),
            Verdict::Mismatch => words::verdict_mismatch().to_owned(),
            Verdict::Waiting => words::verdict_waiting().to_owned(),
        };
        let hashing = &properties.hashing;
        Some(PropertiesView {
            title: title.into(),
            icon: icon.into(),
            folder,
            facts: ModelRc::from(Rc::clone(&self.facts)),
            counting: properties.count.status == properties::CountStatus::Counting,
            count_note: properties::count_note(properties).into(),
            hashable: !hashing.rows.is_empty(),
            hashing: hashing.under_way(),
            algorithm: hashing.algorithm.map_or(-1, Algorithm::number),
            hash_note: properties::hash_note(properties).into(),
            several: hashing.rows.len() > 1,
            system: properties.for_system().is_some(),
            hashes: ModelRc::from(Rc::clone(&self.hashes)),
            verdict: verdict_text.into(),
            matched: matches!(verdict, Verdict::Match(..)),
            mismatched: verdict == Verdict::Mismatch,
        })
    }
}

/// Where the rows of `tab` are, by which their icons are asked for.
pub fn whereabouts_of(tab: &Tab) -> Whereabouts<'_> {
    match tab.disk_folder() {
        Some(folder) => Whereabouts::Disk(folder),
        None if crate::format::shell_place_at(tab.location())
            == Some(rf_vfs::ShellPlace::Computer) =>
        {
            Whereabouts::Computer
        }
        None => Whereabouts::Nowhere,
    }
}

/// The models the picker's view keeps between redraws.
#[derive(Default)]
pub struct PickModels {
    tree: Rc<TreeRows>,
    /// What the rows of `tree` were made of last: see [`PickModels::view`].
    tree_made_of: RefCell<Option<TreeRowsKey>>,
    targets: Rc<VecModel<PickTarget>>,
    chips: Rc<VecModel<SharedString>>,
}

/// What the rows of the picker's tree are made of: the [`Tree::revision`] of its tree (whose
/// roots change only with a new revision), what its filter found, and the request whose items
/// they are marked for.
#[derive(PartialEq)]
struct TreeRowsKey {
    revision: u64,
    found: Option<Vec<NodeId>>,
    request: PickRequest,
}

impl fmt::Debug for PickModels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PickModels")
            .field("tree", &self.tree)
            .field("targets", &self.targets.row_count())
            .finish_non_exhaustive()
    }
}

impl PickModels {
    /// The next [`PickModels::view`] makes the tree's rows again, whatever they are made of:
    /// their words are in another language now (I18N-01).
    pub fn reword(&self) {
        *self.tree_made_of.borrow_mut() = None;
    }

    /// What `picker` shows, with its folder tree `tree` (whose roots are `places`), or the
    /// folders `found` there while its filter has found some. The models are brought up to
    /// date and handed over as they are. The tree's rows, which look at every folder shown
    /// for whether it can take the items, are made again only when the tree, what was found
    /// or the request changed, not at each redraw (each keystroke in a field).
    pub fn view(
        &self,
        picker: &Picker,
        tree: &Tree,
        found: Option<&[NodeId]>,
        places: &[Place],
    ) -> PickView {
        let same = self.tree_made_of.borrow().as_ref().is_some_and(|key| {
            key.revision == tree.revision()
                && key.found.as_deref() == found
                && key.request == picker.request
        });
        if !same {
            self.tree.show(pick_tree_rows(picker, tree, found, places));
            *self.tree_made_of.borrow_mut() = Some(TreeRowsKey {
                revision: tree.revision(),
                found: found.map(<[NodeId]>::to_vec),
                request: picker.request.clone(),
            });
        }
        set_rows(&self.targets, pick_targets(picker));
        let request = &picker.request;
        set_rows(
            &self.chips,
            request
                .sources
                .iter()
                .take(PICK_CHIPS)
                .map(|path| folder_label(path).into())
                .collect(),
        );
        let more = request.sources.len().saturating_sub(PICK_CHIPS);
        // While the path field says something else, what is known of the target is beside
        // the point: only what to do about the field shows.
        let field_pending = picker.path_edited || picker.typed.is_some();
        let validity = picker.validity().filter(|_| !field_pending);
        let folder_ok = picker
            .facts
            .as_ref()
            .is_none_or(|facts| facts.folder.is_ok());
        let space = match &picker.facts {
            _ if field_pending || picker.target.is_none() => String::new(),
            None => words::pick_space_pending().to_owned(),
            Some(facts) => facts
                .available
                .filter(|_| facts.folder.is_ok())
                .map(words::pick_space)
                .unwrap_or_default(),
        };
        let (policy_note, policy_danger) = words::pick_policy(picker.policy);
        let (title, summary, confirm_text) = pick_words(picker);
        PickView {
            title: title.into(),
            summary: summary.into(),
            chips: ModelRc::from(Rc::clone(&self.chips)),
            more: if more > 0 {
                words::pick_more(more).into()
            } else {
                SharedString::new()
            },
            is_move: request.mode == TransferMode::Move,
            target_path: picker
                .target
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
                .into(),
            path_error: picker.path_problem().into(),
            path_edited: picker.path_edited,
            can_make_folder: picker.target.is_some() && folder_ok && !field_pending,
            filter: picker.filter.as_str().into(),
            tree: ModelRc::from(Rc::clone(&self.tree)),
            tree_note: match found {
                Some([]) => words::pick_no_match().into(),
                _ => SharedString::new(),
            },
            targets: ModelRc::from(Rc::clone(&self.targets)),
            policy: POLICIES
                .iter()
                .position(|&policy| policy == picker.policy)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(0),
            policy_note: policy_note.into(),
            policy_danger,
            can_follow_links: picker.offers_follow_links(),
            follow_links: picker.follow_links,
            space: space.into(),
            problem: validity
                .map(|validity| {
                    if picker.for_links() {
                        words::pick_link_problem(validity)
                    } else {
                        words::pick_problem(validity, request.mode, request.folder_count > 0)
                    }
                })
                .unwrap_or_default()
                .into(),
            hint: pick_hint(picker).into(),
            unentered_hint: words::pick_path_unentered().into(),
            confirm_text: confirm_text.into(),
            can_confirm: picker.can_confirm(),
            for_log: picker.without_options(),
            can_move: picker.offers_move(),
        }
    }
}

/// The title, the line under it and the confirm button of `picker`, as what it finds a folder for
/// words them.
fn pick_words(picker: &Picker) -> (String, String, String) {
    let request = &picker.request;
    match &picker.purpose {
        PickPurpose::Transfer => (
            words::pick_title(request.mode).to_owned(),
            crate::pick::summary(request),
            words::pick_confirm(request.mode).to_owned(),
        ),
        PickPurpose::SaveLog { words: said, .. } => (
            words::pick_log_title().to_owned(),
            words::pick_log_summary(&said.now().0, &said.now().1),
            words::pick_log_confirm().to_owned(),
        ),
        PickPurpose::Link { kind } => (
            words::pick_link_title().to_owned(),
            words::pick_link_summary(*kind, request.sources.len(), Os::CURRENT),
            words::pick_link_confirm().to_owned(),
        ),
        PickPurpose::Restore { items } => (
            words::pick_restore_title().to_owned(),
            words::pick_restore_summary(items.len()),
            words::pick_restore_confirm().to_owned(),
        ),
        PickPurpose::Pack => (
            words::pick_pack_title().to_owned(),
            String::new(),
            words::pick_pack_confirm().to_owned(),
        ),
        PickPurpose::Unpack => (
            words::pick_unpack_title().to_owned(),
            words::pick_unpack_summary(request.sources.len()),
            words::pick_unpack_confirm().to_owned(),
        ),
    }
}

/// What the picker says beside its buttons about how it confirms: that the path typed must be
/// entered first (the button is off meanwhile), or a path or a folder given when the field was
/// cleared, that it is being looked at, or that an overwrite (a conditional one too) is
/// confirmed by the button alone; empty for none of these.
pub fn pick_hint(picker: &Picker) -> &'static str {
    if picker.typed.is_some() {
        words::pick_path_pending()
    } else if picker.path_edited && picker.path_blank {
        words::pick_path_blank()
    } else if picker.path_edited {
        words::pick_path_unentered()
    } else if overwrites(picker.policy) {
        words::pick_overwrite_by_button()
    } else {
        ""
    }
}

/// The rows of the picker's tree `tree` (whose roots are `places`), or of the folders `found`
/// there by its filter: a folder that cannot take the items of `picker` shows dimmed, with why
/// beside it, as among the quick targets.
pub fn pick_tree_rows(
    picker: &Picker,
    tree: &Tree,
    found: Option<&[NodeId]>,
    places: &[Place],
) -> Vec<(NodeId, TreeRow)> {
    let mut rows = match found {
        Some(found) => found_rows(tree, found),
        None => tree_rows(&tree.rows(), places),
    };
    let request = &picker.request;
    for (id, row) in &mut rows {
        let Some(node) = tree.node(*id) else {
            continue;
        };
        let validity = validate(request, &node.path, None);
        if !validity.can_choose() {
            row.dimmed = true;
            row.info = words::pick_problem(validity, request.mode, request.folder_count > 0).into();
        }
    }
    rows
}

/// The quick targets of `picker`, one row each: the head over the first of a group, the
/// path under the name, or why it cannot be chosen.
pub fn pick_targets(picker: &Picker) -> Vec<PickTarget> {
    let request = &picker.request;
    picker
        .groups
        .iter()
        .flat_map(|group| {
            group.items.iter().enumerate().map(move |(i, item)| {
                let enabled = item.validity.can_choose();
                let note = if enabled {
                    item.note.clone()
                } else {
                    words::pick_problem(item.validity, request.mode, request.folder_count > 0)
                };
                PickTarget {
                    head: if i == 0 {
                        group.head.title().into()
                    } else {
                        SharedString::new()
                    },
                    label: item.label.as_str().into(),
                    note: note.into(),
                    enabled,
                    selected: picker.target.as_ref() == Some(&item.path),
                }
            })
        })
        .collect()
}

/// What the name dialog shows: the warning of the name typed so far, and whether OK takes it,
/// with `serial`, the number of the item it names (a new one starts the window again).
pub fn name_view(dialog: &NameDialog, serial: i32) -> NameView {
    let check = dialog.check();
    NameView {
        serial,
        title: dialog.title().into(),
        initial: dialog.text.as_str().into(),
        select_end: i32::try_from(dialog.select_end).unwrap_or(i32::MAX),
        ok_enabled: check == NameCheck::Ready,
        warning: match check {
            NameCheck::Invalid(warning) => warning.into(),
            NameCheck::Ready | NameCheck::Empty | NameCheck::Unchanged => SharedString::new(),
        },
    }
}

/// The pattern window (패턴으로 선택): its choices, how many rows match (the last count while a
/// worker matches again, "세는 중…" before the first, or that the worker could not count them),
/// or why the text is no pattern.
/// The window that asks for the password of an archive (ARC-08). What is typed is not in it.
pub fn password_view(dialog: &PasswordDialog) -> PasswordView {
    let name = dialog.archive.file_name().unwrap_or_default();
    let document = matches!(dialog.asks, PasswordFor::Document(_));
    PasswordView {
        serial: dialog.serial,
        message: if document {
            words::document_password(&name.to_string_lossy()).into()
        } else {
            words::archive_password(&name.to_string_lossy()).into()
        },
        warning: if dialog.wrong {
            words::error_kind(ErrorKind::PasswordWrong).into()
        } else {
            SharedString::new()
        },
        trying: dialog.trying,
        keep: dialog.keep,
        once: document,
    }
}

pub fn pattern_view(dialog: &PatternDialog) -> PatternView {
    let count = match (dialog.problem, dialog.count) {
        (Some(_), _) => SharedString::new(),
        _ if dialog.empty => SharedString::new(),
        _ if dialog.counting == Counting::Failed => words::pattern_uncounted().into(),
        (None, Some(count)) => words::pattern_count(count).into(),
        (None, None) if dialog.counting == Counting::Running => words::pattern_counting().into(),
        (None, None) => SharedString::new(),
    };
    PatternView {
        initial: dialog.initial.as_str().into(),
        regex: dialog.choice.syntax == rf_search::PatternSyntax::Regex,
        ignore_case: !dialog.choice.match_case,
        add: dialog.choice.add,
        count,
        problem: dialog
            .problem
            .map(words::pattern_problem)
            .unwrap_or_default()
            .into(),
        ok_enabled: dialog.can_confirm(),
    }
}

/// The search window (찾기): the texts its fields were given (it takes them when `serial`
/// changes), its choices, and why the fields ask for nothing, with the fields that are wrong. `label` is what
/// the chosen label is called.
pub fn search_view(dialog: &SearchDialog, label: &str) -> SearchView {
    let form = &dialog.form;
    let number = |at: Option<usize>| at.and_then(|at| i32::try_from(at).ok()).unwrap_or(0);
    let texts = SearchField::ALL.map(|field| SharedString::from(dialog.initial.text(field)));
    let wrong = SearchField::ALL.map(|field| {
        let about = |error: &SearchError| error.fields().contains(&field);
        dialog.errors.iter().any(about)
    });
    let offers = dialog.words.offers.iter();
    let offers = offers.map(|tag| SharedString::from(tag.text()));
    SearchView {
        serial: dialog.serial,
        place: words::search_place(&folder_label(&dialog.folder)).into(),
        texts: ModelRc::from(texts),
        wrong: ModelRc::from(wrong),
        name_by: number(SEARCH_NAMES.iter().position(|by| *by == form.name_by)),
        content_regex: form.content_regex,
        match_case: form.match_case,
        kind: number(SearchKind::ALL.iter().position(|kind| *kind == form.kind)),
        label: number(SearchLabel::all().position(|label| label == form.label)),
        label_name: label.into(),
        label_color: match form.label {
            SearchLabel::Is(label) => i32::from(label.number()),
            SearchLabel::Any | SearchLabel::Some => 0,
        },
        tags: form.tags.as_str().into(),
        tags_taken: dialog.takes,
        offers: offers.collect::<Vec<_>>().as_slice().into(),
        offer_at: dialog.words.at.map_or(-1, |at| number(Some(at))),
        by_created: form.by_created,
        readonly: form.readonly,
        hidden: form.hidden,
        system: form.system,
        has_system: Os::CURRENT == Os::Windows,
        problem: dialog
            .errors
            .first()
            .map(|error| words::search_problem(*error))
            .unwrap_or_default()
            .into(),
        warns: dialog
            .errors
            .iter()
            .any(|error| *error != SearchError::Nothing),
        ok_enabled: dialog.errors.is_empty(),
    }
}

/// The window that makes an archive (압축하기…): the texts of its fields (it takes them when `serial`
/// changes), its choices, and why it cannot make the archive yet.
pub fn pack_view(draft: &PackDraft) -> PackView {
    let form = &draft.form;
    let problem = draft.problem();
    let wrong = problem.as_ref().filter(|problem| problem.warns());
    let place = |at: Option<usize>| at.and_then(|at| i32::try_from(at).ok()).unwrap_or(0);
    PackView {
        serial: draft.serial,
        items: words::pack_items(&draft.sources).into(),
        texts: ModelRc::from(PackField::ALL.map(|field| SharedString::from(draft.text(field)))),
        wrong: ModelRc::from(
            PackField::ALL.map(|field| wrong.is_some_and(|wrong| wrong.field() == field)),
        ),
        ending: slint::format!(".{}", form.format.ending()),
        folder: draft.folder.to_string().into(),
        formats: ModelRc::from(
            PackFormat::ALL.map(|format| SharedString::from(format_title(format))),
        ),
        format: place(PackFormat::ALL.iter().position(|one| *one == form.format)),
        no_strength: words::pack_no_strength(form.format).into(),
        strength: place(Strength::ALL.iter().position(|one| *one == form.strength)),
        takes_password: form.format.takes_password(),
        hides_names: form.format.hides_names(),
        shown: form.shown,
        names: form.names,
        split: place(Split::ALL.iter().position(|one| *one == form.split)),
        own_piece: form.split == Split::Own,
        warns: wrong.is_some(),
        ok_enabled: problem.is_none(),
        problem: problem
            .map(|problem| words::pack_problem(&problem))
            .unwrap_or_default()
            .into(),
    }
}

/// The window that asks what a way of 바꾸기 needs: its texts, and why its button is off.
pub fn convert_view(draft: &ConvertDraft) -> ConvertView {
    let problem = draft.problem();
    let wrong = problem.filter(|problem| problem.warns());
    let (lock, shown) = match draft.ask {
        ConvertAsk::Pages(_) => (false, false),
        ConvertAsk::Lock { shown, .. } => (true, shown),
    };
    ConvertView {
        serial: draft.serial,
        items: words::pack_items(&draft.sources).into(),
        lock,
        texts: ModelRc::from(ConvertField::ALL.map(|field| SharedString::from(draft.text(field)))),
        wrong: ModelRc::from(
            ConvertField::ALL.map(|field| wrong.is_some_and(|wrong| wrong.field() == field)),
        ),
        shown,
        warns: wrong.is_some(),
        ok_enabled: problem.is_none(),
        problem: problem
            .map(words::convert_problem)
            .unwrap_or_default()
            .into(),
    }
}

/// 태그 달기, numbered `serial` (a new number starts its keys again).
pub fn tags_view(form: &TagForm, serial: i32) -> TagsView {
    let chips = form.chips.iter().map(|(tag, spread)| TagChipView {
        text: tag.text().into(),
        says: words::tag_says(tag.text(), *spread).into(),
        spread: match spread {
            Spread::All => 0,
            Spread::Some => 1,
            Spread::Taken => 2,
        },
    });
    let offers = form.offers.iter().map(|tag| SharedString::from(tag.text()));
    TagsView {
        serial,
        items: words::tagged_items(form.only(), form.items).into(),
        chips: chips.collect::<Vec<_>>().as_slice().into(),
        text: form.text.as_str().into(),
        takes: form.takes,
        offers: offers.collect::<Vec<_>>().as_slice().into(),
        at: form.at.and_then(|at| i32::try_from(at).ok()).unwrap_or(-1),
        problem: form
            .problem
            .map(words::tag_problem)
            .unwrap_or_default()
            .into(),
    }
}

/// 라벨 이름 바꾸기, numbered in the same way.
pub fn label_names_view(names: &LabelNames, serial: i32) -> LabelNamesView {
    LabelNamesView {
        serial,
        colors: Label::ALL
            .map(|label| SharedString::from(words::label_name(label, None)))
            .into(),
        says: Label::ALL
            .map(|label| SharedString::from(words::label_field(label)))
            .into(),
        texts: names.had.each_ref().map(SharedString::from).into(),
        wrong: Label::ALL.map(|label| names.is_wrong(label)).into(),
        problem: if names.can_confirm() {
            SharedString::new()
        } else {
            words::label_name_too_long().into()
        },
    }
}

/// How the window writes `format`: as such archives are called.
fn format_title(format: PackFormat) -> &'static str {
    match format {
        PackFormat::Zip => "ZIP",
        PackFormat::SevenZ => "7z",
        PackFormat::Tar => "TAR",
        PackFormat::TarGz => "TAR.GZ",
        PackFormat::TarXz => "TAR.XZ",
        PackFormat::TarZst => "TAR.ZST",
    }
}

/// The ways to write the name of the search window, in the order it shows them.
pub const SEARCH_NAMES: [FilterBy; 3] = [FilterBy::Wildcards, FilterBy::Text, FilterBy::Regex];

/// The confirmation, numbered `serial` (a new number starts its keys again); its first
/// `MEASURED_LINES` lines go in `head` too, as in [`message_view`].
pub fn confirm_view(confirm: &Confirm, serial: i32) -> ConfirmView {
    ConfirmView {
        serial,
        title: confirm.title.as_str().into(),
        message: confirm.message.as_str().into(),
        detail: confirm.detail.as_str().into(),
        lines: lines_model(&confirm.lines),
        head: lines_model(head(&confirm.lines)),
        question: confirm.question.as_str().into(),
        ok_text: confirm.ok.as_str().into(),
        danger: confirm.danger,
        alt_text: confirm.alt.as_str().into(),
        check_text: confirm.check.as_str().into(),
        checked: confirm.checked,
        cancel_text: confirm.cancel.as_str().into(),
    }
}

/// The window of failed items, with 다시 시도 when they can be tried again. Its first
/// `MEASURED_LINES` lines go in `head` too: the window fits its list to their height once
/// wrapped. Numbered `serial`, as [`confirm_view`].
pub fn message_view(failures: &Failures, serial: i32) -> MessageView {
    MessageView {
        serial,
        title: failures.title.as_str().into(),
        lines: lines_model(&failures.lines),
        head: lines_model(head(&failures.lines)),
        retry: failures.retry.is_some(),
    }
}

/// The window that asks about the item of `question` that failed (XFER-09): what the job was
/// doing, the item by its whole path, and why.
pub fn error_view(question: &ErrorQuestion) -> ErrorView {
    ErrorView {
        serial: i32::try_from(question.id % 0x7FFF_FFFF).unwrap_or(0),
        title: words::error_ask_title(question.work).into(),
        item: words::error_ask_item(&question.failure).into(),
        reason: words::error_ask_reason(&question.failure).into(),
        items_left: if question.items_left > 0 {
            words::items_left(question.items_left).into()
        } else {
            SharedString::new()
        },
        retry_note: words::error_ask_retry_once().into(),
    }
}

/// The first `MEASURED_LINES` of `lines`.
fn head(lines: &[String]) -> &[String] {
    &lines[..lines.len().min(MEASURED_LINES)]
}

/// The recovery dialog, with the times the jobs were submitted in `tz`, numbered `serial` (as
/// [`confirm_view`]).
pub fn recovery_view(recovery: &Recovery, tz: &TimeZone, serial: i32) -> RecoveryView {
    let rows: Vec<String> = recovery
        .jobs
        .iter()
        .map(|job| {
            let submitted = format_time_in(job.submitted, tz);
            words::recovered_job(&job.spec, &submitted, job.started)
        })
        .collect();
    RecoveryView {
        serial,
        title: words::recovery_title(recovery.jobs.len()).into(),
        note: words::recovery_note().into(),
        rows: lines_model(&rows),
    }
}

/// The pre-flight window for `question`; its first `MEASURED_LINES` lines go in `head` too, as
/// in [`message_view`]. Numbered `serial`, as [`confirm_view`].
pub fn preflight_view(question: &PreflightQuestion, serial: i32) -> PreflightView {
    let lines = question.lines();
    PreflightView {
        serial,
        title: words::preflight_title().into(),
        lines: lines_model(&lines),
        head: lines_model(head(&lines)),
        has_blocked: question.has_blocked(),
    }
}

/// The choice of the conflict window's row `number`, as its `answered` callback numbers them:
/// 0 덮어쓰기, 1 건너뛰기, 2 이름 바꿔 둘 다 두기, 3 더 새 파일만 덮어쓰기, 4 크기가 다를 때만
/// 덮어쓰기. Any other number is the safe one, keeping both.
pub fn conflict_choice(number: i32) -> ConflictChoice {
    match number {
        0 => ConflictChoice::Overwrite,
        1 => ConflictChoice::Skip,
        3 => ConflictChoice::OverwriteIfNewer,
        4 => ConflictChoice::OverwriteIfSizeDiffers,
        _ => ConflictChoice::Rename,
    }
}

/// The choice of the error window's button `number`, as its `answered` callback numbers them:
/// 0 다시 시도, 2 중단. Any other number is the one that neither repeats nor stops, 건너뛰기 (1).
pub fn error_choice(number: i32) -> ErrorChoice {
    match number {
        0 => ErrorChoice::Retry,
        2 => ErrorChoice::Abort,
        _ => ErrorChoice::Skip,
    }
}

/// The conflict dialog for `question`, with dates in `tz`.
pub fn conflict_view(question: &ConflictQuestion, tz: &TimeZone) -> ConflictView {
    let conflict = &question.conflict;
    let (incoming_newer, existing_newer) = question.newer();
    let name_of = |path: &VPath| {
        path.file_name().map_or_else(
            || path.to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    };
    let folder_of = |path: &VPath, max: usize| {
        path.parent()
            .map(|folder| short_path(&folder.to_string(), max))
            .unwrap_or_default()
    };
    let size = |entry: &Entry| {
        if entry.kind == EntryKind::Dir {
            "-".to_owned()
        } else {
            words::exact_size(entry.size)
        }
    };
    let time = |entry: &Entry| {
        entry
            .modified
            .map(|t| format_time_in(t, tz))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "-".to_owned())
    };
    let existing_name = name_of(&conflict.target);
    let existing_folder = folder_of(&conflict.target, CARD_PLACE_CHARS);
    let can_overwrite = question.can_overwrite();
    // What each conditional choice does to this file, as the engine would decide it.
    let newer_overwrites = question.would_overwrite(ConflictChoice::OverwriteIfNewer);
    let size_overwrites = question.would_overwrite(ConflictChoice::OverwriteIfSizeDiffers);
    ConflictView {
        serial: i32::try_from(question.id % 0x7FFF_FFFF).unwrap_or(0),
        title: words::conflict_title(conflict.existing.kind).into(),
        description: words::conflict_description(
            &existing_name,
            &folder_of(&conflict.target, SENTENCE_PLACE_CHARS),
        )
        .into(),
        incoming_label: words::conflict_card(true, conflict.incoming.kind, question.work).into(),
        incoming_name: name_of(&conflict.source).into(),
        incoming_place: folder_of(&conflict.source, CARD_PLACE_CHARS).into(),
        incoming_size: size(&conflict.incoming).into(),
        incoming_time: time(&conflict.incoming).into(),
        incoming_newer,
        incoming_dir: conflict.incoming.kind == EntryKind::Dir,
        existing_label: words::conflict_card(false, conflict.existing.kind, question.work).into(),
        existing_name: existing_name.as_str().into(),
        existing_place: existing_folder.as_str().into(),
        existing_size: size(&conflict.existing).into(),
        existing_time: time(&conflict.existing).into(),
        existing_newer,
        existing_dir: conflict.existing.kind == EntryKind::Dir,
        can_overwrite,
        restore: !question.offers_overwrite(),
        overwrite_hint: words::overwrite_hint(can_overwrite, question.work).into(),
        skip_hint: words::skip_hint(conflict.incoming.kind, question.work).into(),
        rename_hint: words::rename_hint(&question.numbered_name()).into(),
        newer_hint: words::newer_hint(can_overwrite, newer_overwrites, question.work).into(),
        newer_overwrites,
        size_hint: words::size_differs_hint(can_overwrite, size_overwrites).into(),
        size_overwrites,
        warning_once: words::overwrite_warning(false).into(),
        warning_all: words::overwrite_warning(true).into(),
        warning_rule_all: words::conditional_warning_all().into(),
        items_left: if question.items_left > 0 {
            words::items_left(question.items_left).into()
        } else {
            SharedString::new()
        },
    }
}

/// `lines` as a list model of text.
fn lines_model(lines: &[String]) -> ModelRc<SharedString> {
    let lines: Vec<SharedString> = lines.iter().map(|line| line.as_str().into()).collect();
    ModelRc::new(VecModel::from(lines))
}

/// Makes `model` hold `rows`, telling the screen only about the rows that differ.
pub fn set_rows<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, row) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::time::{Duration, UNIX_EPOCH};

    use rf_core::ErrorKind;
    use rf_platform::DiskSpace;
    use rf_vfs::VisibilityFilter;
    use slint::SharedPixelBuffer;

    use super::*;
    use crate::format::location_text;
    use crate::i18n::Lang;
    use crate::loader::LoadEvent;
    use crate::pane::shared;

    /// Every word of `shown` is the message of its key in `words`, and none is empty or the key
    /// itself (a message missing in every language).
    fn all_said(shown: &[(&'static str, SharedString)], words: &Localizer, of: &str) {
        assert_eq!(
            shown.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            tr_keys().collect::<Vec<_>>(),
            "{of}"
        );
        for (key, text) in shown {
            assert!(!text.is_empty(), "{of}: {key} is empty");
            assert_ne!(text.as_str(), *key, "{of}: {key} has no message");
            assert_eq!(text.as_str(), words.text(key, &[]), "{of}: {key}");
        }
    }

    /// Each window, the tray icon too, is made with every one of its words (`Tr`, a global of
    /// its own), in the language of the run (Korean in the tests); a window given English shows
    /// every word in English.
    #[test]
    fn every_window_is_made_with_all_its_words_in_korean_or_in_english() {
        i_slint_backend_testing::init_no_event_loop();
        let korean = Localizer::new(Lang::Ko);
        let main = new_main_window().expect("the main window");
        all_said(&spoken(&main), &korean, "main window");
        let notice = new_notice_window().expect("the notice window");
        all_said(&spoken(&notice), &korean, "notice window");
        let jobs = new_job_window().expect("the job window");
        all_said(&spoken(&jobs), &korean, "job window");
        let photos = new_photo_window().expect("the photo viewer's window");
        all_said(&spoken(&photos), &korean, "photo viewer");
        let text = new_text_window().expect("the text viewer's window");
        all_said(&spoken(&text), &korean, "text viewer");
        let pdf = new_pdf_window().expect("the PDF viewer's window");
        all_said(&spoken(&pdf), &korean, "PDF viewer");
        let compare = new_compare_window().expect("the window that compares two folders");
        all_said(&spoken(&compare), &korean, "comparison");
        let dups = new_dups_window().expect("the window that finds duplicate files");
        all_said(&spoken(&dups), &korean, "duplicates");
        let usage = new_usage_window().expect("the window of what takes the room");
        all_said(&spoken(&usage), &korean, "disk usage");
        let tray = new_job_tray().expect("the tray icon");
        all_said(&spoken(&tray), &korean, "tray icon");
        assert_eq!(
            spoken(&main)
                .iter()
                .find(|(key, _)| *key == "command-new-folder")
                .map(|(_, text)| text.as_str()),
            Some("새 폴더")
        );

        let english = Localizer::new(Lang::En);
        speak_in(&main, &english);
        all_said(&spoken(&main), &english, "main window in English");
        let shown = spoken(&main);
        let said = |key: &str| {
            shown
                .iter()
                .find(|(shown_key, _)| *shown_key == key)
                .map(|(_, text)| text.to_string())
        };
        assert_eq!(said("command-new-folder").as_deref(), Some("New Folder"));
        assert_eq!(said("view-dual-pane").as_deref(), Some("Dual Pane"));
        // A window's words are its own: the others keep theirs.
        all_said(
            &spoken(&jobs),
            &korean,
            "job window after the main one's English",
        );
    }

    /// The folder of the screens, `crates/rf-ui/ui`.
    fn ui_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")
    }

    /// The windows' icon, `ui/app-icon.png` (drawn by `scripts/make-icons.py`), is a PNG of 256
    /// pixels a side.
    #[test]
    fn the_window_icon_is_a_png_of_256_pixels() {
        let bytes = std::fs::read(ui_dir().join("app-icon.png")).expect("ui/app-icon.png");
        let icon = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .expect("ui/app-icon.png is a PNG");
        assert_eq!((icon.width(), icon.height()), (256, 256));
    }

    /// Every window of the app shows its icon in the title bar and the taskbar: each component
    /// of the screens that inherits `Window` (or `Dialog`, also a window of its own) binds
    /// `icon: @image-url("app-icon.png")` itself, not only an element inside it. The scan reaches
    /// the windows that the makers build.
    #[test]
    fn every_window_shows_the_app_icon() {
        const ICON: &str = r#"@image-url("app-icon.png")"#;
        // The scan: what a comment or a string says is not code, and an element's binding is
        // the element's.
        let sample = concat!(
            "component Sample inherits Window {\n",
            "    // icon: @image-url(\"other.png\");\n",
            "    title: \"icon: x; {\";\n",
            "    Button { icon: \"back\"; }\n",
            "    icon: @image-url(\"app-icon.png\");\n",
            "}\n",
        );
        let code = slint_code(sample);
        assert_eq!(code.len(), sample.len());
        let body = code.find('{').expect("a body") + 1;
        let spans = own_bindings(&code, body, "icon");
        let values: Vec<&str> = spans
            .iter()
            .map(|&(from, to)| sample[from..to].trim())
            .collect();
        assert_eq!(values, [ICON]);

        let window = regex::Regex::new(r"\bcomponent\s+([\w-]+)\s+inherits\s+(Window|Dialog)\s*\{")
            .expect("a pattern");
        let mut files: Vec<PathBuf> = std::fs::read_dir(ui_dir())
            .expect("the screens' folder")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "slint"))
            .collect();
        files.sort();
        let mut windows = Vec::new();
        for path in files {
            let source = std::fs::read_to_string(&path).expect("a .slint file");
            let code = slint_code(&source);
            for found in window.captures_iter(&code) {
                let name = found[1].to_owned();
                let body = found.get(0).expect("the match").end();
                let values: Vec<&str> = own_bindings(&code, body, "icon")
                    .iter()
                    .map(|&(from, to)| source[from..to].trim())
                    .collect();
                assert_eq!(values, [ICON], "{}: {name}", path.display());
                windows.push(name);
            }
        }
        for made in [
            "MainWindow",
            "NoticeWindow",
            "JobWindow",
            "PhotoWindow",
            "TextWindow",
            "PdfWindow",
            "CompareWindow",
            "DupsWindow",
            "UsageWindow",
        ] {
            assert!(
                windows.iter().any(|name| name == made),
                "{made}: {windows:?}"
            );
        }
    }

    /// The Slint source `source` with its comments and the insides of its strings made spaces,
    /// byte for byte: what is left is the code, at the offsets it has in `source`.
    fn slint_code(source: &str) -> String {
        fn blank(code: &mut String, c: char) {
            code.extend(std::iter::repeat_n(' ', c.len_utf8()));
        }
        let mut code = String::with_capacity(source.len());
        let mut chars = source.chars().peekable();
        let (mut in_string, mut in_line_comment, mut in_block_comment) = (false, false, false);
        while let Some(c) = chars.next() {
            if in_line_comment {
                in_line_comment = c != '\n';
                if in_line_comment {
                    blank(&mut code, c);
                } else {
                    code.push(c);
                }
            } else if in_block_comment {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    code.push_str("  ");
                    in_block_comment = false;
                } else if c == '\n' {
                    code.push(c);
                } else {
                    blank(&mut code, c);
                }
            } else if in_string {
                if c == '"' {
                    in_string = false;
                    code.push(c);
                } else {
                    blank(&mut code, c);
                    // An escaped character, `\"` among them, stays in the string.
                    if c == '\\'
                        && let Some(escaped) = chars.next()
                    {
                        blank(&mut code, escaped);
                    }
                }
            } else if c == '"' {
                in_string = true;
                code.push(c);
            } else if c == '/' && matches!(chars.peek(), Some('/' | '*')) {
                in_block_comment = chars.next() == Some('*');
                in_line_comment = !in_block_comment;
                code.push_str("  ");
            } else {
                code.push(c);
            }
        }
        code
    }

    /// The bindings of `property` that the block of `code` ([`slint_code`]) opening at `body`
    /// (just after its `{`) holds itself, not those of the elements inside it: each as the span
    /// from after its colon to its semicolon.
    fn own_bindings(code: &str, body: usize, property: &str) -> Vec<(usize, usize)> {
        let bytes = code.as_bytes();
        let in_name = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        let mut found = Vec::new();
        let mut depth = 1;
        let mut at = body;
        while at < bytes.len() && depth > 0 {
            match bytes[at] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ if depth == 1
                    && bytes[at..].starts_with(property.as_bytes())
                    && !in_name(bytes[at - 1]) =>
                {
                    let after = at + property.len();
                    let colon = after
                        + bytes[after..]
                            .iter()
                            .take_while(|b| b.is_ascii_whitespace())
                            .count();
                    if bytes.get(colon) == Some(&b':') && bytes.get(colon + 1) != Some(&b'=') {
                        let end = colon
                            + bytes[colon..]
                                .iter()
                                .position(|&b| b == b';')
                                .expect("a binding ends with `;`");
                        found.push((colon + 1, end));
                        at = end;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        found
    }

    /// How large a file is that is not there is not known: no size shows, and not a size of nothing.
    #[test]
    fn a_missing_file_shows_no_size() {
        let mut entry = Entry::new("a.txt", EntryKind::File);
        let size = |entry: &Entry| file_row(entry, false, &TimeZone::UTC, true).size;
        assert_eq!(size(&entry).as_str(), "0 바이트");
        for why in [Missing::Gone, Missing::Offline] {
            entry.missing = Some(why);
            assert_eq!(size(&entry).as_str(), "");
        }
    }

    /// The words Rust makes for the window with a name or a key in them (screen.ftl).
    #[test]
    fn the_window_s_words_with_a_name_hold_it() {
        let root = system_root();
        let docs = root.join("docs").expect("a plain name");
        let shown = crumbs(&[docs]);
        assert_eq!(shown[0].subfolders.as_str(), "‘docs’ 하위 폴더");
        let entry = Entry::new("a.txt", EntryKind::File);
        let row = file_row(&entry, false, &TimeZone::UTC, true);
        assert_eq!(row.select.as_str(), "a.txt 선택");
        // Without its extension shown, the name the row shows.
        let row = file_row(&entry, false, &TimeZone::UTC, false);
        assert_eq!(row.select.as_str(), "a 선택");
        assert_eq!(
            words::quick_look_hint("Space"),
            "← → 이전·다음 파일 · Space 닫기"
        );
        let english = Localizer::new(Lang::En);
        assert_eq!(
            english.text("crumb-subfolders", &[("name", "docs".into())]),
            "Subfolders of “docs”"
        );
        assert_eq!(
            english.text("row-select", &[("name", "a.txt".into())]),
            "Select a.txt"
        );
    }

    fn names(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_graph_s_line_goes_through_its_points() {
        // Fewer than two points make no line.
        assert_eq!(graph_path(&[]), "");
        assert_eq!(graph_path(&[(120.0, 0.0)]), "");
        assert_eq!(
            graph_path(&[(115.93, 28.0), (117.966, 14.0), (120.0, 0.0)]),
            "M115.9 28.0 L118.0 14.0 L120.0 0.0"
        );
        // Samples of zero draw a line along the bottom of the box.
        let flat = graph_path(&speed_points(&[0, 0], 120.0, 28.0));
        assert_eq!(flat, "M118.0 28.0 L120.0 28.0");
        // A full minute spans the box.
        let full: Vec<u64> = (0..60).collect();
        let line = graph_path(&speed_points(&full, 120.0, 28.0));
        assert!(line.starts_with("M0.0 28.0 L"), "{line}");
        assert!(line.ends_with(" L120.0 0.0"), "{line}");
        assert_eq!(line.matches('L').count(), 59);
    }

    #[test]
    fn a_job_s_row_shows_its_file_its_graph_and_its_place_in_the_queue() {
        use crate::jobs::QueueMoves;

        let row = JobRow {
            id: rf_jobs::JobId(1),
            title: "복사 중".to_owned(),
            detail: "assets → 백업".to_owned(),
            fraction: 0.5,
            progress: "1 / 2 항목".to_owned(),
            paused: false,
            waiting: false,
            current: "로고.png".to_owned(),
            speeds: Some(vec![10, 20]),
            queued: None,
        };
        let graph = (120.0, 28.0);
        let view = job_row_view(&row, graph);
        assert_eq!(view.current, "로고.png");
        assert!(view.graphed);
        assert_eq!(view.graph, "M118.0 14.0 L120.0 0.0");
        assert!(!view.can_up && !view.can_down);
        // The line is made for the box it is given: in one half as large, it is half as large.
        assert_eq!(
            job_row_view(&row, (60.0, 14.0)).graph,
            "M59.0 7.0 L60.0 0.0"
        );
        // A copy that has no sample yet has its box, and no line in it.
        let fresh = job_row_view(
            &JobRow {
                speeds: Some(Vec::new()),
                ..row.clone()
            },
            graph,
        );
        assert!(fresh.graphed);
        assert_eq!(fresh.graph, "");
        // A job that moves no bytes has neither.
        let trash = job_row_view(
            &JobRow {
                speeds: None,
                ..row.clone()
            },
            graph,
        );
        assert!(!trash.graphed);
        assert_eq!(trash.graph, "");
        // A job that waits: its buttons are on for the ways it can go.
        for (up, down) in [(false, false), (false, true), (true, true), (true, false)] {
            let waits = JobRow {
                speeds: None,
                queued: Some(QueueMoves { up, down }),
                ..row.clone()
            };
            let view = job_row_view(&waits, graph);
            assert_eq!((view.can_up, view.can_down), (up, down));
            assert!(!view.graphed);
        }
    }

    /// The root of the system's drive, which `VPath::local` takes on every system: `C:\` on
    /// Windows, where a bare `\` names no drive, and `/` elsewhere.
    fn system_root() -> VPath {
        VPath::local(if cfg!(windows) { r"C:\" } else { "/" }).expect("the root is local")
    }

    /// The sidebar name of [`system_root`], as `places::drive` gives it.
    fn system_drive_label() -> String {
        if cfg!(windows) {
            words::drive_letter('C')
        } else {
            words::system_disk().to_owned()
        }
    }

    /// `old` with `steps` applied the way Slint applies notifications to its rows.
    fn apply<T: Clone>(old: &[T], new: &[T], steps: &[RowChange]) -> Vec<Option<T>> {
        let mut list: Vec<Option<T>> = old.iter().cloned().map(Some).collect();
        for step in steps {
            match *step {
                RowChange::Removed { at, count } => {
                    list.drain(at..at + count);
                }
                RowChange::Added { at, count } => {
                    for k in 0..count {
                        list.insert(at + k, Some(new[at + k].clone()));
                    }
                }
                RowChange::Changed { at } => list[at] = Some(new[at].clone()),
            }
        }
        list
    }

    fn check(old: &[&str], new: &[&str]) -> Vec<RowChange> {
        let (old, new) = (names(old), names(new));
        let steps = diff_rows(&old, &new, OsString::as_os_str).expect("a few steps");
        let applied = apply(&old, &new, &steps);
        let expected: Vec<Option<OsString>> = new.iter().cloned().map(Some).collect();
        assert_eq!(applied, expected, "{steps:?}");
        steps
    }

    #[test]
    fn diff_of_equal_lists_is_empty() {
        assert_eq!(check(&["a", "b", "c"], &["a", "b", "c"]), []);
        assert_eq!(check(&[], &[]), []);
    }

    #[test]
    fn diff_adds_and_removes_in_runs() {
        assert_eq!(
            check(&["a", "d"], &["a", "b", "c", "d"]),
            [RowChange::Added { at: 1, count: 2 }]
        );
        assert_eq!(
            check(&["a", "b", "c", "d"], &["a", "d"]),
            [RowChange::Removed { at: 1, count: 2 }]
        );
        assert_eq!(
            check(&["a", "b", "c"], &["x", "a", "c", "y"]),
            [
                RowChange::Added { at: 0, count: 1 },
                RowChange::Removed { at: 2, count: 1 },
                RowChange::Added { at: 3, count: 1 },
            ]
        );
        check(&[], &["a", "b"]);
        check(&["a", "b"], &[]);
    }

    #[test]
    fn diff_moves_a_row_that_changed_place() {
        check(&["a", "b", "c", "d"], &["b", "c", "d", "a"]);
        check(&["b", "c", "d", "a"], &["a", "b", "c", "d"]);
        check(&["a", "b", "c", "d", "e"], &["e", "d", "c", "b", "a"]);
        check(&["a", "b", "c"], &["c", "x", "a"]);
    }

    #[test]
    fn diff_reports_rows_that_changed_in_place() {
        let old = [("a", 1), ("b", 1), ("c", 1)];
        let new = [("a", 1), ("b", 2), ("x", 0), ("c", 3)];
        let steps = diff_rows(&old, &new, |row| OsStr::new(row.0)).expect("a few steps");
        // The changes come last, at their places in the new list.
        assert_eq!(
            steps,
            [
                RowChange::Added { at: 2, count: 1 },
                RowChange::Changed { at: 1 },
                RowChange::Changed { at: 3 },
            ]
        );
        let applied: Vec<_> = apply(&old, &new, &steps).into_iter().flatten().collect();
        assert_eq!(applied, new);
    }

    #[test]
    fn diff_gives_up_on_many_changes() {
        let old: Vec<String> = (0..2000).map(|i| format!("a{i}")).collect();
        let new: Vec<String> = (0..2000).step_by(2).map(|i| format!("a{i}")).collect();
        assert_eq!(diff_rows(&old, &new, |s| OsStr::new(s.as_str())), None);
        // A long list with one change is still told row by row.
        let mut one_more = old.clone();
        one_more.insert(1000, "new".to_owned());
        assert_eq!(
            diff_rows(&old, &one_more, |s| OsStr::new(s.as_str())),
            Some(vec![RowChange::Added { at: 1000, count: 1 }])
        );
    }

    fn entry(name: &str, kind: EntryKind, size: u64) -> Entry {
        let mut entry = Entry::new(name, kind);
        entry.size = size;
        entry
    }

    #[test]
    fn rows_show_what_the_list_needs() {
        let mut pdf = entry("설계안.pdf", EntryKind::File, 1_258_291);
        pdf.modified = Some(UNIX_EPOCH + Duration::from_mins(29_356_280));
        let row = file_row(&pdf, true, &TimeZone::UTC, true);
        assert_eq!(row.name, "설계안.pdf");
        // Without the extensions, the name before it; the 확장자 column keeps it.
        let bare = file_row(&pdf, true, &TimeZone::UTC, false);
        assert_eq!(
            (bare.name.as_str(), bare.extension.as_str()),
            ("설계안", "pdf")
        );
        assert_eq!(row.size, "1.2 MB");
        assert_eq!(row.modified, "2025-10-25 07:20");
        assert_eq!(row.kind, "PDF 문서");
        assert!(row.selected && !row.is_dir && !row.is_link && !row.hidden);

        let mut dot = entry(".config", EntryKind::Dir, 4096);
        dot.attributes |= Attributes::HIDDEN;
        let row = file_row(&dot, false, &TimeZone::UTC, true);
        // A folder has no size, and no time when none is known.
        assert_eq!((row.size.as_str(), row.modified.as_str()), ("", ""));
        assert!(row.is_dir && row.hidden && !row.selected);

        let link = file_row(
            &entry("latest", EntryKind::Symlink, 9),
            false,
            &TimeZone::UTC,
            true,
        );
        assert!(link.is_link && !link.is_dir);
        assert_eq!(link.size, "");
        // A link may lead to a folder: its 확장자 column is empty, as its name shows whole.
        let album = file_row(
            &entry("앨범.2025", EntryKind::Symlink, 9),
            false,
            &TimeZone::UTC,
            false,
        );
        assert_eq!(
            (album.name.as_str(), album.extension.as_str()),
            ("앨범.2025", "")
        );
    }

    #[test]
    fn file_rows_follow_entries_and_selection() {
        let model = FileRows::default();
        let mut selection = Selection::default();
        let list = shared([
            entry("a", EntryKind::Dir, 0),
            entry("b.txt", EntryKind::File, 10),
        ]);
        model.sync(&list, &selection);
        assert_eq!(model.row_count(), 2);
        assert_eq!(model.row_data(1).map(|row| row.name), Some("b.txt".into()));
        assert!(!model.row_data(1).is_some_and(|row| row.selected));

        selection.click(1, &list);
        model.sync(&list, &selection);
        assert!(model.row_data(1).is_some_and(|row| row.selected));

        let mut changed = list.clone();
        changed[1] = Row::new(entry("b.txt", EntryKind::File, 2048));
        changed.insert(1, Row::new(entry("ab", EntryKind::File, 1)));
        model.sync(&changed, &selection);
        let shown: Vec<FileRow> = (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .collect();
        assert_eq!(shown.len(), 3);
        assert_eq!(shown[1].name, "ab");
        assert_eq!(shown[2].size, "2 KB");
        // The selection is by name.
        assert!(shown[2].selected && !shown[1].selected);
        assert_eq!(model.row_data(3), None);
    }

    #[test]
    fn rows_that_only_came_are_told_without_a_lookup() {
        let same = |a: &(u32, bool), b: &(u32, bool)| a.0 == b.0;
        let rows =
            |ids: &[u32]| -> Vec<(u32, bool)> { ids.iter().map(|&id| (id, false)).collect() };
        let added = |at, count| RowChange::Added { at, count };
        let steps = |old: &[u32], new: &[u32]| rows_added(&rows(old), &rows(new), same);
        assert_eq!(
            steps(&[2, 5], &[1, 2, 3, 4, 5, 6]),
            Added::Steps(vec![added(0, 1), added(2, 2), added(5, 1)])
        );
        assert_eq!(steps(&[], &[1, 2]), Added::Steps(vec![added(0, 2)]));
        assert_eq!(steps(&[1, 2], &[1, 2]), Added::Steps(vec![]));
        // One went, or moved: not told here.
        assert_eq!(steps(&[1, 2], &[1, 3]), Added::NotOnly);
        assert_eq!(steps(&[1, 2], &[2, 1]), Added::NotOnly);
        // One shows something else.
        assert_eq!(rows_added(&rows(&[1]), &[(1, true)], same), Added::NotOnly);
        // Too many places at once: the list starts over.
        let old: Vec<u32> = (0..600).map(|i| i * 2).collect();
        let new: Vec<u32> = (0..1200).collect();
        assert_eq!(steps(&old, &new), Added::TooMany);
        // The same steps as the other way finds.
        let (old, new) = (rows(&[2, 5, 9]), rows(&[0, 2, 3, 5, 9, 10]));
        let steps = diff_rows(&old, &new, |row| row.0).expect("few steps");
        assert_eq!(rows_added(&old, &new, same), Added::Steps(steps));
    }

    #[test]
    fn only_rows_that_wear_something_else_are_told() {
        use crate::stickers::tests::{add, at, give, items, seen};
        use crate::stickers::{Change, Label, LabelChange, Stickers};

        let (mut pane, request) = Pane::new(at("a"), VisibilityFilter::default());
        pane.handle(LoadEvent::Listed {
            generation: request.generation,
            entries: ["a", "b", "c"]
                .map(|name| entry(name, EntryKind::File, 1))
                .into(),
        });
        let models = PaneModels::default();
        models.view(&pane, true);
        // The list reads back each row that it is told of.
        let told = Rc::new(RefCell::new(Vec::<String>::new()));
        let record = Rc::clone(&told);
        let list = slint::FilterModel::new(Rc::clone(&models.rows), move |row: &FileRow| {
            record.borrow_mut().push(row.name.to_string());
            true
        });
        assert_eq!(list.row_count(), 3);
        told.borrow_mut().clear();
        let mut all = Stickers::default();
        let mut shows = |change: &mut dyn FnMut(&mut Stickers)| {
            change(&mut all);
            let now = Arc::new(seen(all.clone()));
            pane.tabs_mut()[0].dress(&now, None);
            models.view(&pane, true);
            let rows = list.iter();
            let rows: Vec<String> = rows
                .map(|row| format!("{}/{}", row.label_name, row.tag_names))
                .collect();
            (std::mem::take(&mut *told.borrow_mut()), rows)
        };
        let says = |told: &[&str], rows: [&str; 3]| {
            let text = |list: &[&str]| -> Vec<String> {
                list.iter().map(|&text| text.to_owned()).collect()
            };
            (text(told), text(&rows))
        };
        let (none, rows) = shows(&mut |_| {});
        assert_eq!((none, rows), says(&[], ["/", "/", "/"]));
        let given = shows(&mut |all| {
            all.change(&items("a", &["b"]), &give(Label::Red));
        });
        assert_eq!(given, says(&["b"], ["/", "빨강/", "/"]));
        let tagged = shows(&mut |all| {
            all.change(&items("a", &["c"]), &add(&["여행", "일"]));
        });
        assert_eq!(tagged.1, says(&[], ["/", "빨강/", "/여행, 일"]).1);
        assert!(!tagged.0.contains(&"a".to_owned()), "{:?}", tagged.0);
        // Something of another folder is no news.
        let other = shows(&mut |all| {
            all.change(&items("b", &["a"]), &give(Label::Red));
        });
        assert_eq!(other.0, [""; 0]);
        // What a label is called shows too.
        let named = shows(&mut |all| {
            let mut names = [const { None }; 7];
            names[0] = Some("중요".to_owned());
            all.name_labels(names);
        });
        assert_eq!(named.1[1], "중요/");
        let taken = shows(&mut |all| {
            let change = Change {
                label: LabelChange::TakeOff,
                ..Change::default()
            };
            all.change(&items("a", &["b"]), &change);
        });
        assert!(taken.0.contains(&"b".to_owned()));
        assert_eq!(taken.1[1], "/");
        // The widths that the heads fit to know the words too.
        let texts = models.rows.texts(Column::Tags, 0, 3);
        assert!(texts.lines().any(|line| line == "여행, 일"), "{texts:?}");
    }

    #[test]
    fn file_rows_dim_the_items_cut_by_name() {
        let model = FileRows::default();
        let selection = Selection::default();
        let list = shared([
            entry("a", EntryKind::Dir, 0),
            entry("b.txt", EntryKind::File, 10),
        ]);
        let cut = |model: &FileRows| -> Vec<bool> {
            (0..model.row_count())
                .filter_map(|i| model.row_data(i).map(|row| row.cut))
                .collect()
        };
        model.sync(&list, &selection);
        assert_eq!(cut(&model), [false, false]);
        // Dimmed from the next sync on, the rows as they are.
        model.set_cut(HashSet::from([OsString::from("b.txt")]));
        assert_eq!(cut(&model), [false, false]);
        model.sync(&list, &selection);
        assert_eq!(cut(&model), [false, true]);
        // A row that comes keeps the dimming of its name; one that goes takes it along.
        let mut changed = list.clone();
        changed.insert(0, Row::new(entry("0.txt", EntryKind::File, 1)));
        model.sync(&changed, &selection);
        assert_eq!(cut(&model), [false, false, true]);
        model.set_cut(HashSet::new());
        model.sync(&changed, &selection);
        assert_eq!(cut(&model), [false, false, false]);
        // The row of `file_row` alone is never dimmed.
        let row = file_row(&list[1], false, &TimeZone::UTC, true);
        assert!(!row.cut);
    }

    #[test]
    fn a_list_keeps_its_thumbnails_to_a_count_and_to_bytes() {
        let picture = |side: u32| {
            slint::Image::from_rgba8(SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side))
        };
        let stamp = ThumbStamp {
            size: 48,
            len: 1,
            mtime: None,
        };
        let mut thumbs = ShownThumbs::new();
        for (came, (name, side)) in [("a", 10), ("b", 10), ("c", 10), ("d", 20)]
            .into_iter()
            .enumerate()
        {
            let came = u64::try_from(came).expect("a few");
            thumbs.insert(PathBuf::from(name), (stamp, picture(side), came));
        }
        let names = |thumbs: &ShownThumbs| {
            let mut names: Vec<String> = thumbs
                .keys()
                .map(|path| path.display().to_string())
                .collect();
            names.sort();
            names
        };
        let none = HashSet::new();
        // 400 bytes each for the three first, 1600 for the last: 2800 bytes in all.
        trim_shown(&mut thumbs, 10, 2800, &none);
        assert_eq!(names(&thumbs), ["a", "b", "c", "d"]);
        trim_shown(&mut thumbs, 10, 2400, &none);
        assert_eq!(names(&thumbs), ["b", "c", "d"], "the first that came goes");
        // Those on screen stay, over the budget too: the next one goes in their place.
        let screen = HashSet::from([PathBuf::from("b")]);
        trim_shown(&mut thumbs, 2, 10_000, &screen);
        assert_eq!(names(&thumbs), ["b", "d"]);
        trim_shown(&mut thumbs, 1, 100, &screen);
        assert_eq!(names(&thumbs), ["b", "d"], "nothing left to forget");
        // The last that came stays, however large.
        trim_shown(&mut thumbs, 10, 100, &none);
        assert_eq!(names(&thumbs), ["d"]);
        assert_eq!(image_bytes(&thumbs[&PathBuf::from("d")].1), 1600);
    }

    #[test]
    fn a_list_keeps_the_thumbnails_on_screen_past_its_budget() {
        let model = FileRows::default();
        let dir = std::env::temp_dir().join("rf-thumb-screen");
        let list = shared((0..4).map(|i| entry(&format!("p{i}.png"), EntryKind::File, 1)));
        model.set_folder(Some(&dir));
        model.sync(&list, &Selection::default());
        model.set_on_screen(0, 1);
        assert_eq!(
            model.on_screen_paths(),
            HashSet::from([dir.join("p0.png"), dir.join("p1.png")])
        );
        model.set_on_screen(3, 9);
        assert_eq!(model.on_screen_paths(), HashSet::from([dir.join("p3.png")]));
        model.set_on_screen(1, 0);
        assert!(model.on_screen_paths().is_empty());
        model.set_folder(None);
        model.set_on_screen(0, 3);
        assert!(
            model.on_screen_paths().is_empty(),
            "no folder, no thumbnails"
        );
    }

    #[test]
    fn file_rows_show_the_thumbnails_of_their_folder() {
        let model = FileRows::default();
        let dir = std::env::temp_dir().join("rf-thumb-rows");
        let list = shared([
            entry("a.png", EntryKind::File, 1),
            entry("b.png", EntryKind::File, 1),
        ]);
        model.set_folder(Some(&dir));
        model.sync(&list, &Selection::default());
        let widths = |model: &FileRows| -> Vec<u32> {
            (0..model.row_count())
                .filter_map(|i| model.row_data(i).map(|row| row.thumb.size().width))
                .collect()
        };
        assert_eq!(
            widths(&model),
            [0, 0],
            "each kind's icon until a thumbnail comes"
        );
        let picture = slint::Image::from_rgba8(SharedPixelBuffer::new(6, 3));
        let stamp = |size| ThumbStamp {
            size,
            len: 1,
            mtime: None,
        };
        // A wrong hint finds the row all the same.
        model.set_thumb(Some(0), &dir.join("b.png"), stamp(48), picture.clone());
        assert_eq!(widths(&model), [0, 6]);
        assert!(model.has_thumb(&dir.join("b.png"), stamp(48)));
        assert!(
            !model.has_thumb(&dir.join("b.png"), stamp(96)),
            "another size is asked for again"
        );
        // One of another folder is not this list's.
        model.set_thumb(
            None,
            &std::env::temp_dir().join("a.png"),
            stamp(48),
            picture.clone(),
        );
        assert_eq!(widths(&model), [0, 6]);
        // Another folder with the same names shows none of these.
        model.set_folder(Some(&dir.join("other")));
        assert_eq!(widths(&model), [0, 0]);
        model.set_folder(Some(&dir));
        model.set_thumb(None, &dir.join("a.png"), stamp(48), picture);
        assert_eq!(widths(&model), [6, 0]);
        model.clear_thumbs();
        assert_eq!(widths(&model), [0, 0]);
    }

    #[test]
    fn a_file_that_changed_loses_its_thumbnail_and_is_asked_for_again() {
        let model = FileRows::default();
        let dir = std::env::temp_dir().join("rf-thumb-changed");
        let path = dir.join("a.png");
        let mut file = entry("a.png", EntryKind::File, 10);
        file.modified = Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        model.set_folder(Some(&dir));
        model.sync(&shared([file.clone()]), &Selection::default());
        let width = |model: &FileRows| model.row_data(0).map(|row| row.thumb.size().width);
        let old = ThumbStamp {
            size: 48,
            len: file.size,
            mtime: file.modified,
        };
        let picture = slint::Image::from_rgba8(SharedPixelBuffer::new(6, 3));
        model.set_thumb(None, &path, old, picture.clone());
        assert!(model.has_thumb(&path, old));
        assert_eq!(width(&model), Some(6));

        // Overwritten: the same name, a later time. The old picture is no longer its own.
        file.modified = file.modified.map(|time| time + Duration::from_secs(5));
        model.sync(&shared([file.clone()]), &Selection::default());
        let new = ThumbStamp {
            mtime: file.modified,
            ..old
        };
        assert!(!model.has_thumb(&path, new), "asked for again");
        assert_eq!(width(&model), Some(0), "its kind's icon until then");
        // The old picture arriving late is dropped; the new one shows.
        model.set_thumb(None, &path, old, picture.clone());
        assert!(!model.has_thumb(&path, new));
        assert_eq!(width(&model), Some(0));
        model.set_thumb(None, &path, new, picture);
        assert!(model.has_thumb(&path, new));
        assert_eq!(width(&model), Some(6));
    }

    #[test]
    fn file_rows_show_dates_in_the_time_zone_given() {
        let model = FileRows::default();
        let mut dated = entry("a.txt", EntryKind::File, 1);
        dated.modified = Some(UNIX_EPOCH + Duration::from_mins(29_356_280));
        model.sync(&shared([dated]), &Selection::default());
        let modified = || model.row_data(0).map(|row| row.modified);
        assert_eq!(modified(), Some("2025-10-25 07:20".into()));
        model.set_time_zone(TimeZone::fixed(jiff::tz::offset(9)));
        assert_eq!(modified(), Some("2025-10-25 16:20".into()));
    }

    #[test]
    fn a_folder_that_failed_shows_why_and_no_count() {
        let folder = VPath::local(std::env::temp_dir().join("gone")).expect("a local path");
        let (mut pane, request) = Pane::new(folder, VisibilityFilter::default());
        let models = PaneModels::default();
        assert_eq!(models.view(&pane, true).status, "항목 0개");
        pane.handle(LoadEvent::Failed {
            generation: request.generation,
            kind: ErrorKind::NotFound,
        });
        let view = models.view(&pane, true);
        assert_eq!(view.error, "찾을 수 없습니다");
        assert_eq!(view.status, "");
        assert!(!view.loading);
    }

    #[test]
    fn an_archive_s_tab_has_its_name_its_icon_and_one_path() {
        let file = std::env::temp_dir().join("자료").join("사진.zip");
        let inside = VPath::archive(&VPath::local(&file).expect("a local path"));
        let folder = inside.join("여름").expect("a name");
        for (place, name) in [(&inside, "사진.zip"), (&folder, "여름")] {
            let (pane, _) = Pane::new(place.clone(), VisibilityFilter::default());
            let models = PaneModels::default();
            let view = models.view(&pane, true);
            let tab = view.tabs.row_data(0).expect("one tab");
            assert_eq!(tab.title, name);
            assert!(tab.in_archive);
            assert_eq!(view.path_text, place.to_string());
        }
        let shown = file.join("여름").display().to_string();
        assert_eq!(folder.to_string(), shown);
        let labels: Vec<String> = crumbs(&ancestors(&folder))
            .iter()
            .map(|crumb| crumb.label.to_string())
            .collect();
        assert_eq!(labels[labels.len() - 3..], ["자료", "사진.zip", "여름"]);
        let visit = TabPlace {
            folder: inside,
            asked: None,
        };
        let above = short_path(
            &std::env::temp_dir().join("자료").display().to_string(),
            VISIT_PLACE_CHARS,
        );
        assert_eq!(
            visit_title(&visit, &Stickers::default()),
            words::history_entry("사진.zip", Some(&above))
        );
    }

    /// The rows of a flat view by folder tell what they are, in the order of the folders; those of any
    /// other list tell nothing of the kind.
    #[test]
    fn a_list_by_folder_tells_its_heads_from_its_files() {
        let folder = VPath::local(std::env::temp_dir().join("사진")).expect("a local path");
        let (mut pane, _) = Pane::new(folder, VisibilityFilter::default());
        let models = PaneModels::default();
        let below = |parts: &[&str], kind| {
            let path: PathBuf = parts.iter().collect();
            let mut row = Entry::new(path.as_os_str(), kind);
            row.label = path.file_name().map(OsString::from);
            Row::new(row)
        };
        let deep = below(&["여름", "바다"], EntryKind::Dir);
        let way = Path::new(&deep.name).display().to_string();
        let items = [
            below(&["a.png"], EntryKind::File),
            deep,
            below(&["여름", "바다", "b.png"], EntryKind::File),
        ];
        let mut told = |flat| {
            let request = pane.tabs_mut()[0].show_deep(Asked::Flat(flat));
            let mut entries = items.to_vec();
            rf_vfs::sort_entries(&mut entries, &request.sort);
            pane.handle(LoadEvent::Found {
                generation: request.generation,
                sort: request.sort,
                entries,
                done: Some(rf_search::Walked::default()),
            });
            let view = models.view(&pane, true);
            let rows: Vec<(String, i32, String)> = view
                .rows
                .iter()
                .map(|row| (row.name.into(), row.group, row.way.into()))
                .collect();
            (view, rows)
        };
        let (view, rows) = told(Flat::ByFolder);
        assert!(view.deep_flat && view.deep_by_folder && !view.deep_folders);
        assert_eq!(view.deep_title, "폴더별로 묶은 하위 파일");
        assert_eq!(view.deep_note, "2개");
        let row = |name: &str, group, way: &str| (name.to_owned(), group, way.to_owned());
        assert_eq!(
            rows,
            [
                row("a.png", 0, ""),
                row("바다", 1, &way),
                row("b.png", 2, ""),
            ]
        );
        let (view, rows) = told(Flat::All);
        assert!(view.deep_flat && !view.deep_by_folder && view.deep_folders);
        assert_eq!(view.deep_note, "3개");
        assert!(
            rows.iter()
                .all(|(_, group, way)| *group == 0 && way.is_empty())
        );
    }

    #[test]
    fn a_list_of_what_is_below_a_folder_says_what_it_is_and_where_each_item_is() {
        use rf_search::Walked;

        let folder = VPath::local(std::env::temp_dir().join("사진")).expect("a local path");
        let (mut pane, _) = Pane::new(folder.clone(), VisibilityFilter::default());
        let models = PaneModels::default();
        let plain = models.view(&pane, true);
        assert!(!plain.deep && !plain.deep_going && plain.deep_title.is_empty());
        let request = pane.tabs_mut()[0].show_deep(Asked::Flat(Flat::Files));
        let view = models.view(&pane, true);
        assert!(view.deep && view.deep_going && view.deep_flat && !view.deep_folders);
        assert_eq!(view.deep_title, "하위 파일 모아 보기");
        assert_eq!(view.deep_note, "0개 · 폴더 0개 확인 중…");
        assert_eq!(view.deep_empty, "하위 폴더를 확인하는 중…");
        let tab = |view: &PaneView| view.tabs.row_data(0).map(|tab| tab.title.to_string());
        assert_eq!(tab(&view), Some("사진 (하위 폴더까지)".to_owned()));
        // The folder's own path is the address still.
        assert_eq!(view.path_text, location_text(&folder));

        let deep_name: OsString = Path::new("여름").join("바다").join("a.png").into();
        let mut deep = entry("", EntryKind::File, 1);
        deep.name.clone_from(&deep_name);
        deep.label = Some("a.png".into());
        let found = |done| LoadEvent::Found {
            generation: request.generation,
            sort: request.sort,
            entries: shared([entry("b.png", EntryKind::File, 1), deep.clone()]),
            done,
        };
        pane.handle(found(None));
        pane.handle(LoadEvent::Searching {
            generation: request.generation,
            folders: 1_200,
            found: 2,
        });
        let view = models.view(&pane, true);
        assert_eq!(view.deep_note, "2개 · 폴더 1,200개 확인 중…");
        assert_eq!(view.deep_empty, "");
        pane.handle(found(Some(Walked {
            folders: 1_201,
            unread_folders: 2,
            limited: true,
            ..Walked::default()
        })));
        let view = models.view(&pane, true);
        assert!(view.deep && !view.deep_going);
        assert_eq!(
            view.deep_note,
            "2개 · 200,000개까지만 보여 줍니다 · 읽지 못한 폴더 2개"
        );
        let below = Path::new("여름").join("바다").display().to_string();
        let shown: Vec<(String, String)> = (0..view.rows.row_count())
            .filter_map(|i| view.rows.row_data(i))
            .map(|row| (row.name.to_string(), row.path.to_string()))
            .collect();
        assert_eq!(
            shown,
            [
                ("b.png".to_owned(), "이 폴더".to_owned()),
                ("a.png".to_owned(), below),
            ]
        );
        // A picture of an item further below is its row's.
        let root = folder.as_local().expect("a local path").join(&deep_name);
        let stamp = ThumbStamp {
            size: 48,
            len: 1,
            mtime: None,
        };
        let picture = slint::Image::from_rgba8(SharedPixelBuffer::new(6, 3));
        models.set_thumb(None, &root, stamp, picture);
        assert_eq!(
            view.rows.row_data(1).map(|row| row.thumb.size().width),
            Some(6)
        );
        assert_eq!(
            view.rows.row_data(0).map(|row| row.thumb.size().width),
            Some(0)
        );
        // A list by folder, whose heads are no items beside it, says what was counted.
        let request = pane.tabs_mut()[0].show_deep(Asked::Flat(Flat::ByFolder));
        pane.handle(LoadEvent::Found {
            generation: request.generation,
            sort: request.sort,
            entries: Vec::new(),
            done: Some(Walked {
                limited: true,
                ..Walked::default()
            }),
        });
        assert_eq!(
            models.view(&pane, true).deep_note,
            "0개 · 폴더까지 세어 200,000개까지만 보여 줍니다"
        );
    }

    #[test]
    fn folder_labels_name_the_last_folder() {
        let root = system_root();
        let label = folder_label(&root);
        assert_ne!(label, "");
        let docs = root.join("docs").expect("a plain name");
        assert_eq!(folder_label(&docs), "docs");
        let shown = crumbs(&[root.clone(), docs]);
        assert_eq!(
            shown,
            [
                Crumb {
                    subfolders: format!("‘{label}’ 하위 폴더").into(),
                    label: label.into(),
                    index: 0,
                },
                Crumb {
                    label: "docs".into(),
                    subfolders: "‘docs’ 하위 폴더".into(),
                    index: 1,
                },
            ]
        );
        // A root is named by its path without the last separator.
        assert_eq!(folder_label(&root), if cfg!(windows) { "C:" } else { "/" });
    }

    #[test]
    fn drives_show_how_full_they_are() {
        const GB: u64 = 1 << 30;
        let root = system_root();
        let drive = Place {
            label: system_drive_label(),
            path: root.clone(),
            kind: PlaceKind::Drive,
            space: Some(DiskSpace {
                total: 512 * GB,
                free: 130 * GB,
                available: 128 * GB,
            }),
            ejects: None,
        };
        let (info, fill) = place_space(&drive);
        assert_eq!(info, "128 GB 남음 / 512 GB");
        assert!((fill - 0.75).abs() < 1e-6, "{fill}");

        let unknown = Place {
            space: None,
            ..drive.clone()
        };
        assert_eq!(place_space(&unknown), (String::new(), 0.0));
        let home = Place {
            label: "홈".to_owned(),
            path: root,
            kind: PlaceKind::Favorite(rf_platform::KnownFolder::Home),
            space: Some(DiskSpace {
                total: GB,
                free: GB,
                available: GB,
            }),
            ejects: None,
        };
        assert_eq!(place_space(&home), (String::new(), 0.0));
    }

    /// The places of `tree_rows_show_places_heads_and_chevrons`: two favorites, then two
    /// drives.
    fn places() -> Vec<Place> {
        let root = system_root();
        let place = |label: &str, kind| Place {
            label: label.to_owned(),
            path: root.clone(),
            kind,
            space: None,
            ejects: None,
        };
        let home = PlaceKind::Favorite(rf_platform::KnownFolder::Home);
        vec![
            place("홈", home),
            place("문서", home),
            place("여행", PlaceKind::Collection),
            place("계약서", PlaceKind::Collection),
            place("시스템 디스크", PlaceKind::Drive),
            place("USB", PlaceKind::Drive),
        ]
    }

    fn data(id: NodeId, label: &str, depth: usize, root: Option<usize>) -> TreeRowData {
        TreeRowData {
            id,
            label: label.to_owned(),
            depth,
            expanded: false,
            has_children_unknown: true,
            has_children: false,
            selected: false,
            hidden: false,
            root,
        }
    }

    #[test]
    fn tree_rows_show_places_heads_and_chevrons() {
        let rows = vec![
            TreeRowData {
                expanded: true,
                has_children_unknown: false,
                has_children: true,
                ..data(0, "홈", 0, Some(0))
            },
            TreeRowData {
                selected: true,
                ..data(4, "프로젝트", 1, None)
            },
            // Listed, and nothing below: no chevron, so no "open" either.
            TreeRowData {
                expanded: true,
                has_children_unknown: false,
                ..data(5, "빈 폴더", 1, None)
            },
            data(1, "문서", 0, Some(1)),
            data(6, "여행", 0, Some(2)),
            data(7, "계약서", 0, Some(3)),
            data(2, "시스템 디스크", 0, Some(4)),
            data(3, "USB", 0, Some(5)),
        ];
        let mut rows = rows;
        rows[2].hidden = true;
        let shown = tree_rows(&rows, &places());
        // A hidden folder shows at half strength, as in the list.
        let hidden: Vec<bool> = shown.iter().map(|(_, row)| row.hidden).collect();
        assert_eq!(
            hidden,
            [false, false, true, false, false, false, false, false]
        );
        let ids: Vec<NodeId> = shown.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [0, 4, 5, 1, 6, 7, 2, 3]);
        let heads: Vec<SectionHead> = shown.iter().map(|(_, row)| row.head).collect();
        assert_eq!(
            heads,
            [
                SectionHead::Favorites,
                SectionHead::None,
                SectionHead::None,
                SectionHead::None,
                SectionHead::Collections,
                SectionHead::None,
                SectionHead::Drives,
                SectionHead::None,
            ]
        );
        // Without a collection there is no head for them.
        let without: Vec<SectionHead> = [rows[0].clone(), rows[6].clone()]
            .iter()
            .flat_map(|row| tree_rows(std::slice::from_ref(row), &places()))
            .map(|(_, row)| row.head)
            .collect();
        assert_eq!(without, [SectionHead::Favorites, SectionHead::Drives]);
        let collection = &shown[4].1;
        assert!(collection.is_collection && collection.is_place && !collection.is_favorite);
        assert_eq!(collection.icon, "collection");
        assert!(!shown[3].1.is_collection && !shown[6].1.is_collection);
        let home = &shown[0].1;
        assert!(home.is_place && !home.is_drive && home.expandable && home.expanded);
        let project = &shown[1].1;
        assert_eq!((project.label.as_str(), project.depth), ("프로젝트", 1));
        assert!(project.selected && !project.is_place && project.expandable);
        let empty = &shown[2].1;
        assert!(!empty.expandable && !empty.expanded);
        assert!(shown[6].1.is_drive && shown[6].1.is_place);
    }

    #[test]
    fn tree_rows_follow_the_tree() {
        let home = VPath::local(std::env::temp_dir().join("home")).expect("a local path");
        let mut tree = Tree::new(VisibilityFilter::default());
        let place = Place {
            label: "홈".to_owned(),
            path: home,
            kind: PlaceKind::Favorite(rf_platform::KnownFolder::Home),
            space: None,
            ejects: None,
        };
        tree.set_roots([(place.label.clone(), place.path.clone())]);
        let model = TreeRows::default();
        let labels = |model: &TreeRows| -> Vec<String> {
            (0..model.row_count())
                .filter_map(|i| model.row_data(i))
                .map(|row| row.label.to_string())
                .collect()
        };
        model.sync(&tree, std::slice::from_ref(&place));
        assert_eq!(labels(&model), ["홈"]);
        let request = tree.toggle(0).expect("listed");
        tree.apply_children(
            request.generation,
            vec![
                Entry::new("a", EntryKind::Dir),
                Entry::new("b", EntryKind::Dir),
            ],
        );
        model.sync(&tree, std::slice::from_ref(&place));
        assert_eq!(labels(&model), ["홈", "a", "b"]);
        assert_eq!(model.row_data(1).map(|row| row.depth), Some(1));
        tree.toggle(0);
        model.sync(&tree, std::slice::from_ref(&place));
        assert_eq!(labels(&model), ["홈"]);
        assert_eq!(model.row_data(3), None);
    }

    #[test]
    fn the_failures_window_measures_its_first_lines() {
        let failures = |count: usize| Failures {
            title: "처리하지 못한 항목".to_owned(),
            lines: (0..count)
                .map(|i| format!("/a/{i}.txt: 권한이 없습니다"))
                .collect(),
            retry: None,
            spoken: None,
        };
        let shown = |model: &ModelRc<SharedString>| -> Vec<String> {
            model.iter().map(|line| line.to_string()).collect()
        };
        let many = failures(MEASURED_LINES + 5);
        let view = message_view(&many, 0);
        assert_eq!(shown(&view.lines), many.lines);
        assert_eq!(shown(&view.head), many.lines[..MEASURED_LINES]);
        let few = failures(2);
        assert_eq!(shown(&message_view(&few, 0).head), few.lines);
        // 다시 시도 shows only for a window that has something to try again.
        assert!(!view.retry);
        let retry = crate::dialogs::Retry {
            job: rf_jobs::JobId(1),
            spec: rf_jobs::JobSpec::Rename {
                from: system_root(),
                to: system_root(),
            },
        };
        let again = Failures {
            retry: Some(retry),
            ..few
        };
        assert!(message_view(&again, 0).retry);
    }

    /// A conflict question of a copy between two files of 3 bytes, the one that would come a
    /// minute newer.
    fn conflict_question() -> ConflictQuestion {
        let at = UNIX_EPOCH + Duration::from_hours(500_000);
        let file = |modified| {
            let mut entry = Entry::new("a.txt", EntryKind::File);
            entry.size = 3;
            entry.modified = Some(modified);
            entry
        };
        let path = |folder: &str| {
            system_root()
                .join(folder)
                .and_then(|folder| folder.join("a.txt"))
                .expect("plain names")
        };
        ConflictQuestion {
            id: 7,
            job: rf_jobs::JobId(1),
            conflict: Box::new(rf_jobs::Conflict {
                source: path("src"),
                target: path("dst"),
                incoming: file(at + Duration::from_secs(60)),
                existing: file(at),
            }),
            items_left: 0,
            work: words::JobWork::Copy,
        }
    }

    #[test]
    fn the_conflict_window_says_what_each_conditional_choice_does_to_this_file() {
        let mut question = conflict_question();
        let view = conflict_view(&question, &TimeZone::UTC);
        // Newer, and as large: 더 새 파일만 replaces it, 크기가 다를 때만 leaves it.
        assert!(view.can_overwrite && view.incoming_newer);
        assert_eq!(
            (view.newer_overwrites, view.newer_hint.as_str()),
            (true, "복사해 올 파일이 더 최근이라 이 파일은 덮어씁니다")
        );
        assert_eq!(
            (view.size_overwrites, view.size_hint.as_str()),
            (false, "크기가 같아 이 파일은 건너뜁니다")
        );
        assert_eq!(
            view.warning_rule_all,
            "남은 충돌도 같은 조건으로 덮어씁니다. 덮어쓴 파일의 내용은 되살릴 수 없습니다."
        );
        // Older, and of another size: the other way round.
        question.conflict.incoming.modified = question
            .conflict
            .existing
            .modified
            .map(|at| at - Duration::from_secs(60));
        question.conflict.incoming.size = 4;
        question.work = words::JobWork::Move;
        let view = conflict_view(&question, &TimeZone::UTC);
        assert_eq!(
            (view.newer_overwrites, view.newer_hint.as_str()),
            (
                false,
                "옮겨 올 파일이 더 최근이 아니라 이 파일은 건너뜁니다"
            )
        );
        assert_eq!(
            (view.size_overwrites, view.size_hint.as_str()),
            (true, "크기가 달라 이 파일은 덮어씁니다")
        );
        // A file and a folder: no overwrite, by a condition either, and nothing to say of one.
        question.conflict.existing.kind = EntryKind::Dir;
        let view = conflict_view(&question, &TimeZone::UTC);
        assert!(!view.can_overwrite && !view.newer_overwrites && !view.size_overwrites);
        assert_eq!(
            (view.newer_hint.as_str(), view.size_hint.as_str()),
            ("", "")
        );
    }

    #[test]
    fn the_windows_choice_numbers_are_the_choices_of_the_state() {
        // The rows of the conflict window, in their order.
        let question = conflict_question();
        let actions: Vec<rf_jobs::ConflictAction> = (0..5)
            .map(|number| {
                let answer = question.answer(conflict_choice(number), true);
                answer.expect("two files offer every choice").action
            })
            .collect();
        assert_eq!(
            actions,
            [
                rf_jobs::ConflictAction::Overwrite,
                rf_jobs::ConflictAction::Skip,
                rf_jobs::ConflictAction::Rename,
                rf_jobs::ConflictAction::OverwriteIfNewer,
                rf_jobs::ConflictAction::OverwriteIfSizeDiffers,
            ]
        );
        // A number the window does not send destroys nothing.
        assert_eq!(conflict_choice(-1), ConflictChoice::Rename);
        assert_eq!(conflict_choice(5), ConflictChoice::Rename);
        // The buttons of the error window.
        assert_eq!(
            [error_choice(0), error_choice(1), error_choice(2)],
            [ErrorChoice::Retry, ErrorChoice::Skip, ErrorChoice::Abort]
        );
        assert_eq!(error_choice(9), ErrorChoice::Skip);
    }

    #[test]
    fn the_error_window_names_the_item_and_why_it_failed() {
        let source = system_root().join("a.txt").expect("a plain name");
        let question = ErrorQuestion {
            id: 3,
            job: rf_jobs::JobId(1),
            failure: Box::new(rf_jobs::ItemFailure {
                source: Some(source.clone()),
                target: None,
                stage: rf_jobs::Stage::Write,
                kind: ErrorKind::PermissionDenied,
                message: String::new(),
                reason: None,
            }),
            items_left: 4,
            work: words::JobWork::Move,
        };
        let view = error_view(&question);
        assert_eq!(view.serial, 3);
        assert_eq!(view.title, "이동 중 오류가 났습니다");
        assert_eq!(view.item.as_str(), source.to_string());
        assert_eq!(view.reason, "권한이 없습니다");
        assert_eq!(view.items_left, "이 작업에 남은 항목 4개");
        assert_eq!(
            view.retry_note,
            "다시 시도는 한 번에 한 항목만 할 수 있습니다"
        );
        // The last item of a job has none left to tell of.
        let last = ErrorQuestion {
            items_left: 0,
            ..question
        };
        assert_eq!(error_view(&last).items_left, "");
    }

    #[test]
    fn sort_columns_round_trip() {
        for key in [
            SortKey::Name,
            SortKey::Size,
            SortKey::Modified,
            SortKey::Kind,
            SortKey::Created,
            SortKey::Extension,
            SortKey::Accessed,
            SortKey::Origin,
            SortKey::Deleted,
            SortKey::Folder,
            SortKey::Dimensions,
            SortKey::Taken,
            SortKey::Length,
            SortKey::Artist,
            SortKey::Album,
            SortKey::Pages,
            SortKey::Label,
            SortKey::Tags,
        ] {
            assert_eq!(sort_key(sort_column(key)), Some(key));
        }
        // The first demo's numbers stay.
        assert_eq!(sort_column(SortKey::Kind), 3);
        // The attributes sort nothing; the path sorts by the folder an item is in.
        assert_eq!(sort_key(6), None);
        assert_eq!(sort_key(7), Some(SortKey::Accessed));
        assert_eq!(sort_key(8), Some(SortKey::Folder));
        // The trash's: where an item was, and when it was trashed.
        assert_eq!(sort_key(9), Some(SortKey::Origin));
        assert_eq!(sort_key(10), Some(SortKey::Deleted));
        // What is in the files.
        assert_eq!(sort_key(11), Some(SortKey::Dimensions));
        assert_eq!(sort_key(16), Some(SortKey::Pages));
        // What the items wear.
        assert_eq!(sort_key(17), Some(SortKey::Label));
        assert_eq!(sort_key(18), Some(SortKey::Tags));
        assert_eq!(sort_key(19), None);
        assert_eq!(sort_key(-1), None);
    }

    #[test]
    fn set_rows_keeps_equal_rows() {
        let model = VecModel::from(vec![1, 2, 3]);
        set_rows(&model, vec![1, 5, 3]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [1, 5, 3]);
        set_rows(&model, vec![7]);
        assert_eq!(model.iter().collect::<Vec<_>>(), [7]);
    }

    /// A picker of a move of `a/docs` and `a/x.txt` into the other pane's `b`, and its tree,
    /// whose place `a` is listed: `docs`, `docs 보관`.
    fn picker_over_a() -> (Picker, Tree, Vec<Place>) {
        let temp = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("local");
        let a = temp("a");
        let pick = PickRequest {
            mode: TransferMode::Move,
            sources: vec![
                a.join("docs").expect("a name"),
                a.join("x.txt").expect("a name"),
            ],
            file_bytes: 10,
            folder_count: 1,
            other_count: 0,
            from_dir: a.clone(),
            archives: None,
        };
        let groups = crate::pick::quick_targets(&pick, &temp("b"), &[], &[], &[]);
        let place = Place {
            label: "작업".to_owned(),
            path: a,
            kind: PlaceKind::Favorite(rf_platform::KnownFolder::Documents),
            space: None,
            ejects: None,
        };
        let mut tree = Tree::new(VisibilityFilter::default());
        tree.set_roots([(place.label.clone(), place.path.clone())]);
        let listing = tree.toggle(0).expect("listed");
        tree.apply_children(
            listing.generation,
            vec![
                Entry::new("docs", EntryKind::Dir),
                Entry::new("docs 보관", EntryKind::Dir),
            ],
        );
        (Picker::new(pick, 0, groups), tree, vec![place])
    }

    #[test]
    fn the_pickers_tree_dims_what_cannot_take_the_items() {
        let (picker, tree, places) = picker_over_a();
        let shown = |rows: Vec<(NodeId, TreeRow)>| -> Vec<(String, bool, String)> {
            rows.into_iter()
                .map(|(_, row)| (row.label.to_string(), row.dimmed, row.info.to_string()))
                .collect()
        };
        let row =
            |label: &str, dimmed: bool, info: &str| (label.to_owned(), dimmed, info.to_owned());
        // The items' own folder and an item show dimmed, with why, as among the quick
        // targets; the sidebar's rows never are.
        assert_eq!(
            shown(pick_tree_rows(&picker, &tree, None, &places)),
            [
                row("작업", true, "원래 있던 폴더라 고를 수 없음"),
                row("docs", true, "옮기는 항목 안이라 고를 수 없음"),
                row("docs 보관", false, ""),
            ]
        );
        assert!(
            tree_rows(&tree.rows(), &places)
                .iter()
                .all(|(_, row)| !row.dimmed)
        );
        // So do the folders a filter finds; the others say where they are.
        let found = tree.find("docs");
        let rows = shown(pick_tree_rows(&picker, &tree, Some(&found), &places));
        assert_eq!(
            rows[0],
            row("docs", true, "옮기는 항목 안이라 고를 수 없음")
        );
        assert_eq!((rows[1].0.as_str(), rows[1].1), ("docs 보관", false));
        assert!(rows[1].2.ends_with('a'), "{rows:?}");
    }

    #[test]
    fn the_pickers_tree_rows_are_made_again_only_when_they_change() {
        let (mut picker, mut tree, places) = picker_over_a();
        let models = PickModels::default();
        let first_info = |view: &PickView| {
            view.tree
                .row_data(0)
                .map(|row| row.info.to_string())
                .unwrap_or_default()
        };
        let view = models.view(&picker, &tree, None, &places);
        assert_eq!(first_info(&view), "원래 있던 폴더라 고를 수 없음");
        // A mark on the rows shown stays while nothing they are made of changes: a keystroke in
        // a field redraws the picker without making its rows again.
        let mark = || models.tree.rows.borrow_mut()[0].1.info = "mark".into();
        mark();
        picker.edit_path("/somewhere");
        picker.set_filter("do");
        assert_eq!(
            first_info(&models.view(&picker, &tree, None, &places)),
            "mark"
        );

        // They are made again for another mode (a copy may go to the items' own folder)...
        picker.set_mode(TransferMode::Copy);
        assert_eq!(first_info(&models.view(&picker, &tree, None, &places)), "");
        // ...for what a filter found...
        mark();
        let found = tree.find("docs");
        let view = models.view(&picker, &tree, Some(&found), &places);
        assert_eq!(
            view.tree.row_data(0).map(|row| row.label.to_string()),
            Some("docs".to_owned())
        );
        mark();
        assert_eq!(
            first_info(&models.view(&picker, &tree, Some(&found), &places)),
            "mark"
        );
        assert_eq!(first_info(&models.view(&picker, &tree, None, &places)), "");
        // ...and for a change of the tree.
        mark();
        tree.toggle(0);
        let view = models.view(&picker, &tree, None, &places);
        assert_eq!((view.tree.row_count(), first_info(&view).as_str()), (1, ""));
    }

    #[test]
    fn the_pickers_footer_says_how_it_confirms() {
        let (mut picker, tree, places) = picker_over_a();
        let models = PickModels::default();
        let view = |picker: &Picker| models.view(picker, &tree, None, &places);
        // The target is being looked at; nothing to beware of in how it confirms.
        let first = view(&picker);
        assert_eq!(first.space, "남은 공간을 확인하는 중…");
        assert_eq!((first.hint.as_str(), first.problem.as_str()), ("", ""));
        assert!(first.can_confirm && !first.path_edited);
        // What the footer says while a path is composed, which Rust does not see.
        assert_eq!(first.unentered_hint, "Enter로 경로를 먼저 확인하세요");
        let b = picker.target.clone().expect("the other pane's folder");
        let look = picker.choose(b.clone());
        picker.looked(
            look,
            &b,
            crate::pick::TargetFacts {
                folder: Ok(()),
                writable: true,
                available: Some(1 << 30),
                same_volume: false,
                other_volume: false,
            },
        );
        assert_eq!(view(&picker).space, "남은 공간 1 GB");

        // An overwrite says that only the button confirms it, with its warning.
        picker.policy = rf_jobs::ConflictPolicy::Overwrite;
        let overwrite = view(&picker);
        assert_eq!(overwrite.hint, "덮어쓰기는 버튼으로만 확인합니다");
        assert!(overwrite.policy_danger && overwrite.can_confirm);
        // So do the two conditional overwrites, each with its own note, at the places of their
        // buttons (4 and 5).
        for (policy, at, note) in [
            (
                rf_jobs::ConflictPolicy::OverwriteIfNewer,
                4,
                "수정한 날짜가 더 최근일 때만 같은 이름의 파일을 바꾸고, 아니면 건너뜁니다.\n\
                 바꾼 파일의 내용은 되살릴 수 없습니다.",
            ),
            (
                rf_jobs::ConflictPolicy::OverwriteIfSizeDiffers,
                5,
                "크기가 다를 때만 같은 이름의 파일을 바꾸고, 같으면 건너뜁니다.\n\
                 바꾼 파일의 내용은 되살릴 수 없습니다.",
            ),
        ] {
            picker.policy = policy;
            let conditional = view(&picker);
            assert_eq!(conditional.policy, at);
            assert_eq!(conditional.policy_note, note);
            assert_eq!(conditional.hint, "덮어쓰기는 버튼으로만 확인합니다");
            assert!(conditional.policy_danger && conditional.can_confirm);
        }
        // The box of the links shows for a copy alone, off until it is flipped.
        picker.policy = rf_jobs::ConflictPolicy::Ask;
        let moving = view(&picker);
        assert!(!moving.can_follow_links && !moving.follow_links);
        picker.set_mode(TransferMode::Copy);
        let copying = view(&picker);
        assert!(copying.can_follow_links && !copying.follow_links);
        picker.follow_links = true;
        assert!(view(&picker).follow_links);
        picker.set_mode(TransferMode::Move);
        assert!(!view(&picker).can_follow_links);
        picker.follow_links = false;

        // A path typed and not entered: the button is off, and the footer says what to do,
        // with nothing about the target the field no longer shows.
        let somewhere = system_root()
            .join("somewhere")
            .and_then(|path| path.join("else"))
            .expect("plain names");
        picker.edit_path(&somewhere.to_string());
        let edited = view(&picker);
        assert_eq!(edited.hint, "Enter로 경로를 먼저 확인하세요");
        assert!(edited.path_edited && !edited.can_confirm && !edited.can_make_folder);
        assert_eq!((edited.space.as_str(), edited.problem.as_str()), ("", ""));
        // A field cleared gives Enter nothing to look at: the footer asks for a path or a
        // folder instead.
        picker.edit_path(" ");
        let cleared = view(&picker);
        assert_eq!(cleared.hint, "경로를 입력하거나 폴더를 고르세요");
        assert!(cleared.path_edited && !cleared.can_confirm);
        picker.edit_path(&somewhere.to_string());
        picker.type_path(somewhere);
        let looking = view(&picker);
        assert_eq!(looking.hint, "입력한 경로를 확인하는 중…");
        assert!(!looking.can_confirm);
    }

    #[test]
    fn a_drags_payload_carries_its_id_and_nothing_else() {
        let payload = drag_payload(7);
        assert_eq!(drag_id(&payload), 7);
        // A drag of rows is no drag of a tab, and the other way round.
        assert_eq!(tab_id(&payload), None);
        let tab = tab_payload(9);
        assert_eq!(tab_id(&tab), Some(9));
        assert_eq!(drag_id(&tab), 0);
        assert!(!tab.is_empty());
        // Nothing for the system's drag and drop: no text, no paths.
        assert!(!payload.has_plain_text() && !payload.has_file_paths() && !payload.is_empty());
        // A payload from elsewhere (text another drag carries) is no drag of this app's.
        assert_eq!(drag_id(&DataTransfer::from(SharedString::from("/etc"))), 0);
        assert_eq!(drag_id(&DataTransfer::default()), 0);
    }

    #[test]
    fn the_pointer_shows_what_a_drop_does() {
        use crate::state::drop_rule::Refusal;

        assert_eq!(
            drop_action(DropChoice::Do(DropEffect::Copy)),
            DragAction::Copy
        );
        assert_eq!(
            drop_action(DropChoice::Do(DropEffect::Move)),
            DragAction::Move
        );
        // The menu of 놓을 때 묻기 takes the drop as a move would, and asks.
        assert_eq!(drop_action(DropChoice::Ask), DragAction::Move);
        assert_eq!(
            drop_action(DropChoice::Do(DropEffect::Link)),
            DragAction::Link
        );
        let refused = DropChoice::Refuse(Refusal::NotAllowed);
        assert_eq!(drop_action(refused), DragAction::None, "{refused:?}");
    }

    #[test]
    fn the_keys_winit_tells_are_those_of_a_drop() {
        assert_eq!(drag_mods(ModifiersState::empty()), DragMods::default());
        assert_eq!(
            drag_mods(ModifiersState::CONTROL | ModifiersState::SHIFT),
            DragMods {
                ctrl: true,
                shift: true,
                ..DragMods::default()
            }
        );
        // ⌥⌘ on macOS, Alt+Win on Windows.
        assert_eq!(
            drag_mods(ModifiersState::ALT | ModifiersState::SUPER),
            DragMods {
                alt: true,
                logo: true,
                ..DragMods::default()
            }
        );
    }

    #[test]
    fn a_pointer_past_an_edge_of_the_window_is_outside_it() {
        let size = PhysicalSize::new(900, 560);
        let outside = |x, y| outside_window(PhysicalPosition::new(x, y), size);
        assert!(!outside(0.0, 0.0));
        assert!(!outside(899.5, 559.5));
        assert!(!outside(450.0, 280.0));
        // A drag holds the pointer, so the window hears of it beyond its edges.
        for (x, y) in [
            (-1.0, 10.0),
            (10.0, -0.5),
            (900.0, 10.0),
            (10.0, 560.0),
            (-50.0, 900.0),
        ] {
            assert!(outside(x, y), "({x}, {y})");
        }
    }

    #[test]
    fn a_place_of_a_drag_is_named_the_same_both_ways() {
        let spots = [
            DropSpot::Pane {
                side: LEFT,
                row: Some(3),
            },
            DropSpot::Pane {
                side: RIGHT,
                row: None,
            },
            DropSpot::Tab {
                side: RIGHT,
                index: 2,
            },
            DropSpot::Tree { tree: LEFT, row: 5 },
            DropSpot::Tree {
                tree: RIGHT,
                row: 0,
            },
        ];
        for spot in spots {
            let at = drop_at(Some(spot));
            assert!(at.found, "{spot:?}");
            assert_eq!(spot_of(at.place, at.side, at.index), Some(spot));
        }
        assert!(!drop_at(None).found);
        // Below the rows is a place of the list; a tab or a row of the tree is not.
        assert_eq!(
            spot_of(DropPlace::List, 0, -1),
            Some(DropSpot::Pane {
                side: LEFT,
                row: None
            })
        );
        assert_eq!(spot_of(DropPlace::Tab, 1, -1), None);
        assert_eq!(spot_of(DropPlace::Tree, 0, -1), None);
    }

    #[test]
    fn the_drag_defaults_have_the_numbers_of_their_menu_items() {
        for default in [
            DragDefault::Move,
            DragDefault::Copy,
            DragDefault::System,
            DragDefault::Ask,
        ] {
            assert_eq!(drag_default_of(drag_default_number(default)), Some(default));
        }
        assert_eq!(drag_default_number(DragDefault::Move), 0);
        assert_eq!(drag_default_number(DragDefault::Ask), 3);
        assert_eq!(drag_default_of(-1), None);
        assert_eq!(drag_default_of(4), None);
    }

    #[test]
    fn the_places_of_an_outside_folder_have_the_numbers_of_their_menu_items() {
        for open_in in [OpenIn::Tab, OpenIn::Window, OpenIn::Pane] {
            assert_eq!(open_in_of(open_in_number(open_in)), Some(open_in));
        }
        // The order of 보기 ▸ 설정 ▸ 밖에서 연 폴더: 새 탭, 새 창, 활성 패널.
        assert_eq!(open_in_number(OpenIn::Tab), 0);
        assert_eq!(open_in_number(OpenIn::Pane), 2);
        assert_eq!(open_in_of(-1), None);
        assert_eq!(open_in_of(3), None);
    }

    #[test]
    fn the_completion_list_is_pending_while_a_request_for_its_text_is_out() {
        use crate::loader::{FolderName, LoadEvent};
        use crate::state::{AppState, Effect, LEFT};

        let at = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
        let (mut state, _) = AppState::new(at("a"), at("b"), None);
        let models = PaneModels::default();
        let typed = format!("{}{}d", at("a"), std::path::MAIN_SEPARATOR);
        let request = |effects: &[Effect]| {
            effects
                .iter()
                .find_map(|effect| match effect {
                    Effect::ListNames(request) => Some(request.generation),
                    _ => None,
                })
                .expect("a listing of names")
        };
        // Whether the list shows, and whether a Tab waits.
        let shown = |state: &AppState| {
            let mut view = models.view(&state.panes()[LEFT], true);
            models.show_address(&mut view, state.completion(LEFT), None);
            (view.completion.open, view.completion.pending)
        };
        let first = request(&state.path_edited(LEFT, &typed));
        assert_eq!(shown(&state), (false, true));
        state.loaded(LoadEvent::Names {
            generation: first,
            names: vec![FolderName::folder("docs")],
            more: 3,
            links_left: false,
        });
        assert_eq!(shown(&state), (true, false));
        // A longer text: the rows that still fit show while the request for it is out.
        let _ = request(&state.path_edited(LEFT, &format!("{typed}o")));
        assert_eq!(shown(&state), (true, true));
        // None fits: the list hides, and a Tab still waits.
        let _ = request(&state.path_edited(LEFT, &format!("{typed}z")));
        assert_eq!(shown(&state), (false, true));
    }

    #[test]
    fn the_visit_history_s_menu_lists_each_way_and_both_around_the_current_folder() {
        use crate::history::Way;
        use crate::state::AppState;

        let at = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
        let (mut state, _) = AppState::new(at("a"), at("b"), None);
        // a → c → d → e, then two places back to c: a is behind, d and e ahead.
        for folder in ["c", "d", "e"] {
            state.go_to(at(folder));
        }
        state.history_chosen(Way::Back, 1, &at("c").into());
        let parent = at("a").parent().expect("a folder it is in");
        let place = short_path(&parent.to_string(), VISIT_PLACE_CHARS);
        let title = |name: &str| format!("{name} — {place}");
        let lines = |state: &AppState, way| -> Vec<(String, i32, i32)> {
            visit_rows(state, way)
                .into_iter()
                .map(|(line, place)| {
                    // Each line goes with the place it names.
                    assert_eq!(line.title.as_str(), visit_title(&place, state.stickers()));
                    (line.title.to_string(), line.way, line.index)
                })
                .collect()
        };
        assert_eq!(lines(&state, Some(Way::Back)), [(title("a"), 0, 0)]);
        assert_eq!(
            lines(&state, Some(Way::Forward)),
            [(title("d"), 1, 0), (title("e"), 1, 1)]
        );
        // From the key: ahead (the farthest first), the current folder, behind (the nearest
        // first).
        assert_eq!(
            lines(&state, None),
            [
                (title("e"), 1, 1),
                (title("d"), 1, 0),
                (title("c"), -1, 0),
                (title("a"), 0, 0),
            ]
        );
        assert_eq!(way_of(0), Some(Way::Back));
        assert_eq!(way_of(1), Some(Way::Forward));
        assert_eq!(way_of(-1), None);
        // A root is in no folder: its name alone.
        assert_eq!(words::history_entry("C:", None), "C:");
    }

    #[test]
    fn a_name_in_the_visits_menu_keeps_its_ampersand() {
        use crate::history::Way;
        use crate::state::AppState;

        // The menu the app draws shows a title as it is, on every system: `R&D` stays `R&D`.
        let at = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
        let (mut state, _) = AppState::new(at("R&D"), at("b"), None);
        state.go_to(at("c"));
        let [(line, path)] = visit_rows(&state, Some(Way::Back))
            .try_into()
            .expect("one line");
        assert_eq!(path, at("R&D"));
        let place = short_path(
            &at("R&D").parent().expect("a folder").to_string(),
            VISIT_PLACE_CHARS,
        );
        assert_eq!(
            line.title.as_str(),
            words::history_entry("R&D", Some(&place))
        );
        assert!(line.title.starts_with("R&D — "), "{}", line.title);
    }

    #[test]
    fn the_key_s_history_menu_lists_no_more_lines_than_a_menu_of_one_way() {
        use crate::history::{HISTORY_KEY_MENU, HISTORY_MENU, Way};
        use crate::state::AppState;

        let at = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
        let (mut state, _) = AppState::new(at("start"), at("b"), None);
        // 30 folders on, then 12 back: 12 ahead and 18 behind, at f17.
        for i in 0..30 {
            state.go_to(at(&format!("f{i:02}")));
        }
        let back = state.history_entries(Way::Back);
        state.history_chosen(Way::Back, 11, &back[11]);
        let rows = visit_rows(&state, None);
        assert_eq!(rows.len(), 2 * HISTORY_KEY_MENU + 1);
        assert!(rows.len() <= HISTORY_MENU);
        let ways: Vec<(i32, i32)> = rows
            .iter()
            .map(|(line, _)| (line.way, line.index))
            .collect();
        let mut wanted: Vec<(i32, i32)> = (0..7).rev().map(|index| (1, index)).collect();
        wanted.push((-1, 0));
        wanted.extend((0..7).map(|index| (0, index)));
        assert_eq!(ways, wanted);
        // The nearest ones: f17 is the current folder, f18 ahead and f16 behind next to it,
        // f24 and f10 at the ends.
        assert_eq!(rows[7].1, at("f17"));
        assert_eq!(rows[6].1, at("f18"));
        assert_eq!(rows[8].1, at("f16"));
        assert_eq!(rows[0].1, at("f24"));
        assert_eq!(rows[14].1, at("f10"));
        // One way lists its fifteen at most.
        assert_eq!(visit_rows(&state, Some(Way::Back)).len(), HISTORY_MENU);
        assert_eq!(visit_rows(&state, Some(Way::Forward)).len(), 12);
    }

    #[test]
    fn a_list_of_subfolders_says_when_links_it_did_not_follow_may_lead_to_more() {
        use crate::loader::FolderName;
        let model = Rc::new(VecModel::default());
        let listed = |names: &[&str], more: usize, links_left: bool| Names::Listed {
            names: names.iter().map(|name| FolderName::folder(*name)).collect(),
            more,
            links_left,
        };
        let note = |names: &Names, notes: bool| {
            folder_menu(&model, Some((names, None)), notes)
                .note
                .to_string()
        };
        let unexamined = "바로 가기 일부는 확인하지 않았습니다";
        // Only links left unexamined cut the list short.
        assert_eq!(note(&listed(&["docs"], 0, true), true), unexamined);
        // Not even one folder: there may be some among those links.
        assert_eq!(note(&listed(&[], 0, true), true), unexamined);
        assert_eq!(note(&listed(&[], 0, false), true), "하위 폴더가 없습니다");
        // Folders left out say how many; the whole list says nothing.
        assert_eq!(note(&listed(&["docs"], 4, true), true), "외 4개");
        assert_eq!(note(&listed(&["docs"], 0, false), true), "");
        // The completion list has no such note.
        assert_eq!(note(&listed(&["docs"], 0, true), false), "");
    }

    /// The preview of a file called `name` with `bytes`, as the worker makes it.
    fn read(name: &str, bytes: &[u8]) -> PreviewContent {
        use crate::preview::{TextRead, read_text};
        match read_text(name, bytes, true) {
            TextRead::Text(text) => PreviewContent::Text(text),
            _ => PreviewContent::Bytes {
                bytes: bytes.into(),
                truncated: false,
            },
        }
    }

    #[test]
    fn another_file_leaves_nothing_behind() {
        i_slint_backend_testing::init_no_event_loop();
        let window = new_main_window().expect("the window");
        let models = PreviewModels::of(&window);
        let item = entry("a", EntryKind::File, 1);
        let view = |generation: u64, content: Option<&PreviewContent>| {
            let shown = PreviewShown {
                entry: &item,
                content,
                generation,
                frame: 0,
            };
            let view = models.view(Some(shown), true, &TimeZone::UTC);
            let rows = [&view.lines, &view.bytes_by_eight, &view.bytes_by_four];
            let rows = rows.map(Model::row_count);
            (view.kind, rows, view.columns.row_count(), view.bytes, view)
        };
        let code = read("a.rs", b"fn main() {}\n\n// end\n");
        let table = read("a.csv", "이름,값\n가,1\n나,2\n다,3\n".as_bytes());
        let bytes = read("a.bin", &[0; 40]);
        let first = view(1, Some(&code));
        assert_eq!(
            (first.0, first.1, first.2, first.3),
            (PreviewKind::Text, [3, 0, 0], 0, false)
        );
        let second = view(2, Some(&table));
        assert_eq!((second.1, second.2, second.3), ([4, 0, 0], 2, false));
        // Each item has the list that the one before did not have.
        assert_ne!(first.4.item % 2, second.4.item % 2);
        assert_eq!(view(2, Some(&table)).4.item, second.4.item);
        let third = view(3, Some(&bytes));
        assert_eq!((third.1, third.2, third.3), ([3, 5, 10], 0, true));
        // While the next one is read nothing of the last is there.
        let next = view(4, None);
        assert_eq!(
            (next.0, next.1, next.2, next.3),
            (PreviewKind::Loading, [0, 0, 0], 0, false)
        );
        view(5, Some(&bytes));
        let nothing = models.view(None, true, &TimeZone::UTC);
        assert_eq!(nothing.kind, PreviewKind::None);
        assert_eq!(nothing.bytes_by_four.row_count(), 0);
    }

    #[test]
    fn another_theme_colors_the_preview_anew() {
        i_slint_backend_testing::init_no_event_loop();
        let window = new_main_window().expect("the window");
        let models = PreviewModels::of(&window);
        let item = entry("a.rs", EntryKind::File, 1);
        let code = read("a.rs", b"fn main() {}\n");
        let shown = PreviewShown {
            entry: &item,
            content: Some(&code),
            generation: 1,
            frame: 0,
        };
        let view = models.view(Some(shown), true, &TimeZone::UTC);
        let light = view.lines.row_data(0).expect("a row").marked;
        show_theme(&window, &theme::Builtin::Dark.tokens());
        let dark = view.lines.row_data(0).expect("a row").marked;
        assert_ne!(light, dark);
    }
}
