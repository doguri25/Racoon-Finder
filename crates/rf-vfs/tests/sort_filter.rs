use std::cmp::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rf_core::{Attributes, Entry, EntryKind, Facts, Moment};
use rf_vfs::SortKey::{Kind, Modified, Name, Size};
use rf_vfs::SortOrder::{Ascending, Descending};
use rf_vfs::{
    SortBy, SortKey, SortOrder, SortSpec, VisibilityFilter, compare_entries, merge_entries,
    sort_entries, sort_entries_with,
};

fn f(name: &str) -> Entry {
    Entry::new(name, EntryKind::File)
}

fn d(name: &str) -> Entry {
    Entry::new(name, EntryKind::Dir)
}

fn sized(name: &str, size: u64) -> Entry {
    let mut x = f(name);
    x.size = size;
    x
}

fn names(v: &[Entry]) -> Vec<String> {
    v.iter()
        .map(|x| x.name.to_string_lossy().into_owned())
        .collect()
}

fn by(key: SortKey, order: SortOrder) -> SortBy {
    SortBy { key, order }
}

fn spec(primary: SortBy, folders_first: bool) -> SortSpec {
    SortSpec {
        primary,
        secondary: None,
        folders_first,
        by_folder: false,
    }
}

fn sorted(mut v: Vec<Entry>, s: SortSpec) -> Vec<String> {
    sort_entries(&mut v, &s);
    names(&v)
}

#[test]
fn default_is_natural_name_order_with_folders_first() {
    assert_eq!(SortSpec::default(), spec(by(Name, Ascending), true));
    let v = vec![
        f("file10.txt"),
        f("file2.txt"),
        f("File1.txt"),
        d("dir B"),
        d("dir a"),
    ];
    assert_eq!(
        sorted(v, SortSpec::default()),
        ["dir a", "dir B", "File1.txt", "file2.txt", "file10.txt"]
    );
    assert_eq!(
        sorted(vec![f("사진10.jpg"), f("사진2.jpg")], SortSpec::default()),
        ["사진2.jpg", "사진10.jpg"]
    );
}

#[test]
fn folders_first_and_direction() {
    let v = || vec![f("a.txt"), d("m-folder"), f("z.txt")];
    assert_eq!(
        sorted(v(), spec(by(Name, Ascending), false)),
        ["a.txt", "m-folder", "z.txt"]
    );
    assert_eq!(
        sorted(v(), spec(by(Name, Ascending), true)),
        ["m-folder", "a.txt", "z.txt"]
    );
    assert_eq!(
        sorted(v(), spec(by(Name, Descending), true)),
        ["m-folder", "z.txt", "a.txt"]
    );
    assert_eq!(
        sorted(v(), spec(by(Name, Descending), false)),
        ["z.txt", "m-folder", "a.txt"]
    );
}

#[test]
fn size_and_modified_orders() {
    let v = || {
        vec![
            sized("c", 30),
            sized("a", 10),
            sized("b", 20),
            sized("e", 5),
            sized("d", 5),
        ]
    };
    assert_eq!(
        sorted(v(), spec(by(Size, Ascending), false)),
        ["d", "e", "a", "b", "c"]
    );
    assert_eq!(
        sorted(v(), spec(by(Size, Descending), false)),
        ["c", "b", "a", "d", "e"]
    );
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
    let at = |name: &str, time: Option<SystemTime>| {
        let mut entry = f(name);
        entry.modified = time;
        entry
    };
    let timed = || {
        vec![
            at("old", Some(t0)),
            at("new", Some(t0 + Duration::from_secs(60))),
            at("none", None),
        ]
    };
    assert_eq!(
        sorted(timed(), spec(by(Modified, Ascending), false)),
        ["none", "old", "new"]
    );
    assert_eq!(
        sorted(timed(), spec(by(Modified, Descending), false)),
        ["new", "old", "none"]
    );
}

#[test]
fn kind_sort_groups_by_kind_then_extension() {
    let v = vec![
        Entry::new("l", EntryKind::Symlink),
        f("b.txt"),
        f("a.png"),
        f("noext"),
        d("x"),
        f("c.PNG"),
    ];
    assert_eq!(
        sorted(v, spec(by(Kind, Ascending), false)),
        ["x", "noext", "a.png", "c.PNG", "b.txt", "l"]
    );
}

#[test]
fn created_and_extension_orders() {
    let at = |name: &str, secs: Option<u64>| {
        let mut x = f(name);
        x.created = secs.map(|secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        x
    };
    // An unknown creation time (a file system that does not keep one) sorts first.
    let v = || {
        vec![
            at("new", Some(30)),
            at("unknown", None),
            at("old", Some(10)),
        ]
    };
    assert_eq!(
        sorted(v(), spec(by(SortKey::Created, Ascending), true)),
        ["unknown", "old", "new"]
    );
    assert_eq!(
        sorted(v(), spec(by(SortKey::Created, Descending), true)),
        ["new", "old", "unknown"]
    );

    // The extension alone, in any case; no extension (a folder, a link, `noext`) sorts first,
    // and a tie goes by the name.
    let v = vec![
        Entry::new("l.png", EntryKind::Symlink),
        f("b.txt"),
        f("c.PNG"),
        f("noext"),
        d("x"),
        f("a.png"),
    ];
    assert_eq!(
        sorted(v, spec(by(SortKey::Extension, Ascending), false)),
        ["l.png", "noext", "x", "a.png", "c.PNG", "b.txt"]
    );
}

#[test]
fn an_unknown_access_time_sorts_last_both_ways_and_ties_keep_their_order() {
    let at = |name: &str, secs: Option<u64>| {
        let mut x = f(name);
        x.accessed = secs.map(|secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        x
    };
    let v = || {
        vec![
            at("b-unknown", None),
            at("new", Some(30)),
            at("a-unknown", None),
            at("old", Some(10)),
            at("also-old", Some(10)),
            d("folder"),
        ]
    };
    // The folder has no time either: with folders first it goes first all the same, without
    // them it goes with the other unknown times, by name.
    assert_eq!(
        sorted(v(), spec(by(SortKey::Accessed, Ascending), true)),
        ["folder", "also-old", "old", "new", "a-unknown", "b-unknown"]
    );
    assert_eq!(
        sorted(v(), spec(by(SortKey::Accessed, Descending), true)),
        ["folder", "new", "also-old", "old", "a-unknown", "b-unknown"]
    );
    assert_eq!(
        sorted(v(), spec(by(SortKey::Accessed, Descending), false)),
        ["new", "also-old", "old", "a-unknown", "b-unknown", "folder"]
    );
    // Equal keys and names compare equal, so the sort keeps them as they came, either way.
    let mut twins = vec![
        at("x", None),
        at("x", None),
        at("x", Some(5)),
        at("x", Some(5)),
    ];
    twins[0].size = 1;
    twins[2].size = 3;
    for order in [Ascending, Descending] {
        let mut v = twins.clone();
        sort_entries(&mut v, &spec(by(SortKey::Accessed, order), false));
        let sizes: Vec<u64> = v.iter().map(|x| x.size).collect();
        assert_eq!(sizes, [3, 0, 1, 0], "{order:?}");
    }
    assert_eq!(
        compare_entries(
            &at("x", None),
            &at("x", Some(1)),
            &spec(by(SortKey::Accessed, Descending), false)
        ),
        Ordering::Greater
    );
}

/// Only a file has an extension to sort by, as the 확장자 column shows: a link may lead to a
/// folder (`앨범.2025`), which the listing does not tell, so it sorts with the items that have
/// none, by its name, and so does it among the links of a kind sort.
#[test]
fn a_link_sorts_as_an_item_without_an_extension() {
    let link = |name: &str| Entry::new(name, EntryKind::Symlink);
    let v = || {
        vec![
            f("보고서.2025"),
            link("앨범.2025"),
            f("가계부.2024"),
            link("바로 가기.aaa"),
            d("자료.2025"),
        ]
    };
    assert_eq!(
        sorted(v(), spec(by(SortKey::Extension, Ascending), false)),
        [
            "바로 가기.aaa",
            "앨범.2025",
            "자료.2025",
            "가계부.2024",
            "보고서.2025"
        ]
    );
    // A tie goes by the name ascending, whatever the direction.
    assert_eq!(
        sorted(v(), spec(by(SortKey::Extension, Descending), false)),
        [
            "보고서.2025",
            "가계부.2024",
            "바로 가기.aaa",
            "앨범.2025",
            "자료.2025"
        ]
    );
    // Folders, files by extension, then the links by name.
    assert_eq!(
        sorted(v(), spec(by(Kind, Ascending), false)),
        [
            "자료.2025",
            "가계부.2024",
            "보고서.2025",
            "바로 가기.aaa",
            "앨범.2025"
        ]
    );
}

#[test]
fn secondary_key_breaks_ties() {
    let v = vec![
        sized("small.txt", 1),
        sized("z-big.txt", 9),
        sized("a.png", 5),
    ];
    let s = SortSpec {
        primary: by(Kind, Ascending),
        secondary: Some(by(Size, Descending)),
        folders_first: false,
        by_folder: false,
    };
    assert_eq!(sorted(v, s), ["a.png", "z-big.txt", "small.txt"]);
}

#[test]
fn sort_agrees_with_compare_entries() {
    let entries: Vec<Entry> = (0..200u64)
        .map(|i| {
            let id = (i * 37) % 200;
            let mut entry = if i % 7 == 0 {
                d(&format!("item{id}"))
            } else {
                f(&format!("item{id}.t{}", i % 3))
            };
            entry.size = (i * 13) % 50;
            entry.modified =
                (i % 5 != 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(i % 17));
            entry
        })
        .collect();
    let specs = [
        SortSpec::default(),
        spec(by(Size, Descending), true),
        spec(by(Modified, Ascending), false),
        SortSpec {
            primary: by(Kind, Ascending),
            secondary: Some(by(Name, Descending)),
            folders_first: false,
            by_folder: false,
        },
    ];
    for sort_spec in specs {
        let mut ordered = entries.clone();
        sort_entries(&mut ordered, &sort_spec);
        assert_eq!(ordered.len(), entries.len());
        let in_order = ordered
            .windows(2)
            .all(|pair| compare_entries(&pair[0], &pair[1], &sort_spec) != Ordering::Greater);
        assert!(in_order, "{sort_spec:?}");
    }
}

/// An item of the trash: named by its id, shown by the name it had, from `origin`, trashed at
/// second `deleted`.
fn trashed(id: &str, label: &str, origin: Option<&str>, deleted: Option<u64>) -> Entry {
    let mut entry = f(id);
    entry.label = Some(label.into());
    entry.origin = origin.map(std::path::PathBuf::from);
    entry.deleted = deleted.map(|secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
    entry
}

#[test]
fn items_named_by_an_id_sort_by_the_name_they_show_their_origin_and_deletion() {
    let items = || {
        vec![
            trashed("$R3", "b10.txt", Some("/home/u/docs"), Some(30)),
            trashed("$R1", "B2.txt", None, None),
            trashed("$R2", "a.txt", Some("/home/u/Downloads"), Some(10)),
            trashed("$R4", "a.txt", Some("/home/u/docs10"), Some(20)),
        ]
    };
    // By the name shown, naturally and ignoring case; the ids break the tie of two `a.txt`.
    assert_eq!(
        sorted(items(), SortSpec::default()),
        ["$R2", "$R4", "$R1", "$R3"]
    );
    // By the folder they came from, an unknown one first, in natural order (docs before
    // docs10, Downloads after both).
    assert_eq!(
        sorted(items(), spec(by(SortKey::Origin, Ascending), true)),
        ["$R1", "$R3", "$R4", "$R2"]
    );
    assert_eq!(
        sorted(items(), spec(by(SortKey::Origin, Descending), true)),
        ["$R2", "$R4", "$R3", "$R1"]
    );
    // By the time they were trashed, an unknown time first.
    assert_eq!(
        sorted(items(), spec(by(SortKey::Deleted, Ascending), true)),
        ["$R1", "$R2", "$R4", "$R3"]
    );
    // The extension is the name's, not the id's.
    let mut kinds = vec![trashed("x.bin", "photo.png", None, None), f("a.txt")];
    sort_entries(&mut kinds, &spec(by(SortKey::Extension, Ascending), true));
    assert_eq!(names(&kinds), ["x.bin", "a.txt"]);
    // The sort agrees with the single comparison.
    for key in [Name, SortKey::Origin, SortKey::Deleted] {
        let sort_spec = spec(by(key, Ascending), false);
        let mut ordered = items();
        sort_entries(&mut ordered, &sort_spec);
        assert!(
            ordered
                .windows(2)
                .all(|pair| compare_entries(&pair[0], &pair[1], &sort_spec) != Ordering::Greater),
            "{key:?}"
        );
    }
}

#[test]
fn visibility_filter_follows_explorer_rules() {
    let mk = |n: &str, a: Attributes| {
        let mut x = f(n);
        x.attributes = a;
        x
    };
    let all = vec![
        mk("plain", Attributes::empty()),
        mk("hidden", Attributes::HIDDEN),
        mk("system", Attributes::SYSTEM),
        mk("protected", Attributes::HIDDEN | Attributes::SYSTEM),
    ];
    let shown = |flt: VisibilityFilter| {
        let mut v = all.clone();
        flt.retain(&mut v);
        names(&v)
    };
    assert_eq!(shown(VisibilityFilter::default()), ["plain", "system"]);
    assert_eq!(
        shown(VisibilityFilter {
            show_hidden: true,
            show_system: false
        }),
        ["plain", "hidden", "system"]
    );
    assert_eq!(
        shown(VisibilityFilter {
            show_hidden: true,
            show_system: true
        }),
        ["plain", "hidden", "system", "protected"]
    );
    assert_eq!(
        shown(VisibilityFilter {
            show_hidden: false,
            show_system: true
        }),
        ["plain", "system"]
    );
    assert!(
        VisibilityFilter::default().is_visible(&all[0])
            && !VisibilityFilter::default().is_visible(&all[1])
    );
}

/// The items of a list from below a folder, each named by its path from there and shown by its
/// own name, sort by their folders, and by the names they show whatever the folders.
#[test]
fn items_from_below_a_folder_sort_by_their_folders() {
    let below = |folder: &str, name: &str| {
        let path = std::path::Path::new(folder).join(name);
        let mut entry = Entry::new(path, EntryKind::File);
        if !folder.is_empty() {
            entry.label = Some(name.into());
        }
        entry
    };
    let mut items = vec![
        below("b10", "a.txt"),
        below("b2", "z.txt"),
        below("", "m.txt"),
        below("b2", "b.txt"),
    ];
    let shown = |items: &[Entry]| -> Vec<String> {
        items
            .iter()
            .map(|entry| entry.shown_name().to_string_lossy().into_owned())
            .collect()
    };
    sort_entries(&mut items, &spec(by(SortKey::Folder, Ascending), true));
    assert_eq!(shown(&items), ["m.txt", "b.txt", "z.txt", "a.txt"]);
    sort_entries(&mut items, &spec(by(SortKey::Folder, Descending), true));
    assert_eq!(shown(&items), ["a.txt", "b.txt", "z.txt", "m.txt"]);
    sort_entries(&mut items, &SortSpec::default());
    assert_eq!(shown(&items), ["a.txt", "b.txt", "m.txt", "z.txt"]);
}

/// The names in the order of `spec`, when each file says of itself what `facts` tells.
fn sorted_by_facts(
    names_of: &[&str],
    spec: SortSpec,
    facts: impl Fn(&str) -> Option<Facts>,
) -> Vec<String> {
    let mut entries: Vec<Entry> = names_of.iter().map(|name| f(name)).collect();
    entries.push(d("folder"));
    let of = |entry: &Entry| facts(&entry.name.to_string_lossy()).map(Arc::new);
    sort_entries_with(&mut entries, &spec, &of);
    // One after the other into the list gives the same.
    let mut merged = Vec::new();
    for entry in entries.iter().rev() {
        merge_entries(&mut merged, vec![entry.clone()], &spec, &of);
    }
    assert_eq!(names(&merged), names(&entries));
    names(&entries)
}

#[test]
fn pictures_sort_by_how_many_pixels_they_have() {
    let size = |name: &str| {
        let size = match name {
            "small" => (10, 10),
            "wide" => (400, 100),
            "tall" => (100, 400),
            "large" => (300, 300),
            "huge" => (u32::MAX, u32::MAX),
            _ => return None,
        };
        Some(Facts {
            size: Some(size),
            ..Facts::default()
        })
    };
    let all = ["wide", "none", "huge", "large", "small", "tall"];
    let up = spec(by(SortKey::Dimensions, Ascending), true);
    assert_eq!(
        sorted_by_facts(&all, up, size),
        ["folder", "small", "tall", "wide", "large", "huge", "none"]
    );
    // What is not known stays last, and the folder first.
    let down = spec(by(SortKey::Dimensions, Descending), true);
    assert_eq!(
        sorted_by_facts(&all, down, size),
        ["folder", "huge", "large", "wide", "tall", "small", "none"]
    );
}

#[test]
fn songs_sort_by_who_plays_them_and_then_by_the_album() {
    let song = |name: &str| {
        let (artist, album) = match name {
            "1" => (Some("Band 10"), Some("B")),
            "2" => (Some("band 2"), Some("Z")),
            "3" => (Some("Band 10"), Some("a")),
            "4" => (None, Some("A")),
            "5" => (Some("가수"), None),
            _ => return None,
        };
        Some(Facts {
            artist: artist.map(Into::into),
            album: album.map(Into::into),
            ..Facts::default()
        })
    };
    let order = SortSpec {
        primary: by(SortKey::Artist, Ascending),
        secondary: Some(by(SortKey::Album, Ascending)),
        folders_first: false,
        by_folder: false,
    };
    assert_eq!(
        sorted_by_facts(&["1", "2", "3", "4", "5", "6"], order, song),
        ["2", "3", "1", "5", "4", "6", "folder"]
    );
}

#[test]
fn times_lengths_and_pages_sort_and_what_is_not_known_is_last() {
    let facts = |name: &str| {
        let number: u8 = name.parse().ok()?;
        Some(Facts {
            taken: Some(Moment {
                year: 2024,
                month: number,
                day: 1,
                hour: 0,
                minute: 0,
                second: 0,
            }),
            length: Some(Duration::from_secs(number.into())),
            pages: Some(number.into()),
            ..Facts::default()
        })
    };
    for key in [SortKey::Taken, SortKey::Length, SortKey::Pages] {
        assert!(key.needs_facts());
        let up = spec(by(key, Ascending), true);
        assert_eq!(
            sorted_by_facts(&["11", "x", "2"], up, facts),
            ["folder", "2", "11", "x"],
            "{key:?}"
        );
        let down = spec(by(key, Descending), true);
        assert_eq!(
            sorted_by_facts(&["2", "x", "11"], down, facts),
            ["folder", "11", "2", "x"],
            "{key:?}"
        );
    }
    // An order that does not look at them does not ask.
    let mut entries = vec![f("b"), f("a")];
    sort_entries_with(&mut entries, &SortSpec::default(), &|_| {
        panic!("asked for facts")
    });
    assert_eq!(names(&entries), ["a", "b"]);
}
