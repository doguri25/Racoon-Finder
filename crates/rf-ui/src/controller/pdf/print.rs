//! Printing from the window of the PDF viewer (VIEW-05).
//!
//! Windows asks for the printer in its dialog and is given the pages one by one
//! ([`Printout`]), which goes on by itself when the viewer closes; macOS prints the file itself. One
//! file is printed at a time by the viewer of a main window.

use rf_platform::print::{PRINTS, Printed, Prints, print_pages, print_pdf};
use rf_platform::shell::Owner;
use rf_preview::pdf::Password;
use rf_vfs::CancelToken;
use slint::ComponentHandle as _;
use slint::winit_030::WinitWindowAccessor as _;

use super::super::{Controller, post};
use crate::pdf::print::{PrintTold, Printout};
use crate::state::pdf_viewer::{FileHeld, Note};
use crate::words;

impl Controller {
    /// The user is asked how to print `file`, which the viewer has open.
    pub(in crate::controller) fn print_pdf(&self, file: FileHeld) {
        if self.pdf.printing.borrow().is_some() {
            return;
        }
        let facts = {
            let open = self.pdf.open.borrow();
            open.as_ref().and_then(|open| {
                let (current, _) = open.viewer.place()?;
                let name = open.viewer.path().file_name().unwrap_or_default();
                let printout = Printout {
                    title: name.to_string_lossy().into_owned(),
                    file,
                    sizes: open.viewer.sizes()?.clone(),
                    current,
                };
                let owner = open.window.window().with_winit_window(Owner::of);
                Some((printout, owner.unwrap_or(Owner::NONE)))
            })
        };
        let Some((printout, owner)) = facts else {
            return;
        };
        let started = match PRINTS {
            Prints::Pages => {
                let (id, cancel) = (self.id, CancelToken::new());
                let started = printout.start(
                    cancel.clone(),
                    move |wish, pages| print_pages(owner, wish, pages),
                    move |told| {
                        post(id, move |c| c.pdf_printing(told));
                    },
                );
                *self.pdf.printing.borrow_mut() = started.then_some(cancel);
                started
            }
            Prints::Pdf => {
                let FileHeld { bytes, password } = &printout.file;
                let password = password.as_ref().map(Password::text);
                print_pdf(owner, &printout.title, bytes, password).is_ok()
            }
            Prints::Nothing => false,
        };
        if !started {
            self.pdf_printing(PrintTold::Ended(None));
        }
    }

    /// The printing tells how it goes.
    pub(in crate::controller) fn pdf_printing(&self, told: PrintTold) {
        let how = match told {
            PrintTold::At(done, all) => {
                return self.move_pdf(|viewer| viewer.printing(done, all));
            }
            PrintTold::Ended(how) => how,
        };
        *self.pdf.printing.borrow_mut() = None;
        let note = match how {
            Some(Printed::Not) => None,
            Some(Printed::Pages { blank }) if blank.is_empty() => Some(Note::Printed),
            Some(Printed::Pages { blank }) => Some(Note::Blank(blank)),
            None => Some(Note::NotPrinted),
        };
        // What went wrong is told where the user is.
        if self.pdf.window().is_none()
            && let Some(note @ (Note::Blank(_) | Note::NotPrinted)) = &note
        {
            self.notice(&words::pdf_note(note));
        }
        self.move_pdf(|viewer| viewer.printed(note));
    }

    /// The user stops the printing.
    pub(in crate::controller) fn stop_printing(&self) {
        if let Some(cancel) = &*self.pdf.printing.borrow() {
            cancel.cancel();
        }
    }
}
