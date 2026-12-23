#![allow(
    unsafe_code,
    reason = "the system's print dialog, and the pages drawn on a printer by GDI"
)]

//! Printing on Windows. The dialog is the system's (`PrintDlgExW`), over the app's window
//! ([`Owner`]) and on the calling thread, which gets COM as the dialog wants. How many copies there
//! are, and whether they are collated, is the driver's (`PD_USEDEVMODECOPIESANDCOLLATE`): each page
//! is sent once. A band of a page goes there by `StretchDIBits`, as a bitmap of 24 bits whose lowest
//! row comes first, which every driver takes.

use std::ffi::OsStr;
use std::io;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_PRINT_CANCELLED, GlobalFree, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, DIB_RGB_COLORS, DeleteDC,
    GET_DEVICE_CAPS_INDEX, GetDeviceCaps, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, SRCCOPY,
    SetStretchBltMode, StretchDIBits, VERTRES,
};
use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::Win32::UI::Controls::Dialogs::{
    PD_ALLPAGES, PD_CURRENTPAGE, PD_HIDEPRINTTOFILE, PD_NOSELECTION, PD_PAGENUMS, PD_RESULT_PRINT,
    PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEXW, PRINTPAGERANGE, PrintDlgExW,
    START_PAGE_GENERAL,
};
use windows::core::PCWSTR;

use super::{Dib, Pages, Paper, Place, Press, Printed, Prints, Wish, named, print_with};
use crate::shell::{Owner, enter_apartment, owner_window};
use crate::win_util::{to_io, wide};

pub const PRINTS: Prints = Prints::Pages;

/// How many ranges of pages the dialog takes.
const RANGES: usize = 32;

pub fn print_pages(owner: Owner, wish: &Wish<'_>, pages: &mut dyn Pages) -> io::Result<Printed> {
    let _com = enter_apartment()?;
    match ask(owner, wish)? {
        Some((printer, chosen)) => printer.print(wish.title, None, &chosen, pages),
        None => Ok(Printed::Not),
    }
}

pub fn print_pdf(
    _owner: Owner,
    _title: &str,
    _bytes: &[u8],
    _password: Option<&str>,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows prints pictures of the pages",
    ))
}

/// The length of a structure, as the system wants it told.
fn size<T>() -> u32 {
    u32::try_from(size_of::<T>()).unwrap_or(u32::MAX)
}

/// The printer and the pages the user chooses in the system's dialog; `None` when they choose not
/// to print.
fn ask(owner: Owner, wish: &Wish<'_>) -> io::Result<Option<(Printer, Vec<usize>)>> {
    let owner = owner_window(owner)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no window to ask over"))?;
    let number = |number: usize| u32::try_from(number).unwrap_or(u32::MAX);
    let mut ranges = [PRINTPAGERANGE::default(); RANGES];
    let mut asked = PRINTDLGEXW {
        lStructSize: size::<PRINTDLGEXW>(),
        hwndOwner: owner,
        Flags: PD_ALLPAGES
            | PD_NOSELECTION
            | PD_HIDEPRINTTOFILE
            | PD_RETURNDC
            | PD_USEDEVMODECOPIESANDCOLLATE,
        nMaxPageRanges: number(RANGES),
        lpPageRanges: ranges.as_mut_ptr(),
        nMinPage: 1,
        nMaxPage: number(wish.pages),
        nCopies: 1,
        nStartPage: START_PAGE_GENERAL,
        ..PRINTDLGEXW::default()
    };
    // SAFETY: `asked` is the structure of this length, with room for `RANGES` ranges, and both
    // outlive the call, which returns once the dialog is closed; it has no template, callback or
    // pages of its own. The owner is only a handle, which user32 checks before using.
    let shown = unsafe { PrintDlgExW(&raw mut asked) };
    // Whatever came of it, what it made is this function's to give back.
    let printer = (!asked.hDC.is_invalid()).then(|| Printer(asked.hDC));
    for memory in [asked.hDevMode, asked.hDevNames] {
        if !memory.is_invalid() {
            // SAFETY: the dialog made it for its caller, and nothing uses it any more. The answer
            // of a free that went well is an empty handle, which the binding calls an error.
            let _ = unsafe { GlobalFree(Some(memory)) };
        }
    }
    shown.map_err(|error| to_io(&error))?;
    if asked.dwResultAction != PD_RESULT_PRINT {
        return Ok(None);
    }
    let printer = printer.ok_or_else(|| io::Error::other("the dialog gave no printer"))?;
    let chosen = if asked.Flags.contains(PD_CURRENTPAGE) {
        vec![wish.current]
    } else if asked.Flags.contains(PD_PAGENUMS) {
        let count = usize::try_from(asked.nPageRanges).unwrap_or(0).min(RANGES);
        let ranges: Vec<(u32, u32)> = ranges[..count]
            .iter()
            .map(|range| (range.nFromPage, range.nToPage))
            .collect();
        named(&ranges, wish.pages)
    } else {
        (0..wish.pages).collect()
    };
    Ok(Some((printer, chosen)))
}

/// A printer, let go when this goes.
struct Printer(HDC);

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: the device context is this value's own.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

impl Printer {
    /// Prints the `chosen` pages under the name `title`, into the file `output` for a printer that
    /// writes one.
    fn print(
        &self,
        title: &str,
        output: Option<&Path>,
        chosen: &[usize],
        pages: &mut dyn Pages,
    ) -> io::Result<Printed> {
        let title = wide(OsStr::new(title));
        let output = output.map(|path| wide(path.as_os_str()));
        let about = DOCINFOW {
            cbSize: i32::try_from(size_of::<DOCINFOW>()).unwrap_or(i32::MAX),
            lpszDocName: PCWSTR(title.as_ptr()),
            lpszOutput: PCWSTR(output.as_ref().map_or(std::ptr::null(), Vec::as_ptr)),
            ..DOCINFOW::default()
        };
        // SAFETY: the printer is live, and the strings, which end with NUL, outlive the call.
        let begun = went_well(unsafe { StartDocW(self.0, &raw const about) });
        let printed = begun.and_then(|()| {
            let mut job = Job {
                printer: self,
                goes_on: true,
            };
            let printed = print_with(&mut job, chosen, pages)?;
            if printed != Printed::Not {
                job.end()?;
            }
            Ok(printed)
        });
        match printed {
            // In the list of the printer, or in the question of one that writes a file for its name.
            Err(error) if cancelled(&error) => Ok(Printed::Not),
            printed => printed,
        }
    }
}

/// Whether the user stopped the printing.
fn cancelled(error: &io::Error) -> bool {
    let is = |code: WIN32_ERROR| error.raw_os_error() == i32::try_from(code.0).ok();
    is(ERROR_CANCELLED) || is(ERROR_PRINT_CANCELLED)
}

/// What the answer `answer` of a call of GDI says: one that is not above 0 tells of an error.
fn went_well(answer: i32) -> io::Result<()> {
    if answer > 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// A document on its way to the printer: taken back when this goes before its end.
struct Job<'a> {
    printer: &'a Printer,
    goes_on: bool,
}

impl Job<'_> {
    /// The document is whole.
    fn end(mut self) -> io::Result<()> {
        self.goes_on = false;
        // SAFETY: a document was started on the live printer.
        went_well(unsafe { EndDoc(self.printer.0) })
    }
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        if self.goes_on {
            // SAFETY: a document was started on the live printer, and did not end.
            let _ = unsafe { AbortDoc(self.printer.0) };
        }
    }
}

impl Press for Job<'_> {
    fn paper(&self) -> Paper {
        let dots = |what: GET_DEVICE_CAPS_INDEX| {
            // SAFETY: a plain question to the live printer.
            let dots = unsafe { GetDeviceCaps(Some(self.printer.0), what) };
            u32::try_from(dots).unwrap_or(0)
        };
        Paper {
            width: dots(HORZRES),
            height: dots(VERTRES),
            across: dots(LOGPIXELSX),
            down: dots(LOGPIXELSY),
        }
    }

    fn begin_page(&mut self) -> io::Result<()> {
        // SAFETY: a document was started on the live printer.
        went_well(unsafe { StartPage(self.printer.0) })?;
        // Each page begins with the settings of the printer. Where it has more dots than the
        // picture, each of these is several of its own.
        // SAFETY: the live printer.
        unsafe { SetStretchBltMode(self.printer.0, COLORONCOLOR) };
        Ok(())
    }

    fn put(&mut self, picture: &Dib, place: Place) -> io::Result<()> {
        let number = |number: u32| i32::try_from(number).unwrap_or(i32::MAX);
        let (width, height) = (number(picture.width), number(picture.height));
        let about = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size::<BITMAPINFOHEADER>(),
                biWidth: width,
                // Above 0: the lowest row is the first.
                biHeight: height,
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        // SAFETY: the printer is live; `about` describes `bytes`, which has `height` rows of
        // `width` pixels of three bytes, each padded to four, as `Dib` makes them, and both outlive
        // the call.
        went_well(unsafe {
            StretchDIBits(
                self.printer.0,
                number(place.x),
                number(place.y),
                number(place.width),
                number(place.height),
                0,
                0,
                width,
                height,
                Some(picture.bytes.as_ptr().cast()),
                &raw const about,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        })
    }

    fn end_page(&mut self) -> io::Result<()> {
        // SAFETY: a page was started on the live printer.
        went_well(unsafe { EndPage(self.printer.0) })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    use windows::Win32::Graphics::Gdi::CreateDCW;
    use windows::core::w;

    use super::super::Part;
    use super::*;

    /// A page upright and one across, both red.
    struct Red {
        stops: bool,
    }

    impl Pages for Red {
        fn size(&self, page: usize) -> (f32, f32) {
            [(595.0, 842.0), (842.0, 595.0)][page]
        }

        fn picture(&mut self, _: usize, _: f32, part: Part) -> Option<Vec<u8>> {
            let pixels = usize::try_from(part.width * part.height).ok()?;
            Some([255, 0, 0, 255].repeat(pixels))
        }

        fn goes_on(&mut self, done: usize, _: usize) -> bool {
            !self.stops || done == 0
        }
    }

    // The printer that writes PDF files is part of Windows, but can be taken away.
    #[test]
    fn pages_go_to_a_printer() {
        // SAFETY: the names end with NUL.
        let dc = unsafe {
            CreateDCW(
                w!("WINSPOOL"),
                w!("Microsoft Print to PDF"),
                PCWSTR::null(),
                None,
            )
        };
        if dc.is_invalid() {
            let _ = writeln!(io::stderr(), "no printer that writes PDF files: not tried");
            return;
        }
        let printer = Printer(dc);
        let dir = tempfile::tempdir().expect("a temporary folder");
        let file = dir.path().join("쪽.pdf");
        let printed = printer.print("시험", Some(&file), &[0, 1], &mut Red { stops: false });
        let blank = Vec::new();
        assert_eq!(printed.expect("it prints"), Printed::Pages { blank });
        // The printer's list goes on by itself.
        let begun = Instant::now();
        let is_whole = || {
            let bytes = std::fs::read(&file).unwrap_or_default();
            bytes.starts_with(b"%PDF") && bytes.trim_ascii_end().ends_with(b"%%EOF")
        };
        while !is_whole() {
            assert!(
                begun.elapsed() < Duration::from_secs(60),
                "no file was written"
            );
            std::thread::sleep(Duration::from_millis(100));
        }

        let stopped = dir.path().join("멈춘.pdf");
        let printed = printer.print("시험", Some(&stopped), &[0, 1], &mut Red { stops: true });
        assert_eq!(printed.expect("it stops"), Printed::Not);
    }

    #[test]
    fn a_window_is_needed_to_ask() {
        let wish = Wish {
            title: "시험",
            pages: 2,
            current: 0,
        };
        let refused = print_pages(Owner::NONE, &wish, &mut Red { stops: false });
        let kind = refused.map_err(|error| error.kind());
        assert_eq!(kind, Err(io::ErrorKind::InvalidInput));
    }
}
