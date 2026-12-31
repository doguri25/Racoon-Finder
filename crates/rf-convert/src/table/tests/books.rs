//! Of workbooks.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::DeflateEncoder;

use super::*;
use crate::whole::trial::repeated;

/// A sheet of a workbook in the making.
struct Sheet {
    name: &'static str,
    /// What its entry says besides: `state="hidden"`.
    more: &'static str,
    /// Its rows.
    rows: String,
}

fn sheet(name: &'static str, rows: &str) -> Sheet {
    let rows = rows.to_owned();
    let more = "";
    Sheet { name, more, rows }
}

/// A workbook of `sheets`, whose texts are `texts`, and whose cells may look as `formats` say, by
/// their place from 1.
fn book(sheets: &[Sheet], texts: &str, formats: &[&str]) -> Vec<u8> {
    book_with(sheets, texts, formats, "")
}

fn book_with(sheets: &[Sheet], texts: &str, formats: &[&str], about: &str) -> Vec<u8> {
    let (mut list, mut links) = (String::new(), String::new());
    let mut parts = Vec::new();
    for (index, sheet) in sheets.iter().enumerate() {
        let (name, more) = (sheet.name, sheet.more);
        let _ = write!(
            list,
            r#"<sheet name="{name}" sheetId="{index}" {more} r:id="r{index}"/>"#
        );
        let _ = write!(
            links,
            r#"<Relationship Id="r{index}" Type="http://x/relationships/worksheet"
             Target="worksheets/s{index}.xml"/>"#
        );
        let rows = &sheet.rows;
        parts.push((
            format!("xl/worksheets/s{index}.xml"),
            format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"),
        ));
    }
    let (mut own, mut looks) = (String::new(), String::from("<xf numFmtId=\"0\"/>"));
    for (index, format) in formats.iter().enumerate() {
        // The number of one that every program knows, or one of its own: `00000`.
        let known = format.parse().ok();
        let known = known.filter(|_| *format == "0" || !format.starts_with('0'));
        let id = known.unwrap_or(200 + index);
        let _ = write!(
            own,
            r#"<numFmt numFmtId="{}" formatCode="{format}"/>"#,
            200 + index
        );
        let _ = write!(looks, r#"<xf numFmtId="{id}"/>"#);
    }
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let mut all = vec![
        (
            "_rels/.rels".to_owned(),
            r#"<Relationships><Relationship Id="a" Type="http://x/relationships/officeDocument"
             Target="xl/workbook.xml"/></Relationships>"#
                .to_owned(),
        ),
        (
            "xl/workbook.xml".to_owned(),
            format!(r#"<workbook xmlns="{main}">{about}<sheets>{list}</sheets></workbook>"#),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            format!(
                r#"<Relationships>{links}<Relationship Id="t" Target="/xl/texts.xml"
                 Type="http://x/relationships/sharedStrings"/><Relationship Id="s"
                 Type="http://x/relationships/styles" Target="styles.xml"/></Relationships>"#
            ),
        ),
        ("xl/texts.xml".to_owned(), format!("<sst>{texts}</sst>")),
        (
            "xl/styles.xml".to_owned(),
            format!(
                "<styleSheet><numFmts>{own}</numFmts><cellStyleXfs><xf numFmtId=\"9\"/>\
                 </cellStyleXfs><cellXfs>{looks}</cellXfs></styleSheet>"
            ),
        ),
    ];
    all.append(&mut parts);
    let parts: Vec<(&str, &str)> = all.iter().map(|(name, text)| (&**name, &**text)).collect();
    zip(&parts)
}

/// The CSV files of `file`: what they are called and hold.
fn read(file: &[u8]) -> Vec<(String, String)> {
    let made = ask(&What::Csv, Kind::Workbook, "a.xlsx", file).expect("a workbook");
    let texts = (0..made.made.len()).map(|index| unmarked(&made.bytes(index)));
    made.names().into_iter().zip(texts).collect()
}

/// What the only sheet of `file` holds.
fn only(file: &[u8]) -> String {
    let mut read = read(file);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].0, "a.csv");
    read.remove(0).1
}

/// How the number `value` is shown as `format`.
fn shown(format: &str, value: &str) -> String {
    let rows = format!("<row><c s=\"1\"><v>{value}</v></c><c t=\"str\"><v>|</v></c></row>");
    let text = only(&book(&[sheet("S", &rows)], "", &[format]));
    let cell = text.strip_suffix(",|\r\n").expect("the end").to_owned();
    match cell.strip_prefix('"') {
        Some(cell) => cell[..cell.len() - 1].replace("\"\"", "\""),
        None => cell,
    }
}

#[test]
fn each_sheet_that_is_shown_becomes_a_file() {
    let row = |text: &str| format!("<row r=\"1\"><c r=\"A1\" t=\"str\"><v>{text}</v></c></row>");
    let mut hidden = sheet("Hidden", &row("no"));
    hidden.more = "state=\"hidden\"";
    let mut gone = sheet("Gone", &row("no"));
    gone.more = "state=\"veryHidden\"";
    let file = book(
        &[
            sheet("하나", &row("one")),
            hidden,
            sheet("a/b", &row("two")),
            sheet("A_B", &row("three")),
            gone,
            sheet("Empty", ""),
        ],
        "",
        &[],
    );
    let made = read(&file);
    let names: Vec<&str> = made.iter().map(|(name, _)| &**name).collect();
    assert_eq!(names, ["a_하나.csv", "a_a_b.csv", "a_A_B (2).csv"]);
    let texts: Vec<&str> = made.iter().map(|(_, text)| &**text).collect();
    assert_eq!(texts, ["one\r\n", "two\r\n", "three\r\n"]);

    let mut hidden = sheet("Hidden", &row("no"));
    hidden.more = "state=\"hidden\"";
    assert_eq!(
        only(&book(&[hidden, sheet("S", &row("one"))], "", &[])),
        "one\r\n"
    );
    let empty = book(&[sheet("S", "<row><c/></row>")], "", &[]);
    let why = ask(&What::Csv, Kind::Workbook, "a.xlsx", &empty).err();
    assert_eq!(why, Some(NotMade::Nothing));
}

#[test]
fn a_sheet_that_is_hidden_is_told_of() {
    let row = |text: &str| format!("<row r=\"1\"><c r=\"A1\" t=\"str\"><v>{text}</v></c></row>");
    let is_partial = |rows: &str, more: &'static str| {
        let mut other = sheet("Other", rows);
        other.more = more;
        let file = book(&[sheet("S", &row("one")), other], "", &[]);
        let made = ask(&What::Csv, Kind::Workbook, "a.xlsx", &file).expect("a workbook");
        let first = made.made[0].is_partial;
        assert!(made.made.iter().all(|made| made.is_partial == first));
        first
    };
    assert!(!is_partial(&row("two"), ""));
    assert!(is_partial(&row("two"), "state=\"hidden\""));
    assert!(is_partial(&row("two"), "state=\"veryHidden\""));
    // Nothing is lost of one that holds nothing.
    assert!(!is_partial("", "state=\"hidden\""));
}

#[test]
fn a_formula_that_nobody_worked_out_is_no_empty_cell() {
    let kept = |kind: &str, formula: &str| {
        let rows = format!("<row><c><v>1</v></c><c{kind}>{formula}</c></row>");
        let file = book(&[sheet("S", &rows)], "", &[]);
        ask(&What::Csv, Kind::Workbook, "a.xlsx", &file).map(|made| unmarked(&made.only()))
    };
    assert_eq!(kept("", "<f>A1+1</f><v>2</v>"), Ok("1,2\r\n".to_owned()));
    for empty in ["<f>A1+1</f><v></v>", "<f>A1+1</f><v/>"] {
        // What it came to is an empty text.
        assert_eq!(kept(" t=\"str\"", empty), Ok("1\r\n".to_owned()));
        // A number is never empty: so writes a program that does not work out formulas.
        for kind in ["", " t=\"n\""] {
            assert_eq!(kept(kind, empty), Err(NotMade::NoValues), "{kind}{empty}");
        }
    }
    for none in ["<f>A1+1</f>", "<f t=\"shared\" si=\"0\"/>"] {
        assert_eq!(kept("", none), Err(NotMade::NoValues), "{none}");
        assert_eq!(kept(" t=\"str\"", none), Err(NotMade::NoValues), "{none}");
    }
}

#[test]
fn cells_hold_what_they_show() {
    let texts = "<si><t>plain</t></si><si><r><t>ri</t></r><r><t xml:space=\"preserve\">ch </t></r>\
                 <rPh><t>no</t></rPh></si><si><t>a &amp; &#xAC00;_x000D_\nb</t></si>";
    let rows = "<row r=\"2\"><c r=\"B2\" t=\"s\"><v>0</v></c><c r=\"C2\" t=\"s\"><v>1</v></c>\
                <c r=\"D2\" t=\"s\"><v>2</v></c><c r=\"E2\" t=\"s\"><v>99</v></c></row>\
                <row r=\"4\"><c r=\"B4\"><v>1.5</v></c><c r=\"C4\"><f>B4*2</f><v>3</v></c>\
                <c r=\"D4\" t=\"b\"><v>1</v></c><c r=\"E4\" t=\"e\"><v>#DIV/0!</v></c>\
                <c r=\"F4\" t=\"inlineStr\"><is><t>in</t></is></c>\
                <c r=\"G4\" t=\"str\"><f>\"x\"</f><v>=x</v></c></row>";
    let text = only(&book(&[sheet("S", rows)], texts, &[]));
    assert_eq!(
        text,
        ",,,,,,\r\n,plain,rich ,\"a & 가\nb\",,,\r\n,,,,,,\r\n,1.5,3,TRUE,#DIV/0!,in,=x\r\n"
    );
}

#[test]
fn numbers_show_as_their_format_says() {
    for (format, value, wanted) in [
        ("0", "0.1", "0.1"),
        ("0", "12345678901234", "12345678901234"),
        ("0", "0.30000000000000004", "0.3"),
        ("0", "1E+21", "1E+21"),
        ("0", "1.5E-7", "0.00000015"),
        ("1", "2.5", "3"),
        ("2", "1.005", "1.01"),
        ("3", "1234567.5", "1,234,568"),
        ("4", "-1234.5", "-1,234.50"),
        ("9", "0.256", "26%"),
        ("10", "0.12345", "12.35%"),
        ("11", "12345", "1.23E+04"),
        ("37", "-1234", "(1,234)"),
        ("49", "007", "7"),
        ("000-0000", "1234567", "123-4567"),
        ("00000", "123", "00123"),
        ("#,##0&quot;원&quot;", "12000", "12,000원"),
        ("[$₩-412]#,##0", "5000", "₩5,000"),
        ("0.0,", "12345", "12.3"),
        ("#,##0.00_);[Red]\\(#,##0.00\\)", "-3", "(3.00)"),
        ("0.00;-0.00;&quot;none&quot;", "0", "none"),
        ("[&gt;=100]&quot;many&quot;;0", "250", "many"),
        ("[&gt;=100]&quot;many&quot;;0", "25", "25"),
        ("#.##", "0.5", ".5"),
        ("0.0##", "1.25", "1.25"),
        ("# ?/?", "0.5", "0.5"),
        (";;;", "5", ""),
        ("0;", "-5", ""),
        ("0.00;@", "-5", "-5.00"),
        ("General&quot; kg&quot;", "2.5", "2.5 kg"),
    ] {
        assert_eq!(shown(format, value), wanted, "{format} of {value}");
    }
}

#[test]
fn dates_show_as_their_format_says() {
    for (format, value, wanted) in [
        ("14", "46387", "2026-12-31"),
        ("20", "0.75", "18:00"),
        ("21", "0.999988425925926", "23:59:59"),
        ("22", "46387.5", "2026-12-31 12:00"),
        ("yyyy-mm-dd", "46387", "2026-12-31"),
        ("yy/m/d", "45000", "23/3/15"),
        ("yyyy-mm-dd hh:mm:ss", "46387.123456", "2026-12-31 02:57:47"),
        ("h:mm AM/PM", "0.5", "12:00 PM"),
        ("h:mm AM/PM", "0.0416666667", "1:00 AM"),
        ("[h]:mm", "1.5", "36:00"),
        ("[mm]:ss", "0.0425", "61:12"),
        ("mm:ss.0", "0.00001", "00:00.9"),
        ("d mmm yyyy", "1", "1 Jan 1900"),
        ("yyyy-mm-dd", "59", "1900-02-28"),
        ("yyyy-mm-dd", "60", "1900-02-29"),
        ("yyyy-mm-dd", "61", "1900-03-01"),
        ("ddd dddd", "46387", "Thu Thursday"),
        (
            "yyyy&quot;년&quot; m&quot;월&quot; d&quot;일&quot; aaaa",
            "46387",
            "2026년 12월 31일 목요일",
        ),
        ("[$-412]AM/PM h:mm", "0.75", "오후 6:00"),
        ("yyyy-mm-dd", "-5", "-5"),
        ("h:mm", "-0.25", "-0.25"),
        ("yyyy-mm-dd", "99999999", "99999999"),
    ] {
        assert_eq!(shown(format, value), wanted, "{format} of {value}");
    }
    // Workbooks of old Macs count from another day.
    let rows = "<row><c s=\"1\"><v>1</v></c></row>";
    let about = "<workbookPr date1904=\"1\"/>";
    let file = book_with(&[sheet("S", rows)], "", &["yyyy-mm-dd"], about);
    assert_eq!(only(&file), "1904-01-02\r\n");
    // How long something took is the same, wherever the days are counted from.
    for (format, value, wanted) in [
        ("[h]:mm", "1.5", "36:00"),
        ("[h]:mm:ss", "0", "0:00:00"),
        ("[mm]:ss", "0.0425", "61:12"),
        ("[s].00", "0.00001", "0.86"),
        ("[h]:mm", "0.99999", "23:59"),
        ("[h]:mm", "0.999999", "24:00"),
        ("mm:ss", "0.0425", "01:12"),
        // Only these workbooks show what took less than no time, as programs for them do.
        ("[h]:mm", "-1.5", "-36:00"),
        ("[h]:mm", "-2000", "-48000:00"),
        ("h:mm", "-0.25", "-6:00"),
        ("h:mm:ss", "-1.0425", "-1:01:12"),
        ("mm:ss.0", "-0.00001", "-00:00.9"),
        ("h:mm;(h:mm)", "-0.25", "(6:00)"),
        // What is behind the last sign is for texts.
        ("h:mm;@", "-0.25", "-6:00"),
        ("yyyy-mm-dd", "-1", "1903-12-31"),
        ("yyyy-mm-dd h:mm", "-0.25", "1903-12-31 18:00"),
    ] {
        let rows = format!("<row><c s=\"1\"><v>{value}</v></c></row>");
        let file = book_with(&[sheet("S", &rows)], "", &[format], about);
        assert_eq!(only(&file), format!("{wanted}\r\n"), "{format} of {value}");
    }
}

#[test]
fn cells_of_dates_say_what_they_show() {
    let rows = "<row><c t=\"d\"><v>2026-12-31T00:00:00</v></c></row>";
    assert_eq!(
        only(&book(&[sheet("S", rows)], "", &[])),
        "2026-12-31T00:00:00\r\n"
    );
}

#[test]
fn a_sheet_is_no_larger_than_it_may_be() {
    let why = |rows: &str| {
        let file = book(&[sheet("S", rows)], "", &[]);
        ask(&What::Csv, Kind::Workbook, "a.xlsx", &file).err()
    };
    let cell = |name: &str| {
        let row = name.trim_start_matches(|letter: char| letter.is_ascii_alphabetic());
        why(&format!(
            "<row r=\"{row}\"><c r=\"{name}\"><v>1</v></c></row>"
        ))
    };
    assert_eq!(cell("XFD1"), None);
    assert_eq!(cell("XFE1"), Some(NotMade::TooLarge));
    assert_eq!(cell("A1048577"), Some(NotMade::TooLarge));
    assert_eq!(cell("ZZZZZZZZZZZZZZZZ1"), Some(NotMade::TooLarge));
    // Cells far apart would make a file of nothing but commas.
    let far = "<row r=\"1\"><c r=\"A1\"><v>1</v></c></row>\
               <row r=\"1048576\"><c r=\"XFD1048576\"><v>1</v></c></row>";
    assert_eq!(why(far), Some(NotMade::TooMuch));
}

/// A workbook whose texts unpack to three gigabytes, and say that they are `said` bytes long.
fn bomb(said: u32) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let parts = zip_parts(&book(&[sheet("S", "<row><c><v>1</v></c></row>")], "", &[]));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let packed = {
        let mut pack = DeflateEncoder::new(Vec::new(), Compression::best());
        pack.write_all(b"<sst><si><t>").expect("memory");
        pack.flush().expect("memory");
        repeated(pack, b'a', DeflateEncoder::get_ref)
    };
    for (name, text) in parts.iter().filter(|(name, _)| name != "xl/texts.xml") {
        zip.start_file(&**name, SimpleFileOptions::default())
            .expect("a part");
        zip.write_all(text.as_bytes()).expect("memory");
    }
    zip.start_file("xl/texts.xml", stored).expect("a part");
    zip.write_all(&packed).expect("memory");
    let mut file = zip.finish().expect("memory").into_inner();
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
fn a_workbook_that_unpacks_to_gigabytes_is_refused() {
    for (said, wanted) in [(3 << 30, NotMade::TooLarge), (1000, NotMade::Broken)] {
        let file = bomb(said);
        assert!(file.len() < 10 << 20);
        let begin = Instant::now();
        let why = ask(&What::Csv, Kind::Workbook, "a.xlsx", &file).err();
        assert_eq!(why, Some(wanted));
        assert!(begin.elapsed() < Duration::from_secs(60));
    }
}

#[test]
fn a_workbook_that_shows_more_than_it_holds_is_refused() {
    let why = |file: &[u8]| ask(&What::Csv, Kind::Workbook, "a.xlsx", file).err();
    // Many cells of one long text.
    let text = format!("<si><t>{}</t></si>", "a".repeat(1 << 20));
    let cells = |count: usize| format!("<row>{}</row>", "<c t=\"s\"><v>0</v></c>".repeat(count));
    assert_eq!(why(&book(&[sheet("S", &cells(30))], &text, &[])), None);
    assert_eq!(
        why(&book(&[sheet("S", &cells(33))], &text, &[])),
        Some(NotMade::TooMuch)
    );
    // Many sheets of one part.
    let file = book(&[sheet("S", &cells(1))], "<si><t>a</t></si>", &[]);
    let mut parts = zip_parts(&file);
    let list = &mut parts
        .iter_mut()
        .find(|(name, _)| name == "xl/workbook.xml")
        .expect("it")
        .1;
    let one = "<sheet name=\"S\" sheetId=\"0\"  r:id=\"r0\"/>";
    assert!(list.contains(one));
    *list = list.replace(one, &one.repeat(5_001));
    let parts: Vec<(&str, &str)> = parts
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    assert_eq!(why(&zip(&parts)), Some(NotMade::TooLarge));
}

/// The parts of a zip, and what they hold.
fn zip_parts(file: &[u8]) -> Vec<(String, String)> {
    let parts = ZipArchive::new(Cursor::new(file)).expect("a zip");
    let names = parts
        .file_names()
        .map(|name| name.expect("a name").into_owned());
    let read = |name: String| {
        let text = part(file, &name);
        (name, text)
    };
    names.map(read).collect()
}

#[test]
fn a_workbook_with_a_password_says_so() {
    let mut file = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".to_vec();
    file.resize(1024, 0);
    let why = |file: &[u8]| ask(&What::Csv, Kind::Workbook, "a.xlsx", file).err();
    // One of the kind before, whose name says it is of this.
    assert_eq!(why(&file), Some(NotMade::Broken));
    file.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    file.resize(2048, 0);
    assert_eq!(why(&file), Some(NotMade::Locked));
}

#[test]
fn damaged_workbooks_make_something_or_nothing() {
    let rows =
        "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" s=\"1\"><v>5</v></c></row>";
    let whole = book(&[sheet("S", rows)], "<si><t>a</t></si>", &["yyyy"]);
    for file in [&b""[..], b"PK\x05\x06", b"a,b\n", &whole[..whole.len() / 2]] {
        let why = ask(&What::Csv, Kind::Workbook, "a.xlsx", file).err();
        assert_eq!(why, Some(NotMade::Broken));
    }
    let parts = zip_parts(&whole);
    let begin = Instant::now();
    let mut noise = 7_usize;
    for _ in 0..600 {
        let mut parts = parts.clone();
        for _ in 0..3 {
            noise = noise
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963);
            let index = (noise >> 20) % parts.len();
            let mut text = std::mem::take(&mut parts[index].1).into_bytes();
            let at = (noise >> 32) % text.len();
            text[at] = b"0129<>/\"&; =a-."[(noise >> 50) % 15];
            parts[index].1 = String::from_utf8(text).expect("ASCII");
        }
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|(name, text)| (&**name, &**text))
            .collect();
        let _ = ask(&What::Csv, Kind::Workbook, "a.xlsx", &zip(&parts));
    }
    assert!(begin.elapsed() < Duration::from_secs(60));
}
