#![allow(
    unsafe_code,
    reason = "the shell's associations and the security zones of files need FFI"
)]

//! Windows: the preview handler registered for an extension, and the zone a file is of.

use std::ffi::OsString;
use std::path::Path;

use windows::Win32::System::Com::IServiceProvider;
use windows::Win32::System::Com::Urlmon::{
    CoInternetCreateSecurityManager, IInternetSecurityManager, MUTZ_DONT_UNESCAPE,
    MUTZ_DONT_USE_CACHE, MUTZ_ISFILE,
};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_DEFAULTTOSTAR, ASSOCF_NOTRUNCATE, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::Handler;
use crate::shell::enter_apartment;
use crate::thumbs::ThumbOutcome;
use crate::win_util::wide;

pub(super) const DRAWS_PAGES: bool = false;
pub(super) const HAS_HANDLERS: bool = true;

/// What a preview handler is registered under (`IPreviewHandler`'s interface).
const PREVIEWS: PCWSTR = w!("{8895b1c6-b41f-4c1c-a562-0d564250836f}");
/// The last zone that is not the internet's (`URLZONE_TRUSTED`): before it are this computer and
/// the local network.
const LAST_TRUSTED: u32 = 2;

pub(super) fn handler_of(extension: &str) -> Option<Handler> {
    let extension = wide(&OsString::from(format!(".{extension}")));
    // A class with its braces and the 0 after it is 39 long.
    let mut class = [0_u16; 64];
    let mut length = u32::try_from(class.len()).ok()?;
    // SAFETY: both names end in 0 and outlive the call, and `length` says how much `class` holds.
    let found = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_DEFAULTTOSTAR | ASSOCF_NOTRUNCATE,
            ASSOCSTR_SHELLEXTENSION,
            PCWSTR(extension.as_ptr()),
            PREVIEWS,
            Some(PWSTR(class.as_mut_ptr())),
            &raw mut length,
        )
    };
    found.ok().ok()?;
    let end = class.iter().position(|unit| *unit == 0)?;
    Handler::of(&String::from_utf16(&class[..end]).ok()?)
}

pub(super) fn is_trusted(path: &Path) -> bool {
    zone_of(path).is_ok_and(|zone| zone <= LAST_TRUSTED)
}

/// The zone the file at `path` is of: the one its mark says, or that of the server it is on.
fn zone_of(path: &Path) -> std::io::Result<u32> {
    let _com = enter_apartment()?;
    let mut manager: Option<IInternetSecurityManager> = None;
    // SAFETY: no provider of services; the manager is written to a live variable.
    unsafe { CoInternetCreateSecurityManager(None::<&IServiceProvider>, &raw mut manager, 0) }?;
    let manager = manager.ok_or_else(|| std::io::Error::other("no security manager"))?;
    let path = wide(path.as_os_str());
    let mut zone = u32::MAX;
    // SAFETY: a call on a live interface, with a path that ends in 0 and outlives it, and a live
    // variable for the answer.
    unsafe {
        manager.MapUrlToZone(
            PCWSTR(path.as_ptr()),
            &raw mut zone,
            // Windows remembers what it said of a path, for all programs, and forgets it only when it
            // has written the mark itself: a file let through since would stay one of the internet.
            MUTZ_ISFILE | MUTZ_DONT_UNESCAPE | MUTZ_DONT_USE_CACHE,
        )
    }?;
    Ok(zone)
}

pub(super) fn first_page(_path: &Path, _side: u32) -> ThumbOutcome {
    ThumbOutcome::None
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;

    use super::*;

    /// As a browser marks what it downloads, and as 차단 해제 lets it through.
    #[test]
    fn a_downloaded_file_is_not_trusted_until_it_is_let_through() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("받은 #1 100%.rtf");
        fs::write(&file, b"{\\rtf1 a}").unwrap();
        let mark = dir.path().join("받은 #1 100%.rtf:Zone.Identifier");
        assert!(is_trusted(&file));
        fs::write(&mark, b"[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        assert!(!is_trusted(&file));
        fs::remove_file(&mark).unwrap();
        assert!(is_trusted(&file));
        // What each mark says here goes to the log: a system without a local network of its own may
        // take that zone for the internet's.
        for id in 0..=4 {
            fs::write(&mark, format!("[ZoneTransfer]\r\nZoneId={id}\r\n")).unwrap();
            let zone = zone_of(&file);
            let _ = writeln!(std::io::stderr(), "a mark of zone {id}: {zone:?}");
            assert!(id != 4 || !is_trusted(&file));
        }
    }
}
