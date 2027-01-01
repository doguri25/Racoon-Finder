//! 한글 documents, of both kinds.

use std::io::Write as _;
use std::ops::Range;

use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use rhwp::DocumentCore;
use rhwp::document_core::TableCreationOptions;
use rhwp::model::control::{Control, HiddenComment};
use rhwp::model::document::RawRecord;
use rhwp::model::paragraph::{Paragraph, RangeTag};
use rhwp::parser::parse_document;
use rhwp::parser::tags::HWPTAG_TRACK_CHANGE;
use rhwp::serializer::mini_cfb::build_cfb;

use super::*;

/// A document with the paragraphs `lines`, and what `more` does to it: as HWP and as HWPX.
fn both(lines: &[&str], more: impl FnOnce(&mut DocumentCore)) -> [(&'static str, Vec<u8>); 2] {
    let mut document = DocumentCore::new_empty();
    document.create_blank_document_native().expect("made");
    for (at, line) in lines.iter().enumerate() {
        document
            .insert_text_native(0, at, 0, line)
            .expect("written");
        if at + 1 < lines.len() {
            let end = line.chars().count();
            document
                .split_paragraph_native(0, at, end, None)
                .expect("parted");
        }
    }
    more(&mut document);
    // Before the other, which may change what it writes.
    let hwpx = document.export_hwpx_native().expect("saved");
    let hwp = document.export_hwp_with_adapter().expect("saved");
    [("hwp", hwp), ("hwpx", hwpx)]
}

/// The place of the last control of the paragraph `at`.
fn last(document: &DocumentCore, at: usize) -> usize {
    document.document().sections[0].paragraphs[at]
        .controls
        .len()
        - 1
}

/// A table of two rows and two columns at the end of the paragraph 0.
fn table(document: &mut DocumentCore) {
    table_of(
        document,
        2,
        &["이름", "번호", "김하늘", "7"].map(str::to_owned),
    );
}

/// A table with `cells` there, which goes on on the next page where one ends, and begins there with its first
/// row once more.
fn table_of(document: &mut DocumentCore, columns: u16, cells: &[String]) {
    let end = document.document().sections[0].paragraphs[0]
        .text
        .chars()
        .count();
    let rows = u16::try_from(cells.len()).expect("few") / columns;
    let options = TableCreationOptions {
        repeat_header: Some(true),
        ..TableCreationOptions::default()
    };
    document
        .create_table_with_options_native(0, 0, end, rows, columns, &options)
        .expect("made");
    let at = document.document().sections[0]
        .paragraphs
        .iter()
        .position(|it| {
            it.controls
                .iter()
                .any(|control| matches!(control, Control::Table(_)))
        });
    let at = at.expect("a table");
    let control = document.document().sections[0].paragraphs[at]
        .controls
        .iter()
        .position(|control| matches!(control, Control::Table(_)))
        .expect("a table");
    for (cell, text) in cells.iter().enumerate() {
        document
            .insert_text_in_cell_native(0, at, control, cell, 0, 0, text)
            .expect("written");
    }
}

/// The pieces of `text` but for what the file says of itself: the file that new ones are made of says who
/// made it.
fn written(text: &DocumentText) -> Vec<(Place, bool, &str)> {
    let mut pieces = all(text);
    pieces.retain(|(place, _, _)| *place != Place::Properties);
    pieces
}

/// The lines of `text` with something on them: a table may have some room around it.
fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .collect()
}

fn without_blanks(text: &str) -> String {
    text.chars()
        .filter(|letter| !letter.is_whitespace())
        .collect()
}

#[test]
fn the_words_of_a_hangul_document_are_in_their_places() {
    for (kind, bytes) in [
        ("hwp", files::hwp(&["첫 쪽", "둘째 쪽"], None)),
        ("hwpx", files::hwpx(&["첫 쪽", "둘째 쪽"])),
    ] {
        let text = asked(&bytes, true).expect("text");
        assert_eq!(
            written(&text),
            [
                (Place::Page(1), false, "첫 쪽"),
                (Place::Page(2), false, "둘째 쪽"),
            ],
            "{kind}"
        );
        assert_eq!((text.pages, text.is_cut), (2, false), "{kind}");
        assert!(text.pages_without_text.is_empty(), "{kind}");
        assert_eq!(text.not_read, [], "{kind}");

        let text = asked(&bytes, false).expect("text");
        assert_eq!(
            written(&text),
            [(Place::Body, false, "첫 쪽\n둘째 쪽")],
            "{kind}"
        );
        assert_eq!((text.pages, text.is_cut), (0, false), "{kind}");
    }
}

#[test]
fn laid_out_or_not_the_words_are_the_same() {
    for (kind, bytes) in both(&["앞 문단 입니다", "뒤 문단 3개"], table) {
        let laid_out = asked(&bytes, true).expect("text");
        let not = asked(&bytes, false).expect("text");
        assert_eq!(at(&not, &Place::Body), seen(&not), "{kind}");
        let want = ["앞 문단 입니다", "이름\t번호", "김하늘\t7", "뒤 문단 3개"];
        assert_eq!(lines(&seen(&laid_out)), want, "{kind}");
        assert_eq!(lines(&seen(&not)), want, "{kind}");
        assert!(!laid_out.leaves_out() && !not.leaves_out(), "{kind}");
    }
}

#[test]
fn a_table_on_several_pages_has_each_row_once() {
    // Each cell is as long as some lines, so that pages end in the midst of some.
    let cell = |at: usize| format!("{at}번 칸의 말은 여러 줄에 걸친다 ").repeat(5 + at % 4);
    let cells: Vec<String> = (0..90).map(cell).collect();
    for (kind, bytes) in both(&["명단", "끝"], |document| table_of(document, 3, &cells)) {
        let laid_out = asked(&bytes, true).expect("text");
        let not = asked(&bytes, false).expect("text");
        assert!(laid_out.pages > 2, "{kind}: it is longer than a page");
        assert_eq!(lines(&seen(&laid_out)), lines(&seen(&not)), "{kind}");
        assert_eq!(lines(&seen(&not)).len(), 32, "{kind}");
        assert!(!laid_out.leaves_out(), "{kind}");
        assert!(laid_out.pages_without_text.is_empty(), "{kind}");
    }
}

#[test]
fn a_page_of_a_hangul_document_without_words_is_told() {
    for bytes in [
        files::hwp(&["a", "", "b"], None),
        files::hwpx(&["a", "", "b"]),
    ] {
        let text = read(&bytes);
        assert_eq!((text.pages, &*text.pages_without_text), (3, &[2][..]));
    }
}

#[test]
fn the_words_of_margins_and_comments_of_a_hangul_document_are_found() {
    let made = both(
        &["본문이 여기에 있다", "둘째 문단"],
        |document| {
            for (is_header, text) in [(true, "머리글"), (false, "바닥글")] {
                document
                    .create_header_footer_native(0, is_header, 0)
                    .expect("made");
                document
                    .insert_text_in_header_footer_native(0, is_header, 0, 0, 0, text)
                    .expect("written");
            }
            document.insert_footnote_native(0, 1, 2).expect("made");
            let note = last(document, 1);
            document
                .insert_text_in_footnote_native(0, 1, note, 0, 0, "각주")
                .expect("written");
            document
                .insert_memo_json_native(0, 0, 0, 3, r#"{"author":"a","text":"메모한 말"}"#)
                .expect("made");
        },
    );
    for (kind, bytes) in made {
        for pages in [true, false] {
            let text = asked(&bytes, pages).expect("text");
            let heads = at(&text, &Place::HeadFoot);
            for word in ["머리글", "바닥글", "각주"] {
                assert!(heads.contains(word), "{kind}, {pages}: {word} in {heads}");
            }
            assert_eq!(at(&text, &Place::Comment), "메모한 말", "{kind}, {pages}");
            let seen = seen(&text);
            assert!(!seen.contains("메모한"), "{kind}, {pages}: {seen}");
            let pages: String = text
                .seen()
                .filter(|piece| matches!(piece.place, Place::Page(_) | Place::Body))
                .map(|piece| without_blanks(&piece.text))
                .collect();
            assert!(pages.contains("본문이여기에있다"), "{kind}: {pages}");
            assert!(text.leaves_out());
        }
    }
}

#[test]
fn a_hidden_comment_of_a_hangul_document_is_found() {
    let made = both(&["본문"], |document| {
        let paragraph = Paragraph {
            text: "숨은 설명".to_owned(),
            char_count: 6,
            char_offsets: (0..5).collect(),
            has_para_text: true,
            ..Paragraph::default()
        };
        let comment = HiddenComment {
            paragraphs: vec![paragraph],
        };
        let section = &mut document.document_mut().sections[0];
        section.raw_stream = None;
        let paragraph = &mut section.paragraphs[0];
        paragraph.align_ctrl_data_records();
        paragraph
            .controls
            .push(Control::HiddenComment(Box::new(comment)));
        paragraph.ctrl_data_records.push(None);
        paragraph.char_count += 8;
    });
    for (kind, bytes) in made {
        for pages in [true, false] {
            let text = asked(&bytes, pages).expect("text");
            assert_eq!(
                at(&text, &Place::HiddenText),
                "숨은 설명",
                "{kind}, {pages}"
            );
            assert_eq!(seen(&text), "본문", "{kind}, {pages}");
        }
    }
}

/// That `bytes` has "지운" taken out of "남은 지운 글", whatever the document itself shows.
fn has_it_taken_out(kind: &str, bytes: &[u8]) {
    for pages in [true, false] {
        let text = asked(bytes, pages).expect("text");
        assert_eq!(at(&text, &Place::Deleted), "지운", "{kind}, {pages}");
        let seen = seen(&text);
        assert!(!seen.contains("지운"), "{kind}, {pages}: {seen}");
        assert!(
            seen.contains("남은") && seen.contains('글'),
            "{kind}, {pages}: {seen}"
        );
    }
}

#[test]
fn words_taken_out_of_a_hangul_document_are_not_seen() {
    let [(_, hwp), _] = both(&["남은 지운 글"], |document| {
        let section = &mut document.document_mut().sections[0];
        section.raw_stream = None;
        let paragraph = &mut section.paragraphs[0];
        let (start, end) = (paragraph.char_offsets[3], paragraph.char_offsets[5]);
        let tag = 0x11 << 24;
        paragraph.range_tags.push(RangeTag { start, end, tag });
    });
    has_it_taken_out("hwp", &hwp);

    let [_, (_, hwpx)] = both(&["남은 지운 글"], |_| {});
    for hide in ["0", "1"] {
        let bytes = changed(&hwpx, |name, text| match name {
            "Contents/section0.xml" => text.replace(
                "지운",
                "<hp:deleteBegin Id=\"1\" TcId=\"1\"/>지운<hp:deleteEnd Id=\"1\" TcId=\"1\"/>",
            ),
            "Contents/header.xml" => text.replacen(
                "</hh:refList>",
                &format!(
                    "<hh:trackChanges itemCnt=\"1\"><hh:trackChange type=\"Delete\" authorID=\"1\" \
                     hide=\"{hide}\" id=\"1\"/></hh:trackChanges></hh:refList>"
                ),
                1,
            ),
            _ => text,
        });
        has_it_taken_out(hide, &bytes);
    }
}

/// What a change of an HWP file is: some words were added, or they were taken out.
const ADDED: u32 = 0x10;
const TAKEN_OUT: u32 = 0x11;

/// Has `document` say of each of its changes what it is, and whether it is hidden.
fn track(document: &mut DocumentCore, changes: &[(u32, bool)]) {
    let info = &mut document.document_mut().doc_info;
    for (kind, is_hidden) in changes {
        let mut data = kind.to_le_bytes().to_vec();
        data.resize(22, 0);
        data.extend(u32::from(*is_hidden).to_le_bytes());
        info.extra_records.push(RawRecord {
            tag_id: HWPTAG_TRACK_CHANGE,
            level: 1,
            data,
        });
    }
    info.raw_stream = None;
}

/// Has the `places` of the paragraph `at`, in units of two bytes, be what the change `number` is about.
fn mark(document: &mut DocumentCore, at: usize, places: Range<u32>, kind: u32, number: u32) {
    let section = &mut document.document_mut().sections[0];
    section.raw_stream = None;
    section.paragraphs[at].range_tags.push(RangeTag {
        start: places.start,
        end: places.end,
        tag: kind << 24 | number,
    });
}

/// Where `word` is in the paragraph `at`.
fn units(document: &DocumentCore, at: usize, word: &str) -> Range<u32> {
    let paragraph = &document.document().sections[0].paragraphs[at];
    let before = paragraph.text.find(word).expect("it has it");
    let first = paragraph.text[..before].chars().count();
    let last = first + word.chars().count() - 1;
    paragraph.char_offsets[first]..paragraph.char_offsets[last] + 1
}

/// The HWPX file `bytes`, whose text `change` marks, and which says of each of its changes what it is, and
/// whether it is hidden.
fn tracked(bytes: &[u8], changes: &[(&str, bool)], change: impl Fn(String) -> String) -> Vec<u8> {
    let mut list = String::new();
    for (at, (kind, is_hidden)) in changes.iter().enumerate() {
        let (number, hide) = (at + 1, u8::from(*is_hidden));
        let _ = write!(
            list,
            "<hh:trackChange type=\"{kind}\" authorID=\"1\" hide=\"{hide}\" id=\"{number}\"/>"
        );
    }
    let list = format!("<hh:trackChanges itemCnt=\"1\">{list}</hh:trackChanges></hh:refList>");
    changed(bytes, |name, text| match name {
        "Contents/section0.xml" => change(text),
        "Contents/header.xml" => text.replacen("</hh:refList>", &list, 1),
        _ => text,
    })
}

/// `text` as what the change `number` of an HWPX file is about.
fn marked(kind: &str, number: u32, text: &str) -> String {
    format!(
        "<hp:{kind}Begin Id=\"{number}\" TcId=\"{number}\"/>{text}<hp:{kind}End Id=\"{number}\" \
         TcId=\"{number}\"/>"
    )
}

#[test]
fn words_taken_out_with_the_end_of_their_paragraph_are_not_seen() {
    let words = ["남은 지운", "것도 글"];
    let [_, (_, plain)] = both(&words, |_| {});
    for hide in [false, true] {
        let [(_, hwp), _] = both(&words, |document| {
            track(document, &[(TAKEN_OUT, hide)]);
            let first = units(document, 0, "지운");
            let end = document.document().sections[0].paragraphs[0].char_count;
            mark(document, 0, first.start..end, TAKEN_OUT, 1);
            let second = units(document, 1, "것도");
            mark(document, 1, 0..second.end, TAKEN_OUT, 1);
        });
        // The end of it stands in another paragraph than its begin.
        let hwpx = tracked(&plain, &[("Delete", hide)], |text| {
            text.replace("지운", "<hp:deleteBegin Id=\"1\" TcId=\"1\"/>지운")
                .replace("것도", "것도<hp:deleteEnd Id=\"1\" TcId=\"1\"/>")
        });
        for (kind, bytes) in [("hwp", hwp), ("hwpx", hwpx)] {
            for pages in [true, false] {
                let text = asked(&bytes, pages).expect("text");
                let case = format!("{kind}, {hide}, {pages}");
                assert_eq!(at(&text, &Place::Deleted), "지운\n것도", "{case}");
                assert_eq!(seen(&text), "남은  글", "{case}");
                assert_eq!(text.pages, u32::from(pages), "{case}");
            }
        }
    }
}

#[test]
fn words_taken_out_are_not_seen_wherever_they_begin_and_end() {
    let words = ["하나", "둘", "셋"];
    let [_, (_, plain)] = both(&words, |_| {});
    for (first, last, seen_of_it) in [
        // All that there is, the first paragraph, the one in the middle, and the last.
        (0, 2, ""),
        (0, 0, "둘\n셋"),
        (1, 1, "하나\n셋"),
        (1, 2, "하나"),
    ] {
        for hide in [false, true] {
            let [(_, hwp), _] = both(&words, |document| {
                track(document, &[(TAKEN_OUT, hide)]);
                for (at, word) in words.iter().enumerate().take(last + 1).skip(first) {
                    // The first one holds how the section looks before its letters.
                    let begin = units(document, at, word).start;
                    let end = document.document().sections[0].paragraphs[at].char_count;
                    mark(document, at, begin..end, TAKEN_OUT, 1);
                }
            });
            let hwpx = tracked(&plain, &[("Delete", hide)], |text| {
                let begin = format!("<hp:deleteBegin Id=\"1\" TcId=\"1\"/>{}", words[first]);
                let text = text.replace(words[first], &begin);
                let end = format!(
                    "{}<hp:deleteEnd Id=\"1\" TcId=\"1\" paraend=\"1\"/>",
                    words[last]
                );
                text.replace(words[last], &end)
            });
            let out = words[first..=last].join("\n");
            for (kind, bytes) in [("hwp", hwp), ("hwpx", hwpx)] {
                for pages in [true, false] {
                    let text = asked(&bytes, pages).expect("text");
                    let case = format!("{kind}, {first} to {last}, {hide}, {pages}");
                    assert_eq!(at(&text, &Place::Deleted), out, "{case}");
                    assert_eq!(seen(&text).trim(), seen_of_it, "{case}");
                    assert_eq!(at(&text, &Place::HiddenText), "", "{case}");
                }
            }
        }
    }
}

#[test]
fn words_taken_out_of_a_cell_are_not_seen() {
    let [(_, hwp), (_, plain)] = both(&["명단"], |document| {
        table(document);
        track(document, &[(TAKEN_OUT, false)]);
        let section = &mut document.document_mut().sections[0];
        section.raw_stream = None;
        let cells = section
            .paragraphs
            .iter_mut()
            .flat_map(|it| &mut it.controls);
        let mut cells = cells.filter_map(|control| match control {
            Control::Table(table) => Some(&mut table.cells),
            _ => None,
        });
        let cells = cells.next().expect("a table");
        let paragraphs = cells.iter_mut().flat_map(|cell| &mut cell.paragraphs);
        let mut names = paragraphs.filter(|paragraph| paragraph.text == "김하늘");
        let name = names.next().expect("a name");
        // Three letters, and the end of the cell, which stays.
        name.range_tags.push(RangeTag {
            start: 1,
            end: 4,
            tag: TAKEN_OUT << 24 | 1,
        });
    });
    let hwpx = tracked(&plain, &[("Delete", false)], |text| {
        text.replace("김하늘", &format!("김{}", marked("delete", 1, "하늘")))
    });
    for (kind, bytes) in [("hwp", hwp), ("hwpx", hwpx)] {
        for pages in [true, false] {
            let text = asked(&bytes, pages).expect("text");
            let case = format!("{kind}, {pages}");
            assert_eq!(at(&text, &Place::Deleted), "하늘", "{case}");
            assert_eq!(
                seen(&text).replace('\t', "\n"),
                "명단\n이름\n번호\n김\n7",
                "{case}"
            );
        }
    }
}

/// What is read of it would be taken for all that it has.
#[test]
fn a_section_with_changes_that_breaks_off_is_damaged() {
    let [_, (_, plain)] = both(&["앞", "지운", "뒤"], |_| {});
    for (from, to) in [("뒤", "<뒤"), ("</hs:sec>", "")] {
        let bytes = tracked(&plain, &[("Delete", false)], |text| {
            let text = text.replace("지운", &marked("delete", 1, "지운"));
            text.replace(from, to)
        });
        assert_eq!(asked(&bytes, false).err(), Some(NoText::Damaged), "{from}");
    }
}

#[test]
fn words_taken_out_of_a_very_long_document_are_not_seen() {
    let [_, (_, plain)] = both(&["남은 지운 글", "끝"], |_| {});
    for hide in [false, true] {
        let bytes = tracked(&plain, &[("Delete", hide)], |text| {
            // More than the library looks through for what was taken out.
            let many = "<hp:fwSpace/>".repeat(530_000);
            text.replace("지운", &marked("delete", 1, "지운"))
                .replace("끝", &format!("끝{many}"))
        });
        let text = asked(&bytes, false).expect("text");
        assert_eq!(at(&text, &Place::Deleted), "지운", "{hide}");
        assert!(!seen(&text).contains("지운"), "{hide}");
        assert!(seen(&text).contains("남은"), "{hide}");
    }
}

/// What the file says of itself ends with a rest that is too short for anything.
#[test]
fn words_taken_out_are_not_seen_where_something_stands_behind_the_list_of_changes() {
    let [(_, hwp), _] = both(&["남은 지운 글"], |document| {
        track(document, &[(TAKEN_OUT, false)]);
        let places = units(document, 0, "지운");
        mark(document, 0, places, TAKEN_OUT, 1);
    });
    let document = parse_document(&hwp).expect("parsed");
    let mut head = document.header.raw_data.clone().expect("it has one");
    // Nothing in it is packed.
    head[36] &= !1;
    let info = document.doc_info.raw_stream.as_deref().expect("it has one");
    let text = document.sections[0].raw_stream.as_deref();
    let parts: [(&str, &[u8]); 3] = [
        ("/FileHeader", &head),
        ("/DocInfo", &[info, &[0, 0]].concat()),
        ("/BodyText/Section0", text.expect("it has one")),
    ];
    let text = read(&build_cfb(&parts).expect("built"));
    assert_eq!(seen(&text), "남은  글");
    assert_eq!(at(&text, &Place::Deleted), "지운");
}

#[test]
fn words_that_were_added_and_are_not_shown_are_hidden() {
    let words = "남은 넣은 글";
    let [_, (_, plain)] = both(&[words], |_| {});
    for hide in [false, true] {
        let [(_, hwp), _] = both(&[words], |document| {
            track(document, &[(ADDED, hide)]);
            let places = units(document, 0, "넣은");
            mark(document, 0, places, ADDED, 1);
        });
        let hwpx = tracked(&plain, &[("Insert", hide)], |text| {
            text.replace("넣은", &marked("insert", 1, "넣은"))
        });
        for (kind, bytes) in [("hwp", hwp), ("hwpx", hwpx)] {
            for pages in [true, false] {
                let text = asked(&bytes, pages).expect("text");
                let case = format!("{kind}, {hide}, {pages}");
                let (hidden, shown) = if hide {
                    ("넣은", "남은  글")
                } else {
                    ("", words)
                };
                assert_eq!(at(&text, &Place::HiddenText), hidden, "{case}");
                assert_eq!(seen(&text), shown, "{case}");
                assert_eq!(at(&text, &Place::Deleted), "", "{case}");
            }
        }
    }
}

/// What was added is not shown, and what was taken out is, as in a document that is shown as it was.
#[test]
fn words_taken_out_are_not_seen_beside_others_that_are_hidden() {
    let words = "남은 넣은 지운 글";
    let [(_, hwp), _] = both(&[words], |document| {
        track(document, &[(ADDED, true), (TAKEN_OUT, false)]);
        let (added, out) = (units(document, 0, "넣은"), units(document, 0, "지운"));
        mark(document, 0, added, ADDED, 1);
        mark(document, 0, out, TAKEN_OUT, 2);
    });
    let [_, (_, plain)] = both(&[words], |_| {});
    let hwpx = tracked(&plain, &[("Insert", true), ("Delete", false)], |text| {
        text.replace("넣은", &marked("insert", 1, "넣은"))
            .replace("지운", &marked("delete", 2, "지운"))
    });
    for (kind, bytes) in [("hwp", hwp), ("hwpx", hwpx)] {
        for pages in [true, false] {
            let text = asked(&bytes, pages).expect("text");
            let case = format!("{kind}, {pages}");
            assert_eq!(at(&text, &Place::HiddenText), "넣은", "{case}");
            assert_eq!(at(&text, &Place::Deleted), "지운", "{case}");
            assert_eq!(seen(&text), "남은   글", "{case}");
        }
    }
}

#[test]
fn a_table_that_was_taken_out_is_not_seen() {
    for hide in [false, true] {
        let [(_, hwp), (_, plain)] = both(&["명단", "끝"], |document| {
            table(document);
            track(document, &[(TAKEN_OUT, hide)]);
            let paragraphs = &document.document().sections[0].paragraphs;
            let is_table = |control: &Control| matches!(control, Control::Table(_));
            let at = paragraphs
                .iter()
                .position(|it| it.controls.iter().any(is_table));
            let at = at.expect("a table");
            // All but the letters before it and the end of the paragraph.
            let begin = paragraphs[at]
                .char_offsets
                .last()
                .map_or(0, |last| last + 1);
            let end = paragraphs[at].char_count - 1;
            mark(document, at, begin..end, TAKEN_OUT, 1);
        });
        let hwpx = tracked(&plain, &[("Delete", hide)], |text| {
            text.replace(
                "<hp:tbl ",
                "<hp:t><hp:deleteBegin Id=\"1\" TcId=\"1\"/></hp:t><hp:tbl ",
            )
            .replace(
                "</hp:tbl>",
                "</hp:tbl><hp:t><hp:deleteEnd Id=\"1\" TcId=\"1\"/></hp:t>",
            )
        });
        for (kind, bytes) in [("hwp", hwp), ("hwpx", hwpx)] {
            for pages in [true, false] {
                let text = asked(&bytes, pages).expect("text");
                let case = format!("{kind}, {hide}, {pages}");
                let out = at(&text, &Place::Deleted);
                assert_eq!(lines(&out), ["이름", "번호", "김하늘", "7"], "{case}");
                assert_eq!(lines(&seen(&text)), ["명단", "끝"], "{case}");
                assert_eq!(at(&text, &Place::HiddenText), "", "{case}");
            }
        }
    }
}

#[test]
fn what_somebody_said_to_words_that_were_taken_out_is_found() {
    let [(_, hwp), _] = both(&["지운 남은 글"], |document| {
        document
            .insert_memo_json_native(0, 0, 0, 2, r#"{"author":"a","text":"메모한 말"}"#)
            .expect("made");
        track(document, &[(TAKEN_OUT, true)]);
        let end = units(document, 0, " 남은").start;
        mark(document, 0, 0..end, TAKEN_OUT, 1);
    });
    let text = asked(&hwp, false).expect("text");
    assert_eq!(at(&text, &Place::Deleted), "지운");
    assert_eq!(at(&text, &Place::HiddenText), "메모한 말");
    assert_eq!(seen(&text).trim(), "남은 글");
}

#[test]
fn a_section_that_a_hangul_document_does_not_count_is_hidden() {
    let plain = files::hwpx(&["본문"]);
    let listed = |name: &str, text: String| match name {
        "Contents/content.hpf" => {
            let item = "<opf:item id=\"section9\" href=\"Contents/section1.xml\" \
                media-type=\"application/xml\"/></opf:manifest>";
            text.replace("</opf:manifest>", item).replace(
                "</opf:spine>",
                "<opf:itemref idref=\"section9\"/></opf:spine>",
            )
        }
        _ => text,
    };
    let mut from = ZipArchive::new(Cursor::new(&*plain)).expect("a zip");
    let mut section = String::new();
    from.by_name("Contents/section0.xml")
        .expect("a section")
        .read_to_string(&mut section)
        .expect("read");
    let mut to = ZipWriter::new_append(Cursor::new(changed(&plain, listed))).expect("a zip");
    to.start_file("Contents/section1.xml", SimpleFileOptions::default())
        .expect("begun");
    to.write_all(section.replace("본문", "안 센 쪽").as_bytes())
        .expect("written");
    let bytes = to.finish().expect("packed").into_inner();
    for pages in [true, false] {
        let text = asked(&bytes, pages).expect("text");
        assert_eq!(seen(&text), "본문", "{pages}");
        assert_eq!(at(&text, &Place::HiddenText), "안 센 쪽", "{pages}");
    }
    // One that counts both.
    let whole = changed(&bytes, |name, text| match name {
        "Contents/header.xml" => text.replace("secCnt=\"1\"", "secCnt=\"2\""),
        _ => text,
    });
    let text = asked(&whole, false).expect("text");
    assert_eq!(seen(&text), "본문\n안 센 쪽");
    assert_eq!(at(&text, &Place::HiddenText), "");
}

#[test]
fn what_a_hangul_document_says_of_itself_is_found() {
    let hwpx = changed(&files::hwpx(&["본문"]), |name, text| {
        if name == "Contents/content.hpf" {
            let begin = text.find("<opf:title").expect("a title");
            let end = text.find("</opf:metadata>").expect("its end");
            let said = "<opf:title>회비 명단</opf:title><opf:meta name=\"creator\" content=\"text\">\
                김하늘</opf:meta><opf:meta name=\"CreatedDate\" content=\"text\">2026-01-01</opf:meta>";
            format!("{}{said}{}", &text[..begin], &text[end..])
        } else {
            text
        }
    });
    let text = read(&hwpx);
    assert_eq!(at(&text, &Place::Properties), "회비 명단\n김하늘");
    assert_eq!(seen(&text), "본문");
    assert!(!text.leaves_out());

    // Of the other kind too.
    let text = read(&files::hwp(&["본문"], None));
    assert_ne!(at(&text, &Place::Properties), "");
}

#[test]
fn what_is_not_read_of_a_hangul_document_is_named() {
    let hwpx = files::hwpx_with("\u{89}PNG", "png");
    assert_eq!(read(&hwpx).pictures, 1);
}

#[test]
fn a_locked_hangul_document_is_told() {
    assert_eq!(
        refused(&files::hwp(&["비밀"], Some("열려라"))),
        NoText::Password
    );
}

/// The HWP file `bytes` as one that is handed out: it is locked with a key that is in it, and that every
/// program that reads it knows.
fn handed_out(bytes: &[u8]) -> Vec<u8> {
    let key = *b"0123456789abcdef";
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes.to_vec())).expect("an HWP file");
    let read = |file: &mut cfb::CompoundFile<Cursor<Vec<u8>>>, name: &str| {
        let mut data = Vec::new();
        let mut stream = file.open_stream(name).expect("a stream");
        stream.read_to_end(&mut data).expect("read");
        data
    };
    let mut about = read(&mut file, "/FileHeader");
    about[36] |= 4;
    let mut section = read(&mut file, "/BodyText/Section0");

    // A number, and from it those that hide the key.
    let mut lock = [0_u8; 256];
    lock[0] = 5;
    lock[4 + 5..][..16].copy_from_slice(&key);
    let mut seed = u32::from_le_bytes([lock[0], lock[1], lock[2], lock[3]]);
    let mut next = || {
        seed = seed.wrapping_mul(214_013).wrapping_add(2_531_011);
        (seed >> 16) & 0x7fff
    };
    let (mut left, mut hides) = (0, 0);
    for (at, byte) in lock.iter_mut().enumerate() {
        if left == 0 {
            hides = next().to_le_bytes()[0];
            left = (next() & 0xf) + 1;
        }
        if at >= 4 {
            *byte ^= hides;
        }
        left -= 1;
    }
    section.resize(section.len().next_multiple_of(16), 0);
    let cipher = aes::Aes128::new_from_slice(&key).expect("a key");
    for block in section.as_chunks_mut::<16>().0 {
        let mut one = Array::from(*block);
        cipher.encrypt_block(&mut one);
        block.copy_from_slice(&one);
    }
    // The kind of the record, and how long it is.
    let mut locked = (0x1c_u32 | (256 << 20)).to_le_bytes().to_vec();
    locked.extend(lock);
    locked.extend(section);

    let mut write = |name: &str, data: &[u8]| {
        let mut stream = file.create_stream(name).expect("a stream");
        stream.write_all(data).expect("written");
        stream.flush().expect("written");
    };
    write("/FileHeader", &about);
    // What a program shows that does not know of it.
    write("/BodyText/Section0", b"");
    file.create_storage("/ViewText").expect("a folder");
    let mut stream = file.create_stream("/ViewText/Section0").expect("a stream");
    stream.write_all(&locked).expect("written");
    stream.flush().expect("written");
    drop(stream);
    file.flush().expect("written");
    file.into_inner().into_inner()
}

#[test]
fn a_hangul_document_that_is_handed_out_is_read() {
    let bytes = handed_out(&files::hwp(&["나눠 주는 글", "둘째 쪽"], None));
    let text = read(&bytes);
    assert_eq!(
        written(&text),
        [
            (Place::Page(1), false, "나눠 주는 글"),
            (Place::Page(2), false, "둘째 쪽"),
        ]
    );
    let text = asked(&bytes, false).expect("text");
    assert_eq!(at(&text, &Place::Body), "나눠 주는 글\n둘째 쪽");
}
