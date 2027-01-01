//! The menus of a pane's list and of what the list does, drawn by the app (THEME-07,
//! [`super::menu`]) as the 보기 menu is ([`super::view_menu`]):
//!
//! - [`row_menu`], the menu of the items chosen (a right press on one, the menu key, Linux's
//!   Shift+F10, macOS's ⌃↩, a long press): move and copy first (OPS-05), then the clipboard,
//!   and 속성 last, as in File Explorer, each command with its key (KEY-03); in the trash
//!   (NAV-16) 복원, 위치를 골라 꺼내기… and 영구 삭제… alone, in an archive what only reads (ARC-01),
//!   and 열기 alone on a drive of 내 PC; in a collection (FIND-07) 모음에서 빼기 and 원본을 휴지통으로
//!   보내기 in the place of what deletes in a folder. Each has 라벨과 태그 ▸ (META), which is off where
//!   nothing can have a label;
//! - [`blank_menu`], the menu of the part of the list without items, the folder's: a new folder
//!   or file there, a paste, 되돌리기 and 다시 실행, 새로 고침 (NAV-13), a terminal there (OPS-11)
//!   and the folder's own 속성, and 툴바 보이기 while the toolbar is hidden (LAY-10); a collection's has
//!   a paste, which adds, and 없는 항목 모두 빼기;
//! - [`drop_menu`], the menu of a drop that asks what to do (놓을 때 묻기, DND-04);
//! - [`open_with_menu`], the apps that can open a file (연결 프로그램, macOS);
//! - [`visits_menu`], the visit history under 뒤로 and 앞으로 (NAV-04).
//!
//! Each makes its items from what the window shows as the menu opens, in the window's words
//! (`word`, a key of `ui/tr.slint`) and with the keys the window shows (`key`, a property of the
//! `Shortcuts` global; empty for a command without one, and a command the system has no key for
//! is left out where the menu Slint drew left it out: 잘라내기, 여기로 이동, 더 많은 옵션 표시).
//! Each item's [`MenuId`](super::menu::MenuId) says what it does, which the glue
//! (`controller::menus`) carries out with the window's own callbacks:
//!
//! - the item and folder menus: the name of the window's command it runs for the pane the menu
//!   is of (`pane-menu-command`): `move`, `copy`, `cut`, `copy-files`, `paste-into`,
//!   `paste-move-into`, `copy-path-N`, `link-N`, `share`, `new-file`, `open`, `open-location`, `run-as-admin`,
//!   `open-with`, `open-as-archive`, `open-in-app`, `unpack`, `unpack-all`, `unpack-here`, `unpack-named`, `unpack-to`, `pack`, `pack-here`, `convert:WAY` (바꾸기), `quick-look`, `view`, `open-terminal`, `add-favorite`, `rename`, `compose-names`, `compare-folders`, `find-dups`, `delete`,
//!   `delete-permanently`, `properties`, `system-properties`, `more-options`, in the trash
//!   `restore`, `restore-elsewhere`, `delete-from-trash`, about collections `collect:NAME` (모음에 담기),
//!   `collect-new`, `trash-originals`, about labels and tags `label:KEY`, `label-off`, `tag:NAME`, `tags`,
//!   `label-names` ([`StickerAsk`](super::StickerAsk)); and `new-folder`, `paste`,
//!   `paste-move`, `undo`, `redo`, `refresh`, `folder-dups`, `folder-usage`, `folder-terminal`, `folder-properties`,
//!   `folder-more-options`, `toggle-toolbar`, in the trash `empty-trash` and `restore-all`, in a collection
//!   `take-out-missing`. Each gives the keys to the panes once the menu has closed, as the menus Slint
//!   drew did;
//! - the drop's: `move`, `copy`, `link`, `pack` or `cancel` (`drop-menu-chosen`);
//! - the apps': `app:N` (`open-with-chosen`);
//! - the visits': `visit:WAY:N` (`visit-chosen`).

use rf_archive::NameEncoding;
use rf_vfs::convert::{MediaFormat, PictureFormat, What};

use super::archive::encoding_menu;
use super::menu::MenuItem;
use super::stickers::{StickerAsk, StickerMenu};
use super::view_menu::PATH_FORMS;
use crate::convert::{ConvertOffer, command, every_way, media, picture};
use crate::stickers::Label;
use crate::stickers::past::Said;

/// What the menus of a list offer, as the window has it as the menu opens (`ItemMenu`, the
/// pane's place, `Shortcuts.copy-path-form`).
#[allow(
    clippy::struct_excessive_bools,
    reason = "what the items chosen are and what the window can do, each yes or no"
)]
#[derive(Clone, Debug, PartialEq)]
pub struct ListMenuFacts {
    /// What the list shows (`PaneView.place`): 0 a folder, 1 the trash, 2 내 PC, 3 a collection, 4 what has
    /// one label, 5 what has one tag.
    pub place: i32,
    /// One file: 연결 프로그램으로 열기….
    pub one_file: bool,
    /// One program the system runs as administrator: 관리자 권한으로 실행.
    pub runnable: bool,
    /// One folder: 터미널에서 열기.
    pub one_folder: bool,
    /// The system has a file manager of its own: 탐색기로 열기 after 터미널에서 열기.
    pub system_files: bool,
    /// One item that is a folder itself: 즐겨찾기에 추가.
    pub one_dir: bool,
    /// One item: OS 속성 창 열기.
    pub one_item: bool,
    /// The list shows what is below the folder, however deep (FIND): nothing is made in it, and
    /// one item has 파일 위치 열기.
    pub deep: bool,
    /// The items chosen are in more than one folder: no menu of the system's is theirs.
    pub scattered: bool,
    /// Items of the trash whose places the trash keeps: 복원.
    pub can_restore: bool,
    /// The trash holds nothing: 휴지통 비우기… cannot be chosen.
    pub trash_empty: bool,
    /// The trash keeps the place of some of its items: 모두 복원 can be chosen.
    pub trash_restores: bool,
    /// Drives of 내 PC that the user takes away: 꺼내기.
    pub can_eject: bool,
    /// The encoding of the names in the archive the list shows; `None` in a folder.
    pub encoding: Option<NameEncoding>,
    /// One file that opens as an archive when asked to: 압축 파일로 열기.
    pub as_archive: bool,
    /// One archive that opens as a folder otherwise: 기본 프로그램으로 열기.
    pub in_app: bool,
    /// A picture is among the items: 사진 뷰어로 보기.
    pub photos: bool,
    /// One file that may be a text: 텍스트 뷰어로 보기.
    pub text: bool,
    /// One PDF file: PDF 뷰어로 보기.
    pub pdf: bool,
    /// A folder, or a name with split letters: 풀어진 이름 합치기….
    pub joins: bool,
    /// Two folders: 두 폴더 비교….
    pub compares: bool,
    /// Folders: 중복 파일 찾기….
    pub dups: bool,
    /// Archives to unpack: 알아서 풀기 and 압축 풀기 ▸, with the title of ‘이름’ 폴더에 풀기.
    pub unpack: Option<String>,
    /// Items to pack: 압축하기… and the title of ‘이름’.zip으로 압축.
    pub pack: Option<String>,
    /// Files that can be made into others: 바꾸기 ▸.
    pub convert: Option<ConvertOffer>,
    /// The system shares items through a picker of its own (macOS): 공유….
    pub shares: bool,
    /// The kinds of link 링크 만들기 ▸ offers, each its title and whether it can be made now;
    /// none for no 링크 만들기 ▸.
    pub links: Vec<(String, bool)>,
    /// The names of the collections that the items can go into: 모음에 담기 ▸.
    pub collections: Vec<String>,
    /// The labels and tags of the items, which can have some: 라벨과 태그 ▸.
    pub stickers: Option<StickerMenu>,
    /// Something to undo, or to do again, and no undo or redo under way.
    pub can_undo: bool,
    /// What is undone when that is a change of labels or tags.
    pub undoes: Option<Said>,
    pub can_redo: bool,
    /// The toolbar shows; while it does not, the folder's menu offers 툴바 보이기.
    pub toolbar_shown: bool,
    /// The clipboard holds files: 붙여넣기 and 여기로 이동 can be chosen.
    pub can_paste: bool,
    /// The collection has items whose originals are gone: 없는 항목 모두 빼기 can be chosen.
    pub missing: bool,
    /// The form of 경로 복사 its key copies (`PathForm::number`), −1 for none.
    pub copy_path_form: i32,
}

impl Default for ListMenuFacts {
    /// A folder's list, one file chosen, the clipboard empty, the toolbar shown.
    fn default() -> ListMenuFacts {
        ListMenuFacts {
            place: 0,
            one_file: true,
            runnable: false,
            one_folder: false,
            system_files: false,
            one_dir: false,
            one_item: true,
            deep: false,
            scattered: false,
            can_restore: false,
            trash_empty: false,
            trash_restores: false,
            can_eject: false,
            encoding: None,
            as_archive: false,
            in_app: false,
            photos: false,
            text: false,
            pdf: false,
            joins: false,
            compares: false,
            dups: false,
            unpack: None,
            pack: None,
            convert: None,
            shares: false,
            links: Vec::new(),
            collections: Vec::new(),
            stickers: None,
            can_undo: false,
            undoes: None,
            can_redo: false,
            toolbar_shown: true,
            can_paste: false,
            missing: false,
            copy_path_form: -1,
        }
    }
}

/// What the menu of a drop that asks offers: what the drag allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is one item of the menu, and they do not depend on each other"
)]
pub struct DropMenuFacts {
    /// 여기로 이동, 여기로 복사 and 여기에 링크 만들기.
    pub moves: bool,
    pub copies: bool,
    pub links: bool,
    /// 압축해서 넣기.
    pub packs: bool,
}

/// One line of the visit history's menu, as Rust made it (`ui_bridge::visit_rows`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisitLine {
    /// The folder's name and the folder it is in.
    pub title: String,
    /// 0 a folder behind, 1 one ahead, −1 the current one (in the menu of the key: checked and
    /// off).
    pub way: i32,
    /// Its place in that way's list, the nearest 0.
    pub index: i32,
}

/// What makes the items of the menus of a list: the facts, the words and the keys.
struct Maker<'a> {
    f: &'a ListMenuFacts,
    word: &'a dyn Fn(&str) -> String,
    key: &'a dyn Fn(&str) -> String,
}

impl Maker<'_> {
    /// The item `id` titled `title`, with the key of the `Shortcuts` property `key` (none for
    /// an empty name).
    fn command(&self, id: &str, title: &str, key: &str) -> MenuItem {
        let shortcut = if key.is_empty() {
            String::new()
        } else {
            (self.key)(key)
        };
        MenuItem::item(id, (self.word)(title)).with_shortcut(shortcut)
    }

    /// Whether the system has a key for the `Shortcuts` property `key`: where it has none, the
    /// command is not its (잘라내기 on macOS, 여기로 이동 but on macOS, 더 많은 옵션 표시 but on
    /// Windows).
    fn has(&self, key: &str) -> bool {
        !(self.key)(key).is_empty()
    }

    /// 새 파일 ▸ and its kinds of file, each made through its name window.
    fn new_file(&self) -> MenuItem {
        MenuItem::submenu(
            (self.word)("command-new-file"),
            vec![self.command("new-file", "command-new-text-file", "")],
        )
    }

    /// 붙여넣기 (`paste`) and, where the system has it, 여기로 이동 (`paste_move`), off while the
    /// clipboard holds no files.
    fn paste(&self, paste: &str, paste_move: &str) -> Vec<MenuItem> {
        let mut items = vec![
            self.command(paste, "command-paste", "paste")
                .enabled_if(self.f.can_paste),
        ];
        if self.has("paste-move") {
            items.push(
                self.command(paste_move, "command-paste-move", "paste-move")
                    .enabled_if(self.f.can_paste),
            );
        }
        items
    }

    /// 경로 복사 ▸: its forms, the key beside the one its key copies.
    fn copy_path(&self) -> MenuItem {
        let forms = PATH_FORMS
            .iter()
            .enumerate()
            .map(|(i, &title)| {
                let keyed = i32::try_from(i).is_ok_and(|i| i == self.f.copy_path_form);
                self.command(
                    &format!("copy-path-{i}"),
                    title,
                    if keyed { "copy-path" } else { "" },
                )
            })
            .collect();
        MenuItem::submenu((self.word)("command-copy-path"), forms)
    }

    /// 압축 파일로 열기 and 기본 프로그램으로 열기, for a file 열기 opens the other way.
    fn archive_ways(&self) -> Vec<MenuItem> {
        let f = self.f;
        let ways = [
            (f.as_archive, "open-as-archive", "command-open-as-archive"),
            (f.in_app, "open-in-app", "command-open-in-app"),
        ];
        ways.into_iter()
            .filter(|(offered, ..)| *offered)
            .map(|(_, id, title)| self.command(id, title, ""))
            .collect()
    }

    /// 사진 뷰어로 보기, for items with a picture among them, or PDF 뷰어로 보기 or 텍스트 뷰어로 보기.
    fn viewer(&self) -> Option<MenuItem> {
        let title = if self.f.photos {
            "command-show-photos"
        } else if self.f.pdf {
            "command-show-pdf"
        } else if self.f.text {
            "command-show-text"
        } else {
            return None;
        };
        Some(self.command("view", title, "view"))
    }

    /// 압축하기… and ‘이름’.zip으로 압축, for items that can be packed.
    fn pack(&self) -> Vec<MenuItem> {
        let Some(here) = &self.f.pack else {
            return Vec::new();
        };
        vec![
            self.command("pack", "command-pack", "pack"),
            MenuItem::item("pack-here", here.as_str()),
        ]
    }

    /// 바꾸기 ▸, with what the files can be made into ([`convert_menu`]).
    fn convert(&self) -> Option<MenuItem> {
        let offer = self.f.convert.as_ref()?;
        let title = (self.word)("command-convert");
        Some(MenuItem::submenu(title, convert_menu(offer, self.word)))
    }

    /// 알아서 풀기, which is `auto`, and 압축 풀기 ▸, with the other ways, for archives.
    fn unpack(&self, auto: MenuItem) -> Vec<MenuItem> {
        let Some(named) = &self.f.unpack else {
            return Vec::new();
        };
        let ways = vec![
            self.command("unpack-here", "command-unpack-here", ""),
            MenuItem::item("unpack-named", named.as_str()),
            self.command("unpack-to", "command-unpack-to", ""),
        ];
        vec![
            auto,
            MenuItem::submenu((self.word)("command-unpack-ways"), ways),
        ]
    }

    /// The menu of items in an archive, which are only read: nothing that changes them, or that
    /// takes a file of the disk.
    fn archive_items(&self) -> Vec<MenuItem> {
        let f = self.f;
        let mut items = vec![
            self.command("unpack", "command-unpack-beside", "unpack"),
            self.command("copy", "command-copy-to", "copy-to"),
            MenuItem::separator(),
            self.command("copy-files", "command-copy", "copy"),
            self.copy_path(),
            MenuItem::separator(),
            self.command("open", "command-open", "open"),
        ];
        items.extend(self.archive_ways());
        if f.deep && f.one_item {
            items.push(self.command("open-location", "command-open-location", "open-location"));
        }
        items.push(self.command("quick-look", "command-quick-look", "quick-look"));
        items.extend(self.viewer());
        items.extend([
            self.stickers(),
            MenuItem::separator(),
            self.command("properties", "command-properties", "properties"),
        ]);
        items
    }

    /// 모음에 담기 ▸: the collections, and a new one.
    fn collect(&self) -> MenuItem {
        let mut ways: Vec<MenuItem> = self
            .f
            .collections
            .iter()
            .map(|name| MenuItem::item(format!("collect:{name}"), name.as_str()))
            .collect();
        if !ways.is_empty() {
            ways.push(MenuItem::separator());
        }
        ways.push(self.command("collect-new", "command-new-collection", ""));
        MenuItem::submenu((self.word)("command-collect"), ways)
    }

    /// 라벨과 태그 ▸: the seven labels with their colors, what takes them off, the window with the tags and the
    /// tags that are used most, and the names of the labels. Off where nothing can have one.
    fn stickers(&self) -> MenuItem {
        let title = (self.word)("command-stickers");
        let Some(shown) = &self.f.stickers else {
            return MenuItem::submenu(title, Vec::new()).enabled_if(false);
        };
        let mut items: Vec<MenuItem> = Label::ALL
            .into_iter()
            .zip(&shown.labels)
            .map(|(label, (name, all))| {
                MenuItem::item(StickerAsk::Label(Some(label)).id(), name.as_str())
                    .with_shortcut((self.key)(&format!("label-{}", label.number())))
                    .checked_if(*all)
                    .with_swatch(label)
            })
            .collect();
        items.extend([
            self.command("label-off", "command-label-off", "label-off")
                .enabled_if(shown.labelled),
            MenuItem::separator(),
            self.command("tags", "command-tags", "edit-tags"),
        ]);
        let tags = shown.tags.iter().map(|(tag, all)| {
            MenuItem::item(StickerAsk::Tag(tag.clone()).id(), tag.text()).checked_if(*all)
        });
        items.extend(tags);
        items.extend([
            MenuItem::separator(),
            self.command("label-names", "command-label-names", ""),
        ]);
        MenuItem::submenu(title, items)
    }

    /// What takes the items away: into the trash or for good in a folder; out of the list in a
    /// collection, or off them in the list of a label, whose originals go to the trash only by a command
    /// that says so.
    fn deletes(&self) -> [MenuItem; 2] {
        let takes_out = match self.f.place {
            3 => Some("command-take-out"),
            4 => Some("command-label-off"),
            5 => Some("command-tag-off"),
            _ => None,
        };
        if let Some(takes_out) = takes_out {
            return [
                self.command("delete", takes_out, "trash"),
                self.command("trash-originals", "command-trash-originals", ""),
            ];
        }
        [
            self.command("delete", "command-trash", "trash"),
            self.command(
                "delete-permanently",
                "command-delete-permanently",
                "delete-permanently",
            ),
        ]
    }

    /// The menu of a folder's items, and of those of a list of many places.
    fn folder_items(&self) -> Vec<MenuItem> {
        let f = self.f;
        // The items of many folders: the list has no folder of its own.
        let gathers = f.deep || is_gathered_place(f.place);
        let mut items = vec![
            self.command("move", "command-move-to", "move-to"),
            self.command("copy", "command-copy-to", "copy-to"),
            MenuItem::separator(),
        ];
        if self.has("cut") {
            items.push(self.command("cut", "command-cut", "cut"));
        }
        items.push(self.command("copy-files", "command-copy", "copy"));
        // Into the folder chosen; into the list's own but in a list of many folders.
        if !gathers || f.one_dir {
            items.extend(self.paste("paste-into", "paste-move-into"));
        }
        items.push(self.copy_path());
        if !f.links.is_empty() {
            let links = f
                .links
                .iter()
                .enumerate()
                .map(|(i, (title, enabled))| {
                    MenuItem::item(format!("link-{i}"), title.as_str()).enabled_if(*enabled)
                })
                .collect();
            items.push(MenuItem::submenu((self.word)("command-create-link"), links));
        }
        if f.shares {
            items.push(self.command("share", "command-share", ""));
        }
        if !gathers {
            items.push(self.new_file());
        }
        items.extend([
            MenuItem::separator(),
            self.command("open", "command-open", "open"),
        ]);
        if gathers && f.one_item {
            items.push(self.command("open-location", "command-open-location", "open-location"));
        }
        if f.runnable {
            items.push(self.command("run-as-admin", "command-run-as-admin", ""));
        }
        items.extend(self.archive_ways());
        items.extend(self.unpack(self.command("unpack", "command-unpack", "unpack")));
        if f.one_file {
            items.push(self.command("open-with", "command-open-with", ""));
        }
        items.push(self.command("quick-look", "command-quick-look", "quick-look"));
        items.extend(self.viewer());
        if f.one_folder {
            items.push(self.command("open-terminal", "command-open-terminal", "open-terminal"));
            if f.system_files {
                items.push(self.command("open-system-files", "command-system-files", ""));
            }
        }
        if f.one_dir {
            items.push(self.command("add-favorite", "command-add-favorite", ""));
        }
        items.push(self.stickers());
        items.push(self.collect());
        items.extend(self.pack());
        items.extend(self.convert());
        // Several get their names in a window of their own (REN).
        let rename = if f.one_item {
            "command-rename"
        } else {
            "command-rename-many"
        };
        items.push(self.command("rename", rename, "rename"));
        if f.joins {
            items.push(self.command("compose-names", "command-compose-names", ""));
        }
        if f.compares {
            let compare = self.command("compare-folders", "command-compare", "compare-folders");
            items.push(compare);
        }
        if f.dups {
            items.push(self.command("find-dups", "command-dups", "find-dups"));
        }
        items.push(MenuItem::separator());
        items.extend(self.deletes());
        items.extend([
            MenuItem::separator(),
            // The app's own window (OPS-06), then the system's.
            self.command("properties", "command-properties", "properties"),
        ]);
        if f.one_item {
            items.push(self.command("system-properties", "command-system-properties", ""));
        }
        if self.has("system-menu") && !f.scattered {
            items.extend([
                MenuItem::separator(),
                self.command("more-options", "command-more-options", "system-menu"),
            ]);
        }
        items
    }
}

/// The menu of the items chosen in a list (`facts.place` says which list), in the words of
/// `word` and with the keys of `key`.
pub fn row_menu(
    facts: &ListMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    let m = Maker {
        f: facts,
        word,
        key,
    };
    match facts.place {
        // The trash's items: back where they were (when the trash keeps that place), out to a
        // folder the user chooses, or deleted for good after a question; nothing that writes
        // into a folder, nor reads the item.
        1 => vec![
            m.command("restore", "command-restore", "")
                .enabled_if(facts.can_restore),
            m.command("restore-elsewhere", "command-restore-to", ""),
            m.stickers(),
            MenuItem::separator(),
            m.command("delete-from-trash", "command-delete-from-trash", "trash"),
        ],
        // A drive of 내 PC opens at its top folder, and one that the user takes away is ejected.
        2 => {
            let mut items = vec![
                m.command("open", "command-open", "open"),
                m.command(super::USAGE_COMMAND, "command-usage", "")
                    .enabled_if(facts.one_item),
                m.stickers(),
            ];
            if facts.can_eject {
                items.extend([
                    MenuItem::separator(),
                    m.command(super::EJECT_COMMAND, "command-eject", ""),
                ]);
            }
            items
        }
        0 if facts.encoding.is_some() => m.archive_items(),
        place if place == 0 || is_gathered_place(place) => m.folder_items(),
        // A list of no place the window knows has no menu (none shows).
        _ => Vec::new(),
    }
}

/// Whether the list of the number `place` has items of many places: a collection, or what has one label or
/// one tag.
pub(super) fn is_gathered_place(place: i32) -> bool {
    matches!(place, 3..=5)
}

/// The menu of the part of a list without items (`facts.place` says which list), in the words
/// of `word` and with the keys of `key`.
pub fn blank_menu(
    facts: &ListMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    let m = Maker {
        f: facts,
        word,
        key,
    };
    let folder = facts.place == 0;
    let on_disk = folder && facts.encoding.is_none();
    let mut items = Vec::new();
    // The trash's own, as the strip above its list has them: it is emptied after a question that
    // says what goes.
    if facts.place == 1 {
        items.extend([
            m.command("empty-trash", "command-empty-trash", "empty-trash")
                .enabled_if(!facts.trash_empty),
            m.command("restore-all", "command-restore-all", "")
                .enabled_if(facts.trash_restores),
            MenuItem::separator(),
        ]);
    }
    if is_gathered_place(facts.place) {
        items.extend([
            m.command("paste", "command-paste", "paste")
                .enabled_if(facts.can_paste),
            m.command("take-out-missing", "command-take-out-missing", "")
                .enabled_if(facts.missing),
            MenuItem::separator(),
        ]);
    }
    if on_disk && !facts.deep {
        items.extend([
            m.command("new-folder", "command-new-folder", "new-folder"),
            m.new_file(),
            MenuItem::separator(),
        ]);
        items.extend(m.paste("paste", "paste-move"));
    }
    // The whole archive the list is in, whatever is chosen: no key beside it, since its key takes
    // the chosen items when there are some.
    if folder && facts.encoding.is_some() && facts.unpack.is_some() {
        items.extend(m.unpack(m.command("unpack-all", "command-unpack", "")));
        items.push(MenuItem::separator());
    }
    let undo = match facts.undoes {
        None => m.command("undo", "command-undo", "undo"),
        Some(Said::Label) => m.command("undo", "command-undo-label", "undo"),
        Some(Said::Tags) => m.command("undo", "command-undo-tags", "undo"),
    };
    items.extend([
        undo.enabled_if(facts.can_undo),
        m.command("redo", "command-redo", "redo")
            .enabled_if(facts.can_redo),
        MenuItem::separator(),
        m.command("refresh", "command-refresh", "refresh"),
    ]);
    if folder {
        items.push(m.command("search", "command-search", "search"));
        if on_disk {
            items.extend([
                m.command("folder-dups", "command-dups", ""),
                m.command("folder-usage", "command-usage", ""),
            ]);
        }
        if let Some(encoding) = facts.encoding {
            items.push(encoding_menu(encoding, word, &str::to_owned));
        }
        // The folder's, whatever is chosen: no key beside them, since their keys (Shift+F4,
        // Alt+Enter, ⌘I) act on the chosen items when there are some.
        if on_disk {
            items.push(m.command("folder-terminal", "command-open-terminal", ""));
        }
        if on_disk && facts.system_files {
            items.push(m.command("folder-system-files", "command-system-files", ""));
        }
        items.extend([
            MenuItem::separator(),
            m.command("folder-properties", "command-properties", ""),
        ]);
        if m.has("system-menu") && on_disk && !facts.deep {
            items.extend([
                MenuItem::separator(),
                m.command("folder-more-options", "command-more-options", "system-menu"),
            ]);
        }
    }
    // The toolbar, with the 보기 menu's button, is hidden: a way back for the pointer (the keys
    // have F10 and the 보기 menu's 툴바).
    if !facts.toolbar_shown {
        items.extend([
            MenuItem::separator(),
            m.command("toggle-toolbar", "command-show-toolbar", ""),
        ]);
    }
    items
}

/// What files of `offer` can be made into, in the words of `word`: the kinds first, then what is done to
/// a PDF file, then what makes them smaller. Of sounds and videos without a program for them, what is
/// missing. It is 바꾸기 ▸ of the item menu, and the menu under the toolbar's 파일 바꾸기.
pub fn convert_menu(offer: &ConvertOffer, word: &dyn Fn(&str) -> String) -> Vec<MenuItem> {
    if offer.ways.is_empty() {
        let missing = MenuItem::item("convert:", word("convert-no-program"));
        return vec![missing.enabled_if(false)];
    }
    let mut groups: [Vec<MenuItem>; 3] = Default::default();
    let (mut sizes, mut sides) = (Vec::new(), Vec::new());
    for what in &offer.ways {
        let item = MenuItem::item(command(what), convert_title(offer, what, word));
        match what {
            What::Smaller { .. } => sizes.push(item),
            What::Pictures {
                long_side: Some(_), ..
            } => sides.push(item),
            What::Pick(_) | What::Merged | What::Locked | What::Unlocked => {
                groups[1].push(item);
            }
            _ => groups[0].push(item),
        }
    }
    for (key, items) in [("convert-smaller", sizes), ("convert-sides", sides)] {
        if !items.is_empty() {
            groups[2].push(MenuItem::submenu(word(key), items));
        }
    }
    let mut items = Vec::new();
    for group in groups.into_iter().filter(|group| !group.is_empty()) {
        if !items.is_empty() {
            items.push(MenuItem::separator());
        }
        items.extend(group);
    }
    items
}

/// The title of `what` in the menu of 바꾸기: how its files are called, or a word of the window.
fn convert_title(offer: &ConvertOffer, what: &What, word: &dyn Fn(&str) -> String) -> String {
    let key = match what {
        What::Pictures {
            format,
            long_side: Some(side),
        } => return format!("{side} px ({})", picture(*format)),
        What::Smaller { at_most: None } => "convert-smaller-well",
        What::Smaller {
            at_most: Some(bytes),
        } => match bytes / 1_000_000 {
            0 | 1 => "convert-at-most-1",
            2 => "convert-at-most-2",
            3..=5 => "convert-at-most-5",
            _ => "convert-at-most-10",
        },
        What::Pdf if offer.one_pdf => "convert-one-pdf",
        What::Pdf => return "PDF".to_owned(),
        What::Pages(PictureFormat::Png) => "convert-pages-png",
        What::Pages(PictureFormat::Jpeg) => "convert-pages-jpg",
        // Pages of the other format are in the menu of no kind.
        What::Pictures { format, .. } | What::Pages(format) => {
            return picture(*format).to_owned();
        }
        What::Pick(_) => "convert-pick",
        What::Merged => "convert-merge",
        What::Locked => "convert-lock",
        What::Unlocked => "convert-unlock",
        What::Hwp => return "HWP".to_owned(),
        What::Hwpx => return "HWPX".to_owned(),
        What::Text => "convert-text",
        What::Csv => "convert-csv",
        What::Xlsx => return "XLSX".to_owned(),
        What::Media(MediaFormat::Gif) => "convert-gif",
        What::Media(MediaFormat::Mp3) if offer.videos => "convert-sound",
        What::Media(format) => return media(*format).to_owned(),
        What::Zip => return "ZIP".to_owned(),
        What::SevenZip => return "7Z".to_owned(),
    };
    word(key)
}

/// The menu of a drop that asks, where the drop was: what the drag allows, then 취소 (Esc and a
/// press beside the menu choose it too), in the words of `word`.
pub fn drop_menu(facts: DropMenuFacts, word: &dyn Fn(&str) -> String) -> Vec<MenuItem> {
    let mut items = Vec::new();
    for (allowed, id, title) in [
        (facts.moves, "move", "drop-menu-move"),
        (facts.copies, "copy", "drop-menu-copy"),
        (facts.links, "link", "drop-menu-link"),
        (facts.packs, "pack", "drop-menu-pack"),
    ] {
        if allowed {
            items.push(MenuItem::item(id, word(title)));
        }
    }
    items.extend([
        MenuItem::separator(),
        MenuItem::item("cancel", word("drop-menu-cancel")),
    ]);
    items
}

/// The menu of the apps that can open a file, `apps` their titles as Rust made them (the default
/// one first, "(기본)" after its name).
pub fn open_with_menu(apps: &[String]) -> Vec<MenuItem> {
    apps.iter()
        .enumerate()
        .map(|(i, title)| MenuItem::item(format!("app:{i}"), title.as_str()))
        .collect()
}

/// The visit history's menu of `lines`: each folder, and the current one checked and off.
pub fn visits_menu(lines: &[VisitLine]) -> Vec<MenuItem> {
    lines
        .iter()
        .map(|line| {
            let item = MenuItem::item(format!("visit:{}:{}", line.way, line.index), &line.title)
                .enabled_if(line.way >= 0);
            if line.way < 0 {
                item.checked_if(true)
            } else {
                item
            }
        })
        .collect()
}

/// The keys of `ui/tr.slint` the menus of a list name themselves with, for the screen readers:
/// the item menu's, the folder's, the drop's, that of 파일 바꾸기, the apps' and the visits'.
pub const LIST_MENU_NAMES: [&str; 6] = [
    "item-menu-name",
    "folder-menu-name",
    "drop-menu-name",
    "toolbar-convert",
    "command-open-with",
    "toolbar-visits",
];

/// The keys of `ui/tr.slint` that the menus of a list show ([`row_menu`], [`blank_menu`],
/// [`drop_menu`] and their names, [`LIST_MENU_NAMES`]), each once, in the order they are first
/// asked for, with every fact on and off and every key there (for the tests of the words: each
/// is a word some screen shows, and the menus' words are in title case in English).
pub fn list_menus_words() -> Vec<String> {
    let asked = std::cell::RefCell::new(Vec::<String>::new());
    let word = |key: &str| {
        let mut asked = asked.borrow_mut();
        if !asked.iter().any(|seen| seen == key) {
            asked.push(key.to_owned());
        }
        key.to_owned()
    };
    let key = |name: &str| name.to_owned();
    for place in 0..=5 {
        for flipped in [false, true] {
            let facts = ListMenuFacts {
                place,
                one_file: flipped,
                runnable: flipped,
                one_folder: flipped,
                system_files: flipped,
                one_dir: flipped,
                one_item: flipped,
                deep: flipped,
                as_archive: flipped,
                in_app: flipped,
                photos: flipped,
                joins: flipped,
                compares: flipped,
                dups: flipped,
                text: !flipped,
                unpack: flipped.then(|| "unpack".to_owned()),
                pack: flipped.then(|| "pack".to_owned()),
                shares: flipped,
                links: vec![("link".to_owned(), true)],
                collections: vec!["collection".to_owned()],
                stickers: flipped.then(StickerMenu::default),
                toolbar_shown: flipped,
                ..ListMenuFacts::default()
            };
            let _ = row_menu(&facts, &word, &key);
            let _ = blank_menu(&facts, &word, &key);
            let archive = ListMenuFacts {
                encoding: Some(NameEncoding::Auto),
                // One item of the menu names the viewer that suits.
                pdf: !flipped,
                // And one says what it undoes.
                undoes: Some(if flipped { Said::Tags } else { Said::Label }),
                ..facts
            };
            let _ = row_menu(&archive, &word, &key);
            let _ = blank_menu(&archive, &word, &key);
        }
    }
    for (ways, together) in [
        (Vec::new(), false),
        (every_way(), false),
        (every_way(), true),
    ] {
        let facts = ListMenuFacts {
            convert: Some(ConvertOffer {
                ways,
                one_pdf: together,
                videos: together,
            }),
            ..ListMenuFacts::default()
        };
        let _ = row_menu(&facts, &word, &key);
    }
    let _ = drop_menu(
        DropMenuFacts {
            moves: true,
            copies: true,
            links: true,
            packs: true,
        },
        &word,
    );
    for name in LIST_MENU_NAMES {
        let _ = word(name);
    }
    asked.into_inner()
}
