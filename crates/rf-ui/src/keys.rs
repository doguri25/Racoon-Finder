//! The keyboard shortcuts of the main window: one table for each system (PRD KEY-01), from
//! which both the window's keys and the shortcuts its menus and tooltips show (KEY-03) come.
//! `docs/ux/keyboard.md` gives the reason for each key.
//!
//! The rules: an action the system's file manager has keeps its key there (File Explorer on
//! Windows, Finder on macOS); an action only a dual-pane file manager has gets a key neither
//! uses; no Ctrl+Alt key on Windows and Linux, where it is `AltGr` on European layouts and
//! types characters. Linux, a system for development only, takes the Windows table, but for the
//! keys of the item menu: it has no menu of the system's, which Windows' Shift+F10 shows. The
//! job panel has two keys of its own while it has the keys, in a table for each system too
//! (`WINDOWS_PANEL`, `MACOS_PANEL`): no key of the window's tables is among them.
//!
//! Slint hands a key press to `FocusScope.key-pressed` as `event.text`: the typed text for a
//! printable key (the shifted letter with Shift, `"N"`), or one character of the private-use
//! or control range for a special key, which `char::from(slint::platform::Key::F2)` gives. On
//! macOS Slint reports Command as `control` and Control as `meta`; with Command held, macOS
//! gives the character Shift makes (`">"` for ⇧⌘.) and leaves Option out (`"v"` for ⌥⌘V).

use rf_core::Os;
use rf_platform::document::Turn;
use slint::platform::Key;

use crate::compare::Way;
use crate::dups;
use crate::state::menu::MenuKey;
use crate::stickers::Label;

/// The modifier keys held with a key. On macOS `ctrl` is Command, `alt` Option and `meta`
/// Control; elsewhere `meta` is the Windows or Super key.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the four modifiers of Slint's `KeyboardModifiers`, each held or not"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Mods {
    /// No modifier.
    pub const NONE: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: false,
        meta: false,
    };
}

/// What a key asks the active pane, or the window, to do.
///
/// The cursor commands come with Shift too: the caller extends the selection from the anchor
/// when `mods.shift` is set, and moves the cursor alone when `mods.ctrl` is (Windows and Linux;
/// `Selection::go_to`). The view lays the rows out, and says where each key goes
/// (`state::target`): ← and → move along a row of icons and across the columns of 목록, and
/// scroll 자세히 sideways when its columns are wider than the pane. The window does every
/// command of the table (`AppState::key`); `docs/ux/keyboard.md` lists them with why each key
/// was chosen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    /// The other pane becomes active.
    SwitchPane,
    /// The next tab of the active pane, after the last one the first.
    NextTab,
    /// The tab before, before the first one the last.
    PrevTab,
    NewTab,
    CloseTab,
    /// The tab the active pane closed last comes back.
    ReopenTab,
    /// 새 창: another main window opens at the active pane's folder, with this one's layout
    /// (LAY-07).
    NewWindow,
    /// 창 닫기: this window closes, as its close button does; its jobs go on in the others.
    CloseWindow,
    /// 끝내기: the app ends with every window, as the last window's close button ends it (it
    /// asks first while jobs run), and every window open is kept for the next start (LAY-07).
    Quit,
    /// The tab that shows goes one place left in its tab bar.
    MoveTabLeft,
    /// The tab that shows goes one place right in its tab bar.
    MoveTabRight,
    /// Open the item under the cursor.
    Open,
    /// The parent folder.
    Up,
    Back,
    Forward,
    /// Open the visit history's menu (NAV-04) under 뒤로 and 앞으로: the folders ahead, the
    /// current one, and the folders behind, as File Explorer's list of recent locations has
    /// them. A right click or a long press on either button lists that way's alone.
    HistoryMenu,
    /// The search window: what to look for below the folder (찾기…, FIND-02).
    Search,
    /// Show everything below the folder in the list, however deep, or the folder again (하위
    /// 항목 모아 보기, FIND-06).
    FlatView,
    /// Open the folder of the item chosen in a list of what is below a folder, in a new tab with
    /// the item selected (파일 위치 열기, FIND-03).
    OpenLocation,
    /// Edit the path as text.
    EditPath,
    /// The toolbar's filter box (이 폴더에서 거르기) takes the keys.
    FocusFilter,
    /// List the folder again.
    Refresh,
    CursorUp,
    CursorDown,
    CursorLeft,
    CursorRight,
    CursorHome,
    CursorEnd,
    PageUp,
    PageDown,
    /// Select or unselect the row under the cursor.
    ToggleSelect,
    SelectAll,
    /// Select nothing. A modal dialog takes Esc before the window does and closes instead.
    ClearSelection,
    /// The selected rows become unselected and the others selected (선택 반전).
    InvertSelection,
    /// Select the rows whose names match a pattern (패턴으로 선택…).
    SelectPattern,
    /// Select the rows with the extension of the cursor's row (같은 확장자 선택).
    SelectSameExtension,
    Rename,
    NewFolder,
    /// To the trash.
    Trash,
    /// For good, after a confirmation.
    DeletePermanently,
    /// 휴지통 비우기… from anywhere, after a confirmation (NAV-16): Finder's ⇧⌘⌫ on macOS; File
    /// Explorer and Linux have no key for it.
    EmptyTrash,
    /// Pick where to copy to (PICK).
    CopyTo,
    /// Pick where to move to (PICK).
    MoveTo,
    Undo,
    Redo,
    /// The selected items to the system's clipboard, to copy.
    Copy,
    /// The selected items to the system's clipboard, to move.
    Cut,
    /// The clipboard's items into the folder: copied, or moved when they were cut.
    Paste,
    /// The clipboard's items moved into the folder (macOS, ⌥⌘V).
    PasteMove,
    /// The selected items' paths to the clipboard, as text.
    CopyPath,
    /// Give what is selected the label (META-01), or take it off when all of it has it.
    GiveLabel(Label),
    /// Take the label off what is selected (라벨 떼기).
    TakeLabelOff,
    /// Write the tags of what is selected in a window (태그 달기…, META-02).
    EditTags,
    Properties,
    /// Show or hide hidden items.
    ToggleHidden,
    /// Show or hide the extensions of the files' names (파일 확장자 보기).
    ToggleExtensions,
    /// The view modes (NAV-06): one row per item with columns (자세히), names in columns (목록),
    /// icons of four sizes, the thumbnails at a size of their own, and tiles. 특대, 썸네일 and
    /// 타일 have no key (File Explorer's Ctrl+Shift+1 and Ctrl+Shift+7 are not assigned): the
    /// 보기 menu reaches them, and Ctrl+wheel and a pinch 특대.
    ViewDetails,
    ViewList,
    ViewSmallIcons,
    ViewMediumIcons,
    ViewLargeIcons,
    ViewExtraLargeIcons,
    ViewThumbnails,
    ViewTiles,
    /// Fit every column of 자세히 to its texts in the rows on screen (모든 열 너비 맞추기).
    FitColumns,
    /// Open the 보기 menu.
    ViewMenu,
    /// Open the menu of the selected items, as a right click on them does; with none, the menu
    /// of the pane's folder. Windows' own menu instead where 보기 ▸ 설정 says so (OPS-05).
    ContextMenu,
    /// Open the system's own menu of the selected items (Windows' shell menu, OPS-05), as
    /// Shift+F10 and a right click with Shift do in File Explorer of Windows 11; with none, the
    /// menu of the pane's folder. Where the system has none, the app's menu.
    SystemMenu,
    /// Unpack the archives chosen, each as is best for it (알아서 풀기, ARC-05); in an archive, what
    /// is chosen there, or all of it, next to the archive's file.
    Unpack,
    /// Make an archive of what is chosen (압축하기…, ARC-03).
    Pack,
    /// Choose the app that opens the file (연결 프로그램으로 열기…): the system's dialog, or a
    /// menu of the apps that can open it.
    OpenWith,
    /// Run the program as administrator (Windows).
    RunAsAdmin,
    /// Open a terminal in the folder chosen, or else in the pane's folder (터미널에서 열기).
    OpenTerminal,
    /// Show the system's own properties window of the item (OS 속성 창 열기).
    SystemProperties,
    /// Show the item under the cursor in a popup (빠른 보기, VIEW-01), or close it.
    QuickLook,
    /// 사진 뷰어로 보기, 텍스트 뷰어로 보기: the viewer that suits what is picked opens, with the
    /// pictures of the active pane (VIEW-04) or with a text file (VIEW-06).
    View,
    /// Show or hide the preview panel.
    TogglePreview,
    /// Hide the folder tree, or show it again in the mode it showed in last (LAY-03).
    ToggleTree,
    /// The first folder tree that shows takes the keys ([`tree_key`]): the shared one, or the
    /// left pane's with a tree for each pane. A hidden tree is passed by.
    FocusTree,
    /// One pane or two.
    ToggleDualPane,
    /// The two panes side by side, or one above the other.
    ToggleSplit,
    /// The two panes trade their tabs.
    SwapPanes,
    /// The other pane shows the active pane's folder.
    SameFolderInOther,
    /// Going into a folder in one pane goes into the folder of the same name in the other.
    SyncNavigation,
    /// The two folders chosen, or those of the two panes, are compared in a window of their own
    /// (SYNC-01).
    CompareFolders,
    /// Duplicate files are looked for in the folders chosen, or in the one that shows (DUP-01).
    FindDups,
    /// 내 PC in the active pane (NAV-16): Finder's 이동 ▸ 컴퓨터, ⇧⌘C, on macOS; File Explorer
    /// and Linux have no key for it. No system has a key that shows the trash.
    GoComputer,
    /// Text typed with no Ctrl, Alt or Meta: go to the first row whose name starts with what was
    /// typed (NAV-14). Joining presses that come within a second is the caller's job. A lone
    /// Space is [`Command::QuickLook`] in the tables, and types only while a name is being typed
    /// ([`pane_command`]).
    TypeToSelect(String),
}

impl Command {
    /// Whether the command starts a program of the system or opens one of its windows (a
    /// terminal, 연결 프로그램, a program run as administrator, the system's properties window,
    /// its menu of items), or reads the whole trash before it asks: a held key does it once, and
    /// its repeats nothing.
    pub fn launches(&self) -> bool {
        matches!(
            self,
            Command::OpenTerminal
                | Command::OpenWith
                | Command::RunAsAdmin
                | Command::SystemProperties
                | Command::SystemMenu
                | Command::EmptyTrash
        )
    }

    /// Whether the command gives a label or takes it off, so that the repeats of a held key would do it and
    /// undo it by turns: it is done once.
    pub fn turns_labels(&self) -> bool {
        matches!(self, Command::GiveLabel(_) | Command::TakeLabelOff)
    }

    /// Whether the command opens a menu: the 보기 menu, the item menu (or the folder's), or the
    /// system's own. None opens while the left button is down in the window ([`held_key`]).
    pub fn opens_menu(&self) -> bool {
        matches!(
            self,
            Command::ViewMenu | Command::ContextMenu | Command::SystemMenu | Command::HistoryMenu
        )
    }

    /// Whether the command acts on the rows of the active pane: its items, its cursor or its
    /// selection, or the pane with the keyboard. While the sidebar's tree has the keys, such a
    /// key does nothing (the tree's rows are not the pane's); the window's other commands work
    /// from there as from the panes.
    pub fn acts_on_rows(&self) -> bool {
        matches!(
            self,
            Command::SwitchPane
                | Command::Open
                | Command::OpenLocation
                | Command::CursorUp
                | Command::CursorDown
                | Command::CursorLeft
                | Command::CursorRight
                | Command::CursorHome
                | Command::CursorEnd
                | Command::PageUp
                | Command::PageDown
                | Command::ToggleSelect
                | Command::SelectAll
                | Command::ClearSelection
                | Command::InvertSelection
                | Command::SelectPattern
                | Command::SelectSameExtension
                | Command::Rename
                | Command::NewFolder
                | Command::Trash
                | Command::DeletePermanently
                | Command::CopyTo
                | Command::MoveTo
                | Command::Unpack
                | Command::Pack
                | Command::Copy
                | Command::Cut
                | Command::Paste
                | Command::PasteMove
                | Command::CopyPath
                | Command::GiveLabel(_)
                | Command::TakeLabelOff
                | Command::EditTags
                | Command::Properties
                | Command::ContextMenu
                | Command::SystemMenu
                | Command::OpenWith
                | Command::RunAsAdmin
                | Command::OpenTerminal
                | Command::SystemProperties
                | Command::QuickLook
                | Command::View
                | Command::TypeToSelect(_)
        )
    }
}

/// What a key does while the sidebar's folder tree has the keys (KEY-02): the moves of a tree
/// view, as in the system's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeKey {
    /// ↑: the row above.
    Up,
    /// ↓: the row below.
    Down,
    /// →: opens a closed row, or goes to the first folder of an open one.
    Expand,
    /// ←: closes an open row, or goes to the folder above.
    Collapse,
    /// Enter (and the system's key to open): the pane the tree follows shows the row's folder
    /// (the active one for the shared tree, the tree's own for a pane's tree).
    Open,
    /// Esc, Tab, Shift+Tab: back to the active pane.
    Leave,
    /// The key that gave the tree the keys (F6): on to the next part of the window, the right
    /// pane's tree from the left pane's, else the job panel while it shows ([`PanelKey`]), else
    /// back to the active pane.
    Next,
    /// The menu key, Shift+F10 (macOS ⌃↩): the menu of the favorite, the collection or 휴지통 that
    /// the cursor is on; on any other row, the menu of the sidebar's empty part.
    Menu,
    /// F2: rename the favorite the cursor is on.
    Rename,
    /// ↩ on macOS, where Finder's sidebar renames with it: rename the favorite the cursor is on;
    /// on any other row, open its folder (`Open`).
    OpenOrRename,
    /// Delete: take the favorite the cursor is on out of the list, without asking.
    Remove,
}

/// What `text`, held with `mods`, does in the sidebar's tree on `os`; `None` for a key that is
/// the window's ([`command_for`]).
pub fn tree_key(text: &str, mods: Mods, os: Os) -> Option<TreeKey> {
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let (c, held) = pressed(c, mods);
        let plain = [
            (Key::UpArrow, TreeKey::Up),
            (Key::DownArrow, TreeKey::Down),
            (Key::RightArrow, TreeKey::Expand),
            (Key::LeftArrow, TreeKey::Collapse),
            // ↩ renames a favorite on macOS, as in Finder's sidebar; a row that is none opens.
            (
                Key::Return,
                if os == Os::MacOs {
                    TreeKey::OpenOrRename
                } else {
                    TreeKey::Open
                },
            ),
            (Key::Escape, TreeKey::Leave),
            (Key::Tab, TreeKey::Leave),
            (Key::Delete, TreeKey::Remove),
        ];
        let found = plain
            .into_iter()
            .find(|&(key, _)| char::from(key) == c)
            .map(|(_, tree)| tree);
        match found {
            Some(tree) if held == Mods::NONE => return Some(tree),
            Some(TreeKey::Leave) if held == SHIFT && c == char::from(Key::Tab) => {
                return Some(TreeKey::Leave);
            }
            _ => {}
        }
    }
    match command_for(text, mods, os)? {
        Command::Open => Some(TreeKey::Open),
        Command::FocusTree => Some(TreeKey::Next),
        Command::ContextMenu | Command::SystemMenu => Some(TreeKey::Menu),
        Command::Rename => Some(TreeKey::Rename),
        // The keys that put an item in the trash take a favorite out of the list.
        Command::Trash => Some(TreeKey::Remove),
        _ => None,
    }
}

/// What a key does while the job panel has the keys (KEY-02), which F6 gives it after the tree:
/// the moves among its buttons, as among a dialog's, and the keys that move a job that waits
/// along the queue (XFER-01), which each system has in a table of its own
/// ([`panel_bindings`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelKey {
    /// ↑: the line above (a job's row, and below them the lines of the finished jobs).
    Up,
    /// ↓: the line below.
    Down,
    /// ←: the button before on the line.
    Left,
    /// →: the button after.
    Right,
    /// Space, Enter: the button the keys are on.
    Press,
    /// Esc, Tab, Shift+Tab, and F6 (the next part of the window after the panel): back to the
    /// active pane.
    Leave,
    /// Ctrl+Shift+↑ (macOS ⇧⌘↑): the job the keys are on, when it waits in the queue, goes one
    /// place up in it.
    MoveUp,
    /// Ctrl+Shift+↓ (macOS ⇧⌘↓): one place down.
    MoveDown,
}

/// The keys only the job panel has on `os`, from its table: they act while the panel has the
/// keys, and are no keys of the window's ([`bindings`]), whose commands work from the panel
/// too. Windows and Linux share one table.
pub fn panel_bindings(os: Os) -> impl Iterator<Item = (Chord, PanelKey)> {
    let table: &[(Chord, PanelKey)] = match os {
        Os::MacOs => MACOS_PANEL,
        Os::Windows | Os::Other => WINDOWS_PANEL,
    };
    table.iter().copied()
}

/// How `os` writes the first key of the job panel's own that does `key` ("Ctrl+Shift+↑",
/// "⇧⌘↑"); `None` for a key of the panel that is the same on every system (the arrows, Space).
pub fn panel_shortcut(key: PanelKey, os: Os) -> Option<String> {
    panel_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(chord, os))
}

/// What `text`, held with `mods`, does in the job panel on `os`; `None` for a key that is the
/// window's ([`command_for`]).
pub fn panel_key(text: &str, mods: Mods, os: Os) -> Option<PanelKey> {
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let (c, held) = pressed(c, mods);
        if let Some((_, key)) = panel_bindings(os).find(|(chord, _)| chord.matches(c, held)) {
            return Some(key);
        }
        let plain = [
            (Key::UpArrow, PanelKey::Up),
            (Key::DownArrow, PanelKey::Down),
            (Key::LeftArrow, PanelKey::Left),
            (Key::RightArrow, PanelKey::Right),
            (Key::Space, PanelKey::Press),
            (Key::Return, PanelKey::Press),
            (Key::Escape, PanelKey::Leave),
            (Key::Tab, PanelKey::Leave),
        ];
        let found = plain
            .into_iter()
            .find(|&(key, _)| char::from(key) == c)
            .map(|(_, panel)| panel);
        match found {
            Some(panel) if held == Mods::NONE => return Some(panel),
            Some(PanelKey::Leave) if held == SHIFT && c == char::from(Key::Tab) => {
                return Some(PanelKey::Leave);
            }
            _ => {}
        }
    }
    match command_for(text, mods, os)? {
        Command::FocusTree => Some(PanelKey::Leave),
        _ => None,
    }
}

/// What a key does while the list of a folder's subfolders shows under a `›` of a path row
/// (NAV-03, KEY-02): the moves of a drop-down list, as in the system's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListKey {
    /// ↑: the row above (from no row, the last one).
    Up,
    /// ↓: the row below (from no row, the first one).
    Down,
    /// `PageUp`: a page of rows up (from no row, from the last one).
    PageUp,
    /// `PageDown`: a page of rows down (from no row, from the first one).
    PageDown,
    /// Home: the first row.
    First,
    /// End: the last row.
    Last,
    /// Enter (and the system's key to open): the active pane goes to the row's folder.
    Choose,
    /// Esc: the list closes.
    Close,
}

/// What `text`, held with `mods`, does in the list of subfolders on `os`; `None` for a key that
/// is the window's ([`command_for`]), which closes the list and does its own work.
pub fn list_key(text: &str, mods: Mods, os: Os) -> Option<ListKey> {
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let (c, held) = pressed(c, mods);
        let plain = [
            (Key::UpArrow, ListKey::Up),
            (Key::DownArrow, ListKey::Down),
            (Key::PageUp, ListKey::PageUp),
            (Key::PageDown, ListKey::PageDown),
            (Key::Home, ListKey::First),
            (Key::End, ListKey::Last),
            (Key::Return, ListKey::Choose),
            (Key::Escape, ListKey::Close),
        ];
        let found = plain
            .into_iter()
            .find(|&(key, _)| char::from(key) == c)
            .map(|(_, list)| list);
        if let Some(list) = found
            && held == Mods::NONE
        {
            return Some(list);
        }
    }
    match command_for(text, mods, os)? {
        Command::Open => Some(ListKey::Choose),
        _ => None,
    }
}

/// What `text`, held with `mods`, does in a menu the app draws (`state::menu`, the same on every
/// system; `docs/ux/keyboard.md`, 메뉴의 키): ↑ ↓ ← → Home End Enter and Esc alone, and a typed
/// character (a letter of either case, a Hangul jamo, a digit, a mark) without Ctrl, Alt or the
/// system's key, which goes to the next item that starts with it. `None` for every other key:
/// the menu takes it and does nothing with it, Tab and a modifier key alone among them. A lone
/// Alt (which winit sends on Windows as an owned job window opens, `force_window_active`)
/// neither opens nor closes a menu.
pub fn menu_key(text: &str, mods: Mods) -> Option<MenuKey> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    if mods.ctrl || mods.alt || mods.meta {
        return None;
    }
    let plain = [
        (Key::UpArrow, MenuKey::Up),
        (Key::DownArrow, MenuKey::Down),
        (Key::LeftArrow, MenuKey::Left),
        (Key::RightArrow, MenuKey::Right),
        (Key::Home, MenuKey::Home),
        (Key::End, MenuKey::End),
        (Key::Return, MenuKey::Enter),
        (Key::Escape, MenuKey::Esc),
    ];
    if let Some((_, key)) = plain.into_iter().find(|&(key, _)| char::from(key) == c) {
        return (!mods.shift).then_some(key);
    }
    (!c.is_control() && !is_private_use(c) && !c.is_whitespace()).then_some(MenuKey::Char(c))
}

/// The key of a shortcut: a special key, or a character as typed without Shift (a lowercase
/// letter, a digit or a punctuation mark of the US layout).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Key(Key),
    Char(char),
}

/// A shortcut: a key and exactly the modifiers held with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chord {
    pub press: Press,
    pub mods: Mods,
}

/// The command for `text`, the text of a Slint key event, held with `mods`, on `os`; `None`
/// for a key that is no shortcut there (an Alt+letter, a Ctrl+letter not listed, a modifier
/// key on its own).
pub fn command_for(text: &str, mods: Mods, os: Os) -> Option<Command> {
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let (c, held) = pressed(c, mods);
        if let Some((_, command)) = bindings(os).find(|(chord, _)| chord.matches(c, held)) {
            return Some(command.clone());
        }
    }
    let typed = !text.is_empty() && text.chars().all(|c| !c.is_control() && !is_private_use(c));
    (typed && !mods.ctrl && !mods.alt && !mods.meta).then(|| Command::TypeToSelect(text.to_owned()))
}

/// The command of `text` held with `mods` on `os` for the panes, as [`command_for`] gives it
/// but for one rule of type-to-select (NAV-14): while a name is being typed (`typing`, which
/// [`Tab::typing`](crate::pane::Tab::typing) tells), the Space key alone types a space into it
/// rather than open quick look, so that a name with spaces can be typed (`새 폴더`).
pub fn pane_command(text: &str, mods: Mods, os: Os, typing: bool) -> Option<Command> {
    let command = command_for(text, mods, os)?;
    if typing && command == Command::QuickLook && text == char::from(Key::Space).to_string() {
        return Some(Command::TypeToSelect(text.to_owned()));
    }
    Some(command)
}

/// The one command of the window whose key works in the filter box: 하위 폴더에서 찾기, which goes
/// on from the text there (FIND-02). The box keeps every other key it is given.
pub fn filter_command(text: &str, mods: Mods, os: Os) -> Option<Command> {
    command_for(text, mods, os).filter(|command| *command == Command::Search)
}

/// Whether `text` held with `mods` is Esc alone: in the panes it clears the selection and, with
/// nothing selected, cancels a cut as File Explorer's Esc does
/// ([`AppState::escape`](crate::state::AppState::escape)). The table's other key to clear the
/// selection (macOS ⌥⌘A) and the 선택 menu's item clear it alone.
pub fn cancels_cut(text: &str, mods: Mods) -> bool {
    esc_alone(text, mods)
}

/// Whether `text` held with `mods` is Esc with no modifier key.
fn esc_alone(text: &str, mods: Mods) -> bool {
    let mut chars = text.chars();
    mods == Mods::NONE && chars.next() == Some(char::from(Key::Escape)) && chars.next().is_none()
}

/// What a key does while the left button is down in the window ([`held_key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeldKey {
    /// Esc alone: a drag of rows under way ends with no drop, as File Explorer's and Finder's
    /// Esc end theirs; the selection stays.
    CancelDrag,
    /// A key that opens a menu ([`Command::opens_menu`]): none opens.
    NoMenu,
}

/// What `text` held with `mods` does on `os` while the left button is down in the window, where
/// a drag may be under way: no key opens a menu, whose loop would take the button's release (the
/// window would never hear it, and the drag would go on with no button held), and Esc ends a drag
/// of rows. `None`: the key does what it always does.
pub fn held_key(text: &str, mods: Mods, os: Os) -> Option<HeldKey> {
    if esc_alone(text, mods) {
        return Some(HeldKey::CancelDrag);
    }
    command_for(text, mods, os)
        .filter(Command::opens_menu)
        .map(|_| HeldKey::NoMenu)
}

/// What a key does while quick look shows ([`quick_look_key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuickLookKey {
    /// ←: the file before, in the order of the rows.
    Previous,
    /// →: the file after.
    Next,
    /// Space, Esc, and the key that opened it: quick look closes.
    Close,
    /// Enter, and the key of the viewers: the item shows in the viewer that suits it instead, and a
    /// sound or a video opens in its app.
    View,
    /// Of a sound or a video: it plays, or waits.
    Play,
    /// It goes a little back, or ahead.
    Back,
    Ahead,
    Louder,
    Softer,
    Mute,
}

/// The keys of a sound or a video in quick look. ← and → go to the other files there, and Space
/// closes it, as for any other file.
static PLAYER: &[(Chord, QuickLookKey)] = &[
    (c('p', NONE), QuickLookKey::Play),
    (c('m', NONE), QuickLookKey::Mute),
    (k(Key::LeftArrow, SHIFT), QuickLookKey::Back),
    (k(Key::RightArrow, SHIFT), QuickLookKey::Ahead),
    (k(Key::UpArrow, NONE), QuickLookKey::Louder),
    (k(Key::DownArrow, NONE), QuickLookKey::Softer),
];

/// How `os` writes the key of `key` for a sound or a video in quick look.
pub fn player_shortcut(key: QuickLookKey, os: Os) -> String {
    PLAYER
        .iter()
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

/// What `text`, held with `mods`, does while quick look shows on `os`; `None` for any other key,
/// which does nothing then (no key reaches the panes behind it).
pub fn quick_look_key(text: &str, mods: Mods, os: Os) -> Option<QuickLookKey> {
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && mods == Mods::NONE
    {
        let plain = [
            (Key::LeftArrow, QuickLookKey::Previous),
            (Key::RightArrow, QuickLookKey::Next),
            (Key::Escape, QuickLookKey::Close),
            (Key::Return, QuickLookKey::View),
        ];
        if let Some((_, key)) = plain.into_iter().find(|&(key, _)| char::from(key) == c) {
            return Some(key);
        }
    }
    match command_for(text, mods, os) {
        Some(Command::QuickLook) => Some(QuickLookKey::Close),
        Some(Command::View) => Some(QuickLookKey::View),
        _ => bound(PLAYER.iter(), &plain_letter(text), mods),
    }
}

/// Where a key goes in a document that another program draws, in quick look: ↑ ↓ `PageUp`
/// `PageDown` Home End.
pub fn document_turn(text: &str) -> Option<Turn> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    [
        (Key::UpArrow, Turn::Steps(-1)),
        (Key::DownArrow, Turn::Steps(1)),
        (Key::PageUp, Turn::Pages(-1)),
        (Key::PageDown, Turn::Pages(1)),
        (Key::Home, Turn::Start),
        (Key::End, Turn::End),
    ]
    .into_iter()
    .find(|&(key, _)| char::from(key) == c)
    .map(|(_, turn)| turn)
}

/// `text` with a Hangul letter as the one on the same key ([`typed_in_hangul`]).
fn plain_letter(text: &str) -> String {
    text.chars()
        .map(|c| typed_in_hangul(c).unwrap_or(c))
        .collect()
}

/// What a key does in the photo viewer ([`viewer_key`], VIEW-04).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewerKey {
    Previous,
    Next,
    First,
    Last,
    Larger,
    Smaller,
    /// The photo fits the window.
    Fit,
    /// One pixel of the photo for one of the screen.
    Actual,
    /// Along a photo taller than its window, or through its facts.
    Up,
    Down,
    PanLeft,
    PanRight,
    PanUp,
    PanDown,
    TurnRight,
    TurnLeft,
    FullScreen,
    /// The slideshow starts or ends.
    Slideshow,
    /// The facts of the photo show or hide.
    Facts,
    /// Esc: out of the slideshow and the full screen, then out of the window.
    Back,
    /// The window closes at once.
    Close,
}

/// What `text`, held with `mods`, does in the photo viewer on `os`; `None` for any other key, which
/// does nothing there: the viewer has a window of its own, so the panes' keys are not its.
pub fn viewer_key(text: &str, mods: Mods, os: Os) -> Option<ViewerKey> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let (c, held) = pressed(c, mods);
    let c = typed_in_hangul(c).unwrap_or(c);
    let own = if os == Os::MacOs {
        MACOS_VIEWER
    } else {
        WINDOWS_VIEWER
    };
    VIEWER
        .iter()
        .chain(own)
        .find(|(chord, _)| chord.matches(c, held))
        .map(|(_, key)| *key)
}

/// How `os` writes the key of `key` in the photo viewer, the first of them.
pub fn viewer_shortcut(key: ViewerKey, os: Os) -> String {
    let own = if os == Os::MacOs {
        MACOS_VIEWER
    } else {
        WINDOWS_VIEWER
    };
    VIEWER
        .iter()
        .chain(own)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

/// The letter of the viewer's keys, or of quick look's, that is on the same key as the Hangul letter
/// `c`: a Mac types one while its Korean input is on, and neither has anything to type into. The letters are by
/// their numbers: they are keys here, no words.
fn typed_in_hangul(c: char) -> Option<char> {
    match u32::from(c) {
        // Giyeok, and with Shift.
        0x3131 | 0x3132 => Some('r'),
        // Ya.
        0x3151 => Some('i'),
        // E.
        0x3154 => Some('p'),
        // Eu.
        0x3161 => Some('m'),
        _ => None,
    }
}

/// What a key does in the text viewer ([`text_key`], VIEW-06).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextKey {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
    /// Along lines that are longer than the window.
    Left,
    Right,
    /// The line before, or the next one, is picked too.
    PickUp,
    PickDown,
    PickAll,
    Copy,
    Find,
    FindNext,
    FindPrevious,
    GoToLine,
    /// Long lines go on in the next one, or past the edge.
    Wrap,
    Larger,
    Smaller,
    /// The size of the app's text again.
    ActualSize,
    /// The file is read again.
    Reload,
    /// The list of the encodings opens.
    Encodings,
    FullScreen,
    /// Esc: out of the search and the full screen, then out of the window.
    Back,
    /// The window closes at once.
    Close,
}

/// What `text`, held with `mods`, does in the text viewer on `os`; `None` for any other key, which
/// does nothing there. While a field of the viewer has the keys, [`text_field_key`] tells it.
pub fn text_key(text: &str, mods: Mods, os: Os) -> Option<TextKey> {
    bound(text_bindings(os), text, mods)
}

/// What `text`, held with `mods`, does by the table `bindings`.
fn bound<K: Copy + 'static>(
    mut bindings: impl Iterator<Item = &'static (Chord, K)>,
    text: &str,
    mods: Mods,
) -> Option<K> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let (c, held) = pressed(c, mods);
    let found = bindings.find(|(chord, _)| chord.matches(c, held));
    found.map(|(_, key)| *key)
}

/// Whether `text`, held with `mods`, types letters in a field.
fn is_typed(text: &str, mods: Mods) -> bool {
    let alone = !mods.ctrl && !mods.meta;
    alone && !text.chars().any(|c| c.is_control() || is_private_use(c))
}

/// What `text`, held with `mods`, does in the text viewer while a field of it has the keys: not
/// what moves in the field, types a letter there, or copies out of it. Shift+Enter goes to the
/// place before, as Enter goes to the next one.
pub fn text_field_key(text: &str, mods: Mods, os: Os) -> Option<TextKey> {
    if mods == SHIFT && text.chars().eq([char::from(Key::Return)]) {
        return Some(TextKey::FindPrevious);
    }
    if is_typed(text, mods) {
        return None;
    }
    text_key(text, mods, os).filter(|key| {
        !matches!(
            key,
            TextKey::Up
                | TextKey::Down
                | TextKey::First
                | TextKey::Last
                | TextKey::Left
                | TextKey::Right
                | TextKey::PickUp
                | TextKey::PickDown
                | TextKey::PickAll
                | TextKey::Copy
        )
    })
}

/// How `os` writes the key of `key` in the text viewer, the first of them.
pub fn text_shortcut(key: TextKey, os: Os) -> String {
    text_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

fn text_bindings(os: Os) -> impl Iterator<Item = &'static (Chord, TextKey)> {
    let own = if os == Os::MacOs {
        MACOS_TEXT
    } else {
        WINDOWS_TEXT
    };
    TEXT.iter().chain(own)
}

/// What a key does in the window that compares two folders ([`compare_key`], SYNC-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompareKey {
    /// To another row; with `true` those on the way are picked too.
    Move(Way, bool),
    /// The folder folds, or the keys go to the one the row is in; and the other way round.
    Fold,
    Unfold,
    PickAll,
    /// What is picked is copied to that side.
    ToRight,
    ToLeft,
    Delete,
    /// What is picked stays as it is, or goes by the plan again.
    Skip,
    /// The menu of what is picked.
    Menu,
    /// The panes of the main window show the item.
    Show,
    /// The folders are compared again.
    Again,
    Sync,
    /// Esc: stops the comparison under way, or closes the window.
    Back,
    /// The window closes at once.
    Close,
}

/// What `text`, held with `mods`, does on `os` in the window that compares two folders; `None` for any
/// other key, which does nothing there.
pub fn compare_key(text: &str, mods: Mods, os: Os) -> Option<CompareKey> {
    bound(compare_bindings(os), text, mods)
}

/// How `os` writes the key of `key` there, the first of them.
pub fn compare_shortcut(key: CompareKey, os: Os) -> String {
    compare_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

fn compare_bindings(os: Os) -> impl Iterator<Item = &'static (Chord, CompareKey)> {
    let own = if os == Os::MacOs {
        MACOS_COMPARE
    } else {
        WINDOWS_COMPARE
    };
    own.iter().chain(COMPARE)
}

/// What a key does in the window that finds duplicate files ([`dups_key`], DUP-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DupsKey {
    /// To another line.
    Move(dups::Way),
    /// The file is to go, or stays after all.
    Toggle,
    /// What is chosen goes to the trash.
    Trash,
    /// The active pane of the main window shows the file.
    Show,
    /// The menu of the line.
    Menu,
    /// The search begins, once more too.
    Find,
    /// Esc: stops the search under way, or closes the window.
    Back,
    /// The window closes at once.
    Close,
}

/// What `text`, held with `mods`, does on `os` in the window that finds duplicate files; `None` for any
/// other key, which does nothing there.
pub fn dups_key(text: &str, mods: Mods, os: Os) -> Option<DupsKey> {
    bound(dups_bindings(os), text, mods)
}

/// How `os` writes the key of `key` there, the first of them.
pub fn dups_shortcut(key: DupsKey, os: Os) -> String {
    dups_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

fn dups_bindings(os: Os) -> impl Iterator<Item = &'static (Chord, DupsKey)> {
    let own = if os == Os::MacOs {
        MACOS_DUPS
    } else {
        WINDOWS_DUPS
    };
    own.iter().chain(DUPS)
}

/// What a key does in the window that shows what takes the room of a disk ([`usage_key`]). None of
/// them deletes anything: that is for the panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UsageKey {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
    /// Into the folder that is chosen; a file shows in the pane.
    Enter,
    /// Back to the folder that the one that shows is in.
    Leave,
    /// The active pane of the main window shows what is chosen.
    Show,
    /// The menu of what is chosen.
    Menu,
    /// Counts all once more.
    Again,
    /// The window closes, and the count with it.
    Close,
}

/// What `text`, held with `mods`, does on `os` in the window of 디스크 사용량; `None` for any other key,
/// which does nothing there.
pub fn usage_key(text: &str, mods: Mods, os: Os) -> Option<UsageKey> {
    bound(usage_bindings(os), text, mods)
}

/// How `os` writes the key of `key` there, the first of them.
pub fn usage_shortcut(key: UsageKey, os: Os) -> String {
    usage_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

fn usage_bindings(os: Os) -> impl Iterator<Item = &'static (Chord, UsageKey)> {
    let own = if os == Os::MacOs {
        MACOS_USAGE
    } else {
        WINDOWS_USAGE
    };
    own.iter().chain(USAGE)
}

/// What a key of the system's own does in the window that gives many items new names ([`batch_key`],
/// REN); the keys that go round it are those of every dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BatchKey {
    /// The name of the row that the keys are on is written by hand.
    Edit,
}

/// What `text`, held with `mods`, does on `os` in the table of that window; `None` for any other key.
pub fn batch_key(text: &str, mods: Mods, os: Os) -> Option<BatchKey> {
    bound(batch_bindings(os), text, mods)
}

/// How `os` writes the key of `key` there.
pub fn batch_shortcut(key: BatchKey, os: Os) -> String {
    batch_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

/// The same on every system: Enter, which gives an item another name in a list on macOS, gives all of
/// them theirs here.
fn batch_bindings(_os: Os) -> impl Iterator<Item = &'static (Chord, BatchKey)> {
    BATCH.iter()
}

/// What a key does in the PDF viewer ([`pdf_key`], VIEW-05).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PdfKey {
    Up,
    Down,
    /// Along pages that are wider than the window; else to the page before or the next one.
    Left,
    Right,
    ScreenUp,
    ScreenDown,
    PreviousPage,
    NextPage,
    First,
    Last,
    GoToPage,
    Larger,
    Smaller,
    ActualSize,
    FitWidth,
    FitPage,
    /// Two pages beside each other, or one.
    Pairs,
    /// The outline and the small pages show beside the pages, or do not.
    Side,
    PickAll,
    Copy,
    Print,
    Find,
    FindNext,
    FindPrevious,
    /// The file is read again.
    Reload,
    FullScreen,
    /// Esc: out of the search and the full screen, then out of the window.
    Back,
    /// The window closes at once.
    Close,
}

/// What `text`, held with `mods`, does in the PDF viewer on `os`; `None` for any other key, which
/// does nothing there. While a field of the viewer has the keys, [`pdf_field_key`] tells it.
pub fn pdf_key(text: &str, mods: Mods, os: Os) -> Option<PdfKey> {
    bound(pdf_bindings(os), text, mods)
}

/// What `text`, held with `mods`, does in the PDF viewer while a field of it has the keys, as
/// [`text_field_key`] tells it for the text viewer.
pub fn pdf_field_key(text: &str, mods: Mods, os: Os) -> Option<PdfKey> {
    if mods == SHIFT && text.chars().eq([char::from(Key::Return)]) {
        return Some(PdfKey::FindPrevious);
    }
    if is_typed(text, mods) {
        return None;
    }
    pdf_key(text, mods, os).filter(|key| {
        !matches!(
            key,
            PdfKey::Up
                | PdfKey::Down
                | PdfKey::Left
                | PdfKey::Right
                | PdfKey::First
                | PdfKey::Last
                | PdfKey::PickAll
                | PdfKey::Copy
        )
    })
}

/// How `os` writes the key of `key` in the PDF viewer, the first of them.
pub fn pdf_shortcut(key: PdfKey, os: Os) -> String {
    pdf_bindings(os)
        .find(|(_, bound)| *bound == key)
        .map(|(chord, _)| label(*chord, os))
        .unwrap_or_default()
}

fn pdf_bindings(os: Os) -> impl Iterator<Item = &'static (Chord, PdfKey)> {
    let own = if os == Os::MacOs {
        MACOS_PDF
    } else {
        WINDOWS_PDF
    };
    PDF.iter().chain(own)
}

/// The shortcuts of `os`, in the table's order: a command's first one is the one its menu
/// item and tooltip show. Windows and Linux share one table but for the keys of the item
/// menus.
pub fn bindings(os: Os) -> impl Iterator<Item = (Chord, &'static Command)> {
    let (table, menus): (Table, Table) = match os {
        Os::MacOs => (MACOS, &[]),
        Os::Windows => (WINDOWS, WINDOWS_MENUS),
        Os::Other => (WINDOWS, LINUX_MENUS),
    };
    table
        .iter()
        .chain(menus)
        .map(|(chord, command)| (*chord, command))
}

/// How `os` writes the first shortcut of `command` ("Ctrl+Shift+N", "⇧⌘N"); `None` for a
/// command without one there.
pub fn shortcut(command: &Command, os: Os) -> Option<String> {
    bindings(os)
        .find(|(_, bound)| *bound == command)
        .map(|(chord, _)| label(chord, os))
}

/// How `os` writes `chord`: Windows and Linux spell the modifiers out in the order Ctrl, Alt,
/// Shift ("Ctrl+Shift+N"); macOS puts its symbols in the order ⌃⌥⇧⌘ before the key ("⇧⌘N").
pub fn label(chord: Chord, os: Os) -> String {
    let Mods {
        ctrl,
        shift,
        alt,
        meta,
    } = chord.mods;
    let mac = os == Os::MacOs;
    let key = match chord.press {
        Press::Key(key) => key_name(key, mac).to_owned(),
        Press::Char(c) => c.to_uppercase().collect(),
    };
    if mac {
        let symbols = [(meta, "⌃"), (alt, "⌥"), (shift, "⇧"), (ctrl, "⌘")];
        let mut text: String = symbols
            .into_iter()
            .filter_map(|(held, symbol)| held.then_some(symbol))
            .collect();
        text.push_str(&key);
        text
    } else {
        let names = [
            (meta, "Win"),
            (ctrl, "Ctrl"),
            (alt, "Alt"),
            (shift, "Shift"),
        ];
        let mut parts: Vec<&str> = names
            .into_iter()
            .filter_map(|(held, name)| held.then_some(name))
            .collect();
        parts.push(&key);
        parts.join("+")
    }
}

/// The name of a special key on a Mac (`mac`) or elsewhere.
fn key_name(key: Key, mac: bool) -> &'static str {
    let (other, apple) = match key {
        Key::Tab => ("Tab", "⇥"),
        Key::Return => ("Enter", "↩"),
        Key::Backspace => ("Backspace", "⌫"),
        Key::Delete => ("Delete", "⌦"),
        Key::Escape => ("Esc", "⎋"),
        Key::Space => ("Space", "Space"),
        Key::UpArrow => ("↑", "↑"),
        Key::DownArrow => ("↓", "↓"),
        Key::LeftArrow => ("←", "←"),
        Key::RightArrow => ("→", "→"),
        Key::Home => ("Home", "↖"),
        Key::End => ("End", "↘"),
        Key::PageUp => ("PageUp", "⇞"),
        Key::PageDown => ("PageDown", "⇟"),
        Key::Menu => ("Menu", "Menu"),
        Key::F1 => ("F1", "F1"),
        Key::F2 => ("F2", "F2"),
        Key::F3 => ("F3", "F3"),
        Key::F4 => ("F4", "F4"),
        Key::F5 => ("F5", "F5"),
        Key::F6 => ("F6", "F6"),
        Key::F7 => ("F7", "F7"),
        Key::F8 => ("F8", "F8"),
        Key::F9 => ("F9", "F9"),
        Key::F10 => ("F10", "F10"),
        Key::F11 => ("F11", "F11"),
        Key::F12 => ("F12", "F12"),
        _ => ("?", "?"),
    };
    if mac { apple } else { other }
}

impl Chord {
    /// Whether the key event's character `c`, as [`pressed`] gives it, held with exactly
    /// `mods`, is this shortcut.
    fn matches(&self, c: char, mods: Mods) -> bool {
        let key = match self.press {
            Press::Key(key) => char::from(key),
            Press::Char(key) => key,
        };
        self.mods == mods && key == c
    }
}

/// A key event's one character `c`, held with `mods`, as the tables name it: a letter in
/// lowercase whatever Caps Lock does, a punctuation mark as typed without Shift when Shift is
/// held. Backtab, which some backends send for Shift+Tab, is Tab with Shift.
fn pressed(c: char, mods: Mods) -> (char, Mods) {
    if c == char::from(Key::Backtab) {
        let shifted = Mods {
            shift: true,
            ..mods
        };
        return (char::from(Key::Tab), shifted);
    }
    let c = if mods.shift { unshifted(c) } else { c };
    (c.to_ascii_lowercase(), mods)
}

/// The key a shifted punctuation mark or digit of the US layout is on: `.` for `>`.
fn unshifted(c: char) -> char {
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    const PLAIN: &str = "`1234567890-=[]\\;',./";
    SHIFTED
        .chars()
        .position(|shifted| shifted == c)
        .and_then(|i| PLAIN.chars().nth(i))
        .unwrap_or(c)
}

/// Whether `c` is in the Basic Multilingual Plane's private-use area, where Slint puts the
/// arrows, the function keys and the other keys that type nothing.
fn is_private_use(c: char) -> bool {
    ('\u{E000}'..='\u{F8FF}').contains(&c)
}

const NONE: Mods = Mods::NONE;
const SHIFT: Mods = Mods {
    shift: true,
    ..NONE
};
const CTRL: Mods = Mods { ctrl: true, ..NONE };
const CTRL_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    ..NONE
};
const ALT: Mods = Mods { alt: true, ..NONE };
// macOS: Command, Command with Option, and Control.
const CMD: Mods = CTRL;
const CMD_SHIFT: Mods = CTRL_SHIFT;
const CMD_OPT: Mods = Mods {
    ctrl: true,
    alt: true,
    ..NONE
};
const CMD_OPT_SHIFT: Mods = Mods {
    ctrl: true,
    alt: true,
    shift: true,
    ..NONE
};
const CTL: Mods = Mods { meta: true, ..NONE };
const CTL_CMD: Mods = Mods {
    ctrl: true,
    meta: true,
    ..NONE
};
const CTL_SHIFT: Mods = Mods {
    meta: true,
    shift: true,
    ..NONE
};

const fn k(key: Key, mods: Mods) -> Chord {
    Chord {
        press: Press::Key(key),
        mods,
    }
}

const fn c(c: char, mods: Mods) -> Chord {
    Chord {
        press: Press::Char(c),
        mods,
    }
}

use Command as C;

/// A table of shortcuts: each key with its command, a command's first key first.
type Table = &'static [(Chord, Command)];

/// Windows, after File Explorer; and Linux. A command's first key is the one its menu item and
/// tooltip show. The keys of the item menus follow, each system's own (`WINDOWS_MENUS`,
/// `LINUX_MENUS`).
static WINDOWS: &[(Chord, Command)] = &[
    (k(Key::Tab, NONE), C::SwitchPane),
    (k(Key::Tab, SHIFT), C::SwitchPane),
    (k(Key::Tab, CTRL), C::NextTab),
    (k(Key::Tab, CTRL_SHIFT), C::PrevTab),
    (c('t', CTRL), C::NewTab),
    (c('w', CTRL), C::CloseTab),
    (c('t', CTRL_SHIFT), C::ReopenTab),
    // The browsers' and File Explorer's new window; Ctrl+W is 탭 닫기, so the window's close
    // takes Shift too, as the browsers have it.
    (c('n', CTRL), C::NewWindow),
    (c('w', CTRL_SHIFT), C::CloseWindow),
    // The app's end with every window: Ctrl+Q, the quit key of the Linux desktops (GNOME's and
    // KDE's apps). File Explorer has none: its Alt+F4 closes one window, which here keeps only
    // the last.
    (c('q', CTRL), C::Quit),
    // The browsers' keys to move a tab; File Explorer has none.
    (k(Key::PageUp, CTRL_SHIFT), C::MoveTabLeft),
    (k(Key::PageDown, CTRL_SHIFT), C::MoveTabRight),
    (k(Key::Return, NONE), C::Open),
    (k(Key::UpArrow, ALT), C::Up),
    (k(Key::LeftArrow, ALT), C::Back),
    // File Explorer's Back since Windows 7.
    (k(Key::Backspace, NONE), C::Back),
    (k(Key::RightArrow, ALT), C::Forward),
    // File Explorer has no key for its list of recent locations; Alt+↓ opens a drop-down list
    // in Windows, and goes with Alt+← and Alt+→ beside it.
    (k(Key::DownArrow, ALT), C::HistoryMenu),
    // File Explorer has no key for either: its search's 파일 위치 열기 is a menu item, and Total
    // Commander's flat view is Ctrl+B, the folder tree's here.
    (c('b', CTRL_SHIFT), C::FlatView),
    (k(Key::Return, CTRL), C::OpenLocation),
    (c('l', CTRL), C::EditPath),
    (c('d', ALT), C::EditPath),
    (k(Key::F4, NONE), C::EditPath),
    (c('f', CTRL), C::FocusFilter),
    // As in editors: the search everywhere is the find's key with Shift.
    (c('f', CTRL_SHIFT), C::Search),
    (c('e', CTRL), C::FocusFilter),
    (k(Key::F3, NONE), C::FocusFilter),
    (k(Key::F5, NONE), C::Refresh),
    (c('r', CTRL), C::Refresh),
    (k(Key::UpArrow, NONE), C::CursorUp),
    (k(Key::UpArrow, SHIFT), C::CursorUp),
    (k(Key::DownArrow, NONE), C::CursorDown),
    (k(Key::DownArrow, SHIFT), C::CursorDown),
    (k(Key::LeftArrow, NONE), C::CursorLeft),
    (k(Key::LeftArrow, SHIFT), C::CursorLeft),
    (k(Key::RightArrow, NONE), C::CursorRight),
    (k(Key::RightArrow, SHIFT), C::CursorRight),
    (k(Key::Home, NONE), C::CursorHome),
    (k(Key::Home, SHIFT), C::CursorHome),
    (k(Key::End, NONE), C::CursorEnd),
    (k(Key::End, SHIFT), C::CursorEnd),
    (k(Key::PageUp, NONE), C::PageUp),
    (k(Key::PageUp, SHIFT), C::PageUp),
    (k(Key::PageDown, NONE), C::PageDown),
    (k(Key::PageDown, SHIFT), C::PageDown),
    // File Explorer's keys that move the cursor and leave the selection as it is (Ctrl+Space
    // then selects).
    (k(Key::UpArrow, CTRL), C::CursorUp),
    (k(Key::DownArrow, CTRL), C::CursorDown),
    (k(Key::LeftArrow, CTRL), C::CursorLeft),
    (k(Key::RightArrow, CTRL), C::CursorRight),
    (k(Key::Home, CTRL), C::CursorHome),
    (k(Key::End, CTRL), C::CursorEnd),
    (k(Key::Space, CTRL), C::ToggleSelect),
    (c('a', CTRL), C::SelectAll),
    (k(Key::Escape, NONE), C::ClearSelection),
    // File Explorer has the selection tools without keys: GNOME Files' Invert Selection and
    // Select Items Matching, and that key with Shift for the files like the cursor's.
    (c('i', CTRL_SHIFT), C::InvertSelection),
    (c('s', CTRL), C::SelectPattern),
    (c('s', CTRL_SHIFT), C::SelectSameExtension),
    (k(Key::F2, NONE), C::Rename),
    (c('n', CTRL_SHIFT), C::NewFolder),
    (k(Key::Delete, NONE), C::Trash),
    (c('d', CTRL), C::Trash),
    (k(Key::Delete, SHIFT), C::DeletePermanently),
    (k(Key::F7, NONE), C::CopyTo),
    (k(Key::F8, NONE), C::MoveTo),
    // File Explorer has no key for 압축 풀기, and Ctrl+Shift+E, as in extract, shows the folder in
    // its tree: X as in the tar command's letter.
    (c('x', CTRL_SHIFT), C::Unpack),
    // File Explorer has none for 압축 either: Total Commander's.
    (k(Key::F5, ALT), C::Pack),
    // File Explorer has no labels: the numbers of the seven colors, as photo programs have them, 0 for
    // none and the next one for the tags.
    (c('1', CTRL), C::GiveLabel(Label::Red)),
    (c('2', CTRL), C::GiveLabel(Label::Orange)),
    (c('3', CTRL), C::GiveLabel(Label::Yellow)),
    (c('4', CTRL), C::GiveLabel(Label::Green)),
    (c('5', CTRL), C::GiveLabel(Label::Blue)),
    (c('6', CTRL), C::GiveLabel(Label::Purple)),
    (c('7', CTRL), C::GiveLabel(Label::Gray)),
    (c('0', CTRL), C::TakeLabelOff),
    (c('8', CTRL), C::EditTags),
    (c('z', CTRL), C::Undo),
    (c('y', CTRL), C::Redo),
    (c('z', CTRL_SHIFT), C::Redo),
    (c('c', CTRL), C::Copy),
    (c('x', CTRL), C::Cut),
    (c('v', CTRL), C::Paste),
    (c('c', CTRL_SHIFT), C::CopyPath),
    (k(Key::Return, ALT), C::Properties),
    (c('h', CTRL), C::ToggleHidden),
    // File Explorer's views: 2 large icons, 3 medium, 4 small, 5 list, 6 details (1 extra large,
    // 7 tiles and 8 content are views this app has not).
    (c('2', CTRL_SHIFT), C::ViewLargeIcons),
    (c('3', CTRL_SHIFT), C::ViewMediumIcons),
    (c('4', CTRL_SHIFT), C::ViewSmallIcons),
    (c('5', CTRL_SHIFT), C::ViewList),
    (c('6', CTRL_SHIFT), C::ViewDetails),
    // File Explorer's Size all columns to fit: Ctrl with the keypad's +, or a layout's own +
    // key; on the US layout's main keys (the Korean keyboard's too) + is Shift+=, which the
    // label names first.
    (c('=', CTRL_SHIFT), C::FitColumns),
    (c('+', CTRL), C::FitColumns),
    (k(Key::F10, NONE), C::ViewMenu),
    // The keys of the item menus (Shift+F10, the menu key) are each system's own:
    // `WINDOWS_MENUS`, `LINUX_MENUS`.
    // File Explorer has no key for a terminal; Dolphin's 터미널 열기 is Shift+F4, a key File
    // Explorer does not use (F4 alone is its address bar's).
    (k(Key::F4, SHIFT), C::OpenTerminal),
    // Finder's Quick Look; File Explorer's Space selects the cursor's row, which Ctrl+Space
    // does here. While a name is being typed, Space types (`pane_command`).
    (k(Key::Space, NONE), C::QuickLook),
    // Other file managers of two panes view a file on F3, which File Explorer has for its search.
    (k(Key::F3, SHIFT), C::View),
    (c('p', ALT), C::TogglePreview),
    (c('b', CTRL), C::ToggleTree),
    (k(Key::F6, NONE), C::FocusTree),
    (k(Key::F9, NONE), C::SameFolderInOther),
    (k(Key::F9, SHIFT), C::SyncNavigation),
    (k(Key::F9, CTRL), C::CompareFolders),
    (k(Key::F9, CTRL_SHIFT), C::FindDups),
    (k(Key::F12, NONE), C::ToggleDualPane),
    (k(Key::F12, SHIFT), C::ToggleSplit),
    (c('u', CTRL), C::SwapPanes),
];

/// The keys of the item menus on Windows, after File Explorer of Windows 11: the menu key shows
/// the app's menu, which ends with Windows' own (더 많은 옵션 표시); Shift+F10 shows Windows'
/// own at once, as File Explorer's does. The menu key first, which the app's menu stands for.
static WINDOWS_MENUS: &[(Chord, Command)] = &[
    (k(Key::Menu, NONE), C::ContextMenu),
    (k(Key::F10, SHIFT), C::SystemMenu),
];

/// The keys of the item menu on Linux, which has no menu of the system's: both show the app's,
/// Shift+F10 first.
static LINUX_MENUS: &[(Chord, Command)] = &[
    (k(Key::F10, SHIFT), C::ContextMenu),
    (k(Key::Menu, NONE), C::ContextMenu),
];

/// The job panel's own keys on Windows and Linux: Ctrl+Shift with ↑ and ↓ move the job that
/// waits one place along the queue, as Ctrl+Shift with `PageUp` and `PageDown` move a tab
/// along its strip. File Explorer has no queue to order; the keys are neither in the list of
/// its keys this file's tests keep nor in the table above, and they are not Ctrl+Alt.
static WINDOWS_PANEL: &[(Chord, PanelKey)] = &[
    (k(Key::UpArrow, CTRL_SHIFT), PanelKey::MoveUp),
    (k(Key::DownArrow, CTRL_SHIFT), PanelKey::MoveDown),
];

/// The job panel's own keys on macOS: ⇧⌘ with ↑ and ↓, as ⇧⌘ with ← and → move a tab. Finder
/// has ⌘↑ and ⌘↓ (the enclosing folder, open) and macOS ⌃ with the arrows (Mission Control);
/// ⇧⌘↑ and ⇧⌘↓ are in neither list of the keys this file's tests keep for them, nor in the
/// table below. Not tried on a Mac yet (`docs/ux/keyboard.md` lists it to check).
static MACOS_PANEL: &[(Chord, PanelKey)] = &[
    (k(Key::UpArrow, CMD_SHIFT), PanelKey::MoveUp),
    (k(Key::DownArrow, CMD_SHIFT), PanelKey::MoveDown),
];

/// macOS, after Finder. A command's first key is the one its menu item and tooltip show.
static MACOS: &[(Chord, Command)] = &[
    (k(Key::Tab, NONE), C::SwitchPane),
    (k(Key::Tab, SHIFT), C::SwitchPane),
    (k(Key::Tab, CTL), C::NextTab),
    (c(']', CMD_SHIFT), C::NextTab),
    (k(Key::Tab, CTL_SHIFT), C::PrevTab),
    (c('[', CMD_SHIFT), C::PrevTab),
    (c('t', CMD), C::NewTab),
    (c('w', CMD), C::CloseTab),
    (c('t', CMD_SHIFT), C::ReopenTab),
    // Finder's new window; ⌘W is 탭 닫기, so the window's close is ⇧⌘W, as Safari's.
    (c('n', CMD), C::NewWindow),
    (c('w', CMD_SHIFT), C::CloseWindow),
    // 끝내기 has no key here: ⌘Q is the app menu's 종료, which AppKit takes before the window
    // sees the key, and which does the same (`controller::app_menu`).
    // Finder has no keys to move a tab. The browsers' ⌃⇧⇞ and ⌃⇧⇟ are fn⌃⇧↑ and fn⌃⇧↓ on a
    // Mac keyboard, which macOS 15 takes to arrange windows; ⇧⌘← and ⇧⌘→ are free, on every
    // layout, and a text field that has the keys keeps them for selecting.
    (k(Key::LeftArrow, CMD_SHIFT), C::MoveTabLeft),
    (k(Key::RightArrow, CMD_SHIFT), C::MoveTabRight),
    (k(Key::DownArrow, CMD), C::Open),
    (c('o', CMD), C::Open),
    (k(Key::UpArrow, CMD), C::Up),
    (c('[', CMD), C::Back),
    (c(']', CMD), C::Forward),
    // The browsers' Back and Forward too: arrows, which every keyboard layout has where they
    // are. A text field that has the keys keeps them for its own line start and end.
    (k(Key::LeftArrow, CMD), C::Back),
    (k(Key::RightArrow, CMD), C::Forward),
    // Finder lists its history only from a long press on its buttons, with no key; ⌘↓ is its
    // 열기, so ⌥⌘↓, which neither Finder nor macOS takes.
    (k(Key::DownArrow, CMD_OPT), C::HistoryMenu),
    // Finder has no flat view, and its ⌘R (show the original, the enclosing folder in a search)
    // is 새로 고침 here.
    (c('b', CMD_SHIFT), C::FlatView),
    (k(Key::Return, CMD), C::OpenLocation),
    (c('g', CMD_SHIFT), C::EditPath),
    (c('f', CMD), C::FocusFilter),
    // Finder's key for its search field; ⇧⌘F is its 최근 사용.
    (c('f', CMD_OPT), C::Search),
    (c('r', CMD), C::Refresh),
    (k(Key::UpArrow, NONE), C::CursorUp),
    (k(Key::UpArrow, SHIFT), C::CursorUp),
    (k(Key::DownArrow, NONE), C::CursorDown),
    (k(Key::DownArrow, SHIFT), C::CursorDown),
    (k(Key::Home, NONE), C::CursorHome),
    (k(Key::Home, SHIFT), C::CursorHome),
    (k(Key::End, NONE), C::CursorEnd),
    (k(Key::End, SHIFT), C::CursorEnd),
    (k(Key::PageUp, NONE), C::PageUp),
    (k(Key::PageUp, SHIFT), C::PageUp),
    (k(Key::PageDown, NONE), C::PageDown),
    (k(Key::PageDown, SHIFT), C::PageDown),
    (k(Key::LeftArrow, NONE), C::CursorLeft),
    (k(Key::LeftArrow, SHIFT), C::CursorLeft),
    (k(Key::RightArrow, NONE), C::CursorRight),
    (k(Key::RightArrow, SHIFT), C::CursorRight),
    (c('a', CMD), C::SelectAll),
    (k(Key::Escape, NONE), C::ClearSelection),
    (c('a', CMD_OPT), C::ClearSelection),
    // Finder has no selection tools beyond these. ⌥⇧⌘A goes with ⌘A (all) and ⌥⌘A (none);
    // ⇧⌘I, ⌥⌘I and ⌃⌘I are Finder's (iCloud Drive, the inspector, the summary). ⌘S and ⇧⌘S
    // are free in Finder, which saves nothing.
    (c('a', CMD_OPT_SHIFT), C::InvertSelection),
    (c('s', CMD), C::SelectPattern),
    (c('s', CMD_SHIFT), C::SelectSameExtension),
    (k(Key::Return, NONE), C::Rename),
    (c('n', CMD_SHIFT), C::NewFolder),
    // The Mac's delete key is Backspace; fn+delete is Delete.
    (k(Key::Backspace, CMD), C::Trash),
    (k(Key::Delete, CMD), C::Trash),
    (k(Key::Backspace, CMD_OPT), C::DeletePermanently),
    (k(Key::Delete, CMD_OPT), C::DeletePermanently),
    // Finder's 휴지통 비우기…, which asks first there too.
    (k(Key::Backspace, CMD_SHIFT), C::EmptyTrash),
    (k(Key::Delete, CMD_SHIFT), C::EmptyTrash),
    // Finder gives its tags with ⌃1 to ⌃7 and takes them off with ⌃0. Its order of the colors is
    // another one, and its tags are its own (docs/ux/keyboard.md).
    (c('1', CTL), C::GiveLabel(Label::Red)),
    (c('2', CTL), C::GiveLabel(Label::Orange)),
    (c('3', CTL), C::GiveLabel(Label::Yellow)),
    (c('4', CTL), C::GiveLabel(Label::Green)),
    (c('5', CTL), C::GiveLabel(Label::Blue)),
    (c('6', CTL), C::GiveLabel(Label::Purple)),
    (c('7', CTL), C::GiveLabel(Label::Gray)),
    (c('0', CTL), C::TakeLabelOff),
    (c('8', CTL), C::EditTags),
    (k(Key::F7, NONE), C::CopyTo),
    (k(Key::F8, NONE), C::MoveTo),
    // Finder unpacks with its 열기, which shows the inside here.
    (c('x', CMD_SHIFT), C::Unpack),
    // Finder has no key for 압축: Total Commander's, as F7 and F8 are.
    (k(Key::F5, ALT), C::Pack),
    (c('z', CMD), C::Undo),
    (c('z', CMD_SHIFT), C::Redo),
    (c('c', CMD), C::Copy),
    (c('v', CMD), C::Paste),
    (c('v', CMD_OPT), C::PasteMove),
    (c('c', CMD_OPT), C::CopyPath),
    (c('i', CMD), C::Properties),
    (c('.', CMD_SHIFT), C::ToggleHidden),
    // Finder's ⌘1 as Icons, ⌘2 as List (its list has columns, as 자세히 has) and ⌘3 as Columns
    // (names in columns, as 목록 shows them, without the levels of folders).
    (c('1', CMD), C::ViewMediumIcons),
    (c('2', CMD), C::ViewDetails),
    (c('3', CMD), C::ViewList),
    // Finder has no key to fit the columns. ⌘= and ⌘- zoom in many apps, ⌥⌘= is Accessibility
    // Zoom's; ⌃⌘= neither Finder nor macOS takes. A layout whose = needs Shift has + on a key of
    // its own (German): ⌃⌘+ there.
    (c('=', CTL_CMD), C::FitColumns),
    (c('+', CTL_CMD), C::FitColumns),
    (c('j', CMD), C::ViewMenu),
    // Finder's Quick Look: Space (which types while a name is being typed, `pane_command`), and
    // ⌘Y.
    (k(Key::Space, NONE), C::QuickLook),
    (c('y', CMD), C::QuickLook),
    // Finder shows the items chosen on the whole screen with ⌥Space. Option makes the space one
    // that does not break.
    (k(Key::Space, ALT), C::View),
    (c('\u{a0}', ALT), C::View),
    (c('p', CMD_SHIFT), C::TogglePreview),
    // AppKit's Show/Hide Sidebar, then Finder's own.
    (c('s', CTL_CMD), C::ToggleTree),
    (c('s', CMD_OPT), C::ToggleTree),
    (k(Key::F6, NONE), C::FocusTree),
    (k(Key::F9, NONE), C::SameFolderInOther),
    (k(Key::F9, SHIFT), C::SyncNavigation),
    (k(Key::F9, CMD), C::CompareFolders),
    (k(Key::F9, CMD_SHIFT), C::FindDups),
    (k(Key::F12, NONE), C::ToggleDualPane),
    (k(Key::F12, SHIFT), C::ToggleSplit),
    (c('u', CMD), C::SwapPanes),
    // Finder has no key for a terminal: the same key as on Windows.
    (k(Key::F4, SHIFT), C::OpenTerminal),
    // macOS has no key for the item menu; ⌃↩ goes with the ⌃-click that opens it, and neither
    // Finder nor macOS takes it.
    (k(Key::Return, CTL), C::ContextMenu),
    // Finder's 이동 ▸ 컴퓨터.
    (c('c', CMD_SHIFT), C::GoComputer),
];

/// The photo viewer's keys on every system. The arrows go through the photos; with Shift they move
/// one that is larger than the window.
static VIEWER: &[(Chord, ViewerKey)] = &[
    (k(Key::LeftArrow, NONE), ViewerKey::Previous),
    (k(Key::PageUp, NONE), ViewerKey::Previous),
    (k(Key::Backspace, NONE), ViewerKey::Previous),
    (k(Key::RightArrow, NONE), ViewerKey::Next),
    (k(Key::PageDown, NONE), ViewerKey::Next),
    (k(Key::Home, NONE), ViewerKey::First),
    (k(Key::End, NONE), ViewerKey::Last),
    // The keypad's + and a layout's own; then the + over the = of the US layout.
    (c('+', NONE), ViewerKey::Larger),
    (c('=', NONE), ViewerKey::Larger),
    (c('=', SHIFT), ViewerKey::Larger),
    (c('-', NONE), ViewerKey::Smaller),
    (c('0', NONE), ViewerKey::Fit),
    (c('1', NONE), ViewerKey::Actual),
    (k(Key::UpArrow, NONE), ViewerKey::Up),
    (k(Key::DownArrow, NONE), ViewerKey::Down),
    (k(Key::LeftArrow, SHIFT), ViewerKey::PanLeft),
    (k(Key::RightArrow, SHIFT), ViewerKey::PanRight),
    (k(Key::UpArrow, SHIFT), ViewerKey::PanUp),
    (k(Key::DownArrow, SHIFT), ViewerKey::PanDown),
    (c('r', NONE), ViewerKey::TurnRight),
    (c('r', SHIFT), ViewerKey::TurnLeft),
    (k(Key::Space, NONE), ViewerKey::Slideshow),
    (c('i', NONE), ViewerKey::Facts),
    (k(Key::Escape, NONE), ViewerKey::Back),
];

/// The photo viewer's other keys on Windows and Linux: those of Windows' own Photos and of the
/// browsers, and Ctrl with the keys that zoom.
static WINDOWS_VIEWER: &[(Chord, ViewerKey)] = &[
    (k(Key::F11, NONE), ViewerKey::FullScreen),
    (k(Key::F5, NONE), ViewerKey::Slideshow),
    (k(Key::Return, ALT), ViewerKey::Facts),
    (c('+', CTRL), ViewerKey::Larger),
    (c('=', CTRL), ViewerKey::Larger),
    (c('=', CTRL_SHIFT), ViewerKey::Larger),
    (c('-', CTRL), ViewerKey::Smaller),
    (c('0', CTRL), ViewerKey::Fit),
    (c('1', CTRL), ViewerKey::Actual),
    (c('r', CTRL), ViewerKey::TurnRight),
    (c('w', CTRL), ViewerKey::Close),
];

/// The photo viewer's other keys on macOS: Preview's (⌘+, ⌘-, ⌘0 for the actual size, ⌘9 to fit,
/// ⌘R and ⌘L to turn, ⌘I) and the system's for the full screen.
static MACOS_VIEWER: &[(Chord, ViewerKey)] = &[
    (c('f', CTL_CMD), ViewerKey::FullScreen),
    (c('+', CMD), ViewerKey::Larger),
    (c('=', CMD), ViewerKey::Larger),
    (c('=', CMD_SHIFT), ViewerKey::Larger),
    (c('-', CMD), ViewerKey::Smaller),
    (c('0', CMD), ViewerKey::Actual),
    (c('9', CMD), ViewerKey::Fit),
    (c('r', CMD), ViewerKey::TurnRight),
    (c('l', CMD), ViewerKey::TurnLeft),
    (c('i', CMD), ViewerKey::Facts),
    (c('w', CMD), ViewerKey::Close),
];

/// The text viewer's keys on every system.
static TEXT: &[(Chord, TextKey)] = &[
    (k(Key::UpArrow, NONE), TextKey::Up),
    (k(Key::DownArrow, NONE), TextKey::Down),
    (k(Key::PageUp, NONE), TextKey::PageUp),
    (k(Key::Space, SHIFT), TextKey::PageUp),
    (k(Key::PageDown, NONE), TextKey::PageDown),
    (k(Key::Space, NONE), TextKey::PageDown),
    (k(Key::Home, NONE), TextKey::First),
    (k(Key::End, NONE), TextKey::Last),
    (k(Key::LeftArrow, NONE), TextKey::Left),
    (k(Key::RightArrow, NONE), TextKey::Right),
    (k(Key::UpArrow, SHIFT), TextKey::PickUp),
    (k(Key::DownArrow, SHIFT), TextKey::PickDown),
    (k(Key::Escape, NONE), TextKey::Back),
];

/// The text viewer's other keys on Windows and Linux: Notepad's and the browsers'.
static WINDOWS_TEXT: &[(Chord, TextKey)] = &[
    (k(Key::Home, CTRL), TextKey::First),
    (k(Key::End, CTRL), TextKey::Last),
    (c('a', CTRL), TextKey::PickAll),
    (c('c', CTRL), TextKey::Copy),
    (k(Key::Insert, CTRL), TextKey::Copy),
    (c('f', CTRL), TextKey::Find),
    (k(Key::F3, NONE), TextKey::FindNext),
    (k(Key::F3, SHIFT), TextKey::FindPrevious),
    (c('g', CTRL), TextKey::GoToLine),
    (c('z', ALT), TextKey::Wrap),
    (c('+', CTRL), TextKey::Larger),
    (c('=', CTRL), TextKey::Larger),
    (c('=', CTRL_SHIFT), TextKey::Larger),
    (c('-', CTRL), TextKey::Smaller),
    (c('0', CTRL), TextKey::ActualSize),
    (k(Key::F5, NONE), TextKey::Reload),
    (c('e', CTRL), TextKey::Encodings),
    (k(Key::F11, NONE), TextKey::FullScreen),
    (c('w', CTRL), TextKey::Close),
];

/// The text viewer's other keys on macOS: those of `TextEdit` and of Safari. ⌥Z types a letter
/// there, which is how it comes on the US layout.
static MACOS_TEXT: &[(Chord, TextKey)] = &[
    (k(Key::UpArrow, CMD), TextKey::First),
    (k(Key::DownArrow, CMD), TextKey::Last),
    (c('a', CMD), TextKey::PickAll),
    (c('c', CMD), TextKey::Copy),
    (c('f', CMD), TextKey::Find),
    (c('g', CMD), TextKey::FindNext),
    (c('g', CMD_SHIFT), TextKey::FindPrevious),
    (c('l', CMD), TextKey::GoToLine),
    (c('z', ALT), TextKey::Wrap),
    (c('\u{3a9}', ALT), TextKey::Wrap),
    (c('+', CMD), TextKey::Larger),
    (c('=', CMD), TextKey::Larger),
    (c('=', CMD_SHIFT), TextKey::Larger),
    (c('-', CMD), TextKey::Smaller),
    (c('0', CMD), TextKey::ActualSize),
    (c('r', CMD), TextKey::Reload),
    (c('e', CMD), TextKey::Encodings),
    (c('f', CTL_CMD), TextKey::FullScreen),
    (c('w', CMD), TextKey::Close),
];

/// The keys of the window that compares two folders, on every system. The arrows are those of a tree.
static COMPARE: &[(Chord, CompareKey)] = &[
    (k(Key::UpArrow, NONE), CompareKey::Move(Way::Up, false)),
    (k(Key::DownArrow, NONE), CompareKey::Move(Way::Down, false)),
    (k(Key::PageUp, NONE), CompareKey::Move(Way::PageUp, false)),
    (
        k(Key::PageDown, NONE),
        CompareKey::Move(Way::PageDown, false),
    ),
    (k(Key::Home, NONE), CompareKey::Move(Way::Top, false)),
    (k(Key::End, NONE), CompareKey::Move(Way::Bottom, false)),
    (k(Key::UpArrow, SHIFT), CompareKey::Move(Way::Up, true)),
    (k(Key::DownArrow, SHIFT), CompareKey::Move(Way::Down, true)),
    (k(Key::PageUp, SHIFT), CompareKey::Move(Way::PageUp, true)),
    (
        k(Key::PageDown, SHIFT),
        CompareKey::Move(Way::PageDown, true),
    ),
    (k(Key::Home, SHIFT), CompareKey::Move(Way::Top, true)),
    (k(Key::End, SHIFT), CompareKey::Move(Way::Bottom, true)),
    (k(Key::LeftArrow, NONE), CompareKey::Fold),
    (k(Key::RightArrow, NONE), CompareKey::Unfold),
    (k(Key::Space, NONE), CompareKey::Skip),
    (k(Key::Delete, NONE), CompareKey::Delete),
    (k(Key::Menu, NONE), CompareKey::Menu),
    (k(Key::Escape, NONE), CompareKey::Back),
];

/// Its other keys on Windows and Linux.
static WINDOWS_COMPARE: &[(Chord, CompareKey)] = &[
    (k(Key::RightArrow, CTRL), CompareKey::ToRight),
    (k(Key::LeftArrow, CTRL), CompareKey::ToLeft),
    (c('a', CTRL), CompareKey::PickAll),
    (k(Key::F10, SHIFT), CompareKey::Menu),
    (k(Key::Return, NONE), CompareKey::Show),
    (k(Key::F5, NONE), CompareKey::Again),
    (k(Key::Return, CTRL), CompareKey::Sync),
    (c('w', CTRL), CompareKey::Close),
];

/// Its other keys on macOS, those of the lists there.
static MACOS_COMPARE: &[(Chord, CompareKey)] = &[
    (k(Key::RightArrow, CMD), CompareKey::ToRight),
    (k(Key::LeftArrow, CMD), CompareKey::ToLeft),
    (k(Key::Backspace, CMD), CompareKey::Delete),
    (c('a', CMD), CompareKey::PickAll),
    (k(Key::Return, CTL), CompareKey::Menu),
    (k(Key::Return, NONE), CompareKey::Show),
    (c('r', CMD), CompareKey::Again),
    (k(Key::Return, CMD), CompareKey::Sync),
    (c('w', CMD), CompareKey::Close),
];

/// The keys of the window that finds duplicate files, on every system.
static DUPS: &[(Chord, DupsKey)] = &[
    (k(Key::UpArrow, NONE), DupsKey::Move(dups::Way::Up)),
    (k(Key::DownArrow, NONE), DupsKey::Move(dups::Way::Down)),
    (k(Key::PageUp, NONE), DupsKey::Move(dups::Way::PageUp)),
    (k(Key::PageDown, NONE), DupsKey::Move(dups::Way::PageDown)),
    (k(Key::Home, NONE), DupsKey::Move(dups::Way::Top)),
    (k(Key::End, NONE), DupsKey::Move(dups::Way::Bottom)),
    (k(Key::Space, NONE), DupsKey::Toggle),
    (k(Key::Delete, NONE), DupsKey::Trash),
    (k(Key::Return, NONE), DupsKey::Show),
    (k(Key::Menu, NONE), DupsKey::Menu),
    (k(Key::Escape, NONE), DupsKey::Back),
];

/// Its other keys on Windows and Linux.
static WINDOWS_DUPS: &[(Chord, DupsKey)] = &[
    (k(Key::UpArrow, CTRL), DupsKey::Move(dups::Way::GroupBefore)),
    (
        k(Key::DownArrow, CTRL),
        DupsKey::Move(dups::Way::GroupAfter),
    ),
    (k(Key::F10, SHIFT), DupsKey::Menu),
    (k(Key::F5, NONE), DupsKey::Find),
    (c('w', CTRL), DupsKey::Close),
];

/// Its other keys on macOS, those of the lists there.
static MACOS_DUPS: &[(Chord, DupsKey)] = &[
    (k(Key::UpArrow, CMD), DupsKey::Move(dups::Way::GroupBefore)),
    (k(Key::DownArrow, CMD), DupsKey::Move(dups::Way::GroupAfter)),
    (k(Key::Backspace, CMD), DupsKey::Trash),
    (k(Key::Return, CTL), DupsKey::Menu),
    (c('r', CMD), DupsKey::Find),
    (c('w', CMD), DupsKey::Close),
];

/// The keys of the window of 디스크 사용량, on every system.
static USAGE: &[(Chord, UsageKey)] = &[
    (k(Key::UpArrow, NONE), UsageKey::Up),
    (k(Key::DownArrow, NONE), UsageKey::Down),
    (k(Key::PageUp, NONE), UsageKey::PageUp),
    (k(Key::PageDown, NONE), UsageKey::PageDown),
    (k(Key::Home, NONE), UsageKey::First),
    (k(Key::End, NONE), UsageKey::Last),
    (k(Key::Return, NONE), UsageKey::Enter),
    (k(Key::Backspace, NONE), UsageKey::Leave),
    (k(Key::Menu, NONE), UsageKey::Menu),
    (k(Key::Escape, NONE), UsageKey::Close),
];

/// Its other keys on Windows and Linux: the folder above as in the lists.
static WINDOWS_USAGE: &[(Chord, UsageKey)] = &[
    (k(Key::UpArrow, ALT), UsageKey::Leave),
    (k(Key::Return, CTRL), UsageKey::Show),
    (k(Key::F10, SHIFT), UsageKey::Menu),
    (k(Key::F5, NONE), UsageKey::Again),
    (c('w', CTRL), UsageKey::Close),
];

/// Its other keys on macOS, those of the lists there.
static MACOS_USAGE: &[(Chord, UsageKey)] = &[
    (k(Key::UpArrow, CMD), UsageKey::Leave),
    (k(Key::Return, CMD), UsageKey::Show),
    (k(Key::Return, CTL), UsageKey::Menu),
    (c('r', CMD), UsageKey::Again),
    (c('w', CMD), UsageKey::Close),
];

/// The keys of the table of new names.
static BATCH: &[(Chord, BatchKey)] = &[(k(Key::F2, NONE), BatchKey::Edit)];

/// The PDF viewer's keys on every system.
static PDF: &[(Chord, PdfKey)] = &[
    (k(Key::UpArrow, NONE), PdfKey::Up),
    (k(Key::DownArrow, NONE), PdfKey::Down),
    (k(Key::LeftArrow, NONE), PdfKey::Left),
    (k(Key::RightArrow, NONE), PdfKey::Right),
    (k(Key::PageUp, NONE), PdfKey::ScreenUp),
    (k(Key::Space, SHIFT), PdfKey::ScreenUp),
    (k(Key::PageDown, NONE), PdfKey::ScreenDown),
    (k(Key::Space, NONE), PdfKey::ScreenDown),
    (k(Key::Home, NONE), PdfKey::First),
    (k(Key::End, NONE), PdfKey::Last),
    (k(Key::Escape, NONE), PdfKey::Back),
];

/// The PDF viewer's other keys on Windows and Linux: Adobe Reader's and the browsers'.
static WINDOWS_PDF: &[(Chord, PdfKey)] = &[
    (k(Key::PageUp, CTRL), PdfKey::PreviousPage),
    (k(Key::PageDown, CTRL), PdfKey::NextPage),
    (k(Key::Home, CTRL), PdfKey::First),
    (k(Key::End, CTRL), PdfKey::Last),
    (c('g', CTRL), PdfKey::GoToPage),
    (c('+', CTRL), PdfKey::Larger),
    (c('=', CTRL), PdfKey::Larger),
    (c('=', CTRL_SHIFT), PdfKey::Larger),
    (c('-', CTRL), PdfKey::Smaller),
    (c('0', CTRL), PdfKey::FitPage),
    (c('1', CTRL), PdfKey::ActualSize),
    (c('2', CTRL), PdfKey::FitWidth),
    (c('3', CTRL), PdfKey::Pairs),
    (k(Key::F4, NONE), PdfKey::Side),
    (c('a', CTRL), PdfKey::PickAll),
    (c('c', CTRL), PdfKey::Copy),
    (k(Key::Insert, CTRL), PdfKey::Copy),
    (c('p', CTRL), PdfKey::Print),
    (c('f', CTRL), PdfKey::Find),
    (k(Key::F3, NONE), PdfKey::FindNext),
    (k(Key::F3, SHIFT), PdfKey::FindPrevious),
    (k(Key::F5, NONE), PdfKey::Reload),
    (k(Key::F11, NONE), PdfKey::FullScreen),
    (c('w', CTRL), PdfKey::Close),
];

/// The PDF viewer's other keys on macOS: those of the text viewer there, with those above for the
/// size of the pages.
static MACOS_PDF: &[(Chord, PdfKey)] = &[
    (k(Key::PageUp, CMD), PdfKey::PreviousPage),
    (k(Key::PageDown, CMD), PdfKey::NextPage),
    (k(Key::UpArrow, CMD), PdfKey::First),
    (k(Key::DownArrow, CMD), PdfKey::Last),
    (c('l', CMD), PdfKey::GoToPage),
    (c('+', CMD), PdfKey::Larger),
    (c('=', CMD), PdfKey::Larger),
    (c('=', CMD_SHIFT), PdfKey::Larger),
    (c('-', CMD), PdfKey::Smaller),
    (c('0', CMD), PdfKey::FitPage),
    (c('1', CMD), PdfKey::ActualSize),
    (c('2', CMD), PdfKey::FitWidth),
    (c('3', CMD), PdfKey::Pairs),
    (c('t', CMD_OPT), PdfKey::Side),
    (c('a', CMD), PdfKey::PickAll),
    (c('c', CMD), PdfKey::Copy),
    (c('p', CMD), PdfKey::Print),
    (c('f', CMD), PdfKey::Find),
    (c('g', CMD), PdfKey::FindNext),
    (c('g', CMD_SHIFT), PdfKey::FindPrevious),
    (c('r', CMD), PdfKey::Reload),
    (c('f', CTL_CMD), PdfKey::FullScreen),
    (c('w', CMD), PdfKey::Close),
];

#[cfg(test)]
mod tests {
    use super::*;
    use Command as C;

    const NONE: Mods = Mods::NONE;
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const SHIFT: Mods = Mods {
        shift: true,
        ..NONE
    };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const META: Mods = Mods { meta: true, ..NONE };
    const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        shift: true,
        ..NONE
    };
    const CTRL_ALT: Mods = Mods {
        ctrl: true,
        alt: true,
        ..NONE
    };
    // On macOS Slint reports Command as `ctrl`, Option as `alt` and Control as `meta`.
    const CMD: Mods = CTRL;
    const CMD_SHIFT: Mods = CTRL_SHIFT;
    const CMD_OPT: Mods = CTRL_ALT;
    const CMD_OPT_SHIFT: Mods = Mods {
        shift: true,
        ..CTRL_ALT
    };
    const CTL: Mods = META;
    const CTL_SHIFT: Mods = Mods {
        meta: true,
        shift: true,
        ..NONE
    };
    const CTL_CMD: Mods = Mods { meta: true, ..CMD };

    fn key(k: Key) -> String {
        char::from(k).to_string()
    }

    /// A lone Alt is no shortcut in any table, of the window, the tree, the panel or a list,
    /// and no key of a menu: the synthetic Alt press winit sends on Windows as an owned job
    /// window opens (`force_window_active`) does nothing anywhere. Its press as a modifier comes
    /// with `alt` held, its release without.
    #[test]
    fn a_lone_alt_does_nothing() {
        let alt = key(Key::Alt);
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for mods in [NONE, ALT] {
                assert_eq!(command_for(&alt, mods, os), None, "{os:?} {mods:?}");
                assert_eq!(pane_command(&alt, mods, os, false), None, "{os:?}");
                assert_eq!(tree_key(&alt, mods, os), None, "{os:?}");
                assert_eq!(panel_key(&alt, mods, os), None, "{os:?}");
                assert_eq!(list_key(&alt, mods, os), None, "{os:?}");
                assert_eq!(menu_key(&alt, mods), None, "{os:?}");
            }
        }
    }

    /// A menu takes the arrows, Home, End, Enter and Esc alone, and a character typed without
    /// Ctrl, Alt or the system's key (with Shift, as it comes); nothing else.
    #[test]
    fn a_menu_takes_its_keys_alone() {
        for (k, menu) in [
            (Key::UpArrow, MenuKey::Up),
            (Key::DownArrow, MenuKey::Down),
            (Key::LeftArrow, MenuKey::Left),
            (Key::RightArrow, MenuKey::Right),
            (Key::Home, MenuKey::Home),
            (Key::End, MenuKey::End),
            (Key::Return, MenuKey::Enter),
            (Key::Escape, MenuKey::Esc),
        ] {
            assert_eq!(menu_key(&key(k), NONE), Some(menu), "{k:?}");
            for mods in [SHIFT, CTRL, ALT, META] {
                assert_eq!(menu_key(&key(k), mods), None, "{k:?} {mods:?}");
            }
        }
        assert_eq!(menu_key("s", NONE), Some(MenuKey::Char('s')));
        assert_eq!(menu_key("S", SHIFT), Some(MenuKey::Char('S')));
        assert_eq!(menu_key("\u{3148}", NONE), Some(MenuKey::Char('\u{3148}')));
        for (text, mods) in [
            ("s", CTRL),
            ("s", ALT),
            ("s", META),
            (" ", NONE),
            ("ab", NONE),
            ("", NONE),
        ] {
            assert_eq!(menu_key(text, mods), None, "{text:?} {mods:?}");
        }
        for k in [
            Key::Tab,
            Key::Backtab,
            Key::F10,
            Key::Menu,
            Key::Shift,
            Key::Control,
        ] {
            assert_eq!(menu_key(&key(k), NONE), None, "{k:?}");
        }
    }

    fn text(t: &str) -> String {
        t.to_owned()
    }

    /// The text and the modifiers of a key event that presses `chord`.
    fn chord_input(chord: Chord) -> (String, Mods) {
        let text = match chord.press {
            Press::Key(k) => key(k),
            Press::Char(c) => c.to_string(),
        };
        (text, chord.mods)
    }

    /// Checks that each key of `cases`, held with its modifiers, gives its command on `os`.
    fn check(os: Os, cases: &[(String, Mods, Command)]) {
        for (text, mods, command) in cases {
            assert_eq!(
                command_for(text, *mods, os).as_ref(),
                Some(command),
                "{os:?} {text:?} {mods:?}"
            );
        }
    }

    /// The cursor keys, alone and with Shift (the caller extends the selection then).
    fn cursor_moves() -> Vec<(String, Mods, Command)> {
        let moves = [
            (Key::UpArrow, C::CursorUp),
            (Key::DownArrow, C::CursorDown),
            (Key::LeftArrow, C::CursorLeft),
            (Key::RightArrow, C::CursorRight),
            (Key::Home, C::CursorHome),
            (Key::End, C::CursorEnd),
            (Key::PageUp, C::PageUp),
            (Key::PageDown, C::PageDown),
        ];
        moves
            .into_iter()
            .flat_map(|(k, command)| [(key(k), NONE, command.clone()), (key(k), SHIFT, command)])
            .collect()
    }

    #[test]
    fn windows_and_linux_follow_explorer() {
        let mut cases = vec![
            (key(Key::Tab), NONE, C::SwitchPane),
            (key(Key::Tab), SHIFT, C::SwitchPane),
            (key(Key::Backtab), SHIFT, C::SwitchPane),
            (key(Key::Backtab), NONE, C::SwitchPane),
            (key(Key::Tab), CTRL, C::NextTab),
            (key(Key::Tab), CTRL_SHIFT, C::PrevTab),
            (key(Key::Backtab), CTRL, C::PrevTab),
            (text("t"), CTRL, C::NewTab),
            (text("w"), CTRL, C::CloseTab),
            (text("T"), CTRL_SHIFT, C::ReopenTab),
            (text("n"), CTRL, C::NewWindow),
            (text("W"), CTRL_SHIFT, C::CloseWindow),
            (text("q"), CTRL, C::Quit),
            // The browsers' keys to move a tab.
            (key(Key::PageUp), CTRL_SHIFT, C::MoveTabLeft),
            (key(Key::PageDown), CTRL_SHIFT, C::MoveTabRight),
            (key(Key::Return), NONE, C::Open),
            (key(Key::UpArrow), ALT, C::Up),
            (key(Key::Backspace), NONE, C::Back),
            (key(Key::LeftArrow), ALT, C::Back),
            (key(Key::RightArrow), ALT, C::Forward),
            // The visit history's menu: the key of a drop-down list, by Alt+← and Alt+→.
            (key(Key::DownArrow), ALT, C::HistoryMenu),
            // Slint reports the shifted letter.
            (text("B"), CTRL_SHIFT, C::FlatView),
            (key(Key::Return), CTRL, C::OpenLocation),
            (text("l"), CTRL, C::EditPath),
            (text("d"), ALT, C::EditPath),
            (key(Key::F4), NONE, C::EditPath),
            (text("f"), CTRL, C::FocusFilter),
            (text("F"), CTRL_SHIFT, C::Search),
            (text("e"), CTRL, C::FocusFilter),
            (key(Key::F3), NONE, C::FocusFilter),
            (key(Key::F5), NONE, C::Refresh),
            (text("r"), CTRL, C::Refresh),
            (key(Key::Space), CTRL, C::ToggleSelect),
            (text("a"), CTRL, C::SelectAll),
            (key(Key::Escape), NONE, C::ClearSelection),
            // GNOME Files' selection keys; Slint reports the shifted letter.
            (text("I"), CTRL_SHIFT, C::InvertSelection),
            (text("s"), CTRL, C::SelectPattern),
            (text("S"), CTRL_SHIFT, C::SelectSameExtension),
            (key(Key::F2), NONE, C::Rename),
            // Slint reports the shifted letter.
            (text("N"), CTRL_SHIFT, C::NewFolder),
            (key(Key::Delete), NONE, C::Trash),
            (text("d"), CTRL, C::Trash),
            (key(Key::Delete), SHIFT, C::DeletePermanently),
            (key(Key::F7), NONE, C::CopyTo),
            (key(Key::F8), NONE, C::MoveTo),
            (text("X"), CTRL_SHIFT, C::Unpack),
            (key(Key::F5), ALT, C::Pack),
            (text("z"), CTRL, C::Undo),
            (text("y"), CTRL, C::Redo),
            (text("Z"), CTRL_SHIFT, C::Redo),
            (text("c"), CTRL, C::Copy),
            (text("x"), CTRL, C::Cut),
            (text("v"), CTRL, C::Paste),
            (text("C"), CTRL_SHIFT, C::CopyPath),
            (key(Key::Return), ALT, C::Properties),
            (text("h"), CTRL, C::ToggleHidden),
            // Explorer's views; Slint reports the shifted digit.
            (text("@"), CTRL_SHIFT, C::ViewLargeIcons),
            (text("2"), CTRL_SHIFT, C::ViewLargeIcons),
            (text("#"), CTRL_SHIFT, C::ViewMediumIcons),
            (text("$"), CTRL_SHIFT, C::ViewSmallIcons),
            (text("%"), CTRL_SHIFT, C::ViewList),
            (text("^"), CTRL_SHIFT, C::ViewDetails),
            // Explorer's Size all columns to fit: Ctrl and the keypad's +, or Ctrl+Shift+=.
            (text("+"), CTRL, C::FitColumns),
            (text("+"), CTRL_SHIFT, C::FitColumns),
            (text("="), CTRL_SHIFT, C::FitColumns),
            // Explorer's moves of the cursor alone.
            (key(Key::UpArrow), CTRL, C::CursorUp),
            (key(Key::DownArrow), CTRL, C::CursorDown),
            (key(Key::LeftArrow), CTRL, C::CursorLeft),
            (key(Key::RightArrow), CTRL, C::CursorRight),
            (key(Key::Home), CTRL, C::CursorHome),
            (key(Key::End), CTRL, C::CursorEnd),
            (key(Key::F10), NONE, C::ViewMenu),
            // Dolphin's 터미널 열기; File Explorer has no key for it.
            (key(Key::F4), SHIFT, C::OpenTerminal),
            (text("p"), ALT, C::TogglePreview),
            (text("b"), CTRL, C::ToggleTree),
            (key(Key::F9), NONE, C::SameFolderInOther),
            (key(Key::F9), SHIFT, C::SyncNavigation),
            (key(Key::F9), CTRL, C::CompareFolders),
            (key(Key::F9), CTRL_SHIFT, C::FindDups),
            (key(Key::F12), NONE, C::ToggleDualPane),
            (key(Key::F12), SHIFT, C::ToggleSplit),
            (text("u"), CTRL, C::SwapPanes),
            (key(Key::F6), NONE, C::FocusTree),
            (key(Key::Space), NONE, C::QuickLook),
            (key(Key::F3), SHIFT, C::View),
        ];
        cases.extend(cursor_moves());
        check(Os::Windows, &cases);
        check(Os::Other, &cases);
    }

    #[test]
    fn macos_follows_finder() {
        let mut cases = vec![
            (key(Key::Tab), NONE, C::SwitchPane),
            (key(Key::Tab), SHIFT, C::SwitchPane),
            (key(Key::Tab), CTL, C::NextTab),
            (key(Key::Tab), CTL_SHIFT, C::PrevTab),
            // ⇧⌘] and ⇧⌘[: macOS reports the shifted character with Command held.
            (text("}"), CMD_SHIFT, C::NextTab),
            (text("]"), CMD_SHIFT, C::NextTab),
            (text("{"), CMD_SHIFT, C::PrevTab),
            (text("t"), CMD, C::NewTab),
            (text("w"), CMD, C::CloseTab),
            (text("T"), CMD_SHIFT, C::ReopenTab),
            (text("n"), CMD, C::NewWindow),
            (text("W"), CMD_SHIFT, C::CloseWindow),
            (key(Key::LeftArrow), CMD_SHIFT, C::MoveTabLeft),
            (key(Key::RightArrow), CMD_SHIFT, C::MoveTabRight),
            (key(Key::DownArrow), CMD, C::Open),
            (text("o"), CMD, C::Open),
            (key(Key::Return), NONE, C::Rename),
            (key(Key::UpArrow), CMD, C::Up),
            (text("["), CMD, C::Back),
            (text("]"), CMD, C::Forward),
            // The browsers' arrows, which no keyboard layout moves.
            (key(Key::LeftArrow), CMD, C::Back),
            (key(Key::RightArrow), CMD, C::Forward),
            // The visit history's menu, by ⌘↓ (열기).
            (key(Key::DownArrow), CMD_OPT, C::HistoryMenu),
            (text("B"), CMD_SHIFT, C::FlatView),
            (key(Key::Return), CMD, C::OpenLocation),
            (text("G"), CMD_SHIFT, C::EditPath),
            (text("f"), CMD, C::FocusFilter),
            (text("f"), CMD_OPT, C::Search),
            (text("r"), CMD, C::Refresh),
            (text("a"), CMD, C::SelectAll),
            (key(Key::Escape), NONE, C::ClearSelection),
            (text("a"), CMD_OPT, C::ClearSelection),
            // With Command held macOS leaves Option out of the character.
            (text("A"), CMD_OPT_SHIFT, C::InvertSelection),
            (text("s"), CMD, C::SelectPattern),
            (text("S"), CMD_SHIFT, C::SelectSameExtension),
            (text("N"), CMD_SHIFT, C::NewFolder),
            // The Mac's delete key is Backspace, its forward delete (fn+delete) Delete.
            (key(Key::Backspace), CMD, C::Trash),
            (key(Key::Delete), CMD, C::Trash),
            (key(Key::Backspace), CMD_OPT, C::DeletePermanently),
            (key(Key::Delete), CMD_OPT, C::DeletePermanently),
            (key(Key::Backspace), CMD_SHIFT, C::EmptyTrash),
            (key(Key::Delete), CMD_SHIFT, C::EmptyTrash),
            (key(Key::F7), NONE, C::CopyTo),
            (key(Key::F8), NONE, C::MoveTo),
            (text("X"), CMD_SHIFT, C::Unpack),
            (key(Key::F5), ALT, C::Pack),
            (text("z"), CMD, C::Undo),
            (text("Z"), CMD_SHIFT, C::Redo),
            (text("c"), CMD, C::Copy),
            (text("v"), CMD, C::Paste),
            (text("v"), CMD_OPT, C::PasteMove),
            (text("c"), CMD_OPT, C::CopyPath),
            (text("i"), CMD, C::Properties),
            (text("."), CMD_SHIFT, C::ToggleHidden),
            (text(">"), CMD_SHIFT, C::ToggleHidden),
            (text("j"), CMD, C::ViewMenu),
            (text("1"), CMD, C::ViewMediumIcons),
            (text("2"), CMD, C::ViewDetails),
            (text("3"), CMD, C::ViewList),
            (text("="), CTL_CMD, C::FitColumns),
            // A layout whose = needs Shift, with + a key of its own.
            (text("+"), CTL_CMD, C::FitColumns),
            (key(Key::Space), NONE, C::QuickLook),
            (key(Key::Space), ALT, C::View),
            (text("\u{a0}"), ALT, C::View),
            (text("y"), CMD, C::QuickLook),
            (text("P"), CMD_SHIFT, C::TogglePreview),
            (text("s"), CTL_CMD, C::ToggleTree),
            (text("s"), CMD_OPT, C::ToggleTree),
            (key(Key::F9), NONE, C::SameFolderInOther),
            (key(Key::F9), SHIFT, C::SyncNavigation),
            (key(Key::F9), CMD, C::CompareFolders),
            (key(Key::F9), CMD_SHIFT, C::FindDups),
            (key(Key::F12), NONE, C::ToggleDualPane),
            (key(Key::F12), SHIFT, C::ToggleSplit),
            (text("u"), CMD, C::SwapPanes),
            (key(Key::F6), NONE, C::FocusTree),
            (key(Key::F4), SHIFT, C::OpenTerminal),
            // The item menu: ⌃↩, as a ⌃-click opens it.
            (key(Key::Return), CTL, C::ContextMenu),
        ];
        cases.extend(cursor_moves());
        check(Os::MacOs, &cases);
    }

    #[test]
    fn each_system_keeps_its_own_meaning_of_the_others_keys() {
        let mac_none = [
            // Finder has none of these.
            (key(Key::F2), NONE),
            (key(Key::F5), NONE),
            (key(Key::Backspace), NONE),
            (key(Key::Delete), NONE),
            (key(Key::Delete), SHIFT),
            (key(Key::LeftArrow), ALT),
            (key(Key::Return), ALT),
            // macOS takes these first: hide the app, Spotlight, the app switcher.
            (text("h"), CMD),
            (key(Key::Space), CMD),
            (key(Key::Tab), CMD),
            // Finder edits the path with ⇧⌘G, not a browser's ⌘L; ⌘D duplicates, ⌘E ejects.
            (text("l"), CMD),
            (text("d"), CMD),
            (text("e"), CMD),
            // ⇧⌘O goes to the documents.
            (text("O"), CMD_SHIFT),
        ];
        for (text, mods) in mac_none {
            assert_eq!(
                command_for(&text, mods, Os::MacOs),
                None,
                "{text:?} {mods:?}"
            );
        }
        // ⌘Y is Quick Look in Finder, not Redo.
        assert_eq!(command_for("y", CMD, Os::MacOs), Some(C::QuickLook));
        // ⇧⌘C goes to the computer, as Finder's 이동 ▸ 컴퓨터; no other system has a key for it.
        assert_eq!(command_for("C", CMD_SHIFT, Os::MacOs), Some(C::GoComputer));
        assert_eq!(shortcut(&C::GoComputer, Os::Windows), None);
        // ⇧⌘⌫ empties the trash, as in Finder, from the sidebar and the job panel too: it takes no
        // favorite out of the list, as ⌘⌫ does.
        for name in [Key::Backspace, Key::Delete] {
            let text = key(name);
            assert_eq!(tree_key(&text, CMD_SHIFT, Os::MacOs), None);
            assert_eq!(panel_key(&text, CMD_SHIFT, Os::MacOs), None);
        }
        // File Explorer has no key for it, and the same keys
        // there delete for good (Shift+Delete) or nothing.
        for os in [Os::Windows, Os::Other] {
            assert_eq!(shortcut(&C::EmptyTrash, os), None);
            for name in [Key::Backspace, Key::Delete] {
                assert_eq!(command_for(&key(name), CTRL_SHIFT, os), None);
            }
        }
        // ⌘↓ opens and ⌘↑ goes up in Finder; Ctrl+↓ and Ctrl+↑ move the cursor alone in File
        // Explorer.
        assert_eq!(
            command_for(&key(Key::DownArrow), CMD, Os::MacOs),
            Some(C::Open)
        );
        assert_eq!(
            command_for(&key(Key::DownArrow), CTRL, Os::Windows),
            Some(C::CursorDown)
        );
        // Explorer's Ctrl+Shift with a digit is a view; macOS takes ⇧⌘3 and ⇧⌘4 for screenshots.
        assert_eq!(command_for("#", CMD_SHIFT, Os::MacOs), None);
        // ⌘Q is the app menu's 종료, AppKit's own: 끝내기 has no key on a Mac, ⌃Q neither.
        assert_eq!(command_for("q", CMD, Os::MacOs), None);
        assert_eq!(command_for("q", CTL, Os::MacOs), None);
        assert_eq!(shortcut(&C::Quit, Os::MacOs), None);
        let windows_none = [
            // Finder's keys with Ctrl in the place of Command are nothing on Windows: Back (⌘[),
            // Open (⌘O), the properties (⌘I), the hidden items (⇧⌘.) and Go to Folder (⇧⌘G) have
            // File Explorer's keys there.
            (text("["), CTRL),
            (text("o"), CTRL),
            (text("i"), CTRL),
            (text("."), CTRL_SHIFT),
            (text("G"), CTRL_SHIFT),
        ];
        for (text, mods) in windows_none {
            assert_eq!(
                command_for(&text, mods, Os::Windows),
                None,
                "{text:?} {mods:?}"
            );
        }
    }

    #[test]
    fn the_windows_key_belongs_to_the_system() {
        for os in [Os::Windows, Os::Other] {
            for (text, mods) in [
                (text("e"), META),
                (text("a"), META),
                (key(Key::Tab), META),
                (key(Key::UpArrow), META),
                (key(Key::Return), META),
            ] {
                assert_eq!(command_for(&text, mods, os), None, "{os:?} {text:?}");
            }
        }
    }

    /// The commands only a dual-pane file manager has: they get keys no file manager of the
    /// system uses (PRD KEY-01 (2)).
    const DUAL_PANE: [Command; 9] = [
        C::CopyTo,
        C::MoveTo,
        C::SameFolderInOther,
        C::SyncNavigation,
        C::CompareFolders,
        C::FindDups,
        C::ToggleDualPane,
        C::ToggleSplit,
        C::SwapPanes,
    ];

    fn chord(press: Press, mods: Mods) -> Chord {
        Chord { press, mods }
    }

    fn letter(c: char, mods: Mods) -> Chord {
        chord(Press::Char(c), mods)
    }

    fn named(k: Key, mods: Mods) -> Chord {
        chord(Press::Key(k), mods)
    }

    /// The keys File Explorer gives a meaning, and those Windows keeps for itself.
    fn explorer_keys() -> Vec<Chord> {
        let mut keys = vec![
            named(Key::F1, NONE),
            named(Key::F2, NONE),
            named(Key::F3, NONE),
            named(Key::F4, NONE),
            named(Key::F5, NONE),
            named(Key::F6, NONE),
            named(Key::F6, SHIFT),
            named(Key::F10, NONE),
            named(Key::F10, SHIFT),
            named(Key::F11, NONE),
            named(Key::F4, ALT),
            named(Key::F5, CTRL),
            named(Key::Tab, CTRL),
            named(Key::Tab, CTRL_SHIFT),
            named(Key::Return, NONE),
            named(Key::Return, ALT),
            named(Key::Backspace, NONE),
            named(Key::Delete, NONE),
            named(Key::Delete, SHIFT),
            named(Key::LeftArrow, ALT),
            named(Key::RightArrow, ALT),
            named(Key::UpArrow, ALT),
            named(Key::Space, CTRL),
            letter('d', ALT),
            letter('p', ALT),
            letter(
                'p',
                Mods {
                    alt: true,
                    shift: true,
                    ..NONE
                },
            ),
            letter('n', CTRL_SHIFT),
            letter('e', CTRL_SHIFT),
            letter('c', CTRL_SHIFT),
        ];
        keys.extend("acdeflnrtvwxyz".chars().map(|c| letter(c, CTRL)));
        // The views (large icons to content).
        keys.extend("12345678".chars().map(|c| letter(c, CTRL_SHIFT)));
        keys
    }

    /// The keys Finder gives a meaning, and those macOS keeps for itself.
    fn finder_keys() -> Vec<Chord> {
        let mut keys = vec![
            named(Key::Return, NONE),
            named(Key::Space, NONE),
            named(Key::Space, CMD),
            named(Key::Space, Mods { alt: true, ..CMD }),
            named(Key::Tab, CMD),
            named(Key::Tab, CTL),
            named(Key::Tab, CTL_SHIFT),
            named(Key::F11, NONE),
            named(Key::UpArrow, CMD),
            named(Key::DownArrow, CMD),
            named(Key::UpArrow, CTL),
            named(Key::DownArrow, CTL),
            named(Key::LeftArrow, CTL),
            named(Key::RightArrow, CTL),
            named(Key::Backspace, CMD),
            named(Key::Backspace, CMD_SHIFT),
            named(Key::Backspace, CMD_OPT),
            letter('[', CMD),
            letter(']', CMD),
            letter('[', CMD_SHIFT),
            letter(']', CMD_SHIFT),
            letter('.', CMD_SHIFT),
            letter('\\', CMD_SHIFT),
            letter('/', CMD),
            letter(',', CMD),
            letter('`', CMD),
        ];
        // ⌘ with a letter: new window, duplicate, eject, find, info, view options, connect,
        // show original, open, hide, minimize, quit, Quick Look and the editing keys.
        keys.extend("acdefhijkmnoqrtvwxyz".chars().map(|c| letter(c, CMD)));
        // ⌃⌘: make alias, full screen, lock screen, new folder with the selection, add to the
        // sidebar, and AppKit's show or hide the sidebar.
        keys.extend("afnqst".chars().map(|c| letter(c, CTL_CMD)));
        // ⇧⌘: the folders of the Go menu, new folder, preview, tab bar, log out, screenshots.
        keys.extend("acdfghikmnopqrtuz345".chars().map(|c| letter(c, CMD_SHIFT)));
        // ⌥⌘: hide the others, the Dock, force quit, the inspector, downloads, path bar,
        // sidebar, toolbar, close all, smart folder, slideshow, copy as path, move here.
        keys.extend("cdhilmnpstvwy".chars().map(|c| letter(c, CMD_OPT)));
        keys.extend("1234".chars().map(|c| letter(c, CMD)));
        keys.push(named(Key::Escape, CMD_OPT));
        keys
    }

    /// The keys macOS takes before an app sees them, as Slint would hand them in: Spotlight,
    /// the app and input source switchers, Mission Control and the spaces (⌃ with the arrows),
    /// and the window tiling of macOS 15 (Window ▸ Move & Resize): fn⌃ and fn⌃⇧ with the
    /// arrows, which a Mac keyboard sends as the keys home, end, page up and page down (another
    /// keyboard's fn with an arrow is an arrow), and fn⌃F, fn⌃C, fn⌃R.
    fn macos_reserved_keys() -> Vec<Chord> {
        let mut keys = vec![
            named(Key::Space, CMD),
            named(Key::Space, Mods { alt: true, ..CMD }),
            named(Key::Space, CTL),
            named(Key::Tab, CMD),
            named(Key::Tab, CMD_SHIFT),
            letter('h', CMD),
            letter('h', CMD_OPT),
            letter('m', CMD),
        ];
        let arrows = [
            Key::LeftArrow,
            Key::RightArrow,
            Key::UpArrow,
            Key::DownArrow,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
        ];
        for mods in [CTL, CTL_SHIFT] {
            keys.extend(arrows.iter().map(|&arrow| named(arrow, mods)));
        }
        keys.extend("fcr".chars().map(|c| letter(c, CTL)));
        keys
    }

    #[test]
    fn macos_keeps_its_own_keys() {
        let taken = macos_reserved_keys();
        for (chord, command) in bindings(Os::MacOs) {
            assert!(
                !taken.contains(&chord),
                "{command:?}: {} is the system's",
                label(chord, Os::MacOs)
            );
        }
        // The browsers' keys to move a tab are among them on a Mac keyboard.
        assert!(taken.contains(&named(Key::PageUp, CTL_SHIFT)));
    }

    #[test]
    fn dual_pane_keys_keep_clear_of_the_file_managers() {
        for (os, taken) in [
            (Os::Windows, explorer_keys()),
            (Os::Other, explorer_keys()),
            (Os::MacOs, finder_keys()),
        ] {
            for command in &DUAL_PANE {
                let chords: Vec<Chord> = bindings(os)
                    .filter(|(_, bound)| *bound == command)
                    .map(|(chord, _)| chord)
                    .collect();
                assert!(!chords.is_empty(), "{os:?} {command:?} has no key");
                for chord in chords {
                    assert!(
                        !taken.contains(&chord),
                        "{os:?} {command:?}: {} is the system's",
                        label(chord, os)
                    );
                }
            }
        }
    }

    /// The selection tools beyond selecting all and nothing (NAV-15), which File Explorer and
    /// Finder have without keys or not at all.
    const SELECTION_TOOLS: [Command; 3] =
        [C::InvertSelection, C::SelectPattern, C::SelectSameExtension];

    #[test]
    fn the_app_s_own_keys_keep_clear_of_the_file_managers() {
        // 터미널 열기 is in neither file manager; the item menu's ⌃↩ is not Finder's either.
        // The menus' keys of Windows and Linux are File Explorer's own, for the same menus.
        for (os, taken) in [
            (Os::Windows, explorer_keys()),
            (Os::Other, explorer_keys()),
            (Os::MacOs, finder_keys()),
        ] {
            for command in [
                C::OpenTerminal,
                C::ContextMenu,
                C::SystemMenu,
                C::HistoryMenu,
            ] {
                for (chord, _) in bindings(os).filter(|(_, bound)| *bound == &command) {
                    let ours =
                        matches!(command, C::OpenTerminal | C::HistoryMenu) || os == Os::MacOs;
                    assert!(
                        !ours || !taken.contains(&chord),
                        "{os:?} {command:?}: {} is the system's",
                        label(chord, os)
                    );
                }
            }
        }
    }

    #[test]
    fn while_the_left_button_is_down_esc_ends_a_drag_and_no_key_opens_a_menu() {
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            assert_eq!(
                held_key(&key(Key::Escape), NONE, os),
                Some(HeldKey::CancelDrag),
                "{os:?}"
            );
            // Every key of the 보기 menu, the item menu and Windows' own.
            for (chord, command) in bindings(os) {
                if matches!(
                    command,
                    C::ViewMenu | C::ContextMenu | C::SystemMenu | C::HistoryMenu
                ) {
                    let (text, mods) = chord_input(chord);
                    assert_eq!(
                        held_key(&text, mods, os),
                        Some(HeldKey::NoMenu),
                        "{os:?} {}",
                        label(chord, os)
                    );
                }
            }
            // The other keys do what they always do.
            assert_eq!(held_key(&key(Key::Escape), SHIFT, os), None, "{os:?}");
            assert_eq!(held_key(&key(Key::Delete), NONE, os), None, "{os:?}");
            assert_eq!(held_key(&text("c"), CMD, os), None, "{os:?}");
        }
        assert!(C::ViewMenu.opens_menu());
        assert!(!C::Properties.opens_menu());
    }

    #[test]
    fn the_item_menus_open_by_the_keys_of_each_system() {
        // Windows 11's File Explorer: Shift+F10 shows Windows' own menu (its "더 많은 옵션
        // 표시"), the menu key the app's, which ends with that item.
        assert_eq!(
            command_for(&key(Key::F10), SHIFT, Os::Windows),
            Some(C::SystemMenu)
        );
        assert_eq!(
            command_for(&key(Key::Menu), NONE, Os::Windows),
            Some(C::ContextMenu)
        );
        assert!(explorer_keys().contains(&named(Key::F10, SHIFT)));
        // Linux has no menu of the system's: both keys show the app's, as before.
        assert_eq!(
            command_for(&key(Key::F10), SHIFT, Os::Other),
            Some(C::ContextMenu)
        );
        assert_eq!(
            command_for(&key(Key::Menu), NONE, Os::Other),
            Some(C::ContextMenu)
        );
        // macOS keeps ⌃↩, and has no menu of the system's to open.
        assert_eq!(
            command_for(&key(Key::Return), CTL, Os::MacOs),
            Some(C::ContextMenu)
        );
        for os in [Os::MacOs, Os::Other] {
            assert!(
                bindings(os).all(|(_, command)| *command != C::SystemMenu),
                "{os:?}"
            );
        }
        // Shift+F10 is the only key of Windows' menu.
        let system: Vec<Chord> = bindings(Os::Windows)
            .filter(|(_, command)| **command == C::SystemMenu)
            .map(|(chord, _)| chord)
            .collect();
        assert_eq!(system, [named(Key::F10, SHIFT)]);
    }

    #[test]
    fn selection_tools_keep_clear_of_the_file_managers() {
        for (os, mut taken) in [
            (Os::Windows, explorer_keys()),
            (Os::Other, explorer_keys()),
            (Os::MacOs, finder_keys()),
        ] {
            if os == Os::MacOs {
                taken.extend(macos_reserved_keys());
            }
            for command in &SELECTION_TOOLS {
                let chords: Vec<Chord> = bindings(os)
                    .filter(|(_, bound)| *bound == command)
                    .map(|(chord, _)| chord)
                    .collect();
                assert_eq!(chords.len(), 1, "{os:?} {command:?}");
                assert!(
                    !taken.contains(&chords[0]),
                    "{os:?} {command:?}: {} is the system's",
                    label(chords[0], os)
                );
            }
        }
        // Finder's keys that look like them stay out: ⇧⌘I goes to iCloud Drive, ⌥⌘I shows the
        // inspector, ⇧⌘A goes to the applications.
        for (text, mods) in [
            (text("I"), CMD_SHIFT),
            (text("i"), CMD_OPT),
            (text("A"), CMD_SHIFT),
        ] {
            assert_eq!(command_for(&text, mods, Os::MacOs), None, "{text:?}");
        }
        // Ctrl+Shift+A means opposite things in other apps (all or none); it stays free.
        assert_eq!(command_for("A", CTRL_SHIFT, Os::Windows), None);
    }

    #[test]
    fn windows_and_linux_use_no_ctrl_alt_keys() {
        // Ctrl+Alt is AltGr on European layouts: it types characters there.
        for os in [Os::Windows, Os::Other] {
            for (chord, command) in bindings(os) {
                assert!(
                    !(chord.mods.ctrl && chord.mods.alt),
                    "{os:?} {command:?}: {}",
                    label(chord, os)
                );
            }
        }
    }

    #[test]
    fn the_digits_give_the_labels() {
        for (os, mods) in [(Os::Windows, CTRL), (Os::MacOs, CTL), (Os::Other, CTRL)] {
            let given = |digit: &str, mods| command_for(digit, mods, os);
            for label in Label::ALL {
                let digit = label.number().to_string();
                let command = Some(C::GiveLabel(label));
                assert_eq!(given(&digit, mods), command, "{os:?} {digit}");
            }
            assert_eq!(given("0", mods), Some(C::TakeLabelOff), "{os:?}");
            assert_eq!(given("8", mods), Some(C::EditTags), "{os:?}");
            assert_eq!(given("9", mods), None, "{os:?}");
            // With nothing held a digit is typed to find a name.
            assert_eq!(given("1", NONE), Some(C::TypeToSelect("1".to_owned())));
        }
        // ⌘1 to ⌘3 are Finder's views.
        assert_eq!(command_for("2", CMD, Os::MacOs), Some(C::ViewDetails));
        // A held key gives a label once.
        assert!(C::GiveLabel(Label::Red).turns_labels() && C::TakeLabelOff.turns_labels());
        assert!(!C::EditTags.turns_labels() && !C::SelectAll.turns_labels());
    }

    #[test]
    fn each_key_gives_one_command() {
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            let all: Vec<(Chord, &Command)> = bindings(os).collect();
            for (i, (chord, command)) in all.iter().enumerate() {
                for (other, other_command) in &all[i + 1..] {
                    assert_ne!(
                        chord,
                        other,
                        "{os:?}: {} is both {command:?} and {other_command:?}",
                        label(*chord, os)
                    );
                }
            }
        }
    }

    #[test]
    fn linux_uses_the_windows_table_but_for_windows_own_menu() {
        // Linux has the app's menu where Windows has its own: the same keys, the same order
        // of every other command.
        let as_linux = |command: &Command| match command {
            C::SystemMenu => C::ContextMenu,
            other => other.clone(),
        };
        let menus = [named(Key::F10, SHIFT), named(Key::Menu, NONE)];
        let others = |os| -> Vec<(Chord, Command)> {
            bindings(os)
                .filter(|(chord, _)| !menus.contains(chord))
                .map(|(chord, command)| (chord, as_linux(command)))
                .collect()
        };
        assert_eq!(others(Os::Windows), others(Os::Other));
        for chord in menus {
            let found = |os| {
                bindings(os)
                    .find(|(bound, _)| *bound == chord)
                    .map(|(_, command)| as_linux(command))
            };
            assert_eq!(found(Os::Windows), Some(C::ContextMenu), "{chord:?}");
            assert_eq!(found(Os::Other), Some(C::ContextMenu), "{chord:?}");
        }
    }

    #[test]
    fn labels_as_each_system_writes_them() {
        let cases = [
            (C::NewFolder, Some("Ctrl+Shift+N"), Some("⇧⌘N")),
            (C::NewWindow, Some("Ctrl+N"), Some("⌘N")),
            (C::CloseWindow, Some("Ctrl+Shift+W"), Some("⇧⌘W")),
            (C::Quit, Some("Ctrl+Q"), None),
            (C::Back, Some("Alt+←"), Some("⌘[")),
            (C::Up, Some("Alt+↑"), Some("⌘↑")),
            (C::ToggleTree, Some("Ctrl+B"), Some("⌃⌘S")),
            (C::Open, Some("Enter"), Some("⌘↓")),
            (C::Rename, Some("F2"), Some("↩")),
            (C::Trash, Some("Delete"), Some("⌘⌫")),
            (C::DeletePermanently, Some("Shift+Delete"), Some("⌥⌘⌫")),
            (C::EmptyTrash, None, Some("⇧⌘⌫")),
            (C::CopyTo, Some("F7"), Some("F7")),
            (C::MoveTo, Some("F8"), Some("F8")),
            (C::Unpack, Some("Ctrl+Shift+X"), Some("⇧⌘X")),
            (C::Pack, Some("Alt+F5"), Some("⌥F5")),
            (C::SyncNavigation, Some("Shift+F9"), Some("⇧F9")),
            (C::CompareFolders, Some("Ctrl+F9"), Some("⌘F9")),
            (C::FindDups, Some("Ctrl+Shift+F9"), Some("⇧⌘F9")),
            (C::ToggleHidden, Some("Ctrl+H"), Some("⇧⌘.")),
            (C::NextTab, Some("Ctrl+Tab"), Some("⌃⇥")),
            (C::ClearSelection, Some("Esc"), Some("⎋")),
            (C::Properties, Some("Alt+Enter"), Some("⌘I")),
            (C::ToggleSelect, Some("Ctrl+Space"), None),
            (C::GiveLabel(Label::Red), Some("Ctrl+1"), Some("⌃1")),
            (C::TakeLabelOff, Some("Ctrl+0"), Some("⌃0")),
            (C::EditTags, Some("Ctrl+8"), Some("⌃8")),
            (C::PasteMove, None, Some("⌥⌘V")),
            (C::Undo, Some("Ctrl+Z"), Some("⌘Z")),
            (C::Redo, Some("Ctrl+Y"), Some("⇧⌘Z")),
            (C::ViewMenu, Some("F10"), Some("⌘J")),
            (C::FocusFilter, Some("Ctrl+F"), Some("⌘F")),
            (C::Search, Some("Ctrl+Shift+F"), Some("⌥⌘F")),
            (C::EditPath, Some("Ctrl+L"), Some("⇧⌘G")),
            (C::SwapPanes, Some("Ctrl+U"), Some("⌘U")),
            (C::FocusTree, Some("F6"), Some("F6")),
            // ⌘[ and ⌘] come first; ⌘← and ⌘→ are the other keys.
            (C::Forward, Some("Alt+→"), Some("⌘]")),
            (C::HistoryMenu, Some("Alt+↓"), Some("⌥⌘↓")),
            (C::ReopenTab, Some("Ctrl+Shift+T"), Some("⇧⌘T")),
            (C::MoveTabLeft, Some("Ctrl+Shift+PageUp"), Some("⇧⌘←")),
            (C::MoveTabRight, Some("Ctrl+Shift+PageDown"), Some("⇧⌘→")),
            (C::ViewLargeIcons, Some("Ctrl+Shift+2"), None),
            (C::ViewMediumIcons, Some("Ctrl+Shift+3"), Some("⌘1")),
            (C::ViewSmallIcons, Some("Ctrl+Shift+4"), None),
            (C::ViewList, Some("Ctrl+Shift+5"), Some("⌘3")),
            (C::ViewDetails, Some("Ctrl+Shift+6"), Some("⌘2")),
            (C::FitColumns, Some("Ctrl+Shift+="), Some("⌃⌘=")),
            (C::SelectAll, Some("Ctrl+A"), Some("⌘A")),
            (C::InvertSelection, Some("Ctrl+Shift+I"), Some("⌥⇧⌘A")),
            (C::SelectPattern, Some("Ctrl+S"), Some("⌘S")),
            (C::SelectSameExtension, Some("Ctrl+Shift+S"), Some("⇧⌘S")),
            (C::Refresh, Some("F5"), Some("⌘R")),
            // File Explorer and Finder show the extensions from a menu or the settings alone.
            (C::ToggleExtensions, None, None),
            (C::CursorLeft, Some("←"), Some("←")),
            // Space first; ⌘Y, Finder's other key, is macOS's second.
            (C::QuickLook, Some("Space"), Some("Space")),
            (C::View, Some("Shift+F3"), Some("⌥Space")),
            (C::OpenTerminal, Some("Shift+F4"), Some("⇧F4")),
            // Neither file manager has a key for them: the item menu has them.
            (C::OpenWith, None, None),
            (C::RunAsAdmin, None, None),
            (C::SystemProperties, None, None),
            // No key at all.
            (C::TypeToSelect("a".to_owned()), None, None),
        ];
        for (command, windows, mac) in cases {
            assert_eq!(
                shortcut(&command, Os::Windows).as_deref(),
                windows,
                "{command:?}"
            );
            assert_eq!(
                shortcut(&command, Os::Other).as_deref(),
                windows,
                "{command:?}"
            );
            assert_eq!(shortcut(&command, Os::MacOs).as_deref(), mac, "{command:?}");
        }
        // The item menus' keys differ between Windows and Linux: Windows' Shift+F10 is its own
        // menu's, which 더 많은 옵션 표시 shows beside its title.
        for (command, windows, linux, mac) in [
            (C::ContextMenu, Some("Menu"), Some("Shift+F10"), Some("⌃↩")),
            (C::SystemMenu, Some("Shift+F10"), None, None),
        ] {
            assert_eq!(
                shortcut(&command, Os::Windows).as_deref(),
                windows,
                "{command:?}"
            );
            assert_eq!(
                shortcut(&command, Os::Other).as_deref(),
                linux,
                "{command:?}"
            );
            assert_eq!(shortcut(&command, Os::MacOs).as_deref(), mac, "{command:?}");
        }
    }

    #[test]
    fn the_tree_takes_the_arrows_and_gives_the_keys_back() {
        let t = |os: Os, text: &str, mods: Mods| tree_key(text, mods, os);
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (k, wanted) in [
                (Key::UpArrow, TreeKey::Up),
                (Key::DownArrow, TreeKey::Down),
                (Key::RightArrow, TreeKey::Expand),
                (Key::LeftArrow, TreeKey::Collapse),
                (Key::Escape, TreeKey::Leave),
                (Key::Tab, TreeKey::Leave),
                // F6, which gave the tree the keys, goes on to the next part of the window.
                (Key::F6, TreeKey::Next),
                // Delete takes a favorite out of the list.
                (Key::Delete, TreeKey::Remove),
            ] {
                assert_eq!(t(os, &key(k), NONE), Some(wanted), "{os:?} {k:?}");
            }
            // ↩ opens a folder, but renames a favorite on macOS, as Finder's sidebar does.
            let enter = if os == Os::MacOs {
                TreeKey::OpenOrRename
            } else {
                TreeKey::Open
            };
            assert_eq!(t(os, &key(Key::Return), NONE), Some(enter), "{os:?}");
            assert_eq!(t(os, &key(Key::Tab), SHIFT), Some(TreeKey::Leave));
            assert_eq!(t(os, &key(Key::Backtab), SHIFT), Some(TreeKey::Leave));
            // Other keys are the window's.
            for (text, mods) in [
                (text("b"), CTRL),
                (text("a"), NONE),
                (key(Key::UpArrow), SHIFT),
                (key(Key::Delete), SHIFT),
                (key(Key::F12), NONE),
            ] {
                assert_eq!(t(os, &text, mods), None, "{os:?} {text:?} {mods:?}");
            }
        }
        // The system's own key to open opens too.
        assert_eq!(t(Os::MacOs, &key(Key::DownArrow), CMD), Some(TreeKey::Open));
        assert_eq!(t(Os::MacOs, "o", CMD), Some(TreeKey::Open));
    }

    #[test]
    fn the_tree_keeps_the_favorites_from_the_keyboard() {
        let t = |os: Os, text: &str, mods: Mods| tree_key(text, mods, os);
        let menu_keys = |os: Os| match os {
            // Slint reports macOS's Control as `meta`.
            Os::MacOs => vec![(key(Key::Return), META)],
            _ => vec![(key(Key::Menu), NONE), (key(Key::F10), SHIFT)],
        };
        for os in [Os::Windows, Os::Other, Os::MacOs] {
            for (k, mods) in menu_keys(os) {
                assert_eq!(t(os, &k, mods), Some(TreeKey::Menu), "{os:?} {k:?}");
            }
            // F2 renames; on macOS ↩ does, where the row is a favorite, and else opens.
            if os == Os::MacOs {
                assert_eq!(t(os, &key(Key::Return), NONE), Some(TreeKey::OpenOrRename));
            } else {
                assert_eq!(t(os, &key(Key::F2), NONE), Some(TreeKey::Rename), "{os:?}");
            }
            assert_eq!(
                t(os, &key(Key::Delete), NONE),
                Some(TreeKey::Remove),
                "{os:?}"
            );
        }
        // The keys that trash an item take a favorite out too.
        assert_eq!(t(Os::Windows, "d", CTRL), Some(TreeKey::Remove));
        assert_eq!(
            t(Os::MacOs, &key(Key::Backspace), CMD),
            Some(TreeKey::Remove)
        );
    }

    #[test]
    fn the_job_panel_takes_the_arrows_and_presses_its_buttons() {
        let p = |os: Os, text: &str, mods: Mods| panel_key(text, mods, os);
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (k, wanted) in [
                (Key::UpArrow, PanelKey::Up),
                (Key::DownArrow, PanelKey::Down),
                (Key::LeftArrow, PanelKey::Left),
                (Key::RightArrow, PanelKey::Right),
                (Key::Space, PanelKey::Press),
                (Key::Return, PanelKey::Press),
                (Key::Escape, PanelKey::Leave),
                (Key::Tab, PanelKey::Leave),
                // F6 goes round the window's parts: from the panel, back to the panes.
                (Key::F6, PanelKey::Leave),
            ] {
                assert_eq!(p(os, &key(k), NONE), Some(wanted), "{os:?} {k:?}");
            }
            assert_eq!(p(os, &key(Key::Tab), SHIFT), Some(PanelKey::Leave));
            assert_eq!(p(os, &key(Key::Backtab), SHIFT), Some(PanelKey::Leave));
            // Other keys are the window's: its undo too, which is the toast's 되돌리기.
            for (text, mods) in [
                (text("z"), CTRL),
                (text("a"), NONE),
                (key(Key::DownArrow), SHIFT),
                (key(Key::Space), CTRL),
                (key(Key::Delete), NONE),
                (key(Key::F12), NONE),
            ] {
                assert_eq!(p(os, &text, mods), None, "{os:?} {text:?} {mods:?}");
            }
        }
    }

    #[test]
    fn the_job_panel_moves_a_waiting_job_with_keys_nothing_else_has() {
        let cases = [
            (Os::Windows, CTRL_SHIFT, "Ctrl+Shift+↑", "Ctrl+Shift+↓"),
            (Os::Other, CTRL_SHIFT, "Ctrl+Shift+↑", "Ctrl+Shift+↓"),
            (Os::MacOs, CMD_SHIFT, "⇧⌘↑", "⇧⌘↓"),
        ];
        for (os, mods, up, down) in cases {
            assert_eq!(
                panel_key(&key(Key::UpArrow), mods, os),
                Some(PanelKey::MoveUp),
                "{os:?}"
            );
            assert_eq!(
                panel_key(&key(Key::DownArrow), mods, os),
                Some(PanelKey::MoveDown),
                "{os:?}"
            );
            assert_eq!(panel_shortcut(PanelKey::MoveUp, os).as_deref(), Some(up));
            assert_eq!(
                panel_shortcut(PanelKey::MoveDown, os).as_deref(),
                Some(down)
            );
            // The keys every system has alike are in no table.
            assert_eq!(panel_shortcut(PanelKey::Press, os), None, "{os:?}");

            let taken = match os {
                Os::MacOs => [finder_keys(), macos_reserved_keys()].concat(),
                Os::Windows | Os::Other => explorer_keys(),
            };
            let own: Vec<(Chord, PanelKey)> = panel_bindings(os).collect();
            assert_eq!(own.len(), 2, "{os:?}");
            for (i, (chord, bound)) in own.iter().enumerate() {
                let (text, held) = chord_input(*chord);
                let name = label(*chord, os);
                // No command of the window has the key: those work from the panel too.
                assert!(
                    bindings(os).all(|(other, _)| other != *chord),
                    "{os:?}: {name} is the window's too"
                );
                assert_eq!(command_for(&text, held, os), None, "{os:?} {name}");
                // Nor the system or its file manager, and no Ctrl+Alt (AltGr) where that types.
                assert!(!taken.contains(chord), "{os:?}: {name} is the system's");
                assert!(
                    os == Os::MacOs || !(chord.mods.ctrl && chord.mods.alt),
                    "{os:?}: {name}"
                );
                // One key, one move.
                for (other, other_bound) in &own[i + 1..] {
                    assert_ne!(chord, other, "{os:?}: {bound:?} and {other_bound:?}");
                }
                // In the tree and in the list of subfolders the key does nothing.
                assert_eq!(tree_key(&text, held, os), None, "{os:?} {name}");
                assert_eq!(list_key(&text, held, os), None, "{os:?} {name}");
            }
        }
        // The keys beside them stay what they were: Alt+↑ is the window's (the folder above),
        // and macOS keeps ⌃⇧↑ for itself.
        assert_eq!(panel_key(&key(Key::UpArrow), ALT, Os::Windows), None);
        assert_eq!(panel_key(&key(Key::UpArrow), CTL_SHIFT, Os::MacOs), None);
        assert_eq!(
            panel_key(&key(Key::UpArrow), NONE, Os::MacOs),
            Some(PanelKey::Up)
        );
    }

    #[test]
    fn the_list_of_subfolders_takes_the_arrows_pages_enter_and_esc() {
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (k, wanted) in [
                (Key::UpArrow, ListKey::Up),
                (Key::DownArrow, ListKey::Down),
                (Key::PageUp, ListKey::PageUp),
                (Key::PageDown, ListKey::PageDown),
                (Key::Home, ListKey::First),
                (Key::End, ListKey::Last),
                (Key::Return, ListKey::Choose),
                (Key::Escape, ListKey::Close),
            ] {
                assert_eq!(list_key(&key(k), NONE, os), Some(wanted), "{os:?} {k:?}");
            }
            // Other keys are the window's: they close the list and do their own work.
            for (text, mods) in [
                (key(Key::Tab), NONE),
                (key(Key::UpArrow), SHIFT),
                (key(Key::UpArrow), ALT),
                (key(Key::LeftArrow), NONE),
                (key(Key::Home), SHIFT),
                (key(Key::PageDown), CTRL),
                (text("a"), NONE),
                (text("t"), CTRL),
                (key(Key::F2), NONE),
            ] {
                assert_eq!(list_key(&text, mods, os), None, "{os:?} {text:?} {mods:?}");
            }
        }
        // The system's own key to open chooses too.
        assert_eq!(
            list_key(&key(Key::DownArrow), CMD, Os::MacOs),
            Some(ListKey::Choose)
        );
        assert_eq!(list_key("o", CMD, Os::MacOs), Some(ListKey::Choose));
    }

    #[test]
    fn the_commands_of_the_rows_are_known_apart_from_the_window_s() {
        for command in [
            C::Open,
            C::CursorDown,
            C::CursorLeft,
            C::CursorRight,
            C::SelectAll,
            C::ClearSelection,
            C::InvertSelection,
            C::SelectPattern,
            C::SelectSameExtension,
            C::Rename,
            C::NewFolder,
            C::Trash,
            C::DeletePermanently,
            C::CopyTo,
            C::MoveTo,
            C::Unpack,
            C::Pack,
            C::Copy,
            C::Paste,
            C::GiveLabel(Label::Gray),
            C::TakeLabelOff,
            C::EditTags,
            C::Properties,
            C::QuickLook,
            C::View,
            C::SwitchPane,
            C::ContextMenu,
            C::SystemMenu,
            C::OpenWith,
            C::RunAsAdmin,
            C::OpenTerminal,
            C::SystemProperties,
            C::TypeToSelect("a".to_owned()),
        ] {
            assert!(command.acts_on_rows(), "{command:?}");
        }
        for command in [
            C::ToggleTree,
            C::ToggleDualPane,
            C::SwapPanes,
            C::SyncNavigation,
            C::ViewMenu,
            C::FocusFilter,
            C::Search,
            C::EditPath,
            C::NewTab,
            C::ReopenTab,
            C::MoveTabLeft,
            C::MoveTabRight,
            C::Back,
            C::Up,
            C::HistoryMenu,
            C::Undo,
            C::ToggleHidden,
            C::ToggleExtensions,
            C::Refresh,
            C::ViewDetails,
            C::ViewList,
            C::ViewSmallIcons,
            C::ViewMediumIcons,
            C::ViewLargeIcons,
            C::ViewExtraLargeIcons,
            C::ViewThumbnails,
            C::ViewTiles,
            C::EmptyTrash,
        ] {
            assert!(!command.acts_on_rows(), "{command:?}");
        }
    }

    #[test]
    fn a_held_key_starts_one_program() {
        for command in [
            C::OpenTerminal,
            C::OpenWith,
            C::RunAsAdmin,
            C::SystemProperties,
            C::SystemMenu,
            C::EmptyTrash,
        ] {
            assert!(command.launches(), "{command:?}");
        }
        // A held arrow, Delete or Space keeps doing its work.
        for command in [
            C::CursorDown,
            C::Trash,
            C::QuickLook,
            C::ContextMenu,
            C::Properties,
            C::Open,
        ] {
            assert!(!command.launches(), "{command:?}");
        }
    }

    #[test]
    fn the_search_s_key_alone_works_in_the_filter_box() {
        for (os, letter, mods) in [
            (Os::Windows, "F", CTRL_SHIFT),
            (Os::Other, "F", CTRL_SHIFT),
            (Os::MacOs, "f", CMD_OPT),
        ] {
            assert_eq!(filter_command(letter, mods, os), Some(C::Search));
        }
        for (os, held) in [(Os::Windows, CTRL), (Os::Other, CTRL), (Os::MacOs, CMD)] {
            for letter in ["f", "a", "v", "z", "t"] {
                assert_eq!(filter_command(letter, held, os), None, "{letter}");
            }
            assert_eq!(filter_command("f", NONE, os), None);
        }
    }

    #[test]
    fn only_esc_alone_cancels_a_cut() {
        assert!(cancels_cut(&key(Key::Escape), NONE));
        for (text, mods) in [
            (key(Key::Escape), SHIFT),
            (key(Key::Escape), CTRL),
            // ⌥⌘A clears the selection on macOS, and cancels no cut.
            (text("a"), CMD_OPT),
            (key(Key::Delete), NONE),
            (format!("{}{}", key(Key::Escape), key(Key::Escape)), NONE),
            (String::new(), NONE),
        ] {
            assert!(!cancels_cut(&text, mods), "{text:?} {mods:?}");
        }
        // Both are the table's command to clear the selection.
        assert_eq!(
            command_for(&key(Key::Escape), NONE, Os::MacOs),
            command_for("a", CMD_OPT, Os::MacOs)
        );
    }

    #[test]
    fn letters_ignore_caps_lock() {
        assert_eq!(command_for("A", CTRL, Os::Windows), Some(C::SelectAll));
        assert_eq!(command_for("Z", CTRL, Os::Windows), Some(C::Undo));
        assert_eq!(
            command_for("n", CTRL_SHIFT, Os::Windows),
            Some(C::NewFolder)
        );
        assert_eq!(command_for("A", CMD, Os::MacOs), Some(C::SelectAll));
    }

    #[test]
    fn typing_selects_by_name() {
        let typed = |text: &str| Some(C::TypeToSelect(text.to_owned()));
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            assert_eq!(command_for("a", NONE, os), typed("a"));
            assert_eq!(command_for("A", SHIFT, os), typed("A"));
            assert_eq!(command_for("가", NONE, os), typed("가"));
            assert_eq!(command_for("7", NONE, os), typed("7"));
            assert_eq!(command_for(".", NONE, os), typed("."));
            // A space alone is quick look ([`pane_command`] has it type while a name is being
            // typed); with Shift it types.
            assert_eq!(command_for(" ", NONE, os), Some(C::QuickLook));
            assert_eq!(command_for(" ", SHIFT, os), typed(" "));
            assert_eq!(command_for("한글", NONE, os), typed("한글"));
            // Held with a modifier other than Shift, a letter types nothing.
            for mods in [CTRL, ALT, META] {
                assert_eq!(command_for("k", mods, os), None, "{os:?} {mods:?}");
            }
        }
    }

    #[test]
    fn other_keys_do_nothing() {
        let none = [
            (text("k"), CTRL),
            (text("m"), CTRL),
            (text("a"), ALT),
            (text("z"), CTRL_ALT),
            (key(Key::F2), SHIFT),
            (key(Key::F5), CTRL),
            (key(Key::F1), NONE),
            // Explorer goes full screen with F11.
            (key(Key::F6), SHIFT),
            (key(Key::F11), NONE),
            (key(Key::Return), CTRL_SHIFT),
            (key(Key::Backspace), CTRL),
            (key(Key::LeftArrow), CTRL_SHIFT),
            (key(Key::UpArrow), CTRL_ALT),
            (key(Key::PageDown), CTRL),
            (text("!"), CTRL_SHIFT),
            (text("&"), CTRL_SHIFT),
            // After the seven labels, their end and the tags.
            (text("9"), CTRL),
            (key(Key::Delete), CTRL),
            (key(Key::Escape), SHIFT),
            (key(Key::Space), CTRL_SHIFT),
            (key(Key::Control), CTRL),
            (key(Key::Shift), SHIFT),
            (key(Key::Insert), NONE),
            (String::new(), NONE),
        ];
        for (text, mods) in none {
            assert_eq!(
                command_for(&text, mods, Os::Windows),
                None,
                "{text:?} {mods:?}"
            );
        }
    }

    #[test]
    fn a_space_types_into_a_name_being_typed_and_opens_quick_look_otherwise() {
        let typed = |text: &str| Some(C::TypeToSelect(text.to_owned()));
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            assert_eq!(pane_command(" ", NONE, os, false), Some(C::QuickLook));
            assert_eq!(pane_command(" ", NONE, os, true), typed(" "));
            // Every other key is as the table has it, typing or not.
            for typing in [false, true] {
                assert_eq!(pane_command("a", NONE, os, typing), typed("a"));
                assert_eq!(pane_command(" ", SHIFT, os, typing), typed(" "));
                assert_eq!(
                    pane_command(&key(Key::DownArrow), NONE, os, typing),
                    Some(C::CursorDown)
                );
                assert_eq!(pane_command("k", CTRL, os, typing), None);
            }
        }
        // Ctrl+Space selects on Windows whether a name is being typed or not; ⌘Y is quick look.
        assert_eq!(
            pane_command(" ", CTRL, Os::Windows, true),
            Some(C::ToggleSelect)
        );
        assert_eq!(pane_command("y", CMD, Os::MacOs, true), Some(C::QuickLook));
    }

    #[test]
    fn quick_look_takes_the_arrows_space_and_esc() {
        let ql = |os: Os, text: &str, mods: Mods| quick_look_key(text, mods, os);
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            assert_eq!(
                ql(os, &key(Key::LeftArrow), NONE),
                Some(QuickLookKey::Previous)
            );
            assert_eq!(
                ql(os, &key(Key::RightArrow), NONE),
                Some(QuickLookKey::Next)
            );
            assert_eq!(ql(os, " ", NONE), Some(QuickLookKey::Close));
            assert_eq!(ql(os, &key(Key::Escape), NONE), Some(QuickLookKey::Close));
            assert_eq!(ql(os, &key(Key::Return), NONE), Some(QuickLookKey::View));
            // Anything else does nothing there (and goes nowhere else).
            for (text, mods) in [
                (key(Key::RightArrow), ALT),
                (key(Key::Tab), NONE),
                (key(Key::Delete), NONE),
                (key(Key::F2), NONE),
                (text("a"), NONE),
                (text("a"), CTRL),
                (key(Key::Space), SHIFT),
            ] {
                assert_eq!(ql(os, &text, mods), None, "{os:?} {text:?} {mods:?}");
            }
        }
        // Those of a sound or a video, with the Korean input on too (a Mac types its letters).
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (text, mods, expected) in [
                (text("p"), NONE, QuickLookKey::Play),
                (text("P"), NONE, QuickLookKey::Play),
                (text("ㅔ"), NONE, QuickLookKey::Play),
                (text("m"), NONE, QuickLookKey::Mute),
                (text("ㅡ"), NONE, QuickLookKey::Mute),
                (key(Key::LeftArrow), SHIFT, QuickLookKey::Back),
                (key(Key::RightArrow), SHIFT, QuickLookKey::Ahead),
                (key(Key::UpArrow), NONE, QuickLookKey::Louder),
                (key(Key::DownArrow), NONE, QuickLookKey::Softer),
            ] {
                assert_eq!(ql(os, &text, mods), Some(expected), "{os:?} {text:?}");
            }
            assert_eq!(player_shortcut(QuickLookKey::Play, os), "P");
            assert_eq!(player_shortcut(QuickLookKey::Mute, os), "M");
        }
        // Finder's ⌘Y closes it as it opened it.
        assert_eq!(ql(Os::MacOs, "y", CMD), Some(QuickLookKey::Close));
        assert_eq!(ql(Os::Windows, "y", CTRL), None);
    }

    #[test]
    fn the_text_viewer_has_keys_of_its_own() {
        use TextKey as T;
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            let does = |text: &str, mods: Mods| text_key(text, mods, os);
            for (text, mods, expected) in [
                (key(Key::DownArrow), NONE, T::Down),
                (key(Key::PageUp), NONE, T::PageUp),
                (text(" "), NONE, T::PageDown),
                (text(" "), SHIFT, T::PageUp),
                (key(Key::Home), NONE, T::First),
                (key(Key::DownArrow), SHIFT, T::PickDown),
                (text("z"), ALT, T::Wrap),
                (key(Key::Escape), NONE, T::Back),
            ] {
                assert_eq!(
                    does(&text, mods),
                    Some(expected),
                    "{os:?} {text:?} {mods:?}"
                );
            }
            // A viewer writes nothing: a letter alone does nothing, nor does a key of the panes.
            for (text, mods) in [
                (text("a"), NONE),
                (key(Key::Delete), NONE),
                (key(Key::Return), NONE),
                (key(Key::F2), NONE),
                (text("v"), if os == Os::MacOs { CMD } else { CTRL }),
                (String::new(), NONE),
            ] {
                assert_eq!(does(&text, mods), None, "{os:?} {text:?} {mods:?}");
            }
        }
        for (os, text, mods, expected) in [
            (Os::Windows, text("f"), CTRL, T::Find),
            (Os::MacOs, text("f"), CMD, T::Find),
            (Os::Windows, key(Key::F3), SHIFT, T::FindPrevious),
            (Os::MacOs, text("g"), CMD_SHIFT, T::FindPrevious),
            (Os::Windows, text("g"), CTRL, T::GoToLine),
            (Os::MacOs, text("l"), CMD, T::GoToLine),
            (Os::Other, text("c"), CTRL, T::Copy),
            (Os::Windows, text("0"), CTRL, T::ActualSize),
            (Os::Windows, key(Key::F5), NONE, T::Reload),
            (Os::Windows, text("e"), CTRL, T::Encodings),
            (Os::MacOs, key(Key::UpArrow), CMD, T::First),
            (Os::MacOs, text("f"), CTL_CMD, T::FullScreen),
            (Os::Windows, text("w"), CTRL, T::Close),
        ] {
            assert_eq!(text_key(&text, mods, os), Some(expected), "{os:?} {text:?}");
        }
        assert_eq!(text_shortcut(T::Find, Os::Windows), "Ctrl+F");
        assert_eq!(text_shortcut(T::FindPrevious, Os::Windows), "Shift+F3");
        assert_eq!(text_shortcut(T::FindNext, Os::MacOs), "\u{2318}G");
        assert_eq!(text_shortcut(T::Wrap, Os::Windows), "Alt+Z");
    }

    #[test]
    fn the_window_that_compares_two_folders_has_keys_of_its_own() {
        use CompareKey as C;
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (text, mods, expected) in [
                (key(Key::DownArrow), NONE, C::Move(Way::Down, false)),
                (key(Key::DownArrow), SHIFT, C::Move(Way::Down, true)),
                (key(Key::LeftArrow), NONE, C::Fold),
                (text(" "), NONE, C::Skip),
                (key(Key::Delete), NONE, C::Delete),
                (key(Key::Return), NONE, C::Show),
                (key(Key::Escape), NONE, C::Back),
            ] {
                let does = compare_key(&text, mods, os);
                assert_eq!(does, Some(expected), "{os:?} {text:?} {mods:?}");
            }
            // Nothing starts with a letter alone.
            assert_eq!(compare_key("a", NONE, os), None);
        }
        for (key, windows, macos) in [
            (C::ToRight, "Ctrl+→", "⌘→"),
            (C::ToLeft, "Ctrl+←", "⌘←"),
            (C::Delete, "Delete", "⌘⌫"),
            (C::Again, "F5", "⌘R"),
            (C::Sync, "Ctrl+Enter", "⌘↩"),
            (C::Menu, "Shift+F10", "⌃↩"),
        ] {
            assert_eq!(compare_shortcut(key, Os::Windows), windows);
            assert_eq!(compare_shortcut(key, Os::MacOs), macos);
        }
    }

    #[test]
    fn the_window_that_finds_duplicates_has_keys_of_its_own() {
        use DupsKey as D;
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (text, mods, expected) in [
                (key(Key::DownArrow), NONE, D::Move(dups::Way::Down)),
                (key(Key::DownArrow), CTRL, D::Move(dups::Way::GroupAfter)),
                (text(" "), NONE, D::Toggle),
                (key(Key::Delete), NONE, D::Trash),
                (key(Key::Return), NONE, D::Show),
                (key(Key::Escape), NONE, D::Back),
            ] {
                let does = dups_key(&text, mods, os);
                assert_eq!(does, Some(expected), "{os:?} {text:?} {mods:?}");
            }
            // Nothing starts with a letter alone.
            assert_eq!(dups_key("a", NONE, os), None);
        }
        for (key, windows, macos) in [
            (D::Trash, "Delete", "⌘⌫"),
            (D::Find, "F5", "⌘R"),
            (D::Menu, "Shift+F10", "⌃↩"),
            (D::Close, "Ctrl+W", "⌘W"),
        ] {
            assert_eq!(dups_shortcut(key, Os::Windows), windows);
            assert_eq!(dups_shortcut(key, Os::MacOs), macos);
        }
    }

    #[test]
    fn the_window_of_what_takes_the_room_has_keys_of_its_own() {
        use UsageKey as U;
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            for (text, mods, expected) in [
                (key(Key::DownArrow), NONE, U::Down),
                (key(Key::End), NONE, U::Last),
                (key(Key::Return), NONE, U::Enter),
                (key(Key::Backspace), NONE, U::Leave),
                (key(Key::Escape), NONE, U::Close),
            ] {
                let does = usage_key(&text, mods, os);
                assert_eq!(does, Some(expected), "{os:?} {text:?} {mods:?}");
            }
            // Nothing is deleted from here, and nothing starts with a letter alone.
            for (text, mods) in [
                (key(Key::Delete), NONE),
                (key(Key::Delete), SHIFT),
                (key(Key::Backspace), CTRL),
                (text("a"), NONE),
            ] {
                assert_eq!(usage_key(&text, mods, os), None, "{os:?} {text:?}");
            }
        }
        for (key, windows, macos) in [
            (U::Leave, "Alt+↑", "⌘↑"),
            (U::Show, "Ctrl+Enter", "⌘↩"),
            (U::Again, "F5", "⌘R"),
            (U::Menu, "Shift+F10", "⌃↩"),
            (U::Close, "Ctrl+W", "⌘W"),
        ] {
            assert_eq!(usage_shortcut(key, Os::Windows), windows);
            assert_eq!(usage_shortcut(key, Os::MacOs), macos);
        }
        // The same keys go to the folder above in a list.
        for (os, mods) in [(Os::Windows, ALT), (Os::Other, ALT), (Os::MacOs, CMD)] {
            let up = key(Key::UpArrow);
            assert_eq!(command_for(&up, mods, os), Some(Command::Up));
            assert_eq!(usage_key(&up, mods, os), Some(U::Leave));
        }
    }

    #[test]
    fn the_table_of_new_names_has_one_key_of_its_own() {
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            let does = |key: Key, mods: Mods| batch_key(&self::key(key), mods, os);
            assert_eq!(does(Key::F2, NONE), Some(BatchKey::Edit));
            // Enter gives all of them their names, also where it renames in a list.
            for (key, mods) in [(Key::Return, NONE), (Key::F2, SHIFT), (Key::F2, CTRL)] {
                assert_eq!(does(key, mods), None, "{os:?} {mods:?}");
            }
            assert_eq!(batch_shortcut(BatchKey::Edit, os), "F2");
        }
    }

    #[test]
    fn a_field_of_the_text_viewer_keeps_the_keys_it_needs() {
        use TextKey as T;
        let does = |text: &str, mods: Mods| text_field_key(text, mods, Os::Windows);
        // Typing, moving in what is typed, copying of it.
        for (text, mods) in [
            (text("a"), NONE),
            (text("A"), SHIFT),
            (text(" "), NONE),
            (text(" "), SHIFT),
            (text("z"), ALT),
            (key(Key::LeftArrow), NONE),
            (key(Key::Home), NONE),
            (key(Key::DownArrow), SHIFT),
            (text("a"), CTRL),
            (text("c"), CTRL),
            (key(Key::Return), NONE),
            // Letters of other layouts, with Shift and Alt.
            (text("Z"), Mods { alt: true, ..SHIFT }),
            (text("ł"), ALT),
        ] {
            assert_eq!(does(&text, mods), None, "{text:?} {mods:?}");
        }
        for (text, mods, expected) in [
            (key(Key::Return), SHIFT, T::FindPrevious),
            (key(Key::F3), NONE, T::FindNext),
            (key(Key::Escape), NONE, T::Back),
            (key(Key::PageDown), NONE, T::PageDown),
            (text("g"), CTRL, T::GoToLine),
            (text("f"), CTRL, T::Find),
        ] {
            assert_eq!(does(&text, mods), Some(expected), "{text:?} {mods:?}");
        }
    }

    #[test]
    fn the_pdf_viewer_has_keys_of_its_own() {
        use PdfKey as P;
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            let does = |text: &str, mods: Mods| pdf_key(text, mods, os);
            for (text, mods, expected) in [
                (key(Key::DownArrow), NONE, P::Down),
                (key(Key::LeftArrow), NONE, P::Left),
                (key(Key::PageUp), NONE, P::ScreenUp),
                (text(" "), NONE, P::ScreenDown),
                (text(" "), SHIFT, P::ScreenUp),
                (key(Key::Home), NONE, P::First),
                (key(Key::Escape), NONE, P::Back),
                // Ctrl on Windows and Linux, ⌘ on macOS.
                (key(Key::PageDown), CTRL, P::NextPage),
                (text("="), CTRL, P::Larger),
                (text("+"), CTRL_SHIFT, P::Larger),
                (text("0"), CTRL, P::FitPage),
                (text("1"), CTRL, P::ActualSize),
                (text("2"), CTRL, P::FitWidth),
                (text("3"), CTRL, P::Pairs),
                (text("a"), CTRL, P::PickAll),
                (text("c"), CTRL, P::Copy),
                (text("f"), CTRL, P::Find),
                (text("w"), CTRL, P::Close),
            ] {
                assert_eq!(
                    does(&text, mods),
                    Some(expected),
                    "{os:?} {text:?} {mods:?}"
                );
            }
            // A viewer writes nothing: a letter alone does nothing, nor does a key of the panes.
            for (text, mods) in [
                (text("a"), NONE),
                (key(Key::Delete), NONE),
                (key(Key::Return), NONE),
                (key(Key::F2), NONE),
                (text("v"), CTRL),
                (String::new(), NONE),
            ] {
                assert_eq!(does(&text, mods), None, "{os:?} {text:?} {mods:?}");
            }
        }
        for (os, text, mods, expected) in [
            (Os::Windows, key(Key::F3), NONE, P::FindNext),
            (Os::MacOs, text("g"), CMD_SHIFT, P::FindPrevious),
            (Os::Windows, text("g"), CTRL, P::GoToPage),
            (Os::MacOs, text("l"), CMD, P::GoToPage),
            (Os::Windows, key(Key::End), CTRL, P::Last),
            (Os::MacOs, key(Key::DownArrow), CMD, P::Last),
            (Os::Other, key(Key::F4), NONE, P::Side),
            (Os::MacOs, text("t"), CMD_OPT, P::Side),
            (Os::Windows, key(Key::F5), NONE, P::Reload),
            (Os::MacOs, text("f"), CTL_CMD, P::FullScreen),
        ] {
            assert_eq!(pdf_key(&text, mods, os), Some(expected), "{os:?} {text:?}");
        }
        assert_eq!(pdf_shortcut(P::Find, Os::Windows), "Ctrl+F");
        assert_eq!(pdf_shortcut(P::Side, Os::Windows), "F4");
        assert_eq!(pdf_shortcut(P::FindNext, Os::MacOs), "\u{2318}G");
    }

    #[test]
    fn a_field_of_the_pdf_viewer_keeps_the_keys_it_needs() {
        use PdfKey as P;
        let does = |text: &str, mods: Mods| pdf_field_key(text, mods, Os::Windows);
        // Typing (a password may have spaces), moving in what is typed, copying of it.
        for (text, mods) in [
            (text("a"), NONE),
            (text(" "), NONE),
            (text(" "), SHIFT),
            (key(Key::LeftArrow), NONE),
            (key(Key::Home), NONE),
            (text("a"), CTRL),
            (text("c"), CTRL),
            (key(Key::Return), NONE),
        ] {
            assert_eq!(does(&text, mods), None, "{text:?} {mods:?}");
        }
        for (text, mods, expected) in [
            (key(Key::Return), SHIFT, P::FindPrevious),
            (key(Key::F3), NONE, P::FindNext),
            (key(Key::Escape), NONE, P::Back),
            (key(Key::PageDown), NONE, P::ScreenDown),
            (text("g"), CTRL, P::GoToPage),
        ] {
            assert_eq!(does(&text, mods), Some(expected), "{text:?} {mods:?}");
        }
    }

    #[test]
    fn the_photo_viewer_has_keys_of_its_own() {
        use ViewerKey as V;
        for os in [Os::Windows, Os::MacOs, Os::Other] {
            let does = |text: &str, mods: Mods| viewer_key(text, mods, os);
            for (text, mods, expected) in [
                (key(Key::LeftArrow), NONE, V::Previous),
                (key(Key::Backspace), NONE, V::Previous),
                (key(Key::PageDown), NONE, V::Next),
                (key(Key::End), NONE, V::Last),
                (text("+"), NONE, V::Larger),
                // The US layout's + key, as Slint tells it.
                (text("+"), SHIFT, V::Larger),
                (text("="), NONE, V::Larger),
                (text("-"), NONE, V::Smaller),
                (key(Key::DownArrow), NONE, V::Down),
                (key(Key::LeftArrow), SHIFT, V::PanLeft),
                (text("r"), NONE, V::TurnRight),
                (text("R"), SHIFT, V::TurnLeft),
                // Caps Lock, and the Korean input of a Mac.
                (text("R"), NONE, V::TurnRight),
                (text("\u{3131}"), NONE, V::TurnRight),
                (text("\u{3132}"), SHIFT, V::TurnLeft),
                (text("\u{3151}"), NONE, V::Facts),
                (text(" "), NONE, V::Slideshow),
                (key(Key::Escape), NONE, V::Back),
            ] {
                assert_eq!(
                    does(&text, mods),
                    Some(expected),
                    "{os:?} {text:?} {mods:?}"
                );
            }
            // The panes' keys are not the viewer's: nothing is deleted or renamed from it.
            for (text, mods) in [
                (key(Key::Delete), NONE),
                (key(Key::F2), NONE),
                (key(Key::Tab), NONE),
                (text("c"), CTRL),
                (text("a"), NONE),
                (key(Key::LeftArrow), ALT),
                (String::new(), ALT),
            ] {
                assert_eq!(does(&text, mods), None, "{os:?} {text:?} {mods:?}");
            }
        }
        for (os, text, mods, expected) in [
            (Os::Windows, key(Key::F11), NONE, V::FullScreen),
            (Os::Windows, text("0"), CTRL, V::Fit),
            (Os::Windows, text("w"), CTRL, V::Close),
            (Os::Windows, key(Key::Return), ALT, V::Facts),
            (Os::Other, key(Key::F5), NONE, V::Slideshow),
            // Preview's: the actual size is on 0 there.
            (Os::MacOs, text("0"), CMD, V::Actual),
            (Os::MacOs, text("9"), CMD, V::Fit),
            (Os::MacOs, text("l"), CMD, V::TurnLeft),
            (Os::MacOs, text("f"), CTL_CMD, V::FullScreen),
        ] {
            assert_eq!(
                viewer_key(&text, mods, os),
                Some(expected),
                "{os:?} {text:?}"
            );
        }
        assert_eq!(viewer_shortcut(V::Next, Os::Windows), "→");
        assert_eq!(viewer_shortcut(V::Larger, Os::MacOs), "+");
        assert_eq!(viewer_shortcut(V::TurnLeft, Os::Windows), "Shift+R");
        assert_eq!(viewer_shortcut(V::FullScreen, Os::Windows), "F11");
        assert_eq!(viewer_shortcut(V::FullScreen, Os::MacOs), "⌃⌘F");
    }

    #[test]
    fn each_key_of_the_photo_viewer_does_one_thing() {
        for own in [WINDOWS_VIEWER, MACOS_VIEWER] {
            let all: Vec<&(Chord, ViewerKey)> = VIEWER.iter().chain(own).collect();
            for (i, (chord, _)) in all.iter().enumerate() {
                assert!(
                    all[i + 1..].iter().all(|(other, _)| other != chord),
                    "{}",
                    label(*chord, Os::Windows)
                );
            }
        }
    }
}
