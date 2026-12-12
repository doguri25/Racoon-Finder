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
    /// A local file or folder could not be made, read, written or removed, or a place to save
    /// to is not a plain file in a folder.
    #[error("file error: {0}")]
    Io(String),
    /// The app stopped the transfer (see [`Curl::with_stop`](crate::Curl::with_stop)); what it
    /// had written is removed.
    #[error("the download was stopped")]
    Stopped,
}

/// How many characters of an answer, a URL or curl's words an error carries.
const SHORT: usize = 200;

/// `text`, cut after [`SHORT`] characters with "…" when it is longer: an error never carries a
/// whole answer or a whole URL into the log.
pub(crate) fn cut(text: &str) -> String {
    match text.char_indices().nth(SHORT) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_between_characters() {
        assert_eq!(cut("short"), "short");
        let exact = "a".repeat(SHORT);
        assert_eq!(cut(&exact), exact);
        // Two bytes a character: the cut falls between characters, never inside one.
        let long = "\u{e9}".repeat(10_000);
        let short = cut(&long);
        assert_eq!(short.chars().count(), SHORT + 1);
        assert!(short.ends_with("\u{e9}\u{2026}"));
    }
}
