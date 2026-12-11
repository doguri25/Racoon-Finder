//! What can go wrong with a check or a download.

/// Why a check or a download did not succeed, by kind. The text in a variant is for the log;
/// the app words the kind for people.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
    /// There is no curl where the system keeps it (Windows before 10 1803, a Linux without it).
    #[error("curl is not where the system keeps it")]
    NoCurl,
    /// The transfer failed or was refused: no network, a proxy, TLS or an HTTP error, an address
    /// that is not https, or an answer over its size limit.
    #[error("download failed: {0}")]
    Network(String),
    /// An answer is not in the form GitHub's release list or the signed list has.
    #[error("unexpected answer: {0}")]
    Format(String),
    /// The signed list's signature is not 64 bytes, or not one the key made.
    #[error("bad signature: {0}")]
    Signature(String),
    /// The signed list is not for the release's version, or not for a version above this one.
    #[error("wrong version: {0}")]
    Version(String),
    /// A downloaded file's size or SHA-256 is not the one the signed list gives.
    #[error("downloaded file does not match the signed list: {0}")]
    Mismatch(String),
    /// A local file or folder could not be made, read, written or removed.
    #[error("file error: {0}")]
    Io(String),
}
