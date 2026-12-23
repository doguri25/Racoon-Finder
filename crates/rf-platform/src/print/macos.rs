#![allow(
    unsafe_code,
    reason = "PDFKit's document and the print operation it makes"
)]

//! Printing on macOS: `PDFKit` opens the file and makes the print operation
//! (`printOperationForPrintInfo:scalingMode:autoRotate:`), whose sheet hangs at the app's window
//! (`runOperationModalForWindow:…`). The system prints from there on, on the main thread, with a
//! panel of its own that tells how far it is.

use std::io;

use objc2::AnyThread as _;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::NSPrintInfo;
use objc2_foundation::{NSData, NSString};
use objc2_pdf_kit::{PDFDocument, PDFPrintScalingMode};

use super::{Pages, Printed, Prints, Wish};
use crate::dnd::content_view;
use crate::shell::Owner;

pub const PRINTS: Prints = Prints::Pdf;

pub fn print_pages(_owner: Owner, _wish: &Wish<'_>, _pages: &mut dyn Pages) -> io::Result<Printed> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "macOS prints the file itself",
    ))
}

/// The PDF file in `bytes`, opened by the system.
fn opened(bytes: &[u8], password: Option<&str>) -> io::Result<Retained<PDFDocument>> {
    let refused = |why| io::Error::new(io::ErrorKind::InvalidData, why);
    let data = NSData::with_bytes(bytes);
    // SAFETY: `data` is a copy of the bytes, which the document keeps.
    let document = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
        .ok_or_else(|| refused("the system does not read the file"))?;
    // SAFETY: a plain question to the live document.
    if unsafe { document.isLocked() } {
        let password = password.unwrap_or_default();
        if !spelled(password).iter().any(|it| unlocks(&document, it)) {
            return Err(refused("the system does not unlock the file"));
        }
    }
    Ok(document)
}

/// `password` as the system may want it: as it is, and each byte of its UTF-8 as a letter, which
/// is what a file is locked with where the system takes the letters for those of Latin-1.
fn spelled(password: &str) -> [String; 2] {
    let bytes = password.bytes().map(char::from).collect();
    [password.to_owned(), bytes]
}

fn unlocks(document: &PDFDocument, password: &str) -> bool {
    let password = NSString::from_str(password);
    // SAFETY: the live document takes a copy of the live string.
    unsafe { document.unlockWithPassword(&password) }
}

pub fn print_pdf(
    owner: Owner,
    title: &str,
    bytes: &[u8],
    password: Option<&str>,
) -> io::Result<()> {
    let (main, view) = content_view(owner)?;
    let window = view
        .window()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the view has no window"))?;
    autoreleasepool(|_| {
        let document = opened(bytes, password)?;
        let info = NSPrintInfo::sharedPrintInfo();
        // SAFETY: on the main thread; the operation keeps the document and the settings.
        let operation = unsafe {
            document.printOperationForPrintInfo_scalingMode_autoRotate(
                Some(&info),
                PDFPrintScalingMode::PageScaleDownToFit,
                true,
                main,
            )
        }
        .ok_or_else(|| io::Error::other("the system does not print the file"))?;
        operation.setJobTitle(Some(&NSString::from_str(title)));
        // SAFETY: nobody is told of the end: there is no delegate, no selector, and no context. The
        // window lives while its owner is used, and the system keeps the operation while it runs.
        unsafe {
            operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &window,
                None,
                None,
                std::ptr::null_mut(),
            );
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    /// Which locks the system opens, and with which spelling of the password.
    #[test]
    fn the_system_opens_each_kind_of_lock() {
        let files: [(&str, &[u8], &str); 7] = [
            (
                "rc4",
                include_bytes!("../../../rf-preview/tests/pdf/rc4.pdf"),
                "key1",
            ),
            (
                "aes128",
                include_bytes!("../../../rf-preview/tests/pdf/aes128.pdf"),
                "key1",
            ),
            ("r5", include_bytes!("../../tests/pdf/r5-key1.pdf"), "key1"),
            ("r6", include_bytes!("../../tests/pdf/r6-key1.pdf"), "key1"),
            (
                "r6 latin",
                include_bytes!("../../tests/pdf/r6-latin.pdf"),
                "clé",
            ),
            (
                "r5 korean",
                include_bytes!("../../tests/pdf/r5-korean.pdf"),
                "열쇠 1",
            ),
            (
                "r6 korean",
                include_bytes!("../../../rf-preview/tests/pdf/aes256.pdf"),
                "열쇠 1",
            ),
        ];
        let mut found = String::new();
        let mut all = true;
        for (name, bytes, password) in files {
            let [plain, bytewise] = spelled(password);
            let apart = NSString::from_str(password).decomposedStringWithCanonicalMapping();
            let ways = [plain, bytewise, apart.to_string()];
            let opens = ways.map(|way| {
                // SAFETY: as in `opened`.
                let document = unsafe {
                    PDFDocument::initWithData(PDFDocument::alloc(), &NSData::with_bytes(bytes))
                };
                document.is_some_and(|document| unlocks(&document, &way))
            });
            all &= opens[0] || opens[1];
            let _ = writeln!(found, "{name}: {opens:?}");
        }
        assert!(all, "as it is, byte by byte, apart\n{found}");
    }

    #[test]
    fn the_system_opens_a_locked_file_with_its_password() {
        let locked = include_bytes!("../../../rf-preview/tests/pdf/aes256.pdf");
        let document = opened(locked, Some("열쇠 1")).expect("it opens");
        // SAFETY: a plain question to the live document.
        assert_eq!(unsafe { document.pageCount() }, 1);
        for wrong in [None, Some("other")] {
            let refused = opened(locked, wrong).map(drop).map_err(|e| e.kind());
            assert_eq!(refused, Err(io::ErrorKind::InvalidData));
        }
        let broken = opened(b"no PDF file", None).map(drop);
        assert_eq!(
            broken.map_err(|e| e.kind()),
            Err(io::ErrorKind::InvalidData)
        );
    }
}
