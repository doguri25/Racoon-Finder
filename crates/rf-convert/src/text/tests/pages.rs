//! PDF files.

use std::fmt::Write as _;

use super::*;
use crate::pdf::tests::make::Make;

const LOCKED: &[u8] = include_bytes!("../../../../rf-preview/tests/pdf/aes256.pdf");
/// It opens without a password, but is locked against changes.
const OWNER: &[u8] = include_bytes!("../../../../rf-preview/tests/pdf/owner.pdf");

/// A file whose pages say what `pages` does; one of nothing is a picture. `more` is given the numbers of
/// the pages.
fn pdf(pages: &[&str], more: impl FnOnce(&mut Make, &[usize])) -> Vec<u8> {
    let mut make = Make::new();
    let (font, write) = make.font(&pages.concat(), false);
    let fonts = format!("/Font << /F {font} 0 R >>");
    let mut numbers = Vec::new();
    for text in pages {
        let content = if text.is_empty() {
            "1 0 0 rg 50 100 100 100 re f".to_owned()
        } else {
            format!("BT /F 10 Tf 50 700 Td {} Tj ET", write(text))
        };
        numbers.push(make.page(&content, &fonts, ""));
    }
    more(&mut make, &numbers);
    make.done().to_vec()
}

fn nothing(_: &mut Make, _: &[usize]) {}

/// `text` as a PDF file writes it.
fn said(text: &str) -> String {
    let mut codes = String::from("<feff");
    for unit in text.encode_utf16() {
        let _ = write!(codes, "{unit:04x}");
    }
    codes + ">"
}

/// Has the page `page` have the notes `notes`.
fn annotate(make: &mut Make, page: usize, notes: &str) {
    let body = &mut make.objects[page - 1];
    let end = body.len() - 2;
    let notes = format!("/Annots [{notes}] >>");
    body.splice(end.., notes.into_bytes());
}

#[test]
fn the_words_of_each_page_of_a_pdf_are_in_their_place() {
    let text = read(&pdf(&["one two", "셋 넷"], nothing));
    assert_eq!(
        all(&text),
        [
            (Place::Page(1), false, "one two"),
            (Place::Page(2), false, "셋 넷"),
        ]
    );
    assert_eq!(
        (text.pages, text.is_cut, text.is_unreadable),
        (2, false, false)
    );
    assert_eq!(text.pages_without_text, [0; 0]);
    assert_eq!(text.not_read, []);
}

#[test]
fn a_scanned_page_among_others_is_told() {
    let text = read(&pdf(&["one", "", "three"], nothing));
    assert_eq!((text.pages, &*text.pages_without_text), (3, &[2][..]));
    assert_eq!(at(&text, &Place::Page(3)), "three");

    // A document that is nothing else.
    let text = read(&pdf(&["", ""], nothing));
    assert_eq!((text.pages, &*text.pages_without_text), (2, &[1, 2][..]));
    assert_eq!(text.pieces, []);
}

#[test]
fn a_font_that_does_not_tell_its_letters_makes_a_pdf_unreadable() {
    let with = |map: bool| {
        let mut file = pdf(&["가나다라마바사"], nothing);
        if !map {
            // The same length, so that all the rest is where it was.
            let name = b"/ToUnicode";
            let places: Vec<usize> = file
                .windows(name.len())
                .enumerate()
                .filter(|(_, at)| at == name)
                .map(|(at, _)| at)
                .collect();
            for at in places {
                file[at..at + name.len()].copy_from_slice(b"/NoUnicode");
            }
        }
        read(&file)
    };
    assert!(!with(true).is_unreadable);
    let text = with(false);
    assert!(text.is_unreadable, "{text:?}");
    assert_eq!(text.pages_without_text, [0; 0]);
}

#[test]
fn a_locked_pdf_is_told() {
    assert_eq!(refused(LOCKED), NoText::Password);
    let text = read(OWNER);
    assert_ne!(text.pieces, []);
    assert_eq!(text.not_read, []);
}

#[test]
fn the_notes_of_a_pdf_are_found() {
    let mut info = 0;
    let file = pdf(&["본문 채운 말"], |make, pages| {
        let note = make.object(format!(
            "<< /Type /Annot /Subtype /Text /Rect [0 0 9 9] /Contents {} >>",
            said("붙인 말")
        ));
        let link = make.object(format!(
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Contents {} >>",
            said("링크")
        ));
        // One that the page shows, and one that nobody has drawn.
        let fields = ["채운 말", "안 그린 말"].map(|value| {
            make.object(format!(
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 9 9] /V {} >>",
                said(value)
            ))
        });
        let [first, second] = fields;
        // Words over the page: some that it shows, and some that are hidden.
        let words = [("본문", ""), ("숨긴 상자", "/F 2")].map(|(text, more)| {
            make.object(format!(
                "<< /Type /Annot /Subtype /FreeText /Rect [0 0 9 9] /Contents {} {more} >>",
                said(text)
            ))
        });
        let [third, fourth] = words;
        annotate(
            make,
            pages[0],
            &format!("{note} 0 R {link} 0 R {first} 0 R {second} 0 R {third} 0 R {fourth} 0 R"),
        );
        make.object("<< /Type /Filespec /F (a.txt) /EF << >> >>");
        info = make.object(format!(
            "<< /Title {} /Author {} /Producer (Maker 1) /CreationDate (D:20260101) >>",
            said("회비 명단"),
            said("김하늘")
        ));
    });
    // Nothing that is counted stands behind it.
    let end = file
        .windows(7)
        .rposition(|at| at == b"trailer")
        .expect("its end");
    let mut file = file;
    let last = String::from_utf8(file.split_off(end)).expect("text");
    file.extend(
        last.replace("/Root", &format!("/Info {info} 0 R /Root"))
            .bytes(),
    );

    let text = read(&file);
    assert_eq!(
        all(&text),
        [
            (Place::Page(1), false, "본문 채운 말"),
            (Place::Comment, false, "붙인 말"),
            (Place::HiddenText, true, "안 그린 말\n숨긴 상자"),
            (Place::Properties, true, "회비 명단\n김하늘"),
        ]
    );
    assert_eq!(text.not_read, [Part::Embedded]);
    assert_eq!(seen(&text), "본문 채운 말");
}

#[test]
fn what_is_written_beside_a_page_is_hidden() {
    let text = read(&pdf(&["본문", "밖"], |make, pages| {
        // The second page shows none of what it was made with.
        let page = &mut make.objects[pages[1] - 1];
        let text = String::from_utf8(page.clone()).expect("text");
        *page = text
            .replace("/MediaBox [0 0 600 800]", "/MediaBox [0 0 600 300]")
            .into_bytes();
    }));
    assert_eq!(
        all(&text),
        [
            (Place::Page(1), false, "본문"),
            (Place::HiddenText, true, "밖"),
        ]
    );
    assert_eq!(text.pages_without_text, [2]);
}

#[test]
fn pictures_of_a_pdf_are_counted() {
    let mut make = Make::new();
    let picture = make.stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        b"a",
    );
    let uses = format!("/XObject << /P {picture} 0 R >>");
    make.page("q 99 0 0 99 0 0 cm /P Do Q", &uses, "");
    let text = read(&make.done());
    assert_eq!((text.pictures, &*text.pages_without_text), (1, &[1][..]));
}

#[test]
fn a_file_in_a_pdf_is_told_wherever_it_is_named() {
    let has = |more: &dyn Fn(&mut Make)| read(&pdf(&["본문"], |make, _| more(make))).not_read;
    let named = |make: &mut Make, file: &str| {
        make.root = format!("/Names << /EmbeddedFiles << /Names [{file}] >> >>");
    };
    // What says so stands in the list of names itself.
    assert_eq!(
        has(&|make| named(
            make,
            "(a) << /Type /Filespec /F (a.txt) /EF << /F 99 0 R >> >>"
        )),
        [Part::Embedded]
    );
    assert_eq!(
        has(&|make| _ = make.stream("/Type /EmbeddedFile", b"a")),
        [Part::Embedded]
    );
    assert_eq!(has(&|make| named(make, "")), []);
}

#[test]
fn what_is_on_a_layer_that_is_off_is_hidden() {
    let with = |looks: &dyn Fn(usize, usize) -> String| {
        let mut make = Make::new();
        let (font, write) = make.font("본문 켠말숨긴속의번호", false);
        let [on, off] =
            ["on", "off"].map(|name| make.object(format!("<< /Type /OCG /Name ({name}) >>")));
        let say = |at: usize, text: &str| format!("BT /F 10 Tf 50 {at} Td {} Tj ET", write(text));
        let content = [
            say(700, "본문"),
            format!("/OC /On BDC {} EMC", say(600, "켠 말")),
            // In the same place as the other.
            format!("/OC /Off BDC {} EMC", say(600, "숨긴 번호")),
            format!("/OC /On BDC /OC /Off BDC {} EMC EMC", say(500, "속의 번호")),
        ];
        let uses =
            format!("/Font << /F {font} 0 R >> /Properties << /On {on} 0 R /Off {off} 0 R >>");
        make.page(&content.join(" "), &uses, "");
        make.root = format!(
            "/OCProperties << /OCGs [{on} 0 R {off} 0 R] /D << {} >> >>",
            looks(on, off)
        );
        read(&make.done())
    };
    let looks: [&dyn Fn(usize, usize) -> String; 2] =
        [&|_, off| format!("/OFF [{off} 0 R]"), &|on, _| {
            format!("/BaseState /OFF /ON [{on} 0 R]")
        }];
    for looks in looks {
        let text = with(looks);
        assert_eq!(seen(&text), "본문\n켠 말");
        let hidden = at(&text, &Place::HiddenText);
        for words in ["숨긴 번호", "속의 번호"] {
            assert!(hidden.lines().any(|line| line == words), "{hidden}");
        }
        assert!(!hidden.contains("본문"), "{hidden}");
    }
    let text = with(&|_, _| String::new());
    assert!(seen(&text).contains("속의 번호"));
    assert_eq!(at(&text, &Place::HiddenText), "");
}
