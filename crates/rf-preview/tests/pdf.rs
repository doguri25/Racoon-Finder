//! Reading PDF files.

#[path = "pdf/make.rs"]
mod make;

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use make::Make;
use rf_preview::Pixels;
use rf_preview::pdf::{
    Document, Heading, NoPage, NoPdf, PageSize, PageWords, Part, Password, STACK, Target, first,
    is_named, pixels_of, read,
};
use rf_search::ContentPattern;
use rf_vfs::CancelToken;

const RED: [u8; 4] = [255, 0, 0, 255];
const WHITE: [u8; 4] = [255; 4];
/// A red square of 100 points, 50 from the left and 100 from the bottom.
const SQUARE: &str = "1 0 0 rg 50 100 100 100 re f";

fn open(bytes: Arc<Vec<u8>>) -> Document {
    match read(bytes, None) {
        Ok(document) => document,
        Err(why) => panic!("it does not open: {why:?}"),
    }
}

fn size(width: f32, height: f32) -> PageSize {
    PageSize { width, height }
}

fn drawn(document: &Document, page: usize, scale: f32, part: Option<Part>) -> Pixels {
    let cancel = CancelToken::new();
    let drawn = document.painter().page(page, scale, part, &cancel);
    drawn.expect("it is drawn")
}

fn words_of(document: &Document, page: usize) -> PageWords {
    let read = document.painter().words(page, &CancelToken::new());
    read.expect("it is read")
}

fn text(words: &PageWords) -> String {
    words.text(0..words.len())
}

fn pixel(pixels: &Pixels, x: u32, y: u32) -> [u8; 4] {
    let at = usize::try_from((y * pixels.width + x) * 4).expect("small");
    pixels.rgba[at..at + 4].try_into().expect("four")
}

/// The box of the pixels that are not white: left, top, right, bottom.
fn inked(pixels: &Pixels) -> [u32; 4] {
    let mut inked = [u32::MAX, u32::MAX, 0, 0];
    for y in 0..pixels.height {
        for x in 0..pixels.width {
            if pixel(pixels, x, y) != WHITE {
                inked = [
                    inked[0].min(x),
                    inked[1].min(y),
                    inked[2].max(x + 1),
                    inked[3].max(y + 1),
                ];
            }
        }
    }
    inked
}

fn pattern(text: &str, regex: bool) -> ContentPattern {
    let pattern = ContentPattern::new(text, regex, true);
    pattern.expect("a pattern").expect("not empty")
}

/// What a page of one font says, whose letters are put where `at` says: x, y and a text each.
fn page_of(at: &[(f32, f32, &str)]) -> Document {
    let mut make = Make::new();
    let all: String = at.iter().map(|(_, _, text)| *text).collect();
    let (font, write) = make.font(&all, false);
    let mut content = String::from("BT /F 10 Tf ");
    for (x, y, text) in at {
        let _ = write!(content, "1 0 0 1 {x} {y} Tm {} Tj ", write(text));
    }
    content.push_str("ET");
    make.page(&content, &format!("/Font << /F {font} 0 R >>"), "");
    open(make.done())
}

#[test]
fn pages_have_the_size_they_show() {
    let mut make = Make::new();
    make.page("", "", "");
    make.page("", "", "/Rotate 90");
    make.page("", "", "/CropBox [100 100 300 400]");
    make.page("", "", "/CropBox [100 100 300 400] /Rotate 270");
    make.page("", "", "/MediaBox [0 0 0 0]");
    make.page("", "", "/MediaBox [0 0 2000000 2000000]");
    make.page("", "", "/MediaBox [400 500 100 200]");
    let document = open(make.done());
    let pages = document.pages();
    assert_eq!(pages[..2], [size(600.0, 800.0), size(800.0, 600.0)]);
    assert_eq!(pages[2..4], [size(200.0, 300.0), size(300.0, 200.0)]);
    // One without a size is a sheet of paper, and none is larger than anyone could print.
    assert!(pages[4].width > 500.0 && pages[4].height > 800.0);
    assert_eq!(pages[5], size(100_000.0, 100_000.0));
    assert_eq!(pages[6], size(300.0, 300.0));
    assert_eq!(pixels_of(pages[0], 1.5), (900, 1200));
}

#[test]
fn a_page_is_drawn_as_it_says() {
    let mut make = Make::new();
    make.page(SQUARE, "", "");
    make.page(SQUARE, "", "/Rotate 90");
    make.page(SQUARE, "", "/CropBox [40 90 240 290]");
    let document = open(make.done());

    let whole = drawn(&document, 0, 1.0, None);
    assert_eq!((whole.width, whole.height), (600, 800));
    assert_eq!(inked(&whole), [50, 600, 150, 700]);
    assert_eq!(pixel(&whole, 100, 650), RED);
    // Turned to the right, what was at the bottom is at the left.
    assert_eq!(inked(&drawn(&document, 1, 1.0, None)), [100, 50, 200, 150]);
    assert_eq!(inked(&drawn(&document, 2, 1.0, None)), [10, 90, 110, 190]);

    // A part is that part of the whole.
    let whole = drawn(&document, 0, 2.0, None);
    let (left, top) = (90, 1190);
    let part = Part {
        left,
        top,
        width: 40,
        height: 30,
    };
    let shown = drawn(&document, 0, 2.0, Some(part));
    for (x, y) in [(0, 0), (9, 9), (10, 10), (39, 29), (11, 9)] {
        assert_eq!(pixel(&shown, x, y), pixel(&whole, left + x, top + y));
    }
    let huge = Part {
        left: 0,
        top: 0,
        width: 16_000,
        height: 16_000,
    };
    let cancel = CancelToken::new();
    let refused = document.painter().page(0, 100.0, Some(huge), &cancel);
    assert_eq!(refused.err(), Some(NoPage::TooMuch));
    let none = document.painter().page(9, 1.0, None, &cancel);
    assert_eq!(none.err(), Some(NoPage::Failed));
}

#[test]
fn words_come_in_reading_order() {
    // Two columns, written one after the other; a gap is a space.
    let document = page_of(&[
        (50.0, 700.0, "first"),
        (77.5, 700.0, "line"),
        (50.0, 686.0, "second"),
        (300.0, 700.0, "other"),
        (300.0, 686.0, "column"),
    ]);
    let words = words_of(&document, 0);
    assert_eq!(text(&words), "first line\nsecond\nother\ncolumn");
    assert_eq!(words.line(2), 0..10);
    assert_eq!(words.word(2), 0..5);
    assert_eq!(words.word(7), 6..10);
    assert_eq!(words.word(10), 10..10);

    // Letters of one font before those of the next, on the same lines.
    let document = page_of(&[
        (50.0, 700.0, "한글"),
        (95.0, 700.0, "다음"),
        (50.0, 686.0, "둘째"),
        (72.0, 700.0, "word"),
        (72.0, 686.0, "two"),
    ]);
    let words = words_of(&document, 0);
    assert_eq!(text(&words), "한글word 다음\n둘째two");
}

#[test]
fn letters_are_put_together_as_they_are_read() {
    // A heading whose letters stand apart, a sign of two letters, Hangul in its parts, an accent,
    // and what is drawn twice to look bold.
    let document = page_of(&[
        (50.0, 700.0, "차"),
        (70.0, 700.0, "례"),
        (90.0, 700.0, "들"),
        (50.0, 680.0, "e\u{fb03}cient"),
        (50.0, 660.0, "\u{1112}\u{1161}\u{11ab}"),
        (50.0, 640.0, "cafe\u{301}"),
        (50.0, 620.0, "bold"),
        (50.4, 620.0, "bold"),
    ]);
    let words = words_of(&document, 0);
    assert_eq!(text(&words), "차례들\nefficient\n한\ncafé\nbold");
}

#[test]
fn a_letter_has_the_place_it_shows_at() {
    let mut make = Make::new();
    let (font, write) = make.font("ab한", false);
    let fonts = format!("/Font << /F {font} 0 R >>");
    let content = format!("BT /F 20 Tf 100 700 Td {} Tj ET", write("ab한"));
    make.page(&content, &fonts, "");
    make.page(&content, &fonts, "/Rotate 90");
    make.page(&content, &fonts, "/CropBox [90 600 400 750]");
    let document = open(make.done());
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;

    let words = words_of(&document, 0);
    let all = words.covered(0..3);
    assert_eq!(all.len(), 1);
    // 10 + 10 + 20 points wide, on a line 100 points below the top.
    assert!(near(all[0].left, 100.0) && near(all[0].right, 140.0));
    assert!(all[0].top < 90.0 && all[0].top > 80.0);
    assert!(all[0].bottom > 100.0 && all[0].bottom < 106.0);
    let b = words.covered(1..2)[0];
    assert!(near(b.left, 110.0) && near(b.right, 120.0));

    // Turned to the right the line runs down.
    let turned = words_of(&document, 1).covered(0..3)[0];
    assert!(near(turned.top, 100.0) && near(turned.bottom, 140.0));
    let cut = words_of(&document, 2).covered(0..3)[0];
    assert!(near(cut.left, 10.0) && near(cut.right, 50.0));

    // Between which letters a click lies.
    assert_eq!(words.between(0.0, 95.0), 0);
    assert_eq!(words.between(104.0, 95.0), 0);
    assert_eq!(words.between(106.0, 95.0), 1);
    assert_eq!(words.between(500.0, 95.0), 3);
    assert_eq!(PageWords::default().between(1.0, 1.0), 0);
}

#[test]
fn a_line_that_runs_down_is_one() {
    let mut make = Make::new();
    let (font, write) = make.font("세로쓰기글", true);
    let (first, second) = (write("세로쓰기"), write("글"));
    let content = format!("BT /F 20 Tf 500 700 Td {first} Tj -40 0 Td {second} Tj ET");
    make.page(&content, &format!("/Font << /F {font} 0 R >>"), "");
    let document = open(make.done());
    let words = words_of(&document, 0);
    assert_eq!(text(&words), "세로쓰기\n글");
    let place = words.covered(0..4)[0];
    assert!(place.bottom - place.top > 70.0 && place.right - place.left < 30.0);
    // Down the line.
    assert_eq!(words.between(500.0, 90.0), 0);
    assert_eq!(words.between(500.0, 175.0), 4);
}

#[test]
fn a_word_cut_by_a_line_end_is_found() {
    let document = page_of(&[
        (50.0, 700.0, "이 문서는 시험하려고 만들었습"),
        (50.0, 686.0, "니다. An exam-"),
        (50.0, 672.0, "ple of a long"),
        (50.0, 658.0, "word."),
    ]);
    let words = words_of(&document, 0);
    let found = |text: &str, regex: bool| {
        let found = words.find(&pattern(text, regex));
        let texts = found.into_iter().map(|range| words.text(range));
        texts.collect::<Vec<_>>()
    };
    assert_eq!(found("만들었습니다", false), ["만들었습\n니다"]);
    assert_eq!(found("EXAMPLE", false), ["exam-\nple"]);
    assert_eq!(found("long word", false), ["long\nword"]);
    assert_eq!(found("문서", false), ["문서"]);
    assert_eq!(found("[a-z]+ of", true), ["exam-\nple of"]);
    assert_eq!(found("없는 말", false).len(), 0);
}

#[test]
fn korean_without_its_font_is_read() {
    // As files of the years before 2010 have it: the PC has the font.
    let mut make = Make::new();
    let mut font = |name: &str, encoding: &str| {
        let about = make.object(format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags 6 /FontBBox [0 -148 1001 880] \
             /ItalicAngle 0 /Ascent 880 /Descent -148 /CapHeight 880 /StemV 80 >>"
        ));
        let of = make.object(format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{name} /CIDSystemInfo \
             << /Registry (Adobe) /Ordering (Korea1) /Supplement 1 >> \
             /FontDescriptor {about} 0 R /DW 1000 >>"
        ));
        make.object(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /{encoding} \
             /DescendantFonts [{of} 0 R] >>"
        ))
    };
    let (one, other) = (
        font("HYSMyeongJo-Medium", "UniKS-UCS2-H"),
        font("HYGoThic-Medium", "KSCms-UHC-H"),
    );
    // "한글" as UCS-2, "똠방" as CP949.
    let content = "BT /F1 20 Tf 50 700 Td <d55cae00> Tj /F2 20 Tf 0 -30 Td <8c63b9e6> Tj ET";
    let fonts = format!("/Font << /F1 {one} 0 R /F2 {other} 0 R >>");
    make.page(content, &fonts, "");
    let document = open(make.done());
    assert_eq!(text(&words_of(&document, 0)), "한글\n똠방");
    let cancel = CancelToken::new();
    assert!(document.painter().page(0, 1.0, None, &cancel).is_ok());
}

#[test]
fn the_outline_says_where_it_leads() {
    let mut make = Make::new();
    let first = make.page("", "", "");
    let link = make.next() + 1;
    let second = make.page(
        "",
        "",
        "/Annots [<< /Type /Annot /Subtype /Link /Rect [100 600 200 620] /Dest [3 0 R /Fit] >> \
         << /Type /Annot /Subtype /Link /Rect [100 500 200 520] \
         /A << /S /URI /URI (https://example.com/a) >> >> \
         << /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /Launch /F (cmd.exe) >> >>]",
    );
    assert_eq!(link, second);
    let at = make.next();
    let (top, one, two, inner, last) = (at, at + 1, at + 2, at + 3, at + 4);
    make.object(format!("<< /First {one} 0 R /Last {last} 0 R /Count 3 >>"));
    // "1장", in UTF-16.
    make.object(format!(
        "<< /Title <feff0031c7a5> /Next {two} 0 R /Dest [{first} 0 R /XYZ 0 700 0] >>"
    ));
    make.object(format!(
        "<< /Title (Two) /Next {last} 0 R /First {inner} 0 R /A << /S /GoTo /D (named) >> >>"
    ));
    make.object("<< /Title (Inner) /Dest /old >>");
    // Leads back to the first, and says so without end.
    make.object(format!(
        "<< /Title <c7d1b1db> /Next {one} 0 R /Dest [99 0 R /Fit] >>"
    ));
    make.root = format!(
        "/Outlines {top} 0 R /Dests << /old [{second} 0 R /FitH 300] >> \
         /Names << /Dests << /Names [(named) << /D [{second} 0 R /Fit] >>] >> >>"
    );
    let document = open(make.done());
    let to = |page: usize, top: Option<f32>| Some(Target::Page { page, top });
    let heading = |title: &str, level: u8, to: Option<Target>| Heading {
        title: title.to_owned(),
        level,
        to,
    };
    let expected = [
        heading("1장", 0, to(0, Some(100.0))),
        heading("Two", 0, to(1, None)),
        heading("Inner", 1, to(1, Some(500.0))),
        // In CP949, as programs of the past wrote it.
        heading("한글", 0, None),
    ];
    assert_eq!(document.outline(), expected);
    assert_eq!(document.title(), None);

    let links = words_of(&document, 1).links;
    let targets: Vec<Target> = links.iter().map(|link| link.to.clone()).collect();
    let web = Target::Web("https://example.com/a".to_owned());
    // What would start a program leads nowhere. Object 3 is no page, but what the first one draws.
    assert_eq!(targets, [web]);
    let place = &links[0];
    assert_eq!(
        [place.left, place.top, place.right, place.bottom],
        [100.0, 280.0, 200.0, 300.0]
    );
}

#[test]
fn each_lock_says_what_it_is() {
    let locked: [(&[u8], &str); 3] = [
        (include_bytes!("pdf/rc4.pdf"), "key1"),
        (include_bytes!("pdf/aes128.pdf"), "key1"),
        (include_bytes!("pdf/aes256.pdf"), "열쇠 1"),
    ];
    let password = |text: &str| Password::new(text.to_owned());
    for (bytes, key) in locked {
        let bytes = Arc::new(bytes.to_vec());
        let open = |key: Option<&str>| read(Arc::clone(&bytes), key.map(password).as_ref());
        assert_eq!(open(None).err(), Some(NoPdf::Locked));
        assert_eq!(open(Some("other")).err(), Some(NoPdf::WrongPassword));
        let document = open(Some(key)).expect("it opens");
        assert_eq!(text(&words_of(&document, 0)), "Locked page");
    }
    // Locked against changes only.
    let document = open(Arc::new(include_bytes!("pdf/owner.pdf").to_vec()));
    assert_eq!(text(&words_of(&document, 0)), "Locked page");

    let secret = password("비밀");
    assert_eq!(format!("{secret:?}"), "Password");
}

#[test]
fn what_is_no_pdf_says_so() {
    let none = |bytes: &[u8]| read(Arc::new(bytes.to_vec()), None).err();
    assert_eq!(none(b""), Some(NoPdf::Broken));
    assert_eq!(none(b"just a text"), Some(NoPdf::Broken));
    assert!(none(&Make::new().done()).is_some());
    let mut make = Make::new();
    make.page(SQUARE, "", "");
    let whole = make.done();
    // Without its table, which is made anew.
    let table = whole.windows(4).position(|four| four == b"xref");
    let cut = table.expect("a table");
    let document = open(Arc::new(whole[..cut].to_vec()));
    assert_eq!(inked(&drawn(&document, 0, 1.0, None)), [50, 600, 150, 700]);
}

/// `count` megabytes of `byte`, packed.
fn packed(byte: u8, count: usize) -> Vec<u8> {
    let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    // A block that needs nothing before it can be said again and again.
    let megabyte = vec![byte; 1024 * 1024];
    packer.write_all(&megabyte).expect("packed");
    packer.flush().expect("packed");
    let head = packer.get_ref().len();
    packer.write_all(&megabyte).expect("packed");
    packer.flush().expect("packed");
    let packed = packer.get_ref().clone();
    let (first, again) = packed.split_at(head);
    let mut all = first.to_vec();
    for _ in 1..count {
        all.extend(again);
    }
    all
}

/// The pages of `make` besides its first are drawn, and those said to take too much are refused in
/// a while.
fn only_the_first_is_refused(make: Make) {
    let document = open(make.done());
    let mut painter = document.painter();
    let cancel = CancelToken::new();
    let begun = Instant::now();
    let first = painter.page(0, 0.5, None, &cancel);
    assert_eq!(first.err(), Some(NoPage::TooMuch));
    assert!(begun.elapsed() < Duration::from_secs(20));
    // The second time it is known.
    let begun = Instant::now();
    assert_eq!(painter.words(0, &cancel).err(), Some(NoPage::TooMuch));
    assert!(begun.elapsed() < Duration::from_millis(100));
    let next = painter.page(1, 1.0, None, &cancel).expect("it is drawn");
    assert_eq!(inked(&next), [50, 600, 150, 700]);
}

#[test]
fn a_page_with_a_picture_too_large_is_refused() {
    let mut make = Make::new();
    let picture = make.stream(
        "/Type /XObject /Subtype /Image /Width 20000 /Height 20000 /BitsPerComponent 8 \
         /ColorSpace /DeviceRGB /Filter /FlateDecode",
        &packed(0, 1),
    );
    let resources = format!("/XObject << /I {picture} 0 R >>");
    make.page("500 0 0 500 0 0 cm /I Do", &resources, "");
    make.page(SQUARE, "", "");
    only_the_first_is_refused(make);
}

#[test]
fn a_page_that_unpacks_to_too_much_is_refused() {
    let mut make = Make::new();
    let shape = make.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter /FlateDecode",
        &packed(0, 800),
    );
    make.page("/S Do", &format!("/XObject << /S {shape} 0 R >>"), "");
    make.page(SQUARE, "", "");
    only_the_first_is_refused(make);
}

#[test]
fn a_page_that_unpacks_twice_to_too_much_is_refused() {
    let mut make = Make::new();
    // One letter is four bytes.
    let shape = make.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter [/FlateDecode /ASCII85Decode]",
        &packed(b'z', 40),
    );
    make.page("/S Do", &format!("/XObject << /S {shape} 0 R >>"), "");
    make.page(SQUARE, "", "");
    only_the_first_is_refused(make);
}

#[test]
fn a_page_that_draws_without_end_is_refused() {
    let mut make = Make::new();
    let mut inner = make.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 9 9]",
        SQUARE.as_bytes(),
    );
    for _ in 0..12 {
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] \
             /Resources << /XObject << /S {inner} 0 R >> >>"
        );
        inner = make.stream(&dict, "/S Do ".repeat(10).as_bytes());
    }
    make.page("/S Do", &format!("/XObject << /S {inner} 0 R >>"), "");
    make.page(SQUARE, "", "");
    only_the_first_is_refused(make);
}

#[test]
fn a_page_whose_tiles_lie_over_each_other_is_refused() {
    let mut make = Make::new();
    let tile = make.stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5000 5000] \
         /XStep 1 /YStep 1 /Resources << >>",
        SQUARE.as_bytes(),
    );
    let content = "/Pattern cs /T scn 0 0 600 800 re f";
    make.page(content, &format!("/Pattern << /T {tile} 0 R >>"), "");
    make.page(SQUARE, "", "");
    only_the_first_is_refused(make);
}

#[test]
fn what_is_stopped_can_be_asked_again() {
    let mut make = Make::new();
    make.page(SQUARE, "", "");
    let document = open(make.done());
    let mut painter = document.painter();
    let stopped = CancelToken::new();
    stopped.cancel();
    assert_eq!(
        painter.page(0, 1.0, None, &stopped).err(),
        Some(NoPage::Stopped)
    );
    assert_eq!(painter.words(0, &stopped).err(), Some(NoPage::Stopped));
    assert!(painter.page(0, 1.0, None, &CancelToken::new()).is_ok());
}

/// A file with some of everything the reading knows: words, a picture, forms, colours that run
/// into each other, tiles, links and an outline.
fn some_of_everything() -> Arc<Vec<u8>> {
    let mut make = Make::new();
    let (font, write) = make.font("아무 말이나 word", false);
    let (down, _) = make.font("세로", true);
    let picture = make.stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8 /Filter /ASCIIHexDecode",
        "ff8000".repeat(16).as_bytes(),
    );
    let inner = make.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [1 0 0 1 5 5]",
        b"0 0 1 RG 3 w 10 10 m 90 90 l 20 80 40 10 60 60 c S",
    );
    let form = make.stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] \
             /Group << /S /Transparency /I true >> /Resources << /XObject << /I {inner} 0 R >> >>"
        ),
        b"q /I Do Q q 1 0 0 1 50 50 cm /I Do Q",
    );
    let mix = "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1.5 >>";
    let shade = make.object(format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Extend [true false] {mix} >>"
    ));
    let round = make.object(format!(
        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [50 50 0 50 50 80] {mix} >>"
    ));
    let tile = make.stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] \
         /XStep 20 /YStep 20 /Resources << >>",
        b"0 1 0 rg 0 0 10 10 re f",
    );
    let page = make.next() + 1;
    let resources = format!(
        "/Font << /F {font} 0 R /G {down} 0 R >> /XObject << /P {picture} 0 R /X {form} 0 R >> \
         /Shading << /S {shade} 0 R /R {round} 0 R >> /Pattern << /T {tile} 0 R >> \
         /ExtGState << /E << /ca 0.5 /BM /Multiply >> >>"
    );
    let content = format!(
        "{SQUARE} q 100 0 0 80 300 300 cm /P Do Q q /X Do Q /E gs \
         q 100 100 200 200 re W n /S sh Q q 1 0 0 1 300 100 cm 0 0 100 100 re W* n /R sh Q \
         /Pattern cs /T scn 400 400 90 90 re f [3 2] 0 d 1 J 1 j 50 500 m 500 500 l S \
         BT /F 14 Tf 2 Tr 50 700 Td 16 TL {} Tj T* [{} -300 {}] TJ ET",
        write("아무 말이나"),
        write("word"),
        write("말"),
    );
    let link = format!(
        "/Annots [<< /Type /Annot /Subtype /Link /Rect [50 690 200 720] /Dest [{page} 0 R /Fit] >> \
         << /Type /Annot /Subtype /Link /Rect [50 600 200 620] \
         /A << /S /URI /URI (https://example.com/) >> >>]"
    );
    assert_eq!(make.page(&content, &resources, &link), page);
    make.page(&content, &resources, "/Rotate 270 /UserUnit 2");
    let (outline, first) = (make.next(), make.next() + 1);
    make.object(format!(
        "<< /Type /Outlines /First {first} 0 R /Last {first} 0 R /Count 1 >>"
    ));
    make.object(format!(
        "<< /Title (One) /Parent {outline} 0 R /Dest [{page} 0 R /XYZ 0 700 0] >>"
    ));
    make.root = format!("/Outlines {outline} 0 R");
    make.done()
}

/// Reads all there is to read of `bytes`.
fn read_all(bytes: Vec<u8>, password: Option<&Password>) {
    let Ok(document) = read(Arc::new(bytes), password) else {
        return;
    };
    let cancel = CancelToken::new();
    let _ = (document.title(), document.outline());
    let mut painter = document.painter();
    for page in 0..document.pages().len().min(3) {
        let part = Part {
            left: 100,
            top: 100,
            width: 200,
            height: 200,
        };
        let _ = painter.page(page, 0.5, None, &cancel);
        let _ = painter.page(page, 1.5, Some(part), &cancel);
        if let Ok(words) = painter.words(page, &cancel) {
            assert!(words.find(&pattern("말|word", true)).len() <= words.len());
            assert!(words.between(50.0, 100.0) <= words.len());
            words.covered(0..words.len());
        }
    }
}

/// Changes, cuts and doubles some of `bytes`.
fn damage(bytes: &mut Vec<u8>, below: &mut impl FnMut(usize) -> usize) {
    const WORDS: [&[u8]; 12] = [
        b" 0 ",
        b"-1",
        b"99999999999",
        b"1e30",
        b"<<",
        b"]",
        b"(",
        b"null",
        b" 1 0 R",
        b" q ",
        b" Do ",
        b"/",
    ];
    for _ in 0..=below(12) {
        let at = below(bytes.len());
        let end = (at + below(40)).min(bytes.len());
        match below(5) {
            0 => drop(bytes.drain(at..end)),
            1 => {
                let twice = bytes[at..end].to_vec();
                let to = below(bytes.len());
                bytes.splice(to..to, twice);
            }
            2 => {
                let word = WORDS[below(WORDS.len())];
                bytes.splice(at..(at + word.len()).min(bytes.len()), word.iter().copied());
            }
            _ => bytes[at] = u8::try_from(below(256)).expect("a byte"),
        }
    }
}

#[test]
fn damaged_files_do_no_harm() {
    let whole = some_of_everything();
    let document = open(Arc::clone(&whole));
    assert!(inked(&drawn(&document, 0, 1.0, None))[0] < 60);
    let read_words = text(&words_of(&document, 0));
    assert!(read_words.contains("아무 말이나\nword 말"), "{read_words}");
    assert_eq!(document.outline().len(), 1);

    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut below = move |end: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(end.max(1)).expect("small")).expect("small")
    };
    let reads = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            for _ in 0..60 {
                let mut bytes = whole.to_vec();
                damage(&mut bytes, &mut below);
                read_all(bytes, None);
            }
        });
    reads.expect("a thread").join().expect("no harm");
}

#[test]
fn the_first_page_comes_as_large_as_it_is_asked_for() {
    let cancel = CancelToken::new();
    let late = Duration::from_secs(60);
    let mut make = Make::new();
    make.page(SQUARE, "", "");
    make.page("", "", "/MediaBox [0 0 100 100]");
    let bytes = make.done().to_vec();
    let shown = first(bytes.clone(), 400, late, &cancel).expect("it is not stopped");
    let shown = shown.expect("it opens");
    assert_eq!((shown.pages, shown.size), (2, size(600.0, 800.0)));
    let pixels = shown.pixels.expect("it is drawn");
    assert_eq!((pixels.width, pixels.height), (300, 400));
    assert_eq!(pixel(&pixels, 50, 325), RED);
    assert_eq!(pixel(&pixels, 150, 100), WHITE);

    // What does not show says why, and a page that takes too much still tells how many there are.
    let refused = |bytes: &[u8]| match first(bytes.to_vec(), 400, late, &cancel) {
        Some(Err(why)) => why,
        other => panic!("it is not refused: {other:?}"),
    };
    assert_eq!(refused(b"no PDF file"), NoPdf::Broken);
    assert_eq!(refused(include_bytes!("pdf/aes256.pdf")), NoPdf::Locked);
    let mut make = Make::new();
    make.page(&"0 0 m 600 800 l S ".repeat(3_000_000), "", "");
    let heavy = first(make.done().to_vec(), 400, late, &cancel);
    let heavy = heavy.expect("it is not stopped").expect("it opens");
    assert_eq!((heavy.pages, heavy.pixels), (1, Err(NoPage::TooMuch)));

    cancel.cancel();
    assert_eq!(first(bytes, 400, late, &cancel), None);
}

#[test]
fn a_pdf_file_is_known_by_its_name() {
    let named = |name: &str| is_named(name.as_ref());
    assert!(named("보고서.pdf") && named("A.B.PDF"));
    assert!(!named("pdf") && !named(".pdf") && !named("a.pdf.txt"));
}
