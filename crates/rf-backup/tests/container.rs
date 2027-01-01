//! Backups written and read, and files that only look like one.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use rf_backup::{
    At, Backup, BadBackup, Collection, FORMAT, Item, Labelled, Labels, MOST_BYTES, MOST_KINDS,
    MOST_LABELLED, MOST_LISTED, MOST_TAGS, Manifest, Part, Place, System, Worn, read, read_file,
    write,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// The version of the settings in the backups here.
const SETTINGS: u32 = 3;

fn place(text: &str) -> Place {
    Place::from(text.to_owned())
}

fn worn(name: &str, tags: &[u16]) -> Worn {
    Worn {
        name: name.to_owned(),
        dir: false,
        label: None,
        tags: tags.to_vec(),
    }
}

/// A backup with something in every part.
fn whole() -> Backup {
    let stick = At::Disk {
        id: "NTFS 1a2b3c4d".to_owned(),
        root: place(r"windows:E:\"),
        way: vec!["수업".to_owned(), "2학기".to_owned()],
    };
    Backup {
        manifest: Manifest {
            format: FORMAT,
            settings: SETTINGS,
            app: "0.15.0-rc.1+a".to_owned(),
            system: System::Windows,
            made: 1_798_761_600,
            parts: Part::ALL.to_vec(),
        },
        settings: Some("theme = \"dark\"\n[[favorites]]\npath = 'known:documents/수업'\n".into()),
        theme: Some("name = \"내 테마\"\n".to_owned()),
        collections: vec![
            Collection {
                name: "시험지".to_owned(),
                items: vec![
                    Item {
                        at: place("known:documents/수업"),
                        dir: true,
                    },
                    Item {
                        at: place(r"windows:D:\자료\a.hwp"),
                        dir: false,
                    },
                ],
            },
            Collection {
                name: "빈 모음".to_owned(),
                items: Vec::new(),
            },
        ],
        labels: Labels {
            names: BTreeMap::from([("red".to_owned(), "급함".to_owned())]),
            tags: ["여행", "2026", "a"].map(str::to_owned).to_vec(),
            folders: vec![
                Labelled {
                    at: At::Folder(place("known:home")),
                    items: vec![
                        Worn {
                            name: "Trip".to_owned(),
                            dir: true,
                            label: Some("red".to_owned()),
                            tags: vec![1, 0],
                        },
                        worn("b.hwp", &[2]),
                    ],
                },
                Labelled {
                    at: stick,
                    items: vec![worn("c", &[])],
                },
            ],
        },
    }
}

fn written(backup: &Backup) -> Vec<u8> {
    let mut to = Cursor::new(Vec::new());
    write(backup, &mut to).expect("written");
    to.into_inner()
}

fn open(bytes: &[u8]) -> Result<Backup, BadBackup> {
    read(bytes, SETTINGS)
}

/// A file of a zip made by hand, which can lie.
#[derive(Clone)]
struct Entry {
    name: String,
    /// As it is in the zip.
    data: Vec<u8>,
    method: u16,
    flags: u16,
    /// The Unix mode and the attributes of DOS.
    attributes: u32,
    crc: u32,
    /// How long it says it is unpacked.
    size: u32,
    /// Where it says its header is, when that is not where it is.
    at: Option<u32>,
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

fn entry(name: &str, data: impl AsRef<[u8]>) -> Entry {
    let data = data.as_ref();
    Entry {
        name: name.to_owned(),
        data: data.to_vec(),
        method: 0,
        flags: 0,
        attributes: 0o100_644 << 16,
        crc: crc32(data),
        size: u32::try_from(data.len()).unwrap(),
        at: None,
    }
}

/// What both headers of `entry` have in the same order, from its flags to the length of its name.
fn told(entry: &Entry, packed: u32) -> Vec<u8> {
    let name = u16::try_from(entry.name.len()).unwrap();
    let mut told = Vec::new();
    for number in [entry.flags, entry.method, 0, 0x21] {
        told.extend(number.to_le_bytes());
    }
    for number in [entry.crc, packed, entry.size] {
        told.extend(number.to_le_bytes());
    }
    told.extend(name.to_le_bytes());
    told.extend(0_u16.to_le_bytes());
    told
}

fn zip_of(entries: &[Entry]) -> Vec<u8> {
    let mut zip = Vec::new();
    let mut list = Vec::new();
    for entry in entries {
        let at = u32::try_from(zip.len()).unwrap();
        let told = told(entry, u32::try_from(entry.data.len()).unwrap());
        zip.extend(b"PK\x03\x04\x14\x00");
        zip.extend(&told);
        zip.extend(entry.name.as_bytes());
        zip.extend(&entry.data);
        // Made by Unix, so that its modes count.
        list.extend(b"PK\x01\x02\x14\x03\x14\x00");
        list.extend(&told);
        list.extend([0; 6]);
        list.extend(entry.attributes.to_le_bytes());
        list.extend(entry.at.unwrap_or(at).to_le_bytes());
        list.extend(entry.name.as_bytes());
    }
    let start = u32::try_from(zip.len()).unwrap();
    zip.extend(&list);
    zip.extend(end(
        u16::try_from(entries.len()).unwrap(),
        u32::try_from(list.len()).unwrap(),
        start,
    ));
    zip
}

/// The record a zip ends with.
fn end(count: u16, size: u32, start: u32) -> Vec<u8> {
    let mut end = b"PK\x05\x06\0\0\0\0".to_vec();
    end.extend(count.to_le_bytes());
    end.extend(count.to_le_bytes());
    end.extend(size.to_le_bytes());
    end.extend(start.to_le_bytes());
    end.extend([0, 0]);
    end
}

/// The files of `backup` as entries to change.
fn entries(backup: &Backup) -> Vec<Entry> {
    let mut zip = ZipArchive::new(Cursor::new(written(backup))).expect("a zip");
    (0..zip.len())
        .map(|at| {
            let mut file = zip.by_index(at).expect("a file");
            let mut data = Vec::new();
            file.read_to_end(&mut data).expect("read");
            entry(&file.name().expect("a name"), data)
        })
        .collect()
}

/// [`whole`] with `data` as its file `name`.
fn with(name: &str, data: impl AsRef<[u8]>) -> Vec<u8> {
    let mut entries = entries(&whole());
    let there = entries.iter_mut().find(|entry| entry.name == name);
    *there.expect("a file of a backup") = entry(name, data);
    zip_of(&entries)
}

fn manifest(format: u64, settings: u64, parts: &str) -> String {
    format!(
        r#"{{"format":{format},"settings":{settings},"app":"1.0.0","system":"linux","made":5,"parts":[{parts}]}}"#
    )
}

/// `data` packed with deflate, as the data of an entry that says it is `size` long.
fn deflated(name: &str, data: &[u8], size: u32) -> Entry {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file(name, options).unwrap();
    zip.write_all(data).unwrap();
    let mut zip = zip.finish_into_readable().unwrap();
    let mut packed = Vec::new();
    zip.by_index_raw(0)
        .unwrap()
        .read_to_end(&mut packed)
        .unwrap();
    Entry {
        data: packed,
        method: 8,
        size,
        crc: crc32(data),
        ..entry(name, [])
    }
}

#[test]
fn a_backup_reads_back() {
    let backup = whole();
    let bytes = written(&backup);
    assert_eq!(open(&bytes), Ok(backup.clone()));
    // And what the tests here make by hand is a zip like it.
    assert_eq!(open(&zip_of(&entries(&backup))), Ok(backup));
}

#[test]
fn a_tag_is_found_by_its_number() {
    let labels = open(&written(&whole())).expect("a backup").labels;
    let items = &labels.folders[0].items;
    assert!(labels.tags_of(&items[0]).eq(["2026", "여행"]));
    assert!(labels.tags_of(&items[1]).eq(["a"]));
    assert_eq!(labels.tags_of(&labels.folders[1].items[0]).count(), 0);
    // One made by hand may have none of that number.
    assert!(labels.tags_of(&worn("x", &[3, 1])).eq(["2026"]));
}

#[test]
fn a_part_left_out_is_not_in_the_file() {
    let names = |backup: &Backup| -> Vec<String> {
        let entries = entries(backup).into_iter();
        entries.map(|entry| entry.name).collect()
    };
    let mut backup = whole();
    let all = [
        "manifest.json",
        "settings.toml",
        "theme.toml",
        "collections.json",
        "labels.json",
    ];
    assert_eq!(names(&backup), all);

    backup.manifest.parts = vec![Part::Labels, Part::Favorites];
    assert_eq!(
        names(&backup),
        ["manifest.json", "settings.toml", "labels.json"]
    );
    let back = open(&written(&backup)).expect("a backup");
    assert_eq!(back.manifest.parts, [Part::Favorites, Part::Labels]);
    assert!(back.theme.is_none() && back.collections.is_empty());
    assert!(back.labels == backup.labels && back.settings == backup.settings);

    backup.manifest.parts = vec![Part::Collections];
    backup.settings = None;
    assert_eq!(names(&backup), ["manifest.json", "collections.json"]);
    let back = open(&written(&backup)).expect("a backup");
    assert!(back.settings.is_none() && back.labels == Labels::default());
    assert_eq!(back.collections, backup.collections);

    // Settings that are asked for and not there are not taken for none.
    backup.manifest.parts = vec![Part::Look, Part::Collections];
    let mut to = Cursor::new(Vec::new());
    assert!(write(&backup, &mut to).is_err());
    assert_eq!(to.into_inner(), [] as [u8; 0]);
}

#[test]
fn a_newer_format_is_told_before_the_rest_is_read() {
    let newer = Err(BadBackup::Newer);
    // Its other files are junk, have other names, and are more than this version knows.
    let junk = |number| entry(&format!("part-{number}.bin"), b"\0junk");
    let mut entries: Vec<Entry> = (0..12).map(junk).collect();
    entries[3].method = 99;
    entries.insert(4, entry("manifest.json", manifest(2, 3, "")));
    assert_eq!(open(&zip_of(&entries)), newer);
    // What else is in its manifest is not looked at either.
    for text in [
        r#"{"format":2}"#,
        r#"{"format":99999999999,"system":"another","made":"today"}"#,
    ] {
        assert_eq!(open(&with("manifest.json", text)), newer, "{text}");
    }
}

#[test]
fn newer_settings_are_told() {
    let bytes = written(&whole());
    assert_eq!(read(&bytes, SETTINGS - 1), Err(BadBackup::Newer));
    assert!(read(&bytes, SETTINGS).is_ok() && read(&bytes, SETTINGS + 1).is_ok());
    let text = r#"{"format":1,"settings":4,"system":"another"}"#;
    assert_eq!(open(&with("manifest.json", text)), Err(BadBackup::Newer));
}

#[test]
fn a_manifest_that_says_something_else_is_refused() {
    let damaged = [
        "",
        "{",
        "\u{feff}{}",
        r#"{"format":0,"settings":3,"app":"1","system":"linux","made":5,"parts":[]}"#,
        r#"{"format":1,"settings":3,"app":"1","system":"linux","made":5}"#,
        r#"{"format":1,"settings":3,"app":"1","system":"another","made":5,"parts":[]}"#,
        r#"{"format":1,"settings":-3,"app":"1","system":"linux","made":5,"parts":[]}"#,
        r#"{"format":1,"settings":3,"app":"1","system":"linux","made":5,"parts":[1]}"#,
    ];
    for text in damaged {
        let read = open(&with("manifest.json", text));
        assert_eq!(read, Err(BadBackup::Damaged), "{text}");
    }
    let long = format!("{}{}", manifest(1, 3, ""), " ".repeat(64 * 1024));
    assert_eq!(open(&with("manifest.json", long)), Err(BadBackup::TooLarge));
}

#[test]
fn what_a_manifest_says_is_taken_as_far_as_it_makes_sense() {
    // A part this version does not know is left out, and so is its file's content.
    let parts = r#""labels","servers","favorites","labels""#;
    let back = open(&with("manifest.json", manifest(1, 2, parts))).expect("a backup");
    assert_eq!(back.manifest.parts, [Part::Favorites, Part::Labels]);
    assert_eq!(back.manifest.settings, 2);
    assert!(back.theme.is_none() && back.collections.is_empty());
    assert!(back.labels == whole().labels && back.settings == whole().settings);

    let app = |app: &str, made: &str| {
        let text = format!(
            r#"{{"format":1,"settings":3,"app":"{app}","system":"macos","made":{made},"parts":[]}}"#
        );
        let back = open(&with("manifest.json", text)).expect("a backup");
        assert_eq!(back.manifest.system, System::MacOs);
        assert!(back.settings.is_none());
        (back.manifest.app, back.manifest.made)
    };
    assert_eq!(app("1.2.3-rc.1+b", "7"), ("1.2.3-rc.1+b".to_owned(), 7));
    for odd in ["<b>1.0</b>", "1.0 ", "가", "123456789.123456789.1", ""] {
        assert_eq!(app(odd, "0").0, "", "{odd}");
    }
    // A day that no calendar has is none to show.
    assert_eq!(app("1", "-5").1, 0);
    assert_eq!(app("1", "9223372036854775807").1, 253_402_300_799);
}

#[test]
fn a_part_without_its_file_is_damaged() {
    for (name, part) in [
        ("settings.toml", r#""favorites""#),
        ("collections.json", r#""collections""#),
        ("labels.json", r#""labels""#),
    ] {
        let mut entries = entries(&whole());
        entries.retain(|entry| entry.name != name);
        assert_eq!(open(&zip_of(&entries)), Err(BadBackup::Damaged), "{name}");
        // When the manifest does not say it is there, nothing is missing.
        let others = [r#""favorites""#, r#""collections""#, r#""labels""#];
        let others: Vec<&str> = others.into_iter().filter(|&other| other != part).collect();
        entries[0] = entry("manifest.json", manifest(1, 3, &others.join(",")));
        assert!(open(&zip_of(&entries)).is_ok(), "{name}");
    }
    // The user may have no theme.
    let mut entries = entries(&whole());
    entries.retain(|entry| entry.name != "theme.toml");
    assert!(open(&zip_of(&entries)).is_ok_and(|back| back.theme.is_none()));
}

#[test]
fn a_file_of_another_name_is_refused() {
    for name in [
        "connections.json",
        "../settings.toml",
        "Settings.toml",
        "a/settings.toml",
        "",
    ] {
        let mut entries = entries(&whole());
        entries.pop();
        entries.push(entry(name, "x"));
        assert_eq!(open(&zip_of(&entries)), Err(BadBackup::Damaged), "{name}");
    }
}

#[test]
fn a_name_twice_is_refused() {
    for name in ["settings.toml", "manifest.json"] {
        let mut entries = entries(&whole());
        entries.retain(|entry| entry.name != "theme.toml");
        let again = entries.iter().find(|entry| entry.name == name).cloned();
        entries.push(again.expect("a file"));
        assert_eq!(open(&zip_of(&entries)), Err(BadBackup::Damaged), "{name}");
    }
}

#[test]
fn a_link_a_folder_and_a_locked_entry_are_refused() {
    type Change = fn(&mut Entry);
    let changes: [(&str, Change); 5] = [
        ("a link", |entry| entry.attributes = 0o120_777 << 16),
        ("a folder by its mode", |entry| {
            entry.attributes = 0o040_755 << 16;
        }),
        ("a pipe", |entry| entry.attributes = 0o010_644 << 16),
        ("a folder by its name", |entry| entry.name.push('/')),
        ("locked", |entry| entry.flags = 1),
    ];
    for (what, change) in changes {
        for at in 0..5 {
            let mut entries = entries(&whole());
            change(&mut entries[at]);
            let read = open(&zip_of(&entries));
            // Without its manifest it is no backup at all.
            let bad = [BadBackup::Damaged, BadBackup::NotOne];
            assert!(read.is_err_and(|error| bad.contains(&error)), "{what} {at}");
        }
    }
}

#[test]
fn another_method_is_refused() {
    for method in [1, 9, 12, 14, 93, 95, 99] {
        for at in 0..5 {
            let mut entries = entries(&whole());
            entries[at].method = method;
            let read = open(&zip_of(&entries));
            assert_eq!(read, Err(BadBackup::Damaged), "{method} {at}");
        }
    }
}

#[test]
fn entries_over_one_another_are_refused() {
    let mut entries = entries(&whole());
    // The theme is what the settings are: its header says another name, which no reader minds.
    let settings = entries[1].clone();
    entries[2] = Entry {
        name: "theme.toml".to_owned(),
        at: Some(u32::try_from(30 + 13 + entries[0].data.len()).unwrap()),
        ..settings
    };
    assert_eq!(open(&zip_of(&entries)), Err(BadBackup::Damaged));
}

#[test]
fn a_hundred_thousand_names_are_refused_before_they_are_read() {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("manifest.json", options).unwrap();
    zip.write_all(manifest(1, 3, "").as_bytes()).unwrap();
    for number in 1..100_000 {
        zip.start_file(format!("{number}"), options).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    assert_eq!(open(&bytes), Err(BadBackup::Damaged));
    // As many as a zip without 64-bit numbers can have.
    let names: Vec<Entry> = (0..65_000)
        .map(|number| entry(&number.to_string(), ""))
        .collect();
    assert_eq!(open(&zip_of(&names)), Err(BadBackup::NotOne));
}

#[test]
fn a_second_end_record_is_refused() {
    let bytes = written(&whole());
    let (_, last) = bytes.split_at(bytes.len() - 22);
    let twice = [&bytes, last].concat();
    assert_eq!(open(&twice), Err(BadBackup::Damaged));
    // One that says there is nothing, behind one that says what there is.
    let empty = [&bytes[..], &end(0, 0, u32::try_from(bytes.len()).unwrap())].concat();
    assert_eq!(open(&empty), Err(BadBackup::Damaged));
}

#[test]
fn a_comment_after_the_end_is_refused() {
    let mut bytes = written(&whole());
    let at = bytes.len() - 2;
    bytes[at..].copy_from_slice(&5_u16.to_le_bytes());
    bytes.extend(b"hello");
    assert_eq!(open(&bytes), Err(BadBackup::Damaged));
    let mut behind = written(&whole());
    behind.extend(b"\n");
    assert_eq!(open(&behind), Err(BadBackup::Damaged));
}

#[test]
fn an_end_that_lies_is_refused() {
    let good = written(&whole());
    let at = good.len() - 22;
    // The disks, the two counts, the size of the list and its start.
    for (place, lie) in [
        (4, 1_u16),
        (6, 1),
        (8, 4),
        (10, 4),
        (10, 0xFFFF),
        (12, 1),
        (16, 1),
    ] {
        let mut bytes = good.clone();
        bytes[at + place..][..2].copy_from_slice(&lie.to_le_bytes());
        assert!(
            open(&bytes) == Err(BadBackup::Damaged),
            "{lie:#x} at {place}"
        );
    }
}

/// `many` of `one`, with commas between.
fn many(one: &str, many: usize) -> String {
    let mut all = format!("{one},").repeat(many);
    all.pop();
    all
}

#[test]
fn a_list_too_long_stops_as_it_is_read() {
    let item = r#"{"in":0,"at":"known:home"}"#;
    let collections = |items: usize| {
        let items = many(item, items);
        with(
            "collections.json",
            format!(r#"{{"names":["a"],"items":[{items}]}}"#),
        )
    };
    assert!(open(&collections(MOST_LISTED)).is_ok());
    assert_eq!(
        open(&collections(MOST_LISTED + 1)),
        Err(BadBackup::TooLarge)
    );
    // What follows is not even read: it is no JSON.
    let junk = format!(r#"{{"names":["a"],"items":[{item},junk"#);
    let read = open(&with("collections.json", junk));
    assert_eq!(read, Err(BadBackup::Damaged));
    let junk = format!(
        r#"{{"names":["a"],"items":[{},junk"#,
        many(item, MOST_LISTED + 1)
    );
    assert_eq!(
        open(&with("collections.json", junk)),
        Err(BadBackup::TooLarge)
    );

    let labels = |items: &str| {
        with(
            "labels.json",
            format!(
                r#"{{"names":[],"tags":["a"],"folders":[{{"at":"known:home"}}],"items":[{items}]}}"#
            ),
        )
    };
    let bare = r#"{"in":0,"name":"a"}"#;
    assert!(open(&labels(&many(bare, MOST_LABELLED))).is_ok());
    assert_eq!(
        open(&labels(&many(bare, MOST_LABELLED + 1))),
        Err(BadBackup::TooLarge)
    );
    let tagged = |tags: usize| format!(r#"{{"in":0,"name":"a","tags":[{}]}}"#, many("0", tags));
    assert!(open(&labels(&tagged(MOST_TAGS))).is_ok());
    assert_eq!(
        open(&labels(&tagged(MOST_TAGS + 1))),
        Err(BadBackup::TooLarge)
    );
    let kinds = |kinds: usize| {
        let kinds = many(r#""a""#, kinds);
        let text = format!(r#"{{"names":[],"tags":[{kinds}],"folders":[],"items":[]}}"#);
        open(&with("labels.json", text))
    };
    assert!(kinds(MOST_KINDS).is_ok());
    assert_eq!(kinds(MOST_KINDS + 1), Err(BadBackup::TooLarge));

    let folders = |folders: &str| {
        with(
            "labels.json",
            format!(r#"{{"names":[],"folders":[{folders}],"items":[]}}"#),
        )
    };
    assert_eq!(
        open(&folders(&many(r#"{"at":"known:home"}"#, MOST_LABELLED + 1))),
        Err(BadBackup::TooLarge)
    );
    let deep = |names: usize| {
        let way = many("\"\"", names);
        format!(r#"{{"disk":"a","root":"linux:/","way":[{way}]}}"#)
    };
    assert!(open(&folders(&deep(1_000))).is_ok());
    assert_eq!(open(&folders(&deep(5_000))), Err(BadBackup::TooLarge));
    assert_eq!(
        open(&folders(&many(&deep(1_000), 2_000))),
        Err(BadBackup::TooLarge)
    );
    let names = many(r#"["a","b"]"#, 200_000);
    let text = format!(r#"{{"names":[{names}],"folders":[],"items":[]}}"#);
    assert_eq!(open(&with("labels.json", text)), Err(BadBackup::TooLarge));
}

#[test]
fn a_list_that_does_not_fit_together_is_damaged() {
    for text in [
        r#"{"names":["a"],"items":[{"in":1,"at":"known:home"}]}"#,
        r#"{"names":["a"],"items":[{"in":-1,"at":"known:home"}]}"#,
        r#"{"names":["a"],"items":[{"in":0}]}"#,
        r#"{"names":["a"]}"#,
        "[]",
        "",
    ] {
        let read = open(&with("collections.json", text));
        assert_eq!(read, Err(BadBackup::Damaged), "{text}");
    }
    let folders = [
        r"{}".to_owned(),
        r#"{"at":"known:home","disk":"a","root":"linux:/"}"#.to_owned(),
        r#"{"at":"known:home","way":["a"]}"#.to_owned(),
        r#"{"disk":"a"}"#.to_owned(),
        r#"{"disk":"","root":"linux:/"}"#.to_owned(),
        r#"{"disk":"a\u0007","root":"linux:/"}"#.to_owned(),
        format!(r#"{{"disk":"{}","root":"linux:/"}}"#, "a".repeat(201)),
    ];
    for folder in folders {
        let text = format!(r#"{{"names":[],"folders":[{folder}],"items":[]}}"#);
        let read = open(&with("labels.json", text));
        assert_eq!(read, Err(BadBackup::Damaged), "{folder}");
    }
    // A tag is one of the list, and there may be none at all.
    for (tags, is_one) in [
        ("", true),
        ("0", true),
        ("1", false),
        ("-1", false),
        ("65536", false),
    ] {
        let text = format!(
            r#"{{"names":[],"tags":["a"],"folders":[{{"at":"known:home"}}],"items":[{{"in":0,"name":"a","tags":[{tags}]}}]}}"#
        );
        let read = open(&with("labels.json", text));
        let damaged = read == Err(BadBackup::Damaged);
        assert!(read.is_ok() == is_one && damaged != is_one, "{tags}");
    }
    let text = r#"{"names":[],"folders":[],"items":[]}"#;
    assert!(open(&with("labels.json", text)).is_ok_and(|back| back.labels == Labels::default()));
    // What a later version adds to these lists is left out.
    let text = r#"{"names":["a"],"new":[{}],"items":[{"in":0,"at":"new:x","dir":true,"new":1}]}"#;
    assert!(open(&with("collections.json", text)).is_ok());
}

#[test]
fn a_size_that_lies_is_cut() {
    let zeros = vec![b' '; 5 << 20];
    let settings = |size| {
        let mut entries = entries(&whole());
        entries[1] = deflated("settings.toml", &zeros, size);
        zip_of(&entries)
    };
    // It says ten bytes and would unpack to 5 MiB: no more than it said is read of it.
    assert_eq!(open(&settings(10)), Err(BadBackup::Damaged));
    assert_eq!(open(&settings(4 << 20)), Err(BadBackup::Damaged));
    assert_eq!(open(&settings(5 << 20)), Err(BadBackup::TooLarge));
    assert_eq!(open(&settings(u32::MAX - 1)), Err(BadBackup::TooLarge));
    // And one that says more than it is.
    let mut short = entries(&whole());
    short[1].size += 1;
    assert_eq!(open(&zip_of(&short)), Err(BadBackup::Damaged));
    // A file that is another than its sum says.
    let mut other = entries(&whole());
    other[1].crc ^= 1;
    assert_eq!(open(&zip_of(&other)), Err(BadBackup::Damaged));
}

#[test]
fn every_file_has_its_own_limit() {
    for (name, most) in [
        ("manifest.json", 64 << 10),
        ("settings.toml", 4 << 20),
        ("theme.toml", 64 << 10),
        ("collections.json", 32 << 20),
        ("labels.json", 32 << 20),
    ] {
        let blank = vec![b' '; most + 1];
        let mut entries = entries(&whole());
        let there = entries.iter_mut().find(|entry| entry.name == name);
        let size = u32::try_from(blank.len()).unwrap();
        *there.expect("a file") = deflated(name, &blank, size);
        let read = open(&zip_of(&entries));
        assert_eq!(read, Err(BadBackup::TooLarge), "{name}");
    }
}

#[test]
fn a_zip_that_is_no_backup_is_not_one() {
    let not_one = Err(BadBackup::NotOne);
    for bytes in [
        &b""[..],
        b"PK",
        b"hello",
        &[0; 100],
        b"PK\x03\x04",
        &end(0, 0, 0),
    ] {
        assert_eq!(open(bytes), not_one);
    }
    let document = [entry("[Content_Types].xml", "<x/>"), entry("a/b.xml", "")];
    assert_eq!(open(&zip_of(&document)), not_one);
    // Other programs keep a file of this name too.
    let other = [entry("manifest.json", r#"{"manifest_version":3}"#)];
    assert_eq!(open(&zip_of(&other)), not_one);
}

#[test]
fn a_file_that_is_no_text_is_damaged() {
    for name in ["settings.toml", "theme.toml"] {
        let read = open(&with(name, b"a = \"\xFF\""));
        assert_eq!(read, Err(BadBackup::Damaged), "{name}");
    }
}

#[test]
fn a_file_over_the_limit_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.rfbackup");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(MOST_BYTES + 1).unwrap();
    drop(file);
    assert_eq!(read_file(&path, SETTINGS), Err(BadBackup::TooLarge));
    let bytes = vec![0; usize::try_from(MOST_BYTES).unwrap() + 1];
    assert_eq!(open(&bytes), Err(BadBackup::TooLarge));
}

#[test]
fn a_file_is_read_from_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("설정.rfbackup");
    write(&whole(), &mut std::fs::File::create(&path).unwrap()).unwrap();
    assert_eq!(read_file(&path, SETTINGS), Ok(whole()));
    let missing = read_file(&dir.path().join("none"), SETTINGS);
    assert_eq!(missing, Err(BadBackup::Io(std::io::ErrorKind::NotFound)));
    // A folder opens on some systems and not on others.
    assert!(read_file(dir.path(), SETTINGS).is_err());
}

#[cfg(unix)]
#[test]
fn a_pipe_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let pipe = dir.path().join("pipe.rfbackup");
    // `mkfifo(1)` is on Linux and macOS alike.
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success(), "mkfifo failed");
    // Nobody writes to it, so that one who waited would wait for good.
    assert_eq!(read_file(&pipe, SETTINGS), Err(BadBackup::NotOne));
}

#[test]
fn what_would_not_be_read_is_not_written() {
    let refused = |backup: &Backup, kind: std::io::ErrorKind| {
        let mut to = Cursor::new(Vec::new());
        let error = write(backup, &mut to).expect_err("refused");
        assert_eq!(error.kind(), kind);
        assert!(to.into_inner().is_empty(), "half a backup was left");
    };
    let large = std::io::ErrorKind::FileTooLarge;
    let wrong = std::io::ErrorKind::InvalidInput;

    let mut backup = whole();
    backup.settings = Some(" ".repeat((4 << 20) + 1));
    refused(&backup, large);
    let mut backup = whole();
    backup.labels.folders[0].items[0].tags = vec![0; MOST_TAGS + 1];
    refused(&backup, large);
    let mut backup = whole();
    backup.labels.tags = vec!["a".to_owned(); MOST_KINDS + 1];
    refused(&backup, large);
    let mut backup = whole();
    backup.labels.folders[0].items[0].tags = vec![3];
    refused(&backup, wrong);
    let mut backup = whole();
    let one = backup.collections[0].items[0].clone();
    backup.collections[0].items = vec![one.clone(); MOST_LISTED];
    backup.collections[1].items = vec![one];
    refused(&backup, large);
    let mut backup = whole();
    if let At::Disk { id, .. } = &mut backup.labels.folders[1].at {
        "a\nb".clone_into(id);
    }
    refused(&backup, wrong);
}

#[test]
fn a_backup_as_full_as_can_be_is_written_and_read() {
    let mut backup = whole();
    let item = |number: usize| Item {
        at: place(&format!("known:documents/수업/자료 {number}.hwp")),
        dir: false,
    };
    backup.collections = vec![Collection {
        name: "모두".to_owned(),
        items: (0..MOST_LISTED).map(item).collect(),
    }];
    // As many tags as the app lets one give: as many on every item, and of as many kinds.
    let kinds = u16::try_from(MOST_KINDS).unwrap();
    backup.labels.tags = (0..kinds).map(|kind| format!("태그 {kind}")).collect();
    let tags = |item: usize| -> Vec<u16> {
        let first = u16::try_from(item * 7 % MOST_KINDS).unwrap();
        let most = u16::try_from(MOST_TAGS).unwrap();
        (0..most).map(|tag| (first + tag * 19) % kinds).collect()
    };
    backup.labels.folders = (0..MOST_LABELLED / 100)
        .map(|folder| Labelled {
            at: At::Folder(place(&format!("known:documents/수업/단원 {folder}"))),
            items: (0..100)
                .map(|number| {
                    let name = format!("{number} 모둠 활동 결과 사진과 설명.hwpx");
                    worn(&name, &tags(folder * 100 + number))
                })
                .collect(),
        })
        .collect();
    assert!(open(&written(&backup)) == Ok(backup), "it reads back");
}

#[test]
fn debug_shows_no_name() {
    let backup = whole();
    let at = &backup.labels.folders[1].at;
    let all = format!(
        "{backup:?} {:#?} {:?} {:?} {:?} {at:?}",
        backup.collections[0],
        backup.collections[0].items,
        backup.labels.folders[0],
        backup.labels.folders[0].items
    );
    for name in [
        "수업",
        "시험지",
        "급함",
        "Trip",
        "여행",
        "자료",
        "2학기",
        "테마",
        "1a2b",
        "known",
        "windows:",
    ] {
        assert!(!all.contains(name), "{name} is in {all}");
    }
    assert!(all.contains('2'), "the numbers are there: {all}");
}

/// The next of a row of numbers that is the same every time.
fn next(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    usize::try_from(*seed >> 33).unwrap()
}

/// Reads `times` backups that were cut off and changed, which must not panic.
fn read_broken(times: usize) {
    let (packed, plain) = (written(&whole()), zip_of(&entries(&whole())));
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    for time in 0..times {
        let mut bytes = if time.is_multiple_of(2) {
            &packed
        } else {
            &plain
        }
        .clone();
        for _ in 0..next(&mut seed) % 4 {
            let at = next(&mut seed) % bytes.len();
            bytes[at] = u8::try_from(next(&mut seed) % 256).unwrap();
        }
        if next(&mut seed).is_multiple_of(4) {
            bytes.truncate(next(&mut seed) % bytes.len());
        }
        if let Ok(back) = open(&bytes) {
            assert!(back.manifest.format == FORMAT && back.manifest.settings <= SETTINGS);
        }
    }
}

/// Changes, cuts out or repeats a few pieces of `data`.
fn break_up(data: &mut Vec<u8>, seed: &mut u64) {
    // What means something in JSON and TOML is there more often than by chance.
    const MEANT: &[u8] = b"{}[]\":,\\0-9e.n\n=\xFF";
    for _ in 0..=next(seed) % 3 {
        if data.is_empty() {
            return;
        }
        let at = next(seed) % data.len();
        let end = data.len().min(at + 1 + next(seed) % 12);
        match next(seed) % 5 {
            0 => data[at] = u8::try_from(next(seed) % 256).unwrap(),
            1 => data[at] = MEANT[next(seed) % MEANT.len()],
            2 => drop(data.drain(at..end)),
            // Another number: of a folder, a tag, a version.
            3 => {
                if let Some(digit) = data[at..].iter().position(u8::is_ascii_digit) {
                    data[at + digit] = b"0123456789"[next(seed) % 10];
                }
            }
            _ => {
                let again = data[at..end].to_vec();
                let to = next(seed) % data.len();
                data.splice(to..to, again);
            }
        }
    }
}

/// Reads `times` backups whose files are broken inside and have the right sums all the same, as somebody
/// makes them who wants to do harm: what is in them gets to what reads it.
fn read_broken_inside(times: usize) {
    let (good, whole) = (entries(&whole()), whole());
    let mut seed = 0xD1B5_4A32_D192_ED03;
    let (mut others, mut damaged) = (0, 0);
    for time in 0..times {
        let mut entries = good.clone();
        let at = time % entries.len();
        let mut data = entries[at].data.clone();
        break_up(&mut data, &mut seed);
        entries[at] = entry(&good[at].name, data);
        match open(&zip_of(&entries)) {
            Ok(back) => {
                assert!(back.manifest.format == FORMAT && back.manifest.settings <= SETTINGS);
                others += usize::from(back != whole);
            }
            Err(BadBackup::Damaged) => damaged += 1,
            Err(_) => {}
        }
    }
    // Many are still backups, and of something else: nothing in front of the readers had stopped them.
    assert!(
        others > times / 10 && damaged > times / 10,
        "{others} {damaged}"
    );
}

#[test]
fn a_backup_cut_off_anywhere_is_refused() {
    for bytes in [written(&whole()), zip_of(&entries(&whole()))] {
        for len in 0..bytes.len() {
            let read = open(&bytes[..len]);
            let bad = [BadBackup::Damaged, BadBackup::NotOne];
            assert!(
                read.is_err_and(|error| bad.contains(&error)),
                "cut at {len}"
            );
        }
    }
}

#[test]
fn a_backup_changed_anywhere_never_panics() {
    read_broken(3_000);
}

#[test]
fn a_backup_broken_inside_never_panics() {
    read_broken_inside(3_000);
}

#[test]
#[ignore = "the same as the one above, for longer"]
fn a_backup_changed_anywhere_never_panics_in_a_hundred_thousand() {
    read_broken(100_000);
    read_broken_inside(100_000);
}
