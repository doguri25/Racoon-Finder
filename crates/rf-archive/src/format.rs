//! Which files are archives: by name, for what a double click does, and by their first bytes, for
//! what reads them.

use std::ffi::OsStr;
use std::io::{self, Read, Seek, SeekFrom};

/// What an archive is, by its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    Zip,
}

/// The extensions of archives that open as folders. Other files that are zips inside (`docx`,
/// `jar`, `apk` …) belong to their own apps.
const EXTENSIONS: [&str; 1] = ["zip"];

impl Format {
    /// Whether a file of this name opens as a folder: the name alone tells, so that a list can
    /// say so without reading a file.
    pub fn is_archive_name(name: &OsStr) -> bool {
        let name = name.to_string_lossy().to_lowercase();
        name.rsplit_once('.')
            .is_some_and(|(stem, extension)| !stem.is_empty() && EXTENSIONS.contains(&extension))
    }

    /// What `file` is, by what it starts with; `None` for no archive this app reads. The name
    /// does not count: a file is what it holds.
    pub(crate) fn of(file: &mut (impl Read + Seek)) -> io::Result<Option<Format>> {
        let mut head = [0; 512];
        let mut read = 0;
        file.seek(SeekFrom::Start(0))?;
        while read < head.len() {
            match file.read(&mut head[read..])? {
                0 => break,
                more => read += more,
            }
        }
        file.seek(SeekFrom::Start(0))?;
        let head = &head[..read];
        // An item, the end of an empty zip, or the mark of a split one.
        let zip = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];
        if zip.iter().any(|start| head.starts_with(*start)) || ends_as_zip(file)? {
            return Ok(Some(Format::Zip));
        }
        Ok(None)
    }
}

/// Whether `file` ends as a zip does, whatever it starts with: a program that unpacks itself.
fn ends_as_zip(file: &mut (impl Read + Seek)) -> io::Result<bool> {
    if file.seek(SeekFrom::End(0))? < 22 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-22))?;
    let mut end = [0; 4];
    file.read_exact(&mut end)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(end == *b"PK\x05\x06")
}

/// The name of the folder an archive of this name is unpacked into: the name without what says
/// that it is one (`사진.tar.gz` is `사진`, `backup.7z.001` and `backup.part1.rar` are `backup`).
pub fn unpacked_name(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    let Some(dot) = lower.rfind('.').filter(|&dot| dot > 0) else {
        return name;
    };
    &name[..dot]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archive_is_told_by_its_name() {
        for name in ["a.zip", "사진.ZIP", "a.b.zip"] {
            assert!(Format::is_archive_name(OsStr::new(name)), "{name}");
        }
        for name in ["a.docx", "zip", ".zip", "a.zip.txt", "a"] {
            assert!(!Format::is_archive_name(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn the_folder_it_unpacks_into_has_its_name() {
        for (name, folder) in [("사진.zip", "사진"), ("a.b.zip", "a.b"), ("noext", "noext")] {
            assert_eq!(unpacked_name(name), folder);
        }
    }
}
