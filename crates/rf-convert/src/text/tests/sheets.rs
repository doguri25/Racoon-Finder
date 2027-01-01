//! Workbooks.

use super::*;

const MAIN: &str = "xl/workbook.xml";

fn of(number: usize) -> String {
    format!("xl/worksheets/sheet{number}.xml")
}

/// A workbook of `sheets`, each with its name, what its entry says besides, and what is in it. `more` adds
/// other parts.
fn xlsx(sheets: &[(&str, &str, &str)], more: impl FnOnce(&mut Make)) -> Vec<u8> {
    let mut make = Make::new(MAIN);
    let mut list = String::new();
    for (index, (name, state, inside)) in sheets.iter().enumerate() {
        let part = of(index + 1);
        let id = id(&part);
        let _ = write!(
            list,
            "<sheet name=\"{name}\" sheetId=\"{index}\" {state} r:id=\"{id}\"/>"
        );
        make.link(MAIN, "worksheet", &part)
            .part(&part, &format!("<worksheet>{inside}</worksheet>"));
    }
    make.part(
        MAIN,
        &format!("<workbook><sheets>{list}</sheets></workbook>"),
    );
    // The looks that cells may have, by their number.
    make.link(MAIN, "styles", "xl/styles.xml").part(
        "xl/styles.xml",
        "<styleSheet><numFmts><numFmt numFmtId=\"200\" formatCode=\"00000000000\"/>\
         <numFmt numFmtId=\"201\" formatCode=\";;;\"/></numFmts><cellXfs>\
         <xf numFmtId=\"0\"/><xf numFmtId=\"200\"/><xf numFmtId=\"3\"/><xf numFmtId=\"14\"/>\
         <xf numFmtId=\"201\"/></cellXfs></styleSheet>",
    );
    more(&mut make);
    make.done()
}

fn nothing(_: &mut Make) {}

/// A sheet whose rows are `rows`.
fn rows(rows: &str) -> String {
    format!("<sheetData>{rows}</sheetData>")
}

/// The cell `at`, which says `text`.
fn cell(at: &str, text: &str) -> String {
    format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{text}</t></is></c>")
}

fn sheet(name: &str) -> Place {
    Place::Sheet(name.to_owned())
}

fn values(name: &str) -> Place {
    Place::Values(name.to_owned())
}

#[test]
fn the_words_of_each_sheet_are_in_their_place() {
    let one = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "하나")));
    let two = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "둘")));
    let file = xlsx(
        &[
            ("첫 반", "", &one),
            ("빈 반", "", "<sheetData/>"),
            ("둘째 반", "", &two),
        ],
        nothing,
    );
    let text = read(&file);
    assert_eq!(
        all(&text),
        [
            (sheet("첫 반"), false, "하나"),
            (sheet("둘째 반"), false, "둘"),
        ]
    );
    assert_eq!((text.pages, text.is_cut), (0, false));
    assert_eq!(text.not_read, []);
}

#[test]
fn cells_and_rows_are_parted() {
    let inside = [
        format!(
            "<row r=\"1\">{}{}</row>",
            cell("A1", "이름"),
            cell("B1", "반")
        ),
        "<row r=\"2\"/>".to_owned(),
        // The cell of two lines is one cell.
        format!(
            "<row r=\"3\">{}{}</row>",
            cell("B3", "위\n아래\t끝"),
            cell("D3", "4")
        ),
        // No row and no cell has to say where it is.
        "<row><c><v>5</v></c><c/><c><v>7</v></c><c/></row>".to_owned(),
    ];
    let text = read(&xlsx(&[("a", "", &rows(&inside.concat()))], nothing));
    let want = "이름\t반\n\n\t위 아래 끝\t\t4\n5\t\t7";
    assert_eq!(all(&text), [(sheet("a"), false, want)]);

    // Far from the others.
    let far = format!(
        "<row r=\"1\">{}</row><row r=\"1048576\">{}</row>",
        cell("A1", "가"),
        cell("XFD1048576", "나")
    );
    let text = read(&xlsx(&[("a", "", &rows(&far))], nothing));
    let text = seen(&text);
    assert!(text.starts_with("가\n") && text.ends_with("\t나"));
    assert!(text.len() < 5000, "{}", text.len());
}

#[test]
fn a_number_is_as_shown_and_as_kept() {
    let inside = format!(
        "<row r=\"1\">{}{}{}</row><row r=\"2\">{}</row><row r=\"3\">{}{}{}{}</row>",
        cell("A1", "전화"),
        cell("B1", "돈"),
        cell("C1", "날"),
        cell("A2", "-"),
        "<c r=\"A3\" s=\"1\"><v>1012345678</v></c>",
        "<c r=\"B3\" s=\"2\"><v>12345</v></c>",
        "<c r=\"C3\" s=\"3\"><v>45000</v></c>",
        "<c r=\"D3\"><v>7</v></c>",
    );
    let text = read(&xlsx(&[("a", "", &rows(&inside))], nothing));
    let shown = at(&text, &sheet("a"));
    let last: Vec<&str> = shown.lines().nth(2).expect("a row").split('\t').collect();
    assert_eq!((last[0], last[1], last[3]), ("01012345678", "12,345", "7"));
    assert_eq!(
        all(&text)[1],
        // In the same cells of the same row. The day is as it is shown only.
        (values("a"), true, "\n\n1012345678\t12345")
    );
    assert!(!text.leaves_out());
}

#[test]
fn what_is_hidden_in_a_workbook_is_a_piece_of_its_own() {
    let row = |number: usize, looks: &str, cells: &[&str]| {
        let cells = cells.iter().enumerate().map(|(column, text)| {
            let letter = ["A", "B", "C", "D", "E"][column];
            cell(&format!("{letter}{number}"), text)
        });
        format!(
            "<row r=\"{number}\" {looks}>{}</row>",
            cells.collect::<String>()
        )
    };
    let inside = [
        "<cols><col min=\"2\" max=\"2\" hidden=\"1\"/><col min=\"3\" max=\"3\" width=\"9\"/>\
         <col min=\"4\" max=\"4\" width=\"0\"/></cols><sheetData>"
            .to_owned(),
        row(1, "", &["이름", "번호", "반", "집", "끝"]),
        row(2, "hidden=\"1\"", &["가", "나", "다"]),
        row(3, "ht=\"0\" customHeight=\"1\"", &["라"]),
        row(4, "", &["마"]),
        "</sheetData>".to_owned(),
    ];
    let inside = inside.concat();
    let out = rows(&row(1, "", &["숨긴 반"]));
    let file = xlsx(
        &[
            ("a", "", &inside),
            ("b", "state=\"hidden\"", &out),
            ("c", "state=\"veryHidden\"", &out),
        ],
        nothing,
    );
    let text = read(&file);
    assert_eq!(
        all(&text),
        [
            (sheet("a"), false, "이름\t\t반\t\t끝\n\n\n마"),
            // Where they are in the sheet too.
            (sheet("a"), true, "\t번호\t\t집\n가\t나\t다\n라"),
            (sheet("b"), true, "숨긴 반"),
            (sheet("c"), true, "숨긴 반"),
        ]
    );
    assert!(text.leaves_out());
}

#[test]
fn what_a_format_hides_is_hidden() {
    let inside = rows(
        "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\" s=\"4\"><v>23</v></c>\
         <c r=\"C1\" s=\"4\" t=\"str\"><v>글</v></c><c r=\"D1\" s=\"4\"><v>0</v></c></row>",
    );
    let text = read(&xlsx(&[("a", "", &inside)], nothing));
    assert_eq!(
        all(&text)[..2],
        [(sheet("a"), false, "1"), (sheet("a"), true, "\t23\t글")]
    );
    assert!(text.leaves_out());
}

#[test]
fn a_formula_that_was_never_worked_out_is_told() {
    let inside =
        rows("<row r=\"1\"><c r=\"A1\"><f>B1&amp;\"님\"</f></c><c r=\"B1\"><v>3</v></c></row>");
    let text = read(&xlsx(&[("a", "", &inside)], nothing));
    assert_eq!(seen(&text), "=B1&\"님\"\t3");
}

#[test]
fn words_over_the_cells_are_found() {
    let shape = |looks: &str, text: &str| {
        format!(
            "<xdr:sp><xdr:nvSpPr><xdr:cNvPr id=\"2\" name=\"a\" {looks}/></xdr:nvSpPr><xdr:txBody><a:p><a:r>\
             <a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp>"
        )
    };
    let inside = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "칸")));
    let file = xlsx(&[("a", "", &inside)], |make| {
        make.link(&of(1), "drawing", "xl/drawings/drawing1.xml")
            .part(
                "xl/drawings/drawing1.xml",
                &format!(
                    "<xdr:wsDr>{}{}</xdr:wsDr>",
                    shape("", "상자"),
                    shape("hidden=\"1\"", "숨긴 상자")
                ),
            );
    });
    assert_eq!(
        all(&read(&file)),
        [
            (sheet("a"), false, "칸"),
            (sheet("a"), false, "상자"),
            (sheet("a"), true, "숨긴 상자"),
        ]
    );
}

#[test]
fn the_words_of_margins_comments_and_pivots_of_a_workbook_are_found() {
    let inside = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "칸")))
        + "<headerFooter><oddHeader>&amp;L&amp;\"굴림,굵게\"&amp;12왼쪽&amp;C&amp;K01+000가운데 R&amp;&amp;D&amp;R\
           &amp;P</oddHeader><oddFooter>&amp;C 바닥글 </oddFooter></headerFooter>";
    let file = xlsx(&[("a", "", &inside)], |make| {
        make.link(&of(1), "comments", "xl/comments1.xml")
            .part(
                "xl/comments1.xml",
                "<comments><authors><author>박바다</author></authors><commentList>\
                 <comment ref=\"A1\" authorId=\"0\"><text><r><t>메모 </t></r><r><t>하나</t></r></text></comment>\
                 <comment ref=\"A2\"><text><t>메모 둘</t></text></comment></commentList></comments>",
            )
            .link(&of(1), "threadedComment", "xl/threadedComments/threadedComment1.xml")
            .part(
                "xl/threadedComments/threadedComment1.xml",
                "<ThreadedComments>\n<threadedComment ref=\"A1\"><text>이어진 메모</text></threadedComment>\n\
                 </ThreadedComments>",
            )
            .link(MAIN, "pivotCacheDefinition", "xl/pivotCache/pivotCacheDefinition1.xml")
            .part(
                "xl/pivotCache/pivotCacheDefinition1.xml",
                "<pivotCacheDefinition><cacheFields count=\"2\"><cacheField name=\"이름\"><sharedItems>\
                 <s v=\"최산\"/><s v=\"정강\"/></sharedItems></cacheField><cacheField name=\"돈\">\
                 <sharedItems/></cacheField></cacheFields></pivotCacheDefinition>",
            )
            .link(
                "xl/pivotCache/pivotCacheDefinition1.xml",
                "pivotCacheRecords",
                "xl/pivotCache/pivotCacheRecords1.xml",
            )
            .part(
                "xl/pivotCache/pivotCacheRecords1.xml",
                "<pivotCacheRecords><r><x v=\"0\"/><n v=\"3000\"/></r><r><x v=\"1\"/><s v=\"안 냄\"/></r>\
                 </pivotCacheRecords>",
            );
        sign(make);
    });
    let text = read(&file);
    assert_eq!(at(&text, &Place::HeadFoot), "왼쪽\n가운데 R&D\n바닥글");
    assert_eq!(
        at(&text, &Place::Comment),
        "메모 하나\n메모 둘\n이어진 메모"
    );
    let kept = at(&text, &Place::HiddenText);
    for word in ["이름", "최산", "정강", "돈", "3000", "안 냄"] {
        assert!(kept.contains(word), "{word}: {kept}");
    }
    assert_eq!(signed(&text), sorted(SIGNED));
    assert_eq!(text.not_read, []);
    let seen = seen(&text);
    for word in ["메모", "최산", "3000", "김하늘"] {
        assert!(!seen.contains(word), "{word}");
    }
}

#[test]
fn what_is_not_read_of_a_workbook_is_named() {
    let inside = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "칸")));
    let file = xlsx(&[("a", "", &inside)], |make| {
        make.part("xl/embeddings/oleObject1.bin", "a")
            .part("xl/charts/chart1.xml", "<c/>")
            .part("xl/externalLinks/externalLink1.xml", "<c/>")
            .part("xl/media/image1.jpeg", "a");
    });
    let text = read(&file);
    let mut not_read = text.not_read.clone();
    not_read.sort_by_key(|part| format!("{part:?}"));
    assert_eq!(not_read, [Part::Chart, Part::Embedded, Part::LinkedCells]);
    assert_eq!(text.pictures, 1);
}

#[test]
fn a_sheet_that_is_damaged_does_not_take_the_others_with_it() {
    let good = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "멀쩡")));
    let bad =
        "<sheetData><row r=\"1\"><c r=\"A1\"><v>12</v></c></row><row r=\"2\"><c r=\"A2\"><v>34</c>";
    let text = read(&xlsx(&[("a", "", bad), ("b", "", &good)], nothing));
    assert_eq!(at(&text, &sheet("b")), "멀쩡");
    assert!(text.is_cut);
    assert_eq!(refused(&xlsx(&[("a", "", bad)], nothing)), NoText::Damaged);
}

#[test]
fn the_cells_of_a_sheet_of_old_macros_are_found() {
    let inside = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "칸")));
    let plain = xlsx(&[("a", "", &inside)], |make| {
        make.link(MAIN, "xlMacrosheet", "xl/macrosheets/sheet1.xml")
            .part(
                "xl/macrosheets/sheet1.xml",
                &format!(
                    "<xm:macrosheet>{}</xm:macrosheet>",
                    rows(&format!("<row r=\"1\">{}</row>", cell("A1", "숨긴 번호")))
                ),
            );
    });
    let listed = format!(
        "<sheet name=\"m\" sheetId=\"9\" state=\"veryHidden\" r:id=\"{}\"/></sheets>",
        id("xl/macrosheets/sheet1.xml")
    );
    let text = read(&changed(&plain, |name, text| match name {
        MAIN => text.replace("</sheets>", &listed),
        _ => text,
    }));
    assert_eq!(
        all(&text),
        [(sheet("a"), false, "칸"), (sheet("m"), true, "숨긴 번호"),]
    );
    assert!(!text.is_cut);
}

#[test]
fn a_sheet_without_cells_that_is_not_read_is_told_unless_it_is_a_chart() {
    let inside = rows(&format!("<row r=\"1\">{}</row>", cell("A1", "칸")));
    let is_cut = |kind: &str| {
        let plain = xlsx(&[("a", "", &inside)], |make| {
            make.link(MAIN, kind, "xl/others/sheet1.xml")
                .part("xl/others/sheet1.xml", "<other/>");
        });
        let listed = format!(
            "<sheet name=\"o\" sheetId=\"9\" r:id=\"{}\"/></sheets>",
            id("xl/others/sheet1.xml")
        );
        let text = read(&changed(&plain, |name, text| match name {
            MAIN => text.replace("</sheets>", &listed),
            _ => text,
        }));
        assert_eq!(seen(&text), "칸");
        text.is_cut
    };
    assert!(!is_cut("chartsheet"));
    assert!(is_cut("dialogsheet"));
}

#[test]
fn a_cell_whose_shared_text_is_gone_is_told() {
    let inside =
        rows("<row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c></row>");
    let with = |texts: &str| {
        read(&xlsx(&[("a", "", &inside)], |make| {
            make.link(MAIN, "sharedStrings", "xl/sharedStrings.xml")
                .part("xl/sharedStrings.xml", &format!("<sst>{texts}</sst>"));
        }))
    };
    let whole = with("<si><t>하나</t></si><si><t>둘</t></si>");
    assert_eq!((&*seen(&whole), whole.is_cut), ("하나\t둘", false));
    let empty = with("<si><t>하나</t></si><si/>");
    assert_eq!((&*seen(&empty), empty.is_cut), ("하나", false));
    let gone = with("<si><t>하나</t></si>");
    assert_eq!((&*seen(&gone), gone.is_cut), ("하나", true));
}
