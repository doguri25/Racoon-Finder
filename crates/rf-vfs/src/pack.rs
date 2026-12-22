//! Making an archive: what a job says of the archive it wants, and how it hands over the items.
//!
//! A job walks the folders, asks, counts and stops; whoever knows the format writes. The two meet
//! here: the job opens the file ([`MakeStream`]), [`Provider::pack`](crate::Provider::pack) starts an
//! archive in it, and the job gives each item to the [`Packing`] in turn.
//!
//! An archive that is there already is changed in the same way: a new one is made with what stays of
//! it ([`Changes`]), takes what is added, and goes in its place.

use std::fmt::Debug;
use std::io::{self, Read, Seek, Write};

use rf_core::{Entry, Result, VPath};
use serde::{Deserialize, Serialize};

use crate::provider::{LinkTarget, Password};

/// A new file that is written, read again and gone back in while it is made.
pub trait MakeStream: Read + Write + Seek + Send + Debug {
    /// Ends the file where the stream stands: what was written behind it goes.
    fn cut(&mut self) -> io::Result<()>;

    /// Flushes and closes the stream. Only after this returns `Ok` is the data durable; dropping
    /// the stream without it promises nothing.
    fn finish(self: Box<Self>) -> Result<()>;
}

/// How a [`MakeStream`] is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MakeMode {
    /// Makes the file; one that is there already is never touched.
    New,
    /// The same, and nobody else may read the file until it is told who may: it is to take the
    /// place of one that may be private.
    Private,
    /// Goes on with a file that was made so before, from its start.
    Again,
}

/// What an archive can be made as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PackFormat {
    #[default]
    #[serde(rename = "zip")]
    Zip,
    #[serde(rename = "7z")]
    SevenZ,
    #[serde(rename = "tar")]
    Tar,
    #[serde(rename = "tar.gz")]
    TarGz,
    #[serde(rename = "tar.xz")]
    TarXz,
    #[serde(rename = "tar.zst")]
    TarZst,
}

impl PackFormat {
    pub const ALL: [PackFormat; 6] = [
        PackFormat::Zip,
        PackFormat::SevenZ,
        PackFormat::Tar,
        PackFormat::TarGz,
        PackFormat::TarXz,
        PackFormat::TarZst,
    ];

    /// What the name of such a file ends in, after the dot.
    pub const fn ending(self) -> &'static str {
        match self {
            PackFormat::Zip => "zip",
            PackFormat::SevenZ => "7z",
            PackFormat::Tar => "tar",
            PackFormat::TarGz => "tar.gz",
            PackFormat::TarXz => "tar.xz",
            PackFormat::TarZst => "tar.zst",
        }
    }

    /// Whether it can be locked with a password.
    pub const fn takes_password(self) -> bool {
        matches!(self, PackFormat::Zip | PackFormat::SevenZ)
    }

    /// Whether the password can lock the names in it too.
    pub const fn hides_names(self) -> bool {
        matches!(self, PackFormat::SevenZ)
    }

    /// Whether it can be made smaller at the cost of time. A plain tar packs nothing, and there
    /// is one way alone to make zstd.
    pub const fn has_strength(self) -> bool {
        !matches!(self, PackFormat::Tar | PackFormat::TarZst)
    }
}

/// How hard to try to make the archive small.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strength {
    /// Not at all: the items are put together.
    Store,
    Fast,
    #[default]
    Normal,
    Best,
}

impl Strength {
    pub const ALL: [Strength; 4] = [
        Strength::Store,
        Strength::Fast,
        Strength::Normal,
        Strength::Best,
    ];
}

/// Whether an archive is locked, and with what. Where this is written (the journal of a job), the
/// password is not: it is read back as [`Lock::Forgotten`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum Lock {
    #[default]
    None,
    With {
        password: Password,
        /// Whether the names are locked too ([`PackFormat::hides_names`]).
        names: bool,
    },
    /// It was to be locked with a password that nobody knows now. No archive is made with this:
    /// it would be an open one.
    Forgotten,
}

impl Lock {
    /// Whether the archive is, or was to be, locked.
    pub fn is_locked(&self) -> bool {
        *self != Lock::None
    }

    pub fn password(&self) -> Option<&Password> {
        match self {
            Lock::With { password, .. } => Some(password),
            Lock::None | Lock::Forgotten => None,
        }
    }
}

impl From<bool> for Lock {
    fn from(locked: bool) -> Lock {
        if locked { Lock::Forgotten } else { Lock::None }
    }
}

impl From<Lock> for bool {
    fn from(lock: Lock) -> bool {
        lock.is_locked()
    }
}

/// How an archive is made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackHow {
    pub format: PackFormat,
    pub strength: Strength,
    pub lock: Lock,
}

/// What is to be different in an archive that is there already.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// The items that go, a folder with all that is in it.
    pub gone: Vec<VPath>,
    /// The items that get another place in the archive, each with the new one; a folder takes along
    /// what is in it. What is at the new place now goes or moves as well.
    pub renamed: Vec<(VPath, VPath)>,
    /// Whether more is put in then. An archive that is locked takes it locked, and needs its
    /// password for that.
    pub adds: bool,
    /// What no listing shows of the archive stays when the items it belongs to go: they are taken out
    /// to be somewhere else, and it is not there.
    pub unseen_stays: bool,
}

/// Why an item did not go into the archive.
#[derive(Debug)]
pub enum PackError {
    /// The item cannot: it could not be read, or the format cannot hold it. It has left nothing
    /// in the archive, which can take the next.
    Item(io::Error),
    /// The archive cannot be written any more (its disk is full, say), and is of no use.
    Archive(io::Error),
}

/// An archive as it is being made. A name is the way to an item from the root of the archive, and
/// is given to one item alone; what is in a folder is given after the folder.
pub trait Packing: Send + Debug {
    fn dir(&mut self, name: &[String], entry: &Entry) -> Result<(), PackError>;

    fn link(
        &mut self,
        name: &[String],
        entry: &Entry,
        target: &LinkTarget,
    ) -> Result<(), PackError>;

    /// Puts what `from` gives into the archive, all of it: the size in `entry` is what is expected
    /// and no more than that. `mode` is who may do what with the file, where that is known.
    fn file(
        &mut self,
        name: &[String],
        entry: &Entry,
        mode: Option<u32>,
        from: &mut dyn Read,
    ) -> Result<(), PackError>;

    /// Writes what is left and gives the file back, which is the archive then and has nothing
    /// behind it. It is durable only once the caller has finished it.
    fn finish(self: Box<Self>) -> io::Result<Box<dyn MakeStream>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_never_written() {
        let how = PackHow {
            lock: Lock::With {
                password: Password::new("비밀"),
                names: true,
            },
            ..PackHow::default()
        };
        let written = serde_json::to_string(&how).expect("written");
        assert_eq!(
            written,
            r#"{"format":"zip","strength":"normal","lock":true}"#
        );
        let back: PackHow = serde_json::from_str(&written).expect("read");
        assert_eq!(back.lock, Lock::Forgotten);
        assert!(!format!("{how:?}").contains("비밀"));

        let open = serde_json::to_string(&PackHow::default()).expect("written");
        let back: PackHow = serde_json::from_str(&open).expect("read");
        assert_eq!(back, PackHow::default());
    }
}
