//! Archives that were cut into several files: `x.7z.001`, `x.7z.002` and so on, whatever they are
//! once they are together, and a zip with `x.z01`, `x.z02` … in front of its `x.zip`. The volumes
//! of a RAR are archives of their own, and [`rar`](crate::rar) goes through them.

use std::ffi::{OsStr, OsString};
use std::io;

use rf_core::ArchiveProblem;

use crate::format::split_name;
use crate::source::Parts;
use crate::zip;

/// Opens the file of this name that lies beside the archive; `None` when it is not there.
pub(crate) type Beside<'a> = dyn FnMut(&OsStr) -> io::Result<Option<Parts>> + 'a;

/// An archive with all its parts.
pub(crate) struct Whole {
    pub(crate) parts: Parts,
    /// Its name, without the number of a part.
    pub(crate) name: OsString,
    /// Whether it may go on in a part that is not there: the last one is as long as the others. The
    /// name of that one was asked for last.
    pub(crate) may_go_on: bool,
}

/// The archive that the file `name` is, or is a part of. `file` is its bytes.
///
/// Fails with [`ArchiveProblem::PartMissing`] when one of the parts is not there, which is then the
/// one that was asked for last.
pub(crate) fn joined(file: &Parts, name: &OsStr, beside: &mut Beside<'_>) -> io::Result<Whole> {
    let alone = |parts| Whole {
        parts,
        name: name.to_owned(),
        may_go_on: false,
    };
    let Some((stem, extension)) = name.to_str().and_then(split_name) else {
        return Ok(alone(file.clone()));
    };
    if let Some(number) = number_of(&extension) {
        return numbered(file, stem, extension.len(), number, beside);
    }
    // As it is written there: of two names that differ in that, only one may be a file.
    let written = &name.to_str().unwrap_or_default()[stem.len() + 1..];
    let big = written.starts_with('Z');
    let (last, of_zip) = match extension.strip_prefix('z').map(str::parse::<u32>) {
        Some(Ok(number)) if number > 0 => {
            let zip = format!("{stem}.{}", if big { "ZIP" } else { "zip" });
            let last = beside(OsStr::new(&zip))?.ok_or(ArchiveProblem::PartMissing)?;
            (last, Some((number, OsString::from(zip))))
        }
        _ if extension == "zip" => (file.clone(), None),
        _ => return Ok(alone(file.clone())),
    };
    let mut parts = Vec::new();
    for at in 1..=zip::parts_in_front(&last)? {
        let part = match &of_zip {
            Some((number, _)) if *number == at => file.clone(),
            _ => {
                let name = format!("{stem}.{}{at:02}", if big { 'Z' } else { 'z' });
                beside(OsStr::new(&name))?.ok_or(ArchiveProblem::PartMissing)?
            }
        };
        parts.push(part);
    }
    parts.push(last);
    Ok(Whole {
        name: of_zip.map_or_else(|| name.to_owned(), |(_, zip)| zip),
        ..alone(Parts::joined(&parts))
    })
}

/// The number that `extension` is, when it numbers the parts of a file: `001` and up.
pub(crate) fn number_of(extension: &str) -> Option<u32> {
    let is_number = extension.len() >= 3 && extension.bytes().all(|byte| byte.is_ascii_digit());
    extension
        .parse()
        .ok()
        .filter(|&number| is_number && number > 0)
}

/// The parts of `stem` from the first to the last. `file` is the one of this `number`, and each
/// number has `width` digits at least.
fn numbered(
    file: &Parts,
    stem: &str,
    width: usize,
    number: u32,
    beside: &mut Beside<'_>,
) -> io::Result<Whole> {
    let name_of = |at: u32| OsString::from(format!("{stem}.{at:0width$}"));
    let mut parts = Vec::new();
    for at in 1.. {
        let part = if at == number {
            Some(file.clone())
        } else {
            beside(&name_of(at))?
        };
        if let Some(part) = part {
            parts.push(part);
            continue;
        }
        if at < number {
            return Err(ArchiveProblem::PartMissing.into());
        }
        let is_between = beside(&name_of(at + 1))?.is_some();
        // Once more, so that it is the one that was asked for last.
        beside(&name_of(at))?;
        if is_between {
            return Err(ArchiveProblem::PartMissing.into());
        }
        break;
    }
    let lengths = [parts.first(), parts.last()].map(|part| part.map(Parts::len));
    Ok(Whole {
        parts: Parts::joined(&parts),
        name: stem.into(),
        may_go_on: lengths[0] == lengths[1],
    })
}
