//! What a text is, whatever document it is of.

use std::ffi::OsStr;

use super::*;
use crate::text::child::TextReader;

#[test]
fn a_name_tells_the_kind() {
    for (name, kind) in [
        ("a.txt", Some(TextKind::Plain)),
        ("명단.CSV", Some(TextKind::Plain)),
        ("a.md", Some(TextKind::Plain)),
        ("a.PDF", Some(TextKind::Pdf)),
        ("a.hwp", Some(TextKind::Hangul)),
        ("a.b.hwpx", Some(TextKind::Hangul)),
        ("a.docx", Some(TextKind::Word)),
        ("a.docm", Some(TextKind::Word)),
        ("a.xlsx", Some(TextKind::Sheet)),
        ("a.xlsm", Some(TextKind::Sheet)),
        ("a.pptx", Some(TextKind::Slides)),
        ("a.doc", None),
        ("a.xls", None),
        ("a.ppt", None),
        ("a.png", None),
        ("a.zip", None),
        (".txt", None),
        ("txt", None),
        ("", None),
    ] {
        assert_eq!(text_kind(OsStr::new(name)), kind, "{name}");
    }
}

fn plain(bytes: &[u8], most: usize) -> Result<DocumentText, NoText> {
    let mut reader = TextReader::new();
    let cancel = CancelToken::new();
    reader.read(bytes.to_vec(), TextKind::Plain, true, most, &cancel)
}

#[test]
fn a_text_file_is_read_in_its_encoding() {
    let text = plain("첫 줄\n둘째 줄\n".as_bytes(), 1000).expect("text");
    assert_eq!(all(&text), [(Place::Body, false, "첫 줄\n둘째 줄")]);
    assert!(!text.is_cut && !text.leaves_out());
    let (bytes, _, _) = encoding_rs::EUC_KR.encode("회비를 낸 사람은 김하늘과 박바다입니다.");
    let text = plain(&bytes, 1000).expect("text");
    assert_eq!(seen(&text), "회비를 낸 사람은 김하늘과 박바다입니다.");
    let wide = "\u{feff}가나다\r\n라"
        .encode_utf16()
        .flat_map(u16::to_le_bytes);
    let text = plain(&wide.collect::<Vec<u8>>(), 1000).expect("text");
    assert_eq!(seen(&text).replace('\r', ""), "가나다\n라");

    assert_eq!(plain(b"", 10), Ok(DocumentText::default()));
    assert_eq!(plain(&[0, 1, 2, 3, 0, 255, 0, 9], 10), Err(NoText::Kind));
}

#[test]
fn most_letters_cut_at_a_whole_letter() {
    let cut = |text: &str, most| {
        let text = plain(text.as_bytes(), most).expect("text");
        (seen(&text), text.is_cut)
    };
    assert_eq!(cut("가나다", 3), ("가나다".to_owned(), false));
    assert_eq!(cut("가나다\n\n", 3), ("가나다".to_owned(), false));
    assert_eq!(cut("가나다", 2), ("가나".to_owned(), true));
    assert_eq!(cut("가나다", 0), (String::new(), true));
    // A syllable of several signs, and a letter with an accent.
    assert_eq!(cut("a\u{1100}\u{1161}\u{11a8}", 2), ("a".to_owned(), true));
    assert_eq!(cut("ae\u{301}", 2), ("a".to_owned(), true));
    // A file that is much longer is not read to its end.
    let (text, is_cut) = cut(&"가".repeat(500_000), 1000);
    assert!(is_cut && text == "가".repeat(1000));

    // Of a document too, and nothing that is hidden takes the room of what is seen.
    let mut gathered = Gathered::new(5);
    gathered.put(Place::HiddenText, true, "가나다라마바사");
    gathered.put(Place::Body, false, "1234567");
    gathered.put(Place::Body, false, "8");
    assert!(gathered.is_full());
    let text = gathered.done();
    assert_eq!(
        all(&text),
        [
            (Place::HiddenText, true, "가나다라마"),
            (Place::Body, false, "12345"),
        ]
    );
    assert!(text.is_cut);
}

#[test]
fn a_text_of_strange_letters_is_unreadable() {
    let is_unreadable = |text: &str| {
        let mut gathered = Gathered::new(1000);
        gathered.put(Place::Page(1), false, text);
        gathered.done().is_unreadable
    };
    assert!(!is_unreadable(""));
    assert!(!is_unreadable("회비를 걷습니다"));
    // A bullet of an odd font is no reason.
    assert!(!is_unreadable("\u{f0b7} 회비를 걷습니다 그리고 나눕니다"));
    assert!(is_unreadable("\u{fffd}\u{fffd}\u{fffd} 1 2 3"));
    assert!(is_unreadable("\u{f0b7}\u{f0b8} 가나다"));
}

#[test]
fn what_is_left_out_is_told() {
    let piece = |place, is_hidden| Piece {
        place,
        is_hidden,
        text: "a".to_owned(),
    };
    let leaves_out = |place, is_hidden| {
        let pieces = vec![piece(Place::Body, false), piece(place, is_hidden)];
        let text = DocumentText {
            pieces,
            ..DocumentText::default()
        };
        (text.seen().count(), text.leaves_out())
    };
    assert_eq!(leaves_out(Place::HeadFoot, false), (2, false));
    assert_eq!(leaves_out(Place::Sheet("a".to_owned()), false), (2, false));
    assert_eq!(leaves_out(Place::Values("a".to_owned()), true), (1, false));
    assert_eq!(leaves_out(Place::Properties, true), (1, false));
    for (place, is_hidden) in [
        (Place::Sheet("a".to_owned()), true),
        (Place::Slide(1), true),
        (Place::Notes(1), false),
        (Place::Comment, false),
        (Place::Deleted, true),
        (Place::HiddenText, true),
    ] {
        assert_eq!(leaves_out(place.clone(), is_hidden), (1, true), "{place:?}");
    }
}
