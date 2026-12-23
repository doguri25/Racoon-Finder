#![allow(
    unsafe_code,
    reason = "PDFKit's document, the copy of a locked one, and the print operation it makes"
)]

//! Printing on macOS: `PDFKit` opens the file and makes the print operation
//! (`printOperationForPrintInfo:scalingMode:autoRotate:`), whose sheet hangs at the app's window
//! (`runOperationModalForWindow:…`). The system prints from there on, on the main thread, with a
//! panel of its own that tells how far it is.

use std::ffi::CStr;
use std::io;
use std::ptr::{self, NonNull};

use objc2::AnyThread as _;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::NSPrintInfo;
use objc2_core_foundation::{CFData, CFMutableData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGContext, CGDataConsumer, CGDataProvider, CGPDFBox, CGPDFContextClose, CGPDFContextCreate,
    CGPDFDocument, CGPDFPage,
};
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
    let document = read(bytes).ok_or_else(|| refused("the system does not read the file"))?;
    // SAFETY: a plain question to the live document.
    if !unsafe { document.isLocked() } {
        return Ok(document);
    }
    let password = password.unwrap_or_default();
    if unlocks(&document, password) {
        return Ok(document);
    }
    let copy = unlocked(bytes, password.as_bytes()).and_then(|locked| drawn_anew(&locked));
    copy.and_then(|copy| read(&copy))
        .ok_or_else(|| refused("the system does not unlock the file"))
}

fn read(bytes: &[u8]) -> Option<Retained<PDFDocument>> {
    let data = NSData::with_bytes(bytes);
    // SAFETY: `data` is a copy of the bytes, which the document keeps.
    unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
}

fn unlocks(document: &PDFDocument, password: &str) -> bool {
    let password = NSString::from_str(password);
    // SAFETY: the live document takes a copy of the live string.
    unsafe { document.unlockWithPassword(&password) }
}

/// The locked PDF file in `bytes`, opened with the bytes of its password. `PDFKit` opens no file
/// whose password has a letter outside ASCII, and takes letters, not bytes.
fn unlocked(bytes: &[u8], password: &[u8]) -> Option<CFRetained<CGPDFDocument>> {
    let password = [password, &[0]].concat();
    let password = CStr::from_bytes_with_nul(&password).ok()?;
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(bytes)))?;
    let document = CGPDFDocument::with_provider(Some(&provider))?;
    let password = NonNull::new(password.as_ptr().cast_mut())?;
    // SAFETY: the live document reads the string up to its NUL, and writes nothing to it.
    let opens = unsafe { CGPDFDocument::unlock_with_password(Some(&document), password) };
    opens.then_some(document)
}

/// The pages of `document` as a PDF file without a lock, which is never written to a disk. What
/// lies over the pages (notes, the fields of a form) is not in it.
fn drawn_anew(document: &CGPDFDocument) -> Option<Vec<u8>> {
    let file = CFMutableData::new(None, 0)?;
    let consumer = CGDataConsumer::with_cf_data(Some(&file))?;
    // SAFETY: each page says how large it is, and there is nothing to tell of the file.
    let canvas = unsafe { CGPDFContextCreate(Some(&consumer), ptr::null(), None) }?;
    let canvas = Some(&*canvas);
    for number in 1..=CGPDFDocument::number_of_pages(Some(document)) {
        let page = CGPDFDocument::page(Some(document), number)?;
        let CGSize { width, height } = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox).size;
        let turned = CGPDFPage::rotation_angle(Some(&page)) % 180 != 0;
        let area = CGRect {
            origin: CGPoint::default(),
            size: if turned {
                CGSize::new(height, width)
            } else {
                CGSize::new(width, height)
            },
        };
        let upright = CGPDFPage::drawing_transform(Some(&page), CGPDFBox::CropBox, area, 0, true);
        // SAFETY: the rectangle lives until the page has begun.
        unsafe { CGContext::begin_page(canvas, &raw const area) };
        CGContext::concat_ctm(canvas, upright);
        CGContext::draw_pdf_page(canvas, Some(&page));
        CGContext::end_page(canvas);
    }
    CGPDFContextClose(canvas);
    Some(file.to_vec())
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
                ptr::null_mut(),
            );
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    /// Which locks the system opens: with `PDFKit`, and with the bytes of the password as UTF-8
    /// and, where it can be written so, as Latin-1.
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
            let kit = read(bytes).is_some_and(|document| unlocks(&document, password));
            let utf8 = unlocked(bytes, password.as_bytes()).is_some();
            let latin: Option<Vec<u8>> = password
                .chars()
                .map(|letter| u8::try_from(u32::from(letter)).ok())
                .collect();
            let latin = latin.is_some_and(|password| unlocked(bytes, &password).is_some());
            let pages = opened(bytes, Some(password)).map(|document| {
                // SAFETY: a plain question to the live document.
                unsafe { document.pageCount() }
            });
            all &= pages.as_ref().is_ok_and(|pages| *pages == 1);
            let _ = writeln!(found, "{name}: {kit} {utf8} {latin} {pages:?}");
        }
        assert!(all, "PDFKit, UTF-8, Latin-1, pages\n{found}");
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
