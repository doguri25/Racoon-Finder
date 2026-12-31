//! Of CSV and TSV files.

use std::fmt::Write as _;

use super::*;

#[test]
fn a_table_becomes_one_that_a_workbook_program_opens() {
    let trial = ask(
        &What::Csv,
        Kind::Table,
        "a.b.tsv",
        "이름\t값\n가,나\t1\n".as_bytes(),
    );
    let trial = trial.expect("a table");
    assert_eq!(trial.names(), ["a.b.csv"]);
    assert_eq!(
        trial.only(),
        "\u{feff}이름,값\r\n\"가,나\",1\r\n".as_bytes()
    );
}

#[test]
fn each_encoding_is_read() {
    let text = "이름,값\r\n가나다,1\r\n";
    let wide = |of: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(of).collect::<Vec<u8>>();
    let (little, big) = (wide(u16::to_le_bytes), wide(u16::to_be_bytes));
    let old = encoding_rs::EUC_KR.encode(text).0.into_owned();
    // The first letters that are not of ASCII come late.
    let late = [b"a,b\r\n".repeat(400_000), old.clone()].concat();
    for file in [
        text.as_bytes().to_vec(),
        [b"\xef\xbb\xbf", text.as_bytes()].concat(),
        [b"\xff\xfe", &*little].concat(),
        [b"\xfe\xff", &*big].concat(),
        old,
    ] {
        assert_eq!(csv("a.csv", &file), text, "{:x?}", &file[..4]);
    }
    assert!(csv("a.csv", &late).ends_with(text));
    // Without a mark, the letters of ASCII give it away.
    let plain: Vec<u8> = "id,name\r\n1,a\r\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(csv("a.csv", &plain), "id,name\r\n1,a\r\n");
}

#[test]
fn a_letter_that_is_damaged_leaves_the_others_as_they_are() {
    let korean = |text: &str| encoding_rs::EUC_KR.encode(text).0.into_owned();
    // What becomes of `file`, and whether it is told that something is lost.
    let read = |file: &[u8]| {
        let made = ask(&What::Csv, Kind::Table, "a.csv", file).expect("a table");
        (unmarked(&made.only()), made.made[0].is_partial)
    };
    let short = "번호,이름,주소\r\n1,김철수,서울시 강남구 역삼동\r\n2,이영희,부산시 해운대구\r\n";
    let long = short.repeat(2000);
    assert_eq!(read(short.as_bytes()), (short.to_owned(), false));
    assert_eq!(read(&korean(short)), (short.to_owned(), false));

    for text in [short, &*long] {
        // The last letter of the first address was cut in two, as a program does that counts bytes.
        let lost = "\u{fffd}";
        let wanted = text.replacen('동', lost, 1);
        let at = text.find('동').expect("it is there");
        for part in 1..3 {
            let mut file = text.as_bytes().to_vec();
            file.drain(at + part..at + 3);
            assert_eq!(read(&file), (wanted.clone(), true), "{part}");
        }
        let at = korean(&text[..at]).len();
        let mut file = korean(text);
        file.remove(at + 1);
        assert_eq!(read(&file), (wanted, true));
        // A byte that is no letter of any.
        let mut file = text.as_bytes().to_vec();
        file.insert(text.find("김").expect("it is there"), 0xff);
        assert_eq!(read(&file), (text.replacen('김', "\u{fffd}김", 1), true));
    }
    let made = ask(
        &What::Xlsx,
        Kind::Table,
        "a.csv",
        b"\xea\xb0\x80,\xeb\x82\x98,\xeb\x8b\xa4,\xeb\x9d\xbc,\xff\n",
    );
    assert!(made.expect("a table").made[0].is_partial);
}

#[test]
fn letters_of_other_languages_are_not_taken_for_korean_ones() {
    for (encoding, text) in [
        (
            encoding_rs::WINDOWS_1252,
            "Prénom,Âge,Été\r\nJosé,3,là-bas\r\nZoë,4,déjà vu\r\n",
        ),
        (
            encoding_rs::WINDOWS_1251,
            "Имя,Город\r\nИван,Москва\r\nОльга,Санкт-Петербург\r\n",
        ),
        (
            encoding_rs::SHIFT_JIS,
            "名前,住所\r\n山田太郎,東京都港区にあります\r\n",
        ),
        (
            encoding_rs::GBK,
            "姓名,地址\r\n张伟,北京市朝阳区的一条街\r\n李娜,上海市\r\n",
        ),
    ] {
        let file = encoding.encode(text).0;
        assert_eq!(csv("a.csv", &file), text, "{}", encoding.name());
    }
}

#[test]
fn what_separates_the_cells_is_told_by_what_they_hold() {
    assert_eq!(
        csv("a.csv", b"a;b;c\n1,5;2,5;3\n"),
        "a,b,c\r\n\"1,5\",\"2,5\",3\r\n"
    );
    assert_eq!(csv("a.csv", b"a\tb\nc, d\te\n"), "a,b\r\n\"c, d\",e\r\n");
    assert_eq!(csv("a.tsv", b"a, b\tc\n1\t2\n"), "\"a, b\",c\r\n1,2\r\n");
    assert_eq!(csv("a.csv", b"a|b\n1|2\n"), "a,b\r\n1,2\r\n");
    // What is in quotes does not count.
    assert_eq!(
        csv("a.csv", b"\"a;b;c\",1\n\"d;e;f\",2\n"),
        "a;b;c,1\r\nd;e;f,2\r\n"
    );
    // As many rows are alike with one as with the other: it is what the name says then.
    let mails = "Kim,a@x.kr;b@x.kr\nLee,c@x.kr;d@x.kr\nPark,e@x.kr;f@x.kr\n";
    assert_eq!(csv("a.csv", mails.as_bytes()), mails.replace('\n', "\r\n"));
    assert_eq!(csv("a.tsv", b"a;b\tc\nd;e\tf\n"), "a;b,c\r\nd;e,f\r\n");
    // What makes more columns of all rows is meant, unless it stands within numbers.
    assert_eq!(
        csv("a.csv", b"a, b;1;2\nc, d;3;4\n"),
        "\"a, b\",1,2\r\n\"c, d\",3,4\r\n"
    );
    assert_eq!(
        csv("a.csv", b"1,5;2,5\n3,5;4,5\n"),
        "\"1,5\",\"2,5\"\r\n\"3,5\",\"4,5\"\r\n"
    );
    // Nobody writes a tab into a cell.
    assert_eq!(
        csv("a.csv", b"a, b, c\t1\nd, e, f\t2\n"),
        "\"a, b, c\",1\r\n\"d, e, f\",2\r\n"
    );
    assert_eq!(csv("a.csv", b"sep=;\na;b\n"), "a,b\r\n");
    // One column has none.
    assert_eq!(csv("a.csv", b"name\nKim\nLee\n"), "name\r\nKim\r\nLee\r\n");
    assert_eq!(
        csv("a.csv", b"note\nhello; there\nno\nyes\n"),
        "note\r\nhello; there\r\nno\r\nyes\r\n"
    );
}

#[test]
fn quotes_hold_what_they_hold() {
    let file = b"\"a\nb\",\"say \"\"hi\"\"\"\r\n\"c\r\nd\", x \r\n,\"\"\r\n";
    assert_eq!(
        csv("a.csv", file),
        "\"a\nb\",\"say \"\"hi\"\"\"\r\n\"c\nd\", x \r\n,\r\n"
    );
    // One in the midst of a cell is a letter, and so is one that nothing ends.
    assert_eq!(
        csv("a.csv", b"5\" pipe,1\n6,2\n"),
        "\"5\"\" pipe\",1\r\n6,2\r\n"
    );
    assert_eq!(
        csv("a.csv", b"a,b\n\"c,d\ne,f\n"),
        "a,b\r\n\"\"\"c\",d\r\ne,f\r\n"
    );
    // Old Macs ended their lines so.
    assert_eq!(csv("a.csv", b"a,b\rc,d"), "a,b\r\nc,d\r\n");
    // Empty rows stay, but for the end of the last one.
    assert_eq!(csv("a.csv", b"a,b\n\nc\n"), "a,b\r\n\r\nc\r\n");
}

#[test]
fn what_is_no_table_is_refused() {
    let why = |file: &[u8]| ask(&What::Xlsx, Kind::Table, "a.csv", file).err();
    assert_eq!(why(b""), Some(NotMade::Nothing));
    assert_eq!(why(b"\xef\xbb\xbf\r\n \n"), Some(NotMade::Nothing));
    assert_eq!(
        why(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01"),
        Some(NotMade::Broken)
    );
    let why = ask(&What::Merged, Kind::Table, "a.csv", b"a,b").err();
    assert_eq!(why, Some(NotMade::Broken));
}

/// The sheet of the workbook that `table` becomes.
fn sheet(table: &str) -> String {
    let made = ask(&What::Xlsx, Kind::Table, "a.csv", table.as_bytes()).expect("a table");
    assert_eq!(made.names(), ["a.xlsx"]);
    part(&made.only(), "xl/worksheets/sheet1.xml")
}

/// What is in the cell `name` of `sheet`: `n 12` a number, `t 12` a text.
fn cell(sheet: &str, name: &str) -> String {
    let start = format!("<c r=\"{name}\"");
    let Some(at) = sheet.find(&start) else {
        return String::new();
    };
    let cell = &sheet[at..];
    let cell = &cell[..cell.find("</c>").expect("its end")];
    let (kind, tag) = if cell.contains("t=\"inlineStr\"") {
        ('t', "t")
    } else {
        ('n', "v")
    };
    let begin = cell.find(&format!("<{tag}")).expect("a value");
    let begin = begin + cell[begin..].find('>').expect("its end") + 1;
    let end = cell.rfind(&format!("</{tag}>")).expect("its end");
    format!("{kind} {}", &cell[begin..end])
}

#[test]
fn numbers_are_numbers_when_nothing_is_lost() {
    let numbers = [
        "0",
        "7",
        "-12",
        "3.25",
        "-0.5",
        "12345678901",
        "0.1",
        "1234567.891",
    ];
    let texts = [
        "007",
        "01012345678",
        "1234567890123456",
        "123456789012",
        "4111111111111111",
        "1e5",
        "1E400",
        "+5",
        "-",
        "-0",
        ".5",
        "5.",
        "1,234,56",
        "010-1234-5678",
        "2026-12-31",
        "12/31",
        "1:30",
        "50%",
        "NaN",
        "inf",
        "TRUE",
        "0x10",
        "0.1234567890123456",
        "１２",
        " 1",
        "=1+1",
        "=HYPERLINK(1)",
        "@SUM(1)",
        "+cmd",
        "-cmd|' /C calc'!A0",
    ];
    let quoted = |cell: &&str| format!("\"{cell}\"\n");
    let all: String = numbers.iter().chain(&texts).map(quoted).collect();
    let sheet = sheet(&all);
    assert!(!sheet.contains("<f"), "a formula");
    for (index, number) in numbers.iter().enumerate() {
        assert_eq!(
            cell(&sheet, &format!("A{}", index + 1)),
            format!("n {number}")
        );
    }
    for (index, text) in texts.iter().enumerate() {
        let name = format!("A{}", numbers.len() + index + 1);
        let text = text.replace('\'', "&apos;");
        let found = cell(&sheet, &name).replace("&#39;", "&apos;");
        assert_eq!(found.replace('\'', "&apos;"), format!("t {text}"));
    }
}

#[test]
fn numbers_look_as_they_did() {
    let table = "price,rate\n\"1,234\",1.50\n\"1,234,567.80\",2.00\n";
    let workbook = ask(&What::Xlsx, Kind::Table, "a.csv", table.as_bytes()).expect("a table");
    let workbook = workbook.only();
    let sheet = part(&workbook, "xl/worksheets/sheet1.xml");
    assert_eq!(cell(&sheet, "A2"), "n 1234");
    assert_eq!(cell(&sheet, "A3"), "n 1234567.80");
    // What it makes, it reads again.
    let back = ask(&What::Csv, Kind::Workbook, "a.xlsx", &workbook).expect("a workbook");
    let back = unmarked(&back.only());
    assert_eq!(
        back,
        "price,rate\r\n\"1,234\",1.50\r\n\"1,234,567.80\",2.00\r\n"
    );
}

#[test]
fn letters_that_mean_something_to_the_file_are_kept() {
    let table = "\"<a & b>\",\" two \",\"line\nline\",_x0041_,a\u{1}b,\"\"\"\"\n";
    let workbook = ask(&What::Xlsx, Kind::Table, "a.csv", table.as_bytes()).expect("a table");
    let back = ask(&What::Csv, Kind::Workbook, "a.xlsx", &workbook.only()).expect("a workbook");
    let back = unmarked(&back.only());
    assert_eq!(
        back,
        "<a & b>, two ,\"line\nline\",_x0041_,a\u{1}b,\"\"\"\"\r\n"
    );
}

#[test]
fn a_sheet_is_called_as_the_file_and_its_columns_fit() {
    let long = "아주 긴 이름의 파일입니다 [2026] 12월 31일까지 모은 것: 끝";
    let file = format!("{long}.csv").replace(':', "'");
    let table = "id,이름이 긴 열입니다\n1,가\n";
    let made = ask(&What::Xlsx, Kind::Table, &file, table.as_bytes()).expect("a table");
    let made = made.only();
    let book = part(&made, "xl/workbook.xml");
    let name = book.split("<sheet name=\"").nth(1).expect("a sheet");
    let name = &name[..name.find('"').expect("its end")];
    assert!(
        name.starts_with("아주 긴 이름의 파일입니다 _2026_"),
        "{name}"
    );
    assert!(name.encode_utf16().count() <= 31);
    let sheet = part(&made, "xl/worksheets/sheet1.xml");
    let widths: Vec<f64> = sheet
        .split(" width=\"")
        .skip(1)
        .map(|rest| {
            rest[..rest.find('"').expect("its end")]
                .parse()
                .expect("a number")
        })
        .collect();
    assert_eq!(widths.len(), 2);
    assert!(widths[0] < 12.0 && widths[1] > 18.0, "{widths:?}");
    // A name of nothing but signs is none.
    let made = ask(&What::Xlsx, Kind::Table, "'.csv", b"a")
        .expect("a table")
        .only();
    assert!(part(&made, "xl/workbook.xml").contains("name=\"Sheet1\""));
}

#[test]
fn a_table_is_no_larger_than_a_sheet() {
    let why = |file: &[u8]| ask(&What::Xlsx, Kind::Table, "a.csv", file).err();
    let row = |columns: usize| ",".repeat(columns - 1) + "a";
    assert_eq!(why(row(16_384).as_bytes()), None);
    assert_eq!(why(row(16_385).as_bytes()), Some(NotMade::TooLarge));
    assert_eq!(why("1\n".repeat(1_048_576).as_bytes()), None);
    assert_eq!(
        why("1\n".repeat(1_048_577).as_bytes()),
        Some(NotMade::TooLarge)
    );
    let cell = |letters: usize| "a".repeat(letters);
    assert_eq!(why(cell(32_767).as_bytes()), None);
    assert_eq!(why(cell(32_768).as_bytes()), Some(NotMade::TooLarge));
}

#[test]
fn a_task_ends_when_it_is_cancelled() {
    let mut table = String::new();
    for row in 0..200_000 {
        let _ = writeln!(table, "{row},a");
    }
    for what in [What::Csv, What::Xlsx] {
        for begin in [true, false] {
            let cancel = rf_vfs::CancelToken::new();
            if begin {
                cancel.cancel();
            }
            let sources: [(&str, &[u8]); 1] = [("a.csv", table.as_bytes())];
            let hear = |share: f32| {
                if share > 0.2 {
                    cancel.cancel();
                }
            };
            let make = crate::table::make;
            let made = trial::ask_until(make, &what, Kind::Table, &sources, None, &cancel, hear);
            assert_eq!(made.err(), Some(NotMade::Cancelled));
        }
    }
}
