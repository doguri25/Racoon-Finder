//! What the preview panel (VIEW-02) and quick look (VIEW-01) show of an item, and the work a
//! worker thread does to find it out ([`make_preview`]).
//!
//! The UI thread never opens the item: it asks for a [`PreviewRequest`] with a generation
//! ([`Effect::Preview`](crate::state::Effect::Preview)), and the worker
//! ([`Previewer`](crate::controller::Previewer)) waits [`PREVIEW_DELAY`] for the cursor to rest,
//! then reads the item and hands back a [`Previewed`] with that generation, which the state takes
//! only while it is still the one it waits for. A newer request stops an older one: the folder
//! count looks at its [`CancelToken`] between batches, and whatever the older one finds is
//! dropped.
//!
//! - A picture (by its extension, [`PictureKind::of_name`]) is read by `rf-preview` within
//!   [`Limits::PREVIEW`] and made at most [`MAX_SIDE`] pixels on its long side. One past the limits
//!   is not decoded ([`PreviewContent::TooLarge`]: its size shows). A drawing (SVG) that cannot be
//!   drawn shows as the text it is.
//! - Of a picture that can be an animation, quick look asks for the frames too, once it shows
//!   ([`Ask::Motion`]): they are read within [`MOTION_BYTES`], and one with more stays still.
//! - Of a PDF file the first page shows, and how many it has ([`PreviewContent::Pages`]).
//! - Of a font its letters show ([`PreviewContent::Font`]), drawn as a mask that the screen colors.
//! - Of a sound its names and the picture of its album show, and of a video a picture of it
//!   ([`PreviewContent::Media`]); both play ([`crate::state::PlayerAsk`]). The picture of a video is
//!   the system's, which may take its time: it is asked for once the rest shows ([`Ask::Still`]).
//! - Of an archive the first items show, and how much is in it ([`PreviewContent::Archive`]).
//! - A document of another program (Word, Excel, 한글) shows as that program draws it, or as macOS
//!   does ([`PreviewContent::Document`]).
//! - Any other file is read for its first [`TEXT_BYTES`]: a byte order mark (UTF-8, UTF-16)
//!   names the encoding, or it is guessed (UTF-8, EUC-KR, `Shift_JIS`, `windows-1252` …;
//!   [`rf_search::text_encoding`]), and `encoding_rs` decodes it. Code, a document and a table show
//!   as such ([`rf_preview::shown`]). Of bytes that are not text (a NUL, or many control
//!   characters) the first [`SHOWN_BYTES`] show ([`PreviewContent::Bytes`]).
//! - A folder shows how many items it has, counted on the worker up to [`MAX_ITEMS_COUNTED`], and
//!   once that shows, how much it holds ([`Ask::Size`]).
//! - Every decoder runs inside `catch_unwind`: a file that makes one fail or panic shows "미리 볼
//!   수 없습니다" ([`PreviewContent::Unavailable`]), as one that cannot be read does.

use std::fmt;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use rf_core::{Attributes, EntryKind, ErrorKind, VPath};
use rf_platform::thumbs::os_thumbnail;
use rf_preview::font::{self, NoFont, Wish};
use rf_preview::media::{Media, MediaKind};
use rf_preview::pdf::{self, NoPdf};
use rf_preview::shown::{Shown, shown};
use rf_preview::{Limits, PictureKind, Pixels, Refused, guarded};
use rf_vfs::{CancelToken, Provider, Vfs, VisibilityFilter};
use slint::{Rgba8Pixel, SharedPixelBuffer};

use crate::i18n;
use crate::loader::{followed, is_locked};
use crate::marks::Rows;
use crate::words;

mod document;
mod inside;
mod media;

pub use document::{
    DocumentAsk, DocumentNews, DocumentPreview, Drawer, Withheld, document_bytes, handler_drew,
    handler_fell, kept_from, reads_well,
};
pub use inside::SHOWN_ITEMS;

/// How long the cursor rests on an item before its preview is made: moving on within it asks for
/// nothing.
pub const PREVIEW_DELAY: Duration = Duration::from_millis(100);
/// The most pixels an image preview has on its long side; a larger image is made smaller.
pub const MAX_SIDE: u32 = 1600;
/// How long the first page of a PDF file may take.
const PAGE_LATEST: Duration = Duration::from_secs(10);
/// How wide the sample of a font is, in pixels.
const FONT_WIDTH: u16 = 480;
/// The memory the frames of an animation take at most in quick look.
pub const MOTION_BYTES: u64 = 128 * 1024 * 1024;
/// How much of a file a text preview reads: its first 256 KB.
pub const TEXT_BYTES: usize = 256 * 1024;
/// How many bytes show of a file that is no text.
pub const SHOWN_BYTES: usize = 4 * 1024;
/// How many items of a folder are counted at most ("항목 10000개 이상").
pub const MAX_ITEMS_COUNTED: usize = 10_000;

/// What the state asks a worker to preview: the item at `path`, of kind `kind`, with the
/// generation the answer carries. A folder counts its items as the panes show them (`filter`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewRequest {
    pub generation: u64,
    pub path: VPath,
    pub kind: EntryKind,
    pub filter: VisibilityFilter,
    pub ask: Ask,
}

/// What is asked of an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Its content.
    First,
    /// The picture with the frames of its animation: it shows already without them. The answer for
    /// one that does not move, or is too long, is [`PreviewContent::Plain`].
    Motion,
    /// The folder with its size: how many items it has shows already.
    Size(ItemCount),
    /// A picture of the video, as an image: what it says of itself shows already. The answer when
    /// there is none is [`PreviewContent::Plain`].
    Still,
    /// The first page of the document as the system draws it, as an image. The answer when there is
    /// none is [`PreviewContent::Plain`].
    Page,
    /// Its content as its letters say it, and not as a program draws it.
    Letters,
}

/// A preview the worker made for the request with `generation`.
#[derive(Clone, Debug, PartialEq)]
pub struct Previewed {
    pub generation: u64,
    pub content: PreviewContent,
}

/// What the preview of an item shows besides its name, kind, size and date.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewContent {
    /// The image, made small enough.
    Image(PreviewImage),
    /// The first part of a text file.
    Text(TextPreview),
    /// The first bytes of a file that is no text, and whether it has more ([`SHOWN_BYTES`]).
    Bytes { bytes: Arc<[u8]>, truncated: bool },
    /// The first page of a PDF file, unless it takes too much to draw, and how many pages it has.
    Pages {
        first: Option<PreviewImage>,
        pages: usize,
    },
    /// How many items a folder shows, and how much it holds, once that is known.
    Folder {
        count: ItemCount,
        size: Option<FolderSize>,
    },
    /// What is in an archive.
    Archive(ArchivePreview),
    /// A font.
    Font(FontPreview),
    /// A sound or a video.
    Media(Box<MediaPreview>),
    /// A document that another program wrote.
    Document(DocumentPreview),
    /// Nothing more than the facts: an empty file, a link, a special file.
    Plain,
    /// A picture or a PDF file too large to decode ([`Limits::PREVIEW`]): its size shows.
    TooLarge,
    /// A picture that only a codec of the system reads, and the system has none for it.
    NoCodec,
    /// A file stored online only (`Attributes::OFFLINE`: a cloud drive's placeholder), which
    /// opening would download: its facts show, and it is not opened.
    OnlineOnly,
    /// A file of an archive that is locked, and the password is not known, an archive whose list is
    /// locked, or a locked PDF file: opening it asks for it.
    Locked,
    /// It cannot be read, or its content is broken: "미리 볼 수 없습니다".
    Unavailable,
}

/// How many items a folder shows: `items`, and `more` when there are more than that
/// ([`MAX_ITEMS_COUNTED`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemCount {
    pub items: usize,
    pub more: bool,
}

/// How much is in a folder, everything under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderSize {
    pub bytes: u64,
    /// That is all of it: nothing was left out, for want of time or of the right to read it.
    pub whole: bool,
}

/// What is in an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivePreview {
    /// The first items, those of a folder after it.
    pub rows: Rows,
    /// How many files and folders it has, and how large they are unpacked.
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    /// That is all there is: it was looked through to its end in time.
    pub whole: bool,
    /// It has more items to show than `rows`.
    pub more: bool,
}

/// A font: what it calls itself, how many fonts its file has, and its letters in black, clear
/// elsewhere (`None` for one whose letters are pictures).
#[derive(Clone, Debug, PartialEq)]
pub struct FontPreview {
    pub family: Option<String>,
    pub style: Option<String>,
    pub faces: usize,
    pub letters: Option<PreviewImage>,
}

/// A sound or a video: what it says of itself, and a picture of it (that of its album for a sound).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaPreview {
    pub kind: MediaKind,
    /// Its `cover` is `still` here.
    pub about: Media,
    pub still: Option<PreviewImage>,
}

/// An image to show: its pixels, at most [`MAX_SIDE`] on the long side, the size the image has
/// (turned as its file says to show it), and the frames of an animation as large as they are, when
/// they were asked for ([`Ask::Motion`]).
#[derive(Clone)]
pub struct PreviewImage {
    pub pixels: SharedPixelBuffer<Rgba8Pixel>,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<(SharedPixelBuffer<Rgba8Pixel>, Duration)>,
}

impl fmt::Debug for PreviewImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreviewImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("shown", &(self.pixels.width(), self.pixels.height()))
            .field("frames", &self.frames.len())
            .finish_non_exhaustive()
    }
}

impl PartialEq for PreviewImage {
    fn eq(&self, other: &PreviewImage) -> bool {
        (self.width, self.height) == (other.width, other.height)
            && (self.pixels.width(), self.pixels.height())
                == (other.pixels.width(), other.pixels.height())
            && self.pixels.as_bytes() == other.pixels.as_bytes()
            && self.frames.len() == other.frames.len()
    }
}

/// The first part of a text file, as lines or as a table: the encoding it was read in (as `encoding_rs` names
/// it: `UTF-8`, `UTF-16LE`, `EUC-KR`), and whether the file goes on past what was read
/// ([`TEXT_BYTES`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPreview {
    pub rows: Rows,
    pub encoding: &'static str,
    pub truncated: bool,
}

/// What the first part of a file is as text ([`read_text`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextRead {
    Text(TextPreview),
    /// Not text: a NUL byte, or many control characters.
    Binary,
    /// Bytes that are not valid in the encoding they name or seem to be in.
    Malformed,
}

/// Makes the preview of `request` through `vfs`. Blocks: call it on a worker thread. `None`
/// when `cancel` stopped it (a newer request came).
pub fn make_preview(
    request: &PreviewRequest,
    vfs: &Vfs,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    if cancel.is_cancelled() {
        return None;
    }
    // A link or a special file is not opened: a FIFO's reader would wait for its writer.
    if !matches!(request.kind, EntryKind::File | EntryKind::Dir) {
        return Some(PreviewContent::Plain);
    }
    if request.ask == Ask::Still {
        return media::still_of(
            &request.path,
            os_thumbnail,
            media::STILL_SIDE,
            media::STILL_LATEST,
            cancel,
        );
    }
    if request.ask == Ask::Page {
        return document::page_of(&request.path, cancel);
    }
    let Ok(provider) = vfs.provider(&request.path) else {
        return Some(PreviewContent::Unavailable);
    };
    if let Ask::Size(count) = request.ask {
        let size = inside::size_of(&request.path, vfs, cancel)?;
        return Some(PreviewContent::Folder {
            count,
            size: Some(size),
        });
    }
    if request.kind == EntryKind::Dir {
        return count_items(
            provider.as_ref(),
            &request.path,
            request.filter,
            cancel,
            MAX_ITEMS_COUNTED,
        );
    }
    file_preview(provider.as_ref(), vfs, request, cancel)
}

/// The preview of the file `request` names: an image by its extension, else its first part as text.
/// `None` when `cancel` stopped it, which it looks at before it opens the file, after it read
/// it, and between the steps of an image's decoding ([`picture`]). A file stored online
/// only is not opened: the listing the state went by may be older than a cloud drive taking its
/// content away, so it asks again first.
fn file_preview(
    provider: &dyn Provider,
    vfs: &Vfs,
    request: &PreviewRequest,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    let path = &request.path;
    if cancel.is_cancelled() {
        return None;
    }
    if followed(provider, path).is_ok_and(|entry| entry.attributes.contains(Attributes::OFFLINE)) {
        return Some(PreviewContent::OnlineOnly);
    }
    if let Some(archive) = inside::archive(path, vfs, request.filter, cancel) {
        return Some(archive);
    }
    // In an archive the file may come after much that is unpacked first: that stops with `cancel`.
    let _reading = provider.reading(&[path], false, cancel);
    let mut stream = match provider.open_read(path) {
        Ok(stream) => stream,
        Err(_) if cancel.is_cancelled() => return None,
        Err(error) if is_locked(error.kind()) => return Some(PreviewContent::Locked),
        Err(_) => return Some(PreviewContent::Unavailable),
    };
    let Ok(length) = stream.seek(SeekFrom::End(0)) else {
        return Some(PreviewContent::Unavailable);
    };
    if stream.rewind().is_err() {
        return Some(PreviewContent::Unavailable);
    }
    if let Some(kind) = path.file_name().and_then(PictureKind::of_name) {
        return picture_preview(&mut stream, length, kind, request, cancel);
    }
    if length > 0 && path.file_name().is_some_and(pdf::is_named) {
        return pdf_preview(&mut stream, length, cancel);
    }
    if length > 0 && path.file_name().is_some_and(font::is_named) {
        return font_preview(&mut stream, length, cancel);
    }
    if length > 0
        && let Some(kind) = path.file_name().and_then(MediaKind::of_name)
    {
        return media::media_preview(&mut stream, length, kind, path, cancel);
    }
    let wanted = usize::try_from(length).map_or(TEXT_BYTES, |length| length.min(TEXT_BYTES));
    let mut head = Vec::with_capacity(wanted);
    let limit = u64::try_from(TEXT_BYTES).unwrap_or(u64::MAX);
    if stream.take(limit).read_to_end(&mut head).is_err() {
        return Some(PreviewContent::Unavailable);
    }
    if cancel.is_cancelled() {
        return None;
    }
    if head.is_empty() {
        return Some(PreviewContent::Plain);
    }
    let whole = u64::try_from(head.len()).is_ok_and(|read| read >= length);
    let text = text_preview(path, &head, whole);
    if request.ask == Ask::Letters {
        return Some(text);
    }
    Some(document::document_preview(path, length, &text).unwrap_or(text))
}

/// What `head`, the first part of the file at `path` (`whole` when it is all of it), shows as text,
/// or as bytes when it is none.
fn text_preview(path: &VPath, head: &[u8], whole: bool) -> PreviewContent {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match guarded(|| read_text(&name, head, whole)) {
        Some(TextRead::Text(text)) => PreviewContent::Text(text),
        Some(TextRead::Binary | TextRead::Malformed) => PreviewContent::Bytes {
            bytes: head[..head.len().min(SHOWN_BYTES)].into(),
            truncated: !whole || head.len() > SHOWN_BYTES,
        },
        None => PreviewContent::Unavailable,
    }
}

/// The whole of a file (`stream`, `length` bytes) that is not read in parts.
fn loaded(stream: &mut dyn Read, length: u64, cancel: &CancelToken) -> Result<Vec<u8>, Refused> {
    // What is read could be less than the file says it has: nothing is read of one too large.
    if length > Limits::PREVIEW.file {
        return Err(Refused::TooLarge);
    }
    match rf_preview::load(stream, Limits::PREVIEW, cancel) {
        Ok(bytes) => bytes,
        Err(_) if cancel.is_cancelled() => Err(Refused::Stopped),
        Err(_) => Err(Refused::Broken),
    }
}

/// The preview of the PDF file `stream` holds (`length` bytes); `None` when `cancel` stopped it.
fn pdf_preview(stream: &mut dyn Read, length: u64, cancel: &CancelToken) -> Option<PreviewContent> {
    let bytes = match loaded(stream, length, cancel) {
        Ok(bytes) => bytes,
        Err(refused) => return refusal(refused),
    };
    let side = u16::try_from(MAX_SIDE).unwrap_or(u16::MAX);
    Some(match pdf::first(bytes, side, PAGE_LATEST, cancel)? {
        Ok(first) => PreviewContent::Pages {
            first: first.pixels.ok().map(|page| still(&page)),
            pages: first.pages,
        },
        Err(NoPdf::Locked | NoPdf::WrongPassword | NoPdf::UnknownLock) => PreviewContent::Locked,
        Err(NoPdf::TooLarge) => PreviewContent::TooLarge,
        Err(NoPdf::Broken | NoPdf::NoPages | NoPdf::NoReader) => PreviewContent::Unavailable,
    })
}

/// The preview of the font `stream` holds (`length` bytes); `None` when `cancel` stopped it.
fn font_preview(
    stream: &mut dyn Read,
    length: u64,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    let bytes = match loaded(stream, length, cancel) {
        Ok(bytes) => bytes,
        Err(refused) => return refusal(refused),
    };
    let wish = Wish {
        width: FONT_WIDTH,
        sentences: words::font_sentences(),
        language: i18n::lang().code().to_owned(),
    };
    match font::sample(bytes, wish, cancel) {
        Ok(sample) => Some(PreviewContent::Font(FontPreview {
            family: sample.family,
            style: sample.style,
            faces: sample.faces,
            letters: sample.letters.as_ref().map(still),
        })),
        Err(NoFont::Broken) => Some(PreviewContent::Unavailable),
        Err(NoFont::TooMuch) => Some(PreviewContent::TooLarge),
        Err(NoFont::Stopped) => None,
    }
}

/// `pixels` as an image that is as large as they are.
pub(crate) fn still(pixels: &Pixels) -> PreviewImage {
    let Pixels {
        width,
        height,
        rgba,
    } = pixels;
    PreviewImage {
        pixels: SharedPixelBuffer::clone_from_slice(rgba, *width, *height),
        width: *width,
        height: *height,
        frames: Vec::new(),
    }
}

/// The preview of the picture `stream` holds (`length` bytes), called one of `kind`, or its frames
/// when `request` asks for them; `None` when `cancel` stopped it.
fn picture_preview(
    stream: &mut dyn Read,
    length: u64,
    kind: PictureKind,
    request: &PreviewRequest,
    cancel: &CancelToken,
) -> Option<PreviewContent> {
    let bytes = match loaded(stream, length, cancel) {
        Ok(bytes) => bytes,
        Err(refused) => return refusal(refused),
    };
    if request.ask == Ask::Motion {
        let moving = moving(&bytes, kind, cancel).map(PreviewContent::Image);
        return (!cancel.is_cancelled()).then(|| moving.unwrap_or(PreviewContent::Plain));
    }
    match picture(&bytes, kind, Limits::PREVIEW, cancel) {
        Ok(image) => Some(PreviewContent::Image(image)),
        Err(Refused::Broken) if kind == PictureKind::Svg && !bytes.is_empty() => {
            let head = &bytes[..bytes.len().min(TEXT_BYTES)];
            Some(text_preview(&request.path, head, head.len() == bytes.len()))
        }
        Err(refused) => refusal(refused),
    }
}

/// What shows of a picture that is `refused`; `None` when it was stopped.
fn refusal(refused: Refused) -> Option<PreviewContent> {
    match refused {
        Refused::TooLarge => Some(PreviewContent::TooLarge),
        Refused::Broken => Some(PreviewContent::Unavailable),
        Refused::NoCodec => Some(PreviewContent::NoCodec),
        Refused::Stopped => None,
    }
}

/// The animation `bytes` hold, called one of `kind`; `None` when it does not move, is too long or
/// was stopped.
fn moving(bytes: &[u8], kind: PictureKind, cancel: &CancelToken) -> Option<PreviewImage> {
    let frames = rf_preview::motion(bytes, kind, Limits::PREVIEW, MOTION_BYTES, cancel)?;
    // Each goes as its copy is made, so that no more than one is there twice.
    let frames: Vec<_> = frames
        .into_iter()
        .map(|frame| {
            let Pixels {
                width,
                height,
                rgba,
            } = &frame.pixels;
            let pixels = SharedPixelBuffer::clone_from_slice(rgba, *width, *height);
            (pixels, frame.shows)
        })
        .collect();
    let (first, _) = frames.first()?;
    Some(PreviewImage {
        pixels: first.clone(),
        width: first.width(),
        height: first.height(),
        frames,
    })
}

/// The picture `bytes` hold, called one of `kind`, within `limits` and at most [`MAX_SIDE`] pixels
/// on its long side.
pub fn picture(
    bytes: &[u8],
    kind: PictureKind,
    limits: Limits,
    cancel: &CancelToken,
) -> Result<PreviewImage, Refused> {
    let picture = rf_preview::read_small(bytes, kind, limits, MAX_SIDE, cancel)?;
    Ok(PreviewImage {
        width: picture.width,
        height: picture.height,
        ..still(&picture.pixels)
    })
}

/// How many items of the folder `dir` `filter` shows, up to `cap`: `(items, more)`, with
/// `more` when there are more than `cap`. Stops between batches once `cancel` is cancelled
/// (`None`); a folder that cannot be listed is [`PreviewContent::Unavailable`].
pub fn count_items(
    provider: &dyn Provider,
    dir: &VPath,
    filter: VisibilityFilter,
    cancel: &CancelToken,
    cap: usize,
) -> Option<PreviewContent> {
    if cancel.is_cancelled() {
        return None;
    }
    // The listing stops at its next batch once the count is past the cap, or once `cancel` is.
    let stop = CancelToken::new();
    let mut items = 0usize;
    let listed = provider.list(dir, &stop, &mut |batch| {
        items += batch
            .iter()
            .filter(|entry| filter.is_visible(entry))
            .count();
        if items > cap || cancel.is_cancelled() {
            stop.cancel();
        }
    });
    if cancel.is_cancelled() {
        return None;
    }
    let more = items > cap;
    match listed {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::Cancelled && more => {}
        Err(_) => return Some(PreviewContent::Unavailable),
    }
    let count = ItemCount {
        items: items.min(cap),
        more,
    };
    Some(PreviewContent::Folder { count, size: None })
}

/// Reads `bytes`, the first part of a file called `name` (`whole` when it is all of it), as text.
pub fn read_text(name: &str, bytes: &[u8], whole: bool) -> TextRead {
    let Some((encoding, mark)) = rf_search::text_encoding(bytes, whole) else {
        return TextRead::Binary;
    };
    let body = &bytes[mark..];
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let room = decoder
        .max_utf8_buffer_length(body.len())
        .unwrap_or(body.len().saturating_mul(3));
    let mut text = String::with_capacity(room);
    // A part cut inside a character leaves that character in the decoder: it is no error. At the
    // end of a file it shows as one that cannot be read.
    let (_, _, malformed) = decoder.decode_to_string(body, &mut text, false);
    if malformed {
        return TextRead::Malformed;
    }
    if whole {
        let _ = decoder.decode_to_string(&[], &mut text, true);
    }
    if rf_preview::text::is_no_text(&text) {
        return TextRead::Binary;
    }
    TextRead::Text(TextPreview {
        rows: match shown(name, &text, whole) {
            Shown::Lines(lines) => Rows::Lines(lines.into()),
            Shown::Table(table) => Rows::Table(table.into()),
        },
        encoding: encoding.name(),
        truncated: !whole,
    })
}

#[cfg(test)]
mod tests {
    use crate::pdf_files::numbered;
    use std::io::Cursor;
    use std::path::{Path, PathBuf};

    use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba, RgbaImage};

    use rf_preview::shown::{Line, MOST_LETTERS};

    use super::*;

    /// A picture of `width` × `height` pixels in `format`, made here rather than kept as a file.
    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let image: RgbaImage = ImageBuffer::from_fn(width, height, |x, y| {
            Rgba([
                u8::try_from(x % 256).unwrap_or(0),
                u8::try_from(y % 256).unwrap_or(0),
                128,
                255,
            ])
        });
        let mut bytes = Cursor::new(Vec::new());
        let image = if format == ImageFormat::Jpeg || format == ImageFormat::Bmp {
            DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(image).into_rgb8())
        } else {
            DynamicImage::ImageRgba8(image)
        };
        image
            .write_to(&mut bytes, format)
            .expect("the picture encodes");
        bytes.into_inner()
    }

    /// Korean prose, long enough for the encoding to be told.
    const KOREAN: &str = "다람쥐 헌 쳇바퀴에 타고파. 키스의 고유조건은 입술끼리 만나야 하고 특별한 기술은 \
                          필요치 않다. 오늘 회의에서는 설계안의 두 번째 판을 검토했습니다.\n\
                          둘째 줄입니다.\r\n셋째 줄\t탭 뒤\n";

    impl TextPreview {
        /// The letters of its lines.
        fn lines(&self) -> Vec<String> {
            match &self.rows {
                Rows::Lines(lines) => lines.iter().map(Line::text).collect(),
                other => panic!("no lines: {other:?}"),
            }
        }
    }

    fn text(read: TextRead) -> TextPreview {
        match read {
            TextRead::Text(text) => text,
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn euc_kr_text_is_told_and_read_in_korean() {
        let (bytes, _, unmappable) = encoding_rs::EUC_KR.encode(KOREAN);
        assert!(!unmappable);
        let read = text(read_text("a", &bytes, true));
        assert_eq!(read.encoding, "EUC-KR");
        assert!(!read.truncated);
        assert_eq!(
            read.lines(),
            [
                "다람쥐 헌 쳇바퀴에 타고파. 키스의 고유조건은 입술끼리 만나야 하고 특별한 기술은 \
                 필요치 않다. 오늘 회의에서는 설계안의 두 번째 판을 검토했습니다.",
                "둘째 줄입니다.",
                "셋째 줄    탭 뒤",
            ]
        );
    }

    #[test]
    fn utf8_and_utf16_with_a_mark_are_read() {
        let utf8 = text(read_text("a", KOREAN.as_bytes(), true));
        assert_eq!(utf8.encoding, "UTF-8");
        assert_eq!(utf8.lines()[1], "둘째 줄입니다.");
        // UTF-8 with its byte order mark, which does not show.
        let mut marked = vec![0xEF, 0xBB, 0xBF];
        marked.extend_from_slice("첫 줄\n".as_bytes());
        assert_eq!(text(read_text("a", &marked, true)).lines(), ["첫 줄"]);
        for (mark, encoding, big) in [
            ([0xFF, 0xFE], "UTF-16LE", false),
            ([0xFE, 0xFF], "UTF-16BE", true),
        ] {
            let mut bytes = mark.to_vec();
            for unit in "가나다\nabc".encode_utf16() {
                let pair = if big {
                    unit.to_be_bytes()
                } else {
                    unit.to_le_bytes()
                };
                bytes.extend_from_slice(&pair);
            }
            let read = text(read_text("a", &bytes, true));
            assert_eq!(read.encoding, encoding);
            assert_eq!(read.lines(), ["가나다", "abc"]);
        }
    }

    #[test]
    fn a_part_cut_inside_a_character_reads_up_to_it() {
        let bytes = "가나다라".as_bytes();
        // Cut in the middle of 라 (three bytes in UTF-8): the read stops before it.
        let read = text(read_text("a", &bytes[..10], false));
        assert_eq!(read.lines(), ["가나다"]);
        // EUC-KR cut in the middle of a syllable.
        let (euc, _, _) = encoding_rs::EUC_KR.encode(KOREAN);
        let read = text(read_text("a", &euc[..euc.len() - 1], false));
        assert_eq!(read.encoding, "EUC-KR");
    }

    #[test]
    fn bytes_that_are_no_text_are_told() {
        assert_eq!(
            read_text("a", b"PK\x03\x04\x00\x00binary", true),
            TextRead::Binary
        );
        // Control characters without a NUL: more than one in a hundred is no text.
        let mut controls = b"header ".repeat(20);
        controls.extend((1..=6u8).cycle().take(10));
        assert!(!controls.contains(&0));
        assert_eq!(read_text("a", &controls, true), TextRead::Binary);
        // One in more than a hundred is (a bell in a log), and tabs, line breaks, form feeds and
        // escapes are no controls here.
        let mut text = b"a line of a log ".repeat(10);
        text.push(0x07);
        text.extend_from_slice(b"\t\r\n\x0c\x1b[0m end\n");
        assert!(matches!(read_text("a", &text, true), TextRead::Text(_)));
        // A mark that names UTF-8 before bytes that are not.
        let mut broken = vec![0xEF, 0xBB, 0xBF];
        broken.extend_from_slice(&[b'a', 0xFF, 0xFE, 0xC3, b'b']);
        assert_eq!(read_text("a", &broken, true), TextRead::Malformed);
    }

    #[test]
    fn a_file_that_ends_within_a_letter_is_text() {
        for (bytes, encoding, line) in [
            (&"가나다".as_bytes()[..8], "UTF-8", "가나\u{fffd}"),
            (&"a\n가나다".as_bytes()[..9], "UTF-8", "가나\u{fffd}"),
            (&[0xFF, 0xFE, b'a', 0, b'b'], "UTF-16LE", "a\u{fffd}"),
            // One of an old encoding, which has such bytes for letters.
            (b"un caf\xe9", "windows-1252", "un caf\u{e9}"),
        ] {
            let read = text(read_text("a", bytes, true));
            assert_eq!(read.encoding, encoding, "{line}");
            assert_eq!(read.lines().last().map(String::as_str), Some(line));
        }
    }

    #[test]
    fn long_lines_are_cut_and_the_last_line_break_ends_the_text() {
        let long = "가".repeat(MOST_LETTERS + 50);
        let read = text(read_text("a", format!("{long}\nend\n").as_bytes(), true));
        let lines = read.lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].chars().count(), MOST_LETTERS + 1);
        assert!(lines[0].ends_with('…'));
        assert_eq!(lines[1], "end");
        // An empty line in the middle stays.
        assert_eq!(
            text(read_text("a", b"a\n\nb", true)).lines(),
            ["a", "", "b"]
        );
    }

    #[test]
    fn a_panic_in_the_work_is_kept_from_the_worker() {
        assert_eq!(guarded(|| 7), Some(7));
        let panicked: Option<u8> = guarded(|| panic!("a decoder's bug"));
        assert_eq!(panicked, None);
    }

    /// A folder for the files of a test, under the system's temporary folder (long on CI).
    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir().expect("a temporary folder")
    }

    fn vpath(path: &Path) -> VPath {
        VPath::local(path).expect("a local path")
    }

    fn request(path: &Path, kind: EntryKind) -> PreviewRequest {
        PreviewRequest {
            generation: 7,
            path: vpath(path),
            kind,
            filter: VisibilityFilter::default(),
            ask: Ask::First,
        }
    }

    fn preview_of(path: &Path, kind: EntryKind) -> PreviewContent {
        make_preview(
            &request(path, kind),
            &Vfs::with_local(),
            &CancelToken::new(),
        )
        .expect("not stopped")
    }

    fn holding(items: usize, more: bool) -> PreviewContent {
        let count = ItemCount { items, more };
        PreviewContent::Folder { count, size: None }
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("the file is written");
        path
    }

    #[test]
    fn files_are_previewed_by_what_they_hold() {
        let dir = scratch();
        let png = write(dir.path(), "사진.png", &encoded(30, 20, ImageFormat::Png));
        match preview_of(&png, EntryKind::File) {
            PreviewContent::Image(image) => assert_eq!((image.width, image.height), (30, 20)),
            other => panic!("not an image: {other:?}"),
        }
        let (euc, _, _) = encoding_rs::EUC_KR.encode(KOREAN);
        let notes = write(dir.path(), "메모.txt", &euc);
        match preview_of(&notes, EntryKind::File) {
            PreviewContent::Text(text) => {
                assert_eq!(text.encoding, "EUC-KR");
                assert_eq!(text.lines()[1], "둘째 줄입니다.");
            }
            other => panic!("not text: {other:?}"),
        }
        // A text file without an extension is text too.
        let readme = write(dir.path(), "README", b"hello\n");
        assert!(matches!(
            preview_of(&readme, EntryKind::File),
            PreviewContent::Text(_)
        ));
        let zip = write(dir.path(), "a.zip", b"PK\x03\x04\x00\x00\x00");
        // What is no text shows its bytes.
        let bytes = |shown| match shown {
            PreviewContent::Bytes { bytes, truncated } => (bytes.len(), truncated),
            other => panic!("not bytes: {other:?}"),
        };
        assert_eq!(bytes(preview_of(&zip, EntryKind::File)), (7, false));
        let program = write(dir.path(), "a.exe", &[0x4d, 0x5a, 0, 0xff].repeat(5_000));
        assert_eq!(
            bytes(preview_of(&program, EntryKind::File)),
            (SHOWN_BYTES, true)
        );
        // So does a text whose mark names an encoding it is not in.
        let odd = write(dir.path(), "a.log", b"\xef\xbb\xbfa\xff\xfe\xc3b");
        assert_eq!(bytes(preview_of(&odd, EntryKind::File)), (8, false));
        let empty = write(dir.path(), "empty.txt", b"");
        assert_eq!(preview_of(&empty, EntryKind::File), PreviewContent::Plain);
        let broken = write(dir.path(), "깨진.png", b"\x89PNG\r\n\x1a\nnot really");
        assert_eq!(
            preview_of(&broken, EntryKind::File),
            PreviewContent::Unavailable
        );
        let gone = dir.path().join("없음.txt");
        assert_eq!(
            preview_of(&gone, EntryKind::File),
            PreviewContent::Unavailable
        );
        // A link or a special file shows its facts only, and is not opened.
        assert_eq!(preview_of(&png, EntryKind::Symlink), PreviewContent::Plain);
        assert_eq!(preview_of(&png, EntryKind::Other), PreviewContent::Plain);
    }

    #[test]
    fn a_pdf_shows_its_first_page_and_how_many_it_has() {
        let dir = scratch();
        let file = write(dir.path(), "보고서.PDF", &numbered(12));
        match preview_of(&file, EntryKind::File) {
            PreviewContent::Pages {
                first: Some(page),
                pages: 12,
            } => {
                assert_eq!((page.width, page.height), (1200, 1600));
                assert!(page.pixels.as_bytes().iter().any(|byte| *byte < 100));
            }
            other => panic!("not a page: {other:?}"),
        }
        let locked = include_bytes!("../../rf-preview/tests/pdf/aes256.pdf");
        let locked = write(dir.path(), "잠긴.pdf", locked);
        assert_eq!(preview_of(&locked, EntryKind::File), PreviewContent::Locked);
        let broken = write(dir.path(), "깨진.pdf", b"%PDF-1.7 not really");
        let unavailable = PreviewContent::Unavailable;
        assert_eq!(preview_of(&broken, EntryKind::File), unavailable);
        let empty = write(dir.path(), "빈.pdf", b"");
        assert_eq!(preview_of(&empty, EntryKind::File), PreviewContent::Plain);
        let long = dir.path().join("큰.pdf");
        let made = std::fs::File::create(&long).expect("made");
        made.set_len(Limits::PREVIEW.file + 1).expect("made long");
        assert_eq!(preview_of(&long, EntryKind::File), PreviewContent::TooLarge);
    }

    #[test]
    fn a_picture_shows_with_at_most_1600_pixels_on_its_long_side() {
        let dir = scratch();
        let png = write(dir.path(), "큰.png", &encoded(3200, 800, ImageFormat::Png));
        match preview_of(&png, EntryKind::File) {
            PreviewContent::Image(image) => {
                assert_eq!((image.width, image.height), (3200, 800));
                assert_eq!((image.pixels.width(), image.pixels.height()), (1600, 400));
            }
            other => panic!("not an image: {other:?}"),
        }
    }

    #[test]
    fn the_frames_of_an_animation_come_when_they_are_asked_for() {
        let dir = scratch();
        let mut gif = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for shade in [0, 120, 240] {
            let frame = RgbaImage::from_pixel(20, 10, Rgba([shade, 0, 0, 255]));
            let delay = image::Delay::from_numer_denom_ms(70, 1);
            encoder
                .encode_frame(image::Frame::from_parts(frame, 0, 0, delay))
                .expect("encoded");
        }
        drop(encoder);
        let gif = write(dir.path(), "a.gif", &gif);
        let png = write(dir.path(), "a.png", &encoded(30, 20, ImageFormat::Png));
        let made = |path: &Path, ask| {
            let asked = PreviewRequest {
                ask,
                ..request(path, EntryKind::File)
            };
            make_preview(&asked, &Vfs::with_local(), &CancelToken::new()).expect("not stopped")
        };
        for (ask, frames) in [(Ask::First, 0), (Ask::Motion, 3)] {
            let PreviewContent::Image(image) = made(&gif, ask) else {
                panic!("not an image");
            };
            assert_eq!((image.width, image.height), (20, 10));
            assert_eq!(image.frames.len(), frames);
        }
        // One that does not move has none.
        assert_eq!(made(&png, Ask::Motion), PreviewContent::Plain);
    }

    #[test]
    fn a_drawing_shows_and_one_that_is_none_shows_as_text() {
        let dir = scratch();
        let whole = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
        let drawing = write(dir.path(), "로고.svg", whole.as_bytes());
        match preview_of(&drawing, EntryKind::File) {
            PreviewContent::Image(image) => assert_eq!((image.width, image.height), (20, 10)),
            other => panic!("not an image: {other:?}"),
        }
        let half = write(dir.path(), "쓰는 중.svg", &whole.as_bytes()[..30]);
        match preview_of(&half, EntryKind::File) {
            PreviewContent::Text(text) => assert_eq!(text.lines(), [&whole[..30]]),
            other => panic!("not text: {other:?}"),
        }
        let empty = write(dir.path(), "빈.svg", b"");
        assert_eq!(
            preview_of(&empty, EntryKind::File),
            PreviewContent::Unavailable
        );
        // One that would take an hour to draw.
        let shapes = r#"<rect width="20" height="10"/>"#.repeat(200_000);
        let heavy = whole.replace("/>", &format!(">{shapes}</svg>"));
        let heavy = write(dir.path(), "무거운.svg", heavy.as_bytes());
        assert_eq!(
            preview_of(&heavy, EntryKind::File),
            PreviewContent::TooLarge
        );
    }

    #[test]
    fn a_photo_the_system_has_no_codec_for_says_so() {
        let dir = scratch();
        let bytes = include_bytes!("../../rf-platform/src/pictures/turned.heic");
        let photo = write(dir.path(), "IMG_0001.HEIC", bytes);
        match preview_of(&photo, EntryKind::File) {
            PreviewContent::Image(image) => assert_eq!((image.width, image.height), (64, 128)),
            PreviewContent::NoCodec if !cfg!(target_os = "macos") => {}
            other => panic!("neither: {other:?}"),
        }
    }

    #[test]
    fn only_the_first_part_of_a_long_text_is_read() {
        let dir = scratch();
        let line = "0123456789abcdef\n".repeat(TEXT_BYTES / 17 + 100);
        let long = write(dir.path(), "long.log", line.as_bytes());
        match preview_of(&long, EntryKind::File) {
            PreviewContent::Text(text) => {
                assert!(text.truncated);
                let read: usize = text.lines().iter().map(|line| line.len() + 1).sum();
                assert!(read <= TEXT_BYTES + 1, "{read}");
                assert!(read > TEXT_BYTES - 20, "{read}");
            }
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn an_image_file_past_50_mb_shows_its_size_only() {
        let dir = scratch();
        let path = dir.path().join("huge.png");
        let file = std::fs::File::create(&path).expect("the file is made");
        file.set_len(Limits::PREVIEW.file + 1)
            .expect("the file grows");
        drop(file);
        assert_eq!(preview_of(&path, EntryKind::File), PreviewContent::TooLarge);
    }

    #[test]
    fn a_folder_counts_the_items_the_panes_show_up_to_a_cap() {
        let dir = scratch();
        for name in ["a", "b", "c"] {
            write(dir.path(), name, b"x");
        }
        std::fs::create_dir(dir.path().join("sub")).expect("a folder");
        write(dir.path(), ".hidden", b"x");
        let provider = Vfs::with_local()
            .provider(&vpath(dir.path()))
            .expect("a provider");
        let count = |filter, cap| {
            count_items(
                provider.as_ref(),
                &vpath(dir.path()),
                filter,
                &CancelToken::new(),
                cap,
            )
        };
        let shown = VisibilityFilter::default();
        let all = VisibilityFilter {
            show_hidden: true,
            ..shown
        };
        // `.hidden` is hidden on every system the tests run on: a dot file on Unix; Windows
        // needs the attribute.
        if cfg!(windows) {
            rf_platform::set_attributes(&vpath(&dir.path().join(".hidden")), Attributes::HIDDEN)
                .expect("the file is hidden");
        }
        assert_eq!(count(shown, 100), Some(holding(4, false)));
        assert_eq!(count(all, 100), Some(holding(5, false)));
        assert_eq!(count(all, 3), Some(holding(3, true)));
        // Stopped, it gives nothing.
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(
            count_items(provider.as_ref(), &vpath(dir.path()), all, &cancel, 100),
            None
        );
        // A folder that is not there cannot be previewed.
        assert_eq!(
            count_items(
                provider.as_ref(),
                &vpath(&dir.path().join("없음")),
                all,
                &CancelToken::new(),
                100
            ),
            Some(PreviewContent::Unavailable)
        );
        // Through the request.
        assert_eq!(preview_of(dir.path(), EntryKind::Dir), holding(4, false));
    }

    #[test]
    fn a_font_shows_its_letters_and_a_broken_one_that_it_cannot() {
        let dir = scratch();
        let font = crate::font_files::Make::new("다람쥐 헌 쳇바퀴에 타고파").done();
        let whole = write(dir.path(), "글꼴.ttf", &font);
        match preview_of(&whole, EntryKind::File) {
            PreviewContent::Font(font) => {
                assert_eq!(font.family.as_deref(), Some("Squares"));
                let letters = font.letters.expect("letters");
                assert_eq!(letters.width, u32::from(FONT_WIDTH));
                assert!(letters.pixels.as_bytes().iter().any(|byte| *byte > 0));
            }
            other => panic!("not a font: {other:?}"),
        }
        let broken = write(dir.path(), "깨짐.ttf", &font[..60]);
        assert_eq!(
            preview_of(&broken, EntryKind::File),
            PreviewContent::Unavailable
        );
        let empty = write(dir.path(), "빈.ttf", b"");
        assert_eq!(preview_of(&empty, EntryKind::File), PreviewContent::Plain);
    }

    #[test]
    fn an_archive_and_a_folder_tell_what_they_hold() {
        let dir = scratch();
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("a.txt", options).expect("begun");
        let zip = zip.finish().expect("ended").into_inner();
        let zip = write(dir.path(), "a.zip", &zip);
        let files = crate::files::Files::new(&dir.path().join("inside"));
        let made = |asked: &PreviewRequest| {
            make_preview(asked, &files.readable(), &CancelToken::new()).expect("not stopped")
        };
        let shown = made(&request(&zip, EntryKind::File));
        assert!(matches!(shown, PreviewContent::Archive(_)), "{shown:?}");
        // A file that only has the name of one shows as what it is.
        let text = write(dir.path(), "b.zip", b"hello\n");
        let shown = made(&request(&text, EntryKind::File));
        assert!(matches!(shown, PreviewContent::Text(_)), "{shown:?}");
        // The size of a folder comes with the count it was asked with.
        let folder = dir.path().join("c");
        std::fs::create_dir(&folder).expect("a folder");
        write(&folder, "d", &[0; 70]);
        let count = ItemCount {
            items: 5,
            more: true,
        };
        let asked = PreviewRequest {
            ask: Ask::Size(count),
            ..request(&folder, EntryKind::Dir)
        };
        let size = Some(FolderSize {
            bytes: 70,
            whole: true,
        });
        assert_eq!(made(&asked), PreviewContent::Folder { count, size });
    }

    #[test]
    fn a_stopped_request_does_no_more_work() {
        let stopped = CancelToken::new();
        stopped.cancel();
        let dir = scratch();
        let png = write(dir.path(), "a.png", &encoded(30, 20, ImageFormat::Png));
        let notes = write(dir.path(), "a.txt", b"hello\n");
        let vfs = Vfs::with_local();
        for (path, kind) in [
            (png.as_path(), EntryKind::File),
            (notes.as_path(), EntryKind::File),
            (dir.path(), EntryKind::Dir),
        ] {
            assert_eq!(
                make_preview(&request(path, kind), &vfs, &stopped),
                None,
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_locked_file_says_so_until_its_password_is_known() {
        const LOCKED: &str = "/../rf-archive/tests/data/7z/locked.7z";
        let dir = scratch();
        let file = dir.path().join("locked.7z");
        let from = format!("{}{LOCKED}", env!("CARGO_MANIFEST_DIR"));
        std::fs::copy(from, &file).expect("copied");
        let files = crate::files::Files::new(&dir.path().join("inside"));
        let top = VPath::archive(&VPath::local(&file).expect("a path"));
        let path = top.join("docs").and_then(|docs| docs.join("text.txt"));
        let wanted = PreviewRequest {
            path: path.expect("a name"),
            ..request(&file, EntryKind::File)
        };
        let made = |cancel| make_preview(&wanted, &files.readable(), &cancel);
        assert_eq!(made(CancelToken::new()), Some(PreviewContent::Locked));
        let password = rf_vfs::Password::new("secret");
        files
            .archives()
            .unlock(&wanted.path, &password)
            .expect("right");
        let shown = made(CancelToken::new());
        assert!(matches!(shown, Some(PreviewContent::Text(_))), "{shown:?}");
    }

    #[test]
    fn a_file_stored_online_only_since_it_was_listed_is_not_opened() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = scratch();
        let notes = write(dir.path(), "notes.txt", b"hello\n");
        let png = write(dir.path(), "a.png", &encoded(30, 20, ImageFormat::Png));
        // A cloud drive took their content away after the listing: the files are online only
        // now, and reading them would download them.
        let opened = Arc::new(AtomicBool::new(false));
        let heard = Arc::clone(&opened);
        let vfs = crate::test_provider::Hooked::vfs(
            |_, entry| entry.attributes |= Attributes::OFFLINE,
            move |_| heard.store(true, Ordering::SeqCst),
        );
        for path in [&notes, &png] {
            assert_eq!(
                make_preview(&request(path, EntryKind::File), &vfs, &CancelToken::new()),
                Some(PreviewContent::OnlineOnly),
                "{path:?}"
            );
        }
        assert!(!opened.load(Ordering::SeqCst), "nothing was opened");
        // As they are on the disk, they are read.
        let vfs = crate::test_provider::Hooked::vfs(|_, _| {}, |_| {});
        assert!(matches!(
            make_preview(&request(&notes, EntryKind::File), &vfs, &CancelToken::new()),
            Some(PreviewContent::Text(_))
        ));
    }
}
