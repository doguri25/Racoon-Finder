//! What is made of tables and workbooks.

mod books;
mod lists;

use std::io::{Cursor, Read as _, Write as _};

use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::whole::trial::{self, Trial};
use crate::{Kind, NotMade, What};

fn ask(what: &What, kind: Kind, name: &str, file: &[u8]) -> Result<Trial, NotMade> {
    trial::ask(super::make, what, kind, &[(name, file)], None)
}

/// The CSV file that becomes of the table `file`, without its mark.
fn csv(name: &str, file: &[u8]) -> String {
    let made = ask(&What::Csv, Kind::Table, name, file).expect("a table");
    unmarked(&made.only())
}

fn unmarked(file: &[u8]) -> String {
    let text = file.strip_prefix(b"\xef\xbb\xbf").expect("its mark");
    String::from_utf8(text.to_vec()).expect("UTF-8")
}

/// The part `name` of a workbook.
fn part(file: &[u8], name: &str) -> String {
    let mut parts = ZipArchive::new(Cursor::new(file)).expect("a zip");
    let mut text = String::new();
    let mut part = parts.by_name(name).unwrap_or_else(|_| panic!("no {name}"));
    part.read_to_string(&mut text).expect("a text");
    text
}

/// A zip of `parts`.
fn zip(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        zip.start_file(*name, SimpleFileOptions::default())
            .expect("a part");
        zip.write_all(text.as_bytes()).expect("memory");
    }
    zip.finish().expect("memory").into_inner()
}
