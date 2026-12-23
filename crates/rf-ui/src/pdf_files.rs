//! PDF files for the tests of the viewer.

#[path = "../../rf-preview/tests/pdf/make.rs"]
mod make;

use std::fmt::Write as _;

pub use make::Make;

/// A file whose pages say what `pages` does, a line each, in letters of 10 points: the first line
/// 100 points from the top, the next ones 20 below each other, all 50 from the left.
pub fn file_of(pages: &[&[&str]]) -> Vec<u8> {
    file_with(pages, |_, _| {})
}

/// The same with what `more` adds, which is given the numbers of the pages.
pub fn file_with(pages: &[&[&str]], more: impl FnOnce(&mut Make, &[usize])) -> Vec<u8> {
    let mut make = Make::new();
    let all: String = pages.iter().map(|lines| lines.concat()).collect();
    let (font, write) = make.font(&format!("{all} "), false);
    let fonts = format!("/Font << /F {font} 0 R >>");
    let mut numbers = Vec::new();
    for lines in pages {
        let mut content = String::from("BT /F 10 Tf ");
        for (at, line) in lines.iter().enumerate() {
            let _ = write!(
                content,
                "1 0 0 1 50 {} Tm {} Tj ",
                700 - 20 * at,
                write(line)
            );
        }
        content.push_str("ET");
        numbers.push(make.page(&content, &fonts, ""));
    }
    more(&mut make, &numbers);
    make.done().to_vec()
}

/// Adds to what the dictionary with the number `object` says.
pub fn add_to(make: &mut Make, object: usize, more: &str) {
    let body = &mut make.objects[object - 1];
    body.truncate(body.len() - 2);
    body.extend(more.bytes().chain(*b" >>"));
}

/// `count` pages: "page one" on the first, and so on.
pub fn numbered(count: usize) -> Vec<u8> {
    let lines: Vec<String> = (1..=count)
        .map(|page| format!("page {page} of {count}"))
        .collect();
    let lines: Vec<[&str; 1]> = lines.iter().map(|line| [line.as_str()]).collect();
    let pages: Vec<&[&str]> = lines.iter().map(<[&str; 1]>::as_slice).collect();
    file_of(&pages)
}
