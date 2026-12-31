//! What a file is by its name, and what the chosen ones can all become.

use std::ffi::OsStr;

use rf_convert::{Kind, MediaFormat, PictureFormat, What};

const ALL: [Kind; 11] = [
    Kind::Picture,
    Kind::Drawing,
    Kind::Pdf,
    Kind::Hwp,
    Kind::Hwpx,
    Kind::Office,
    Kind::Workbook,
    Kind::Table,
    Kind::Sound,
    Kind::Video,
    Kind::Archive,
];

fn picture(format: PictureFormat) -> What {
    What::Pictures {
        format,
        long_side: None,
    }
}

const SMALLER: What = What::Smaller { at_most: None };

fn pick() -> What {
    What::Pick(String::new())
}

/// The plan's table, a row for each kind, with an `FFmpeg`.
fn table(kind: Kind) -> Vec<What> {
    use PictureFormat::{Jpeg, Png, WebP};
    let pages = [What::Pages(Jpeg), What::Pages(Png)];
    let of = |more: &[What]| [&[What::Pdf], &pages[..], more].concat();
    match kind {
        Kind::Picture => vec![
            picture(Jpeg),
            picture(Png),
            picture(WebP),
            What::Pdf,
            SMALLER,
        ],
        Kind::Drawing => vec![picture(Png), picture(Jpeg), picture(WebP), What::Pdf],
        Kind::Pdf => vec![
            What::Pages(Jpeg),
            What::Pages(Png),
            SMALLER,
            pick(),
            What::Merged,
            What::Locked,
            What::Unlocked,
            What::Text,
        ],
        Kind::Hwp => of(&[What::Hwpx, What::Text]),
        Kind::Hwpx => of(&[What::Hwp, What::Text]),
        Kind::Office => of(&[]),
        Kind::Workbook => of(&[What::Csv]),
        Kind::Table => vec![What::Csv, What::Xlsx],
        Kind::Sound => [
            MediaFormat::Mp3,
            MediaFormat::M4a,
            MediaFormat::Wav,
            MediaFormat::Flac,
        ]
        .map(What::Media)
        .to_vec(),
        Kind::Video => vec![
            What::Media(MediaFormat::Mp4),
            What::Media(MediaFormat::Mp3),
            What::Media(MediaFormat::Gif),
            SMALLER,
        ],
        Kind::Archive => vec![What::Zip, What::SevenZip],
    }
}

fn same(found: &[What], wanted: &[What]) -> bool {
    found.len() == wanted.len() && wanted.iter().all(|what| found.contains(what))
}

#[test]
fn a_name_tells_the_kind() {
    for (names, kind) in [
        (
            "a.jpg a.JPEG a.png a.gif a.webp a.bmp a.ico a.tif a.psd a.heic a.HEIF a.avif a.dng a.cr2",
            Kind::Picture,
        ),
        ("a.svg a.SVGZ", Kind::Drawing),
        ("a.pdf 보고서.PDF", Kind::Pdf),
        ("a.hwp", Kind::Hwp),
        ("a.hwpx", Kind::Hwpx),
        ("a.docx a.pptx", Kind::Office),
        ("a.xlsx", Kind::Workbook),
        ("a.csv a.TSV", Kind::Table),
        ("a.mp3 a.wav a.flac a.m4a a.ogg", Kind::Sound),
        ("a.mp4 a.mov a.mkv a.avi", Kind::Video),
        (
            "a.zip a.7z a.rar a.tar a.tar.gz a.tgz a.iso a.cab a.7z.001",
            Kind::Archive,
        ),
    ] {
        for name in names.split(' ') {
            assert_eq!(Kind::of_name(OsStr::new(name)), Some(kind), "{name}");
        }
    }
    // A song of notes has no sound that an FFmpeg could write, and a dot file is only its name.
    for name in "a a.txt a.md a.doc a.xls a.exe a.mid a.midi .png .pdf .csv 폴더".split(' ') {
        assert_eq!(Kind::of_name(OsStr::new(name)), None, "{name}");
    }
}

#[test]
fn a_kind_becomes_what_the_table_says() {
    for kind in ALL {
        let one: Vec<What> = table(kind)
            .into_iter()
            .filter(|what| *what != What::Merged)
            .collect();
        let found = Kind::becomes(&[kind], true);
        assert!(same(&found, &one), "{kind:?}: {found:?}");
        let found = Kind::becomes(&[kind; 3], true);
        assert!(same(&found, &table(kind)), "{kind:?}: {found:?}");
    }
    assert_eq!(Kind::becomes(&[], true), []);
}

#[test]
fn songs_and_videos_need_a_program() {
    for kind in ALL {
        let is_media = matches!(kind, Kind::Sound | Kind::Video);
        assert_eq!(Kind::becomes(&[kind], false).is_empty(), is_media);
        assert_eq!(Kind::becomes(&[kind, Kind::Sound], false), []);
    }
}

#[test]
fn several_kinds_become_what_each_of_them_can() {
    for first in ALL {
        for second in ALL {
            for third in ALL {
                let kinds = [first, second, third];
                let found = Kind::becomes(&kinds, true);
                let all: Vec<What> = table(first)
                    .into_iter()
                    .filter(|what| kinds.iter().all(|kind| table(*kind).contains(what)))
                    .collect();
                assert!(same(&found, &all), "{kinds:?}: {found:?}");
            }
        }
    }
    // Some of them by hand.
    let becomes = |kinds: &[Kind]| Kind::becomes(kinds, true);
    let hwp = becomes(&[Kind::Hwp, Kind::Hwpx]);
    assert!(hwp.contains(&What::Text) && !hwp.contains(&What::Hwp) && !hwp.contains(&What::Hwpx));
    assert_eq!(becomes(&[Kind::Picture, Kind::Hwp]), [What::Pdf]);
    assert_eq!(becomes(&[Kind::Workbook, Kind::Table]), [What::Csv]);
    assert_eq!(becomes(&[Kind::Picture, Kind::Archive]), []);
}
