//! Error types shared across crates. The `Display` text is English for logs;
//! the UI maps the variant to a localized message.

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

/// The coarse category callers branch on, without matching every [`Error`] variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The file or folder does not exist.
    NotFound,
    /// The OS refused access to the item.
    PermissionDenied,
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
    /// The OS interrupted the call; a retry may work.
    Interrupted,
    /// The file is larger than the file system allows.
    FileTooLarge,
    /// The operation is not supported for this item, provider or system.
    Unsupported,
    /// The operation was cancelled.
    Cancelled,
    /// The archive's list or the item is locked, and no password was given for it.
    PasswordNeeded,
    /// The password given for the archive does not open it.
    PasswordWrong,
    /// The archive is damaged ([`ArchiveProblem::Damaged`]).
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
            Self::Io { source, .. } => {
                if let Some(problem) = ArchiveProblem::of(source) {
                    return problem.kind();
                }
                #[cfg(windows)]
                if let Some(kind) = windows_code_kind(source) {
                    return kind;
                }
                io_kind(source.kind())
            }
            Self::Path(_) => ErrorKind::InvalidPath,
            Self::Unsupported(_) => ErrorKind::Unsupported,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::MissingEnv(_) => ErrorKind::Other,
        }
    }
}

/// The category of a std I/O error kind.
fn io_kind(kind: std::io::ErrorKind) -> ErrorKind {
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
