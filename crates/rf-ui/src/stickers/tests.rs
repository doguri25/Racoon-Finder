use std::time::{Duration, UNIX_EPOCH};

use rf_jobs::{CreateKind, JobId, JobReport, JobSpec, MovedItem, UndoRecord};

use super::file::{News, Read, parse, to_text};
use super::*;

mod broken;
pub(crate) mod measure;

/// A path below the folder for temporary files: nothing is asked of the disk.
pub(crate) fn at(parts: &str) -> VPath {
    let path = parts
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(std::env::temp_dir(), |path, part| path.join(part));
    VPath::local(path).expect("a local path")
}

pub(crate) fn tag(text: &str) -> Tag {
    Tag::new(text).expect("a tag")
}

pub(crate) fn give(label: Label) -> Change {
    Change {
        label: LabelChange::Give(label),
        ..Change::default()
    }
}

pub(crate) fn add(tags: &[&str]) -> Change {
    Change {
        add: tags.iter().map(|text| tag(text)).collect(),
        ..Change::default()
    }
}

/// The items `names` of the folder `folder`; one whose name ends in `/` is a folder.
pub(crate) fn items(folder: &str, names: &[&str]) -> Vec<Targets> {
    let names = names
        .iter()
        .map(|name| (name.trim_end_matches('/').into(), name.ends_with('/')))
        .collect();
    vec![Targets {
        folder: at(folder),
        names,
    }]
}

/// The disks of `stickers` are seen where they were.
pub(crate) fn seen(mut stickers: Stickers) -> Stickers {
    for disk in &mut stickers.disks {
        disk.here = true;
    }
    stickers
}

pub(crate) fn whole(text: &str) -> Stickers {
    match parse(text) {
        Read::Whole(stickers) => stickers,
        other => panic!("not whole: {other:?}"),
    }
}

fn damaged(text: &str) -> (Stickers, usize) {
    match parse(text) {
        Read::Damaged { stickers, lines } => (stickers, lines),
        other => panic!("not damaged: {other:?}"),
    }
}

/// `text` as a string of JSON.
fn json(text: &str) -> String {
    serde_json::to_string(text).expect("a string")
}

/// The root of the disk of the paths of [`at`], as the file writes it.
fn root() -> String {
    let base = std::env::temp_dir();
    json(
        base.ancestors()
            .last()
            .and_then(Path::to_str)
            .expect("a root"),
    )
}

/// The way from there to the folder `parts`, as the file writes it.
fn way(parts: &str) -> String {
    let path = at(parts);
    let path = path.as_local().expect("local");
    let root = path.ancestors().last().expect("a root");
    let way = path.strip_prefix(root).expect("below it");
    json(way.to_str().expect("text"))
}

/// A file of `lines` below the first one, with the end that tells their number.
fn file(lines: &[String]) -> String {
    let mut text = "{\"format\":1}\n".to_owned();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text + &format!("{{\"end\":{}}}\n", lines.len() + 1)
}

fn disk_line() -> String {
    format!("{{\"root\":{}}}", root())
}

/// The line of a folder that has one item with the label `label`.
fn folder_line(folder: &str, name: &str, label: &str) -> String {
    format!(
        "{{\"in\":{},\"items\":[{{\"n\":{},\"l\":{}}}]}}",
        way(folder),
        json(name),
        json(label)
    )
}

pub(crate) fn label_at(stickers: &Stickers, path: &str) -> Option<Label> {
    stickers.at(&at(path)).and_then(|sticker| sticker.label)
}

/// A job has ended that moved these items, each from one place to another, and their stickers went along.
pub(crate) fn moved_by_a_job(stickers: &mut Stickers, moves: &[(&str, &str)]) {
    let spec = JobSpec::Create {
        parent: at("any"),
        name: "name".into(),
        kind: CreateKind::File,
    };
    let mut report = JobReport::new(JobId::generate(), &spec);
    // The user gave nothing since it began.
    report.started = SystemTime::now() + Duration::from_secs(3_600);
    let moves = moves.iter().map(|(from, to)| MovedItem {
        from: at(from),
        to: at(to),
    });
    report.undo = Some(UndoRecord::Moved {
        moves: moves.collect(),
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    });
    let followed = stickers.follow(&report);
    assert!(!followed.changed.is_empty(), "something went along");
}

#[test]
fn a_file_reads_back_as_it_was_written() {
    let mut stickers = Stickers::default();
    stickers.change(&items("a", &["보고서.hwp", "사진/"]), &give(Label::Red));
    stickers.change(&items("a", &["보고서.hwp"]), &add(&["여행", "일 \"급함\""]));
    stickers.change(&items("a/b", &["c.txt"]), &add(&["여행"]));
    stickers.change(&items("", &["top"]), &give(Label::Gray));
    let mut names = [const { None }; 7];
    names[0] = Some("중요".to_owned());
    stickers.name_labels(names);
    let made = UNIX_EPOCH + Duration::from_nanos(1_767_139_200_123_456_700);
    let disk = &mut stickers.disks[0];
    disk.id = Some("NTFS 1a2b3c4d".to_owned());
    disk.keeps_ids = true;
    let folder = disk
        .folders
        .or_insert_with(&way_key_of("a"), || panic!("it is there"));
    let item = folder.items.get_mut(OsStr::new("보고서.hwp"));
    Arc::make_mut(item.expect("the item")).proof = Some(Proof {
        file: Some(FileId(0x0a1b)),
        made: Some(made),
    });
    let item = folder.items.get_mut(OsStr::new("사진"));
    Arc::make_mut(item.expect("the item")).proof = Some(Proof {
        file: None,
        made: Some(UNIX_EPOCH - Duration::from_nanos(300)),
    });
    let hidden = Item {
        sticker: Sticker {
            label: Some(Label::Blue),
            tags: vec![tag("여행")],
        },
        dir: true,
        // As one that was looked at, which is all that the file says of it.
        proof: Some(Proof::default()),
        ..Item::default()
    };
    disk.trashed.push(Arc::new(Trashed {
        way: PathBuf::from("x"),
        name: "옛것".into(),
        dir: true,
        at: 1_767_139_200,
        items: vec![
            (PathBuf::new(), hidden.clone()),
            (Path::new("sub").join("one"), hidden),
        ],
        ..Trashed::default()
    }));

    let text = to_text(&stickers);
    let read = seen(whole(&text));

    assert_eq!(to_text(&read), text, "the same text again");
    assert_eq!(read.label_name(Label::Red), Some("중요"));
    assert_eq!(read.label_name(Label::Orange), None);
    assert_eq!(read.used(), stickers.used());
    for path in ["a/보고서.hwp", "a/사진", "a/b/c.txt", "top"] {
        assert_eq!(read.at(&at(path)), stickers.at(&at(path)), "{path}");
        assert!(read.at(&at(path)).is_some(), "{path}");
    }
    let folder = read.folder(&at("a")).expect("the folder");
    let report = folder.get(OsStr::new("보고서.hwp")).expect("the report");
    let proof = report.proof.expect("its proof");
    assert_eq!((proof.file, proof.made), (Some(FileId(0x0a1b)), Some(made)));
    assert!(!report.dir);
    let photos = folder.get(OsStr::new("사진")).expect("the folder in it");
    assert!(photos.dir);
    assert_eq!(
        photos.proof.expect("its proof").made,
        Some(UNIX_EPOCH - Duration::from_nanos(300))
    );
    let disk = &read.disks[0];
    assert_eq!(disk.id.as_deref(), Some("NTFS 1a2b3c4d"));
    assert!(disk.keeps_ids);
    assert_eq!(disk.trashed, stickers.disks[0].trashed);
}

/// The key of the folder `parts` below the root of its disk.
fn way_key_of(parts: &str) -> String {
    let path = at(parts);
    let path = path.as_local().expect("local");
    let root = path.ancestors().last().expect("a root");
    way_key(path.strip_prefix(root).expect("below it"))
}

#[test]
fn the_lines_have_their_shape() {
    let mut stickers = Stickers::default();
    stickers.change(&items("b", &["2", "1/"]), &give(Label::Green));
    stickers.change(&items("a", &["x"]), &add(&["t"]));
    let (a, b) = (way("a"), way("b"));
    let lines = [
        format!("{{\"root\":{},\"no\":1}}", root()),
        format!("{{\"in\":{a},\"on\":1,\"items\":[{{\"n\":\"x\",\"t\":[\"t\"],\"new\":true}}]}}"),
        format!(
            "{{\"in\":{b},\"on\":1,\"items\":[{{\"n\":\"1\",\"l\":\"green\",\"d\":true,\"new\":true}},{{\"n\":\"2\",\"l\":\"green\",\"new\":true}}]}}"
        ),
    ];
    assert_eq!(to_text(&stickers), file(&lines));
    assert_eq!(
        to_text(&Stickers::default()),
        "{\"format\":1}\n{\"end\":1}\n"
    );
    // The last line may have lost its end, and an editor may have put others in the place of them all.
    for text in [
        file(&lines).trim_end().to_owned(),
        file(&lines).replace('\n', "\r\n"),
        format!("\u{feff}{}", file(&lines)),
    ] {
        assert_eq!(to_text(&whole(&text)), file(&lines));
    }
    // Once they were looked at, or are on a disk that is known, they are new no more.
    let looked_at = file(&lines).replace(",\"new\":true", "");
    assert_eq!(to_text(&whole(&looked_at)), looked_at);
    let on_a_disk = [
        format!("{{\"disk\":\"D\",\"root\":{},\"no\":1}}", root()),
        lines[1].clone(),
    ];
    let read = to_text(&whole(&file(&on_a_disk)));
    assert!(!read.contains("new"), "{read}");
    // Nor is what nobody could tell the disk of in time.
    let on_a_lost_disk = [
        format!("{{\"root\":{},\"no\":1,\"lost\":true}}", root()),
        lines[1].clone(),
    ];
    let read = to_text(&whole(&file(&on_a_lost_disk)));
    assert!(
        read.contains("\"lost\":true") && !read.contains("new"),
        "{read}"
    );
}

#[test]
fn where_the_trash_has_it_is_written_as_it_was() {
    let in_file = |place: &str| {
        let folder = way("a");
        let items = "\"items\":[{\"n\":\"\",\"l\":\"red\"}]";
        let line =
            format!("{{\"trash\":{{\"in\":{folder},\"n\":\"1\",\"at\":5,{place},{items}}}}}");
        file(&[disk_line(), line])
    };
    let mut places = vec![
        ("\"loc\":\"x\"", true),
        // None of these is a place, but a later version may know what it says.
        ("\"loc\":\"../x\"", false),
        ("\"loc\":\"\"", false),
        ("\"loc\":7", false),
    ];
    if cfg!(unix) {
        places.push(("\"locx\":\"542fff\"", true));
    }
    for (place, is) in places {
        let read = whole(&in_file(place));
        assert_eq!(read.disks[0].trashed[0].place.is_some(), is, "{place}");
        let text = to_text(&read);
        assert!(text.contains(place), "{text}");
        assert_eq!(to_text(&whole(&text)), text);
    }
}

#[cfg(unix)]
#[test]
fn a_name_that_is_no_text_is_kept() {
    use std::os::unix::ffi::OsStrExt as _;
    let name = OsStr::from_bytes(b"\xff\x0aab");
    let folder = at("a").join(name).expect("a folder");
    let mut stickers = Stickers::default();
    let targets = [Targets {
        folder: folder.clone(),
        names: vec![(name.to_owned(), false), ("ab".into(), false)],
    }];
    assert_eq!(stickers.change(&targets, &give(Label::Red)).items, 2);
    let text = to_text(&stickers);
    assert!(text.contains("\"x\":\"ff0a6162\""), "{text}");
    let read = seen(whole(&text));
    let path = folder.join(name).expect("a path");
    assert_eq!(read.at(&path), stickers.at(&path));
    assert!(read.at(&path).is_some());
    assert_eq!(to_text(&read), text);
}

#[test]
fn what_a_later_version_added_stays() {
    let lines = [
        "{\"lists\":[1,2],\"of\":\"later\"}".to_owned(),
        format!("{{\"disk\":\"D\",\"root\":{},\"no\":1,\"size\":5}}", root()),
        format!(
            "{{\"in\":{},\"on\":1,\"items\":[{{\"n\":\"1\",\"l\":\"pink\",\"r\":3}},{{\"n\":\"2\",\"l\":\"red\",\"r\":4}},{{\"m\":7}}],\"y\":null}}",
            way("a")
        ),
        format!(
            "{{\"in\":{},\"on\":1,\"items\":[{{\"n\":\"1\",\"l\":\"red\"}},5,[1]]}}",
            way("z")
        ),
        "{\"trash\":{\"in\":\"x\",\"n\":\"y\",\"at\":5,\"items\":[{\"n\":\"\",\"l\":\"red\",\"z\":1}],\"why\":2},\"on\":1,\"v\":3}".to_owned(),
        "{\"rule\":{\"b\":1,\"a\":[true]},\"items\":5}".to_owned(),
    ];
    let text = file(&lines).replacen(
        "{\"format\":1}",
        "{\"format\":1,\"labels\":{\"red\":\"중요\",\"pink\":\"분홍\"},\"made\":\"later\"}",
        1,
    );
    let mut read = seen(whole(&text));
    assert_eq!(to_text(&read), text);
    assert_eq!(label_at(&read, "a/1"), None, "a color of a later version");
    assert_eq!(label_at(&read, "a/2"), Some(Label::Red));
    assert_eq!(label_at(&read, "z/1"), Some(Label::Red));
    assert_eq!(read.used().items(), 2);

    // What is known of an item changes, and the rest stays.
    read.change(&items("a", &["1"]), &give(Label::Blue));
    let off = Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    };
    read.change(&items("a", &["2"]), &off);
    let text = text
        .replace("\"l\":\"pink\"", "\"l\":\"blue\"")
        .replace("\"n\":\"2\",\"l\":\"red\"", "\"n\":\"2\"");
    assert_eq!(to_text(&read), text);
}

#[test]
fn a_newer_format_is_never_written_over() {
    for first in [
        "{\"format\":2}",
        "{\"format\":2,\"labels\":7}",
        "{\"format\":\"b\"}",
    ] {
        let text = format!("{first}\n{{\"what\":1}}\nno json at all\n");
        assert!(matches!(parse(&text), Read::Newer), "{first}");
    }
}

#[test]
fn a_broken_line_loses_that_line_alone() {
    let lines = |broken: &str| {
        file(&[
            disk_line(),
            folder_line("a", "1", "red"),
            broken.to_owned(),
            folder_line("c", "3", "blue"),
        ])
    };
    let good = folder_line("b", "2", "green");
    let cut = &good[..good.len() - 5];
    for broken in [
        cut,
        "what is this",
        "[1]",
        "{\"in\":7,\"items\":[]}",
        "{\"end\":",
        // Names, ways and tags that start as the keys of a disk do.
        "{\"in\":\"disk images\",\"items\":[{\"n\":\"2\",\"l\":\"red\"}]",
        "{\"in\":\"root\",\"items\":[{\"n\":\"root.txt\",\"l\":\"red\"}]",
        "{\"in\":\"b\",\"items\":[{\"n\":\"2\",\"t\":[\"disk\",\"rootx\"]}]",
        "{\"in\":\"b\",\"items\":[{\"n\":\"a\\\"disk\\\":\",\"l\":\"red\"}]",
        "{\"trash\":{\"in\":\"root\",\"n\":\"disk\",\"at\":5,\"items\":[]}",
    ] {
        let (read, lost) = damaged(&lines(broken));
        let read = seen(read);
        assert_eq!(lost, 1, "{broken}");
        assert_eq!(label_at(&read, "a/1"), Some(Label::Red), "{broken}");
        assert_eq!(label_at(&read, "b/2"), None, "{broken}");
        assert_eq!(label_at(&read, "c/3"), Some(Label::Blue), "{broken}");
        // Written again, the file is whole.
        assert_eq!(seen(whole(&to_text(&read))).used(), read.used());
    }
    // One whose bytes are no text leaves the others as well.
    let text = lines("@").into_bytes();
    let bytes: Vec<u8> = text
        .iter()
        .map(|byte| if *byte == b'@' { 0xff } else { *byte })
        .collect();
    let Read::Damaged { stickers, .. } = file::parse_bytes(&bytes) else {
        panic!("not damaged");
    };
    assert_eq!(label_at(&seen(stickers), "a/1"), Some(Label::Red));
}

#[test]
fn a_byte_that_is_no_text_costs_its_line_alone() {
    let text = file(&[
        disk_line(),
        folder_line("a", "1", "red"),
        folder_line("b", "2", "green"),
        folder_line("c", "3", "blue"),
    ]);
    let name = text.find("\"2\"").expect("the name");
    let line = text[..name].rfind('\n').expect("a line before") + 1;
    for (at, bad) in [(name + 1, 0xff), (name + 1, 0), (line, 0xff)] {
        let mut bytes = text.clone().into_bytes();
        bytes[at] = bad;
        let Read::Damaged { stickers, lines } = file::parse_bytes(&bytes) else {
            panic!("not damaged");
        };
        let read = seen(stickers);
        assert_eq!(lines, 1);
        assert_eq!(label_at(&read, "a/1"), Some(Label::Red));
        assert_eq!(label_at(&read, "b/2"), None);
        assert_eq!(label_at(&read, "c/3"), Some(Label::Blue), "{bad} at {at}");
    }
}

/// The root of another disk, as the file writes it.
fn other_root() -> String {
    let other = std::env::temp_dir().join("other");
    json(other.to_str().expect("the path is text"))
}

#[test]
fn what_follows_a_disk_that_was_overwritten_is_put_on_no_other() {
    let other = other_root();
    let text = file(&[
        disk_line(),
        folder_line("a", "1", "red"),
        folder_line("b", "2", "green"),
        format!("{{\"disk\":\"E\",\"root\":{other}}}"),
        folder_line("a", "2", "blue"),
        format!("{{\"disk\":\"F\",\"root\":{other}}}"),
        "{\"in\":\"d\",\"items\":[{\"n\":\"3\",\"l\":\"green\"}]}".to_owned(),
    ]);
    // From the middle of the line of a folder to beyond the keys of the disk below it: nothing tells of
    // that disk but the number of the lines.
    let from = text.find("\"2\"").expect("the name");
    let to = text.find("\"E\",\"root\":").expect("the disk") + "\"E\",\"root\":".len();
    for bad in [0xff, 0] {
        let mut bytes = text.clone().into_bytes();
        bytes[from..to].fill(bad);
        let Read::Damaged { stickers, lines } = file::parse_bytes(&bytes) else {
            panic!("not damaged");
        };
        let read = seen(stickers);
        assert_eq!(lines, 2);
        assert_eq!(label_at(&read, "a/1"), Some(Label::Red));
        assert_eq!(label_at(&read, "a/2"), None, "{bad}");
        assert_eq!(label_at(&read, "other/d/3"), Some(Label::Green));
    }
}

#[test]
fn what_follows_a_lost_disk_is_put_on_no_other() {
    let other = other_root();
    let good = format!("{{\"disk\":\"E\",\"root\":{other}}}");
    let cut = good[..good.len() - 3].to_owned();
    // A sector of the disk that was overwritten may have had the line of a disk, whatever it starts with.
    let zeros = format!("{{\"in\":{},\"ite\0\0\0\0\0\0{good}", way("b"));
    for broken in [
        cut,
        zeros,
        "{\"root\":\"no root\"}".to_owned(),
        // One wrong letter in a key, which leaves an object that may be a later version's.
        format!("{{\"disk\":\"E\",\"r0ot\":{other}}}"),
        // A key that lost its end, and one that an editor put a space after.
        format!("{{\"root:{other}}}"),
        "{ \"disk\" : \"E\", \"ro".to_owned(),
    ] {
        let text = file(&[
            disk_line(),
            folder_line("a", "1", "red"),
            broken.clone(),
            folder_line("a", "2", "blue"),
            format!("{{\"disk\":\"F\",\"root\":{other}}}"),
            "{\"in\":\"d\",\"items\":[{\"n\":\"3\",\"l\":\"green\"}]}".to_owned(),
        ]);
        let (read, lost) = damaged(&text);
        assert_eq!(lost, 2, "{broken}");
        let read = seen(read);
        assert_eq!(label_at(&read, "a/1"), Some(Label::Red));
        assert_eq!(label_at(&read, "a/2"), None, "{broken}");
        assert_eq!(label_at(&read, "other/d/3"), Some(Label::Green));
    }
}

/// Each folder tells which disk it is on: that of the last line of one, or none at all.
#[test]
fn a_folder_below_the_line_of_another_disk_is_put_on_no_other() {
    let (root, other) = (root(), other_root());
    let item = |label: &str| format!("\"items\":[{{\"n\":\"1\",\"l\":\"{label}\"}}]");
    let (red, green) = (item("red"), item("green"));
    let lines = [
        format!("{{\"disk\":\"D\",\"root\":{root},\"no\":1}}"),
        format!("{{\"in\":\"a\",\"on\":1,{red}}}"),
        format!("{{\"disk\":\"E\",\"root\":{other},\"no\":2}}"),
        format!("{{\"in\":\"b\",\"on\":2,{green}}}"),
        format!("{{\"trash\":{{\"in\":\"\",\"n\":\"c\",\"at\":5,{green}}},\"on\":2}}"),
    ];
    let told = |lines: &[String]| {
        let (read, lost) = damaged(&file(lines));
        let on = |id: &str| {
            let disk = read
                .disks
                .iter()
                .find(|disk| disk.id.as_deref() == Some(id));
            let has = |disk: &Disk, way: &str| disk.folders.get(way).is_some();
            disk.map(|disk| (has(disk, "a"), has(disk, "b"), disk.trashed.len()))
        };
        (on("D"), on("E"), lost)
    };
    // The line of the second disk went without a trace.
    let mut missing = lines.to_vec();
    missing.remove(2);
    assert_eq!(told(&missing), (Some((true, false, 0)), None, 2));
    // Two folders changed places.
    let mut swapped = lines.to_vec();
    swapped.swap(1, 3);
    let second = Some((false, false, 1));
    assert_eq!(told(&swapped), (Some((false, false, 0)), second, 2));
    // A lost line above it may have been that of another disk, and was not.
    let mut broken = lines.to_vec();
    broken.insert(1, "{ \"disk\" : \"E\", \"ro".to_owned());
    let second = Some((false, true, 1));
    assert_eq!(told(&broken), (Some((true, false, 0)), second, 1));
    // And a number that is none, or that of a disk whose line has none.
    let mut odd = lines.to_vec();
    odd[1] = odd[1].replace("\"on\":1", "\"on\":\"1\"");
    odd[2] = odd[2].replace(",\"no\":2", "");
    assert_eq!(
        told(&odd),
        (Some((false, false, 0)), Some((false, false, 0)), 3)
    );
}

#[test]
fn a_file_without_its_end_is_told_of() {
    let text = file(&[
        disk_line(),
        folder_line("a", "1", "red"),
        folder_line("b", "2", "green"),
    ]);
    let end = text.rfind("{\"end\"").expect("an end");
    let (read, lost) = damaged(&text[..end]);
    assert_eq!((read.used().items(), lost), (2, 0));
    // An end that tells another number: lines are missing before it.
    let (read, lost) = damaged(&text.replace("{\"end\":4}", "{\"end\":5}"));
    assert_eq!((read.used().items(), lost), (2, 0));
    let (read, _) = damaged("");
    assert_eq!(read.used().items(), 0);

    // Cut anywhere, it is never taken for a whole one, and what is left is where it was.
    for cut in 0..text.trim_end().len() {
        let Read::Damaged { stickers, .. } = file::parse_bytes(&text.as_bytes()[..cut]) else {
            panic!("cut at {cut}, it is not damaged");
        };
        let read = seen(stickers);
        assert!(matches!(label_at(&read, "a/1"), None | Some(Label::Red)));
        assert!(matches!(label_at(&read, "b/2"), None | Some(Label::Green)));
        let known = ["a/1", "b/2"].map(|path| usize::from(label_at(&read, path).is_some()));
        assert_eq!(known.iter().sum::<usize>(), read.used().items());
    }
}

#[test]
fn lines_of_one_folder_are_one_folder() {
    let text = file(&[
        disk_line(),
        folder_line("a", "1", "red"),
        folder_line("a", "2", "green"),
        disk_line(),
        folder_line("a", "1", "blue"),
    ]);
    let read = seen(whole(&text));
    assert_eq!(read.disks.len(), 1);
    assert_eq!(label_at(&read, "a/1"), Some(Label::Blue), "the last one");
    assert_eq!(label_at(&read, "a/2"), Some(Label::Green));
    assert_eq!(read.used().items(), 2);
}

#[test]
fn two_spellings_are_one_tag() {
    let (whole, split) = (
        "한글 Trip",
        "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af} trip",
    );
    assert_eq!(tag(whole), tag(split));
    assert_ne!(tag(whole), tag("한글"));

    let mut stickers = Stickers::default();
    stickers.change(&items("a", &["1"]), &add(&[whole]));
    let changed = stickers.change(&items("a", &["1"]), &add(&[split]));
    assert_eq!(changed, Changed::default(), "it has it");
    stickers.change(&items("a", &["2"]), &add(&[split, whole]));
    let second = stickers.at(&at("a/2")).expect("a sticker");
    assert_eq!(second.tags.len(), 1);
    assert_eq!(second.tags[0].text(), whole, "as it was first written");
    let used = stickers.used();
    let counted: Vec<_> = used
        .tags()
        .map(|(tag, count)| (tag.text(), count))
        .collect();
    assert_eq!(counted, [(whole, 2)]);
    assert_eq!(stickers.wearing(&Wears::Tag(tag(split))).len(), 2);

    let drop = Change {
        drop: vec![tag(split)],
        ..Change::default()
    };
    stickers.change(&items("a", &["1", "2"]), &drop);
    assert_eq!(stickers.used(), Used::default());
}

#[test]
fn a_name_is_tidied() {
    let text = |text: &str| Tag::new(text).map(|tag| tag.text().to_owned());
    for (written, kept) in [
        ("여행", "여행"),
        ("  #여행 ", "여행"),
        ("# # 여행#", "여행#"),
        ("a\tb\n", "a b"),
        ("\u{0}x", "x"),
    ] {
        assert_eq!(text(written).as_deref(), Ok(kept), "{written:?}");
    }
    for empty in ["", "  ", "#", " # \n"] {
        assert_eq!(text(empty), Err(BadTag::Empty), "{empty:?}");
    }
    assert!(text(&"가".repeat(50)).is_ok());
    assert_eq!(text(&"가".repeat(51)), Err(BadTag::TooLong));
    // Split letters are counted as the letters they make.
    assert!(text(&"\u{1112}\u{1161}\u{11ab}".repeat(50)).is_ok());
    assert_eq!(
        text(&"\u{1112}\u{1161}\u{11ab}".repeat(51)),
        Err(BadTag::TooLong)
    );
    let mut stickers = Stickers::default();
    let mut names = [const { None }; 7];
    names[1] = Some("  급한\n것 ".to_owned());
    names[2] = Some("  ".to_owned());
    stickers.name_labels(names);
    assert_eq!(stickers.label_name(Label::Orange), Some("급한 것"));
    assert_eq!(stickers.label_name(Label::Yellow), None);
}

#[test]
fn the_label_of_all_goes_when_all_have_it() {
    let toggle = |label| Change {
        label: LabelChange::Toggle(label),
        ..Change::default()
    };
    let mut stickers = Stickers::default();
    let mut both = items("a", &["1"]);
    both.extend(items("b", &["2"]));
    stickers.change(&items("a", &["1"]), &give(Label::Red));

    // One has it: now both do.
    let changed = stickers.change(&both, &toggle(Label::Red));
    assert_eq!(changed, Changed { items: 1, over: 0 });
    assert_eq!(label_at(&stickers, "b/2"), Some(Label::Red));
    // Another one takes its place.
    stickers.change(&both, &toggle(Label::Blue));
    assert_eq!(label_at(&stickers, "a/1"), Some(Label::Blue));
    // Both have it: it goes, and nothing is left of them.
    let changed = stickers.change(&both, &toggle(Label::Blue));
    assert_eq!(changed, Changed { items: 2, over: 0 });
    assert_eq!(stickers.at(&at("a/1")), None);
    assert!(stickers.folder(&at("a")).is_none());
    assert_eq!(stickers.used(), Used::default());
    // Given, and not toggled, it stays.
    stickers.change(&both, &give(Label::Blue));
    assert_eq!(
        stickers.change(&both, &give(Label::Blue)),
        Changed::default()
    );
    assert_eq!(label_at(&stickers, "a/1"), Some(Label::Blue));
}

#[test]
fn beyond_the_most_nothing_is_added() {
    let mut stickers = Stickers::default();
    // The tags of one item.
    let many: Vec<String> = (0..MOST_TAGS).map(|number| format!("t{number}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(stickers.change(&items("a", &["1"]), &add(&many)).items, 1);
    let more = Change {
        label: LabelChange::Give(Label::Red),
        add: vec![tag("one more")],
        drop: Vec::new(),
    };
    let changed = stickers.change(&items("a", &["1", "2"]), &more);
    assert_eq!(changed, Changed { items: 1, over: 1 });
    // All that was asked of an item, or nothing.
    assert_eq!(label_at(&stickers, "a/1"), None);
    assert_eq!(label_at(&stickers, "a/2"), Some(Label::Red));

    // The kinds of tags: fewer never stand in the way.
    stickers.used.tags = (0..MOST_KINDS)
        .map(|n| (tag(&format!("k{n}")), 1))
        .collect();
    let changed = stickers.change(&items("a", &["3"]), &add(&["new"]));
    assert_eq!(changed, Changed { items: 0, over: 1 });
    assert_eq!(stickers.change(&items("a", &["3"]), &add(&["k5"])).items, 1);

    // The items in all.
    stickers.used.items = MOST_ITEMS - 1;
    let changed = stickers.change(&items("b", &["1", "2"]), &give(Label::Red));
    assert_eq!(changed, Changed { items: 1, over: 1 });
    assert_eq!(
        stickers
            .change(&items("b", &["1"]), &give(Label::Blue))
            .items,
        1
    );
    let off = Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    };
    assert_eq!(stickers.change(&items("b", &["1"]), &off).items, 1);
    assert_eq!(
        stickers
            .change(&items("b", &["2"]), &give(Label::Red))
            .items,
        1
    );
}

#[test]
fn a_clone_shares_the_folders() {
    let mut stickers = Stickers::default();
    for folder in ["a", "b", "a/c"] {
        stickers.change(&items(folder, &["1"]), &give(Label::Red));
    }
    let before = stickers.clone();
    assert_eq!(before.serial(), stickers.serial());
    let same = |one: &Stickers, other: &Stickers, folder: &str| {
        let folder = at(folder);
        let (one, other) = (one.folder(&folder), other.folder(&folder));
        Arc::ptr_eq(one.expect("a folder"), other.expect("a folder"))
    };
    // What changes nothing makes no other.
    stickers.change(&items("a", &["1"]), &give(Label::Red));
    stickers.change(&[], &give(Label::Red));
    assert_eq!(before.serial(), stickers.serial());
    assert!(same(&before, &stickers, "a"));

    stickers.change(&items("a", &["2"]), &give(Label::Red));
    assert_ne!(before.serial(), stickers.serial());
    assert!(!same(&before, &stickers, "a"));
    assert!(same(&before, &stickers, "b"));
    assert!(same(&before, &stickers, "a/c"));
    assert_eq!(label_at(&before, "a/2"), None, "the clone stays");
}

#[test]
fn only_a_disk_that_was_seen_shows_what_is_on_it() {
    let text = file(&[
        disk_line(),
        folder_line("a", "1", "red"),
        folder_line("a/b", "2", "red"),
        folder_line("ab", "3", "red"),
    ]);
    let read = whole(&text);
    assert_eq!(read.at(&at("a/1")), None);
    assert!(read.folder(&at("a")).is_none());
    assert_eq!(read.below(&at("a")).count(), 0);
    // A view of them all lists it: what is there is asked when it does.
    let all = |stickers: &Stickers| {
        let kept = stickers.wearing(&Wears::Label(Label::Red));
        kept.into_iter().map(|kept| kept.path).collect::<Vec<_>>()
    };
    let paths = ["a/1", "a/b/2", "ab/3"].map(at);
    assert_eq!(all(&read), paths);

    let here = seen(read.clone());
    assert_eq!(all(&here), paths);
    let below = |folder: &str| {
        let found = here.below(&at(folder));
        let mut found: Vec<_> = found.map(|(path, _)| path).collect();
        found.sort_by_key(VPath::to_uri);
        found
    };
    assert_eq!(below("a"), paths[..2]);
    assert_eq!(below("a/b"), paths[1..2]);
    assert_eq!(below(""), paths);
    assert_eq!(below("a/b/2"), paths[..0]);

    // Something new at the place of one that was not seen is not mixed with what is known of that: it
    // may be another disk.
    let mut read = read;
    read.change(&items("a", &["new"]), &give(Label::Blue));
    assert_eq!(label_at(&read, "a/new"), Some(Label::Blue));
    assert_eq!(label_at(&read, "a/1"), None);
    assert!(all(&read).is_empty(), "another disk has those places");
    assert_eq!(read.used().items(), 4, "and they are kept");
}

#[test]
fn what_another_disk_covers_does_not_show() {
    let stick = at("stick");
    let root = stick.as_local().expect("local").to_str().expect("text");
    let text = file(&[
        disk_line(),
        folder_line("stick/a", "1", "red"),
        folder_line("b", "2", "red"),
        format!("{{\"disk\":\"S\",\"root\":{}}}", json(root)),
        "{\"in\":\"a\",\"items\":[{\"n\":\"1\",\"l\":\"blue\"}]}".to_owned(),
    ]);
    let mut read = whole(&text);
    read.disks[0].here = true;
    assert_eq!(label_at(&read, "stick/a/1"), Some(Label::Red));
    read.disks[1].here = true;
    assert_eq!(label_at(&read, "stick/a/1"), Some(Label::Blue));
    let below: Vec<_> = read
        .below(&at(""))
        .map(|(path, item)| (path, item.sticker.label))
        .collect();
    assert_eq!(below.len(), 2, "{below:?}");
    assert!(below.contains(&(at("stick/a/1"), Some(Label::Blue))));
    assert!(below.contains(&(at("b/2"), Some(Label::Red))));
    let red: Vec<_> = read.wearing(&Wears::Label(Label::Red));
    assert_eq!(red.len(), 1);
    assert_eq!(red[0].path, at("b/2"));
    // A change goes to the nearest.
    read.change(&items("stick/a", &["1"]), &give(Label::Green));
    assert_eq!(read.disks[1].folders.iter().count(), 1);
    assert_eq!(label_at(&read, "stick/a/1"), Some(Label::Green));
    read.disks[1].here = false;
    assert_eq!(label_at(&read, "stick/a/1"), Some(Label::Red));
}

#[test]
fn names_that_differ_are_two_items() {
    let mut stickers = Stickers::default();
    stickers.change(&items("a", &["One", "one"]), &give(Label::Red));
    assert_eq!(stickers.used().items(), 2, "a folder may tell them apart");
    // The same one twice, and what is no name of an item.
    let changed = stickers.change(&items("a", &["2", "2", "", "..", "x/y"]), &give(Label::Red));
    assert_eq!(changed, Changed { items: 1, over: 0 });
    // What is not on a disk has none.
    let inside = Targets {
        folder: VPath::archive(&at("a.zip")),
        names: vec![("1".into(), false)],
    };
    assert_eq!(
        stickers.change(&[inside], &give(Label::Red)),
        Changed::default()
    );
}

/// A store that has one item with the label `label`.
fn labeled(label: Label) -> Stickers {
    let mut stickers = Stickers::default();
    stickers.change(&items("a", &["1"]), &give(label));
    stickers
}

fn red() -> Stickers {
    labeled(Label::Red)
}

/// The files of `dir`, by their names.
fn files(dir: &Path) -> Vec<String> {
    let listed = std::fs::read_dir(dir).expect("a folder");
    let mut names: Vec<String> = listed
        .map(|entry| {
            let name = entry.expect("an entry").file_name();
            name.into_string().expect("text")
        })
        .collect();
    names.sort();
    names
}

/// The label of the item of [`labeled`].
fn label_of(stickers: Stickers) -> Option<Label> {
    label_at(&seen(stickers), "a/1")
}

#[test]
fn without_a_file_there_is_nothing_and_it_can_be_saved() {
    let dir = tempfile::tempdir().expect("a temp dir");
    for dir in [dir.path().to_owned(), dir.path().join("not there")] {
        let loaded = file::load(&dir);
        assert_eq!(loaded.stickers.used(), Used::default());
        assert!(loaded.writable && loaded.news.is_none() && !loaded.to_repair());
    }
    let text = to_text(&red());
    file::FILE.write(dir.path(), &text).expect("written");
    let loaded = file::load(dir.path());
    assert!(loaded.writable && loaded.news.is_none());
    assert_eq!(label_of(loaded.stickers), Some(Label::Red));
}

#[test]
fn a_damaged_file_leaves_a_copy() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let text = to_text(&red()).replace("{\"end\"", "what is this\n{\"end\"");
    std::fs::write(file::FILE.path(dir.path()), &text).expect("written");

    let loaded = file::load(dir.path());

    assert!(loaded.to_repair());
    assert_eq!(label_of(loaded.stickers), Some(Label::Red));
    let Some(News::Damaged(copy)) = loaded.news else {
        panic!("not told: {:?}", loaded.news);
    };
    assert_eq!(std::fs::read_to_string(copy).expect("the copy"), text);
    // It stays too, until it is written again.
    assert_eq!(file::FILE.read(dir.path()).expect("the file"), text);

    // One that cannot be copied is not written over.
    let files = || std::fs::read_dir(dir.path()).expect("the folder").count();
    let before = files();
    let full = |to: &Path, bytes: &[u8]| {
        std::fs::write(to, &bytes[..bytes.len() / 2])?;
        Err(std::io::Error::other("no room"))
    };
    let loaded = file::load_with(dir.path(), &full);
    assert_eq!(files(), before, "half a copy does not stay");
    assert_eq!(loaded.news, Some(News::Unreadable));
    assert!(!loaded.writable && !loaded.to_repair());
    assert_eq!(label_of(loaded.stickers), Some(Label::Red));
}

#[test]
fn what_cannot_be_read_at_all_is_what_it_was_the_day_before() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let main = file::FILE.path(dir.path());
    file::OLD
        .write(dir.path(), &to_text(&red()))
        .expect("written");

    let loaded = file::load(dir.path());
    assert_eq!(loaded.news, Some(News::Older(None)));
    assert!(loaded.to_repair());
    assert_eq!(label_of(loaded.stickers), Some(Label::Red));

    // What a power loss can leave.
    for bytes in [vec![0; 300], Vec::new(), b"{\"format\":1}\n{\"ro".to_vec()] {
        std::fs::write(&main, &bytes).expect("written");
        let loaded = file::load(dir.path());
        assert!(loaded.to_repair());
        assert_eq!(label_of(loaded.stickers), Some(Label::Red));
        let Some(News::Older(Some(copy))) = loaded.news else {
            panic!("not told: {:?}", loaded.news);
        };
        assert_eq!(std::fs::read(copy).expect("the copy"), bytes);
    }
    // With nothing there either, it starts anew.
    std::fs::remove_file(file::OLD.path(dir.path())).expect("deleted");
    let loaded = file::load(dir.path());
    assert!(matches!(loaded.news, Some(News::Damaged(_))));
    assert_eq!(loaded.stickers.used(), Used::default());
}

#[test]
fn a_file_that_is_not_for_this_version_is_left_as_it_is() {
    let newer = "{\"format\":2}\n{\"what\":1}\n";
    for name in [file::FILE, file::OLD] {
        let dir = tempfile::tempdir().expect("a temp dir");
        name.write(dir.path(), newer).expect("written");
        let loaded = file::load(dir.path());
        assert_eq!(loaded.news, Some(News::Newer), "{}", name.name);
        assert!(!loaded.writable && !loaded.to_repair());
        assert_eq!(files(dir.path()), [name.name]);
    }
    // One that cannot be read.
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::create_dir(file::FILE.path(dir.path())).expect("a folder in its place");
    let loaded = file::load(dir.path());
    assert_eq!(loaded.news, Some(News::Unreadable));
    assert!(!loaded.writable);
    assert_eq!(files(dir.path()), [file::FILE.name]);
}

#[test]
fn the_first_save_of_a_day_keeps_the_file_before_it() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let dir = dir.path();
    let (before, later) = (to_text(&red()), to_text(&labeled(Label::Blue)));
    let old = || file::OLD.read(dir).ok();

    file::keep_old(dir, jiff::civil::date(2026, 12, 31));
    assert_eq!(files(dir), [""; 0], "there is none yet");

    file::FILE.write(dir, &before).expect("written");
    let written = std::fs::metadata(file::FILE.path(dir)).and_then(|file| file.modified());
    let written = jiff::Timestamp::try_from(written.expect("a time")).expect("a time");
    let day = written.to_zoned(jiff::tz::TimeZone::system()).date();
    file::keep_old(dir, day);
    assert_eq!(old(), None, "not the first of its day");
    let next = day.saturating_add(jiff::Span::new().days(9));
    file::keep_old(dir, next);
    assert_eq!(old(), Some(before.clone()));

    // A damaged one, or one with nothing in it, does not take the place of a good one.
    for other in ["{\"format\":1}\nwhat", &to_text(&Stickers::default())] {
        std::fs::write(file::FILE.path(dir), other).expect("written");
        file::keep_old(dir, next);
        assert_eq!(old(), Some(before.clone()));
    }
    file::FILE.write(dir, &later).expect("written");
    file::keep_old(dir, next);
    assert_eq!(old(), Some(later));

    // Nor does any take that of a later version.
    file::OLD.write(dir, "{\"format\":2}\n").expect("written");
    file::keep_old(dir, next);
    assert_eq!(old().as_deref(), Some("{\"format\":2}\n"));
}
