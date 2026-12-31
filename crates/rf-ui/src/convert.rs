//! 바꾸기 ▸ (CONV): the ways the files chosen can be made into others, as the menu has them, and the
//! window that asks what one of them needs, the pages to take out of a PDF file or the password that
//! locks it. The window works on a [`ConvertDraft`], which says what is wrong with it or gives the job.

use std::path::Path;

use rf_convert::Kind;
use rf_core::VPath;
use rf_jobs::{ConvertSpec, ErrorPolicy, JobId};
use rf_vfs::convert::{MediaFormat, PictureFormat, What};
use rf_vfs::{Lock, Password};

use crate::pack::PackProblem;
use crate::words;

/// The most pages one list asks for, which is past what any job takes.
const MOST_PAGES: u32 = 1_000_000;

/// The sizes that 용량 줄이기 ▸ offers beside the one that looks well, in bytes.
const SIZES: [u64; 4] = [10_000_000, 5_000_000, 2_000_000, 1_000_000];
/// The long sides that 긴 변 줄이기 ▸ offers, in pixels.
const SIDES: [u32; 3] = [2560, 1920, 1280];

/// What the files chosen can be made into.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConvertOffer {
    /// Each way all of them have, in the order of the menu. None: they are sounds and videos, and there
    /// is no program on this computer that converts them.
    pub ways: Vec<What>,
    /// A PDF file is made of all of them together, not one of each.
    pub one_pdf: bool,
    /// Videos are among them: a song is what is heard in one.
    pub videos: bool,
}

impl ConvertOffer {
    /// What files of `kinds` offer, on a computer with a program for sounds and videos or not
    /// (`media`); `None` for none, or when they have no way in common. Pictures that only get smaller
    /// become `same`.
    pub fn of(kinds: &[Kind], same: PictureFormat, media: bool) -> Option<ConvertOffer> {
        let mut ways = Kind::becomes(kinds, media);
        // An archive packed anew is made by 압축하기.
        ways.retain(|way| !matches!(way, What::Zip | What::SevenZip));
        if kinds.contains(&Kind::Archive) && ways.is_empty() {
            return None;
        }
        if ways.contains(&What::Smaller { at_most: None }) {
            ways.extend(SIZES.map(|bytes| What::Smaller {
                at_most: Some(bytes),
            }));
        }
        if !kinds.is_empty() && kinds.iter().all(|kind| *kind == Kind::Picture) {
            ways.extend(SIDES.map(|side| What::Pictures {
                format: same,
                long_side: Some(side),
            }));
        }
        // Would there be some with the program?
        if ways.is_empty() && (media || Kind::becomes(kinds, true).is_empty()) {
            return None;
        }
        Some(ConvertOffer {
            one_pdf: kinds.len() > 1 && rf_convert::makes_one(&What::Pdf, kinds),
            videos: kinds.contains(&Kind::Video),
            ways,
        })
    }

    /// Without what the files called `names` are already, all of them: a WAV made of a WAV is the same
    /// again.
    #[must_use]
    pub fn but_for(mut self, names: &[&Path]) -> ConvertOffer {
        self.ways.retain(|way| !is_already(way, names));
        self
    }
}

/// Whether all `names` have the ending of what `way` makes. A video in an MP4 file is not looked at:
/// what it is made with inside may be another thing, and playing everywhere is why one is made.
fn is_already(way: &What, names: &[&Path]) -> bool {
    let endings: &[&str] = match way {
        What::Pictures {
            format,
            long_side: None,
        } => match format {
            PictureFormat::Jpeg => &["jpg", "jpeg"],
            PictureFormat::Png => &["png"],
            PictureFormat::WebP => &["webp"],
        },
        What::Media(MediaFormat::Mp3) => &["mp3"],
        What::Media(MediaFormat::M4a) => &["m4a"],
        What::Media(MediaFormat::Wav) => &["wav"],
        What::Media(MediaFormat::Flac) => &["flac"],
        _ => return false,
    };
    names.iter().all(|name| {
        let ending = name.extension().unwrap_or_default();
        endings.iter().any(|one| ending.eq_ignore_ascii_case(one))
    })
}

/// What pictures called `names` stay when they only get smaller: PNG or WEBP when all of them are, JPG
/// else.
pub fn same_format<'a>(names: impl Iterator<Item = &'a Path>) -> PictureFormat {
    let names: Vec<&Path> = names.collect();
    let all = |ending: &str| {
        names.iter().all(|name| {
            name.extension()
                .is_some_and(|own| own.eq_ignore_ascii_case(ending))
        })
    };
    if all("png") {
        PictureFormat::Png
    } else if all("webp") {
        PictureFormat::WebP
    } else {
        PictureFormat::Jpeg
    }
}

/// The most letters of a list of pages that a name has.
const LISTED: usize = 40;

/// What the name of a file made for `what` has after that of its source, one of `kinds`, or of the first
/// of the `many` it is made of together.
pub fn tail(what: &What, kinds: &[Kind], many: usize) -> String {
    match what {
        // Of a workbook the maker names each sheet.
        What::Csv if kinds.iter().all(|kind| *kind == Kind::Table) => {
            words::name_of_table().to_owned()
        }
        What::Smaller { .. } => words::name_of_smaller().to_owned(),
        What::Pictures {
            long_side: Some(side),
            ..
        } => format!("_{side}"),
        What::Pick(pages) => words::name_of_pages(&listed(pages)),
        What::Locked => words::name_of_locked(true).to_owned(),
        What::Unlocked => words::name_of_locked(false).to_owned(),
        What::Pdf | What::Merged if many > 1 => format!(" {}", words::name_of_more(many - 1)),
        _ => String::new(),
    }
}

/// The list of pages `text` as a name has it: ` 1 ~ 3, 5` is `1-3,5`.
fn listed(text: &str) -> String {
    let own = |letter| {
        if rf_convert::is_page_range(letter) {
            '-'
        } else {
            letter
        }
    };
    let mut letters = text
        .chars()
        .filter(|letter| !letter.is_whitespace())
        .map(own);
    let mut listed: String = letters.by_ref().take(LISTED).collect();
    if letters.next().is_some() {
        listed.push('…');
    }
    listed.trim_matches(',').to_owned()
}

/// The command of the menu's item for `what`: `convert:png`, `convert:smaller-5000000`.
pub fn command(what: &What) -> String {
    let way = match what {
        What::Pictures { format, long_side } => match long_side {
            Some(side) => format!("{}-{side}", picture(*format).to_lowercase()),
            None => picture(*format).to_lowercase(),
        },
        What::Smaller { at_most: None } => "smaller".to_owned(),
        What::Smaller {
            at_most: Some(bytes),
        } => format!("smaller-{bytes}"),
        What::Pages(format) => format!("pages-{}", picture(*format).to_lowercase()),
        What::Pdf => "pdf".to_owned(),
        What::Pick(_) => "pick".to_owned(),
        What::Merged => "merge".to_owned(),
        What::Locked => "lock".to_owned(),
        What::Unlocked => "unlock".to_owned(),
        What::Hwp => "hwp".to_owned(),
        What::Hwpx => "hwpx".to_owned(),
        What::Text => "text".to_owned(),
        What::Csv => "csv".to_owned(),
        What::Xlsx => "xlsx".to_owned(),
        What::Media(format) => media(*format).to_lowercase(),
        What::Zip => "zip".to_owned(),
        What::SevenZip => "7z".to_owned(),
    };
    format!("convert:{way}")
}

/// One of each way that a menu may have (for the tests of the menu's words).
pub fn every_way() -> Vec<What> {
    let kinds = [
        Kind::Picture,
        Kind::Drawing,
        Kind::Pdf,
        Kind::Hwp,
        Kind::Hwpx,
        Kind::Office,
        Kind::Workbook,
        Kind::Table,
        Kind::Sound,
        Kind::Video,
    ];
    let offers = kinds
        .into_iter()
        .filter_map(|kind| ConvertOffer::of(&[kind; 2], PictureFormat::Jpeg, true));
    let mut ways: Vec<What> = Vec::new();
    for way in offers.flat_map(|offer| offer.ways) {
        if !ways.contains(&way) {
            ways.push(way);
        }
    }
    ways
}

/// How `format` is written.
pub fn picture(format: PictureFormat) -> &'static str {
    match format {
        PictureFormat::Jpeg => "JPG",
        PictureFormat::Png => "PNG",
        PictureFormat::WebP => "WEBP",
    }
}

/// How `format` is written.
pub fn media(format: MediaFormat) -> &'static str {
    match format {
        MediaFormat::Mp3 => "MP3",
        MediaFormat::M4a => "M4A",
        MediaFormat::Wav => "WAV",
        MediaFormat::Flac => "FLAC",
        MediaFormat::Mp4 => "MP4",
        MediaFormat::Gif => "GIF",
    }
}

/// The text fields of the window, in the order they show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConvertField {
    /// The pages, or the password.
    First,
    /// The password once more.
    Again,
}

impl ConvertField {
    pub const ALL: [ConvertField; 2] = [ConvertField::First, ConvertField::Again];
}

/// What the window asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConvertAsk {
    /// The pages that a file is made of.
    Pages(String),
    /// The password that is to lock the files.
    Lock {
        password: Password,
        again: Password,
        /// They show as they are typed.
        shown: bool,
    },
}

/// Why the window cannot start its job yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertProblem {
    NoPages,
    /// The text lists no pages.
    BadPages,
    NoPassword,
    /// The password was typed only once.
    PasswordOnce,
    PasswordsDiffer,
}

impl ConvertProblem {
    /// Whether something is wrong, rather than not said yet.
    pub fn warns(self) -> bool {
        match self {
            ConvertProblem::BadPages | ConvertProblem::PasswordsDiffer => true,
            ConvertProblem::NoPages | ConvertProblem::NoPassword | ConvertProblem::PasswordOnce => {
                false
            }
        }
    }

    pub fn field(self) -> ConvertField {
        match self {
            ConvertProblem::NoPages | ConvertProblem::BadPages | ConvertProblem::NoPassword => {
                ConvertField::First
            }
            ConvertProblem::PasswordOnce | ConvertProblem::PasswordsDiffer => ConvertField::Again,
        }
    }

    /// The same of the window that makes an archive, which says it in the same words.
    pub fn of_pack(self) -> Option<PackProblem> {
        match self {
            ConvertProblem::PasswordOnce => Some(PackProblem::PasswordOnce),
            ConvertProblem::PasswordsDiffer => Some(PackProblem::PasswordsDiffer),
            ConvertProblem::NoPages | ConvertProblem::BadPages | ConvertProblem::NoPassword => None,
        }
    }
}

/// The window that asks what a way needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvertDraft {
    pub sources: Vec<VPath>,
    pub ask: ConvertAsk,
    /// The pane it was asked for in, which selects what is made; none for one that goes on with a job
    /// of the last run.
    pub origin: Option<usize>,
    /// Another number for each window: its fields take their texts then.
    pub serial: i32,
    /// The job of the last run that this one is made in place of: it had a password, which is written
    /// nowhere.
    pub replaces: Option<JobId>,
}

impl ConvertDraft {
    /// The window that asks what `what` needs of `sources`; `None` for a way that needs nothing.
    pub fn new(
        what: &What,
        sources: Vec<VPath>,
        origin: Option<usize>,
        serial: i32,
    ) -> Option<ConvertDraft> {
        let ask = match what {
            What::Pick(pages) => ConvertAsk::Pages(pages.clone()),
            What::Locked => ConvertAsk::Lock {
                password: Password::new(""),
                again: Password::new(""),
                shown: false,
            },
            _ => return None,
        };
        Some(ConvertDraft {
            sources,
            ask,
            origin,
            serial,
            replaces: None,
        })
    }

    /// The window that asks again for the password of what the job `id` of the last run was to do.
    pub fn again(id: JobId, spec: ConvertSpec, serial: i32) -> Option<ConvertDraft> {
        let draft = ConvertDraft::new(&spec.what, spec.sources, None, serial)?;
        Some(ConvertDraft {
            replaces: Some(id),
            ..draft
        })
    }

    pub fn text(&self, field: ConvertField) -> &str {
        match (&self.ask, field) {
            (ConvertAsk::Pages(pages), ConvertField::First) => pages,
            (ConvertAsk::Pages(_), ConvertField::Again) => "",
            (ConvertAsk::Lock { password, .. }, ConvertField::First) => password.text(),
            (ConvertAsk::Lock { again, .. }, ConvertField::Again) => again.text(),
        }
    }

    /// The field `field` holds `text` now.
    pub fn edit(&mut self, field: ConvertField, text: &str) {
        match (&mut self.ask, field) {
            (ConvertAsk::Pages(pages), ConvertField::First) => text.clone_into(pages),
            (ConvertAsk::Pages(_), ConvertField::Again) => {}
            (ConvertAsk::Lock { password, .. }, ConvertField::First) => {
                *password = Password::new(text);
            }
            (ConvertAsk::Lock { again, .. }, ConvertField::Again) => *again = Password::new(text),
        }
    }

    /// The first thing that keeps the window from starting its job.
    pub fn problem(&self) -> Option<ConvertProblem> {
        self.spec(ErrorPolicy::Continue).err()
    }

    /// The job, which does about a file that fails what `errors` says.
    pub fn spec(&self, errors: ErrorPolicy) -> Result<ConvertSpec, ConvertProblem> {
        let (what, lock) = match &self.ask {
            ConvertAsk::Pages(pages) if pages.trim().is_empty() => {
                return Err(ConvertProblem::NoPages);
            }
            ConvertAsk::Pages(pages) if !lists_pages(pages) => {
                return Err(ConvertProblem::BadPages);
            }
            ConvertAsk::Pages(pages) => (What::Pick(pages.trim().to_owned()), Lock::None),
            ConvertAsk::Lock {
                password, again, ..
            } => {
                if password.text().is_empty() {
                    return Err(ConvertProblem::NoPassword);
                }
                if again.text().is_empty() {
                    return Err(ConvertProblem::PasswordOnce);
                }
                if password.text() != again.text() {
                    return Err(ConvertProblem::PasswordsDiffer);
                }
                let password = password.clone();
                let lock = Lock::With {
                    password,
                    names: false,
                };
                (What::Locked, lock)
            }
        };
        Ok(ConvertSpec {
            sources: self.sources.clone(),
            tail: tail(&what, &[Kind::Pdf], 1),
            what,
            together: false,
            lock,
            errors,
        })
    }
}

/// Whether `text` lists pages, as `1-3, 5` does. Whether the file has them the job finds.
fn lists_pages(text: &str) -> bool {
    let number = |text: &str| {
        let text = text.trim();
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        digits
            && text
                .parse()
                .is_ok_and(|page: u32| (1..=MOST_PAGES).contains(&page))
    };
    let mut parts = text
        .split(',')
        .filter(|part| !part.trim().is_empty())
        .peekable();
    parts.peek().is_some()
        && parts.all(|part| part.splitn(2, rf_convert::is_page_range).all(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(what: &What) -> ConvertDraft {
        let file = VPath::local(std::env::temp_dir().join("보고서.pdf")).expect("a path");
        ConvertDraft::new(what, vec![file], Some(1), 7).expect("it asks")
    }

    #[test]
    fn a_list_of_pages_is_told_from_what_is_none() {
        for text in ["1", " 1-3, 5 ", "7 ~ 2", "1,,2,", "3–4"] {
            assert!(lists_pages(text), "{text}");
        }
        for text in [
            "",
            ",",
            "a",
            "0",
            "0-3",
            "1-",
            "-1",
            "1-2-3",
            "1 2",
            "+1",
            "1.5",
            "99999999999",
        ] {
            assert!(!lists_pages(text), "{text}");
        }
    }

    #[test]
    fn the_window_for_pages_says_what_is_wrong_until_it_has_some() {
        let mut draft = draft(&What::Pick(String::new()));
        assert_eq!(draft.problem(), Some(ConvertProblem::NoPages));
        draft.edit(ConvertField::First, "1-");
        let problem = draft.problem().expect("wrong");
        assert!(problem.warns() && problem.field() == ConvertField::First);
        draft.edit(ConvertField::First, " 1-3, 5 ");
        let spec = draft.spec(ErrorPolicy::Ask).expect("a job");
        assert_eq!(spec.what, What::Pick("1-3, 5".to_owned()));
        assert_eq!(spec.tail, "_쪽 1-3,5");
        assert_eq!((spec.together, spec.errors), (false, ErrorPolicy::Ask));
        assert_eq!(spec.lock, Lock::None);
    }

    #[test]
    fn the_window_for_a_password_wants_it_twice() {
        let mut draft = draft(&What::Locked);
        assert_eq!(draft.problem(), Some(ConvertProblem::NoPassword));
        draft.edit(ConvertField::First, "비밀");
        assert_eq!(draft.problem(), Some(ConvertProblem::PasswordOnce));
        draft.edit(ConvertField::Again, "비");
        let problem = draft.problem().expect("wrong");
        assert_eq!(problem, ConvertProblem::PasswordsDiffer);
        assert!(problem.warns() && problem.field() == ConvertField::Again);
        draft.edit(ConvertField::Again, "비밀");
        let spec = draft.spec(ErrorPolicy::Continue).expect("a job");
        let password = Password::new("비밀");
        assert_eq!(
            (spec.what, spec.lock),
            (
                What::Locked,
                Lock::With {
                    password,
                    names: false
                }
            )
        );
        assert!(!format!("{draft:?}").contains("비밀"));
    }

    /// The name of what is made tells what was done to it, unless its ending does.
    #[test]
    fn a_name_says_what_was_done() {
        let side = |long_side| What::Pictures {
            format: PictureFormat::Jpeg,
            long_side,
        };
        let pick = |pages: &str| What::Pick(pages.to_owned());
        for (what, many, name) in [
            (side(None), 1, ""),
            (side(Some(1920)), 3, "_1920"),
            (What::Smaller { at_most: None }, 1, "_줄임"),
            (What::Pdf, 1, ""),
            (What::Pdf, 5, " 외 4개"),
            (What::Merged, 2, " 외 1개"),
            (What::Locked, 1, "_암호"),
            (What::Unlocked, 1, "_암호 해제"),
            (What::Text, 1, ""),
            (pick(" 1 ~ 3, 5–7,"), 1, "_쪽 1-3,5-7"),
        ] {
            assert_eq!(tail(&what, &[Kind::Pdf], many), name, "{what:?}");
        }
        // A table, and no workbook, says that Excel reads it right now.
        let csv = |kinds: &[Kind]| tail(&What::Csv, kinds, 1);
        assert_eq!(csv(&[Kind::Table; 2]), "_엑셀용");
        assert_eq!(csv(&[Kind::Table, Kind::Workbook]), "");
        let long = tail(&pick(&"12,".repeat(100)), &[Kind::Pdf], 1);
        assert!(long.ends_with('…') && long.chars().count() < 50, "{long}");
    }

    /// What the menu has is what the engine can do, with the sizes to choose from, and each way has a
    /// command of its own.
    #[test]
    fn an_offer_has_the_sizes_that_can_be_chosen() {
        let of = |kinds: &[Kind], media| ConvertOffer::of(kinds, PictureFormat::Png, media);
        let photo = of(&[Kind::Picture], false).expect("ways");
        let commands: Vec<String> = photo.ways.iter().map(command).collect();
        assert_eq!(
            commands[commands.len() - 8..],
            [
                "convert:smaller",
                "convert:smaller-10000000",
                "convert:smaller-5000000",
                "convert:smaller-2000000",
                "convert:smaller-1000000",
                "convert:png-2560",
                "convert:png-1920",
                "convert:png-1280"
            ]
        );
        let mut each = commands.clone();
        each.sort();
        each.dedup();
        assert_eq!(each.len(), commands.len());
        assert!(!photo.one_pdf);
        assert!(of(&[Kind::Picture, Kind::Drawing], false).is_some_and(|offer| offer.one_pdf));
        assert!(of(&[Kind::Picture, Kind::Hwp], false).is_some_and(|offer| !offer.one_pdf));
    }

    #[test]
    fn what_cannot_be_converted_offers_nothing_and_songs_without_a_program_say_so() {
        let of = |kinds: &[Kind], media| ConvertOffer::of(kinds, PictureFormat::Jpeg, media);
        assert_eq!(of(&[], true), None);
        assert_eq!(of(&[Kind::Archive], true), None);
        assert_eq!(of(&[Kind::Picture, Kind::Table], true), None);
        assert_eq!(of(&[Kind::Picture, Kind::Sound], false), None);
        let missing = of(&[Kind::Sound], false).expect("a word about it");
        assert_eq!(missing.ways, []);
        assert!(of(&[Kind::Sound], true).is_some_and(|offer| !offer.ways.is_empty()));
    }

    #[test]
    fn pictures_that_get_smaller_stay_what_all_of_them_are() {
        let of = |names: &[&'static str]| same_format(names.iter().map(Path::new));
        assert_eq!(of(&["a.png", "b.PNG"]), PictureFormat::Png);
        assert_eq!(of(&["a.webp"]), PictureFormat::WebP);
        assert_eq!(of(&["a.png", "b.jpg"]), PictureFormat::Jpeg);
        assert_eq!(of(&["a.heic"]), PictureFormat::Jpeg);
    }

    #[test]
    fn what_the_files_are_already_is_not_offered() {
        let of = |kind, names: &[&str]| {
            let names: Vec<_> = names.iter().map(Path::new).collect();
            let same = same_format(names.iter().copied());
            let offer = ConvertOffer::of(&vec![kind; names.len()], same, true).expect("an offer");
            offer.but_for(&names).ways
        };
        let picture = |format| What::Pictures {
            format,
            long_side: None,
        };
        let png = of(Kind::Picture, &["a.png", "b.PNG"]);
        assert!(!png.contains(&picture(PictureFormat::Png)));
        assert!(png.contains(&picture(PictureFormat::Jpeg)));
        // Smaller, one is not the same again.
        let small = |way: &What| {
            matches!(
                way,
                What::Pictures {
                    long_side: Some(_),
                    ..
                }
            )
        };
        assert_eq!(png.iter().filter(|way| small(way)).count(), SIDES.len());
        assert!(!of(Kind::Picture, &["a.jpg", "b.jpeg"]).contains(&picture(PictureFormat::Jpeg)));
        // One of them is something else.
        let both = of(Kind::Picture, &["a.jpg", "b.png"]);
        assert!(both.contains(&picture(PictureFormat::Jpeg)));
        assert!(both.contains(&picture(PictureFormat::Png)));
        let song = of(Kind::Sound, &["a.wav"]);
        assert!(!song.contains(&What::Media(MediaFormat::Wav)) && song.len() == 3);
        let film = of(Kind::Video, &["a.mp4"]);
        assert!(film.contains(&What::Media(MediaFormat::Mp4)));
    }

    #[test]
    fn a_way_that_needs_nothing_asks_nothing() {
        let ways = [What::Pdf, What::Unlocked, What::Merged, What::Text];
        for what in ways {
            assert_eq!(ConvertDraft::new(&what, Vec::new(), None, 1), None);
        }
    }
}
