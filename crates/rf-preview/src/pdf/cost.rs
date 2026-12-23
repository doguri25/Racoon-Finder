//! What a page takes to draw, told before it is drawn.
//!
//! A file of one megabyte can hold a picture of four gigabytes, or shapes that draw each other
//! without end. So the streams a page needs are unpacked once without keeping what comes out
//! ([`Seen`]), and the page is gone through with a [`Device`] that draws nothing and counts. It
//! stops at a bound, by unwinding: the library has no other way to be stopped.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::{Duration, Instant};

use flate2::bufread::ZlibDecoder;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::pattern::Pattern;
use hayro::hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, Paint, SoftMask, interpret_page,
};
use hayro::hayro_syntax::Filter;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Object, ObjectIdentifier, Stream};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::xref::XRef;
use hayro::kurbo::{Affine, BezPath, Rect};
use image::ImageReader;
use rf_vfs::CancelToken;

use super::NoPage;

/// How long going through a page may take: drawing it takes several times as long.
const LONGEST_LOOK: Duration = Duration::from_secs(2);
/// The most a page may draw: shapes, runs of letters, pictures, and the points of all shapes.
const MOST_CALLS: u64 = 4_000_000;
const MOST_POINTS: u64 = 8_000_000;
/// The most pixels of one picture on a page: a scan of an A2 sheet at 600 dots to an inch.
const LARGEST_PICTURE: u64 = 300_000_000;
/// The most pixels of all pictures together, which come one after the other.
const MOST_PICTURED: u64 = 2_000_000_000;
/// The most bytes one stream unpacks to, and all that a page needs.
const LARGEST_STREAM: u64 = 768 * 1024 * 1024;
const MOST_STREAMED: u64 = 1536 * 1024 * 1024;
/// The most objects a page may need: past it, looking takes longer than drawing.
const MOST_OBJECTS: usize = 200_000;

/// Whether the tables of the file unpack to no more than they may. These the library reads whole
/// when it opens the file, before anything else can be asked.
pub fn unpacks(bytes: &[u8]) -> bool {
    let mut left = LARGEST_STREAM;
    for name in [&b"/ObjStm"[..], b"/XRef"] {
        for at in memchr::memmem::find_iter(bytes, name) {
            let after = &bytes[at..bytes.len().min(at + 4096)];
            let Some(begin) = memchr::memmem::find(after, b"stream") else {
                continue;
            };
            let data = &bytes[at + begin + b"stream".len()..];
            let blank = data
                .iter()
                .take_while(|&&byte| matches!(byte, b'\r' | b'\n'));
            let data = &data[blank.count()..];
            // What is locked or packed otherwise is no zlib data, and counts as nothing.
            let mut unpacked = ZlibDecoder::new(data);
            left = left.saturating_sub(count(&mut unpacked, left));
            if left == 0 {
                return false;
            }
        }
    }
    true
}

/// How many bytes come out of `from`, up to `most`. What is damaged ends there.
fn count(from: &mut dyn Read, most: u64) -> u64 {
    let mut counted = 0;
    let mut room = [0; 16 * 1024];
    while counted < most {
        match from.read(&mut room) {
            Ok(0) => break,
            Ok(read) => counted += u64::try_from(read).unwrap_or(u64::MAX),
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    counted
}

/// What is known of a file from the pages looked at before.
#[derive(Default)]
pub struct Seen {
    pages: HashMap<usize, Result<(), NoPage>>,
    streams: HashMap<ObjectIdentifier, u64>,
}

/// Whether drawing `page`, the `index`th of its file, takes no more than it may.
pub fn check(
    page: &Page<'_>,
    index: usize,
    settings: &InterpreterSettings,
    seen: &mut Seen,
    cancel: &CancelToken,
) -> Result<(), NoPage> {
    if cancel.is_cancelled() {
        return Err(NoPage::Stopped);
    }
    if let Some(known) = seen.pages.get(&index) {
        return *known;
    }
    let looked = catch_unwind(AssertUnwindSafe(|| {
        let mut walk = Walk {
            streams: &mut seen.streams,
            met: HashSet::new(),
            objects: 0,
            held: 0,
            cancel,
        };
        walk.page(page)?;
        weigh(page, settings, cancel);
        Ok(())
    }));
    let found = looked.unwrap_or_else(|why| {
        // A panic of the library's own fails the page, not the file.
        Err(why.downcast::<Halt>().map_or(NoPage::Failed, |halt| halt.0))
    });
    if found != Err(NoPage::Stopped) {
        seen.pages.insert(index, found);
    }
    found
}

/// The streams a page needs, unpacked to nowhere.
struct Walk<'s> {
    streams: &'s mut HashMap<ObjectIdentifier, u64>,
    met: HashSet<ObjectIdentifier>,
    objects: usize,
    held: u64,
    cancel: &'s CancelToken,
}

impl Walk<'_> {
    fn page(&mut self, page: &Page<'_>) -> Result<(), NoPage> {
        let raw = page.raw();
        let resources = page.resources();
        let mut left = Vec::new();
        left.extend(raw.get::<Object<'_>>(&b"Contents"[..]));
        for part in [
            &resources.x_objects,
            &resources.fonts,
            &resources.patterns,
            &resources.ext_g_states,
            &resources.color_spaces,
        ] {
            left.push(Object::Dict(part.clone()));
        }
        if let Some(notes) = raw.get::<Array<'_>>(&b"Annots"[..]) {
            let looks = notes
                .filter_iter::<Dict<'_>>()
                .filter_map(|note| note.get(&b"AP"[..]));
            left.extend(looks.take(MOST_OBJECTS));
        }
        while let Some(object) = left.pop() {
            self.objects += 1;
            if self.objects > MOST_OBJECTS {
                return Err(NoPage::TooMuch);
            }
            if self.cancel.is_cancelled() {
                return Err(NoPage::Stopped);
            }
            match object {
                Object::Dict(dict) => self.within(&dict, page.xref(), &mut left),
                Object::Array(array) => {
                    let items = array.raw_iter();
                    left.extend(items.filter_map(|item| self.found(item, page.xref())));
                }
                Object::Stream(stream) => {
                    self.stream(&stream)?;
                    self.within(stream.dict(), page.xref(), &mut left);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// What `dict` leads to, but for the way back up.
    fn within<'a>(&mut self, dict: &Dict<'a>, table: &'a XRef, left: &mut Vec<Object<'a>>) {
        for (key, item) in dict.entries() {
            if !matches!(key.as_ref(), b"Parent" | b"P" | b"StructParents") {
                left.extend(self.found(item, table));
            }
        }
    }

    /// The object `item` is or stands for, when it is one that leads on and was not met before.
    fn found<'a>(&mut self, item: MaybeRef<Object<'a>>, table: &'a XRef) -> Option<Object<'a>> {
        let object = match item {
            MaybeRef::NotRef(object) => object,
            MaybeRef::Ref(to) => {
                let id = ObjectIdentifier::from(to);
                self.met.insert(id).then(|| table.get(id)).flatten()?
            }
        };
        let leads = matches!(
            object,
            Object::Dict(_) | Object::Array(_) | Object::Stream(_)
        );
        leads.then_some(object)
    }

    fn stream(&mut self, stream: &Stream<'_>) -> Result<(), NoPage> {
        let id = stream.obj_id();
        let bytes = if let Some(bytes) = self.streams.get(&id) {
            *bytes
        } else {
            let bytes = unpacked(stream);
            self.streams.insert(id, bytes);
            bytes
        };
        self.held = self.held.saturating_add(bytes);
        if bytes >= LARGEST_STREAM || self.held >= MOST_STREAMED {
            return Err(NoPage::TooMuch);
        }
        Ok(())
    }
}

/// How many bytes `stream` unpacks to, or [`LARGEST_STREAM`] when it is more. A picture counts four
/// for each pixel.
fn unpacked(stream: &Stream<'_>) -> u64 {
    let raw = stream.raw_data();
    let mut from: Box<dyn BufRead + '_> = Box::new(Cursor::new(raw));
    for filter in stream.filters() {
        let kept = match filter {
            Filter::FlateDecode => {
                from = Box::new(BufReader::new(ZlibDecoder::new(from)));
                continue;
            }
            Filter::LzwDecode => lzw(&mut from, stream.dict()),
            Filter::RunLengthDecode => run_lengths(&mut from),
            Filter::AsciiHexDecode => hexadecimal(&mut from),
            Filter::Ascii85Decode => base_85(&mut from),
            Filter::DctDecode => return picture(jpeg(&mut from)),
            Filter::JpxDecode => return picture(jpeg_2000(&mut from)),
            Filter::CcittFaxDecode => return picture(Some(fax(stream.dict()))),
            // The reader of JBIG2 keeps itself to half a gigabyte, and the filter of a lock
            // changes no length.
            Filter::Jbig2Decode | Filter::Crypt => break,
        };
        let Some(kept) = kept else {
            return LARGEST_STREAM;
        };
        from = Box::new(Cursor::new(kept));
    }
    count(&mut from, LARGEST_STREAM)
}

fn picture(size: Option<(u32, u32)>) -> u64 {
    // One whose head cannot be read is not shown either.
    let (width, height) = size.unwrap_or_default();
    let pixels = u64::from(width) * u64::from(height);
    if pixels > LARGEST_PICTURE {
        LARGEST_STREAM
    } else {
        // A picture is weighed by its pixels, once more, where it is drawn.
        0
    }
}

/// Bytes that are kept, up to [`KEPT`].
struct Kept(Vec<u8>);

/// The most that is kept of what comes out of an old packing, for the filter that comes after it.
const KEPT: usize = 128 * 1024 * 1024;

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > KEPT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What is unpacked, or `None` when that is more than [`KEPT`]. What is damaged ends there.
type Unpacked = Option<Vec<u8>>;

fn lzw(from: &mut dyn BufRead, dict: &Dict<'_>) -> Unpacked {
    let how = dict.get::<Dict<'_>>(&b"DecodeParms"[..]);
    let early = how.and_then(|how| how.get::<i32>(&b"EarlyChange"[..])) != Some(0);
    let mut decoder = if early {
        weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
    } else {
        weezl::decode::Decoder::new(weezl::BitOrder::Msb, 8)
    };
    let mut kept = Kept(Vec::new());
    let done = decoder.into_stream(&mut kept).decode_all(from).status;
    match done {
        Err(why) if why.kind() == io::ErrorKind::FileTooLarge => None,
        _ => Some(kept.0),
    }
}

fn run_lengths(from: &mut dyn BufRead) -> Unpacked {
    let mut kept = Kept(Vec::new());
    let mut bytes = from.bytes().map_while(Result::ok);
    while let Some(length) = bytes.next() {
        let wrote = match length {
            128 => break,
            0..=127 => {
                let run: Vec<u8> = bytes.by_ref().take(usize::from(length) + 1).collect();
                kept.write_all(&run)
            }
            129.. => match bytes.next() {
                Some(byte) => kept.write_all(&vec![byte; 257 - usize::from(length)]),
                None => break,
            },
        };
        wrote.ok()?;
    }
    Some(kept.0)
}

fn hexadecimal(from: &mut dyn BufRead) -> Unpacked {
    let mut kept = Kept(Vec::new());
    let bytes = from.bytes().map_while(Result::ok);
    let mut digits = bytes
        .take_while(|&byte| byte != b'>')
        .filter_map(|byte| char::from(byte).to_digit(16))
        .filter_map(|digit| u8::try_from(digit).ok());
    while let Some(high) = digits.next() {
        let low = digits.next().unwrap_or(0);
        kept.write_all(&[high << 4 | low]).ok()?;
    }
    Some(kept.0)
}

fn base_85(from: &mut dyn BufRead) -> Unpacked {
    let mut kept = Kept(Vec::new());
    let (mut group, mut digits) = (0_u32, 0);
    let bytes = from.bytes().map_while(Result::ok);
    for byte in bytes.take_while(|&byte| byte != b'~') {
        match byte {
            b'z' if digits == 0 => kept.write_all(&[0; 4]).ok()?,
            b'!'..=b'u' => {
                let digit = u32::from(byte - b'!');
                group = group.wrapping_mul(85).wrapping_add(digit);
                digits += 1;
                if digits == 5 {
                    kept.write_all(&group.to_be_bytes()).ok()?;
                    (group, digits) = (0, 0);
                }
            }
            _ => {}
        }
    }
    if digits > 1 {
        for _ in digits..5 {
            group = group.wrapping_mul(85).wrapping_add(84);
        }
        kept.write_all(&group.to_be_bytes()[..digits - 1]).ok()?;
    }
    Some(kept.0)
}

/// The most of a picture's bytes that are looked through for its size.
const HEAD: u64 = 1024 * 1024;

fn head_of(from: &mut dyn BufRead) -> Vec<u8> {
    let mut head = Vec::new();
    let _ = from.take(HEAD).read_to_end(&mut head);
    head
}

fn jpeg(from: &mut dyn BufRead) -> Option<(u32, u32)> {
    let mut reader = ImageReader::new(Cursor::new(head_of(from)));
    reader.set_format(image::ImageFormat::Jpeg);
    reader.into_dimensions().ok()
}

/// The size as the first marker of a JPEG 2000 stream has it: the far corner of the picture.
fn jpeg_2000(from: &mut dyn BufRead) -> Option<(u32, u32)> {
    let head = head_of(from);
    let at = memchr::memmem::find(&head, &[0xff, 0x4f, 0xff, 0x51])?;
    let size = head.get(at + 8..at + 16)?;
    let (width, height) = size.split_at_checked(4)?;
    let side = |bytes: &[u8]| Some(u32::from_be_bytes(bytes.try_into().ok()?));
    side(width).zip(side(height))
}

/// The size a fax has as its filter is told it: as wide as `Columns`, and as high as the picture.
fn fax(dict: &Dict<'_>) -> (u32, u32) {
    let how = dict.get::<Dict<'_>>(&b"DecodeParms"[..]).or_else(|| {
        // One for each filter: the fax is the last.
        let all = dict.get::<Array<'_>>(&b"DecodeParms"[..])?;
        all.filter_iter::<Dict<'_>>().last()
    });
    let told = |key: &[u8]| how.as_ref().and_then(|how| how.get::<u32>(key));
    let columns = told(b"Columns").unwrap_or(1728);
    let height = dict.get::<u32>(&b"Height"[..]).unwrap_or(0);
    let rows = told(b"Rows").unwrap_or(0).max(height);
    (columns, rows)
}

/// Why going through a page ended early: what the unwinding carries.
struct Halt(NoPage);

/// Goes through `page` without drawing it, and unwinds with a [`Halt`] at a bound.
fn weigh(page: &Page<'_>, settings: &InterpreterSettings, cancel: &CancelToken) {
    let mut weight = Weight {
        calls: 0,
        points: 0,
        pixels: 0,
        looks: 0,
        known: HashMap::new(),
        begun: Instant::now(),
        cancel,
    };
    let cache = InterpreterCache::new();
    let (width, height) = page.render_dimensions();
    let shown = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let transform = super::upright(page);
    let mut context = Context::new(transform, shown, &cache, page.xref(), settings.clone());
    interpret_page(page, &mut context, &mut weight);
}

/// Counts what is drawn.
struct Weight<'c> {
    calls: u64,
    points: u64,
    pixels: u64,
    /// How often something was asked to be drawn, for the look at the clock.
    looks: u32,
    /// What a tile or a mask takes, which is drawn anew wherever it is used.
    known: HashMap<u128, [u64; 3]>,
    begun: Instant,
    cancel: &'c CancelToken,
}

impl<'a> Weight<'_> {
    fn add(&mut self, calls: u64, points: u64, pixels: u64) {
        self.calls = self.calls.saturating_add(calls);
        self.points = self.points.saturating_add(points);
        self.pixels = self.pixels.saturating_add(pixels);
        self.looks = self.looks.wrapping_add(1);
        let over =
            self.calls > MOST_CALLS || self.points > MOST_POINTS || self.pixels > MOST_PICTURED;
        if over {
            resume_unwind(Box::new(Halt(NoPage::TooMuch)));
        }
        if self.looks.is_multiple_of(64) {
            if self.cancel.is_cancelled() {
                resume_unwind(Box::new(Halt(NoPage::Stopped)));
            }
            if self.begun.elapsed() > LONGEST_LOOK {
                resume_unwind(Box::new(Halt(NoPage::TooMuch)));
            }
        }
    }

    /// Counts what `draw` draws `times` over, going through it once for all uses of `key`.
    fn again(&mut self, key: u128, times: u64, draw: impl FnOnce(&mut Self)) {
        let one = if let Some(one) = self.known.get(&key) {
            *one
        } else {
            let before = [self.calls, self.points, self.pixels];
            // One that leads back to itself is met here again: it counts as nothing then.
            self.known.insert(key, [1, 0, 0]);
            draw(self);
            let after = [self.calls, self.points, self.pixels];
            let one = [0, 1, 2].map(|at| after[at] - before[at]);
            self.known.insert(key, one);
            [self.calls, self.points, self.pixels] = before;
            one
        };
        let [calls, points, pixels] = one.map(|one| one.saturating_mul(times));
        self.add(calls.max(1), points, pixels);
    }

    fn paint(&mut self, paint: &Paint<'a>) {
        let Paint::Pattern(pattern) = paint else {
            return;
        };
        match &**pattern {
            Pattern::Tiling(tile) => {
                // Tiles that lie over each other are all drawn for one.
                let copies = |side: f64, step: f32| (side / f64::from(step).abs()).ceil().max(1.0);
                let across = copies(tile.bbox.width(), tile.x_step);
                let down = copies(tile.bbox.height(), tile.y_step);
                let times = whole(across * down);
                self.again(tile.cache_key(), times, |weight| {
                    let _ = tile.interpret(weight, Affine::IDENTITY);
                });
            }
            Pattern::Shading(_) => self.add(200, 0, 0),
        }
    }

    fn mask(&mut self, mask: Option<&SoftMask<'a>>) {
        if let Some(mask) = mask {
            self.again(mask.cache_key(), 1, |weight| mask.interpret(weight));
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "what is no number or too large becomes the nearest there is"
)]
fn whole(number: f64) -> u64 {
    number as u64
}

fn len(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

impl<'a> Device<'a> for Weight<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _: &DrawMode) {
        self.paint(&props.paint);
        self.mask(props.soft_mask.as_ref());
        self.add(1, len(path.elements().len()), 0);
    }

    fn push_clip_path(&mut self, path: &ClipPath) {
        self.add(1, len(path.path.elements().len()), 0);
    }

    fn push_transparency_group(
        &mut self,
        _: f32,
        mask: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
        self.mask(mask.as_ref());
        self.add(20, 0, 0);
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        self.paint(&props.paint);
        self.mask(props.soft_mask.as_ref());
        self.add(1, len(run.glyphs().len()), 0);
        for glyph in run.glyphs() {
            if let Glyph::Type3(drawn) = &**glyph {
                drawn.interpret(self, props.transform, glyph.transform(), &props.paint);
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        self.mask(props.soft_mask.as_ref());
        let pixels = u64::from(image.width()) * u64::from(image.height());
        if pixels > LARGEST_PICTURE {
            resume_unwind(Box::new(Halt(NoPage::TooMuch)));
        }
        self.add(1, 0, pixels);
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}
}
