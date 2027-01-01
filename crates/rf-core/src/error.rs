//! Error types shared across crates. The `Display` text is English for logs;
//! the UI maps the variant to a localized message.

use crate::os::Os;
use crate::vpath::VPath;

/// Why a path string or `OsStr` could not become a `VPath`.
///
/// The `String` payloads are lossy renderings of the offending input.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PathError {
    #[error("path is empty")]
    Empty,
    #[error("path contains a NUL character")]
    Nul,
    #[error("path is not absolute: {0}")]
    NotAbsolute(String),
    #[error("unknown path scheme `{0}`")]
    UnknownScheme(String),
    #[error("invalid escape sequence in `{0}`")]
    InvalidEscape(String),
    #[error("invalid name `{0}`")]
    InvalidName(String),
    #[error("unsupported path form: {0}")]
    Unsupported(String),
}

/// Shorthand for results that fail with the shared [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The error type shared by every crate.
///
/// Match on [`Error::kind`] to decide what to do (retry, skip, ask about a
/// conflict, pick UI text); the `Display` text is English for logs only.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An I/O operation failed on `path`. `op` names the failed operation,
    /// for example `"open"` or `"create_dir_all"`.
    #[error("{op} failed for {path}: {source}")]
    Io {
        op: &'static str,
        path: VPath,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Path(#[from] PathError),
    #[error("environment variable {0} is not set; cannot locate the app data folders")]
    MissingEnv(&'static str),
    #[error("not supported: {0}")]
    Unsupported(String),
    #[error("operation cancelled")]
    Cancelled,
}

/// What is wrong with an archive, or with an item in it. A reader of an archive gives it as an
/// [`std::io::Error`] (`problem.into()`), so that it comes through a stream that is read, and
/// [`Error::kind`] finds it there again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ArchiveProblem {
    #[error("a password is needed")]
    PasswordNeeded,
    #[error("the password is wrong")]
    PasswordWrong,
    /// The bytes are not what the format says they are: cut off, changed, or never an archive.
    #[error("the archive is damaged")]
    Damaged,
    /// An item gives more bytes than it says, or than its packed bytes can mean in earnest.
    #[error("the item unpacks to far more than it should")]
    Swells,
    /// The archive's file is not the one that was listed any more.
    #[error("the archive has changed since it was read")]
    Changed,
    /// A part of an archive that is in several files is not there. The path of the error is the
    /// part's.
    #[error("a part of the archive is missing")]
    PartMissing,
}

impl ArchiveProblem {
    /// The category of this problem.
    pub const fn kind(self) -> ErrorKind {
        match self {
            Self::PasswordNeeded => ErrorKind::PasswordNeeded,
            Self::PasswordWrong => ErrorKind::PasswordWrong,
            Self::Damaged => ErrorKind::Damaged,
            Self::Swells => ErrorKind::Swells,
            Self::Changed => ErrorKind::ArchiveChanged,
            Self::PartMissing => ErrorKind::PartMissing,
        }
    }

    /// The problem an I/O error carries, if it is one of an archive.
    pub fn of(error: &std::io::Error) -> Option<ArchiveProblem> {
        error.get_ref()?.downcast_ref::<ArchiveProblem>().copied()
    }
}

impl From<ArchiveProblem> for std::io::Error {
    fn from(problem: ArchiveProblem) -> Self {
        std::io::Error::other(problem)
    }
}

/// What went wrong with a server. A connection to one gives it as an [`std::io::Error`]
/// (`problem.into()`), as an [`ArchiveProblem`] comes, and [`Error::kind`] finds it there again. The
/// texts are all the app's own: nothing a server wrote is in them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum RemoteProblem {
    /// The server wants a password, and there is none here.
    #[error("the server needs a password")]
    LoginNeeded,
    /// The server does not take the user name or the password.
    #[error("the server refused the login")]
    LoginRefused,
    /// Who the server is, or that it is talked to in the clear, was not agreed to. No password was sent.
    #[error("the server is not trusted")]
    NotTrusted,
    #[error("there is no server of that name")]
    NoHost,
    /// Nothing answers at the port, or something that speaks another language.
    #[error("the server does not offer this service")]
    NotThatService,
    /// The server only has ways of encryption that are not safe any more.
    #[error("the server's encryption is too old")]
    TooOld,
    /// The key file cannot be read, or its passphrase is another one.
    #[error("the key file cannot be used")]
    BadKeyFile,
    /// The connection is gone, or ended before all had come.
    #[error("the connection to the server is lost")]
    Lost,
    /// The server answers too slowly, or not at all.
    #[error("the server did not answer in time")]
    Slow,
    /// The server does not do it, and its answer says no better reason.
    #[error("the server refused it")]
    Refused,
    /// The server's answer makes no sense, or is larger than any in earnest.
    #[error("the server's answer makes no sense")]
    Odd,
}

impl RemoteProblem {
    /// The category of this problem.
    pub const fn kind(self) -> ErrorKind {
        match self {
            Self::LoginNeeded => ErrorKind::PasswordNeeded,
            Self::LoginRefused | Self::BadKeyFile => ErrorKind::PasswordWrong,
            Self::NotTrusted => ErrorKind::NotTrusted,
            Self::NoHost => ErrorKind::NoHost,
            Self::NotThatService => ErrorKind::NotThatService,
            Self::TooOld => ErrorKind::TooOld,
            Self::Lost => ErrorKind::Disconnected,
            Self::Slow => ErrorKind::TimedOut,
            Self::Refused => ErrorKind::PermissionDenied,
            Self::Odd => ErrorKind::Damaged,
        }
    }

    /// The problem an I/O error carries, if it is one of a server.
    pub fn of(error: &std::io::Error) -> Option<RemoteProblem> {
        error.get_ref()?.downcast_ref::<RemoteProblem>().copied()
    }
}

impl From<RemoteProblem> for std::io::Error {
    fn from(problem: RemoteProblem) -> Self {
        std::io::Error::other(problem)
    }
}

/// The coarse category callers branch on, without matching every [`Error`] variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The file or folder does not exist.
    NotFound,
    /// The OS refused access to the item.
    PermissionDenied,
    /// macOS keeps what is in the folder or the file from the app until the user lets it in, in the
    /// system's settings (전체 디스크 접근 권한): the item's own permissions have no say.
    PrivacyDenied,
    /// The name is already taken.
    AlreadyExists,
    /// Any [`PathError`] (`PathError::Unsupported` too), or a name Windows rejected as invalid.
    InvalidPath,
    /// A path component that must be a folder is not one.
    NotADirectory,
    /// The operation needs something other than a folder but found one.
    IsADirectory,
    /// The folder must be empty and is not.
    DirectoryNotEmpty,
    /// The volume is full or a disk quota is used up.
    StorageFull,
    /// The volume is read-only.
    ReadOnly,
    /// A rename cannot move the item to another volume; copy and delete instead.
    CrossesDevices,
    /// Another process holds the item open or locked; a later retry may work.
    Busy,
    /// The operation took too long, for example on a network share.
    TimedOut,
    /// The drive or the network location is not there: pulled out, switched off, or out of reach.
    Disconnected,
    /// Who the server is was not agreed to ([`RemoteProblem::NotTrusted`]).
    NotTrusted,
    /// There is no server of that name ([`RemoteProblem::NoHost`]).
    NoHost,
    /// The server does not offer this kind of connection ([`RemoteProblem::NotThatService`]).
    NotThatService,
    /// The server's ways of encryption are too old ([`RemoteProblem::TooOld`]).
    TooOld,
    /// The OS interrupted the call; a retry may work.
    Interrupted,
    /// The file is larger than the file system allows.
    FileTooLarge,
    /// The operation is not supported for this item, provider or system.
    Unsupported,
    /// The operation was cancelled.
    Cancelled,
    /// The archive's list or the item is locked, and no password was given for it, or a server wants
    /// one.
    PasswordNeeded,
    /// The password given for the archive does not open it, or a server does not take the login.
    PasswordWrong,
    /// The archive is damaged ([`ArchiveProblem::Damaged`]), or what a server says makes no sense
    /// ([`RemoteProblem::Odd`]).
    Damaged,
    /// An item of an archive unpacks to far more than it should ([`ArchiveProblem::Swells`]).
    Swells,
    /// The archive has changed since it was read ([`ArchiveProblem::Changed`]).
    ArchiveChanged,
    /// A part of an archive in several files is missing ([`ArchiveProblem::PartMissing`]).
    PartMissing,
    /// There is not enough memory, or an item asks for more than it may have.
    OutOfMemory,
    /// Anything else: [`Error::MissingEnv`] and I/O errors no variant above covers.
    Other,
}

impl Error {
    /// Builds an [`Error::Io`] for the failed operation `op` on `path`.
    pub fn io(op: &'static str, path: VPath, source: std::io::Error) -> Self {
        Self::Io { op, path, source }
    }

    /// The category of this error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Io { op, source, .. } => {
                if let Some(problem) = ArchiveProblem::of(source) {
                    return problem.kind();
                }
                if let Some(problem) = RemoteProblem::of(source) {
                    return problem.kind();
                }
                #[cfg(windows)]
                if let Some(kind) = windows_code_kind(source) {
                    return kind;
                }
                let code = source.raw_os_error();
                if code.is_some_and(|code| says_gone(Os::CURRENT, code)) {
                    return ErrorKind::Disconnected;
                }
                if code.is_some_and(|code| kept_private(Os::CURRENT, op, code)) {
                    return ErrorKind::PrivacyDenied;
                }
                io_kind(source.kind())
            }
            Self::Path(_) => ErrorKind::InvalidPath,
            Self::Unsupported(_) => ErrorKind::Unsupported,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::MissingEnv(_) => ErrorKind::Other,
        }
    }

    /// What went wrong with a server, where that is what this tells of. Some kinds are an archive's
    /// too, and the words for the two are not the same.
    pub fn remote_problem(&self) -> Option<RemoteProblem> {
        match self {
            Self::Io { source, .. } => RemoteProblem::of(source),
            _ => None,
        }
    }

    /// Whether this may have come of a drive that was pulled out or a network location that went out
    /// of reach, though the system says something as good as "it did not work". A bad spot on a disk
    /// says the same: whether the drive is there has to be looked at.
    pub fn may_be_gone(&self) -> bool {
        let Self::Io { source, .. } = self else {
            return false;
        };
        let code = source.raw_os_error();
        code.is_some_and(|code| hints_at_gone(Os::CURRENT, code))
    }
}

/// Whether the system `os` says with the error `code` that a drive or a network location is not
/// there.
fn says_gone(os: Os, code: i32) -> bool {
    match os {
        // ERROR_NOT_READY, ERROR_DEV_NOT_EXIST, ERROR_UNEXP_NET_ERR, ERROR_NETNAME_DELETED,
        // ERROR_NO_SUCH_DEVICE, ERROR_FILE_INVALID (the volume of an open file is another one now),
        // ERROR_NO_MEDIA_IN_DRIVE, ERROR_DEVICE_NOT_CONNECTED, ERROR_CONNECTION_UNAVAIL,
        // ERROR_NETWORK_UNREACHABLE, ERROR_HOST_UNREACHABLE, ERROR_CONNECTION_ABORTED,
        // ERROR_DEVICE_REMOVED
        Os::Windows => matches!(
            code,
            21 | 55 | 59 | 64 | 433 | 1006 | 1112 | 1167 | 1201 | 1231 | 1232 | 1236 | 1617
        ),
        // ENXIO, ENODEV, EHOSTDOWN
        Os::MacOs => matches!(code, 6 | 19 | 64),
        // ENXIO, ENODEV, EHOSTDOWN, ENOMEDIUM
        Os::Other => matches!(code, 6 | 19 | 112 | 123),
    }
}

/// Whether the system `os` says with the error `code` of `op` that the app may not read there until
/// the user lets it. macOS says `EPERM` for it, and `EACCES` where the item's own permissions
/// refuse. It says `EPERM` of a locked item too, or one of the system's own, that is to be changed:
/// so only the operations that read count.
fn kept_private(os: Os, op: &str, code: i32) -> bool {
    let reads = matches!(
        op,
        "read_dir" | "list_trash" | "open_read" | "open_read_back" | "stat"
    );
    os == Os::MacOs && reads && code == 1
}

/// Whether the error `code` of the system `os` may mean that ([`Error::may_be_gone`]).
fn hints_at_gone(os: Os, code: i32) -> bool {
    match os {
        // ERROR_INVALID_DRIVE, ERROR_GEN_FAILURE, ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME,
        // ERROR_SEM_TIMEOUT, ERROR_IO_DEVICE
        Os::Windows => matches!(code, 15 | 31 | 53 | 67 | 121 | 1117),
        // EIO
        Os::MacOs | Os::Other => code == 5,
    }
}

/// The category of a std I/O error kind.
pub fn io_kind(kind: std::io::ErrorKind) -> ErrorKind {
    use std::io::ErrorKind as Io;

    // `io::ErrorKind::InvalidFilename` is stable only since 1.87, above the MSRV; on
    // Windows `windows_code_kind` covers it by OS code.
    match kind {
        Io::NotFound => ErrorKind::NotFound,
        Io::PermissionDenied => ErrorKind::PermissionDenied,
        Io::AlreadyExists => ErrorKind::AlreadyExists,
        Io::NotADirectory => ErrorKind::NotADirectory,
        Io::IsADirectory => ErrorKind::IsADirectory,
        Io::DirectoryNotEmpty => ErrorKind::DirectoryNotEmpty,
        Io::StorageFull | Io::QuotaExceeded => ErrorKind::StorageFull,
        Io::ReadOnlyFilesystem => ErrorKind::ReadOnly,
        Io::CrossesDevices => ErrorKind::CrossesDevices,
        Io::ResourceBusy => ErrorKind::Busy,
        Io::TimedOut => ErrorKind::TimedOut,
        Io::HostUnreachable
        | Io::NetworkUnreachable
        | Io::NetworkDown
        | Io::NotConnected
        | Io::ConnectionReset
        | Io::ConnectionAborted
        | Io::StaleNetworkFileHandle => ErrorKind::Disconnected,
        Io::Interrupted => ErrorKind::Interrupted,
        Io::FileTooLarge => ErrorKind::FileTooLarge,
        Io::OutOfMemory => ErrorKind::OutOfMemory,
        Io::Unsupported => ErrorKind::Unsupported,
        _ => ErrorKind::Other,
    }
}

/// Windows OS codes that std files under no stable kind the MSRV can name
/// (`Uncategorized`, or `InvalidFilename` from 1.87).
#[cfg(windows)]
fn windows_code_kind(error: &std::io::Error) -> Option<ErrorKind> {
    match error.raw_os_error()? {
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        32 | 33 => Some(ErrorKind::Busy),
        // ERROR_INVALID_NAME, ERROR_BAD_PATHNAME, ERROR_FILENAME_EXCED_RANGE
        123 | 161 | 206 => Some(ErrorKind::InvalidPath),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_errors_of_a_lost_drive_are_told_apart() {
        // A drive that was pulled out, by each system.
        assert!(says_gone(Os::Windows, 1167)); // ERROR_DEVICE_NOT_CONNECTED
        assert!(says_gone(Os::Windows, 64)); // ERROR_NETNAME_DELETED
        assert!(says_gone(Os::MacOs, 6)); // ENXIO
        assert!(says_gone(Os::MacOs, 64)); // EHOSTDOWN
        assert!(says_gone(Os::Other, 19)); // ENODEV
        assert!(says_gone(Os::Other, 112)); // EHOSTDOWN
        // The numbers of one system mean something else on another: ENONET of Linux is 64, and
        // ERROR_DISK_FULL of Windows is 112.
        assert!(!says_gone(Os::Other, 64));
        assert!(!says_gone(Os::Windows, 112));
        // What happens to a file on a drive that is there: not found, denied, taken, in use, full.
        for code in [2, 3, 5, 32, 33, 39, 80, 112, 183] {
            assert!(!says_gone(Os::Windows, code), "{code}");
        }
        for code in [1, 2, 13, 16, 17, 28, 30] {
            for os in [Os::MacOs, Os::Other] {
                assert!(!says_gone(os, code) && !hints_at_gone(os, code), "{code}");
            }
        }
        // A bad spot on a disk says the same as a drive that is pulled out in the middle of a read.
        assert!(hints_at_gone(Os::Windows, 1117)); // ERROR_IO_DEVICE
        assert!(hints_at_gone(Os::MacOs, 5) && hints_at_gone(Os::Other, 5)); // EIO
        assert!(!hints_at_gone(Os::Windows, 5)); // ERROR_ACCESS_DENIED
    }

    #[test]
    fn what_macos_keeps_private_is_told_from_what_its_permissions_refuse() {
        const EPERM: i32 = 1;
        const EACCES: i32 = 13;
        for op in [
            "read_dir",
            "list_trash",
            "open_read",
            "open_read_back",
            "stat",
        ] {
            assert!(kept_private(Os::MacOs, op, EPERM), "{op}");
            assert!(!kept_private(Os::MacOs, op, EACCES), "{op}");
            // Elsewhere the number means something else, or nothing the user can allow.
            assert!(!kept_private(Os::Other, op, EPERM), "{op}");
            assert!(!kept_private(Os::Windows, op, EPERM), "{op}");
        }
        // A locked item, or one of the system's own, is no matter of the settings.
        for op in ["delete", "rename", "create_dir", "finish"] {
            assert!(!kept_private(Os::MacOs, op, EPERM), "{op}");
        }
        // And the kind says so on the system the tests run on.
        let path = VPath::local(std::env::temp_dir()).expect("a local path");
        let of =
            |op, code| Error::io(op, path.clone(), std::io::Error::from_raw_os_error(code)).kind();
        if cfg!(unix) {
            assert_eq!(of("read_dir", EACCES), ErrorKind::PermissionDenied);
            assert_eq!(of("delete", EPERM), ErrorKind::PermissionDenied);
            let read = if cfg!(target_os = "macos") {
                ErrorKind::PrivacyDenied
            } else {
                ErrorKind::PermissionDenied
            };
            assert_eq!(of("read_dir", EPERM), read);
        }
    }
}
