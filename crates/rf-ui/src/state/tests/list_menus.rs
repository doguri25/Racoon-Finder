//! The menus of a list, drawn by the app (THEME-07, [`crate::state::list_menus`]): their items,
//! their order, what each does, when each can be chosen, and their keys, as the menus Slint drew
//! had them.

use rf_archive::NameEncoding;
use rf_convert::Kind;
use rf_vfs::convert::PictureFormat;

use crate::convert::ConvertOffer;
use crate::i18n::{Lang, Localizer};
use crate::state::StickerMenu;
use crate::state::list_menus::{
    DropMenuFacts, LIST_MENU_NAMES, ListMenuFacts, VisitLine, blank_menu, drop_menu,
    list_menus_words, open_with_menu, row_menu, visits_menu,
};
use crate::state::menu::{MAX_DEPTH, MenuItem, depth_of};
use crate::state::view_menu::PATH_FORMS;
use crate::stickers::past::Said;
use crate::stickers::{Label, Tag};

/// The keys of a system: each command's own name in angle brackets, but those it has no key
/// for (`none`).
fn keys(none: &'static [&'static str]) -> impl Fn(&str) -> String {
    move |name: &str| {
        if none.contains(&name) {
            String::new()
        } else {
            format!("<{name}>")
        }
    }
}

/// Windows': a cut and its own menu, no 여기로 이동.
const WINDOWS: &[&str] = &["paste-move"];
/// macOS's: 여기로 이동, no cut and no menu of the system's own.
const MACOS: &[&str] = &["cut", "system-menu"];
/// Linux's: a cut, neither of the others.
const LINUX: &[&str] = &["paste-move", "system-menu"];

fn row(facts: &ListMenuFacts, none: &'static [&'static str]) -> Vec<MenuItem> {
    let ko = Localizer::new(Lang::Ko);
    row_menu(facts, &|key: &str| ko.text(key, &[]), &keys(none))
}

fn blank(facts: &ListMenuFacts, none: &'static [&'static str]) -> Vec<MenuItem> {
    let ko = Localizer::new(Lang::Ko);
    blank_menu(facts, &|key: &str| ko.text(key, &[]), &keys(none))
}

fn titles(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .map(|item| {
            if item.is_separator() {
                "-"
            } else {
                item.title.as_str()
            }
        })
        .collect()
}

fn ids(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.id.as_str())
        .collect()
}

fn titled<'a>(items: &'a [MenuItem], title: &str) -> &'a MenuItem {
    items
        .iter()
        .find(|item| item.title == title)
        .unwrap_or_else(|| panic!("an item {title}"))
}

/// 탐색기로 열기, as this system names it.
const SYSTEM_FILES: &str = if cfg!(target_os = "macos") {
    "Finder에서 열기"
} else {
    "탐색기로 열기"
};

/// One file of a folder, with every way the system offers, on Windows.
fn everything() -> ListMenuFacts {
    ListMenuFacts {
        runnable: true,
        one_folder: true,
        system_files: true,
        one_dir: true,
        shares: true,
        links: vec![("바로 가기".into(), true), ("심볼릭 링크".into(), false)],
        can_paste: true,
        ..ListMenuFacts::default()
    }
}

#[test]
fn the_item_menu_has_its_items_in_their_order_with_their_keys() {
    let items = row(&everything(), WINDOWS);
    assert_eq!(
        titles(&items),
        [
            "이동…",
            "복사…",
            "-",
            "잘라내기",
            "복사",
            "붙여넣기",
            "경로 복사",
            "링크 만들기",
            "공유…",
            "새 파일",
            "-",
            "열기",
            "관리자 권한으로 실행",
            "연결 프로그램으로 열기…",
            "빠른 보기",
            "터미널에서 열기",
            SYSTEM_FILES,
            "즐겨찾기에 추가",
            "라벨과 태그",
            "모음에 담기",
            "이름 바꾸기",
            "-",
            "휴지통으로 보내기",
            "영구 삭제",
            "-",
            "속성",
            "OS 속성 창 열기",
            "-",
            "더 많은 옵션 표시",
        ]
    );
    assert_eq!(
        ids(&items),
        [
            "move",
            "copy",
            "cut",
            "copy-files",
            "paste-into",
            "",
            "",
            "share",
            "",
            "open",
            "run-as-admin",
            "open-with",
            "quick-look",
            "open-terminal",
            "open-system-files",
            "add-favorite",
            "",
            "",
            "rename",
            "delete",
            "delete-permanently",
            "properties",
            "system-properties",
            "more-options",
        ]
    );
    let key = |title: &str| titled(&items, title).shortcut.clone();
    for (title, shortcut) in [
        ("이동…", "<move-to>"),
        ("복사…", "<copy-to>"),
        ("잘라내기", "<cut>"),
        ("복사", "<copy>"),
        ("붙여넣기", "<paste>"),
        ("열기", "<open>"),
        ("빠른 보기", "<quick-look>"),
        ("터미널에서 열기", "<open-terminal>"),
        ("이름 바꾸기", "<rename>"),
        ("휴지통으로 보내기", "<trash>"),
        ("영구 삭제", "<delete-permanently>"),
        ("속성", "<properties>"),
        ("더 많은 옵션 표시", "<system-menu>"),
    ] {
        assert_eq!(key(title), shortcut, "{title}");
    }
    for title in [
        "공유…",
        "관리자 권한으로 실행",
        "연결 프로그램으로 열기…",
        SYSTEM_FILES,
        "즐겨찾기에 추가",
        "OS 속성 창 열기",
    ] {
        assert_eq!(key(title), "", "{title}");
    }
    // Nothing has a mark.
    assert!(items.iter().all(|item| item.checked.is_none()));
}

#[test]
fn the_item_menu_s_sub_menus_have_the_forms_the_links_and_the_new_files() {
    let items = row(&everything(), WINDOWS);
    // 경로 복사 ▸: every form, the key beside the one its key copies.
    let paths = titled(&items, "경로 복사").children().expect("its forms");
    assert_eq!(paths.len(), PATH_FORMS.len());
    assert!(paths.iter().all(|item| item.shortcut.is_empty()));
    assert_eq!(paths[2].id.as_str(), "copy-path-2");
    let keyed = row(
        &ListMenuFacts {
            copy_path_form: 2,
            ..everything()
        },
        WINDOWS,
    );
    let paths = titled(&keyed, "경로 복사").children().expect("its forms");
    assert_eq!(paths[2].shortcut, "<copy-path>");
    assert_eq!(paths[0].shortcut, "");
    // 링크 만들기 ▸: the kinds of link, off where they cannot be made.
    let links = titled(&items, "링크 만들기").children().expect("its kinds");
    assert_eq!(titles(links), ["바로 가기", "심볼릭 링크"]);
    assert_eq!(ids(links), ["link-0", "link-1"]);
    assert!(links[0].enabled && !links[1].enabled);
    // 새 파일 ▸ 빈 텍스트 파일.
    let new = titled(&items, "새 파일").children().expect("its kinds");
    assert_eq!(titles(new), ["빈 텍스트 파일"]);
    assert_eq!(ids(new), ["new-file"]);
}

#[test]
fn the_item_menu_offers_what_the_items_and_the_system_allow() {
    // Several items, on macOS: no cut, 여기로 이동, no menu of the system's own, none of the
    // ways to open one item, no link to make.
    let several = ListMenuFacts {
        one_file: false,
        one_item: false,
        ..ListMenuFacts::default()
    };
    let items = row(&several, MACOS);
    assert_eq!(
        titles(&items),
        [
            "이동…",
            "복사…",
            "-",
            "복사",
            "붙여넣기",
            "여기로 이동",
            "경로 복사",
            "새 파일",
            "-",
            "열기",
            "빠른 보기",
            "라벨과 태그",
            "모음에 담기",
            "이름 한꺼번에 바꾸기…",
            "-",
            "휴지통으로 보내기",
            "영구 삭제",
            "-",
            "속성",
        ]
    );
    let rename = titled(&items, "이름 한꺼번에 바꾸기…");
    assert_eq!(
        (rename.id.as_str(), &*rename.shortcut),
        ("rename", "<rename>")
    );
    assert_eq!(titled(&items, "여기로 이동").id.as_str(), "paste-move-into");
    assert_eq!(titled(&items, "여기로 이동").shortcut, "<paste-move>");
    // The clipboard holds no files, and nothing is known of the labels: the pastes and the sub-menu of
    // those are off, nothing else.
    assert!(!titled(&items, "붙여넣기").enabled);
    assert!(!titled(&items, "여기로 이동").enabled);
    assert!(!titled(&items, "라벨과 태그").enabled);
    assert_eq!(items.iter().filter(|item| !item.enabled).count(), 3);
    let pasting = row(
        &ListMenuFacts {
            can_paste: true,
            ..several
        },
        MACOS,
    );
    assert!(titled(&pasting, "붙여넣기").enabled && titled(&pasting, "여기로 이동").enabled);
    // Linux: neither 여기로 이동 nor the system's own.
    let linux = row(&ListMenuFacts::default(), LINUX);
    assert!(linux.iter().all(|item| item.title != "여기로 이동"));
    assert!(linux.iter().all(|item| item.title != "더 많은 옵션 표시"));
    assert_eq!(titled(&linux, "잘라내기").id.as_str(), "cut");
}

#[test]
fn the_trash_and_this_pc_have_their_own_item_menus() {
    let trash = ListMenuFacts {
        place: 1,
        ..ListMenuFacts::default()
    };
    let items = row(&trash, WINDOWS);
    assert_eq!(
        titles(&items),
        [
            "복원",
            "위치를 골라 꺼내기…",
            "라벨과 태그",
            "-",
            "영구 삭제…"
        ]
    );
    assert_eq!(
        ids(&items),
        ["restore", "restore-elsewhere", "", "delete-from-trash"]
    );
    assert!(!items[0].enabled, "no place the trash keeps");
    assert!(!items[2].enabled, "nothing in the trash has a label");
    assert_eq!(items[4].shortcut, "<trash>");
    let kept = row(
        &ListMenuFacts {
            can_restore: true,
            ..trash
        },
        WINDOWS,
    );
    assert!(kept[0].enabled);
    let pc = row(
        &ListMenuFacts {
            place: 2,
            ..ListMenuFacts::default()
        },
        WINDOWS,
    );
    assert_eq!(titles(&pc), ["열기", "디스크 사용량 보기", "라벨과 태그"]);
    assert_eq!(ids(&pc), ["open", "usage", ""]);
    assert!(pc[1].enabled, "it is for one drive");
    assert!(!pc[2].enabled, "a drive has none");
    let some = ListMenuFacts {
        place: 2,
        one_item: false,
        ..ListMenuFacts::default()
    };
    assert!(!row(&some, WINDOWS)[1].enabled);
    assert_eq!(pc[0].shortcut, "<open>");
}

/// A list of a place the window does not know has no item menu, as the menu Slint drew had
/// none: the glue then shows nothing.
/// In an archive, which is only read, the menus have what reads it.
#[test]
fn an_archive_has_its_own_menus() {
    let facts = ListMenuFacts {
        encoding: Some(NameEncoding::Auto),
        ..everything()
    };
    assert_eq!(
        titles(&row(&facts, WINDOWS)),
        [
            "압축 파일 옆에 풀기",
            "복사…",
            "-",
            "복사",
            "경로 복사",
            "-",
            "열기",
            "빠른 보기",
            "라벨과 태그",
            "-",
            "속성"
        ]
    );
    let deep = ListMenuFacts {
        deep: true,
        one_item: true,
        as_archive: true,
        ..facts.clone()
    };
    assert_eq!(
        ids(&row(&deep, WINDOWS)),
        [
            "unpack",
            "copy",
            "copy-files",
            "",
            "open",
            "open-as-archive",
            "open-location",
            "quick-look",
            "",
            "properties"
        ]
    );
    let folder = blank(&facts, WINDOWS);
    assert_eq!(
        titles(&folder),
        [
            "되돌리기",
            "다시 실행",
            "-",
            "새로 고침",
            "하위 폴더에서 찾기…",
            "이름 인코딩",
            "-",
            "속성",
        ]
    );
    // The whole archive is unpacked from the empty part of the list.
    let whole = ListMenuFacts {
        unpack: Some("‘사진’ 폴더에 풀기".to_owned()),
        ..facts.clone()
    };
    let shown = blank(&whole, WINDOWS);
    assert_eq!(titles(&shown)[..3], ["알아서 풀기", "압축 풀기", "-"]);
    assert_eq!(titles(&shown)[3..], titles(&folder));
    let encodings = titled(&folder, "이름 인코딩").children().expect("them");
    assert_eq!(encodings[0].id.as_str(), "encoding-auto");
    assert_eq!(encodings[0].checked, Some(true));
}

/// A file 열기 opens the one way opens the other way from its menu.
#[test]
fn the_item_menu_opens_an_archive_the_other_way_too() {
    let menu = |as_archive, in_app| {
        let facts = ListMenuFacts {
            as_archive,
            in_app,
            ..ListMenuFacts::default()
        };
        let items = row(&facts, WINDOWS);
        let open = items.iter().position(|item| item.title == "열기");
        items[open.expect("열기") + 1].title.clone()
    };
    assert_eq!(menu(true, false), "압축 파일로 열기");
    assert_eq!(menu(false, true), "기본 프로그램으로 열기");
}

#[test]
fn archives_have_the_ways_to_unpack_them() {
    let facts = ListMenuFacts {
        unpack: Some("‘사진’ 폴더에 풀기".to_owned()),
        in_app: true,
        ..ListMenuFacts::default()
    };
    let items = row(&facts, WINDOWS);
    let open = items.iter().position(|item| item.title == "열기");
    let after = &items[open.expect("열기")..][..4];
    assert_eq!(
        titles(after),
        ["열기", "기본 프로그램으로 열기", "알아서 풀기", "압축 풀기"]
    );
    assert_eq!(
        (after[2].id.as_str(), after[2].shortcut.as_str()),
        ("unpack", "<unpack>")
    );
    let ways = after[3].children().expect("the ways");
    assert_eq!(
        titles(ways),
        ["여기에 풀기", "‘사진’ 폴더에 풀기", "위치를 골라 풀기…"]
    );
    assert_eq!(ids(ways), ["unpack-here", "unpack-named", "unpack-to"]);
    // The folder's menu has none: its items are chosen for that.
    let folder = blank(&facts, WINDOWS);
    assert!(folder.iter().all(|item| item.title != "압축 풀기"));
}

#[test]
fn items_have_the_ways_to_pack_them() {
    let facts = ListMenuFacts {
        pack: Some("‘사진.zip’으로 압축".to_owned()),
        ..ListMenuFacts::default()
    };
    let items = row(&facts, WINDOWS);
    let rename = items.iter().position(|item| item.title == "이름 바꾸기");
    let before = &items[rename.expect("이름 바꾸기") - 2..][..2];
    assert_eq!(titles(before), ["압축하기…", "‘사진.zip’으로 압축"]);
    assert_eq!(ids(before), ["pack", "pack-here"]);
    assert_eq!(before[0].shortcut, "<pack>");
    // The folder's menu has none: its items are chosen for that.
    let folder = blank(&facts, WINDOWS);
    assert!(folder.iter().all(|item| item.title != "압축하기…"));
}

/// The items of 바꾸기 ▸ for files of `kinds`.
fn converts(kinds: &[Kind], media: bool) -> Vec<MenuItem> {
    let facts = ListMenuFacts {
        convert: ConvertOffer::of(kinds, PictureFormat::Jpeg, media),
        ..ListMenuFacts::default()
    };
    let items = row(&facts, WINDOWS);
    let folder = blank(&facts, WINDOWS);
    assert!(folder.iter().all(|item| item.title != "바꾸기"));
    match items.iter().find(|item| item.title == "바꾸기") {
        Some(item) => item.children().expect("a submenu").to_vec(),
        None => Vec::new(),
    }
}

#[test]
fn files_have_the_ways_to_convert_them() {
    let photo = converts(&[Kind::Picture], false);
    assert_eq!(
        titles(&photo),
        [
            "JPG",
            "PNG",
            "WEBP",
            "PDF",
            "-",
            "용량 줄이기",
            "긴 변 줄이기"
        ]
    );
    assert_eq!(
        ids(&photo[..4]),
        ["convert:jpg", "convert:png", "convert:webp", "convert:pdf"]
    );
    let sizes = photo[5].children().expect("the sizes");
    assert_eq!(
        titles(sizes),
        [
            "보기 좋게",
            "10 MB 이하",
            "5 MB 이하",
            "2 MB 이하",
            "1 MB 이하"
        ]
    );
    let sides = photo[6].children().expect("the sides");
    assert_eq!(
        titles(sides),
        ["2560 px (JPG)", "1920 px (JPG)", "1280 px (JPG)"]
    );
    let photos = converts(&[Kind::Picture; 3], false);
    assert_eq!(photos[3].title, "PDF 하나로");

    let pdf = ["쪽마다 JPG", "쪽마다 PNG", "글자만 (TXT)", "-"];
    let one = converts(&[Kind::Pdf], false);
    assert_eq!(titles(&one[..4]), pdf);
    assert_eq!(
        titles(&one[4..]),
        ["쪽 뽑기…", "암호 걸기…", "암호 풀기", "-", "용량 줄이기"]
    );
    let two = converts(&[Kind::Pdf; 2], false);
    assert_eq!(titles(&two)[5], "PDF 하나로 합치기");
    assert_eq!(
        titles(&converts(&[Kind::Workbook], false)),
        ["PDF", "쪽마다 JPG", "쪽마다 PNG", "엑셀용 CSV"]
    );
}

/// Without a program for them, sounds and videos have one line that says what is missing.
#[test]
fn sounds_and_videos_say_what_converts_them() {
    let missing = converts(&[Kind::Video], false);
    assert_eq!(titles(&missing), ["FFmpeg을 설치하면 바꿀 수 있습니다"]);
    assert!(!missing[0].is_selectable());
    assert_eq!(
        titles(&converts(&[Kind::Video], true))[..3],
        ["MP4", "소리만 MP3", "GIF (처음 15초)"]
    );
    assert_eq!(titles(&converts(&[Kind::Sound], true))[0], "MP3");
    assert_eq!(converts(&[Kind::Archive], true), []);
    assert_eq!(converts(&[Kind::Picture, Kind::Sound], false), []);
}

/// 라벨과 태그 ▸ has the seven labels with their colors and keys, a mark on what all items have, the tags that
/// are used most, and the two windows.
#[test]
fn the_item_menu_gives_labels_and_tags() {
    let names = ["중요", "주황", "노랑", "초록", "파랑", "보라", "회색"];
    let shown = StickerMenu {
        labels: names.map(|name| (name.to_owned(), name == "중요")).into(),
        labelled: true,
        tags: ["여행", "open"]
            .map(|text| (Tag::new(text).expect("a tag"), text == "여행"))
            .into(),
    };
    let with = |stickers: StickerMenu| {
        let facts = ListMenuFacts {
            stickers: Some(stickers),
            ..everything()
        };
        let items = row(&facts, WINDOWS);
        let item = titled(&items, "라벨과 태그");
        assert!(item.enabled);
        item.children().expect("a sub-menu").to_vec()
    };
    let items = with(shown.clone());
    let all_titles = titles(&items);
    assert_eq!(all_titles[..7], names);
    assert_eq!(
        all_titles[7..],
        [
            "라벨 떼기",
            "-",
            "태그 달기…",
            "여행",
            "open",
            "-",
            "라벨 이름 바꾸기…"
        ]
    );
    assert_eq!(
        ids(&items),
        [
            "label:red",
            "label:orange",
            "label:yellow",
            "label:green",
            "label:blue",
            "label:purple",
            "label:gray",
            "label-off",
            "tags",
            "tag:여행",
            "tag:open",
            "label-names"
        ]
    );
    for (item, label) in items.iter().zip(Label::ALL) {
        assert_eq!(item.swatch, Some(label));
        assert_eq!(item.shortcut, format!("<label-{}>", label.number()));
        assert_eq!(item.checked, Some(label == Label::Red));
    }
    assert!(items[7..].iter().all(|item| item.swatch.is_none()));
    assert_eq!(items[7].shortcut, "<label-off>");
    assert_eq!(items[9].shortcut, "<edit-tags>");
    assert_eq!(items[10].checked, Some(true));
    assert_eq!(items[11].checked, Some(false));
    assert!(items[7].enabled);
    // No label to take off, and no tag in use yet: the line that parts them from the names stays one.
    let none = with(StickerMenu {
        labelled: false,
        tags: Vec::new(),
        ..shown
    });
    assert!(!none[7].enabled);
    assert_eq!(
        titles(&none)[8..],
        ["-", "태그 달기…", "-", "라벨 이름 바꾸기…"]
    );
}

/// 풀어진 이름 합치기… is beside 이름 바꾸기, for what has such a name or may have one in it.
#[test]
fn split_names_are_joined_from_the_item_menu() {
    let joins = |joins: bool| ListMenuFacts {
        joins,
        ..everything()
    };
    let items = row(&joins(true), WINDOWS);
    let ids = ids(&items);
    let at = ids.iter().position(|id| *id == "compose-names");
    let at = at.expect("the item");
    assert_eq!(ids[at - 1], "rename");
    let item = titled(&items, "풀어진 이름 합치기…");
    assert!(item.enabled);
    let without = row(&joins(false), WINDOWS);
    assert_eq!(without.len() + 1, items.len());
}

/// 두 폴더 비교… is for two folders, after what else is done with folders.
#[test]
fn two_folders_are_compared_from_the_item_menu() {
    let compares = |compares: bool| ListMenuFacts {
        compares,
        joins: true,
        ..everything()
    };
    let items = row(&compares(true), WINDOWS);
    let ids = ids(&items);
    let at = ids.iter().position(|id| *id == "compare-folders");
    assert_eq!(ids[at.expect("the item") - 1], "compose-names");
    assert!(titled(&items, "두 폴더 비교…").enabled);
    assert_eq!(row(&compares(false), WINDOWS).len() + 1, items.len());
}

/// 중복 파일 찾기… is for folders, one or several, after 두 폴더 비교….
#[test]
fn duplicates_are_looked_for_in_the_folders_of_the_item_menu() {
    let dups = |dups: bool| ListMenuFacts {
        dups,
        compares: true,
        ..everything()
    };
    let items = row(&dups(true), WINDOWS);
    let ids = ids(&items);
    let at = ids.iter().position(|id| *id == "find-dups");
    assert_eq!(ids[at.expect("the item") - 1], "compare-folders");
    let item = titled(&items, "중복 파일 찾기…");
    assert!(item.enabled);
    assert_eq!(item.shortcut, "<find-dups>");
    assert_eq!(row(&dups(false), WINDOWS).len() + 1, items.len());
}

#[test]
fn a_list_of_no_known_place_has_no_item_menu() {
    for place in [-1, 6] {
        let items = row(
            &ListMenuFacts {
                place,
                ..everything()
            },
            WINDOWS,
        );
        assert!(items.is_empty(), "place {place}: {:?}", titles(&items));
    }
}

#[test]
fn the_folder_s_menu_has_its_items_in_their_order_with_their_keys() {
    let items = blank(&everything(), WINDOWS);
    assert_eq!(
        titles(&items),
        [
            "새 폴더",
            "새 파일",
            "-",
            "붙여넣기",
            "되돌리기",
            "다시 실행",
            "-",
            "새로 고침",
            "하위 폴더에서 찾기…",
            "중복 파일 찾기…",
            "디스크 사용량 보기",
            "터미널에서 열기",
            SYSTEM_FILES,
            "-",
            "속성",
            "-",
            "더 많은 옵션 표시",
        ]
    );
    assert_eq!(
        ids(&items),
        [
            "new-folder",
            "",
            "paste",
            "undo",
            "redo",
            "refresh",
            "search",
            "folder-dups",
            "folder-usage",
            "folder-terminal",
            "folder-system-files",
            "folder-properties",
            "folder-more-options",
        ]
    );
    let key = |title: &str| titled(&items, title).shortcut.clone();
    assert_eq!(key("새 폴더"), "<new-folder>");
    assert_eq!(key("붙여넣기"), "<paste>");
    assert_eq!(key("되돌리기"), "<undo>");
    assert_eq!(key("다시 실행"), "<redo>");
    assert_eq!(key("새로 고침"), "<refresh>");
    assert_eq!(key("하위 폴더에서 찾기…"), "<search>");
    assert_eq!(key("더 많은 옵션 표시"), "<system-menu>");
    // The folder's own, without the keys that act on the chosen items.
    assert_eq!(key("터미널에서 열기"), "");
    assert_eq!(key("중복 파일 찾기…"), "");
    assert_eq!(key("디스크 사용량 보기"), "");
    assert_eq!(key(SYSTEM_FILES), "");
    assert_eq!(key("속성"), "");
    // Nothing to undo or to do again: off.
    assert!(!titled(&items, "되돌리기").enabled && !titled(&items, "다시 실행").enabled);
    let undoing = blank(
        &ListMenuFacts {
            can_undo: true,
            can_redo: true,
            ..everything()
        },
        WINDOWS,
    );
    assert!(titled(&undoing, "되돌리기").enabled && titled(&undoing, "다시 실행").enabled);
    // It says so when that is a change of labels or tags.
    for (what, title) in [
        (Said::Label, "라벨 되돌리기"),
        (Said::Tags, "태그 되돌리기"),
    ] {
        let facts = ListMenuFacts {
            can_undo: true,
            undoes: Some(what),
            ..everything()
        };
        let undo = titled(&blank(&facts, WINDOWS), title).clone();
        assert!(undo.enabled && undo.id.as_str() == "undo" && undo.shortcut == "<undo>");
    }
    let new = titled(&items, "새 파일").children().expect("its kinds");
    assert_eq!(ids(new), ["new-file"]);
    // macOS: 여기로 이동 after 붙여넣기, no menu of the system's own.
    let mac = blank(&ListMenuFacts::default(), MACOS);
    assert_eq!(titles(&mac)[3..6], ["붙여넣기", "여기로 이동", "되돌리기"]);
    assert_eq!(titled(&mac, "여기로 이동").id.as_str(), "paste-move");
    assert!(!titled(&mac, "여기로 이동").enabled);
    assert_eq!(titles(&mac).last(), Some(&"속성"));
}

#[test]
fn the_folder_s_menu_follows_the_place_and_the_toolbar() {
    let trash = blank(
        &ListMenuFacts {
            place: 1,
            ..ListMenuFacts::default()
        },
        WINDOWS,
    );
    assert_eq!(
        titles(&trash),
        [
            "휴지통 비우기…",
            "모두 복원",
            "-",
            "되돌리기",
            "다시 실행",
            "-",
            "새로 고침"
        ]
    );
    assert_eq!(ids(&trash)[..2], ["empty-trash", "restore-all"]);
    // Off while there is nothing to empty, or nothing whose place the trash knows.
    let on = |trash_empty, trash_restores| {
        let items = blank(
            &ListMenuFacts {
                place: 1,
                trash_empty,
                trash_restores,
                ..ListMenuFacts::default()
            },
            WINDOWS,
        );
        [0, 1].map(|at: usize| items[at].enabled)
    };
    assert_eq!(on(false, true), [true, true]);
    assert_eq!(on(false, false), [true, false]);
    assert_eq!(on(true, false), [false, false]);
    let pc = blank(
        &ListMenuFacts {
            place: 2,
            ..ListMenuFacts::default()
        },
        WINDOWS,
    );
    assert_eq!(titles(&pc), ["되돌리기", "다시 실행", "-", "새로 고침"]);
    // The toolbar hidden: the pointer's way back to it, at the end of every place's.
    for place in 0..=5 {
        let hidden = blank(
            &ListMenuFacts {
                place,
                toolbar_shown: false,
                ..ListMenuFacts::default()
            },
            LINUX,
        );
        let end = &hidden[hidden.len() - 2..];
        assert!(end[0].is_separator(), "place {place}");
        assert_eq!(end[1].title, "툴바 보이기", "place {place}");
        assert_eq!(end[1].id.as_str(), "toggle-toolbar");
    }
}

#[test]
fn the_drop_s_menu_offers_what_the_drag_allows_and_cancels() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let all = drop_menu(
        DropMenuFacts {
            moves: true,
            copies: true,
            links: true,
            packs: true,
        },
        &word,
    );
    assert_eq!(
        titles(&all),
        [
            "여기로 이동",
            "여기로 복사",
            "여기에 링크 만들기",
            "압축해서 넣기",
            "-",
            "취소"
        ]
    );
    assert_eq!(ids(&all), ["move", "copy", "link", "pack", "cancel"]);
    assert!(
        all.iter()
            .all(|item| item.enabled && item.shortcut.is_empty())
    );
    // A drop that allows no move (Linux's drops of other apps), no copy, no link.
    for (moves, copies, links, shown) in [
        (false, true, false, vec!["copy", "cancel"]),
        (true, false, true, vec!["move", "link", "cancel"]),
        (false, false, false, vec!["cancel"]),
    ] {
        let items = drop_menu(
            DropMenuFacts {
                moves,
                copies,
                links,
                packs: false,
            },
            &word,
        );
        assert_eq!(ids(&items), shown);
        assert!(items[items.len() - 2].is_separator());
    }
}

#[test]
fn the_apps_and_the_visits_are_their_lines() {
    let apps = open_with_menu(&["미리보기 (기본)".to_owned(), "R&D Tool".to_owned()]);
    assert_eq!(titles(&apps), ["미리보기 (기본)", "R&D Tool"]);
    assert_eq!(ids(&apps), ["app:0", "app:1"]);
    let lines = [
        VisitLine {
            title: "b — /a".into(),
            way: 1,
            index: 0,
        },
        VisitLine {
            title: "R&D — /".into(),
            way: -1,
            index: 0,
        },
        VisitLine {
            title: "a — /".into(),
            way: 0,
            index: 2,
        },
    ];
    let visits = visits_menu(&lines);
    // A `&` shows as itself.
    assert_eq!(titles(&visits), ["b — /a", "R&D — /", "a — /"]);
    assert_eq!(ids(&visits), ["visit:1:0", "visit:-1:0", "visit:0:2"]);
    // The current folder: checked and off; the others plain.
    assert_eq!(visits[1].checked, Some(true));
    assert!(!visits[1].enabled);
    assert!(visits[0].enabled && visits[0].checked.is_none());
    assert!(visits[2].enabled && visits[2].checked.is_none());
}

/// Every menu of a list fits the levels the drawn menu has.
#[test]
fn the_menus_of_a_list_are_no_deeper_than_the_drawn_menu() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let menus = [
        row(&everything(), WINDOWS),
        blank(&everything(), WINDOWS),
        drop_menu(
            DropMenuFacts {
                moves: true,
                copies: true,
                links: true,
                packs: true,
            },
            &word,
        ),
        open_with_menu(&["a".to_owned()]),
        visits_menu(&[VisitLine {
            title: "a".into(),
            way: 0,
            index: 0,
        }]),
    ];
    for items in &menus {
        assert!(depth_of(items) < MAX_DEPTH, "{:?}", titles(items));
    }
    assert_eq!(
        depth_of(&menus[0]),
        1,
        "경로 복사 ▸, 링크 만들기 ▸, 새 파일 ▸"
    );
}

/// Every word the menus of a list ask for is one the window has.
#[test]
fn the_menus_of_a_list_take_the_window_s_words() {
    let words = list_menus_words();
    let window: Vec<&str> = crate::ui_bridge::tr_keys().collect();
    for word in &words {
        assert!(window.contains(&word.as_str()), "{word}");
    }
    for key in [
        "command-cut",
        "command-paste-move",
        "command-more-options",
        "command-share",
        "command-restore",
        "command-empty-trash",
        "command-restore-all",
        "command-show-toolbar",
        "drop-menu-link",
        "path-form-url",
    ]
    .into_iter()
    .chain(LIST_MENU_NAMES)
    {
        assert!(words.iter().any(|word| word == key), "{key}");
    }
}

/// 탐색기로 열기 follows 터미널에서 열기, for one folder (or a link that may be one) and for the
/// folder the list shows, only where the system has a file manager of its own.
#[test]
fn a_folder_opens_in_the_system_s_file_manager_where_there_is_one() {
    let after_terminal = |items: &[MenuItem]| {
        let at = items
            .iter()
            .position(|item| item.title == "터미널에서 열기")
            .expect("a terminal");
        items[at + 1].title.clone()
    };
    let folder = ListMenuFacts {
        one_file: false,
        one_folder: true,
        system_files: true,
        ..ListMenuFacts::default()
    };
    assert_eq!(after_terminal(&row(&folder, WINDOWS)), SYSTEM_FILES);
    assert_eq!(after_terminal(&blank(&folder, WINDOWS)), SYSTEM_FILES);
    let shown = |facts: &ListMenuFacts| {
        [row(facts, WINDOWS), blank(facts, WINDOWS)]
            .map(|items| items.iter().any(|item| item.title == SYSTEM_FILES))
    };
    // One file, or several items: only the folder's own.
    let file = ListMenuFacts {
        one_file: true,
        one_folder: false,
        ..folder.clone()
    };
    assert_eq!(shown(&file), [false, true]);
    // The trash and 내 PC.
    for place in [1, 2] {
        let facts = ListMenuFacts {
            place,
            ..folder.clone()
        };
        assert_eq!(shown(&facts), [false, false], "place {place}");
    }
    let linux = ListMenuFacts {
        system_files: false,
        ..folder
    };
    assert_eq!(shown(&linux), [false, false]);
}

#[test]
fn the_items_go_into_a_collection_from_their_menu() {
    let with = |collections: &[&str]| {
        let facts = ListMenuFacts {
            collections: collections.iter().map(|&name| name.to_owned()).collect(),
            ..ListMenuFacts::default()
        };
        let items = row(&facts, WINDOWS);
        let ways = titled(&items, "모음에 담기")
            .children()
            .expect("a sub-menu");
        ways.to_vec()
    };
    let ways = with(&["여행", "a: b"]);
    assert_eq!(titles(&ways), ["여행", "a: b", "-", "새 모음…"]);
    assert_eq!(ids(&ways), ["collect:여행", "collect:a: b", "collect-new"]);
    assert_eq!(titles(&with(&[])), ["새 모음…"]);
    // What an archive holds is no file of the disk, and neither the trash nor 내 PC has items for it.
    let mut others = vec![ListMenuFacts {
        encoding: Some(NameEncoding::Auto),
        ..everything()
    }];
    others.extend([1, 2].map(|place| ListMenuFacts {
        place,
        ..everything()
    }));
    for facts in others {
        let items = row(&facts, WINDOWS);
        assert!(!titles(&items).contains(&"모음에 담기"), "{facts:?}");
    }
}

/// In a collection the commands act on the originals, but for the one that takes them out of the list;
/// nothing is deleted for good, or made in a list that is no folder.
#[test]
fn a_collection_s_items_and_its_empty_part_have_menus_of_their_own() {
    let kept = |facts: ListMenuFacts| ListMenuFacts { place: 3, ..facts };
    let items = row(&kept(ListMenuFacts::default()), WINDOWS);
    let shown = ids(&items);
    for present in [
        "move",
        "copy",
        "cut",
        "copy-files",
        "open-location",
        "rename",
        "properties",
    ] {
        assert!(shown.contains(&present), "{present} in {shown:?}");
    }
    for absent in ["paste-into", "delete-permanently", "new-file"] {
        assert!(!shown.contains(&absent), "{absent} in {shown:?}");
    }
    let out = titled(&items, "모음에서 빼기");
    assert_eq!((out.id.as_str(), &*out.shortcut), ("delete", "<trash>"));
    let trash = titled(&items, "원본을 휴지통으로 보내기");
    assert_eq!(
        (trash.id.as_str(), &*trash.shortcut),
        ("trash-originals", "")
    );
    // A folder in it takes a paste.
    assert!(ids(&row(&kept(everything()), WINDOWS)).contains(&"paste-into"));

    for can_paste in [false, true] {
        let facts = kept(ListMenuFacts {
            can_paste,
            ..ListMenuFacts::default()
        });
        let blank = blank(&facts, MACOS);
        assert_eq!(
            titles(&blank),
            [
                "붙여넣기",
                "없는 항목 모두 빼기",
                "-",
                "되돌리기",
                "다시 실행",
                "-",
                "새로 고침"
            ]
        );
        assert_eq!(ids(&blank)[..2], ["paste", "take-out-missing"]);
        assert_eq!(blank[0].enabled, can_paste);
    }
}

/// What has a label or a tag is listed as a collection is: Delete takes that off, and the originals go to the
/// trash by a command that says so.
#[test]
fn the_list_of_a_label_has_the_menus_of_a_collection() {
    let in_collection = ListMenuFacts {
        place: 3,
        ..everything()
    };
    for (place, off) in [(4, "라벨 떼기"), (5, "태그 떼기")] {
        let facts = ListMenuFacts {
            place,
            ..in_collection.clone()
        };
        let items = row(&facts, WINDOWS);
        assert_eq!(ids(&items), ids(&row(&in_collection, WINDOWS)), "{off}");
        let shown = titles(&items);
        assert!(!shown.contains(&"모음에서 빼기"), "{shown:?}");
        let out = titled(&items, off);
        assert_eq!((out.id.as_str(), &*out.shortcut), ("delete", "<trash>"));
        assert!(shown.contains(&"원본을 휴지통으로 보내기"), "{shown:?}");
        let blank_of = |facts: &ListMenuFacts| titles(&blank(facts, MACOS)).join("|");
        assert_eq!(blank_of(&facts), blank_of(&in_collection));
    }
}

#[test]
fn a_list_of_many_folders_offers_the_place_of_an_item_and_makes_nothing() {
    let deep = |facts: ListMenuFacts| ListMenuFacts {
        deep: true,
        ..facts
    };
    // One file: its place, and neither a new file nor a paste, which would have no folder.
    let items = row(&deep(ListMenuFacts::default()), WINDOWS);
    let shown = ids(&items);
    let open = shown.iter().position(|id| *id == "open").expect("열기");
    assert_eq!(shown[open + 1], "open-location");
    assert_eq!(
        titled(&items, "파일 위치 열기").id.as_str(),
        "open-location"
    );
    for absent in ["paste-into", "paste-move-into"] {
        assert!(!shown.contains(&absent), "{absent} in {shown:?}");
    }
    assert!(!titles(&items).contains(&"새 파일"));
    assert!(shown.contains(&"more-options"));
    // One folder takes a paste.
    let items = row(&deep(everything()), WINDOWS);
    assert!(ids(&items).contains(&"paste-into"));
    // Items of several folders: no place that is theirs, and no menu of the system's.
    let several = ListMenuFacts {
        one_file: false,
        one_item: false,
        scattered: true,
        ..ListMenuFacts::default()
    };
    let shown = row(&deep(several), WINDOWS);
    let shown = ids(&shown);
    assert!(!shown.contains(&"open-location"));
    assert!(!shown.contains(&"more-options"));
    // The part without items: what is the folder's own, and nothing that makes an item.
    let items = blank(&deep(ListMenuFacts::default()), WINDOWS);
    let shown = ids(&items);
    assert_eq!(shown.first(), Some(&"undo"));
    for absent in ["new-folder", "paste", "folder-more-options"] {
        assert!(!shown.contains(&absent), "{absent} in {shown:?}");
    }
    assert!(shown.contains(&"folder-properties"));
    // A folder's own list has no 파일 위치 열기.
    assert!(!ids(&row(&everything(), WINDOWS)).contains(&"open-location"));
}
