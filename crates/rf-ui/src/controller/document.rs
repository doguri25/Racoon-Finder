//! The document of another program that shows in the preview (VIEW-03), on the controller's side: the
//! program that draws it ([`rf_preview::document`]), where its pictures go, and how large they are.
//!
//! A worker reads the document and starts the program, [`DOCUMENT_DELAY`] after the preview asked for
//! it: whoever goes down a list starts none on the way. The program goes when another item shows, when
//! nothing does, and with the window. The screen tells how large the document is in the panel and in
//! quick look (`DocumentPlace`), in the pixels of the screen, which the program draws it in.

use std::cell::{Cell, RefCell};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use rf_platform::document::{Document, Order, Size, Turn};
use rf_preview::document::{News, Show, is_crowded};
use rf_vfs::{CancelToken, Vfs};
use slint::ComponentHandle as _;

use super::newest::{Job, Newest, Outcome};
use super::{Controller, WindowId, post, with};
use crate::files::Files;
use crate::keys;
use crate::preview::{
    DocumentAsk, DocumentNews, PreviewContent, document_bytes, handler_drew, handler_fell,
    kept_from, still,
};
use crate::state::DocumentOrder;
use crate::{DocumentPlace, MainWindow};

/// How long a document is wanted before a program is started for it.
const DOCUMENT_DELAY: Duration = Duration::from_millis(250);
/// How often the worker looks whether another program may run ([`is_crowded`]).
const CROWDED_LOOK: Duration = Duration::from_millis(50);
/// How large one is until the screen has told.
const USUAL: (u32, u32) = (480, 640);
/// How far the screen scrolls for a step of the wheel, in its own pixels.
const STEP: f32 = 60.0;

/// What draws a document, until it is dropped.
trait Draws: Send {
    fn order(&self, order: Order);
}

impl Draws for Show {
    fn order(&self, order: Order) {
        Show::order(self, order);
    }
}

type OnNews = Box<dyn Fn(News) + Send>;
/// Has a document drawn.
type Opens = Box<dyn Fn(Document, OnNews) -> io::Result<Box<dyn Draws>> + Send + Sync>;

impl Job for DocumentAsk {
    /// The generation of the request.
    type Ticket = u64;

    fn slot(&self) -> u64 {
        0
    }

    fn ticket(&self) -> u64 {
        self.generation
    }
}

/// What the worker made of a request: what draws the document and how large, or what shows instead.
struct Opened {
    generation: u64,
    by: Result<(Box<dyn Draws>, Size), PreviewContent>,
}

/// The document of a window's preview.
pub(super) struct Documents {
    worker: Newest<DocumentAsk, Opened>,
    /// The one that shows: its generation, and what draws it once that is there.
    on: RefCell<Option<(u64, Option<On>)>>,
    /// How large a document is in the panel, and in quick look.
    places: [Cell<Size>; 2],
    /// How large it is to be now, for the worker.
    size: Arc<Mutex<Size>>,
    /// How far the wheel turned beyond its last whole step.
    wheel: Cell<f32>,
}

struct On {
    by: Box<dyn Draws>,
    size: Size,
}

/// What a worker opens a document with.
struct Opener {
    vfs: Vfs,
    files: Files,
    /// How large it is to be now.
    size: Arc<Mutex<Size>>,
    opens: Opens,
}

impl Opener {
    /// Has the document of `ask` drawn, for the window `id`; `None` when `cancel` stopped it before.
    fn open(&self, id: WindowId, ask: &DocumentAsk, cancel: &CancelToken) -> Option<Opened> {
        while is_crowded() {
            if cancel.is_cancelled() {
                return None;
            }
            thread::sleep(CROWDED_LOOK);
        }
        let by = document_bytes(&ask.path, &self.vfs, cancel)?.and_then(|bytes| {
            // Another file may have come to that name since it showed first.
            if let Some(kept) = kept_from(&ask.handler, &ask.path) {
                return Err(PreviewContent::Document(kept));
            }
            let size = *locked(&self.size);
            let document = Document {
                name: ask.path.file_name().unwrap_or_default().to_owned(),
                bytes,
                handler: ask.handler.clone(),
                size,
                copies: self.files.place_of_copies().to_path_buf(),
            };
            (self.opens)(document, to_state(id, ask))
                .map(|by| (by, size))
                .map_err(|_| PreviewContent::Unavailable)
        });
        Some(Opened {
            generation: ask.generation,
            by,
        })
    }
}

impl Documents {
    pub(super) fn new(id: WindowId, files: &Files) -> Documents {
        let usual = Size::of(USUAL.0, USUAL.1);
        let size = Arc::new(Mutex::new(usual));
        let opener = Opener {
            vfs: files.readable(),
            files: files.clone(),
            size: Arc::clone(&size),
            opens: Box::new(|document, on_news| Ok(Box::new(Show::open(document, on_news)?))),
        };
        let work = move |ask: DocumentAsk, cancel: &CancelToken| opener.open(id, &ask, cancel);
        let deliver = move |outcome: Outcome<u64, Opened>| {
            let opened = match outcome {
                Outcome::Done(opened) => opened,
                Outcome::Failed(generation) => Opened {
                    generation,
                    by: Err(PreviewContent::Unavailable),
                },
            };
            post(id, move |c| c.document_opened(opened));
        };
        Documents {
            worker: Newest::new("rf-ui-document", DOCUMENT_DELAY, work, deliver),
            on: RefCell::new(None),
            places: [Cell::new(usual), Cell::new(usual)],
            size,
            wheel: Cell::new(0.0),
        }
    }

    /// Nobody looks at the document any more, unless it is the one of `generation`.
    pub(super) fn leave_all_but(&self, generation: Option<u64>) {
        let left = self
            .on
            .borrow_mut()
            .take_if(|(shown, _)| Some(*shown) != generation);
        if left.is_some() {
            self.worker.stop();
        }
    }

    /// It is drawn as large as the panel, or quick look (`wide`), has room for.
    pub(super) fn follow_place(&self, wide: bool) {
        let size = self.places[usize::from(wide)].get();
        *locked(&self.size) = size;
        if let Some((_, Some(on))) = self.on.borrow_mut().as_mut()
            && on.size != size
        {
            on.size = size;
            on.by.order(Order::Size(size));
        }
    }

    /// The wheel turned by `delta` pixels, up when it is more than 0: how many steps down that is,
    /// with what was left of the turns before.
    fn steps(&self, delta: f32) -> i32 {
        let turned = self.wheel.get() - delta / STEP;
        // No wheel turns that far at once.
        #[expect(clippy::cast_possible_truncation, reason = "at most a hundred steps")]
        let steps = turned.clamp(-100.0, 100.0).trunc() as i32;
        self.wheel.set(turned.fract());
        steps
    }
}

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hands what becomes of the document of `ask` to the state of the window `id`.
fn to_state(id: WindowId, ask: &DocumentAsk) -> OnNews {
    let ask = ask.clone();
    Box::new(move |news| {
        let (generation, news) = (ask.generation, news_of(&ask, news));
        post(id, move |c| {
            c.update(|state| state.document_news(generation, news));
        });
    })
}

/// What `news` of the document of `ask` is to the state. What it says of the handler is noted.
fn news_of(ask: &DocumentAsk, news: News) -> DocumentNews {
    match news {
        News::Picture(picture) => {
            handler_drew(&ask.handler);
            return DocumentNews::Picture(still(&picture));
        }
        News::Refused => {}
        News::Fell => handler_fell(&ask.handler, &ask.path),
    }
    DocumentNews::Over(PreviewContent::Unavailable)
}

impl Controller {
    /// Does what the state asks for the document that shows.
    pub(super) fn document_work(&self, order: DocumentOrder) {
        let documents = &self.documents;
        match order {
            DocumentOrder::Show(ask) => {
                *documents.on.borrow_mut() = Some((ask.generation, None));
                documents.wheel.set(0.0);
                // As a sort; the preview says so.
                let _ = documents.worker.submit(ask);
            }
            DocumentOrder::Turn(turn) => {
                if let Some((_, Some(on))) = documents.on.borrow().as_ref() {
                    on.by.order(Order::Turn(turn));
                }
            }
        }
    }

    /// The worker started what draws a document, or could not.
    fn document_opened(&self, opened: Opened) {
        let Opened { generation, by } = opened;
        match by {
            Ok((by, size)) => {
                // One that nobody waits for any more goes here.
                if let Some((shown, on)) = self.documents.on.borrow_mut().as_mut()
                    && *shown == generation
                {
                    *on = Some(On { by, size });
                }
                // The room may be another by now.
                self.redraw();
            }
            Err(content) => {
                let news = DocumentNews::Over(content);
                self.update(|state| state.document_news(generation, news));
            }
        }
    }

    /// The screen has room for a document of `size` in the panel, or in quick look (`wide`).
    fn document_place(&self, wide: bool, size: Size) {
        let window = self.window.upgrade();
        let scale = window.map_or(1.0, |window| window.window().scale_factor());
        self.documents.places[usize::from(wide)].set(size.at(scale));
        let shown_wide = self
            .state
            .borrow()
            .as_ref()
            .map(crate::state::AppState::quick_look_open);
        if let Some(shown_wide) = shown_wide {
            self.documents.follow_place(shown_wide);
        }
    }
}

/// The callbacks of a document in the preview.
pub(super) fn connect_document(window: &MainWindow, id: WindowId) {
    let place = window.global::<DocumentPlace<'_>>();
    place.on_room(move |wide, width, height| {
        let side = |side| u32::try_from(side).unwrap_or(0);
        with(id, |c| {
            c.document_place(wide, Size::of(side(width), side(height)));
        });
    });
    place.on_wheel(move |delta| {
        with(id, |c| {
            let steps = c.documents.steps(delta);
            if steps != 0 {
                c.update(|state| state.turn_document(Turn::Steps(steps)));
            }
        });
    });
    place.on_key(move |text| {
        if let Some(turn) = keys::document_turn(&text) {
            with(id, |c| c.update(|state| state.turn_document(turn)));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use rf_core::{Entry, EntryKind};
    use rf_platform::document::Handler;

    use super::super::testkit::Bench;
    use super::*;
    use crate::preview::{DocumentPreview, Drawer, PreviewImage, Previewed};

    /// What draws a document in these tests: it tells what is asked of it, and that it is gone.
    struct Fake(Sender<String>);

    impl Draws for Fake {
        fn order(&self, order: Order) {
            let _ = self.0.send(format!("{order:?}"));
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.0.send("gone".to_owned());
        }
    }

    fn handler() -> Handler {
        Handler::of("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}").expect("a class")
    }

    /// A window whose left folder has two documents, the first in the preview panel, and what the
    /// programs that draw them tell.
    fn bench() -> (Bench, Opener, Receiver<String>, tempfile::TempDir) {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let [left, right] = ["left", "right"].map(|name| dir.path().join(name));
        fs::create_dir(&left).expect("a folder");
        fs::create_dir(&right).expect("a folder");
        let names = ["a.docx", "b.docx"];
        for name in names {
            fs::write(left.join(name), name).expect("written");
        }
        let entries = names.map(|name| Entry::new(name, EntryKind::File));
        let bench = Bench::new(dir.path(), &left, &right, &entries, (1280.0, 800.0));
        bench.window.invoke_command("toggle-preview".into());
        let (tell, told) = channel();
        let files = Files::new(&dir.path().join("inside"));
        let opener = Opener {
            vfs: files.readable(),
            files,
            size: Arc::clone(&bench.controller().documents.size),
            opens: Box::new(move |document, _| {
                let text = String::from_utf8_lossy(&document.bytes).into_owned();
                let _ = tell.send(format!("open {text}"));
                Ok(Box::new(Fake(tell.clone())))
            }),
        };
        (bench, opener, told, dir)
    }

    /// The preview says that a program draws the document that shows. Gives what is asked of it.
    fn drawn(bench: &Bench, folder: &Path) -> DocumentAsk {
        let controller = bench.controller();
        let mut ask = None;
        controller.update(|state| {
            let shown = state.preview().expect("an item");
            let (generation, name) = (shown.generation, shown.entry.name.clone());
            ask = Some(DocumentAsk {
                generation,
                path: rf_core::VPath::local(folder.join(name)).expect("a local path"),
                handler: handler(),
            });
            let content = PreviewContent::Document(DocumentPreview::Drawn {
                by: Drawer::Program(handler()),
                picture: None,
                ended: false,
            });
            let previewed = Previewed {
                generation,
                content,
            };
            state.previewed(previewed, std::time::Instant::now())
        });
        ask.expect("asked")
    }

    fn picture(width: u32, height: u32) -> PreviewImage {
        PreviewImage {
            pixels: slint::SharedPixelBuffer::new(width, height),
            width,
            height,
            frames: Vec::new(),
        }
    }

    #[test]
    fn a_document_is_drawn_as_large_as_its_room_until_another_shows() {
        let (bench, opener, told, dir) = bench();
        let left = dir.path().join("left");
        let controller = bench.controller();
        let said = || told.try_iter().collect::<Vec<String>>();
        let open = |ask: &DocumentAsk| {
            let opened = opener.open(controller.id, ask, &CancelToken::new());
            controller.document_opened(opened.expect("not stopped"));
        };
        let ask = drawn(&bench, &left);
        // The room may change while the program starts.
        let place = bench.window.global::<DocumentPlace<'_>>();
        place.invoke_room(false, 300, 500);
        open(&ask);
        assert_eq!(said(), ["open a.docx"]);
        place.invoke_room(false, 300, 500);
        assert_eq!(said(), Vec::<String>::new());
        place.invoke_room(false, 320, 500);
        assert_eq!(said(), [format!("{:?}", Order::Size(Size::of(320, 500)))]);
        // Quick look has a room of its own, which is not the one that shows.
        place.invoke_room(true, 900, 600);
        assert_eq!(said(), Vec::<String>::new());

        // It turns by whole steps of the wheel, down when that turns towards the user, and by keys.
        place.invoke_wheel(-40.0);
        assert_eq!(said(), Vec::<String>::new());
        place.invoke_wheel(-40.0);
        place.invoke_wheel(150.0);
        let page_down = char::from(slint::platform::Key::PageDown);
        place.invoke_key(page_down.into());
        let turns = [Turn::Steps(1), Turn::Steps(-2), Turn::Pages(1)];
        assert_eq!(said(), turns.map(|turn| format!("{:?}", Order::Turn(turn))));

        let news = |generation, news| {
            controller.update(|state| state.document_news(generation, news));
        };
        news(ask.generation, DocumentNews::Picture(picture(320, 500)));
        assert_eq!(bench.window.get_preview().image.size().width, 320);
        // Each picture shows in the place of the one before.
        news(ask.generation, DocumentNews::Picture(picture(310, 500)));
        assert_eq!(bench.window.get_preview().image.size().width, 310);

        // The next document: the program of this one goes, and what is told late is nothing.
        let down = char::from(slint::platform::Key::DownArrow);
        let press = |key: char| {
            let window = &bench.window;
            window.invoke_key(key.into(), false, false, false, false, false);
        };
        press(down);
        assert_eq!(said(), ["gone"]);
        news(ask.generation, DocumentNews::Picture(picture(300, 500)));
        assert_eq!(bench.window.get_preview().image.size().width, 0);
        // A program that started for one that shows no longer goes at once.
        open(&ask);
        assert_eq!(said(), ["open a.docx", "gone"]);
        let next = drawn(&bench, &left);
        open(&next);
        assert_eq!(said(), ["open b.docx"]);
        // Quick look has it drawn as large as its card, and the panel goes on with it.
        press(' ');
        assert_eq!(said(), [format!("{:?}", Order::Size(Size::of(900, 600)))]);
        controller.update(|state| {
            state.close_quick_look();
            Vec::new()
        });
        assert_eq!(said(), [format!("{:?}", Order::Size(Size::of(320, 500)))]);
        // Nothing shows: nothing is drawn.
        bench.window.invoke_command("toggle-preview".into());
        assert_eq!(said(), ["gone"]);
    }

    /// What a program tells, as the state gets it; and what it says of the handler.
    #[test]
    fn a_handler_that_falls_with_two_documents_draws_no_third() {
        let (bench, opener, told, dir) = bench();
        let folder = dir.path().join("left");
        // One of this test's own: what is noted of it holds for the whole run.
        let handler = Handler::of("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A5}").expect("a class");
        let ask = |name: &str| DocumentAsk {
            generation: 1,
            path: rf_core::VPath::local(folder.join(name)).expect("a local path"),
            handler: handler.clone(),
        };
        let over = DocumentNews::Over(PreviewContent::Unavailable);
        let open = |name: &str| {
            let opened = opener.open(bench.controller().id, &ask(name), &CancelToken::new());
            opened.expect("not stopped").by.err()
        };
        let pixels = rf_preview::Pixels {
            width: 2,
            height: 1,
            rgba: vec![9; 8],
        };
        assert_eq!(news_of(&ask("a.docx"), News::Fell), over);
        assert_eq!(news_of(&ask("b.docx"), News::Refused), over);
        assert_eq!(open("a.docx"), None);
        // What it draws between them clears it.
        let drawn = news_of(&ask("b.docx"), News::Picture(pixels));
        assert!(matches!(drawn, DocumentNews::Picture(picture) if picture.width == 2));
        news_of(&ask("b.docx"), News::Fell);
        assert_eq!(open("a.docx"), None);
        news_of(&ask("a.docx"), News::Fell);
        let paused = PreviewContent::Document(DocumentPreview::Paused);
        assert_eq!(open("a.docx"), Some(paused));
        let said = told.try_iter().collect::<Vec<String>>();
        assert_eq!(said, ["open a.docx", "gone", "open a.docx", "gone"]);
    }

    #[test]
    fn one_that_cannot_be_read_or_drawn_says_so() {
        let (bench, mut opener, told, dir) = bench();
        let left = dir.path().join("left");
        let controller = bench.controller();
        let shown = || {
            let state = controller.state.borrow();
            let state = state.as_ref().expect("a state");
            state.preview().expect("an item").content.cloned()
        };
        let ask = drawn(&bench, &left);
        let stopped = CancelToken::new();
        stopped.cancel();
        assert!(opener.open(controller.id, &ask, &stopped).is_none());
        opener.opens = Box::new(|_, _| Err(io::ErrorKind::NotFound.into()));
        let opened = opener.open(controller.id, &ask, &CancelToken::new());
        controller.document_opened(opened.expect("not stopped"));
        assert_eq!(shown(), Some(PreviewContent::Unavailable));
        fs::remove_file(left.join("a.docx")).expect("removed");
        let opened = opener.open(controller.id, &ask, &CancelToken::new());
        assert!(opened.expect("not stopped").by.is_err());
        assert_eq!(told.try_iter().count(), 0);
    }
}
