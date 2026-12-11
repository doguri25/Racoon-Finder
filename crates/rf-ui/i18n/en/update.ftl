# Updates (PRD 4.3): the check of View ▸ Settings ▸ Updates, the window of a new version, the
# download and the install. $app: the name of the app. $new, $current: versions (0.7.1).

## The window of a new version

update-title = New Version
update-message = A new version is out: { $app } { $new } (you have { $current }).
# The one line that says why the install is not offered.
update-why-unsigned = This version can't be installed automatically. Get it from the download page.
update-why-invalid = This version's signature couldn't be verified, so it won't be installed automatically.
update-why-page-only = This copy can't update itself. Get the new version from the download page.
update-install-button = Install and Restart
update-page-button = Download Page
update-later-button = Later
# When the download ends while another window or a dialog shows: asked once more before the app
# quits.
update-downloaded = The new version is downloaded. Install it and restart now?

## Notices

# When Check Now found no newer version.
update-latest = You have the latest version ({ $current }).
# $why: one of the update-error-* below.
update-check-failed = Couldn't check for a new version: { $why }
update-downloading = Downloading the new version…
update-download-failed = Couldn't download the new version: { $why }
# $reason: what the system said, in English.
update-installer-failed = Couldn't start the installer, so the app stays open: { $reason }
update-page-failed = Couldn't open the download page: { $reason }
# $reason of update-page-failed: the address the release gave isn't a GitHub release page.
update-not-release-page = the address isn't a release page on GitHub
# What the window says while the installer starts. Once it has, the app quits.
update-starting = Starting the new version's installer…

## Why a check or a download failed, by the kind of error

update-error-curl = curl wasn't found on this system
update-error-network = the server couldn't be reached (the network, a proxy or the server)
update-error-format = the server's answer couldn't be read
update-error-signature = the signature doesn't match
update-error-version = the version doesn't match
update-error-mismatch = the downloaded file doesn't match the signed list
update-error-io = a file couldn't be read or written
update-error-stopped = it was stopped
