//! What is asked of the one who makes files of another kind (PRD 5.9, CONV), and what comes of it. The
//! app has the [`Converter`]; a job gives it an empty folder and takes from there what it made.

use std::ffi::OsString;
use std::fmt::Debug;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{CancelToken, Password};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PictureFormat {
    Jpeg,
    Png,
    WebP,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaFormat {
    Mp3,
    M4a,
    Wav,
    Flac,
    Mp4,
    /// The first 15 seconds.
    Gif,
}

/// What is to be made.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum What {
    /// One picture of each, no longer on its long side than `long_side`.
    Pictures {
        format: PictureFormat,
        long_side: Option<u32>,
    },
    /// The same kind of file with fewer bytes: `at_most` of them when that is given.
    Smaller {
        at_most: Option<u64>,
    },
    /// One PDF file of each, or of pictures one of all of them, in their order.
    Pdf,
    /// A folder of each with a picture of every page.
    Pages(PictureFormat),
    /// The pages `1-3, 5` of a PDF file.
    Pick(String),
    /// One PDF file of all of them, in their order.
    Merged,
    /// A PDF file that opens with the password only.
    Locked,
    /// A PDF file that opens without its password.
    Unlocked,
    Hwp,
    Hwpx,
    /// What is written in it.
    Text,
    /// UTF-8 with its mark, which Excel reads right; of a workbook one for each sheet.
    Csv,
    Xlsx,
    Media(MediaFormat),
    Zip,
    SevenZip,
}

/// One file or folder that was made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    /// Where it is: in the folder that was given, or in a folder of that.
    #[serde(with = "place")]
    pub path: PathBuf,
    /// What it is to be called beside the first of its sources.
    pub name: OsString,
    /// Which of the sources it was made of; the first, when it was all of them.
    pub source: usize,
    /// Whether something of the source is not in it, or not as it was there: a chart that cannot be
    /// drawn, a sheet that is hidden, the subtitles of a video.
    pub is_partial: bool,
}

impl Made {
    /// One at `path` that is to be called `name`, with all of the first source in it.
    pub fn new(path: PathBuf, name: OsString) -> Made {
        Made {
            path,
            name,
            source: 0,
            is_partial: false,
        }
    }
}

/// How the place of a file is written: a [`PathBuf`] itself only is when it is text.
mod place {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
        path.as_os_str().serialize(to)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<PathBuf, D::Error> {
        OsString::deserialize(from).map(PathBuf::from)
    }
}

/// Why there is no file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotMade {
    /// The file is not what its name says, or is damaged.
    Broken,
    /// It is past what is read of such a file.
    TooLarge,
    /// Making it takes more memory or time than it may.
    TooMuch,
    /// It opens with a password, and none or another was given.
    Password,
    /// It is locked in a way that is not opened here, whatever the password.
    Locked,
    /// It has not what was asked for: no such page, no text.
    Nothing,
    /// It cannot be made as small as was asked.
    NotSmaller,
    /// The system has no codec for it.
    NoCodec,
    /// No font of this computer has the letters it is written in.
    NoFont,
    /// A workbook has formulas that no program has worked out yet: saved once by one that does, it has
    /// their values.
    NoValues,
    /// There is no `FFmpeg` on this computer.
    NoProgram,
    /// The disk refused.
    Io {
        /// The number the system gave the error.
        os: Option<i32>,
        text: String,
    },
    Cancelled,
}

impl NotMade {
    /// The word the log writes for it. It is English whatever language the app shows.
    pub const fn name(&self) -> &'static str {
        match self {
            NotMade::Broken => "convert_broken",
            NotMade::TooLarge => "convert_too_large",
            NotMade::TooMuch => "convert_too_much",
            NotMade::Password => "convert_password",
            NotMade::Locked => "convert_locked",
            NotMade::Nothing => "convert_nothing",
            NotMade::NotSmaller => "convert_not_smaller",
            NotMade::NoCodec => "convert_no_codec",
            NotMade::NoFont => "convert_no_font",
            NotMade::NoValues => "convert_no_values",
            NotMade::NoProgram => "convert_no_program",
            NotMade::Io { .. } => "convert_io",
            NotMade::Cancelled => "convert_cancelled",
        }
    }
}

impl From<io::Error> for NotMade {
    fn from(error: io::Error) -> NotMade {
        NotMade::Io {
            os: error.raw_os_error(),
            text: error.to_string(),
        }
    }
}

/// How far it is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// The source at work.
    pub source: usize,
    /// The share of all that is done, from 0 to 1.
    pub done: f32,
}

/// What came of each source: what was made of it, or why nothing was. Of an order for all of them
/// together, the first tells it, and the rest have nothing; when it was not made, the one that is to blame
/// tells why.
pub type Results = Vec<Result<Vec<Made>, NotMade>>;

/// What is asked for, and of what.
#[derive(Clone, Copy, Debug)]
pub struct Order<'a> {
    pub what: &'a What,
    pub sources: &'a [PathBuf],
    /// Whether one file is made of all of them, and not one of each.
    pub together: bool,
    /// A source that is locked may open with any of these. What is to be locked opens with the first
    /// ([`What::Locked`]).
    pub passwords: &'a [Password],
}

/// Makes files of another kind.
pub trait Converter: Debug + Send + Sync {
    /// Makes what `order` asks for, in the empty folder `into` and nowhere else. It blocks until all is
    /// done; `cancel` ends it soon, and then nothing writes to `into` any more. A source that could not be
    /// read for what the disk said is [`NotMade::Io`], and none that is broken; and so is a file that could
    /// not be written to its end, which some disks say only when it is closed.
    fn convert(
        &self,
        order: &Order<'_>,
        into: &Path,
        tell: &mut dyn FnMut(Progress),
        cancel: &CancelToken,
    ) -> Results;
}
