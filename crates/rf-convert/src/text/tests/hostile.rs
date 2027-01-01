//! Files that somebody made to do harm, or that are damaged or of another kind than their name says.

use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::DeflateEncoder;

use super::*;
use crate::pdf::tests::make::Make as Pdf;
use crate::whole::trial::repeated;

const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

/// A file of each kind that says something.
fn each() -> [(&'static str, Vec<u8>); 6] {
    let mut pdf = Pdf::new();
    let (font, write) = pdf.font("hello", false);
    let fonts = format!("/Font << /F {font} 0 R >>");
    let content = format!("BT /F 10 Tf 50 700 Td {} Tj ET", write("hello"));
    pdf.page(&content, &fonts, "");
    [
        ("pdf", pdf.done().to_vec()),
        ("hwp", files::hwp(&["hello"], None)),
        ("hwpx", files::hwpx(&["hello"])),
        ("docx", files::docx("hello")),
        ("xlsx", files::xlsx("5")),
        ("pptx", files::pptx("hello")),
    ]
}

#[test]
fn a_document_of_another_kind_is_told() {
    for (what, bytes) in [
        ("nothing that is known", b"rubbish".to_vec()),
        ("a picture", b"\x89PNG\r\n\x1a\n".to_vec()),
        ("a zip of something else", files::packed(&[("a.txt", "a")])),
        ("an old office file", [OLE, &[0; 2048]].concat()),
        (
            "a workbook whose cells are not XML",
            files::packed(&[
                ("[Content_Types].xml", "<Types/>"),
                ("xl/workbook.bin", "a"),
            ]),
        ),
    ] {
        assert_eq!(refused(&bytes), NoText::Kind, "{what}");
    }
    assert_eq!(refused(b""), NoText::Damaged);
    // The kind that its name tells is no matter: what its bytes say counts.
    let mut reader = TextReader::new();
    let (word, cancel) = (files::docx("hello"), CancelToken::new());
    let text = reader.read(word, TextKind::Pdf, true, 100, &cancel);
    assert_eq!(seen(&text.expect("text")), "hello");
}

#[test]
fn a_locked_document_is_told() {
    let mut office = [OLE, &[0; 2048]].concat();
    office.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(refused(&office), NoText::Password);
    let hwp = files::hwp(&["비밀"], Some("열려라"));
    assert_eq!(asked(&hwp, false), Err(NoText::Password));
    assert_eq!(asked(&hwp, true), Err(NoText::Password));
}

#[test]
fn what_is_cut_or_changed_does_not_break_the_reader() {
    for (kind, bytes) in each() {
        assert!(!read(&bytes).pieces.is_empty(), "{kind}");
        for part in 1..8 {
            let cut = &bytes[..bytes.len() * part / 8];
            // That of one piece is that of a file whose end is gone.
            let why = asked(cut, true).err();
            assert!(
                matches!(why, None | Some(NoText::Damaged | NoText::Kind)),
                "{kind}, {part}: {why:?}"
            );
            assert_ne!((kind, why), ("docx", None), "{part}");
        }
        // Bytes of all places, changed one after another: whatever comes of it, it comes back.
        let step = bytes.len() / 61 + 1;
        for (round, at) in (0..bytes.len()).step_by(step).enumerate() {
            let mut bytes = bytes.clone();
            bytes[at] ^= [0xff, 0x01, 0x80][round % 3];
            let why = asked(&bytes, round % 2 == 0).err();
            assert_ne!(why, Some(NoText::Failed), "{kind}, {at}");
        }
    }
}

/// The zip `bytes` with its part `name` unpacking to gigabytes, and saying that it is `said` bytes long.
fn bomb(bytes: &[u8], name: &str, said: u32) -> Vec<u8> {
    let packed = {
        let mut pack = DeflateEncoder::new(Vec::new(), Compression::best());
        pack.write_all(b"<a><b><t>").expect("memory");
        pack.flush().expect("memory");
        repeated(pack, b'a', DeflateEncoder::get_ref)
    };
    let mut from = ZipArchive::new(Cursor::new(bytes)).expect("a zip");
    let mut to = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..from.len() {
        let part = from.by_index_raw(index).expect("a part");
        if part.name().expect("its name") != name {
            to.raw_copy_file(part).expect("copied");
        }
    }
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    to.start_file(name, stored).expect("begun");
    to.write_all(&packed).expect("written");
    let mut file = to.finish().expect("packed").into_inner();
    // The last part is packed, as is said here of it: before it, and in the list at the end.
    let last = |file: &[u8], sign: &[u8]| file.windows(4).rposition(|part| part == sign);
    let own = last(&file[..file.len() - packed.len()], b"PK\x03\x04").expect("its head");
    let listed = last(&file, b"PK\x01\x02").expect("its entry");
    for (how, length) in [(own + 8, own + 22), (listed + 10, listed + 24)] {
        file[how] = 8;
        file[length..length + 4].copy_from_slice(&said.to_le_bytes());
    }
    file
}

#[test]
fn a_bomb_is_too_large() {
    let begun = Instant::now();
    for (bytes, name) in [
        (files::docx("a"), "word/document.xml"),
        (files::xlsx("1"), "xl/worksheets/sheet1.xml"),
        (files::pptx("a"), "ppt/slides/slide0.xml"),
    ] {
        let file = bomb(&bytes, name, 3 << 30);
        assert!(file.len() < 10 << 20);
        assert_eq!(refused(&file), NoText::TooLarge, "{name}");
        // One that lies is read as far as it says.
        let file = bomb(&bytes, name, 1000);
        let read = asked(&file, true);
        assert!(
            matches!(&read, Err(NoText::Damaged))
                || read.is_ok_and(|text| text.is_cut || !text.pages_without_text.is_empty()),
            "{name}"
        );
    }
    let hwpx = files::hwpx(&["a"]);
    for (said, why) in [(3 << 30, NoText::TooLarge), (1000, NoText::Damaged)] {
        let file = bomb(&hwpx, "Contents/section0.xml", said);
        assert_eq!(refused(&file), why, "{said}");
    }
    assert!(begun.elapsed() < Duration::from_mins(2));
}

#[test]
fn many_bombs_in_a_file_are_not_all_read() {
    // Each of them is smaller than what one may be. The text itself is there, and that there is more.
    let part = format!("<a>{}</a>", " ".repeat(300 << 20));
    let mut make = Make::new("word/document.xml");
    make.part(
        "word/document.xml",
        "<w:document><w:p><w:r><w:t>글</w:t></w:r></w:p></w:document>",
    );
    let mut names = Vec::new();
    for at in 0..5 {
        names.push(format!("word/header{at}.xml"));
        make.link("word/document.xml", "header", &names[at]);
    }
    let small = make.done();
    let mut zip = ZipWriter::new_append(Cursor::new(small)).expect("a zip");
    zip.start_file(&*names[0], SimpleFileOptions::default())
        .expect("begun");
    zip.write_all(part.as_bytes()).expect("written");
    drop(part);
    for name in &names[1..] {
        zip.shallow_copy_file(&names[0], name).expect("copied");
    }
    let file = zip.finish().expect("packed").into_inner();
    let text = read(&file);
    assert_eq!(all(&text), [(Place::Body, false, "글")]);
    assert_eq!(text.not_read, [Part::HeadsAndNotes]);
}

#[test]
fn what_is_in_itself_a_hundred_thousand_times_comes_back() {
    let begun = Instant::now();
    let deep = |open: &str, close: &str, inside: &str| {
        format!("{}{inside}{}", open.repeat(100_000), close.repeat(100_000))
    };
    let mut word = Make::new("word/document.xml");
    let inside = deep(
        "<w:tbl><w:tr><w:tc><w:p>",
        "</w:p></w:tc></w:tr></w:tbl>",
        "<w:r><w:t>안</w:t></w:r>",
    );
    word.part(
        "word/document.xml",
        &format!("<w:document>{inside}</w:document>"),
    );
    let mut deck = Make::new("ppt/presentation.xml");
    deck.part(
        "ppt/presentation.xml",
        &format!(
            "<p:presentation><p:sldIdLst><p:sldId r:id=\"{}\"/></p:sldIdLst></p:presentation>",
            id("ppt/slides/a.xml")
        ),
    )
    .link("ppt/presentation.xml", "slide", "ppt/slides/a.xml")
    .part(
        "ppt/slides/a.xml",
        &deep(
            "<p:grpSp>",
            "</p:grpSp>",
            "<a:p><a:r><a:t>안</a:t></a:r></a:p>",
        ),
    );
    for bytes in [word.done(), deck.done()] {
        // Either is right: what matters is that it ends, and how.
        match asked(&bytes, true) {
            Ok(text) => assert!(seen(&text).contains('안') || text.is_cut),
            Err(why) => assert!(matches!(why, NoText::Damaged | NoText::TooLarge), "{why:?}"),
        }
    }
    assert!(begun.elapsed() < Duration::from_mins(1));
}

#[test]
fn a_style_that_stands_on_itself_comes_back() {
    let mut make = Make::new("word/document.xml");
    let main = "word/document.xml";
    make.part(
        main,
        "<w:document><w:p><w:pPr><w:pStyle w:val=\"A\"/></w:pPr><w:r><w:t>글</w:t></w:r></w:p></w:document>",
    )
    .link(main, "styles", "word/styles.xml")
    .part(
        "word/styles.xml",
        "<w:styles><w:style w:type=\"paragraph\" w:styleId=\"A\"><w:basedOn w:val=\"B\"/></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"B\"><w:basedOn w:val=\"A\"/></w:style></w:styles>",
    );
    assert_eq!(seen(&read(&make.done())), "글");
}

#[test]
fn a_million_cells_are_read_up_to_what_is_wanted() {
    let row = "<row>".to_owned() + &"<c><v>12345</v></c>".repeat(1000) + "</row>";
    let bytes = files::xlsx_with("", "");
    let bytes = changed(&bytes, |name, text| {
        if name.ends_with("sheet1.xml") {
            let rows = row.repeat(1000);
            text.replace("<sheetData>", &format!("<sheetData>{rows}"))
        } else {
            text
        }
    });
    let begun = Instant::now();
    let text = of_document(bytes, true, 1000, &CancelToken::new()).expect("text");
    assert!(text.is_cut);
    assert_eq!(seen(&text).chars().count(), 1000);
    assert!(begun.elapsed() < Duration::from_secs(60));

    // A cell that is far to the right in each row, or a long text in each.
    let wide = "<row><c r=\"XFD1\"><v>1</v></c></row>".replace(" r=\"XFD1\"", "");
    let bytes = files::xlsx_with(&format!("</row>{}<row>", wide.repeat(100_000)), "");
    assert!(
        !of_document(bytes, true, 1_000_000, &CancelToken::new())
            .expect("text")
            .is_cut
    );
}

#[test]
fn who_stops_gets_nothing() {
    let cancel = CancelToken::new();
    cancel.cancel();
    for (kind, bytes) in each() {
        let text = of_document(bytes, true, 1000, &cancel);
        assert_eq!(text, Err(NoText::Stopped), "{kind}");
    }
    let plain = TextReader::new().read(b"a".to_vec(), TextKind::Plain, true, 9, &cancel);
    assert_eq!(plain, Err(NoText::Stopped));
}

#[test]
fn a_file_that_is_too_long_is_not_read() {
    let mut reader = TextReader::new();
    for kind in [TextKind::Plain, TextKind::Pdf] {
        let text = reader.read(vec![b'a'; LARGEST + 1], kind, true, 9, &CancelToken::new());
        assert_eq!(text, Err(NoText::TooLarge));
    }
}
