//! Printing of the open file: its pages, drawn for the printer on a thread of their own.
//!
//! The file stays in memory while it prints, whatever becomes of the viewer. A page is given up as
//! on the screen ([`Painter`]), and is empty on the paper then.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rf_platform::print::{self as printer, Pages, Printed, Wish};
use rf_preview::guarded;
use rf_preview::pdf::{PageSize, Part};
use rf_vfs::CancelToken;

use super::{Answer, Job, LOOK, Painter};
use crate::state::pdf_pictures::{Drawing, Kind};
use crate::state::pdf_viewer::FileHeld;

/// How long a page waits for the threads that run on with a page nobody waits for: it would be empty
/// on the paper.
const PATIENCE: Duration = Duration::from_secs(60);

/// How many files are on their way to a printer.
static GOING: AtomicU32 = AtomicU32::new(0);

/// A file to print.
#[derive(Debug)]
pub struct Printout {
    pub title: String,
    pub file: FileHeld,
    pub sizes: Arc<[PageSize]>,
    /// The page the screen is at.
    pub current: usize,
}

/// How the printing goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintTold {
    /// So many pages are with the printer, of so many.
    At(usize, usize),
    /// It is over; `None` when it failed.
    Ended(Option<Printed>),
}

impl Printout {
    /// Prints with `press`, which asks the user how, on a thread of its own, and tells how it goes
    /// until its end. Whether there is a thread.
    pub fn start(
        self,
        cancel: CancelToken,
        press: impl FnOnce(&Wish<'_>, &mut dyn Pages) -> io::Result<Printed> + Send + 'static,
        tell: impl Fn(PrintTold) + Send + 'static,
    ) -> bool {
        let print = move || {
            let wish = Wish {
                title: &self.title,
                pages: self.sizes.len(),
                current: self.current,
            };
            let mut drawn = Drawn {
                file: &self.file,
                sizes: &self.sizes,
                cancel,
                painter: None,
                going: None,
                tell: &tell,
            };
            // Code of the printer's maker runs there.
            let printed = guarded(|| press(&wish, &mut drawn));
            drop(drawn);
            tell(PrintTold::Ended(printed.and_then(Result::ok)));
        };
        let thread = std::thread::Builder::new().name("rf-ui-print".to_owned());
        thread.spawn(print).is_ok()
    }
}

/// Waits until nothing is on its way to a printer, `latest` at most: the app ends, and what is not
/// there by then is lost. A dialog that asks how to print is not waited for.
pub fn finish(latest: Duration) {
    let begun = Instant::now();
    while GOING.load(Ordering::Relaxed) > 0 && begun.elapsed() < latest {
        std::thread::sleep(LOOK);
    }
}

/// Counts in [`GOING`] while it lives.
struct Going;

impl Going {
    fn new() -> Going {
        GOING.fetch_add(1, Ordering::Relaxed);
        Going
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        GOING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The pages of a file, for the printer.
struct Drawn<'a> {
    file: &'a FileHeld,
    sizes: &'a [PageSize],
    cancel: CancelToken,
    painter: Option<Painter>,
    going: Option<Going>,
    tell: &'a dyn Fn(PrintTold),
}

impl Drawn<'_> {
    /// The thread that draws, a new one after a page was given up.
    fn painter(&mut self) -> Option<&Painter> {
        if self.painter.is_none() {
            let FileHeld { bytes, password } = self.file;
            let started = Painter::start(bytes, password.as_ref(), &self.cancel, PATIENCE);
            self.painter = started.ok().map(|(painter, _)| painter);
        }
        self.painter.as_ref()
    }
}

impl Pages for Drawn<'_> {
    fn size(&self, page: usize) -> (f32, f32) {
        let size = self.sizes.get(page);
        size.map_or((0.0, 0.0), |size| (size.width, size.height))
    }

    fn picture(&mut self, page: usize, scale: f32, part: printer::Part) -> Option<Vec<u8>> {
        let printer::Part {
            left,
            top,
            width,
            height,
        } = part;
        let part = Part {
            left,
            top,
            width,
            height,
        };
        let drawing = Drawing {
            page,
            scale,
            kind: Kind::Part(part),
        };
        let cancel = self.cancel.clone();
        let Some(answer) = self.painter()?.does(Job::Draw(drawing), &cancel) else {
            self.painter = None;
            return None;
        };
        match answer {
            Answer::Drawn(Ok(pixels)) => Some(pixels.as_bytes().to_vec()),
            _ => None,
        }
    }

    fn goes_on(&mut self, done: usize, all: usize) -> bool {
        self.going.get_or_insert_with(Going::new);
        (self.tell)(PrintTold::At(done, all));
        !self.cancel.is_cancelled()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use rf_platform::print::{Dib, Paper, Place, Press, print_with};

    use super::*;
    use crate::pdf_files::{Make, numbered};

    /// Paper of 600 by 800 points with 72 dots to an inch, which knows how dark each sheet is.
    #[derive(Default)]
    struct Dark {
        sheets: Vec<usize>,
    }

    impl Press for Dark {
        fn paper(&self) -> Paper {
            Paper {
                width: 600,
                height: 800,
                across: 72,
                down: 72,
            }
        }

        fn begin_page(&mut self) -> io::Result<()> {
            self.sheets.push(0);
            Ok(())
        }

        fn put(&mut self, picture: &Dib, place: Place) -> io::Result<()> {
            assert_eq!((place.width, place.height), (600, 800));
            let dark = picture.bytes.iter().filter(|byte| **byte < 100).count();
            *self.sheets.last_mut().expect("a sheet") += dark;
            Ok(())
        }

        fn end_page(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn printout(bytes: Vec<u8>, pages: usize) -> Printout {
        let size = PageSize {
            width: 600.0,
            height: 800.0,
        };
        Printout {
            title: "보고서.pdf".to_owned(),
            file: FileHeld {
                bytes: Arc::new(bytes),
                password: None,
            },
            sizes: vec![size; pages].into(),
            current: 1,
        }
    }

    /// Prints all pages; what it tells, and how dark the sheets are at its end.
    fn prints(
        printout: Printout,
        cancel: CancelToken,
    ) -> (Receiver<PrintTold>, Receiver<Vec<usize>>) {
        let ((tell, told), (give, given)) = (channel(), channel());
        let press = move |wish: &Wish<'_>, pages: &mut dyn Pages| {
            assert_eq!((wish.title, wish.current), ("보고서.pdf", 1));
            let chosen: Vec<usize> = (0..wish.pages).collect();
            let mut dark = Dark::default();
            let printed = print_with(&mut dark, &chosen, pages);
            let _ = give.send(dark.sheets);
            printed
        };
        let started = printout.start(cancel, press, move |told| {
            let _ = tell.send(told);
        });
        assert!(started);
        (told, given)
    }

    #[test]
    fn the_pages_are_drawn_for_the_printer() {
        let (told, sheets) = prints(printout(numbered(3), 3), CancelToken::new());
        let blank = Vec::new();
        assert_eq!(
            told.iter().collect::<Vec<PrintTold>>(),
            [
                PrintTold::At(0, 3),
                PrintTold::At(1, 3),
                PrintTold::At(2, 3),
                PrintTold::At(3, 3),
                PrintTold::Ended(Some(Printed::Pages { blank })),
            ]
        );
        let sheets = sheets.recv().expect("sheets");
        assert!(sheets.iter().all(|dark| *dark > 50), "{sheets:?}");
        finish(Duration::ZERO);
    }

    #[test]
    fn a_page_that_takes_too_much_is_empty_on_the_paper() {
        let mut make = Make::new();
        make.page("0 0 300 300 re f", "", "");
        make.page(&"0 0 m 600 800 l S ".repeat(3_000_000), "", "");
        make.page("0 0 300 300 re f", "", "");
        let (told, sheets) = prints(printout(make.done().to_vec(), 3), CancelToken::new());
        let ended = told.iter().last();
        let blank = vec![1];
        let printed = Printed::Pages { blank };
        assert_eq!(ended, Some(PrintTold::Ended(Some(printed))));
        let sheets = sheets.recv().expect("sheets");
        assert!(sheets[0] > 1000 && sheets[2] > 1000, "{sheets:?}");
        assert_eq!(sheets[1], 0);
    }

    #[test]
    fn it_stops_and_tells_of_a_failure() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let (told, _sheets) = prints(printout(numbered(3), 3), cancel);
        let told: Vec<PrintTold> = told.iter().collect();
        let ended = PrintTold::Ended(Some(Printed::Not));
        assert_eq!(told, [PrintTold::At(0, 3), ended]);

        let fails = |_: &Wish<'_>, _: &mut dyn Pages| Err(io::Error::other("no paper"));
        let panics = |_: &Wish<'_>, _: &mut dyn Pages| panic!("a bug of the driver's");
        let (tell, told) = channel();
        let also = tell.clone();
        let started = [
            printout(numbered(1), 1).start(CancelToken::new(), fails, move |it| {
                let _ = tell.send(it);
            }),
            printout(numbered(1), 1).start(CancelToken::new(), panics, move |it| {
                let _ = also.send(it);
            }),
        ];
        assert_eq!(started, [true; 2]);
        let told: Vec<PrintTold> = told.iter().collect();
        assert_eq!(told, [PrintTold::Ended(None), PrintTold::Ended(None)]);
    }
}
