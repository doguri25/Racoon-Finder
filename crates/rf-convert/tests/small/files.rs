//! Small documents for the tests, made of as little as the programs need that read them.

#![allow(dead_code, reason = "no test needs all of it")]

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use rhwp::DocumentCore;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// A zip of `files`, each with its name and what is in it.
pub fn packed(files: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        archive
            .start_file(*name, SimpleFileOptions::default())
            .expect("begun");
        archive.write_all(text.as_bytes()).expect("written");
    }
    archive.finish().expect("packed").into_inner()
}

/// An HWP file with `pages`, a line on each.
pub fn hwp(pages: &[&str], password: Option<&str>) -> Vec<u8> {
    let document = written(pages);
    match password {
        Some(password) => document.export_hwp_with_adapter_with_password(password.as_bytes()),
        None => document.export_hwp_with_adapter(),
    }
    .expect("saved")
}

/// The same as an HWPX file.
pub fn hwpx(pages: &[&str]) -> Vec<u8> {
    written(pages).export_hwpx_native().expect("saved")
}

/// An HWPX file with one page and a picture on it, `picture`, whose name ends in `end`.
pub fn hwpx_with(picture: &str, end: &str) -> Vec<u8> {
    let mut document = written(&["a"]);
    let (side, pixels) = (15_000, 200);
    let made = document.insert_picture_native(
        0,
        0,
        0,
        &[],
        picture.as_bytes(),
        side,
        side,
        pixels,
        pixels,
        end,
        "",
        None,
        None,
    );
    made.expect("put there");
    document.export_hwpx_native().expect("saved")
}

fn written(pages: &[&str]) -> DocumentCore {
    let mut document = DocumentCore::new_empty();
    document.create_blank_document_native().expect("made");
    for (at, line) in pages.iter().enumerate() {
        document
            .insert_text_native(0, at, 0, line)
            .expect("written");
        if at + 1 < pages.len() {
            let end = line.chars().count();
            document
                .insert_page_break_native(0, at, end)
                .expect("parted");
        }
    }
    document
}

/// A DOCX file with one line.
pub fn docx(line: &str) -> Vec<u8> {
    let main = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:document xmlns:w=\"{main}\"><w:body><w:p><w:r>\
         <w:t>{line}</w:t></w:r></w:p></w:body></w:document>"
    );
    packed(&[
        (
            "[Content_Types].xml",
            &types("/word/document.xml", "wordprocessingml.document"),
        ),
        (
            "_rels/.rels",
            &points("officeDocument", "word/document.xml"),
        ),
        ("word/document.xml", &document),
    ])
}

/// A PPTX file with one slide and one line on it.
pub fn pptx(line: &str) -> Vec<u8> {
    slides(&[&slide(line, "")])
}

/// A slide with one line on it. `more` is what it says of itself.
pub fn slide(line: &str, more: &str) -> String {
    format!(
        "<p:sld {} {more}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/>\
         <p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"a\"/>\
         <p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"900000\" y=\"900000\"/>\
         <a:ext cx=\"6000000\" cy=\"900000\"/></a:xfrm><a:prstGeom prst=\"rect\"/></p:spPr>\
         <p:txBody><a:bodyPr/><a:p><a:r><a:rPr sz=\"3200\"/><a:t>{line}</a:t></a:r></a:p></p:txBody>\
         </p:sp></p:spTree></p:cSld></p:sld>",
        spaces()
    )
}

/// What the parts of a PPTX file say of their names.
fn spaces() -> String {
    let main = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let drawing = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let relations = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    format!("xmlns:p=\"{main}\" xmlns:a=\"{drawing}\" xmlns:r=\"{relations}\"")
}

/// A PPTX file of `slides`. One that is empty is not there, though the file says that it is.
pub fn slides(slides: &[&str]) -> Vec<u8> {
    deck(slides, "")
}

/// A PPTX file of `slides` that are all in one section, which names them once more.
pub fn sectioned(slides: &[&str]) -> Vec<u8> {
    let main = "http://schemas.microsoft.com/office/powerpoint/2010/main";
    let mut named = String::new();
    for index in 0..slides.len() {
        let _ = write!(named, "<p14:sldId id=\"{}\"/>", 256 + index);
    }
    let sections = format!(
        "<p:extLst><p:ext uri=\"{{521415D9-36F7-43E2-AB2F-B90AF26B5E84}}\">\
         <p14:sectionLst xmlns:p14=\"{main}\"><p14:section name=\"a\" id=\"{{0}}\">\
         <p14:sldIdLst>{named}</p14:sldIdLst></p14:section></p14:sectionLst></p:ext></p:extLst>"
    );
    deck(slides, &sections)
}

/// A PPTX file of `slides`, whose list of them has `more` behind it.
fn deck(slides: &[&str], more: &str) -> Vec<u8> {
    let (mut list, mut links) = (String::new(), String::new());
    let mut parts = Vec::new();
    for (index, slide) in slides.iter().enumerate() {
        let name = format!("slides/slide{index}.xml");
        let _ = write!(
            list,
            "<p:sldId id=\"{}\" r:id=\"rId{index}\"/>",
            256 + index
        );
        links.push_str(&point(index, "slide", &name));
        if !slide.is_empty() {
            parts.push((format!("ppt/{name}"), (*slide).to_owned()));
        }
    }
    let presentation = format!(
        "<p:presentation {}><p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx=\"9144000\" cy=\"6858000\"/>\
         {more}</p:presentation>",
        spaces()
    );
    let types = types("/ppt/presentation.xml", "presentationml.presentation");
    let (link, links) = (
        points("officeDocument", "ppt/presentation.xml"),
        pointed(&links),
    );
    let mut all = vec![
        ("[Content_Types].xml", types.as_str()),
        ("_rels/.rels", &link),
        ("ppt/_rels/presentation.xml.rels", &links),
        ("ppt/presentation.xml", &presentation),
    ];
    all.extend(parts.iter().map(|(name, text)| (&**name, &**text)));
    packed(&all)
}

/// An XLSX file with one sheet, and `number` in its first cell.
pub fn xlsx(number: &str) -> Vec<u8> {
    xlsx_with(&format!("<c r=\"A1\"><v>{number}</v></c>"), "")
}

/// An XLSX file with one sheet, and `cells` in its first row. `more` is said behind its rows.
pub fn xlsx_with(cells: &str, more: &str) -> Vec<u8> {
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let relations = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    packed(&[
        (
            "[Content_Types].xml",
            &types("/xl/workbook.xml", "spreadsheetml.sheet"),
        ),
        ("_rels/.rels", &points("officeDocument", "xl/workbook.xml")),
        (
            "xl/_rels/workbook.xml.rels",
            &points("worksheet", "worksheets/sheet1.xml"),
        ),
        (
            "xl/workbook.xml",
            &format!(
                "<workbook xmlns=\"{main}\" xmlns:r=\"{relations}\"><sheets>\
                 <sheet name=\"A\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            &format!(
                "<worksheet xmlns=\"{main}\"><sheetData><row r=\"1\">{cells}</row></sheetData>\
                 {more}</worksheet>"
            ),
        ),
    ])
}

fn types(part: &str, kind: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"{part}\" ContentType=\"application/vnd.openxmlformats-officedocument.{kind}.main+xml\"/>\
         </Types>"
    )
}

fn points(kind: &str, to: &str) -> String {
    pointed(&point(1, kind, to))
}

fn point(number: usize, kind: &str, to: &str) -> String {
    format!(
        "<Relationship Id=\"rId{number}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}\" Target=\"{to}\"/>"
    )
}

fn pointed(links: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         {links}</Relationships>"
    )
}
