//! Which files are archives: by name, for what a double click does, and by their first bytes, for
//! what reads them.

use std::ffi::OsStr;
use std::io::{self, Read, Seek, SeekFrom};

use crate::codec::Codec;
use crate::{cab, disc, parts, rar, sevenz, tar};

/// What an archive is, by its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    Zip,
    Tar,
    /// A tar or one file alone that is packed as a whole.
    Packed(Codec),
    SevenZ,
    Rar,
    /// An image of a disc.
    Disc,
    Cab,
}

/// The extensions of archives that open as folders. Other files that are zips inside (`docx`,
/// `jar`, `apk` …) belong to their own apps.
const EXTENSIONS: [&str; 7] = ["zip", "tar", "7z", "rar", "iso", "cab", FIRST_PART];
/// The one of the first part of an archive that was cut in pieces. The other parts do not open by
/// their names: many programs number files that are something else.
const FIRST_PART: &str = "001";
/// The ones of a file that is packed as a whole, and what is left of the name inside.
const PACKED: [(&str, &str); 11] = [
    ("gz", ""),
    ("bz2", ""),
    ("xz", ""),
    ("zst", ""),
    ("lz4", ""),
    ("tgz", ".tar"),
    ("tbz", ".tar"),
    ("tbz2", ".tar"),
    ("txz", ".tar"),
    ("tzst", ".tar"),
    ("tlz4", ".tar"),
];

/// Whether `extension` is the one of a volume of a RAR in the old way, `r00` up to `s99`, or of a
/// zip: `z01`.
fn is_volume(extension: &str) -> bool {
    matches!(extension.as_bytes(), [b'r' | b's' | b'z', first, second]
        if first.is_ascii_digit() && second.is_ascii_digit())
}

/// `name` in two at its last dot: what is in front of it, and the extension in small letters.
pub(crate) fn split_name(name: &str) -> Option<(&str, String)> {
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(stem, extension)| (stem, extension.to_lowercase()))
}

/// The name of what is in the packed file `name`, and whether that is a tar by its name.
pub(crate) fn packed_name(name: &str) -> (String, bool) {
    let inside = split_name(name).and_then(|(stem, extension)| {
        let (_, more) = PACKED.iter().find(|(packed, _)| *packed == extension)?;
        Some(format!("{stem}{more}"))
    });
    let inside = inside.unwrap_or_else(|| name.to_owned());
    let is_tar = split_name(&inside).is_some_and(|(_, extension)| extension == "tar");
    (inside, is_tar)
}

impl Format {
    /// Whether a file of this name opens as a folder: the name alone tells, so that a list can
    /// say so without reading a file.
    pub fn is_archive_name(name: &OsStr) -> bool {
        split_name(&name.to_string_lossy()).is_some_and(|(_, extension)| {
            EXTENSIONS.contains(&&*extension)
                || is_volume(&extension)
                || PACKED.iter().any(|(packed, _)| *packed == extension)
        })
    }

    /// What `file` is, by what it starts with; `None` for no archive this app reads. A file is
    /// what it holds, whatever its `name`: that only tells of a tar with nothing in it, which is
    /// zeros and nothing else.
    pub(crate) fn of(file: &mut (impl Read + Seek), name: &str) -> io::Result<Option<Format>> {
        let mut head = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.by_ref().take(512).read_to_end(&mut head)?;
        file.seek(SeekFrom::Start(0))?;
        // An item, the end of an empty zip, or the mark of a split one.
        let zip = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];
        if zip.iter().any(|start| head.starts_with(*start)) {
            return Ok(Some(Format::Zip));
        }
        if head.starts_with(&sevenz::START) {
            return Ok(Some(Format::SevenZ));
        }
        if rar::STARTS.iter().any(|start| head.starts_with(start)) {
            return Ok(Some(Format::Rar));
        }
        if head.starts_with(&cab::START) {
            return Ok(Some(Format::Cab));
        }
        if let Some(codec) = Codec::of(&head) {
            return Ok(Some(Format::Packed(codec)));
        }
        if let Some(block) = head.first_chunk() {
            let named_tar = split_name(name).is_some_and(|(_, extension)| extension == "tar");
            if tar::is_header(block) || (named_tar && *block == [0; 512]) {
                return Ok(Some(Format::Tar));
            }
        }
        if disc::is_disc(file)? {
            return Ok(Some(Format::Disc));
        }
        Ok(ends_as_zip(file)?.then_some(Format::Zip))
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

/// Whether `extension` numbers a volume of a RAR: `part1`, `part02`.
fn is_part(extension: &str) -> bool {
    extension
        .strip_prefix("part")
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

/// The name of the folder an archive of this name is unpacked into: the name without what says
/// that it is one (`사진.tar.gz` is `사진`, `backup.7z.001` and `backup.part1.rar` are `backup`).
pub fn unpacked_name(name: &str) -> &str {
    let Some((stem, extension)) = split_name(name) else {
        return name;
    };
    if parts::number_of(&extension).is_some() {
        let is_archive = Format::is_archive_name(OsStr::new(stem));
        return if is_archive {
            unpacked_name(stem)
        } else {
            stem
        };
    }
    match split_name(stem) {
        Some((inner, tar)) if tar == "tar" && PACKED.contains(&(&*extension, "")) => inner,
        Some((inner, part)) if extension == "rar" && is_part(&part) => inner,
        _ => stem,
    }
}

/// The name that all the files of one archive have in common, for the name of any of them, in small
/// letters: `a.7z.001` for `a.7z.003`, `a.part1.rar` for `a.part2.rar`, `a.rar` for `a.r00` and
/// `a.zip` for `a.z01`. For any other name, the name.
pub fn whole_name(name: &str) -> String {
    let name = name.to_lowercase();
    let Some((stem, extension)) = split_name(&name) else {
        return name;
    };
    if parts::number_of(&extension).is_some() {
        return format!("{stem}.{FIRST_PART}");
    }
    if is_volume(&extension) {
        let last = if extension.starts_with('z') {
            "zip"
        } else {
            "rar"
        };
        return format!("{stem}.{last}");
    }
    match split_name(stem) {
        Some((inner, part)) if extension == "rar" && is_part(&part) => {
            format!("{inner}.part1.rar")
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archive_is_told_by_its_name() {
        for name in [
            "a.zip",
            "사진.ZIP",
            "a.b.zip",
            "a.tar.gz",
            "a.txt.XZ",
            "a.tgz",
            "a.7z",
            "a.part2.rar",
            "a.R00",
            "a.iso",
            "a.Cab",
            "a.7z.001",
            "a.001",
            "a.z01",
        ] {
            assert!(Format::is_archive_name(OsStr::new(name)), "{name}");
        }
        for name in [
            "a.docx",
            "zip",
            ".zip",
            "a.zip.txt",
            "a",
            ".gz",
            "a.rs1",
            "a.r1",
            "a.002",
            "a.01",
            "a.z1",
        ] {
            assert!(!Format::is_archive_name(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn the_folder_it_unpacks_into_has_its_name() {
        for (name, folder) in [
            ("사진.zip", "사진"),
            ("a.b.zip", "a.b"),
            ("noext", "noext"),
            ("사진.tar.gz", "사진"),
            ("a.TAR.XZ", "a"),
            ("a.tgz", "a"),
            ("a.tar", "a"),
            ("a.tar.zip", "a.tar"),
            ("a.txt.gz", "a.txt"),
            ("a.7z", "a"),
            ("a.part01.rar", "a"),
            ("a.party.rar", "a.party"),
            ("a.part1.zip", "a.part1"),
            ("a.r00", "a"),
            ("a.z01", "a"),
            ("a.7z.001", "a"),
            ("a.tar.gz.003", "a"),
            ("a.b.001", "a.b"),
        ] {
            assert_eq!(unpacked_name(name), folder);
        }
    }

    #[test]
    fn the_files_of_one_archive_have_one_name() {
        for (name, whole) in [
            ("a.7z.001", "a.7z.001"),
            ("A.7z.012", "a.7z.001"),
            ("a.part1.rar", "a.part1.rar"),
            ("a.part07.rar", "a.part1.rar"),
            ("a.rar", "a.rar"),
            ("a.r00", "a.rar"),
            ("a.S01", "a.rar"),
            ("a.z01", "a.zip"),
            ("a.zip", "a.zip"),
            ("a.part1.zip", "a.part1.zip"),
            ("a.txt", "a.txt"),
            ("a", "a"),
        ] {
            assert_eq!(whole_name(name), whole);
        }
    }

    #[test]
    fn what_is_packed_alone_has_the_name_without_the_packing() {
        for (name, inside, is_tar) in [
            ("a.txt.gz", "a.txt", false),
            ("a.tar.gz", "a.tar", true),
            ("a.TGZ", "a.tar", true),
            ("a", "a", false),
            ("a.bin", "a.bin", false),
        ] {
            assert_eq!(packed_name(name), (inside.to_owned(), is_tar));
        }
    }
}
