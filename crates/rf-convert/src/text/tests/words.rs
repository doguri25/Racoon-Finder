//! Word documents.

use super::*;

const MAIN: &str = "word/document.xml";

/// A document of `body`, and what `more` adds.
fn docx(body: &str, more: impl FnOnce(&mut Make)) -> Vec<u8> {
    let mut make = Make::new(MAIN);
    make.part(
        MAIN,
        &format!("<w:document><w:body>{body}</w:body></w:document>"),
    );
    more(&mut make);
    make.done()
}

fn nothing(_: &mut Make) {}

/// A paragraph that says `text`, whose words look as `looks` says.
fn paragraph(looks: &str, text: &str) -> String {
    format!("<w:p><w:r><w:rPr>{looks}</w:rPr><w:t>{text}</w:t></w:r></w:p>")
}

#[test]
fn the_words_of_a_word_document_are_in_their_places() {
    let body = "<w:p><w:r><w:t>첫 </w:t></w:r><w:r><w:t xml:space=\"preserve\">줄 &amp; &#54620;글</w:t>\
        <w:tab/><w:t>끝</w:t><w:br/><w:t>다음</w:t></w:r></w:p>\
        <w:p><w:pPr><w:tabs><w:tab w:val=\"left\"/></w:tabs></w:pPr></w:p>\
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>이름</w:t></w:r></w:p></w:tc>\
        <w:tc><w:p><w:r><w:t>낸 돈</w:t></w:r></w:p></w:tc></w:tr>\
        <w:tr><w:tc><w:p/></w:tc><w:tc><w:p><w:r><w:t>3,000</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>틀 안</w:t></w:r></w:p>\
        <w:p><w:r><w:t>둘째</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>끝</w:t></w:r></w:p>";
    let text = read(&docx(body, nothing));
    let want = "첫 줄 & 한글\t끝\n다음\n\n이름\t낸 돈\n\t3,000\n틀 안\n둘째\n끝";
    assert_eq!(all(&text), [(Place::Body, false, want)]);
    assert!(!text.is_cut && !text.leaves_out() && !text.is_unreadable);
    assert_eq!((text.pages, text.pictures), (0, 0));
    assert_eq!(text.not_read, []);
}

#[test]
fn words_in_boxes_come_after_their_paragraph_and_once() {
    let boxed = |text: &str| {
        format!("<w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent>")
    };
    let body = format!(
        "<w:p><w:r><w:t>앞</w:t></w:r><w:r><mc:AlternateContent><mc:Choice><w:drawing><wp:anchor>\
         <wp:docPr id=\"1\" name=\"a\"/><wps:txbx>{}</wps:txbx></wp:anchor></w:drawing></mc:Choice>\
         <mc:Fallback><w:pict><v:shape><v:textbox>{}</v:textbox></v:shape></w:pict></mc:Fallback>\
         </mc:AlternateContent></w:r><w:r><w:t>뒤</w:t></w:r></w:p>{}",
        boxed("상자"),
        boxed("상자"),
        paragraph("", "다음")
    );
    let text = read(&docx(&body, nothing));
    assert_eq!(all(&text), [(Place::Body, false, "앞뒤\n상자\n다음")]);
}

#[test]
fn a_box_with_too_much_is_cut() {
    let boxed = paragraph("", "가나다라마바사").repeat(100);
    let body = format!(
        "<w:p><w:r><w:t>앞</w:t></w:r><w:r><w:pict><w:txbxContent>{boxed}</w:txbxContent></w:pict></w:r></w:p>{}",
        paragraph("", "뒤")
    );
    let text = of_document(docx(&body, nothing), true, 30, &CancelToken::new()).expect("text");
    assert!(text.is_cut);
    assert!(
        seen(&text).starts_with("앞\n가나다라마바사\n가나"),
        "{text:?}"
    );
    assert_eq!(seen(&text).chars().count(), 30);
}

#[test]
fn a_hidden_word_is_a_piece_of_its_own() {
    let styles = "<w:styles><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"a\"/>\
        <w:style w:type=\"paragraph\" w:styleId=\"Base\"><w:rPr><w:vanish/></w:rPr></w:style>\
        <w:style w:type=\"paragraph\" w:styleId=\"Own\"><w:basedOn w:val=\"Base\"/></w:style>\
        <w:style w:type=\"character\" w:styleId=\"Word\"><w:rPr><w:vanish/></w:rPr></w:style>\
        <w:style w:type=\"character\" w:styleId=\"Open\"><w:rPr><w:vanish w:val=\"0\"/></w:rPr></w:style>\
        </w:styles>";
    let in_style = |style: &str, looks: &str, text: &str| {
        format!(
            "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr><w:r><w:rPr>{looks}</w:rPr>\
             <w:t>{text}</w:t></w:r></w:p>"
        )
    };
    let body = [
        paragraph("", "보임 1"),
        paragraph("<w:vanish/>", "숨김 1"),
        paragraph("<w:vanish w:val=\"false\"/>", "보임 2"),
        paragraph("<w:rStyle w:val=\"Word\"/>", "숨김 2"),
        in_style("Own", "", "숨김 3"),
        // Words of their own look that is hidden too stand out, and are shown.
        in_style("Own", "<w:rStyle w:val=\"Word\"/>", "보임 3"),
        in_style("Own", "<w:vanish w:val=\"0\"/>", "보임 4"),
        // Only the end of the paragraph is hidden.
        "<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr><w:r><w:t>보임 5</w:t></w:r></w:p>".to_owned(),
        // How it was before.
        paragraph(
            "<w:rPrChange><w:rPr><w:vanish/></w:rPr></w:rPrChange>",
            "보임 6",
        ),
        "<w:p><w:r><w:drawing><wp:inline><wp:docPr id=\"3\" hidden=\"1\"/><w:txbxContent><w:p><w:r>\
         <w:t>숨김 4</w:t></w:r></w:p></w:txbxContent></wp:inline></w:drawing></w:r></w:p>"
            .to_owned(),
        "<w:p><w:r><w:pict><v:shape style=\"width:1pt; visibility: hidden\"><w:txbxContent><w:p><w:r>\
         <w:t>숨김 5</w:t></w:r></w:p></w:txbxContent></v:shape></w:pict></w:r></w:p>"
            .to_owned(),
    ];
    let text = read(&docx(&body.concat(), |make| {
        make.link(MAIN, "styles", "word/styles.xml")
            .part("word/styles.xml", styles);
    }));
    assert_eq!(
        all(&text),
        [
            (
                Place::Body,
                false,
                "보임 1\n보임 2\n보임 3\n보임 4\n보임 5\n보임 6"
            ),
            (
                Place::HiddenText,
                true,
                "숨김 1\n숨김 2\n숨김 3\n숨김 4\n숨김 5"
            ),
        ]
    );
    assert!(text.leaves_out());
}

#[test]
fn deleted_words_are_not_seen() {
    let body = "<w:p><w:r><w:t>남은 </w:t></w:r><w:del w:author=\"a\"><w:r><w:delText>지운 글</w:delText>\
        </w:r></w:del><w:ins><w:r><w:t>더한 글</w:t></w:r></w:ins></w:p>\
        <w:p><w:moveFrom><w:r><w:t>옮긴 글</w:t></w:r></w:moveFrom></w:p>\
        <w:p><w:pPr><w:rPr><w:del/></w:rPr></w:pPr><w:moveTo><w:r><w:t>옮긴 곳</w:t></w:r></w:moveTo></w:p>";
    let text = read(&docx(body, nothing));
    assert_eq!(
        all(&text),
        [
            (Place::Body, false, "남은 더한 글\n옮긴 곳"),
            (Place::Deleted, true, "지운 글\n옮긴 글"),
        ]
    );
    assert!(text.leaves_out());
}

/// A document with everything around its text.
fn with_margins() -> Vec<u8> {
    docx(&paragraph("", "본문"), |make| {
        for (kind, name, text) in [
            ("header", "word/header1.xml", "머리글"),
            ("footer", "word/footer1.xml", "바닥글"),
            ("footnotes", "word/footnotes.xml", "각주"),
            ("endnotes", "word/endnotes.xml", "미주"),
            ("comments", "word/comments.xml", "메모"),
        ] {
            let part = format!("<w:a><w:b>{}</w:b></w:a>", paragraph("", text));
            make.link(MAIN, kind, name).part(name, &part);
        }
        sign(make);
    })
}

#[test]
fn the_words_of_margins_and_comments_of_a_word_document_are_found() {
    let text = read(&with_margins());
    let heads = at(&text, &Place::HeadFoot);
    assert_eq!(sorted(&heads), sorted("머리글\n바닥글\n각주\n미주"));
    assert_eq!(at(&text, &Place::Comment), "메모");
    assert_eq!(signed(&text), sorted(SIGNED));
    assert_eq!(text.not_read, []);
}

#[test]
fn margins_do_not_go_to_the_service() {
    let text = read(&with_margins());
    let seen = seen(&text);
    for word in ["본문", "머리글", "바닥글", "각주"] {
        assert!(seen.contains(word), "{word}");
    }
    for word in ["메모", "김하늘", "이솔", "한빛초"] {
        assert!(!seen.contains(word), "{word}");
    }
}

#[test]
fn what_is_not_read_of_a_word_document_is_named() {
    let text = read(&docx(&paragraph("", "본문"), |make| {
        make.part("word/embeddings/oleObject1.bin", "a")
            .part("word/charts/chart1.xml", "<c/>")
            .part("word/charts/style1.xml", "<c/>")
            .part("word/media/image1.png", "a")
            .part("word/media/image2.EMF", "a")
            .part("word/media/song.mp3", "a");
    }));
    assert_eq!(text.not_read, [Part::Embedded, Part::Chart]);
    assert_eq!(text.pictures, 2);

    // What belongs to it and is damaged or gone does not take the text with it.
    let text = read(&docx(&paragraph("", "본문"), |make| {
        make.link(MAIN, "header", "word/header1.xml")
            .part("word/header1.xml", "<w:hdr><w:p><w:r><w:t>머리")
            .link(MAIN, "comments", "word/comments.xml");
    }));
    assert_eq!(all(&text), [(Place::Body, false, "본문")]);
    assert_eq!(text.not_read, [Part::HeadsAndNotes]);
}

#[test]
fn a_diagram_says_what_is_in_it() {
    let text = read(&docx(&paragraph("", "본문"), |make| {
        make.link(MAIN, "diagramData", "word/diagrams/data1.xml")
            .part(
                "word/diagrams/data1.xml",
                "<dgm:dataModel><dgm:pt><dgm:t><a:p><a:r><a:t>교장</a:t></a:r></a:p></dgm:t></dgm:pt>\
                 <dgm:pt><dgm:t><a:p><a:r><a:t>교감</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:dataModel>",
            );
    }));
    assert_eq!(seen(&text), "본문\n교장\n교감");
}
