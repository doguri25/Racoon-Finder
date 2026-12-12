//! GitHub's list of releases (`GET /repos/{owner}/{repo}/releases`), and the one to update to.

use serde::Deserialize;

use crate::error::cut;
use crate::{UpdateError, Version};

/// A published release whose tag is a [`Version`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The version its tag names.
    pub version: Version,
    /// The tag itself, `v0.7.1`.
    pub tag: String,
    /// Its page on GitHub (`html_url`), where people download it by hand. Always a release page
    /// on github.com: `https://github.com/…/releases/tag/…`.
    pub page: String,
    /// GitHub's pre-release mark. A pre-release is a new version all the same: the demo's
    /// releases are all pre-releases, and channels come with 1.0.
    pub prerelease: bool,
    /// Its files.
    pub assets: Vec<Asset>,
}

impl Release {
    /// The release's file named `name`.
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// Where it downloads from (`browser_download_url`).
    pub url: String,
    /// Its size in bytes, as GitHub gives it.
    pub size: u64,
}

/// The fields of a release that the app reads. GitHub's other fields are ignored.
#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    html_url: String,
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

/// The releases in GitHub's answer to `GET /repos/{owner}/{repo}/releases`, in its order
/// (newest first). Left out:
/// - drafts;
/// - releases whose tag is not `v` and a [`Version`] (`0.7.1`, `v0.7.2-rc.1`, `nightly`);
/// - releases whose page is not a release page on github.com (`https://github.com/…` with
///   `/releases/tag/` in it): the app opens the page, and it must not send people to another site
///   or to a file. The repository's name is not checked: once it is renamed or moved, GitHub
///   still answers the old name's list, with pages under the new name.
///
/// An answer that is not a list of releases is [`UpdateError::Format`].
pub fn parse_releases(json: &[u8]) -> Result<Vec<Release>, UpdateError> {
    let raw: Vec<RawRelease> = serde_json::from_slice(json)
        .map_err(|e| UpdateError::Format(format!("the release list: {}", cut(&e.to_string()))))?;
    Ok(raw
        .into_iter()
        .filter(|release| {
            !release.draft
                && release.tag_name.starts_with('v')
                && release.html_url.starts_with("https://github.com/")
                && release.html_url.contains("/releases/tag/")
        })
        .filter_map(|release| {
            Some(Release {
                version: Version::parse(&release.tag_name)?,
                tag: release.tag_name,
                page: release.html_url,
                prerelease: release.prerelease,
                assets: release
                    .assets
                    .into_iter()
                    .map(|asset| Asset {
                        name: asset.name,
                        url: asset.browser_download_url,
                        size: asset.size,
                    })
                    .collect(),
            })
        })
        .collect())
}

/// The release with the highest version above `current`, pre-releases included. Of two with the
/// same version, the first in the list (GitHub's newest).
pub fn newest(releases: &[Release], current: Version) -> Option<&Release> {
    releases
        .iter()
        .filter(|release| release.version > current)
        .fold(None, |best: Option<&Release>, release| match best {
            Some(best) if best.version >= release.version => Some(best),
            _ => Some(release),
        })
}
