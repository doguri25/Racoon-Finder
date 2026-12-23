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
        let password = NSString::from_str(password.unwrap_or_default());
        // SAFETY: the live document takes a copy of the live string.
        if !unsafe { document.unlockWithPassword(&password) } {
            return Err(refused("the system does not unlock the file"));
        }
    }
    Ok(document)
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
    use super::*;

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
