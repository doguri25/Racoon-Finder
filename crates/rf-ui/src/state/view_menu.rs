//! The 보기 menu of the toolbar (THEME-07: drawn by the app, [`super::menu`]): how the active
//! pane shows its folder (its view mode, order and columns, which its column heads change too),
//! the theme with the density and the size of the text (테마 ▸) and the language of the windows
//! (I18N-01, at once), the hidden items and the extensions of the names, the toolbar itself
//! (LAY-10), the folder tree with the collections in it (폴더 트리 ▸, LAY-03; 모음 ▸, FIND-07) and the
//! preview panel, where the job panel shows (작업 패널 ▸, LAY-09), the layout and the commands
//! between the panes (배치 ▸), the tabs, 경로 복사 of the active pane's items, its folder in the
//! system's own file manager (탐색기로 열기, WINX-08), and 설정 (what a drop does, the thumbnails, the checkboxes,
//! the long press, the undo of a dragged move, whether a copy or a move asks about each item
//! that fails, what they check and which run at the same time, where the destination picker starts,
//! where a folder from outside opens, how archives open and what shows of them, the settings of AI, on
//! Windows the File Explorer replacement, the start at sign-in and the menu of a right click, the
//! check for a newer version, and the way out of the app where the system offers one).
//!
//! [`view_menu`] makes its items from what the window shows ([`ViewMenuFacts`]), in the
//! window's words (`word`, a key of `ui/tr.slint`) and with the keys the window shows (`key`, a
//! property of the `Shortcuts` global). Each item's [`MenuId`](super::menu::MenuId) says what
//! it does, which the glue (`controller::menus`) carries out with the window's own callbacks:
//!
//! - `collection:NAME`: the active pane shows the collection of that name;
//! - `command:NAME`, `view:NAME` and `tab:NAME`: the window's `command`, `view-command` and
//!   `tab-command` for the active pane;
//! - `theme:N`, `density:N`, `scale:N`, `language:N`, `drop:N` and `press:N`: the choice of a
//!   theme, a density, a size of text, a language, what a drop does, how long a press is held;
//! - `verify:NAME`, `verify-with:NAME` and `order:NAME`: which transfers are read back, what they are
//!   compared by, and which jobs run at the same time, by the names of the settings file;
//! - `winx:toggle`, `winx:win-e`, `escape:N` and `win-e-opens:N`: the File Explorer
//!   replacement, Win+E with it, its escape key and what Win+E opens (Windows);
//! - `system-explorer`: the system's own file manager is the default again (Windows, macOS);
//! - `resident`: the app starts at sign-in and stays in the tray or the menu bar, or no more
//!   (Windows, macOS);
//! - `viewer`: the app is the file viewer of the system, or no more (macOS);
//! - `update:auto` and `update:now`: whether the app looks for a newer version by itself, and a
//!   look now;
//! - `sort:N`, `then:N` (−1 for none), `ascending`, `descending`, `then-ascending` and
//!   `then-descending` (each only when the direction is not that already), `column:N`,
//!   `move-column:FROM:SLOT`, `sums:NAME`: the active pane's order, its columns and the sizes of
//!   its folders;
//! - `even-split` and `divider:STEP`: the divider between the panes;
//! - and `;done` after any of them: the keys go to the panes once the menu has closed (an item
//!   of a sub-menu), with the window's `app-menu-keys-later("back")`.

use rf_archive::NameEncoding;
use rf_jobs::Scheduling;

use super::Column;
use super::archive::encoding_menu;
use super::list_menus::is_gathered_place;
use super::menu::MenuItem;
use super::pane_menus::{FILE_COLUMNS, HeadMenuFacts, SumFacts, SumList, column_items};
use crate::settings::{
    ArchiveSettings, DateStyle, FormatSettings, PhotoSettings, SizeStyle, TransferSettings,
    Verified, VerifyWith,
};

/// What the 보기 menu's items show and offer: the active pane's view and the window's
/// switches, as the window has them as the menu opens.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the window's switches, each on or off, as the menu shows them"
)]
#[derive(Clone, Debug, PartialEq)]
pub struct ViewMenuFacts {
    /// What the active pane shows (NAV-16): 0 a folder, 1 the trash, 2 내 PC, 3 a collection, 4 what has a
    /// label, 5 what has a tag.
    pub place: i32,
    /// Its view mode (0 자세히 … 7 타일).
    pub mode: i32,
    /// Its folder has a view of its own.
    pub own_view: bool,
    /// It lists what is below its folder, however deep (FIND), with a view that goes with the
    /// list; as the flat view (`deep_flat`), with the folders too (`deep_folders`) or by
    /// folder (`deep_by_folder`).
    pub deep: bool,
    pub deep_flat: bool,
    pub deep_folders: bool,
    pub deep_by_folder: bool,
    /// The encoding of the names in the archive it shows; `None` in a folder.
    pub encoding: Option<NameEncoding>,
    /// The names of the collections.
    pub collections: Vec<String>,
    pub sort_key: i32,
    pub sort_ascending: bool,
    /// The second key of the order, −1 for none.
    pub then_key: i32,
    pub then_ascending: bool,
    pub folders_first: bool,
    /// Which columns show, by number.
    pub shows: Vec<bool>,
    /// The titles of the columns after the name, in their order.
    pub columns: Vec<String>,
    /// The sizes of its folders: `None` in a window without the app's controller, in the tests.
    pub sums: Option<SumFacts>,
    /// How many tabs the active pane has, which one shows, and what can be done to it.
    pub tabs: usize,
    pub active_tab: usize,
    pub tab_pinned: bool,
    pub can_reopen: bool,
    pub can_close_others: bool,
    pub can_close_right: bool,
    /// The theme (`MainWindow.theme-choice`), how its light moves (0 흐르게, 1 잔잔하게, 2 멈춤), the
    /// density (0 촘촘하게, 1 보통,
    /// 2 넉넉하게), the size of text in percent and the language (0 시스템 설정 따르기, 1 한국어,
    /// 2 English) chosen.
    pub theme_choice: i32,
    /// The theme of the user's own file, and the system's accent color.
    pub own_theme: OwnThemeFacts,
    pub light_motion: i32,
    pub density: i32,
    pub font_scale: i32,
    pub language_choice: i32,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub show_toolbar: bool,
    pub show_tree: bool,
    pub tree_per_pane: bool,
    pub show_preview: bool,
    pub jobs_window: bool,
    pub dual_pane: bool,
    pub stacked: bool,
    pub sync_navigation: bool,
    /// What a drop does without a modifier key (0 이동, 1 복사, 2 OS 방식, 3 매번 묻기).
    pub drag_default: i32,
    pub show_thumbnails: bool,
    pub system_icons: bool,
    pub checkbox_select: bool,
    pub mark_split_names: bool,
    pub long_press: bool,
    pub long_press_ms: i32,
    pub move_undo_toast: bool,
    pub ask_on_error: bool,
    pub pick_from_last: bool,
    /// Where a folder another program asks the app to open goes (0 새 탭, 1 새 창, 2 활성 패널).
    pub open_in: i32,
    pub archives: ArchiveSettings,
    pub photos: PhotoSettings,
    pub transfers: TransferSettings,
    pub format: FormatSettings,
    /// The group 탐색기 대체 (실험적) of 설정 (WINX-01): `None` where the system does not offer it
    /// (all but Windows).
    pub winx: Option<WinxFacts>,
    /// The system has a file manager of its own: 탐색기로 열기 of the active pane's folder.
    pub system_files: bool,
    /// 로그인할 때 시작하고 트레이에 남기 of 설정 (WINX-04, MACX-06): `None` where the system does not
    /// offer it (Linux).
    pub resident: Option<ResidentFacts>,
    /// 다른 앱의 'Finder에서 보기'를 여기서 열기 of 설정 (MACX-01): `None` where the system has no
    /// file viewer to choose (all but macOS).
    pub viewer: Option<ViewerFacts>,
    /// The group 업데이트 of 설정: `None` where the app has no check for updates (a window
    /// without the app's controller, in the tests).
    pub update: Option<UpdateFacts>,
    pub system_menu_offered: bool,
    pub system_menu_first: bool,
    /// What the bottom of 설정 offers for removing the app: 0 nothing, 1 the app's own removal
    /// (macOS, titled `remove_app_title`), 2 the system's uninstaller (Windows).
    pub removal_offer: i32,
    pub remove_app_title: String,
    /// The form of 경로 복사 its key copies (`PathForm::number`), −1 for none.
    pub copy_path_form: i32,
}

impl Default for ViewMenuFacts {
    /// A folder in 자세히 by name, with the window's switches as a new window has them.
    fn default() -> ViewMenuFacts {
        ViewMenuFacts {
            place: 0,
            mode: 0,
            own_view: false,
            deep: false,
            deep_flat: false,
            deep_folders: false,
            deep_by_folder: false,
            encoding: None,
            collections: Vec::new(),
            sort_key: 0,
            sort_ascending: true,
            then_key: -1,
            then_ascending: true,
            folders_first: true,
            shows: vec![true; Column::COUNT],
            columns: Vec::new(),
            sums: None,
            tabs: 1,
            active_tab: 0,
            tab_pinned: false,
            can_reopen: false,
            can_close_others: false,
            can_close_right: false,
            theme_choice: 0,
            own_theme: OwnThemeFacts::default(),
            light_motion: 0,
            density: 1,
            font_scale: 100,
            language_choice: 0,
            show_hidden: false,
            show_extensions: true,
            show_toolbar: true,
            show_tree: true,
            tree_per_pane: false,
            show_preview: false,
            jobs_window: false,
            dual_pane: true,
            stacked: false,
            sync_navigation: false,
            drag_default: 2,
            show_thumbnails: true,
            system_icons: true,
            checkbox_select: false,
            mark_split_names: true,
            long_press: true,
            long_press_ms: 500,
            move_undo_toast: true,
            ask_on_error: false,
            pick_from_last: false,
            open_in: 0,
            archives: ArchiveSettings::default(),
            photos: PhotoSettings::default(),
            transfers: TransferSettings::default(),
            format: FormatSettings::default(),
            winx: None,
            system_files: false,
            resident: None,
            viewer: None,
            update: None,
            system_menu_offered: false,
            system_menu_first: false,
            removal_offer: 0,
            remove_app_title: String::new(),
            copy_path_form: -1,
        }
    }
}

/// What 로그인할 때 시작하고 트레이에 남기 of 설정 shows (WINX-04).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResidentFacts {
    /// A portable copy, which never changes the system: it cannot be turned on.
    pub blocked: bool,
    /// A change is under way: the item waits for it.
    pub busy: bool,
    /// The app starts at sign-in and stays in the tray.
    pub on: bool,
}

/// What 다른 앱의 'Finder에서 보기'를 여기서 열기 of 설정 shows (MACX-01).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewerFacts {
    /// The app is not where the system would find it again: it cannot be turned on.
    pub blocked: bool,
    /// A change is under way: the item waits for it.
    pub busy: bool,
    /// The app is the file viewer.
    pub on: bool,
}

/// What 테마 ▸ 내 테마 offers (THEME-05), and 시스템 강조색 쓰기 (THEME-06).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "what is on and what is there, one fact each"
)]
pub struct OwnThemeFacts {
    /// There is one to choose.
    pub is_there: bool,
    /// One file that can be a theme is chosen in the active pane.
    pub can_use: bool,
    /// The active pane shows a folder that a file can be written to.
    pub can_save: bool,
    /// 밝게 and 어둡게 take the system's accent color, and the theme that shows is one of these.
    pub follows_accent: bool,
    pub takes_accent: bool,
}

/// What the group 탐색기 대체 (실험적) of 설정 shows (WINX-01, WINX-07, WINX-08).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WinxFacts {
    /// Why it cannot be turned on: 0 it can, 1 a portable copy, 2 no launcher beside the app.
    pub blocked: i32,
    /// A change of the registration is under way: the items wait for it.
    pub busy: bool,
    /// The app stands in for File Explorer.
    pub on: bool,
    /// Win+E opens the app too.
    pub win_e: bool,
    /// The escape key: 0 Shift, 1 Ctrl, 2 Alt, 3 none.
    pub escape: i32,
    /// What Win+E opens: 0 the home folder, 1 내 PC, 2 the last folder.
    pub win_e_opens: i32,
}

/// What the group 업데이트 of 설정 shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateFacts {
    /// The app looks for a newer version by itself, once a day (자동으로 확인).
    pub auto: bool,
    /// A check or a download is under way: 지금 확인 waits for it.
    pub busy: bool,
}

/// The keys of `ui/tr.slint` of the forms of 경로 복사, in the order of their numbers
/// (`PathForm::number`): item `i` runs the command `copy-path-i`.
pub const PATH_FORMS: [&str; 6] = [
    "path-form-full",
    "path-form-name",
    "path-form-quoted",
    "path-form-unc",
    "path-form-slashes",
    "path-form-url",
];

/// The 보기 menu's items for `facts`, in the words of `word` (a key of `ui/tr.slint`) and with
/// the keys of `key` (a property of the `Shortcuts` global; empty for a command without one).
pub fn view_menu(
    facts: &ViewMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    let m = Maker {
        f: facts,
        word,
        key,
    };
    let f = facts;
    vec![
        // 내 PC shows its drives as tiles, in their order, and nothing else (NAV-16).
        MenuItem::submenu(word("view-mode"), m.view_mode()).enabled_if(f.place != 2),
        MenuItem::submenu(word("view-sort"), m.sort()).enabled_if(f.place != 2),
        // An order by size counts the folders in the other views too, which can be stopped here.
        MenuItem::submenu(word("view-columns"), m.columns())
            .enabled_if(f.mode == 0 || f.sums.is_some_and(|sums| sums.list == SumList::Counting)),
        MenuItem::separator(),
        MenuItem::submenu(word("view-theme"), m.theme()),
        MenuItem::separator(),
        MenuItem::item("command:toggle-hidden", word("view-show-hidden"))
            .with_shortcut(key("toggle-hidden"))
            .checked_if(f.show_hidden),
        MenuItem::item("command:toggle-extensions", word("view-show-extensions"))
            .checked_if(f.show_extensions),
        MenuItem::item("command:toggle-toolbar", word("view-toolbar")).checked_if(f.show_toolbar),
        MenuItem::submenu(word("tree-title"), m.tree()),
        MenuItem::item("command:toggle-preview", word("view-preview"))
            .with_shortcut(key("toggle-preview"))
            .checked_if(f.show_preview),
        MenuItem::submenu(
            word("view-job-panel"),
            vec![
                m.done("command:toggle-jobs-window", "view-jobs-window")
                    .checked_if(f.jobs_window),
            ],
        ),
        MenuItem::separator(),
        MenuItem::submenu(word("view-layout"), m.layout()),
        MenuItem::separator(),
        MenuItem::submenu(word("view-tab"), m.tab()),
        MenuItem::submenu(word("command-copy-path"), m.copy_path()),
        MenuItem::submenu(word("view-settings"), m.settings()),
    ]
}

/// What makes the items of the 보기 menu: the facts, the words and the keys.
struct Maker<'a> {
    f: &'a ViewMenuFacts,
    word: &'a dyn Fn(&str) -> String,
    key: &'a dyn Fn(&str) -> String,
}

impl Maker<'_> {
    /// Whether the list has the dates of a folder's items, and what is in their files.
    fn lists_files(&self) -> bool {
        self.f.place == 0 || is_gathered_place(self.f.place)
    }

    /// The collections, and a new one, which the pane shows then.
    fn collections(&self) -> Vec<MenuItem> {
        let names = self.f.collections.iter();
        let mut items: Vec<MenuItem> = names
            .map(|name| MenuItem::item(format!("collection:{name};done"), name.as_str()))
            .collect();
        if !items.is_empty() {
            items.push(MenuItem::separator());
        }
        let new = (self.word)("command-new-collection");
        items.push(MenuItem::item("command:new-collection", new));
        items
    }

    /// An item of a sub-menu: the keys go to the panes once the menu has closed.
    fn done(&self, id: &str, title: &str) -> MenuItem {
        MenuItem::item(format!("{id};done"), (self.word)(title))
    }

    /// Items `action:N` titled by their keys, the one numbered `chosen` checked.
    fn choices(&self, items: &[(&str, &str, i32)], chosen: i32) -> Vec<MenuItem> {
        items
            .iter()
            .map(|&(action, title, n)| {
                self.done(&format!("{action}:{n}"), title)
                    .checked_if(chosen == n)
            })
            .collect()
    }

    /// 보기 방식: the thumbnails at a size of their own (NAV-06), the icons, 목록, 자세히 and
    /// 타일, each checked when it is the view's; then everything below the folder in one list
    /// (하위 파일 모아 보기, FIND-06), and whether its folders show there too.
    fn view_mode(&self) -> Vec<MenuItem> {
        let f = self.f;
        let modes: [(&str, i32, &str); 8] = [
            ("view-thumbnails", 6, ""),
            ("view-extra-large-icons", 5, ""),
            ("view-large-icons", 4, "view-large-icons"),
            ("view-medium-icons", 3, "view-medium-icons"),
            ("view-small-icons", 2, "view-small-icons"),
            ("view-list", 1, "view-list"),
            ("view-details", 0, "view-details"),
            ("view-tiles", 7, ""),
        ];
        let mut view_mode: Vec<MenuItem> = modes
            .iter()
            .map(|&(name, mode, shortcut)| {
                self.done(&format!("command:{name}"), name)
                    .with_shortcut(key_of(self.key, shortcut))
                    .checked_if(f.mode == mode)
            })
            .collect();
        view_mode.extend([
            MenuItem::separator(),
            self.done("command:flat-view", "view-flat")
                .with_shortcut((self.key)("flat-view"))
                .checked_if(f.deep_flat)
                .enabled_if(f.place == 0),
            self.done("view:deep-folders", "view-flat-folders")
                .checked_if(f.deep_folders)
                .enabled_if(f.deep_flat && !f.deep_by_folder),
            self.done("view:deep-by-folder", "view-flat-by-folder")
                .checked_if(f.deep_by_folder)
                .enabled_if(f.deep_flat),
            MenuItem::separator(),
            // The keys to the thumbnails' size slider, once the menus have closed.
            MenuItem::item("view:focus-size", (self.word)("view-thumb-size"))
                .enabled_if(f.mode == 6),
            self.done("view:apply-below", "view-apply-to-subfolders")
                .enabled_if(!f.deep && !is_gathered_place(f.place)),
            self.done("view:reset-view", "view-reset-to-default")
                .enabled_if(f.own_view),
        ]);
        if let Some(encoding) = f.encoding {
            let id = |command: &str| format!("command:{command};done");
            view_mode.extend([
                MenuItem::separator(),
                encoding_menu(encoding, self.word, &id),
            ]);
        }
        view_mode
    }

    /// The keys of the order, as a click on a head (the dates of a folder's items and a collection's,
    /// the trash's original place and time of deletion, where an item is in a list of many folders, and the
    /// label and the tags). What is in the files of a folder is in a sub-menu ([`Self::sort_by_facts`]).
    fn sort_columns(&self) -> Vec<(&'static str, i32)> {
        let (folder, trash) = (self.lists_files(), self.f.place == 1);
        let gathers = self.f.deep || is_gathered_place(self.f.place);
        [
            Some(("column-name", 0)),
            Some(("column-size", 1)),
            folder.then_some(("column-modified", 2)),
            folder.then_some(("column-created", 4)),
            folder.then_some(("column-accessed", 7)),
            Some(("column-kind", 3)),
            Some(("column-extension", 5)),
            gathers.then_some(("column-path", 8)),
            folder.then_some(("column-label", 17)),
            folder.then_some(("column-tags", 18)),
            trash.then_some(("column-original", 9)),
            trash.then_some(("column-deleted", 10)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// 파일 정보 ▸ of an order, in a folder or a collection: its items are what `item` makes of a column.
    fn sort_by_facts(&self, item: impl Fn(&'static str, i32) -> MenuItem) -> Option<MenuItem> {
        let items = FILE_COLUMNS.map(|(title, n)| item(title, n.into()));
        self.lists_files()
            .then(|| MenuItem::submenu((self.word)("view-file-facts"), items.into()))
    }

    /// 정렬: the key and its direction, the second key (2차 정렬 ▸) and the folders first.
    fn sort(&self) -> Vec<MenuItem> {
        let f = self.f;
        let sort_columns = self.sort_columns();
        let mut then_sort = vec![
            self.done("then:-1", "view-then-none")
                .checked_if(f.then_key < 0),
        ];
        let then_by = |title, n| {
            self.done(&format!("then:{n}"), title)
                .checked_if(f.then_key == n)
                .enabled_if(f.sort_key != n)
        };
        then_sort.extend(sort_columns.iter().map(|&(title, n)| then_by(title, n)));
        then_sort.extend(self.sort_by_facts(then_by));
        then_sort.extend([
            MenuItem::separator(),
            self.done("then-ascending", "view-ascending")
                .checked_if(f.then_key >= 0 && f.then_ascending)
                .enabled_if(f.then_key >= 0),
            self.done("then-descending", "view-descending")
                .checked_if(f.then_key >= 0 && !f.then_ascending)
                .enabled_if(f.then_key >= 0),
        ]);
        let by = |title, n| {
            self.done(&format!("sort:{n}"), title)
                .checked_if(f.sort_key == n)
        };
        let mut sort: Vec<MenuItem> = sort_columns
            .iter()
            .map(|&(title, n)| by(title, n))
            .collect();
        sort.extend(self.sort_by_facts(by));
        sort.extend([
            MenuItem::separator(),
            self.done("ascending", "view-ascending")
                .checked_if(f.sort_ascending),
            self.done("descending", "view-descending")
                .checked_if(!f.sort_ascending),
            MenuItem::separator(),
            MenuItem::submenu((self.word)("view-then-sort"), then_sort),
            self.done("view:folders-first", "view-folders-first")
                .checked_if(f.folders_first),
        ]);
        sort
    }

    /// The columns of 자세히 after the name, and their order: the items of the menu of its heads
    /// ([`column_items`]), whose keys go to the panes once the menu has closed.
    fn columns(&self) -> Vec<MenuItem> {
        let f = self.f;
        let facts = HeadMenuFacts {
            place: f.place,
            shows: f.shows.clone(),
            columns: f.columns.clone(),
            sums: f.sums,
        };
        column_items(&facts, self.word, self.key, &|id| format!("{id};done"))
    }

    /// The theme, the density and the size of text (THEME-07), and the language (I18N-01).
    fn theme(&self) -> Vec<MenuItem> {
        let f = self.f;
        let mut theme = vec![
            MenuItem::submenu((self.word)("view-theme-glow"), self.glow()),
            MenuItem::submenu((self.word)("view-theme-own"), self.own_theme()),
            MenuItem::separator(),
        ];
        theme.extend(self.choices(
            &[
                ("theme", "view-theme-light", 1),
                ("theme", "view-theme-dark", 2),
                ("theme", "view-theme-high-contrast", 3),
                ("theme", "view-theme-system", 0),
            ],
            f.theme_choice,
        ));
        theme.push(
            self.done("accent", "view-theme-accent")
                .checked_if(f.own_theme.follows_accent)
                .enabled_if(f.own_theme.takes_accent),
        );
        theme.push(MenuItem::separator());
        theme.extend(self.choices(
            &[
                ("density", "view-density-compact", 0),
                ("density", "view-density-normal", 1),
                ("density", "view-density-roomy", 2),
            ],
            f.density,
        ));
        theme.push(MenuItem::separator());
        theme.extend(self.choices(
            &[
                ("scale", "view-text-size-90", 90),
                ("scale", "view-text-size-100", 100),
                ("scale", "view-text-size-115", 115),
                ("scale", "view-text-size-130", 130),
            ],
            f.font_scale,
        ));
        theme.push(MenuItem::separator());
        theme.extend(self.choices(
            &[
                ("language", "view-language-system", 0),
                ("language", "view-language-ko", 1),
                ("language", "view-language-en", 2),
            ],
            f.language_choice,
        ));
        theme
    }

    /// The themes of light (THEME-02): the one that is dark or light as the system is, the four
    /// dark and the four light ones, and how the light moves.
    fn glow(&self) -> Vec<MenuItem> {
        let f = self.f;
        let themes = |items: &[(&str, &str, i32)]| self.choices(items, f.theme_choice);
        let mut glow = themes(&[("theme", "view-theme-glow-system", 4)]);
        glow.push(MenuItem::separator());
        glow.extend(themes(&[
            ("theme", "view-theme-aurora", 5),
            ("theme", "view-theme-deep", 6),
            ("theme", "view-theme-dusk", 7),
            ("theme", "view-theme-firefly", 8),
        ]));
        glow.push(MenuItem::separator());
        glow.extend(themes(&[
            ("theme", "view-theme-hologram", 9),
            ("theme", "view-theme-dew", 10),
            ("theme", "view-theme-moon", 11),
            ("theme", "view-theme-dawn", 12),
        ]));
        glow.push(MenuItem::separator());
        glow.extend(self.choices(
            &[
                ("motion", "view-motion-flowing", 0),
                ("motion", "view-motion-calm", 1),
                ("motion", "view-motion-still", 2),
            ],
            f.light_motion,
        ));
        glow
    }

    /// The theme of the user's own (THEME-05): a file of the folder that shows becomes it, and the
    /// theme that shows is written there as a file to begin with.
    fn own_theme(&self) -> Vec<MenuItem> {
        let own = self.f.own_theme;
        let mut items = self.choices(&[("theme", "view-theme-own-show", 13)], self.f.theme_choice);
        items[0].enabled = own.is_there;
        items.extend([
            MenuItem::separator(),
            self.done("theme-file:use", "view-theme-own-use")
                .enabled_if(own.can_use),
            self.done("theme-file:save", "view-theme-own-save")
                .enabled_if(own.can_save),
        ]);
        items
    }

    /// The folder tree (LAY-03): one shared tree, a tree for each pane, or none, F6 to it, and the
    /// collections it lists, which are reached here with the tree hidden too.
    fn tree(&self) -> Vec<MenuItem> {
        let f = self.f;
        let tree_mode = match (f.show_tree, f.tree_per_pane) {
            (false, _) => 2,
            (true, true) => 1,
            (true, false) => 0,
        };
        vec![
            self.done("command:tree-shared", "view-tree-shared")
                .checked_if(tree_mode == 0),
            self.done("command:tree-per-pane", "view-tree-per-pane")
                .checked_if(tree_mode == 1),
            self.done("command:tree-hidden", "view-tree-hidden")
                .with_shortcut((self.key)("toggle-tree"))
                .checked_if(tree_mode == 2),
            MenuItem::separator(),
            MenuItem::item("command:focus-tree", (self.word)("view-focus-tree"))
                .with_shortcut((self.key)("focus-tree"))
                .enabled_if(f.show_tree),
            MenuItem::separator(),
            MenuItem::submenu((self.word)("sidebar-collections"), self.collections()),
        ]
    }

    /// The panes: one or two, beside or above each other, the divider, and the commands
    /// between them.
    fn layout(&self) -> Vec<MenuItem> {
        let f = self.f;
        let key = self.key;
        vec![
            self.done("command:toggle-dual", "view-dual-pane")
                .with_shortcut(key("toggle-dual-pane"))
                .checked_if(f.dual_pane),
            self.done("command:toggle-split", "view-split")
                .with_shortcut(key("toggle-split"))
                .checked_if(f.stacked),
            MenuItem::separator(),
            self.done("even-split", "view-even-split")
                .enabled_if(f.dual_pane),
            self.done(
                "divider:-0.1",
                if f.stacked {
                    "view-divider-up"
                } else {
                    "view-divider-left"
                },
            )
            .enabled_if(f.dual_pane),
            self.done(
                "divider:0.1",
                if f.stacked {
                    "view-divider-down"
                } else {
                    "view-divider-right"
                },
            )
            .enabled_if(f.dual_pane),
            MenuItem::separator(),
            self.done("command:swap-panes", "view-swap-panes")
                .with_shortcut(key("swap-panes")),
            self.done("command:same-folder", "view-same-folder")
                .with_shortcut(key("same-folder"))
                .enabled_if(f.dual_pane),
            self.done("command:toggle-sync", "view-sync")
                .with_shortcut(key("sync-navigation"))
                .checked_if(f.sync_navigation)
                .enabled_if(f.dual_pane),
            // Not `done`: its window takes the keys. With one pane it is for two folders chosen.
            MenuItem::item("command:compare-folders", (self.word)("command-compare"))
                .with_shortcut(key("compare-folders")),
            MenuItem::item("command:find-dups", (self.word)("command-dups"))
                .with_shortcut(key("find-dups")),
            MenuItem::item("command:folder-usage", (self.word)("command-usage")),
            // The windows (LAY-07): another beside this one, at its folders and layout, this
            // one closed, and the app ended with every window. Not `done`: the new window takes
            // the keys, and a closed one needs none.
            MenuItem::separator(),
            MenuItem::item("command:new-window", (self.word)("view-new-window"))
                .with_shortcut(key("new-window")),
            MenuItem::item("command:close-window", (self.word)("view-close-window"))
                .with_shortcut(key("close-window")),
            MenuItem::item("command:quit", (self.word)("view-quit")).with_shortcut(key("quit")),
        ]
    }

    /// The tab the active pane shows, and its folder in the system's own file manager (WINX-08):
    /// here, as another line of the menu itself would not fit the smallest window.
    fn tab(&self) -> Vec<MenuItem> {
        let f = self.f;
        let key = self.key;
        let mut tab = vec![
            self.done("tab:duplicate", "view-tab-duplicate"),
            self.done(
                "tab:pin",
                if f.tab_pinned {
                    "view-tab-unpin"
                } else {
                    "view-tab-pin"
                },
            ),
            self.done("tab:move-other", "view-tab-move-other")
                .enabled_if(f.tabs > 1),
            self.done("tab:move-left", "view-tab-move-left")
                .with_shortcut(key("move-tab-left"))
                .enabled_if(f.active_tab > 0),
            self.done("tab:move-right", "view-tab-move-right")
                .with_shortcut(key("move-tab-right"))
                .enabled_if(f.active_tab + 1 < f.tabs),
            MenuItem::separator(),
            self.done("tab:reopen", "tab-reopen")
                .with_shortcut(key("reopen-tab"))
                .enabled_if(f.can_reopen),
            self.done("tab:close-others", "tab-close-others")
                .enabled_if(f.can_close_others),
            self.done("tab:close-right", "tab-close-right")
                .enabled_if(f.can_close_right),
        ];
        if f.system_files {
            tab.push(MenuItem::separator());
            // The trash and 내 PC are no folders.
            tab.push(
                self.done("command:folder-system-files", "command-system-files")
                    .enabled_if(f.place == 0),
            );
        }
        tab
    }

    /// 경로 복사 of the active pane's items, the key beside the form it copies.
    fn copy_path(&self) -> Vec<MenuItem> {
        PATH_FORMS
            .iter()
            .enumerate()
            .map(|(i, &title)| {
                let keyed = i32::try_from(i).is_ok_and(|i| i == self.f.copy_path_form);
                self.done(&format!("command:copy-path-{i}"), title)
                    .with_shortcut(if keyed {
                        (self.key)("copy-path")
                    } else {
                        String::new()
                    })
            })
            .collect()
    }

    /// 설정: what a drop does, the long press and its time, the thumbnails, the system's icons,
    /// the checkboxes, the mark of split names, the failed items, the picker's start, where a folder another program asks the app to open goes
    /// (each group of choices in one row, with the choices beside it), the window of AI, Windows' own menu first,
    /// and the way out of the app.
    fn settings(&self) -> Vec<MenuItem> {
        let f = self.f;
        let mut settings = vec![
            MenuItem::submenu((self.word)("view-drop-menu"), self.drop()),
            MenuItem::submenu((self.word)("view-long-press-menu"), self.long_press()),
            MenuItem::separator(),
            self.done("command:toggle-thumbnails", "view-show-thumbnails")
                .checked_if(f.show_thumbnails),
            self.done("command:toggle-system-icons", "view-system-icons")
                .checked_if(f.system_icons),
            self.done("command:toggle-checkboxes", "select-checkboxes")
                .checked_if(f.checkbox_select),
            self.done("command:toggle-split-names", "view-split-names")
                .checked_if(f.mark_split_names),
            MenuItem::separator(),
            MenuItem::submenu((self.word)("view-transfers"), self.transfers()),
            MenuItem::submenu(
                (self.word)("view-open-in"),
                self.choices(
                    &[
                        ("open-in", "view-open-in-tab", 0),
                        ("open-in", "view-open-in-window", 1),
                        ("open-in", "view-open-in-pane", 2),
                    ],
                    f.open_in,
                ),
            ),
            MenuItem::submenu((self.word)("view-archives"), self.archives()),
            MenuItem::submenu((self.word)("view-photos"), self.photos()),
            // The keys go to its window, not back to the panes.
            MenuItem::item("command:ai-settings", (self.word)("view-ai")),
            MenuItem::submenu((self.word)("view-format"), self.format()),
        ];
        // Whatever the setting says: what is in place may be more than it knows.
        let back = match (&f.winx, f.viewer) {
            (Some(winx), _) => (winx.blocked != 1).then_some(winx.busy),
            (None, Some(viewer)) => Some(viewer.busy),
            (None, None) => None,
        };
        if let Some(busy) = back {
            settings.push(
                self.done("system-explorer", "view-system-explorer")
                    .enabled_if(!busy),
            );
        }
        if let Some(winx) = &f.winx {
            settings.push(MenuItem::submenu((self.word)("view-winx"), self.winx(winx)));
        }
        if let Some(resident) = &f.resident {
            // One line, which says why where it cannot be turned on.
            let title = if resident.blocked {
                "view-resident-blocked"
            } else {
                "view-resident"
            };
            settings.push(
                self.done("resident", title)
                    .checked_if(resident.on && !resident.blocked)
                    .enabled_if(!resident.blocked && !resident.busy),
            );
        }
        if let Some(viewer) = f.viewer {
            let title = if viewer.blocked {
                "view-file-viewer-not-installed"
            } else {
                "view-file-viewer"
            };
            settings.push(
                self.done("viewer", title)
                    .checked_if(viewer.on && !viewer.blocked)
                    .enabled_if(!viewer.blocked && !viewer.busy),
            );
        }
        if f.system_menu_offered {
            settings.push(
                self.done("command:toggle-system-menu-first", "view-system-menu-first")
                    .checked_if(f.system_menu_first),
            );
        }
        if let Some(update) = f.update {
            settings.push(MenuItem::submenu(
                (self.word)("view-update"),
                vec![
                    self.done("update:auto", "view-update-auto")
                        .checked_if(update.auto),
                    self.done("update:now", "view-update-now")
                        .enabled_if(!update.busy),
                ],
            ));
        }
        if f.removal_offer != 0 {
            settings.push(MenuItem::separator());
        }
        if f.removal_offer == 1 {
            settings.push(MenuItem::item(
                "command:remove-app;done",
                f.remove_app_title.clone(),
            ));
        }
        if f.removal_offer == 2 {
            settings.push(self.done("command:open-uninstaller", "view-open-uninstaller"));
        }
        settings
    }
}

impl Maker<'_> {
    /// 끌어 놓기: what a drop does without a key, and whether a dragged move offers its undo.
    fn drop(&self) -> Vec<MenuItem> {
        let mut items = self.choices(
            &[
                ("drop", "view-drop-move", 0),
                ("drop", "view-drop-copy", 1),
                ("drop", "view-drop-system", 2),
                ("drop", "view-drop-ask", 3),
            ],
            self.f.drag_default,
        );
        items.extend([
            MenuItem::separator(),
            self.done("command:toggle-move-undo-toast", "view-move-undo-toast")
                .checked_if(self.f.move_undo_toast),
        ]);
        items
    }

    /// 길게 누르기: whether it opens the menu, and after how long.
    fn long_press(&self) -> Vec<MenuItem> {
        let on = self.f.long_press;
        let mut items = vec![
            self.done("command:toggle-long-press", "view-long-press")
                .checked_if(on),
            MenuItem::separator(),
        ];
        let times = self.choices(
            &[
                ("press", "view-long-press-300", 300),
                ("press", "view-long-press-500", 500),
                ("press", "view-long-press-800", 800),
                ("press", "view-long-press-1200", 1200),
            ],
            self.f.long_press_ms,
        );
        items.extend(times.into_iter().map(|item| item.enabled_if(on)));
        items
    }

    /// 복사와 이동: what they do about an item that fails, where their window starts, whether they join
    /// split names, which are read back and compared and by what, and which jobs run at the same time.
    fn transfers(&self) -> Vec<MenuItem> {
        let t = self.f.transfers;
        let verify =
            |choice: Verified, id, title| self.done(id, title).checked_if(t.verify == choice);
        let with = |choice: VerifyWith, id, title| {
            self.done(id, title)
                .checked_if(t.verify_with == choice)
                .enabled_if(t.verify != Verified::Never)
        };
        let order =
            |choice: Scheduling, id, title| self.done(id, title).checked_if(t.scheduling == choice);
        let checks = vec![
            verify(Verified::Moves, "verify:moves", "view-verify-moves"),
            verify(Verified::Always, "verify:always", "view-verify-always"),
            verify(Verified::Never, "verify:never", "view-verify-never"),
            MenuItem::separator(),
            with(VerifyWith::Xxh3, "verify-with:xxh3", "view-verify-xxh3"),
            with(
                VerifyWith::Blake3,
                "verify-with:blake3",
                "view-verify-blake3",
            ),
            with(
                VerifyWith::Sha256,
                "verify-with:sha256",
                "view-verify-sha256",
            ),
        ];
        let orders = vec![
            order(Scheduling::Auto, "order:auto", "view-order-auto"),
            order(
                Scheduling::Together,
                "order:together",
                "view-order-together",
            ),
            order(Scheduling::InOrder, "order:in-order", "view-order-in-order"),
        ];
        vec![
            self.done("command:toggle-ask-on-error", "view-ask-on-error")
                .checked_if(self.f.ask_on_error),
            self.done("command:toggle-pick-start", "view-pick-from-last")
                .checked_if(self.f.pick_from_last),
            self.done("command:toggle-transfers-compose", "view-transfers-compose")
                .checked_if(t.compose_names),
            MenuItem::separator(),
            MenuItem::submenu((self.word)("view-verify"), checks),
            MenuItem::submenu((self.word)("view-order"), orders),
        ]
    }

    /// 날짜와 크기: how they are written.
    fn format(&self) -> Vec<MenuItem> {
        let f = self.f.format;
        let dates =
            |choice: DateStyle, id, title| self.done(id, title).checked_if(f.dates == choice);
        let sizes =
            |choice: SizeStyle, id, title| self.done(id, title).checked_if(f.sizes == choice);
        vec![
            dates(DateStyle::System, "dates:system", "view-dates-system"),
            dates(DateStyle::Iso, "dates:iso", "view-dates-iso"),
            MenuItem::separator(),
            sizes(SizeStyle::Kb, "sizes:kb", "view-sizes-kb"),
            sizes(SizeStyle::Kib, "sizes:kib", "view-sizes-kib"),
            sizes(SizeStyle::Decimal, "sizes:decimal", "view-sizes-decimal"),
        ]
    }

    /// 압축 파일: whether they open as folders, and what shows of them.
    fn archives(&self) -> Vec<MenuItem> {
        let a = self.f.archives;
        vec![
            self.done("command:toggle-archives-here", "view-archives-here")
                .checked_if(a.open_here),
            MenuItem::separator(),
            self.done(
                "command:toggle-archives-mac-files",
                "view-archives-mac-files",
            )
            .checked_if(a.hide_mac_files),
            self.done("command:toggle-archives-compose", "view-archives-compose")
                .checked_if(a.compose_names),
        ]
    }

    /// 사진: whether 열기 of a picture shows it in the viewer, and the slideshow's time.
    fn photos(&self) -> Vec<MenuItem> {
        let mut items = vec![
            self.done("command:toggle-photos-on-open", "view-photos-on-open")
                .checked_if(self.f.photos.on_open),
            MenuItem::separator(),
        ];
        items.extend(self.choices(
            &[
                ("slideshow", "view-slideshow-3", 3),
                ("slideshow", "view-slideshow-5", 5),
                ("slideshow", "view-slideshow-10", 10),
            ],
            i32::from(self.f.photos.slideshow),
        ));
        items
    }

    /// 탐색기 대체 (실험적): 켜기, Win+E도, 탈출 키 ▸ and Win+E로 열 곳 ▸, all off while a change
    /// is under way, and with the reason under them where it cannot be turned on. Turning it
    /// off needs no launcher: 켜기 stays free while it is on without one.
    fn winx(&self, w: &WinxFacts) -> Vec<MenuItem> {
        let free = w.blocked == 0 && !w.busy;
        let off_free = w.on && w.blocked == 2 && !w.busy;
        let choices = |items: &[(&str, &str, i32)], chosen| {
            self.choices(items, chosen)
                .into_iter()
                .map(|item| item.enabled_if(free))
                .collect::<Vec<_>>()
        };
        let mut items = vec![
            self.done("winx:toggle", "view-winx-on")
                .checked_if(w.on)
                .enabled_if(free || off_free),
            self.done("winx:win-e", "view-winx-win-e")
                .checked_if(w.win_e)
                .enabled_if(free),
            MenuItem::submenu(
                (self.word)("view-winx-escape"),
                choices(
                    &[
                        ("escape", "view-winx-escape-shift", 0),
                        ("escape", "view-winx-escape-ctrl", 1),
                        ("escape", "view-winx-escape-alt", 2),
                        ("escape", "view-winx-escape-none", 3),
                    ],
                    w.escape,
                ),
            )
            .enabled_if(free),
            MenuItem::submenu(
                (self.word)("view-winx-win-e-opens"),
                choices(
                    &[
                        ("win-e-opens", "view-winx-win-e-home", 0),
                        ("win-e-opens", "view-winx-win-e-this-pc", 1),
                        ("win-e-opens", "view-winx-win-e-last", 2),
                    ],
                    w.win_e_opens,
                ),
            )
            .enabled_if(free),
        ];
        let why = match w.blocked {
            1 => Some("view-winx-portable"),
            2 => Some("view-winx-no-launcher"),
            _ => None,
        };
        if let Some(why) = why {
            items.push(MenuItem::separator());
            items.push(MenuItem::item("winx:why", (self.word)(why)).enabled_if(false));
        }
        items
    }
}

/// The key of the `Shortcuts` property `name`, none for an empty name.
fn key_of(key: &dyn Fn(&str) -> String, name: &str) -> String {
    if name.is_empty() {
        String::new()
    } else {
        key(name)
    }
}

/// The keys of `ui/tr.slint` that [`view_menu`] shows, each once, in the order it first asks
/// for them, with every switch it has on and off (for the tests of the words: each is a word
/// some screen shows, and the menus' words are in title case in English).
pub fn view_menu_words() -> Vec<String> {
    let asked = std::cell::RefCell::new(Vec::<String>::new());
    let word = |key: &str| {
        let mut asked = asked.borrow_mut();
        if !asked.iter().any(|seen| seen == key) {
            asked.push(key.to_owned());
        }
        key.to_owned()
    };
    let none = |_: &str| String::new();
    for place in 0..=5 {
        for flipped in [false, true] {
            let facts = ViewMenuFacts {
                place,
                stacked: flipped,
                encoding: flipped.then_some(NameEncoding::Auto),
                sums: Some(SumFacts::default()),
                tab_pinned: flipped,
                system_menu_offered: true,
                system_files: true,
                winx: Some(WinxFacts {
                    blocked: if flipped { 2 } else { 1 },
                    ..WinxFacts::default()
                }),
                resident: Some(ResidentFacts {
                    blocked: flipped,
                    ..ResidentFacts::default()
                }),
                viewer: Some(ViewerFacts {
                    blocked: flipped,
                    ..ViewerFacts::default()
                }),
                update: Some(UpdateFacts {
                    auto: flipped,
                    busy: flipped,
                }),
                removal_offer: if flipped { 2 } else { 1 },
                ..ViewMenuFacts::default()
            };
            let _ = view_menu(&facts, &word, &none);
        }
    }
    asked.into_inner()
}
