//! Slides.

use super::*;

const MAIN: &str = "ppt/presentation.xml";

/// A deck of `slides`, and what `more` adds.
fn pptx(slides: &[&str], more: impl FnOnce(&mut Make)) -> Vec<u8> {
    let mut make = Make::new(MAIN);
    let mut list = String::new();
    for (index, slide) in slides.iter().enumerate() {
        // The last of them stands first in the file.
        let name = of(index + 1);
        let (number, name_in) = (256 + index, id(&name));
        let _ = write!(list, "<p:sldId id=\"{number}\" r:id=\"{name_in}\"/>");
        make.part(&name, slide);
    }
    for index in (1..=slides.len()).rev() {
        make.link(MAIN, "slide", &of(index));
    }
    make.part(
        MAIN,
        &format!("<p:presentation><p:sldIdLst>{list}</p:sldIdLst></p:presentation>"),
    );
    more(&mut make);
    make.done()
}

fn nothing(_: &mut Make) {}

fn of(number: usize) -> String {
    format!("ppt/slides/slide{number}.xml")
}

fn shape(looks: &str, kind: &str, text: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"a\" {looks}/><p:cNvSpPr/><p:nvPr>{kind}</p:nvPr>\
         </p:nvSpPr><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"
    )
}

fn slide(shapes: &str) -> String {
    format!("<p:sld><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>")
}

#[test]
fn the_words_of_slides_are_in_their_places() {
    let table = "<p:graphicFrame><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>이름</a:t></a:r></a:p>\
        </a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>반</a:t></a:r></a:p></a:txBody></a:tc></a:tr>\
        </a:tbl></p:graphicFrame>";
    let first = slide(&(shape("", "", "첫 줄</a:t></a:r><a:br/><a:r><a:t>다음") + table));
    let text = read(&pptx(
        &[&first, &slide(""), &slide(&shape("", "", "셋째"))],
        nothing,
    ));
    assert_eq!(
        all(&text),
        [
            (Place::Slide(1), false, "첫 줄\n다음\n이름\t반"),
            (Place::Slide(3), false, "셋째"),
        ]
    );
    assert_eq!((text.pages, &*text.pages_without_text), (3, &[2][..]));
}

#[test]
fn what_is_hidden_on_slides_is_a_piece_of_its_own() {
    let hidden = slide(&shape("", "", "숨긴 장")).replace("<p:sld>", "<p:sld show=\"0\">");
    let group = format!(
        "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"4\" hidden=\"1\"/></p:nvGrpSpPr>{}</p:grpSp>",
        shape("", "", "숨긴 묶음")
    );
    let shapes = shape("", "", "보임") + &shape("hidden=\"1\"", "", "숨긴 도형") + &group;
    let text = read(&pptx(&[&slide(&shapes), &hidden], nothing));
    assert_eq!(
        all(&text),
        [
            (Place::Slide(1), false, "보임"),
            (Place::Slide(1), true, "숨긴 도형\n숨긴 묶음"),
            (Place::Slide(2), true, "숨긴 장"),
        ]
    );
    // It has words, though nobody sees them.
    assert_eq!(text.pages_without_text, [0; 0]);
    assert!(text.leaves_out());
}

#[test]
fn the_words_of_notes_and_comments_of_slides_are_found() {
    let text = read(&pptx(&[&slide(&shape("", "", "장"))], |make| {
        let notes = shape("", "<p:ph type=\"body\"/>", "말할 것")
            + &shape("", "<p:ph type=\"sldNum\"/>", "1");
        make.link(&of(1), "notesSlide", "ppt/notesSlides/notesSlide1.xml")
            .part("ppt/notesSlides/notesSlide1.xml", &slide(&notes))
            .link(&of(1), "comments", "ppt/comments/comment1.xml")
            .part(
                "ppt/comments/comment1.xml",
                "<p:cmLst>\n <p:cm authorId=\"0\">\n  <p:pos/>\n  <p:text>옛 메모</p:text>\n </p:cm>\n</p:cmLst>",
            )
            .link(&of(1), "comments", "ppt/comments/modern.xml")
            .part(
                "ppt/comments/modern.xml",
                "<p188:cmLst><p188:cm><p188:txBody><a:p><a:r><a:t>새 메모</a:t></a:r></a:p></p188:txBody>\
                 </p188:cm></p188:cmLst>",
            )
            .link(&of(1), "slideLayout", "ppt/slideLayouts/slideLayout1.xml")
            .part(
                "ppt/slideLayouts/slideLayout1.xml",
                &slide(&(shape("", "<p:ph type=\"title\"/>", "제목을 입력하세요") + &shape("", "", "한빛초"))),
            )
            .link(
                "ppt/slideLayouts/slideLayout1.xml",
                "slideMaster",
                "ppt/slideMasters/slideMaster1.xml",
            )
            .part(
                "ppt/slideMasters/slideMaster1.xml",
                &slide(&shape("", "", "대외비")),
            )
            .part("ppt/charts/chart1.xml", "<c/>")
            .part("ppt/media/image1.png", "a");
        sign(make);
    }));
    assert_eq!(at(&text, &Place::Notes(1)), "말할 것");
    assert_eq!(
        sorted(&at(&text, &Place::Comment)),
        sorted("옛 메모\n새 메모")
    );
    assert_eq!(at(&text, &Place::HeadFoot), "대외비\n한빛초");
    assert_eq!(signed(&text), sorted(SIGNED));
    assert_eq!(seen(&text), "장\n대외비\n한빛초");
    assert_eq!((&*text.not_read, text.pictures), (&[Part::Chart][..], 1));
}

#[test]
fn a_slide_that_is_gone_is_told() {
    let mut make = Make::new(MAIN);
    make.part(
        MAIN,
        "<p:presentation><p:sldIdLst><p:sldId r:id=\"a\"/><p:sldId r:id=\"ppt_slides_slide2.xml\"/>\
         </p:sldIdLst></p:presentation>",
    )
    .link(MAIN, "slide", &of(2))
    .part(&of(2), &slide(&shape("", "", "둘째")));
    let text = read(&make.done());
    assert_eq!(all(&text), [(Place::Slide(2), false, "둘째")]);
    assert_eq!((text.pages, &*text.pages_without_text), (2, &[1][..]));
}

#[test]
fn slides_that_are_listed_again_in_sections_are_the_same_ones() {
    let plain = pptx(
        &[
            &slide(&shape("", "", "첫째")),
            &slide(&shape("", "", "둘째")),
        ],
        nothing,
    );
    let sections = "</p:sldIdLst><p:extLst><p:ext uri=\"{521415D9}\"><p14:sectionLst>\
        <p14:section name=\"처음\"><p14:sldIdLst><p14:sldId id=\"256\"/><p14:sldId id=\"257\"/>\
        </p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst>";
    let text = read(&changed(&plain, |name, text| match name {
        MAIN => text.replace("</p:sldIdLst>", sections),
        _ => text,
    }));
    assert_eq!(seen(&text), "첫째\n둘째");
    assert_eq!((text.pages, &*text.pages_without_text), (2, &[][..]));
}

#[test]
fn a_slide_is_found_whatever_the_prefix_of_its_link_is() {
    let plain = pptx(&[&slide(&shape("", "", "첫째"))], nothing);
    let text = read(&changed(&plain, |name, text| match name {
        MAIN => text.replace("r:id=", "x:id="),
        _ => text,
    }));
    assert_eq!(all(&text), [(Place::Slide(1), false, "첫째")]);
    assert_eq!((text.pages, &*text.pages_without_text), (1, &[][..]));
}
