//! Files that are there whole, or not at all.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use rf_core::VPath;
use rf_vfs::CancelToken;

use crate::work::Work;
use crate::{Made, NotMade, picture};

/// The files that are being made. They go again when this does, unless it was told to keep them: what
/// fails, or falls, leaves nothing of its own behind.
#[derive(Default)]
pub(crate) struct Files {
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
}

impl Files {
    /// Makes the folder the files go into.
    pub fn folder(&mut self, place: PathBuf) -> Result<(), NotMade> {
        fs::create_dir(&place)?;
        self.folder = Some(place);
        Ok(())
    }

    /// Makes the file at `place`, where nothing is yet, of what `write` puts into it.
    pub fn file(
        &mut self,
        place: PathBuf,
        write: impl FnOnce(&mut BufWriter<File>) -> Result<(), NotMade>,
    ) -> Result<(), NotMade> {
        let file = File::create_new(&place)?;
        self.files.push(place);
        let mut file = BufWriter::with_capacity(256 * 1024, file);
        write(&mut file)?;
        Ok(file.flush()?)
    }

    /// Lets them stay.
    pub fn keep(mut self) {
        self.folder = None;
        self.files.clear();
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for file in &self.files {
            let _ = fs::remove_file(file);
        }
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// The one file that `work` makes, which is to be called `name`.
pub(crate) fn one(
    work: &Work<'_>,
    name: OsString,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), NotMade>,
) -> Result<Vec<Made>, NotMade> {
    let mut files = Files::default();
    let path = work.place(&name);
    files.file(path.clone(), write)?;
    files.keep();
    Ok(vec![Made::new(path, name)])
}

/// What stays free of a disk, however much is made: a system without any room does not work.
const FREE: u64 = 256 * 1024 * 1024;

/// How many bytes what `work` makes may take. Where nobody can tell, the disk says when it is full.
pub(crate) fn room(work: &Work<'_>) -> u64 {
    let into = VPath::local(work.into).ok();
    let space = into.and_then(|into| rf_platform::disk_space(&into).ok());
    space.map_or(u64::MAX, |space| space.available.saturating_sub(FREE))
}

/// [`NotMade::Cancelled`] once the task is.
pub(crate) fn checkpoint(work: &Work<'_>) -> Result<(), NotMade> {
    going(work.cancel)
}

/// The same for who has no more of the task than what cancels it.
pub(crate) fn going(cancel: &CancelToken) -> Result<(), NotMade> {
    if cancel.is_cancelled() {
        Err(NotMade::Cancelled)
    } else {
        Ok(())
    }
}

/// The bytes of the source `index`, no more than `most`.
pub(crate) fn bytes(work: &Work<'_>, index: usize, most: u64) -> Result<Vec<u8>, NotMade> {
    let mut file = rf_platform::open_regular_file(&work.sources[index])?;
    // Its size is looked at first: what is too long is not read up to there.
    if file.metadata()?.len() > most {
        return Err(NotMade::TooLarge);
    }
    let limits = rf_preview::Limits {
        file: most,
        ..rf_preview::Limits::VIEWER
    };
    rf_preview::load(&mut file, limits, work.cancel)?.map_err(picture::unread)
}

/// What the tests of this crate ask with.
#[cfg(test)]
pub(crate) mod trial {
    use std::path::Path;

    use tempfile::TempDir;

    use super::*;
    use crate::{Kind, Password, What};

    /// What a task made, in its folder, which goes with this.
    pub struct Trial {
        folder: TempDir,
        pub made: Vec<Made>,
    }

    impl Trial {
        /// The names its files are to have, in their order.
        pub fn names(&self) -> Vec<String> {
            let name = |made: &Made| made.name.to_string_lossy().into_owned();
            self.made.iter().map(name).collect()
        }

        pub fn bytes(&self, index: usize) -> Vec<u8> {
            fs::read(&self.made[index].path).expect("it is there")
        }

        /// The one file that was made.
        pub fn only(&self) -> Vec<u8> {
            assert_eq!(self.made.len(), 1);
            self.bytes(0)
        }

        /// The names of all that is in the folder at `place`, which is in that of the task.
        pub fn listed(&self, place: &str) -> Vec<String> {
            listed(&self.folder.path().join("into").join(place))
        }
    }

    fn listed(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).expect("a folder");
        let name = |entry: std::io::Result<fs::DirEntry>| entry.expect("an entry").file_name();
        let mut names: Vec<_> = entries
            .map(|entry| name(entry).to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Three gigabytes of `byte`, packed by `pack` behind what is in it. They are packed once, and
    /// then repeated, since packing all of them takes minutes; there is no end to them.
    pub fn repeated<W: Write>(mut pack: W, byte: u8, packed: fn(&W) -> &Vec<u8>) -> Vec<u8> {
        let part = vec![byte; 1 << 20];
        let mut length = 0;
        for _ in 0..2 {
            length = packed(&pack).len();
            pack.write_all(&part).expect("memory");
            // What comes behind this does not need what is before it to be read.
            pack.flush().expect("memory");
        }
        let mut all = packed(&pack).clone();
        let again = all.split_off(length);
        for _ in 0..3 << 10 {
            all.extend(&again);
        }
        all
    }

    pub fn password(text: &str) -> Password {
        Password::new(text.to_owned())
    }

    /// Asks `make` for `what` of files that are called and hold what `sources` says. When it makes
    /// nothing, it is seen to that nothing is left.
    pub fn ask(
        make: impl FnOnce(&mut Work<'_>) -> Result<Vec<Made>, NotMade>,
        what: &What,
        kind: Kind,
        sources: &[(&str, &[u8])],
        key: Option<&str>,
    ) -> Result<Trial, NotMade> {
        let cancel = CancelToken::new();
        ask_until(make, what, kind, sources, key, &cancel, |_| {})
    }

    /// The same, which `cancel` ends, and which tells `hear` how far it is.
    pub fn ask_until(
        make: impl FnOnce(&mut Work<'_>) -> Result<Vec<Made>, NotMade>,
        what: &What,
        kind: Kind,
        sources: &[(&str, &[u8])],
        key: Option<&str>,
        cancel: &CancelToken,
        mut hear: impl FnMut(f32),
    ) -> Result<Trial, NotMade> {
        let folder = tempfile::tempdir().expect("a folder");
        let put = |(index, (name, bytes)): (usize, &(&str, &[u8]))| {
            let place = folder.path().join(format!("from{index}"));
            fs::create_dir(&place).expect("a folder");
            let place = place.join(name);
            fs::write(&place, bytes).expect("it is written");
            place
        };
        let sources: Vec<PathBuf> = sources.iter().enumerate().map(put).collect();
        let into = folder.path().join("into");
        fs::create_dir(&into).expect("a folder");
        let key: Vec<Password> = key.map(password).into_iter().collect();
        let mut told = 0.0;
        let mut tell = |share: f32| {
            assert!((told..=1.0).contains(&share), "{share} after {told}");
            told = share;
            hear(share);
        };
        let made = make(&mut Work {
            what,
            kind,
            sources: &sources,
            passwords: &key,
            into: &into,
            tell: &mut tell,
            cancel,
        });
        match made {
            Ok(made) => {
                for one in &made {
                    assert!(one.path.starts_with(&into) && one.path.exists());
                }
                Ok(Trial { folder, made })
            }
            Err(why) => {
                assert_eq!(listed(&into), [""; 0], "{why:?} left something");
                Err(why)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, What};

    #[test]
    fn a_file_is_read_up_to_a_size_only() {
        let read = |most| {
            let make = match most {
                9 => |work: &mut Work<'_>| bytes(work, 0, 9).map(|_| Vec::new()),
                _ => |work: &mut Work<'_>| bytes(work, 0, 10).map(|_| Vec::new()),
            };
            let trial = trial::ask(make, &What::Text, Kind::Pdf, &[("a", &[1; 10])], None);
            trial.map(|_| ())
        };
        assert_eq!(read(10), Ok(()));
        assert_eq!(read(9), Err(NotMade::TooLarge));
    }

    #[test]
    fn what_is_no_file_is_not_read() {
        let folder = tempfile::tempdir().expect("a folder");
        let sources = [folder.path().join("none"), folder.path().to_owned()];
        let work = Work {
            what: &What::Text,
            kind: Kind::Pdf,
            sources: &sources,
            passwords: &[],
            into: folder.path(),
            tell: &mut |_| {},
            cancel: &CancelToken::new(),
        };
        for index in 0..sources.len() {
            assert!(matches!(bytes(&work, index, 10), Err(NotMade::Io { .. })));
        }
    }
}
