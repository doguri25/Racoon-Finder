//! Reads PDF files (PRD VIEW-05): the pages, their pictures, the words on them and where they
//! stand, and the outline.
//!
//! A PDF file is a program that draws, and nobody knows who wrote it. Nothing outside the file is
//! read and none of its scripts is run. Before a page is drawn, [`cost`] goes through it without
//! drawing: a page that takes too much is refused ([`NoPage::TooMuch`]) and the others still show.
//! A panic of the library is caught. What `cost` cannot tell is time: call all of this on a thread
//! that one can do without, with a stack of [`STACK`] bytes, and stop waiting for it after
//! [`LATEST`].

use std::cell::OnceCell;
use std::ffi::OsStr;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::Affine;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings, render_into};
use rf_vfs::CancelToken;

use crate::{Pixels, guarded};

mod cost;
mod first;
mod fonts;
mod outline;
mod words;

pub use first::{First, first};
use outline::Places;
pub use outline::{Heading, Link, Target};
pub use words::{PageWords, Place};

/// The stack of a thread that reads a PDF file. Only what is used of it takes memory.
pub const STACK: usize = 64 * 1024 * 1024;
/// How long to wait for a page.
pub const LATEST: Duration = Duration::from_secs(15);
/// The longest file that is read, which is held in memory.
pub const LONGEST: u64 = 1024 * 1024 * 1024;
/// The most pixels of one picture of a page, and the most on a side.
pub const MOST_PIXELS: u64 = 40 * 1024 * 1024;
const MOST_SIDE: u32 = 16_384;
/// A page is shown no smaller and no larger than this, in points: what is beyond is nobody's page.
const LEAST_SIDE: f32 = 1.0;
const LARGEST_SIDE: f32 = 100_000.0;

/// Whether a file called `name` is a PDF file.
pub fn is_named(name: &OsStr) -> bool {
    let kind = Path::new(name).extension();
    kind.is_some_and(|kind| kind.eq_ignore_ascii_case("pdf"))
}

/// Why a file is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPdf {
    /// It is no PDF file, or it is damaged beyond use.
    Broken,
    /// It is locked, and no password was given.
    Locked,
    WrongPassword,
    /// It is locked in a way this crate does not know.
    UnknownLock,
    /// It is longer than [`LONGEST`], or unpacks to too much.
    TooLarge,
    NoPages,
}

/// Why a page is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPage {
    /// Drawing it would take too much memory or time.
    TooMuch,
    /// The library failed on it.
    Failed,
    /// The [`CancelToken`] stopped it.
    Stopped,
}

/// What opens a locked file. It is never told: not to a log, and not by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    pub fn new(text: String) -> Password {
        Password(text)
    }

    /// The password itself, for another reader of the file.
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password")
    }
}

/// The size of a page as it is shown: cut and turned as the file says, in points (1/72 inch).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// The part of a page a picture shows, in pixels of the page at `scale`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

/// An open PDF file.
pub struct Document {
    pdf: Pdf,
    sizes: Vec<PageSize>,
    /// Looked for when something first leads to one.
    places: OnceCell<Places>,
}

/// Tells nothing of what is written in the file.
impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("pages", &self.sizes.len())
            .finish_non_exhaustive()
    }
}

/// Opens the file in `bytes`. One that is locked for changes only opens without a password.
pub fn read(bytes: Arc<Vec<u8>>, password: Option<&Password>) -> Result<Document, NoPdf> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > LONGEST {
        return Err(NoPdf::TooLarge);
    }
    if !cost::unpacks(&bytes) {
        return Err(NoPdf::TooLarge);
    }
    let word = password.map_or("", |password| password.0.as_str());
    let opened = guarded(|| {
        let pdf = Pdf::new_with_password(bytes, word)?;
        let sizes = pdf.pages().iter().map(size_of).collect();
        Ok(Document {
            pdf,
            sizes,
            places: OnceCell::new(),
        })
    });
    match opened {
        Some(Ok(document)) if document.sizes.is_empty() => Err(NoPdf::NoPages),
        Some(Ok(document)) => Ok(document),
        Some(Err(LoadPdfError::Decryption(why))) => Err(match why {
            DecryptionError::PasswordProtected if password.is_none() => NoPdf::Locked,
            DecryptionError::PasswordProtected => NoPdf::WrongPassword,
            DecryptionError::UnsupportedAlgorithm => NoPdf::UnknownLock,
            DecryptionError::InvalidEncryption => NoPdf::Broken,
        }),
        Some(Err(LoadPdfError::Invalid)) | None => Err(NoPdf::Broken),
    }
}

fn size_of(page: &Page<'_>) -> PageSize {
    let (width, height) = page.render_dimensions();
    let side = |side: f32| {
        if side.is_finite() {
            side.clamp(LEAST_SIDE, LARGEST_SIDE)
        } else {
            LARGEST_SIDE
        }
    };
    PageSize {
        width: side(width),
        height: side(height),
    }
}

impl Document {
    pub fn pages(&self) -> &[PageSize] {
        &self.sizes
    }

    /// The title the file gives itself, when it gives one.
    pub fn title(&self) -> Option<String> {
        let title = self.pdf.metadata().title.as_deref()?;
        let title = outline::text_of(title);
        (!title.is_empty()).then_some(title)
    }

    /// The headings of the file, in their order.
    pub fn outline(&self) -> Vec<Heading> {
        guarded(|| outline::outline(&self.pdf, self.places())).unwrap_or_default()
    }

    fn places(&self) -> &Places {
        self.places.get_or_init(|| Places::of(&self.pdf))
    }

    /// What draws the pages, and reads their words. It keeps the fonts it has met.
    pub fn painter(&self) -> Painter<'_> {
        Painter {
            document: self,
            cache: RenderCache::new(),
            settings: fonts::settings(),
            seen: cost::Seen::default(),
        }
    }
}

/// Draws the pages of a [`Document`], and reads their words.
pub struct Painter<'a> {
    document: &'a Document,
    cache: RenderCache<'a>,
    settings: InterpreterSettings,
    seen: cost::Seen,
}

impl fmt::Debug for Painter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Painter").finish_non_exhaustive()
    }
}

impl<'a> Painter<'a> {
    /// The page `index` at `scale` pixels to a point, or the `part` of it, on white.
    pub fn page(
        &mut self,
        index: usize,
        scale: f32,
        part: Option<Part>,
        cancel: &CancelToken,
    ) -> Result<Pixels, NoPage> {
        let page = self.weighed(index, cancel)?;
        let size = self.document.sizes[index];
        let (width, height) = pixels_of(size, scale);
        let part = part.unwrap_or(Part {
            left: 0,
            top: 0,
            width,
            height,
        });
        let side = |side: u32| {
            let within = side > 0 && side <= MOST_SIDE;
            within.then(|| u16::try_from(side).ok()).flatten()
        };
        let sides = side(part.width).zip(side(part.height));
        let (across, down) = sides.ok_or(NoPage::TooMuch)?;
        if u64::from(part.width) * u64::from(part.height) > MOST_PIXELS {
            return Err(NoPage::TooMuch);
        }
        let drawn = guarded(|| {
            let mut context = RenderContext::new(across, down);
            let transform = Affine::translate((-f64::from(part.left), -f64::from(part.top)))
                * Affine::scale(f64::from(scale))
                * upright(page);
            let how = RenderSettings::default();
            let settings = &self.settings;
            render_into(page, &self.cache, settings, &how, &mut context, transform);
            context.flush();
            let mut map = Pixmap::new(across, down);
            let on_white = RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..RasterizerSettings::default()
            };
            context.render_with(&mut map, &mut Resources::default(), on_white);
            map
        });
        let map = drawn.ok_or(NoPage::Failed)?;
        // On white nothing is seen through, so the colours are as they are.
        let mut rgba = Vec::with_capacity(map.data().len() * 4);
        for pixel in map.data() {
            rgba.extend([pixel.r, pixel.g, pixel.b, u8::MAX]);
        }
        Ok(Pixels {
            width: part.width,
            height: part.height,
            rgba,
        })
    }

    /// The words of the page `index`, and its links.
    pub fn words(&mut self, index: usize, cancel: &CancelToken) -> Result<PageWords, NoPage> {
        let page = self.weighed(index, cancel)?;
        let read = guarded(|| {
            let mut words = words::read(page, upright(page), &self.settings, cancel);
            words.links = outline::links(&self.document.pdf, self.document.places(), index);
            words
        });
        if cancel.is_cancelled() {
            return Err(NoPage::Stopped);
        }
        read.ok_or(NoPage::Failed)
    }

    /// The page `index` once it is known to take no more than it may.
    fn weighed(&mut self, index: usize, cancel: &CancelToken) -> Result<&'a Page<'a>, NoPage> {
        let page = self.document.pdf.pages().get(index);
        let page = page.ok_or(NoPage::Failed)?;
        cost::check(page, index, &self.settings, &mut self.seen, cancel)?;
        Ok(page)
    }
}

/// What puts the page the right way up, with its top left corner at zero.
fn upright(page: &Page<'_>) -> Affine {
    use hayro::hayro_interpret::util::TransformExt as _;
    page.initial_transform(true).to_kurbo()
}

/// How many pixels a page of `size` has at `scale`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "within bounds by the clamp"
)]
pub fn pixels_of(size: PageSize, scale: f32) -> (u32, u32) {
    let side = |side: f32| (side * scale).round().clamp(1.0, 1e8) as u32;
    (side(size.width), side(size.height))
}
