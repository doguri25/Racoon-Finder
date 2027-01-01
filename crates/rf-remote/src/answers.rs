//! What the answers of a server mean. The errors of the crates that speak with it end here: they have the
//! server's own words in them, which are for no log and no person. Only the kind goes on.

use std::{fmt, io};

use rf_core::{Error, PathError, RemoteProblem, VPath};

use crate::stop::Why;

/// "It did not work", where the server has one answer for everything. What is there tells the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unclear {
    /// It is not allowed when nothing else explains it.
    #[cfg(any(test, feature = "ftp"))]
    Denied,
    Refused,
}

impl fmt::Display for Unclear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the server gave no reason")
    }
}

impl std::error::Error for Unclear {}

impl From<Unclear> for io::Error {
    fn from(unclear: Unclear) -> Self {
        io::Error::other(unclear)
    }
}

/// The error a status of SFTP is. `russh-sftp` makes a 4 of every number above 8.
#[cfg(any(test, feature = "sftp"))]
pub(crate) fn sftp(status: u32) -> io::Error {
    match status {
        2 => io::ErrorKind::NotFound.into(),
        3 => io::ErrorKind::PermissionDenied.into(),
        4 => Unclear::Refused.into(),
        6 | 7 => RemoteProblem::Lost.into(),
        8 => io::ErrorKind::Unsupported.into(),
        _ => RemoteProblem::Odd.into(),
    }
}

/// The error an answer of FTP is, to another command than those that sign in.
#[cfg(any(test, feature = "ftp"))]
pub(crate) fn ftp(code: u32) -> io::Error {
    match code {
        421 | 425 | 426 | 451 => RemoteProblem::Lost.into(),
        450 | 550 => Unclear::Denied.into(),
        452 | 552 => io::ErrorKind::StorageFull.into(),
        500 | 502 | 504 => io::ErrorKind::Unsupported.into(),
        530 => RemoteProblem::LoginRefused.into(),
        532 => io::ErrorKind::PermissionDenied.into(),
        501 | 503 | 505..=599 => RemoteProblem::Refused.into(),
        _ => RemoteProblem::Odd.into(),
    }
}

/// The error a status of HTTP is, where it is one.
#[cfg_attr(
    not(any(test, feature = "dav")),
    allow(dead_code, reason = "only `WebDAV` speaks it")
)]
pub(crate) fn http(status: u16) -> io::Error {
    match status {
        401 => RemoteProblem::LoginRefused.into(),
        403 => io::ErrorKind::PermissionDenied.into(),
        // 409: the folder that it is to be in is not there.
        404 | 409 => io::ErrorKind::NotFound.into(),
        // 405: of `MKCOL`, something has that name.
        405 | 412 => io::ErrorKind::AlreadyExists.into(),
        501 => io::ErrorKind::Unsupported.into(),
        502..=504 => RemoteProblem::Lost.into(),
        507 => io::ErrorKind::StorageFull.into(),
        400..=499 => RemoteProblem::Refused.into(),
        _ => RemoteProblem::Odd.into(),
    }
}

/// What went wrong, without a word of the server's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Cancelled,
    /// The server or the way there.
    Server(RemoteProblem),
    /// The item, or the disk of this computer.
    Item(io::ErrorKind),
    Unclear(Unclear),
    /// The name cannot be written there.
    Name,
}

impl Fault {
    /// What `error` of a session is, whose connection was ended for `why`.
    pub(crate) fn of(error: &io::Error, why: Option<Why>) -> Fault {
        match why {
            Some(Why::Cancelled) => return Self::Cancelled,
            Some(Why::Slow) => return Self::Server(RemoteProblem::Slow),
            Some(Why::Ended) => return Self::Server(RemoteProblem::Lost),
            None => {}
        }
        if let Some(problem) = RemoteProblem::of(error) {
            return Self::Server(problem);
        }
        let inner = error.get_ref();
        if let Some(unclear) = inner.and_then(|inner| inner.downcast_ref::<Unclear>()) {
            return Self::Unclear(*unclear);
        }
        if let Some(Error::Cancelled) = inner.and_then(|inner| inner.downcast_ref::<Error>()) {
            return Self::Cancelled;
        }
        Self::of_kind(error.kind())
    }

    fn of_kind(kind: io::ErrorKind) -> Fault {
        use io::ErrorKind as Io;

        match kind {
            Io::NotFound
            | Io::PermissionDenied
            | Io::AlreadyExists
            | Io::NotADirectory
            | Io::IsADirectory
            | Io::DirectoryNotEmpty
            | Io::StorageFull
            | Io::QuotaExceeded
            | Io::ReadOnlyFilesystem
            | Io::FileTooLarge
            | Io::ResourceBusy
            | Io::OutOfMemory
            | Io::Unsupported => Self::Item(kind),
            Io::InvalidInput => Self::Name,
            Io::TimedOut | Io::WouldBlock => Self::Server(RemoteProblem::Slow),
            Io::ConnectionRefused
            | Io::ConnectionReset
            | Io::ConnectionAborted
            | Io::NotConnected
            | Io::BrokenPipe
            | Io::UnexpectedEof
            | Io::HostUnreachable
            | Io::NetworkUnreachable
            | Io::NetworkDown
            | Io::AddrNotAvailable => Self::Server(RemoteProblem::Lost),
            // What nobody knows is no success, and who knows what comes next on that connection.
            _ => Self::Server(RemoteProblem::Odd),
        }
    }

    /// Whether the connection it came from is of no use after it.
    pub(crate) fn ends_connection(self) -> bool {
        match self {
            Self::Cancelled => true,
            Self::Server(problem) => problem != RemoteProblem::Refused,
            Self::Item(_) | Self::Unclear(_) | Self::Name => false,
        }
    }

    /// Whether the server only said that it did not work, so that what is there has to tell why.
    pub(crate) fn says_nothing(self) -> bool {
        matches!(
            self,
            Self::Unclear(_) | Self::Server(RemoteProblem::Refused)
        )
    }

    /// The error of a stream.
    pub(crate) fn into_io(self) -> io::Error {
        match self {
            Self::Cancelled => io::Error::other(Error::Cancelled),
            Self::Server(problem) => problem.into(),
            Self::Item(kind) => kind.into(),
            #[cfg(any(test, feature = "ftp"))]
            Self::Unclear(Unclear::Denied) => io::ErrorKind::PermissionDenied.into(),
            Self::Unclear(Unclear::Refused) => RemoteProblem::Refused.into(),
            Self::Name => io::ErrorKind::InvalidInput.into(),
        }
    }

    /// The error of `op` on `path`.
    pub(crate) fn into_error(self, op: &'static str, path: &VPath) -> Error {
        match self {
            Self::Cancelled => Error::Cancelled,
            Self::Name => {
                let name = path.shown_name().unwrap_or_default();
                Error::Path(PathError::InvalidName(name.to_string_lossy().into_owned()))
            }
            fault => Error::io(op, path.clone(), fault.into_io()),
        }
    }
}

impl From<io::ErrorKind> for Fault {
    fn from(kind: io::ErrorKind) -> Self {
        Self::Item(kind)
    }
}

impl From<RemoteProblem> for Fault {
    fn from(problem: RemoteProblem) -> Self {
        Self::Server(problem)
    }
}

#[cfg(test)]
mod tests {
    use rf_core::ErrorKind;

    use super::*;

    fn told(error: &io::Error) -> ErrorKind {
        let path = VPath::parse("remote://0123456789abcdef/a").unwrap();
        Fault::of(error, None).into_error("stat", &path).kind()
    }

    #[test]
    fn every_answer_has_a_meaning() {
        use ErrorKind as Kind;

        for (status, kind) in [
            (2, Kind::NotFound),
            (3, Kind::PermissionDenied),
            (4, Kind::PermissionDenied),
            (5, Kind::Damaged),
            (6, Kind::Disconnected),
            (7, Kind::Disconnected),
            (8, Kind::Unsupported),
            (99, Kind::Damaged),
        ] {
            assert_eq!(told(&sftp(status)), kind, "SFTP {status}");
        }
        for (code, kind) in [
            (421, Kind::Disconnected),
            (425, Kind::Disconnected),
            (426, Kind::Disconnected),
            (451, Kind::Disconnected),
            (452, Kind::StorageFull),
            (500, Kind::Unsupported),
            (502, Kind::Unsupported),
            (504, Kind::Unsupported),
            (522, Kind::PermissionDenied),
            (530, Kind::PasswordWrong),
            (532, Kind::PermissionDenied),
            (550, Kind::PermissionDenied),
            (552, Kind::StorageFull),
            (553, Kind::PermissionDenied),
            (226, Kind::Damaged),
            (999, Kind::Damaged),
        ] {
            assert_eq!(told(&ftp(code)), kind, "FTP {code}");
        }
        for (status, kind) in [
            (401, Kind::PasswordWrong),
            (403, Kind::PermissionDenied),
            (404, Kind::NotFound),
            (405, Kind::AlreadyExists),
            (409, Kind::NotFound),
            (412, Kind::AlreadyExists),
            (423, Kind::PermissionDenied),
            (500, Kind::Damaged),
            (501, Kind::Unsupported),
            (502, Kind::Disconnected),
            (503, Kind::Disconnected),
            (504, Kind::Disconnected),
            (507, Kind::StorageFull),
            (301, Kind::Damaged),
            (200, Kind::Damaged),
        ] {
            assert_eq!(told(&http(status)), kind, "HTTP {status}");
        }
    }

    #[test]
    fn the_connection_is_used_on_only_after_what_says_nothing_of_it() {
        for (error, ends) in [
            (sftp(2), false),
            (sftp(4), false),
            (ftp(553), false),
            (sftp(7), true),
            (sftp(5), true),
            (io::Error::from(io::ErrorKind::UnexpectedEof), true),
            (io::Error::other("no such thing"), true),
        ] {
            assert_eq!(Fault::of(&error, None).ends_connection(), ends, "{error}");
        }
        // Whoever ended it knows better than the error that came of it.
        let error = sftp(2);
        assert_eq!(Fault::of(&error, Some(Why::Cancelled)), Fault::Cancelled);
        let slow = Fault::Server(RemoteProblem::Slow);
        assert_eq!(Fault::of(&error, Some(Why::Slow)), slow);
    }
}
