//! Files that ask for more than there is (of PDF, drawings, fonts), read as the app reads them: by
//! the program itself, which it starts once more. Whatever becomes of that, this one goes on.

#[path = "../../../crates/rf-preview/tests/pdf/make.rs"]
mod make;
#[path = "../../../crates/rf-preview/tests/font/make.rs"]
mod make_font;

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use make::Make;
use rf_preview::apart::{Bounds, read_with};
use rf_preview::font::{NoFont, Wish, sample};
use rf_preview::pdf::{NoPage, NoPdf, Password, Reader, first};
use rf_preview::{Limits, PictureKind, Refused, read};
use rf_vfs::CancelToken;

/// A black square of 100 points, 50 from the left and 100 from the bottom.
const SQUARE: &str = "50 100 100 100 re f";
/// Little of either, so that the tests end soon.
const BOUNDS: Bounds = Bounds {
    latest: Duration::from_secs(4),
    memory: 256 * 1024 * 1024,
};

/// Has the files read by the app that was built with these tests.
fn by_the_app() {
    let own = std::env::current_exe().expect("a path");
    let name = format!("{}{}", env!("CARGO_PKG_NAME"), std::env::consts::EXE_SUFFIX);
    let app = own.ancestors().skip(1).map(|folder| folder.join(&name));
    let app = app.into_iter().find(|app| app.is_file());
    read_with(app.expect("the app is built"));
}

fn open(bytes: Arc<Vec<u8>>) -> Result<Reader, NoPdf> {
    by_the_app();
    let opened = Reader::open(bytes, None, BOUNDS, &CancelToken::new());
    opened.map(|(reader, _)| reader)
}

/// How many pixels of the page `index` are dark, at half its size.
fn dark(reader: &mut Reader, index: usize) -> Result<usize, NoPage> {
    let page = reader.page(index, 0.5, None, &CancelToken::new())?;
    let pixels = page.rgba.chunks(4);
    Ok(pixels.filter(|pixel| pixel[0] < 128).count())
}

/// The page that `make` has is refused, by itself: a square on a page after it still shows.
fn only_that_is_refused(name: &str, mut make: Make) {
    make.page(SQUARE, "", "");
    let mut reader = open(make.done()).unwrap_or_else(|why| panic!("{name}: {why:?}"));
    let begun = Instant::now();
    assert_eq!(dark(&mut reader, 0), Err(NoPage::TooMuch), "{name}");
    assert!(begun.elapsed() < BOUNDS.latest * 2, "{name}");
    // The second time it is known.
    let begun = Instant::now();
    assert_eq!(dark(&mut reader, 0), Err(NoPage::TooMuch), "{name}");
    assert!(begun.elapsed() < Duration::from_millis(20), "{name}");
    assert_eq!(dark(&mut reader, 1), Ok(2500), "{name}");
}

/// `count` megabytes of `block`, packed.
fn packed(block: &[u8], count: usize) -> Vec<u8> {
    let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    // A block that needs nothing before it can be said again and again.
    let megabyte = block.repeat(1024 * 1024 / block.len());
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

/// A page that shows the picture `dict` and `data` make.
fn with_picture(dict: &str, data: &[u8]) -> Make {
    let mut make = Make::new();
    let dict = format!("/Type /XObject /Subtype /Image {dict}");
    let picture = make.stream(&dict, data);
    let resources = format!("/XObject << /I {picture} 0 R >>");
    make.page("500 0 0 500 0 0 cm /I Do", &resources, "");
    make
}

/// A page whose content is `packed`.
fn with_content(packed: &[u8], resources: &str) -> Make {
    let mut make = Make::new();
    let page = make.page("", "", "");
    let content = make.stream("/Filter /FlateDecode", packed);
    make.objects[page - 1] = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents {content} 0 R \
         /Resources << {resources} >> >>"
    )
    .into_bytes();
    make
}

/// Tiles that lie over each other, each painted with the next: many times the work for each.
fn endless() -> Make {
    const DEEP: usize = 45;
    let mut make = Make::new();
    let first = make.next();
    for at in 0..DEEP {
        let next = first + (at + 1) % DEEP;
        let dict = format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 600 800] \
             /XStep 300 /YStep 400 /Resources << /Pattern << /T {next} 0 R >> >>"
        );
        make.stream(&dict, b"/Pattern cs /T scn 0 0 600 800 re f");
    }
    let content = "/Pattern cs /T scn 0 0 600 800 re f";
    make.page(content, &format!("/Pattern << /T {first} 0 R >>"), "");
    make
}

#[test]
fn a_healthy_file_is_read() {
    by_the_app();
    let mut make = Make::new();
    let (font, write) = make.font("한글 word", false);
    let content = format!("BT /F 20 Tf 50 700 Td {} Tj ET", write("한글 word"));
    let page = make.page(&content, &format!("/Font << /F {font} 0 R >>"), "");
    make.page(SQUARE, "", "/MediaBox [0 0 300 400]");
    let top = make.next();
    make.object(format!("<< /First {} 0 R >>", top + 1));
    make.object(format!("<< /Title (one) /Dest [{page} 0 R /Fit] >>"));
    make.root = format!("/Outlines {top} 0 R");

    let cancel = CancelToken::new();
    let opened = Reader::open(make.done(), None, Bounds::PAGES, &cancel);
    let (mut reader, opened) = opened.expect("it opens");
    let sizes: Vec<(f32, f32)> = opened
        .sizes
        .iter()
        .map(|it| (it.width, it.height))
        .collect();
    assert_eq!(sizes, [(600.0, 800.0), (300.0, 400.0)]);
    let words = reader.words(0, &cancel).expect("they are read");
    assert_eq!(words.text(0..words.len()), "한글 word");
    assert!(dark(&mut reader, 0).is_ok_and(|dark| dark > 20));
    assert_eq!(dark(&mut reader, 1), Ok(2500));
    let outline = reader.outline(&cancel);
    assert_eq!(outline.len(), 1);
    assert_eq!(outline[0].title, "one");
    // There is no such page, and the others are still there.
    assert_eq!(dark(&mut reader, 2), Err(NoPage::Failed));
    assert_eq!(dark(&mut reader, 1), Ok(2500));

    let locked = include_bytes!("../../../crates/rf-preview/tests/pdf/aes256.pdf");
    let locked = Arc::new(locked.to_vec());
    assert_eq!(open(Arc::clone(&locked)).err(), Some(NoPdf::Locked));
    let wrong = Some(Password::new("wrong".to_owned()));
    let opened = Reader::open(locked, wrong, BOUNDS, &cancel);
    assert_eq!(opened.err(), Some(NoPdf::WrongPassword));
    let none = Arc::new(b"no PDF file".to_vec());
    assert_eq!(open(none).err(), Some(NoPdf::Broken));
}

#[test]
fn a_picture_larger_than_the_memory_is_refused() {
    let gray = "/BitsPerComponent 1 /ColorSpace /DeviceGray";
    // As it is, as the mask of a small one, and as each packing says it.
    let plain = format!("/Width 17000 /Height 17000 {gray}");
    only_that_is_refused("plain", with_picture(&plain, b"\0"));

    let mut make = Make::new();
    let huge = format!("/Type /XObject /Subtype /Image /Width 10000000 /Height 10000000 {gray}");
    let mask = make.stream(&huge, b"\0");
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace /DeviceGray /SMask {mask} 0 R"
    );
    let picture = make.stream(&dict, b"\0");
    let resources = format!("/XObject << /I {picture} 0 R >>");
    make.page("500 0 0 500 0 0 cm /I Do", &resources, "");
    only_that_is_refused("mask", make);

    let fax = format!(
        "/Width 1 /Height 1000 {gray} /Filter /CCITTFaxDecode /DP << /K -1 /Columns 4000000000 >>"
    );
    only_that_is_refused("fax", with_picture(&fax, b"\x26\xa0"));

    let side = 65_535_u32.to_be_bytes();
    let mut data = vec![0, 0, 0, 0, 48, 0, 1, 0, 0, 0, 19];
    data.extend(side.iter().chain(&side).chain(&[0; 11]));
    let jbig2 = format!("/Width 1 /Height 1 {gray} /Filter /JBIG2Decode");
    only_that_is_refused("jbig2", with_picture(&jbig2, &data));
}

#[test]
fn what_unpacks_to_more_than_the_memory_is_refused() {
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter";
    let mut make = Make::new();
    let shape = make.stream(&format!("{form} /FlateDecode"), &packed(b"  ", 400));
    make.page("/P Do", &format!("/XObject << /P {shape} 0 R >>"), "");
    only_that_is_refused("form", make);

    // One letter is four bytes.
    let mut make = Make::new();
    let twice = format!("{form} [/FlateDecode /ASCII85Decode]");
    let shape = make.stream(&twice, &packed(b"z", 100));
    make.page("/S Do", &format!("/XObject << /S {shape} 0 R >>"), "");
    only_that_is_refused("twice", make);

    // One long word, and the same content again and again.
    let mut text = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    text.write_all(b"BT /F 1 Tf (").expect("packed");
    text.write_all(&vec![b'a'; 20 * 1024 * 1024])
        .expect("packed");
    text.write_all(b") Tj ET").expect("packed");
    let mut make = with_content(&text.finish().expect("packed"), "");
    let font = make.object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let page = make
        .objects
        .iter_mut()
        .find(|body| body.ends_with(b"/Resources <<  >> >>"));
    let page = page.expect("the page");
    page.truncate(page.len() - b" >> >>".len());
    page.extend(format!("/Font << /F {font} 0 R >> >> >>").bytes());
    only_that_is_refused("word", make);
}

#[test]
fn what_is_drawn_without_end_is_refused() {
    only_that_is_refused("tiles", endless());

    // A glyph that draws nothing and takes a while.
    let mut make = Make::new();
    let glyph = make.stream("/Filter /FlateDecode", &packed(b"0 g ", 4));
    let font = make.object(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
         /Widths [1000] /Resources << >> >>"
    ));
    let content = format!("BT /F 1 Tf ({}) Tj ET", "a".repeat(100_000));
    make.page(&content, &format!("/Font << /F {font} 0 R >>"), "");
    only_that_is_refused("glyph", make);

    // Shapes in shapes.
    let mut make = Make::new();
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 600 800]";
    let mut inner = make.stream(form, SQUARE.as_bytes());
    for _ in 0..12 {
        let dict = format!("{form} /Resources << /XObject << /S {inner} 0 R >> >>");
        inner = make.stream(&dict, "/S Do ".repeat(10).as_bytes());
    }
    make.page("/S Do", &format!("/XObject << /S {inner} 0 R >>"), "");
    only_that_is_refused("shapes", make);

    // A function that names the next one twice, and so on.
    let mut make = Make::new();
    let mut last = make.object("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >>");
    for _ in 0..28 {
        last = make.object(format!(
            "<< /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] \
             /Functions [{last} 0 R {last} 0 R] >>"
        ));
    }
    let shade = make.object(format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 600 0] /Function {last} 0 R >>"
    ));
    make.page("/S sh", &format!("/Shading << /S {shade} 0 R >>"), "");
    only_that_is_refused("functions", make);
}

#[test]
fn a_file_that_takes_too_much_to_open_is_refused() {
    let mut make = Make::new();
    make.page("", "", "");
    let mut again = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    again.write_all(&packed(b"  ", 400)).expect("packed");
    let twice = "/Type /ObjStm /N 1 /First 10 /Filter [/FlateDecode /FlateDecode]";
    make.stream(twice, &again.finish().expect("packed"));
    let whole = make.done();
    // Without its table, so that it is made anew from all there is.
    let table = whole.windows(5).rposition(|five| five == b"xref\n");
    let mut bytes = whole[..table.expect("a table")].to_vec();
    bytes.extend(b"trailer << /Root 1 0 R >>\n");
    assert_eq!(open(Arc::new(bytes)).err(), Some(NoPdf::TooLarge));

    // More pages than there is memory for.
    let mut pages = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let kids = b"<</Type/Page>>".repeat(1_000_000);
    let begin = b"500 0 << /Type /Pages /Count 1 /Kids [";
    for part in [&begin[..], &kids, b"] >>"] {
        pages.write_all(part).expect("packed");
    }
    let pages = pages.finish().expect("packed");
    let mut bytes = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 500 0 R >>\nendobj\n".to_vec();
    let dict = "/Type /ObjStm /N 1 /First 6 /Filter /FlateDecode";
    let length = pages.len();
    bytes.extend(format!("3 0 obj\n<< {dict} /Length {length} >>\nstream\n").bytes());
    bytes.extend(&pages);
    let end = b"\nendstream\nendobj\ntrailer\n<< /Root 1 0 R /Size 501 >>\n%%EOF\n";
    bytes.extend(end);
    assert_eq!(open(Arc::new(bytes)).err(), Some(NoPdf::TooLarge));
}

/// The arrow key goes over files that never end, and each is let go.
#[test]
fn files_passed_by_do_not_keep_the_next_one_waiting() {
    by_the_app();
    let endless = endless().done();
    for _ in 0..4 {
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let stopping = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            stop.cancel();
        });
        let begun = Instant::now();
        let latest = Duration::from_secs(60);
        assert_eq!(first(endless.to_vec(), 256, latest, &cancel), None);
        assert!(begun.elapsed() < Duration::from_secs(5));
        stopping.join().expect("a thread");
    }
    let mut make = Make::new();
    make.page(SQUARE, "", "");
    let bytes = make.done().to_vec();
    let shown = first(bytes, 256, Duration::from_secs(20), &CancelToken::new());
    let shown = shown.expect("it is not stopped").expect("it opens");
    assert!(shown.pages == 1 && shown.pixels.is_ok());
}

/// The drawing with `inner` in it, 1000 wide and high.
fn drawn(inner: &str) -> Result<rf_preview::Picture, Refused> {
    by_the_app();
    let text =
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='1000' height='1000'>{inner}</svg>");
    let cancel = CancelToken::new();
    read(
        text.as_bytes(),
        PictureKind::Svg,
        Limits::THUMBNAIL,
        &cancel,
    )
}

#[test]
fn a_drawing_that_takes_too_much_leaves_the_app() {
    // Each point of it is made of 10,000 others, which nothing tells before.
    let matrix = "1 ".repeat(99 * 99);
    let endless = format!(
        "<filter id='f'><feConvolveMatrix order='99' kernelMatrix='{matrix}'/></filter>\
         <circle r='400' cx='500' cy='500' filter='url(#f)'/>"
    );
    assert_eq!(drawn(&endless).err(), Some(Refused::TooLarge));
    let shown = drawn("<rect width='500' height='1000'/>").expect("a drawing");
    assert_eq!((shown.width, shown.height), (1000, 1000));
    let dark = shown.pixels.rgba.chunks(4).filter(|it| it[3] > 128).count();
    assert_eq!(dark, 512 * 1024);
}

#[test]
fn a_font_is_read() {
    by_the_app();
    let wish = || Wish {
        width: 100,
        sentences: vec!["abcdefgh".to_owned()],
        language: "en".to_owned(),
    };
    let cancel = CancelToken::new();
    let shown = sample(make_font::Make::new("abcdefgh").done(), wish(), &cancel);
    assert!(shown.expect("a font").letters.is_some());
    let broken = sample(vec![0; 100], wish(), &cancel);
    assert_eq!(broken, Err(NoFont::Broken));
}
