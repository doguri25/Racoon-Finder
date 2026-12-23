#![allow(unsafe_code, reason = "SetFileAttributesW and FindFirstStreamW FFI")]

//! Times, attributes and alternate data streams on Windows.

use std::ffi::{OsStr, OsString, c_void};
use std::fs::{File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rf_core::{Attributes, Error, Result, VPath};
use windows::Win32::Foundation::{
    ERROR_HANDLE_EOF, ERROR_INVALID_FUNCTION, ERROR_INVALID_NAME, ERROR_INVALID_PARAMETER,
    ERROR_NOT_SUPPORTED, HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_PINNED,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
    FILE_ATTRIBUTE_TEMPORARY, FILE_ATTRIBUTE_UNPINNED, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FindClose, FindFirstStreamW, FindNextStreamW,
    FindStreamInfoStandard, SetFileAttributesW, WIN32_FIND_STREAM_DATA,
};
use windows::core::PCWSTR;

use super::keep_first;
use crate::win_util::{to_io, wide};

pub fn set_times(
    local: &Path,
    modified: Option<SystemTime>,
    accessed: Option<SystemTime>,
    created: Option<SystemTime>,
) -> io::Result<()> {
    // Attribute-write access with full sharing works on a read-only or open file; backup
    // semantics let a folder open; the reparse flag keeps a final link from being followed.
    let file = OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(local)?;
    let mut times = FileTimes::new();
    if let Some(modified) = modified {
        times = times.set_modified(modified);
    }
    if let Some(accessed) = accessed {
        times = times.set_accessed(accessed);
    }
    if let Some(created) = created {
        times = times.set_created(created);
    }
    file.set_times(times)
}

/// The attribute bits `set_attributes` sets exactly as asked.
const EXACT: [(Attributes, FILE_FLAGS_AND_ATTRIBUTES); 4] = [
    (Attributes::READONLY, FILE_ATTRIBUTE_READONLY),
    (Attributes::HIDDEN, FILE_ATTRIBUTE_HIDDEN),
    (Attributes::SYSTEM, FILE_ATTRIBUTE_SYSTEM),
    (Attributes::ARCHIVE, FILE_ATTRIBUTE_ARCHIVE),
];

/// Bits `SetFileAttributesW` can set that `set_attributes` passes on as they are, so that they
/// are not cleared.
const KEPT: FILE_FLAGS_AND_ATTRIBUTES = FILE_FLAGS_AND_ATTRIBUTES(
    FILE_ATTRIBUTE_TEMPORARY.0
        | FILE_ATTRIBUTE_OFFLINE.0
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0
        | FILE_ATTRIBUTE_PINNED.0
        | FILE_ATTRIBUTE_UNPINNED.0,
);

pub fn set_attributes(local: &Path, attributes: Attributes) -> io::Result<()> {
    let current = std::fs::symlink_metadata(local)?.file_attributes();
    let bits = EXACT
        .iter()
        .filter(|(attribute, _)| attributes.contains(*attribute))
        .fold(current & KEPT.0, |bits, (_, bit)| bits | bit.0);
    // No bit at all must be said as `FILE_ATTRIBUTE_NORMAL`.
    let bits = if bits == 0 {
        FILE_ATTRIBUTE_NORMAL.0
    } else {
        bits
    };
    let name = wide(local.as_os_str());
    // SAFETY: `name` is NUL-terminated and outlives the call.
    unsafe { SetFileAttributesW(PCWSTR(name.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(bits)) }
        .map_err(|e| to_io(&e))
}

pub fn copy_extras(from: &VPath, to: &VPath, source: &Path, target: &Path) -> Result<()> {
    let target_attributes = std::fs::symlink_metadata(target)
        .map_err(|e| Error::io("copy_extras", to.clone(), e))?
        .file_attributes();
    // The streams of a link or junction would be opened on what it points to, outside what is
    // being copied, so a reparse point keeps its streams as they are.
    if target_attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Ok(());
    }
    let streams = stream_names(source).map_err(|e| Error::io("copy_extras", from.clone(), e))?;
    let mut first = None;
    for stream in streams {
        if let Err(e) = copy_stream(from, to, source, target, &stream) {
            keep_first(&mut first, e);
        }
    }
    first.map_or(Ok(()), Err)
}

/// Where Windows keeps the mark of a file from the internet.
const MARK: &str = ":Zone.Identifier";

pub fn origin_mark(local: &Path) -> Option<Vec<u8>> {
    let mut mark = Vec::new();
    File::open(with_stream(local, MARK.as_ref()))
        .ok()?
        .take(super::MAX_MARK + 1)
        .read_to_end(&mut mark)
        .ok()?;
    u64::try_from(mark.len())
        .is_ok_and(|len| len <= super::MAX_MARK)
        .then_some(mark)
}

pub fn put_origin_mark(local: &Path, mark: &[u8]) -> io::Result<()> {
    let attributes = std::fs::symlink_metadata(local)?.file_attributes();
    if attributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
        return Ok(());
    }
    let opened = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(with_stream(local, MARK.as_ref()));
    match opened {
        Ok(mut stream) => stream.write_all(mark),
        // The file system knows no streams: there the name has a letter that is not allowed.
        Err(e) if NO_PLACE.iter().any(|&code| to_code(&e) == Some(code)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// The errors of a stream on a file system that has none.
const NO_PLACE: [WIN32_ERROR; 4] = [
    ERROR_INVALID_NAME,
    ERROR_INVALID_PARAMETER,
    ERROR_INVALID_FUNCTION,
    ERROR_NOT_SUPPORTED,
];

fn to_code(error: &io::Error) -> Option<WIN32_ERROR> {
    error
        .raw_os_error()
        .map(|code| WIN32_ERROR(code.cast_unsigned()))
}

pub fn mode_of(_: &Path) -> Option<u32> {
    None
}

#[expect(clippy::unnecessary_wraps, reason = "it can fail on the other systems")]
pub fn put_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// Copies the alternate data stream `stream` (`:name:$DATA`) of `source` to `target`, replacing
/// a stream of that name there.
fn copy_stream(
    from: &VPath,
    to: &VPath,
    source: &Path,
    target: &Path,
    stream: &OsStr,
) -> Result<()> {
    let mut reader = File::open(with_stream(source, stream))
        .map_err(|e| Error::io("copy_extras", from.clone(), e))?;
    // `copy_extras` has made sure `target` is no link; the reparse flag keeps it that way if one
    // takes its place in the meantime.
    let mut writer = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(with_stream(target, stream))
        .map_err(|e| Error::io("copy_extras", to.clone(), e))?;
    // A stream has a content of its own, which goes out by itself.
    io::copy(&mut reader, &mut writer)
        .and_then(|_| crate::fsops::write_out_open(&writer))
        .map_err(|e| Error::io("copy_extras", to.clone(), e))?;
    Ok(())
}

/// `local` followed by a stream name such as `:Zone.Identifier:$DATA`.
fn with_stream(local: &Path, stream: &OsStr) -> PathBuf {
    let mut path = local.as_os_str().to_owned();
    path.push(stream);
    PathBuf::from(path)
}

/// Closes a stream search when it is dropped.
struct StreamSearch(HANDLE);

impl Drop for StreamSearch {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful `FindFirstStreamW` and is closed only here.
        // A failed close leaves nothing to do.
        let _ = unsafe { FindClose(self.0) };
    }
}

/// The errors with which a stream search fails to start when there is nothing to list: the item
/// has no stream at all (a folder), or the file system knows no streams (FAT, exFAT, some
/// network file systems).
const NO_STREAMS: [WIN32_ERROR; 4] = [
    ERROR_HANDLE_EOF,
    ERROR_INVALID_PARAMETER,
    ERROR_INVALID_FUNCTION,
    ERROR_NOT_SUPPORTED,
];

/// The names (`:name:$DATA`) of the alternate data streams of `local`, without the main
/// `::$DATA` stream.
///
/// A search that cannot start for one of the `NO_STREAMS` reasons gives an empty list. Any other
/// failure (access denied, for example) is an error, so that a `Zone.Identifier` is never
/// dropped without a word.
fn stream_names(local: &Path) -> io::Result<Vec<OsString>> {
    let name = wide(local.as_os_str());
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: `name` is NUL-terminated and outlives the call, and `data` is a writable
    // `WIN32_FIND_STREAM_DATA`, which is what `FindStreamInfoStandard` fills in.
    let first = unsafe {
        FindFirstStreamW(
            PCWSTR(name.as_ptr()),
            FindStreamInfoStandard,
            (&raw mut data).cast::<c_void>(),
            None,
        )
    };
    let handle = match first {
        Ok(handle) => handle,
        Err(e) if NO_STREAMS.iter().any(|&code| e.code() == code.into()) => return Ok(Vec::new()),
        Err(e) => return Err(to_io(&e)),
    };
    let search = StreamSearch(handle);
    let mut names = Vec::new();
    loop {
        let len = data
            .cStreamName
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.cStreamName.len());
        let stream = OsString::from_wide(&data.cStreamName[..len]);
        if stream != "::$DATA" {
            names.push(stream);
        }
        // SAFETY: `search` holds an open search handle, and `data` is a writable
        // `WIN32_FIND_STREAM_DATA`.
        match unsafe { FindNextStreamW(search.0, (&raw mut data).cast::<c_void>()) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_HANDLE_EOF.into() => return Ok(names),
            Err(e) => return Err(to_io(&e)),
        }
    }
}
