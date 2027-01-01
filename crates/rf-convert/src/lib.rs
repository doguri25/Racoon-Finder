//! Makes files of another kind out of files (PRD 5.9, CONV): pictures, PDF files, documents, tables,
//! songs and videos.
//!
//! The files are not trusted, and what reads them is large. So the app starts itself once more for
//! each task ([`begin`]), and that program does all of it: it is bounded, ends when the task is
//! cancelled, and writes into nothing but the empty folder it is given. Who asks takes the files from
//! there ([`Made`]) and gives them their places.
//!
//! - [`Kind`] tells what a file is by its name, and [`Kind::becomes`] what it can be made into.
//! - [`convert`] does it. It blocks: call it on a worker thread.
//! - [`TextReader`] tells what is written in a document ([`DocumentText`]), in such a program too.
//!
//! Archives are packed again by the jobs that pack and unpack: here they only have a kind.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::Path;

use rf_archive::Format;
use rf_preview::PictureKind;
use rf_preview::media::MediaKind;
use serde::{Deserialize, Serialize};

mod camera;
mod color;
mod document;
mod encode;
mod ink;
mod jpeg;
mod media;
mod pages;
mod paper;
mod parts;
mod pdf;
mod picture;
mod run;
mod smaller;
mod table;
mod text;
mod whole;
mod work;

use rf_vfs::convert::Converter;
pub use rf_vfs::convert::{
    Made, MediaFormat, NotMade, Order, PictureFormat, Progress, Results, What,
};
pub use rf_vfs::{CancelToken, Password};
pub use run::begin;
pub use text::{DocumentText, NoText, Part, Piece, Place, TextKind, TextReader, text_kind};
use work::Task;

/// What a file is, as far as it matters for what it can become.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Picture,
    Drawing,
    Pdf,
    Hwp,
    Hwpx,
    /// DOCX or PPTX.
    Office,
    Workbook,
    /// CSV or TSV.
    Table,
    Sound,
    Video,
    Archive,
}

impl Kind {
    /// The kind of a file called `name`; `None` for one that becomes nothing else here.
    pub fn of_name(name: &OsStr) -> Option<Kind> {
        /// Notes for an instrument, which have no sound of their own.
        const NOTES: [&str; 2] = ["mid", "midi"];
        match PictureKind::of_name(name) {
            Some(PictureKind::Svg) => return Some(Kind::Drawing),
            Some(_) => return Some(Kind::Picture),
            None => {}
        }
        if rf_preview::pdf::is_named(name) {
            return Some(Kind::Pdf);
        }
        // A dot file (`.csv`) has no extension.
        let extension = Path::new(name).extension()?;
        let is = |known: &[&str]| known.iter().any(|one| extension.eq_ignore_ascii_case(one));
        for (known, kind) in [
            (&["hwp"][..], Kind::Hwp),
            (&["hwpx"], Kind::Hwpx),
            (&["docx", "pptx"], Kind::Office),
            (&["xlsx"], Kind::Workbook),
            (&["csv", "tsv"], Kind::Table),
        ] {
            if is(known) {
                return Some(kind);
            }
        }
        match MediaKind::of_name(name) {
            Some(MediaKind::Sound) if is(&NOTES) => None,
            Some(MediaKind::Sound) => Some(Kind::Sound),
            Some(MediaKind::Video) => Some(Kind::Video),
            None => Format::is_archive_name(name).then_some(Kind::Archive),
        }
    }

    /// What files of `kinds` can become, all of them; none for no file. Sounds and videos become
    /// something only when there is `media`, an `FFmpeg`.
    ///
    /// Each stands once, without the number or the pages that somebody chooses for it: a menu makes
    /// several of [`What::Pictures`] (with a long side) and [`What::Smaller`] (with a size).
    pub fn becomes(kinds: &[Kind], media: bool) -> Vec<What> {
        let Some((first, rest)) = kinds.split_first() else {
            return Vec::new();
        };
        let others: HashSet<Kind> = rest.iter().copied().collect();
        let mut all = first.menu(media);
        for other in others {
            let menu = other.menu(media);
            all.retain(|what| menu.contains(what));
        }
        if rest.is_empty() {
            all.retain(|what| *what != What::Merged);
        }
        all
    }

    /// What one file of this kind can become, and several together.
    fn menu(self, media: bool) -> Vec<What> {
        use PictureFormat::{Jpeg, Png, WebP};
        const PAGES: [What; 3] = [What::Pdf, What::Pages(Jpeg), What::Pages(Png)];
        const SMALLER: What = What::Smaller { at_most: None };
        let picture = |format| What::Pictures {
            format,
            long_side: None,
        };
        let pages_and = |more: &[What]| [&PAGES[..], more].concat();
        match self {
            Kind::Picture => vec![
                picture(Jpeg),
                picture(Png),
                picture(WebP),
                What::Pdf,
                SMALLER,
            ],
            Kind::Drawing => vec![picture(Png), picture(Jpeg), picture(WebP), What::Pdf],
            Kind::Pdf => vec![
                What::Pages(Jpeg),
                What::Pages(Png),
                SMALLER,
                What::Pick(String::new()),
                What::Merged,
                What::Locked,
                What::Unlocked,
                What::Text,
            ],
            Kind::Hwp => pages_and(&[What::Hwpx, What::Text]),
            Kind::Hwpx => pages_and(&[What::Hwp, What::Text]),
            Kind::Office => PAGES.to_vec(),
            Kind::Workbook => pages_and(&[What::Csv]),
            Kind::Table => vec![What::Csv, What::Xlsx],
            Kind::Sound | Kind::Video if !media => Vec::new(),
            Kind::Sound => {
                use MediaFormat::{Flac, M4a, Mp3, Wav};
                [Mp3, M4a, Wav, Flac].map(What::Media).to_vec()
            }
            Kind::Video => {
                use MediaFormat::{Gif, Mp3, Mp4};
                let mut all = [Mp4, Mp3, Gif].map(What::Media).to_vec();
                all.push(SMALLER);
                all
            }
            Kind::Archive => vec![What::Zip, What::SevenZip],
        }
    }
}

/// Whether `what` makes one file of all of `kinds` together, not one of each.
pub fn makes_one(what: &What, kinds: &[Kind]) -> bool {
    match what {
        What::Merged => true,
        What::Pdf => kinds
            .iter()
            .all(|kind| matches!(kind, Kind::Picture | Kind::Drawing)),
        _ => false,
    }
}

/// The signs that people write between the first and the last of some pages: `1-3`, `1~3`.
pub fn is_page_range(letter: char) -> bool {
    matches!(
        letter,
        '-' | '~' | '\u{2013}' | '\u{223c}' | '\u{301c}' | '\u{ff5e}'
    )
}

/// Whether there is a program on this computer that converts sounds and videos. It looks at the disk:
/// call it on a worker thread.
pub fn converts_media() -> bool {
    rf_platform::ffmpeg::find().is_some()
}

/// What makes the files, for the jobs of the app.
#[derive(Clone, Copy, Debug, Default)]
pub struct Files;

impl Converter for Files {
    fn convert(
        &self,
        order: &Order<'_>,
        into: &Path,
        tell: &mut dyn FnMut(Progress),
        cancel: &CancelToken,
    ) -> Results {
        convert(order, into, tell, cancel)
    }
}

/// Makes what `order` asks for, in the empty folder `into`: in a program of its own, once
/// [`rf_preview::apart::begin`] knows which that is.
///
/// One source that fails does not stop the others. Nothing is left in `into` of one that failed, but the
/// folders of those that were made are. Two sources may give the same name ([`Made::name`]).
pub fn convert(
    order: &Order<'_>,
    into: &Path,
    tell: &mut dyn FnMut(Progress),
    cancel: &CancelToken,
) -> Results {
    run::all(Task::new(order, into), tell, cancel)
}
