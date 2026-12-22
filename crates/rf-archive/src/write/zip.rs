//! Zips being made, by the `zip` crate: deflate and AES-256, names in UTF-8 that say so.

use std::io::{self, Read};
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use rf_core::{Entry, Result};
use rf_vfs::{LinkTarget, MakeStream, PackError, PackHow, Packing, Password, Strength};
use zip::result::ZipError;
use zip::write::{FullFileOptions, SimpleFileOptions};
use zip::{AesMode, CompressionMethod, DateTime, System, ZipWriter};

use super::rezip::{self, Kept};
use super::{is_packed_already, path_of, pour, refused, target_of};

/// From this size on, a file has room for sizes over 4 GB in front of it: less than 4 GB, for a
/// file that grows while it is read, or that packing makes larger.
const LARGE: u64 = 3 << 30;

pub(super) struct ZipPacking {
    to: ZipWriter<Box<dyn MakeStream>>,
    strength: Strength,
    password: Option<Password>,
    /// What stays of the zip this one was before.
    kept: Option<Kept>,
}

impl std::fmt::Debug for ZipPacking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZipPacking")
            .field("strength", &self.strength)
            .field("locked", &self.password.is_some())
            .finish_non_exhaustive()
    }
}

impl ZipPacking {
    pub(super) fn new(into: Box<dyn MakeStream>, how: &PackHow) -> ZipPacking {
        ZipPacking {
            to: ZipWriter::new(into),
            strength: how.strength,
            password: how.lock.password().cloned(),
            kept: None,
        }
    }

    /// Goes on behind the items of `kept`, which are in `into`.
    pub(super) fn behind(kept: Kept, into: Box<dyn MakeStream>, how: &PackHow) -> ZipPacking {
        ZipPacking {
            kept: Some(kept),
            ..ZipPacking::new(into, how)
        }
    }

    /// What is said of every item: when it was changed, by the wall clock here and by the second
    /// since 1970, and that Unix made it, whose modes it has.
    fn options(entry: &Entry, mode: u32) -> Result<FullFileOptions<'static, 'static>, PackError> {
        let mut options = SimpleFileOptions::DEFAULT
            .system(System::Unix)
            .unix_permissions(mode)
            .compression_method(CompressionMethod::Stored)
            .into_full_options();
        if let Some(modified) = entry.modified {
            if let Some(time) = wall_clock(modified) {
                options = options.last_modified_time(time);
            }
            let seconds = modified.duration_since(UNIX_EPOCH).ok();
            // It has a sign: a time after January 2038 would read as one before 1970.
            let seconds = seconds.and_then(|since| i32::try_from(since.as_secs()).ok());
            if let Some(seconds) = seconds.map(i32::cast_unsigned) {
                options = options
                    .with_extended_timestamp(Some(seconds), None, None)
                    .map_err(item)?;
            }
        }
        Ok(options)
    }

    /// Takes the item that is being written out again. When the library did so itself, there is
    /// none, and the one before is not touched.
    fn take_back(&mut self) -> Result<(), PackError> {
        if self.to.is_writing_file() {
            self.to.abort_file().map_err(archive)?;
        }
        Ok(())
    }
}

/// `time` as a zip keeps it: the wall clock here, by two seconds. `None` before 1980 and after 2107.
fn wall_clock(time: SystemTime) -> Option<DateTime> {
    let at: Zoned = Timestamp::try_from(time).ok()?.to_zoned(TimeZone::system());
    let part = |number: i8| u8::try_from(number).ok();
    DateTime::from_date_and_time(
        u16::try_from(at.year()).ok()?,
        part(at.month())?,
        part(at.day())?,
        part(at.hour())?,
        part(at.minute())?,
        part(at.second())?,
    )
    .ok()
}

/// What stopped an item at its start: an error of the file is the archive's, any other the item's.
fn item(error: ZipError) -> PackError {
    match error {
        ZipError::Io(error) => PackError::Archive(error),
        other => refused(other.to_string()),
    }
}

fn archive(error: ZipError) -> PackError {
    PackError::Archive(error.into())
}

impl Packing for ZipPacking {
    fn dir(&mut self, name: &[String], entry: &Entry) -> Result<(), PackError> {
        let options = Self::options(entry, 0o755)?;
        self.to.add_directory(path_of(name), options).map_err(item)
    }

    fn link(
        &mut self,
        name: &[String],
        entry: &Entry,
        target: &LinkTarget,
    ) -> Result<(), PackError> {
        let target = target_of(target)?;
        let password = self.password.clone();
        let mut options = Self::options(entry, 0o777)?;
        if let Some(password) = &password {
            options = options.with_aes_encryption(AesMode::Aes256, password.text());
        }
        self.to
            .add_symlink(path_of(name), target, options)
            .map_err(item)
    }

    fn file(
        &mut self,
        name: &[String],
        entry: &Entry,
        mode: Option<u32>,
        from: &mut dyn Read,
    ) -> Result<(), PackError> {
        let path = path_of(name);
        let password = self.password.clone();
        let mut options =
            Self::options(entry, mode.unwrap_or(0o644))?.large_file(entry.size >= LARGE);
        let level = match self.strength {
            Strength::Store => None,
            Strength::Fast => Some(1),
            Strength::Normal => Some(6),
            Strength::Best => Some(9),
        };
        if level.is_some() && !is_packed_already(&path) {
            options = options
                .compression_method(CompressionMethod::Deflated)
                .compression_level(level);
        }
        if let Some(password) = &password {
            options = options.with_aes_encryption(AesMode::Aes256, password.text());
        }
        self.to.start_file(path, options).map_err(item)?;
        let poured = pour(from, &mut self.to);
        if poured.is_ok() {
            return Ok(());
        }
        let grew = !self.to.is_writing_file();
        self.take_back()?;
        match poured {
            // The library takes a file out by itself when it has grown over what it has room for.
            Err(PackError::Archive(_)) if grew => {
                Err(refused("the file has grown over 4 GB while it was read"))
            }
            Err(error) => Err(error),
            Ok(_) => Ok(()),
        }
    }

    fn finish(self: Box<Self>) -> io::Result<Box<dyn MakeStream>> {
        let mut made = self.to.finish()?;
        // An item that was taken out can have reached further than the list does now.
        made.cut()?;
        match self.kept {
            Some(kept) => rezip::join(made, &kept),
            None => Ok(made),
        }
    }
}
