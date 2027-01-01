//! A backup made.

use std::io::{self, BufWriter, Cursor, Write};

use serde::Serialize;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::part::{Backup, Part};
use crate::read::{BadBackup, COLLECTIONS, Inside, LABELS, MANIFEST, SETTINGS, THEME, read};
use crate::wire::{WrittenCollections, WrittenLabels, WrittenManifest};

/// Writes the parts of `backup` that its manifest lists, and nothing else that it holds.
///
/// What is more than a backup can have (`FileTooLarge`), or is not in order (`InvalidInput`: settings
/// that are to be in it and are not there, the ID of a disk that [is none](crate::is_disk_id)), is
/// refused before a byte is written: this version reads every backup back that it gives.
pub fn write(backup: &Backup, to: &mut impl Write) -> io::Result<()> {
    let bytes = packed(backup)?;
    // Read as it will be on the other computer, where the one that made it may be far away.
    read(&bytes, backup.manifest.settings).map_err(|bad| match bad {
        BadBackup::TooLarge => io::Error::from(io::ErrorKind::FileTooLarge),
        bad => io::Error::new(io::ErrorKind::InvalidInput, bad),
    })?;
    to.write_all(&bytes)
}

/// The bytes of `backup`.
fn packed(backup: &Backup) -> io::Result<Vec<u8>> {
    let parts = &backup.manifest.parts;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    json(&mut zip, &MANIFEST, &WrittenManifest::of(&backup.manifest))?;
    if parts.iter().any(|part| part.is_in_settings()) {
        let settings = backup.settings.as_deref();
        let settings = settings.ok_or(io::ErrorKind::InvalidInput)?;
        put(&mut zip, &SETTINGS, |to| to.write_all(settings.as_bytes()))?;
    }
    if let Some(theme) = &backup.theme
        && parts.contains(&Part::Look)
    {
        put(&mut zip, &THEME, |to| to.write_all(theme.as_bytes()))?;
    }
    if parts.contains(&Part::Collections) {
        json(&mut zip, &COLLECTIONS, &WrittenCollections::of(backup))?;
    }
    if parts.contains(&Part::Labels) {
        json(&mut zip, &LABELS, &WrittenLabels::of(backup))?;
    }
    Ok(zip.finish()?.into_inner())
}

type Zip = ZipWriter<Cursor<Vec<u8>>>;

fn json(zip: &mut Zip, inside: &Inside, value: &impl Serialize) -> io::Result<()> {
    put(zip, inside, |to| {
        serde_json::to_writer(to, value).map_err(io::Error::from)
    })
}

/// Has `fill` write the file `inside`, until it is longer than that may be.
fn put(
    zip: &mut Zip,
    inside: &Inside,
    fill: impl FnOnce(&mut BufWriter<Room<'_>>) -> io::Result<()>,
) -> io::Result<()> {
    zip.start_file(inside.name, SimpleFileOptions::default())?;
    let mut to = BufWriter::with_capacity(
        64 << 10,
        Room {
            zip,
            left: inside.most,
        },
    );
    fill(&mut to)?;
    to.flush()
}

/// A file being written that has room for so many bytes more.
struct Room<'a> {
    zip: &'a mut Zip,
    left: u64,
}

impl Write for Room<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let left = self.left.checked_sub(bytes.len() as u64);
        self.left = left.ok_or(io::ErrorKind::FileTooLarge)?;
        self.zip.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.zip.flush()
    }
}
