//! The app's version: `major.minor.patch`, nothing more.

use std::fmt;

/// A version of the app, `x.y.z`. Release tags carry a `v` in front (`v0.7.1`), and only such
/// tags are releases (see [`parse_releases`](crate::parse_releases)). A pre-release or
/// build suffix (`0.7.1-rc.1`, `0.7.1+abc`) is not a version here: the app's own versions never
/// have one, and a tag with one is not a release the app updates to.
///
/// The order is the numbers' order, major first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    /// `x.y.z` or `vx.y.z`: three decimal numbers without signs, spaces or leading zeros (a
    /// lone `0` is fine). Anything else is `None`.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.');
        let major = number(parts.next()?)?;
        let minor = number(parts.next()?)?;
        let patch = number(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version::new(major, minor, patch))
    }
}

/// One part of a version: digits only, and no leading zero, so that each version has one
/// spelling (`0.7.1`, never `0.07.1`).
fn number(part: &str) -> Option<u64> {
    let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits || (part.len() > 1 && part.starts_with('0')) {
        return None;
    }
    part.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}
