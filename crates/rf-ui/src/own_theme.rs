//! What the windows show besides the built-in themes ([`crate::theme`]): the theme of the user's own
//! file (내 테마, THEME-05), and the system's accent color over 밝게 and 어둡게 (THEME-06).
//!
//! The file is a token file like the built-in ones. 지금 테마를 이 폴더에 파일로 저장 writes one to
//! begin with, and 선택한 파일을 내 테마로 쓰기 reads the one the user made of it: it is checked, and
//! copied to the app's config folder as [`FILE`], so that the user's own may move or go.
//!
//! Every window of the app shows the same: what they show is kept here, for the thread of the
//! windows.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rf_core::{ErrorKind, VPath};

use crate::config_file::ConfigFile;
use crate::settings::ThemeChoice;
use crate::theme::{self, Builtin, Rgba, ThemeError, Tokens};

/// The copy of the user's theme in the app's config folder. The built-in files have 4 KiB at most.
pub const FILE: ConfigFile = ConfigFile {
    name: "theme.toml",
    limit: 64 * 1024,
};

/// The end of the name of a file that can be a theme.
const EXTENSION: &str = "toml";
/// The least contrast a theme's text has with what it is written on. The built-in themes have more;
/// below this the user could not read the menu that leads back.
const READS: f64 = 3.0;
/// The least contrast the system's accent color is brought to, as text on the panels.
const ACCENT_READS: f64 = 4.5;

/// Held while a file is written: each writes the same file beside the one it replaces.
static WRITES: Mutex<()> = Mutex::new(());

thread_local! {
    static OWN: RefCell<Option<Tokens>> = const { RefCell::new(None) };
    static ACCENT: Cell<Option<Rgba>> = const { Cell::new(None) };
}

/// Why a file is no theme for the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It could not be read.
    Io(ErrorKind),
    /// It is a theme, but its copy in the app's config folder could not be written.
    NotKept(ErrorKind),
    /// It is larger than any theme.
    TooLarge,
    /// It is not a token file.
    Tokens(ThemeError),
    /// The color of this key hardly differs from what is behind it.
    Faint(&'static str),
}

/// The theme the text of a file describes.
pub fn read(text: &str) -> Result<Tokens, Refused> {
    let tokens = theme::parse(text).map_err(Refused::Tokens)?;
    let color = &tokens.color;
    let mut pairs = vec![
        ("color.text", color.text, color.panel),
        ("color.text", color.text, color.bg),
        ("color.muted", color.muted, color.panel),
        ("color.on-accent", color.on_accent, color.accent),
        ("color.toast-text", color.toast_text, color.toast_bg),
    ];
    if let Some(light) = &tokens.light {
        pairs.extend(
            light
                .glow
                .map(|glow| ("light.glow-text", light.glow_text, glow)),
        );
    }
    // As it shows: what is behind it comes through a color that is not opaque, and through what it
    // is written on something nobody chose.
    let faint = pairs.into_iter().find(|&(_, front, back)| {
        let seen = front.over(back, f32::from(front.alpha) / 255.0);
        back.alpha < u8::MAX || theme::contrast(seen, back) < READS
    });
    match faint {
        Some((key, ..)) => Err(Refused::Faint(key)),
        None => Ok(tokens),
    }
}

/// Whether a file of this name can be a theme.
pub fn is_named_so(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
}

/// Reads the file of the user at `path`, and keeps its text as [`FILE`] in `config_dir`: a file that
/// is no theme leaves the one that is there. Blocks: call it on a worker thread.
pub fn take(path: &Path, config_dir: &Path) -> Result<Tokens, Refused> {
    let failed = |error: io::Error| Refused::Io(kind_of(path, error));
    let mut bytes = Vec::new();
    rf_platform::fsops::open_regular_file(path)
        .and_then(|file| file.take(FILE.limit + 1).read_to_end(&mut bytes))
        .map_err(failed)?;
    if bytes.len() as u64 > FILE.limit {
        return Err(Refused::TooLarge);
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| Refused::Tokens(ThemeError::Syntax("not UTF-8".to_owned())))?;
    // An editor of Windows may have put a mark before the text.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let tokens = read(text)?;
    let _one = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    FILE.write(config_dir, text)
        .map_err(|error| Refused::NotKept(kind_of(config_dir, error)))?;
    Ok(tokens)
}

/// The theme kept in `config_dir`. One small local file: the thread of the windows reads it at the
/// start, before the first window shows.
pub fn load(config_dir: &Path) -> Result<Tokens, Refused> {
    let text = FILE.read(config_dir).map_err(|error| {
        if error.kind() == io::ErrorKind::InvalidData {
            Refused::TooLarge
        } else {
            Refused::Io(kind_of(config_dir, error))
        }
    })?;
    read(&text)
}

/// Writes the theme that `choice` shows into `folder`, to be changed there: the file it was read
/// from, under its own name, or the first free one after it. The name it got. Blocks.
pub fn save(shown: Shown, folder: &Path, config_dir: &Path) -> Result<PathBuf, ErrorKind> {
    let (name, text): (_, Cow<'_, str>) = match shown {
        Shown::Builtin(theme) => (theme.name(), theme.file().into()),
        Shown::Own => (
            "theme",
            FILE.read(config_dir)
                .map_err(|error| kind_of(config_dir, error))?
                .into(),
        ),
    };
    crate::jobs::write_new(folder, &format!("{name}.{EXTENSION}"), |file| {
        file.write_all(text.as_bytes())
    })
    .map_err(|error| kind_of(folder, error))
}

/// The kind of `error`, met at `path`, for its words.
fn kind_of(path: &Path, error: io::Error) -> ErrorKind {
    match VPath::local(path) {
        Ok(at) => rf_core::Error::io("theme file", at, error).kind(),
        Err(_) => ErrorKind::Other,
    }
}

/// What a choice of theme shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Builtin(Builtin),
    /// The theme of the user's own file.
    Own,
}

/// Which theme `choice` shows while the system's colors are dark (`os_dark`) or it asks for high
/// contrast ([`Builtin::of`]).
pub fn which(choice: ThemeChoice, os_dark: bool, os_high_contrast: bool) -> Shown {
    if choice == ThemeChoice::Own && !os_high_contrast && is_there() {
        Shown::Own
    } else {
        Shown::Builtin(Builtin::of(choice, os_dark, os_high_contrast))
    }
}

/// The tokens `choice` shows, with the system's accent color where the theme takes it.
pub fn tokens(choice: ThemeChoice, os_dark: bool, os_high_contrast: bool) -> Tokens {
    match which(choice, os_dark, os_high_contrast) {
        Shown::Own => OWN
            .with_borrow(Clone::clone)
            .unwrap_or_else(|| theme::builtin(choice, os_dark, os_high_contrast)),
        Shown::Builtin(shown) => match (shown, ACCENT.get()) {
            (Builtin::Light | Builtin::Dark, Some(accent)) => with_accent(shown.tokens(), accent),
            _ => shown.tokens(),
        },
    }
}

/// Whether there is a theme of the user's own.
pub fn is_there() -> bool {
    OWN.with_borrow(Option::is_some)
}

/// The windows show `tokens` as 내 테마 from now on.
pub fn keep(tokens: Tokens) {
    OWN.set(Some(tokens));
}

/// The windows show the system's `accent` where the theme takes it, or the theme's own (`None`).
/// Whether that is something else than before.
pub fn set_accent(accent: Option<[u8; 3]>) -> bool {
    let accent = accent.map(|[red, green, blue]| Rgba::rgb(red, green, blue));
    ACCENT.replace(accent) != accent
}

/// Whether `choice` takes the system's accent color: the plain themes do. The others have colors of
/// their own that belong together.
pub fn takes_accent(choice: ThemeChoice) -> bool {
    matches!(
        choice,
        ThemeChoice::System | ThemeChoice::Light | ThemeChoice::Dark
    )
}

/// `tokens` with `accent` for its own: moved toward the text's end (white in a dark theme, black in a
/// light one) until it reads on the panels, with the selection made of it as the theme makes its
/// own ([`Builtin::Light`]'s file says how).
pub fn with_accent(mut tokens: Tokens, accent: Rgba) -> Tokens {
    // The selection's share of the accent, in percent.
    let (far, share) = if tokens.dark {
        (Rgba::rgb(255, 255, 255), 22u8)
    } else {
        (Rgba::rgb(0, 0, 0), 12)
    };
    let color = &mut tokens.color;
    let reads = |shade: &Rgba| {
        [color.panel, color.bg]
            .iter()
            .all(|back| theme::contrast(*shade, *back) >= ACCENT_READS)
    };
    let shade = (0..20u8)
        .map(|step| far.over(accent, f32::from(step) / 20.0))
        .find(reads)
        .unwrap_or(far);
    color.accent = shade;
    // It reads on the panel, so the panel's color reads on it.
    color.on_accent = color.panel;
    // Less of a bright one, so that the second text of a selected row reads.
    color.selection = (0..=share)
        .rev()
        .map(|share| shade.over(color.panel, f32::from(share) / 100.0))
        .find(|back| theme::contrast(color.muted, *back) >= ACCENT_READS)
        .unwrap_or(color.panel);
    color.text_selection = color.selection;
    tokens
}

#[cfg(test)]
mod tests;
