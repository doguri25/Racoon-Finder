//! One connection to one server, as each protocol makes it. All that is the same for every one of them
//! (which connection does what, what is done again, what is said of an error) is done outside.
//!
//! What a session gives back is a stranger's word: names and sizes are as the server sent them. Its errors
//! are of `std::io`, and the text in them may be the server's: only their kind, or the
//! [`RemoteProblem`](rf_core::RemoteProblem) or [`Unclear`](crate::answers::Unclear) in them, goes on from
//! here. An answer that the session does not know is an error.

use std::fmt::Debug;
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::time::SystemTime;

use rf_core::{Entry, Secret};
use rf_vfs::DiskSpace;

use crate::profile::{Print, Profile};
use crate::stop::Stop;

/// A place on the server: the names from its top folder on, as the server writes them. None is empty, `.`
/// or `..`, and none has a `/` or a NUL in it. A line break can be in one: where that is the end of a
/// command, the session refuses it.
#[derive(Clone, Copy)]
pub(crate) struct At<'a>(pub(crate) &'a [Vec<u8>]);

/// An item of a list. The name in `entry` is not looked at.
pub(crate) struct RawEntry {
    pub(crate) name: Vec<u8>,
    pub(crate) entry: Entry,
}

/// The size of a file of which the server does not tell how long it is.
pub(crate) const UNTOLD: u64 = u64::MAX;

/// The size of what a session told of, where the server has said it.
pub(crate) fn size_of(there: &Entry) -> Option<u64> {
    (there.size != UNTOLD).then_some(there.size)
}

/// A connection to a server that somebody has signed in to. Every call blocks, until its [`Stop`] is
/// pulled at the latest.
pub(crate) trait Session: Send + Debug {
    /// Finds out whether the server is there and lets this person in. Only an error that ends the connection
    /// says that it is not so.
    fn greet(&mut self) -> io::Result<()> {
        self.stat(At(&[])).map(drop)
    }

    /// Gives each item of the folder `dir`, but not the folder itself (`.`) and the one above it (`..`),
    /// which some servers put in their lists. A link is one, whatever it leads to. When `each` fails, the
    /// list ends with its error, and the connection is not used again. Each item is given when it comes: for
    /// who waits for the connection it is the sign that the server is at work.
    fn list(
        &mut self,
        dir: At<'_>,
        each: &mut dyn FnMut(RawEntry) -> io::Result<()>,
    ) -> io::Result<()>;

    /// What is at `at`, asked anew: a link itself. What must be a link and not a folder is never said to
    /// be one: a delete goes into folders. The size can be [`UNTOLD`].
    fn stat(&mut self, at: At<'_>) -> io::Result<Entry>;

    /// What is at the end of the links at `at`.
    fn stat_following(&mut self, at: At<'_>) -> io::Result<Entry>;

    /// The target of a link, as the server writes it. `Unsupported` where nothing tells.
    fn read_link(&mut self, at: At<'_>) -> io::Result<Vec<u8>>;

    fn make_dir(&mut self, at: At<'_>) -> io::Result<()>;

    /// Renames. With `replace` the server puts it in the place of a file that is there in one go; where it
    /// cannot, that is an error and nothing has changed. Without, `to` was not there a moment ago.
    fn rename(&mut self, from: At<'_>, to: At<'_>, replace: bool) -> io::Result<()>;

    /// The tag of the file `at`, which is another one once it has changed. None where the server has none.
    fn tag(&mut self, _: At<'_>) -> io::Result<Option<String>> {
        Ok(None)
    }

    /// As [`rename`](Self::rename) with `replace`, but only for a file that has the tag `tag` still: any other
    /// is `AlreadyExists`. Called only where [`tag`](Self::tag) has given one.
    fn replace_tagged(&mut self, from: At<'_>, to: At<'_>, _: &str) -> io::Result<()> {
        self.rename(from, to, true)
    }

    /// Removes one item: with `dir` a folder that is empty, which has to be made sure of where the server
    /// would take along what is in it; else one that is no folder. A link goes, and what it leads to stays.
    fn remove(&mut self, at: At<'_>, dir: bool) -> io::Result<()>;

    /// Reads the file `at` from the byte `from` on.
    fn read(self: Box<Self>, at: At<'_>, from: u64) -> Opened<Box<dyn Download>>;

    /// Writes the file `at`, of `len` bytes in all where that is known.
    fn write(self: Box<Self>, at: At<'_>, how: Put, len: Option<u64>) -> Opened<Box<dyn Upload>>;

    /// Has the server copy a file to where nothing is. `false`, without asking it, where it cannot.
    fn copy_here(&mut self, from: At<'_>, to: At<'_>) -> io::Result<bool>;

    /// `false` where the server cannot, or the protocol.
    fn set_modified(&mut self, at: At<'_>, time: SystemTime) -> io::Result<bool>;

    /// The room where `at` is, where the server tells.
    fn room(&mut self, at: At<'_>) -> io::Result<Option<DiskSpace>>;

    fn can(&self) -> Can;
}

/// How a file is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Put {
    /// It was not there a moment ago.
    New,
    /// From its start on, in the place of what it has.
    Empty,
    /// From this byte on; what it has after that goes.
    From(u64),
}

/// What a server can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Can {
    /// Whether it has said that its names are UTF-8.
    pub(crate) says_utf8: bool,
    pub(crate) keeps_times: bool,
    /// Whether it may copy a file by itself.
    pub(crate) copies: bool,
    /// Where a begun file can be gone on with: how much of what was written last may not have come when
    /// the connection broke. None where it cannot, as in the middle of a file.
    pub(crate) resumes: Option<u64>,
}

/// On failure the session comes back when it is still of use, as after a file that may not be read.
pub(crate) type Opened<T> = Result<T, (io::Error, Option<Box<dyn Session>>)>;

/// A file on its way here. Dropped before its end, it takes the connection with it.
pub(crate) trait Download: Read + Send + Debug {
    /// How long the whole file is, as the server said when it was asked for.
    fn len(&self) -> Option<u64>;

    /// Throws away some of what comes before the part that was asked for, from a server that gives no parts,
    /// and says how much. 0 when there is nothing of that. Whoever calls this until then sees that
    /// something moves.
    fn skip(&mut self) -> io::Result<u64> {
        Ok(0)
    }

    /// Whether its end is another one than that of a connection that breaks. Where it is not, only the size
    /// of the file tells whether all of it has come.
    fn has_an_end(&self) -> bool {
        true
    }

    /// Called after the last byte. It succeeds only when the server says that this was all of it.
    fn finish(self: Box<Self>) -> io::Result<Box<dyn Session>>;
}

/// A file on its way there. Dropped before its end, it takes the connection with it.
pub(crate) trait Upload: Write + Send + Debug {
    /// `true` when the server has all that was written.
    fn checkpoint(&mut self) -> io::Result<bool>;

    /// Before a [`checkpoint`](Self::checkpoint): waits until the server has said of some more of what was
    /// written that it is there, and says how much. 0 when nothing is to be waited for.
    fn settle(&mut self) -> io::Result<u64> {
        Ok(0)
    }

    /// Once everything was written: sends some of what was only kept here until then, and says how much. 0
    /// when that was all.
    fn push(&mut self) -> io::Result<u64> {
        Ok(0)
    }

    fn finish(self: Box<Self>) -> io::Result<Box<dyn Session>>;
}

/// Makes the connections.
pub(crate) trait Opens: Send + Sync + Debug {
    /// Connects and signs in. Who the server is comes first: what is not agreed to is told with
    /// [`Found::ask`] and fails with `NotTrusted`, before a name or a secret is sent.
    ///
    /// Without a secret where one is needed this fails with `LoginNeeded`, after having looked who the
    /// server is. A port at which nobody is fails with `ConnectionRefused`, and one at which somebody
    /// speaks another language with `NotThatService`.
    fn open(&self, to: &Target<'_>, stop: &Stop) -> io::Result<Box<dyn Session>>;

    /// What was kept for the next connection goes: to the server of `profile`, or to all of them.
    fn hang_up(&self, _: Option<&Profile>) {}
}

/// Where to connect to, and as whom.
pub(crate) struct Target<'a> {
    pub(crate) profile: &'a Profile,
    pub(crate) secret: Option<&'a Secret>,
    pub(crate) found: &'a dyn Found,
}

/// Hears what is found out on the way in.
pub(crate) trait Found {
    /// There is a connection to this address. What comes now has its own time.
    fn met(&self, address: IpAddr);

    /// A person has to say whether to go on.
    fn ask(&self, question: Question);

    /// The server has this print, which was agreed to, or which the system vouches for.
    fn trusts(&self, print: Print);
}

/// What a person has to decide before anything is sent to a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    /// Others can read along, the password too.
    Plain,
    /// The key of the server, which was never connected to before.
    Unknown(Print),
    /// The certificate of the server, which the system does not vouch for.
    Unverified(Print),
    /// The key or the certificate is another one than before.
    Changed { was: Print, now: Print },
}
